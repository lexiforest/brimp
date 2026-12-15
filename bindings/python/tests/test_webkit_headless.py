"""Linux bootstrap contracts, isolated from the test runner's desktop/session."""

import os
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import brimp
import pytest


def children():
    pids = set()
    for path in Path("/proc/self/task").glob("*/children"):
        try:
            pids.update(int(pid) for pid in path.read_text().split())
        except FileNotFoundError:
            pass  # A transport thread can exit while enumerating tasks.
    return pids


def runtime_directories():
    return list(Path(tempfile.gettempdir()).glob(f"brimp-runtime-{os.getpid()}-*"))


def probe(scenario, engine):
    if scenario == "cloexec-stderr":
        import fcntl

        fcntl.fcntl(2, fcntl.F_SETFD, fcntl.FD_CLOEXEC)
        scenario = "shared"
    options = {
        "engine": engine,
        "executable_path": os.environ[
            "BRIMP_WEBKIT_WPE_EXECUTABLE" if engine == "webkit-wpe" else "BRIMP_WEBKIT_EXECUTABLE"
        ],
    }
    if engine == "webkit-wpe":
        # A WPE session must work even when no X server can be started.
        os.environ["BRIMP_WEBKIT_XVFB"] = "/brimp-test-missing/Xvfb"
    elif scenario == "shared":
        with pytest.raises(brimp.TransportError, match="DISPLAY"):
            brimp.Session(**options, headless=False)
        # Explicit headless mode must ignore an inherited desktop display.
        os.environ["DISPLAY"] = ":9999"
        with brimp.Session(**options, headless=True) as session:
            assert session.new_page().evaluate("6 * 7") == 42
        del os.environ["DISPLAY"]
    if scenario != "shared":
        if scenario == "missing-xvfb":
            os.environ["BRIMP_WEBKIT_XVFB"] = "/brimp-test-missing/Xvfb"
            expected = "install xvfb"
        elif scenario == "missing-dbus":
            os.environ["BRIMP_WEBKIT_DBUS_DAEMON"] = "/brimp-test-missing/dbus-daemon"
            expected = "install dbus-daemon"
        else:
            options["executable_path"] = "/brimp-test-missing/host"
            expected = "launch"
        with pytest.raises(brimp.TransportError, match=expected):
            brimp.Session(**options)
        assert children() == set()
        assert runtime_directories() == []
        return

    with ThreadPoolExecutor(max_workers=2) as pool:
        sessions = list(pool.map(lambda _: brimp.Session(**options), range(2)))
    try:
        helpers = {pid: Path(f"/proc/{pid}/comm").read_text().strip() for pid in children()}
        assert list(helpers.values()).count("Xvfb") == (0 if engine == "webkit-wpe" else 1)
        assert list(helpers.values()).count("dbus-daemon") == 1
        helper_pids = {pid for pid, name in helpers.items() if name in {"Xvfb", "dbus-daemon"}}
        directories = runtime_directories()
        assert len(directories) == 1
        assert directories[0].stat().st_mode & 0o777 == 0o700
        for session in sessions:
            assert session.new_page().evaluate("6 * 7") == 42
        # Closing a session must not stop the other session's display/bus.
        sessions[0].close()
        assert helper_pids <= children()
        assert sessions[1].new_page().evaluate("21 * 2") == 42
        sessions[1].close()
        # Keep both Python session objects alive while checking cleanup.
        assert not helper_pids & children()
        assert not directories[0].exists()
        assert "DISPLAY" not in os.environ
        assert "DBUS_SESSION_BUS_ADDRESS" not in os.environ
        assert "XDG_RUNTIME_DIR" not in os.environ
        # A new session starts a fresh environment after the last close.
        with brimp.Session(**options) as session:
            assert session.new_page().evaluate("6 * 7") == 42
        assert runtime_directories() == []
    finally:
        for session in sessions:
            session.close()


@pytest.mark.skipif(sys.platform != "linux", reason="Linux WebKit bootstrap")
@pytest.mark.parametrize(
    "scenario", ["shared", "cloexec-stderr", "missing-xvfb", "missing-dbus", "host-failure"]
)
@pytest.mark.parametrize("engine", ["webkit", "webkit-wpe"])
def test_headless_bootstrap(scenario, engine):
    if engine == "webkit-wpe" and scenario == "missing-xvfb":
        pytest.skip("WPE does not use Xvfb")
    if not os.environ.get(
        "BRIMP_WEBKIT_WPE_EXECUTABLE" if engine == "webkit-wpe" else "BRIMP_WEBKIT_EXECUTABLE"
    ):
        pytest.skip("BRIMP_WEBKIT_EXECUTABLE is not configured")
    environment = {
        key: value
        for key, value in os.environ.items()
        if key not in {"DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"}
        and not key.startswith(("BRIMP_WEBKIT_HEADLESS", "BRIMP_WEBKIT_XVFB", "BRIMP_WEBKIT_DBUS"))
    }
    result = subprocess.run(
        [sys.executable, __file__, scenario, engine],
        env=environment,
        check=False,
        capture_output=True,
        text=True,
        timeout=90,
    )
    assert result.returncode == 0, result.stdout + result.stderr


if __name__ == "__main__":
    probe(sys.argv[1], sys.argv[2])
