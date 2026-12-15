//! Private display and session bootstrap for the Linux WebKit host.
//!
//! The GTK host needs an X11/Wayland display, a D-Bus session and a private
//! runtime directory. Desktop sessions normally provide all three. Headless
//! machines often provide none, so start a private Xvfb and session bus on
//! demand and remove them when the last WebKit session closes. WPE needs only
//! the bus and runtime directory.

use crate::runtime::AutomationError;
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, OnceLock, Weak, mpsc},
    thread,
    time::Duration,
};

const MODE_ENV: &str = "BRIMP_WEBKIT_HEADLESS";
const XVFB_ENV: &str = "BRIMP_WEBKIT_XVFB";
const XVFB_SCREEN_ENV: &str = "BRIMP_WEBKIT_XVFB_SCREEN";
const DBUS_ENV: &str = "BRIMP_WEBKIT_DBUS_DAEMON";

/// Owned display/session processes shared by every WebKit host in this process.
#[derive(Default)]
pub(super) struct Environment {
    xvfb: Option<Child>,
    dbus: Option<Child>,
    runtime_dir: Option<PathBuf>,
    display: Option<String>,
    bus_address: Option<String>,
}

/// Returns a shared headless environment, creating one only when needed.
///
/// `BRIMP_WEBKIT_HEADLESS=off` disables the bootstrap. `require` ignores an
/// existing `DISPLAY`/`WAYLAND_DISPLAY` and session bus and starts private ones.
pub(super) fn ensure(
    gtk: bool,
    headless: Option<bool>,
) -> Result<Option<Arc<Environment>>, AutomationError> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    let mode = env::var(MODE_ENV).unwrap_or_default();
    let has_display = nonempty("DISPLAY").is_some() || nonempty("WAYLAND_DISPLAY").is_some();
    if headless == Some(false) && !has_display {
        return Err(AutomationError::Transport(
            "headed WebKit requires DISPLAY or WAYLAND_DISPLAY".into(),
        ));
    }
    let private = if gtk {
        headless.unwrap_or_else(|| mode.eq_ignore_ascii_case("require"))
    } else {
        mode.eq_ignore_ascii_case("require")
    };
    if !private && mode.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    // A desktop session must never inherit a concurrent session's Xvfb.
    let needs_xvfb = gtk && (private || !has_display);
    static XVFB: OnceLock<Mutex<Option<Weak<Environment>>>> = OnceLock::new();
    static BUS_ONLY: OnceLock<Mutex<Option<Weak<Environment>>>> = OnceLock::new();
    let shared = if needs_xvfb { &XVFB } else { &BUS_ONLY };
    let slot = shared.get_or_init(|| Mutex::new(None));
    let mut slot = slot.lock().expect("headless environment lock poisoned");
    if let Some(environment) = slot.as_ref().and_then(Weak::upgrade) {
        return Ok(Some(environment));
    }
    let Some(environment) = Environment::start(private, needs_xvfb)? else {
        *slot = None;
        return Ok(None);
    };
    let environment = Arc::new(environment);
    *slot = Some(Arc::downgrade(&environment));
    Ok(Some(environment))
}

impl Environment {
    fn start(require_private: bool, needs_display: bool) -> Result<Option<Self>, AutomationError> {
        let bus = nonempty("DBUS_SESSION_BUS_ADDRESS");
        let runtime_ok =
            env::var_os("XDG_RUNTIME_DIR").is_some_and(|path| Path::new(&path).is_dir());
        let needs_bus = require_private || bus.is_none();
        if !needs_display && !needs_bus && runtime_ok {
            return Ok(None);
        }
        let mut environment = Self::default();
        if !runtime_ok {
            environment.create_runtime_dir()?;
        }
        if needs_display {
            environment.start_xvfb()?;
        }
        if needs_bus {
            environment.start_dbus()?;
        }
        Ok(Some(environment))
    }

    /// Applies the owned values to a host command without overriding a desktop.
    pub(super) fn apply(&self, command: &mut Command) {
        if let Some(display) = &self.display {
            command.env("DISPLAY", display).env("GDK_BACKEND", "x11");
            command.env("GTK_A11Y", "none");
            if env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
                command.env("LIBGL_ALWAYS_SOFTWARE", "1");
            }
        }
        if let Some(address) = &self.bus_address {
            command.env("DBUS_SESSION_BUS_ADDRESS", address);
        }
        if let Some(directory) = &self.runtime_dir {
            command.env("XDG_RUNTIME_DIR", directory);
        }
    }

    fn create_runtime_dir(&mut self) -> Result<(), AutomationError> {
        let base = env::temp_dir();
        for attempt in 0..100 {
            let path = base.join(format!("brimp-runtime-{}-{attempt}", std::process::id()));
            use std::os::unix::fs::DirBuilderExt;
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    self.runtime_dir = Some(path);
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(AutomationError::Transport(format!(
                        "create headless XDG_RUNTIME_DIR: {error}"
                    )));
                }
            }
        }
        Err(AutomationError::Transport(
            "could not create a private XDG_RUNTIME_DIR".into(),
        ))
    }

    fn start_xvfb(&mut self) -> Result<(), AutomationError> {
        // Duplicate stderr explicitly: Node can mark fd 2 close-on-exec, and
        // Xvfb malfunctions if it starts with that standard descriptor closed.
        let binary = env::var_os(XVFB_ENV).unwrap_or_else(|| "Xvfb".into());
        let screen = env::var(XVFB_SCREEN_ENV).unwrap_or_else(|_| "1280x1024x24".to_owned());
        // Let Xvfb allocate and announce a ready display atomically. Probing
        // socket paths races with other processes starting their own servers.
        self.xvfb = Some(
            Command::new(&binary)
                .args([
                    "-displayfd",
                    "1",
                    "-screen",
                    "0",
                    screen.as_str(),
                    "-ac",
                    "-nolisten",
                    "tcp",
                    "-noreset",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(std::io::stderr())
                .spawn()
                .map_err(|error| {
                    AutomationError::Transport(format!(
                        "start Xvfb: {error}; install xvfb or set {XVFB_ENV}"
                    ))
                })?,
        );
        let number = startup_line(self.xvfb.as_mut().unwrap(), "Xvfb", Duration::from_secs(5))?;
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(AutomationError::Transport(format!(
                "Xvfb returned an invalid display number: {number:?}"
            )));
        }
        self.display = Some(format!(":{number}"));
        Ok(())
    }

    fn start_dbus(&mut self) -> Result<(), AutomationError> {
        let binary = env::var_os(DBUS_ENV).unwrap_or_else(|| "dbus-daemon".into());
        let mut command = Command::new(&binary);
        command
            .args(["--session", "--nofork", "--print-address=1"])
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(std::io::stderr());
        if let Some(directory) = &self.runtime_dir {
            command.env("XDG_RUNTIME_DIR", directory);
        }
        self.dbus = Some(command.spawn().map_err(|error| {
            AutomationError::Transport(format!(
                "start dbus-daemon: {error}; install dbus-daemon or set {DBUS_ENV}"
            ))
        })?);
        self.bus_address = Some(startup_line(
            self.dbus.as_mut().unwrap(),
            "dbus-daemon",
            Duration::from_secs(5),
        )?);
        Ok(())
    }
}

// The Environment owns the child before reading, so every error path kills and
// reaps it (and any helpers already started) when startup unwinds.
fn startup_line(
    child: &mut Child,
    name: &str,
    timeout: Duration,
) -> Result<String, AutomationError> {
    let stdout = child.stdout.take().expect("helper stdout is piped");
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("brimp-headless-start".into())
        .spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = sender.send(result);
        })
        .map_err(|error| AutomationError::Transport(format!("wait for {name}: {error}")))?;
    let line = receiver
        .recv_timeout(timeout)
        .map_err(|error| AutomationError::Transport(format!("wait for {name} startup: {error}")))?
        .map_err(|error| AutomationError::Transport(format!("read {name} startup: {error}")))?;
    if !line.ends_with('\n') || line.trim().is_empty() {
        return Err(AutomationError::Transport(format!(
            "{name} exited without a startup address"
        )));
    }
    Ok(line.trim().to_owned())
}

fn nonempty(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

impl Drop for Environment {
    fn drop(&mut self) {
        if let Some(mut child) = self.dbus.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(mut child) = self.xvfb.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(directory) = self.runtime_dir.take() {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_runtime_directory_is_removed_on_drop() {
        let mut environment = Environment::default();
        environment.create_runtime_dir().unwrap();
        let directory = environment.runtime_dir.clone().unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(environment);
        assert!(!directory.exists());
    }

    #[test]
    fn startup_waits_for_a_complete_line() {
        let mut environment = Environment {
            xvfb: Some(
                Command::new("sh")
                    .args(["-c", "printf 12; printf '3\\n'; exec sleep 30"])
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            ),
            dbus: None,
            runtime_dir: None,
            display: None,
            bus_address: None,
        };
        assert_eq!(
            startup_line(
                environment.xvfb.as_mut().unwrap(),
                "test",
                Duration::from_secs(2)
            )
            .unwrap(),
            "123"
        );
        assert!(
            environment
                .xvfb
                .as_mut()
                .unwrap()
                .try_wait()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn startup_rejects_eof_and_partial_lines() {
        for script in ["exit 1", "printf 123", "printf '\\n'"] {
            let mut environment = Environment {
                xvfb: Some(
                    Command::new("sh")
                        .args(["-c", script])
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap(),
                ),
                dbus: None,
                runtime_dir: None,
                display: None,
                bus_address: None,
            };
            assert!(
                startup_line(
                    environment.xvfb.as_mut().unwrap(),
                    "test",
                    Duration::from_secs(2)
                )
                .is_err()
            );
        }
    }

    #[test]
    fn startup_timeout_does_not_wait_for_process_exit() {
        let mut environment = Environment {
            xvfb: Some(
                Command::new("sleep")
                    .arg("30")
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap(),
            ),
            dbus: None,
            runtime_dir: None,
            display: None,
            bus_address: None,
        };
        let started = std::time::Instant::now();
        assert!(
            startup_line(
                environment.xvfb.as_mut().unwrap(),
                "test",
                Duration::from_millis(50)
            )
            .is_err()
        );
        drop(environment);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
