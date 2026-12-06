//! Native plugin resources, with session and owner-thread realm lifetimes.
use super::*;

pub type SessionSetup = Arc<dyn Fn(SessionContext) -> Result<SessionScope, String> + Send + Sync>;
pub type RealmSetup = Arc<dyn Fn(HostContext) -> Result<RealmScope, String> + Send + Sync>;
/// A synchronous handler created on the realm owner thread may capture non-Send resources.
pub type RealmSyncHandler = Rc<dyn Fn(SyncInvocation) -> Result<BridgeValue, String>>;

#[derive(Clone, Debug)]
pub struct SessionContext {
    pub session_id: u64,
    pub plugin_name: String,
}

/// Session setup extends descriptor handlers and may provide a session-specific realm factory.
#[derive(Default)]
pub struct SessionScope {
    pub handlers: BTreeMap<String, HostHandler>,
    pub sync_handlers: BTreeMap<String, SyncHostHandler>,
    pub realm_setup: Option<RealmSetup>,
    pub dispose: Option<Box<dyn FnOnce() + Send>>,
}

/// Created before the JavaScript installer; disposed after its JavaScript disposer.
#[derive(Default)]
pub struct RealmScope {
    pub handlers: BTreeMap<String, HostHandler>,
    pub sync_handlers: BTreeMap<String, RealmSyncHandler>,
    pub dispose: Option<Box<dyn FnOnce()>>,
}

#[derive(Default)]
pub(crate) struct SessionCleanup(std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>);
impl Drop for SessionCleanup {
    fn drop(&mut self) {
        for dispose in self.0.get_mut().unwrap().drain(..).rev() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispose));
        }
    }
}

pub(crate) fn prepare_session(plugins: &[Plugin], session_id: u64) -> Result<Vec<Plugin>, String> {
    validate_names(plugins)?;
    let cleanup = Arc::new(SessionCleanup::default());
    let mut prepared = Vec::new();
    for descriptor in plugins {
        let mut plugin = descriptor.clone();
        if let Some(setup) = plugin.session_setup.take() {
            let scope = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                setup(SessionContext {
                    session_id,
                    plugin_name: plugin.name.clone(),
                })
            }))
            .map_err(|_| format!("Plugin {} session setup panicked", plugin.name))?
            .map_err(|error| format!("Plugin {} session setup: {error}", plugin.name))?;
            if let Some(dispose) = scope.dispose {
                cleanup.0.lock().unwrap().push(dispose);
            }
            plugin.handlers.extend(scope.handlers);
            plugin.sync_handlers.extend(scope.sync_handlers);
            if scope.realm_setup.is_some() {
                plugin.realm_setup = scope.realm_setup;
            }
        }
        plugin.session_cleanup = Some(cleanup.clone());
        prepared.push(plugin);
    }
    Ok(prepared)
}

pub(super) fn validate_names(plugins: &[Plugin]) -> Result<(), String> {
    let mut names = std::collections::HashSet::new();
    for plugin in plugins {
        if plugin.name.is_empty() || !names.insert(&plugin.name) {
            return Err("plugin names must be nonempty and unique in a session".into());
        }
    }
    Ok(())
}

pub(super) struct RealmPlugin {
    pub page_id: u64,
    pub name: String,
    pub source: String,
    pub scope: RealmScope,
    // Keep session resources alive until this realm has disposed its resources.
    pub _session: Option<Arc<SessionCleanup>>,
}
impl Drop for RealmPlugin {
    fn drop(&mut self) {
        if let Some(dispose) = self.scope.dispose.take() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispose));
        }
    }
}
pub(super) struct RealmPlugins(pub Rc<RefCell<Vec<RealmPlugin>>>, Arc<AtomicBool>);
impl RealmPlugins {
    pub fn new(cancelled: Arc<AtomicBool>) -> Self {
        Self(Rc::default(), cancelled)
    }
    pub fn clear(&self) {
        self.1.store(true, Ordering::Release);
        loop {
            let plugin = self.0.borrow_mut().pop();
            let Some(plugin) = plugin else { break };
            let _guard = enter_page_callback(plugin.page_id);
            drop(plugin);
        }
    }
}
impl Drop for RealmPlugins {
    fn drop(&mut self) {
        self.clear();
    }
}
