//! Realm-scoped JavaScript plugins using the shared value/reference host bridge.
use brimp_jsc::{
    JsException, JsRuntime, NativeError, NativeValue, PromiseSettlement, ProtectedJsObject,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    fmt,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

mod lifecycle;
pub(crate) use lifecycle::prepare_session;
use lifecycle::{RealmPlugin, RealmPlugins, validate_names};
pub use lifecycle::{
    RealmScope, RealmSetup, RealmSyncHandler, SessionContext, SessionScope, SessionSetup,
};

const MAX_PENDING_CALLS: usize = 1024;
const NOTIFICATION_CAPACITY: usize = 256;

pub use super::bridge::BridgeValue;

/// The adapter schedules the invocation on its managed dispatcher/event loop.
/// It must return promptly; all values in the invocation are owned and Send.
pub type HostHandler = Arc<dyn Fn(HostInvocation) + Send + Sync>;
/// Runs directly on the page owner thread. Must not block or reenter the page.
pub type SyncHostHandler = Arc<dyn Fn(SyncInvocation) -> Result<BridgeValue, String> + Send + Sync>;
pub struct SyncInvocation {
    pub context: HostContext,
    pub arguments: Vec<BridgeValue>,
}
#[derive(Clone)]
pub struct Plugin {
    pub name: String,
    pub source: String,
    pub handlers: BTreeMap<String, HostHandler>,
    pub sync_handlers: BTreeMap<String, SyncHostHandler>,
    pub session_setup: Option<SessionSetup>,
    pub realm_setup: Option<RealmSetup>,
    pub(crate) session_cleanup: Option<Arc<lifecycle::SessionCleanup>>,
}
impl Plugin {
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            handlers: BTreeMap::new(),
            sync_handlers: BTreeMap::new(),
            session_setup: None,
            realm_setup: None,
            session_cleanup: None,
        }
    }
    pub fn with_handler(mut self, name: impl Into<String>, handler: HostHandler) -> Self {
        self.handlers.insert(name.into(), handler);
        self
    }
    pub fn with_sync_handler(mut self, name: impl Into<String>, handler: SyncHostHandler) -> Self {
        self.sync_handlers.insert(name.into(), handler);
        self
    }
    pub fn with_session_setup(mut self, setup: SessionSetup) -> Self {
        self.session_setup = Some(setup);
        self
    }
    pub fn with_realm_setup(mut self, setup: RealmSetup) -> Self {
        self.realm_setup = Some(setup);
        self
    }
}
impl fmt::Debug for Plugin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("name", &self.name)
            .field("handlers", &self.handlers.keys().collect::<Vec<_>>())
            .field(
                "sync_handlers",
                &self.sync_handlers.keys().collect::<Vec<_>>(),
            )
            .field("session_setup", &self.session_setup.is_some())
            .field("realm_setup", &self.realm_setup.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct HostContext {
    pub session_id: u64,
    /// Captured from the trusted browsing context, never from page JavaScript.
    pub url: Option<String>,
    /// None for opaque origins. Do not use a shared "null" storage partition.
    pub origin: Option<String>,
    pub page_id: u64,
    pub realm_id: u64,
    pub plugin_name: String,
    plugin_index: usize,
    cancelled: Arc<AtomicBool>,
    notifications: mpsc::SyncSender<Notification>,
    wake: std::thread::Thread,
    pub bridge: super::bridge::BridgeEndpoint,
    _session: Option<Arc<lifecycle::SessionCleanup>>,
}
impl HostContext {
    #[allow(clippy::too_many_arguments)]
    fn new(
        session_id: u64,
        page_id: u64,
        realm_id: u64,
        plugin_name: String,
        plugin_index: usize,
        cancelled: Arc<AtomicBool>,
        notifications: mpsc::SyncSender<Notification>,
        bridge: super::bridge::BridgeEndpoint,
        browsing: &crate::web_apis::BrowsingContext,
    ) -> Self {
        let url = browsing.current_url();
        let origin = url
            .as_deref()
            .and_then(|value| url::Url::parse(value).ok())
            .and_then(|value| match value.origin() {
                url::Origin::Tuple(..) => Some(value.origin().ascii_serialization()),
                url::Origin::Opaque(_) => None,
            });
        Self {
            session_id,
            page_id,
            realm_id,
            plugin_name,
            plugin_index,
            cancelled,
            notifications,
            bridge,
            url,
            origin,
            wake: std::thread::current(),
            _session: None,
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    /// Delivery is ordered and bounded. A full queue returns an error immediately.
    pub fn emit(&self, channel: impl Into<String>, value: BridgeValue) -> Result<(), String> {
        if self.is_cancelled() {
            return Err("plugin realm is closed".into());
        }
        if !value.valid() {
            return Err("invalid bridge value".into());
        }
        self.notifications
            .try_send(Notification {
                plugin: self.plugin_index,
                channel: channel.into(),
                value,
            })
            .map_err(|error| error.to_string())?;
        self.wake.unpark();
        Ok(())
    }
    pub fn enter_callback(&self) -> CallbackGuard {
        enter_page_callback(self.page_id)
    }
}
thread_local! { static CALLBACK_PAGE: Cell<Option<u64>> = const { Cell::new(None) }; }
pub(crate) fn is_any_callback() -> bool {
    CALLBACK_PAGE.with(|active| active.get().is_some())
}
pub(crate) fn is_callback_page(page: u64) -> bool {
    CALLBACK_PAGE.with(|active| active.get() == Some(page))
}
pub fn enter_page_callback(page_id: u64) -> CallbackGuard {
    let previous = CALLBACK_PAGE.with(|active| active.replace(Some(page_id)));
    CallbackGuard { previous }
}
pub struct CallbackGuard {
    previous: Option<u64>,
}
impl Drop for CallbackGuard {
    fn drop(&mut self) {
        CALLBACK_PAGE.with(|active| active.set(self.previous));
    }
}

pub struct HostInvocation {
    pub context: HostContext,
    pub arguments: Vec<BridgeValue>,
    pub completion: HostCompletion,
}
pub struct HostCompletion {
    wake: std::thread::Thread,
    sender: Option<mpsc::SyncSender<Result<BridgeValue, String>>>,
    cancelled: Arc<AtomicBool>,
    _session: Option<Arc<lifecycle::SessionCleanup>>,
}
impl HostCompletion {
    pub fn resolve(mut self, value: BridgeValue) {
        let result = if value.valid() {
            Ok(value)
        } else {
            Err("invalid bridge value".into())
        };
        self.finish(result);
    }
    pub fn reject(mut self, error: impl Into<String>) {
        self.finish(Err(error.into()));
    }
    fn finish(&mut self, result: Result<BridgeValue, String>) {
        if let Some(sender) = self.sender.take()
            && !self.cancelled.load(Ordering::Acquire)
        {
            let _ = sender.try_send(result);
            self.wake.unpark();
        }
    }
}
impl Drop for HostCompletion {
    fn drop(&mut self) {
        self.finish(Err(
            "host handler returned without completing the call".into()
        ));
    }
}
#[derive(serde::Serialize)]
struct Notification {
    plugin: usize,
    channel: String,
    value: BridgeValue,
}
struct Pending {
    operation: String,
    receiver: mpsc::Receiver<Result<BridgeValue, String>>,
    settlement: PromiseSettlement,
}
struct State {
    pending: HashMap<u64, Pending>,
    next: u64,
    cancellation: Arc<AtomicBool>,
}

pub(crate) struct PluginRuntime {
    state: Rc<RefCell<State>>,
    cancelled: Arc<AtomicBool>,
    notifications: mpsc::Receiver<Notification>,
    controller: ProtectedJsObject,
    events: super::events::EventHub,
    last_host_error: Rc<RefCell<Option<String>>>,
    realms: RealmPlugins,
}
impl PluginRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn install(
        js: &JsRuntime,
        plugins: &[Plugin],
        page_id: u64,
        realm_id: u64,
        session_id: u64,
        browsing_context: Arc<crate::web_apis::BrowsingContext>,
        events: super::events::EventHub,
        bridge: &super::bridge::BridgeRuntime,
    ) -> Result<Self, JsException> {
        validate_names(plugins).map_err(JsException::from_message)?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let state = Rc::new(RefCell::new(State {
            pending: HashMap::new(),
            next: 1,
            cancellation: cancelled.clone(),
        }));
        let (notify, notifications) = mpsc::sync_channel(NOTIFICATION_CAPACITY);
        let sync_notify = notify.clone();
        let last_host_error = Rc::new(RefCell::new(None));
        let callback_state = state.clone();
        let realms = RealmPlugins::new(cancelled.clone());
        for (index, plugin) in plugins.iter().enumerate() {
            if plugin.session_setup.is_some() {
                return Err(JsException::from_message(
                    "session setup requires a plugin configured in SessionOptions",
                ));
            }
            let mut scope = RealmScope {
                handlers: plugin.handlers.clone(),
                ..Default::default()
            };
            for (name, handler) in &plugin.sync_handlers {
                let handler = handler.clone();
                scope
                    .sync_handlers
                    .insert(name.clone(), Rc::new(move |call| handler(call)));
            }
            if let Some(setup) = &plugin.realm_setup {
                let mut context = HostContext::new(
                    session_id,
                    page_id,
                    realm_id,
                    plugin.name.clone(),
                    index,
                    cancelled.clone(),
                    notify.clone(),
                    bridge.endpoint(),
                    &browsing_context,
                );
                context._session = plugin.session_cleanup.clone();
                let _guard = context.enter_callback();
                let mut installed =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| setup(context)))
                        .map_err(|_| {
                            JsException::from_message(format!(
                                "Plugin {} realm setup panicked",
                                plugin.name
                            ))
                        })?
                        .map_err(|error| {
                            JsException::from_message(format!(
                                "Plugin {} realm setup: {error}",
                                plugin.name
                            ))
                        })?;
                scope.handlers.append(&mut installed.handlers);
                scope.sync_handlers.append(&mut installed.sync_handlers);
                scope.dispose = installed.dispose.take();
            }
            realms.0.borrow_mut().push(RealmPlugin {
                page_id,
                name: plugin.name.clone(),
                source: plugin.source.clone(),
                scope,
                _session: plugin.session_cleanup.clone(),
            });
        }
        let callback_descriptors = realms.0.clone();
        let callback_browsing = browsing_context.clone();
        let endpoint = bridge.endpoint();
        js.set_global_function("__brimpPluginHost", move |call| {
            let index = call
                .argument(0)
                .ok_or_else(|| NativeError::new("missing plugin"))?
                .to_number()? as usize;
            let name = call
                .argument(1)
                .ok_or_else(|| NativeError::new("missing handler"))?
                .to_string()?;
            let wire = call
                .argument(2)
                .ok_or_else(|| NativeError::new("missing arguments"))?
                .to_string()?;
            let callback_cancelled = callback_state.borrow().cancellation.clone();
            if callback_cancelled.load(Ordering::Acquire) {
                return Err(NativeError::new("plugin realm is closed"));
            }
            let descriptors = callback_descriptors.borrow();
            let plugin = descriptors
                .get(index)
                .ok_or_else(|| NativeError::new("unknown plugin"))?;
            let handler = plugin
                .scope
                .handlers
                .get(&name)
                .ok_or_else(|| NativeError::new(format!("unregistered host handler: {name}")))?
                .clone();
            let arguments: Vec<BridgeValue> =
                serde_json::from_str(&wire).map_err(NativeError::new)?;
            let (promise, settlement) = call.make_deferred_promise()?.into_parts();
            let (sender, receiver) = mpsc::sync_channel(1);
            {
                let mut state = callback_state.borrow_mut();
                if state.pending.len() >= MAX_PENDING_CALLS {
                    return Err(NativeError::new("too many pending host calls"));
                }
                let id = state.next;
                state.next += 1;
                state.pending.insert(
                    id,
                    Pending {
                        operation: format!("Plugin {} host {name}", plugin.name),
                        receiver,
                        settlement,
                    },
                );
            }
            let url = callback_browsing.current_url();
            let origin = url
                .as_deref()
                .and_then(|value| url::Url::parse(value).ok())
                .and_then(|value| match value.origin() {
                    url::Origin::Tuple(..) => Some(value.origin().ascii_serialization()),
                    url::Origin::Opaque(_) => None,
                });
            let invocation = HostInvocation {
                context: HostContext {
                    session_id,
                    url,
                    origin,
                    page_id,
                    realm_id,
                    plugin_name: plugin.name.clone(),
                    plugin_index: index,
                    cancelled: callback_cancelled.clone(),
                    notifications: notify.clone(),
                    wake: std::thread::current(),
                    bridge: endpoint.clone(),
                    _session: plugin._session.clone(),
                },
                arguments,
                completion: HostCompletion {
                    wake: std::thread::current(),
                    sender: Some(sender),
                    cancelled: callback_cancelled.clone(),
                    _session: plugin._session.clone(),
                },
            };
            // A panicking adapter drops its completion, rejecting this call. No
            // foreign-language object or raw JSC value is sent to the adapter.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(invocation)));
            Ok(NativeValue::ProtectedObject(promise))
        })?;
        let sync_events = events.clone();
        let sync_host_error = last_host_error.clone();
        let sync_state = state.clone();
        let sync_descriptors = realms.0.clone();
        let sync_context = browsing_context.clone();
        let sync_endpoint = bridge.endpoint();
        js.set_global_function("__brimpPluginHostSync", move |call| {
            let index = call
                .argument(0)
                .ok_or_else(|| NativeError::new("missing plugin"))?
                .to_number()? as usize;
            let name = call
                .argument(1)
                .ok_or_else(|| NativeError::new("missing handler"))?
                .to_string()?;
            let wire = call
                .argument(2)
                .ok_or_else(|| NativeError::new("missing arguments"))?
                .to_string()?;
            let cancelled = sync_state.borrow().cancellation.clone();
            if cancelled.load(Ordering::Acquire) {
                return Err(NativeError::new("plugin realm is closed"));
            }
            let descriptors = sync_descriptors.borrow();
            let plugin = descriptors
                .get(index)
                .ok_or_else(|| NativeError::new("unknown plugin"))?;
            let handler = plugin
                .scope
                .sync_handlers
                .get(&name)
                .ok_or_else(|| NativeError::new(format!("unregistered host handler: {name}")))?
                .clone();
            let arguments: Vec<BridgeValue> =
                serde_json::from_str(&wire).map_err(NativeError::new)?;
            let url = sync_context.current_url();
            let origin = url
                .as_deref()
                .and_then(|value| url::Url::parse(value).ok())
                .and_then(|value| match value.origin() {
                    url::Origin::Tuple(..) => Some(value.origin().ascii_serialization()),
                    url::Origin::Opaque(_) => None,
                });
            let invocation = SyncInvocation {
                context: HostContext {
                    session_id,
                    url,
                    origin,
                    page_id,
                    realm_id,
                    plugin_name: plugin.name.clone(),
                    plugin_index: index,
                    cancelled: cancelled.clone(),
                    notifications: sync_notify.clone(),
                    wake: std::thread::current(),
                    bridge: sync_endpoint.clone(),
                    _session: plugin._session.clone(),
                },
                arguments,
            };
            let _guard = invocation.context.enter_callback();
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(invocation)))
                    .unwrap_or_else(|_| Err("synchronous host handler panicked".into()))
                    .and_then(|value| {
                        if value.valid() {
                            Ok(value)
                        } else {
                            Err("invalid bridge value".into())
                        }
                    });
            match result {
                Ok(value) => Ok(NativeValue::String(
                    serde_json::to_string(&value)
                        .map_err(|error| NativeError::new(error.to_string()))?,
                )),
                Err(error) => {
                    let detail = format!("Plugin {} host {name}: {error}", plugin.name);
                    sync_events.emit(super::events::PageEvent::Error {
                        message: detail.clone(),
                    });
                    *sync_host_error.borrow_mut() = Some(detail);
                    Err(NativeError::new("The operation failed."))
                }
            }
        })?;
        let config = realms.0.borrow().iter().map(|plugin| serde_json::json!({"name":plugin.name,"source":plugin.source,"handlers":plugin.scope.handlers.keys().collect::<Vec<_>>(),"syncHandlers":plugin.scope.sync_handlers.keys().collect::<Vec<_>>()})).collect::<Vec<_>>();
        let source = include_str!("../../js/internal/plugins.js");
        let installer = js
            .eval(&format!(
                "(config, bridge) => ({source})(JSON.parse(config), bridge.codec)"
            ))?
            .to_object()?;
        let controller = js
            .call_function_with_string_and_object(
                &installer,
                &serde_json::to_string(&config).expect("plugin descriptors"),
                &bridge.controller,
            )?
            .to_object()?;
        Ok(Self {
            state,
            cancelled,
            notifications,
            controller,
            events,
            last_host_error,
            realms,
        })
    }
    fn control(
        &self,
        js: &JsRuntime,
        command: serde_json::Value,
    ) -> Result<serde_json::Value, JsException> {
        let result = js
            .call_function_with_string(&self.controller, &command.to_string())?
            .to_string()?;
        serde_json::from_str(&result).map_err(|error| JsException::from_message(error.to_string()))
    }
    pub fn ready(&self, js: &JsRuntime) -> Result<bool, JsException> {
        let state = self.control(js, serde_json::json!({"op":"status"}))?;
        if let Some(error) = state["error"].as_str() {
            let details = self.last_host_error.borrow();
            return Err(JsException::from_message(match details.as_ref() {
                Some(details) => format!("{error}\n{details}"),
                None => error.to_owned(),
            }));
        }
        Ok(state["ready"] == true)
    }
    pub fn pump(&self, js: &JsRuntime) -> Result<bool, JsException> {
        let completions: Vec<_> = {
            let state = self.state.borrow();
            state
                .pending
                .iter()
                .filter_map(|(id, pending)| match pending.receiver.try_recv() {
                    Ok(result) => Some((*id, result)),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some((*id, Err("host handler disconnected".into())))
                    }
                })
                .collect()
        };
        let mut progressed = !completions.is_empty();
        for (id, result) in completions {
            let pending = self.state.borrow_mut().pending.remove(&id);
            if let Some(pending) = pending {
                match result {
                    Ok(value) => pending.settlement.resolve(
                        js,
                        &serde_json::to_string(&value).expect("finite bridge value"),
                    )?,
                    Err(error) => {
                        let detail = format!("{}: {error}", pending.operation);
                        self.events.emit(super::events::PageEvent::Error {
                            message: detail.clone(),
                        });
                        *self.last_host_error.borrow_mut() = Some(detail);
                        pending.settlement.reject(js, "The operation failed.")?;
                    }
                }
            }
        }
        while let Ok(notification) = self.notifications.try_recv() {
            progressed = true;
            self.control(
                js,
                serde_json::json!({"op":"notify","notification":notification}),
            )?;
        }
        Ok(progressed)
    }
    pub fn cancel(&self, js: &JsRuntime) -> Result<(), JsException> {
        if self.cancelled.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let pending: Vec<_> = {
            let mut state = self.state.borrow_mut();
            state.cancellation = Arc::new(AtomicBool::new(false));
            state.pending.drain().map(|(_, value)| value).collect()
        };
        for call in pending {
            call.settlement.reject(js, "plugin realm was closed")?;
        }
        self.control(js, serde_json::json!({"op":"dispose"}))?;
        Ok(())
    }
    pub fn disposed(&self, js: &JsRuntime) -> Result<bool, JsException> {
        Ok(self.control(js, serde_json::json!({"op":"status"}))?["disposed"] == true)
    }
}
impl Drop for PluginRuntime {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let mut state = self.state.borrow_mut();
        state.cancellation.store(true, Ordering::Release);
        state.pending.clear();
        drop(state);
        self.realms.clear();
    }
}

/// Explicit bundled installers. Calling these functions does not enable a plugin globally.
pub mod bundled {
    use super::Plugin;
    use crate::runtime::canvas;
    use std::sync::Arc;
    /// Default browser subsystems; extraction and host integrations stay explicit.
    pub fn browser() -> Vec<Plugin> {
        vec![
            environment(serde_json::json!({})),
            permissions(serde_json::json!({})),
            devices(serde_json::json!({})),
            media(serde_json::json!({})),
            workers(serde_json::json!({})),
            trusted_types(serde_json::json!({})),
            canvas(serde_json::json!({})),
            graphics(serde_json::json!({})),
            audio(serde_json::json!({})),
            rtc(),
        ]
    }
    pub fn rtc() -> Plugin {
        Plugin::new("rtc", include_str!("../../js/plugins/rtc.js"))
    }
    pub fn graphics(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "graphics",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/graphics.js"),
                options
            ),
        )
    }
    pub fn audio(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "audio",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/audio.js"),
                options
            ),
        )
    }
    pub fn canvas(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "canvas",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/canvas.js"),
                options
            ),
        )
        .with_realm_setup(canvas_backend())
    }
    /// Realm-owned Skia backend, attachable to any plugin name.
    pub fn canvas_backend() -> super::RealmSetup {
        Arc::new(|_| Ok(canvas::realm_scope()))
    }
    pub fn environment(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "environment",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/environment.js"),
                options
            ),
        )
    }
    pub fn permissions(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "permissions",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/permissions.js"),
                options
            ),
        )
    }
    pub fn devices(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "devices",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/devices.js"),
                options
            ),
        )
    }
    pub fn media(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "media",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/media.js"),
                options
            ),
        )
    }
    pub fn workers(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "workers",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/workers.js"),
                options
            ),
        )
    }
    pub fn trusted_types(options: serde_json::Value) -> Plugin {
        Plugin::new(
            "trusted-types",
            format!(
                "context => ({}) (context, {})",
                include_str!("../../js/plugins/trusted-types.js"),
                options
            ),
        )
    }
    pub fn extraction() -> Plugin {
        Plugin::new(
            "defuddle",
            format!(
                "context => {{ {}; return ({}) (context); }}",
                include_str!("../../../../assets/defuddle/0.19.3/index.full.js"),
                include_str!("../../js/plugins/extraction.js")
            ),
        )
    }
}
