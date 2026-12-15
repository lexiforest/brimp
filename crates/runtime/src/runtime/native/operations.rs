//! Typed command dispatch and promise completion on the page owner thread.

use super::JSHandle;
use crate::runtime::bridge::Reference;
use crate::runtime::diagnostics::DiagnosticsView;
use crate::runtime::{AutomationError, Page};
use brimp_jsc::ProtectedJsObject;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub(crate) type HandleToken = Reference;

pub(crate) enum Operation {
    Automate(Value),
    AdvanceTime {
        milliseconds: f64,
        max_tasks: usize,
    },
    DrainTasks {
        max_tasks: usize,
    },
    ProfileContract,
    ProfileReport,
    ShapeManifest,
    Diagnostics(DiagnosticsView),
    NetworkContext,
    Input {
        target: Option<HandleToken>,
        command: Value,
    },
    Evaluate {
        source: String,
        by_value: bool,
    },
    Query {
        root: Option<HandleToken>,
        selector: String,
        all: bool,
    },
}

pub(crate) enum OperationResult {
    Copied(crate::runtime::bridge::BridgeValue),
    NetworkContext(Arc<crate::web_apis::BrowsingContext>),
    Value(Value),
    Handle(JSHandle),
    Handles(Vec<JSHandle>),
}

/// Commands execute on the owner thread; the shared bridge owns all GC roots.
pub(super) fn retain_handle(
    page: &Page,
    value: &ProtectedJsObject,
) -> Result<JSHandle, AutomationError> {
    Ok(JSHandle::from_reference(
        page.bridge.endpoint(),
        page.bridge_retain(value)?,
    ))
}
pub(crate) fn execute_operation(
    page: &mut Page,
    operation: Operation,
    timeout: Duration,
    closed: &AtomicBool,
    interrupt: &AtomicU64,
    epoch: u64,
) -> Result<OperationResult, AutomationError> {
    if interrupt.load(Ordering::Acquire) != epoch {
        return Err(AutomationError::Cancellation);
    }
    let result = match operation {
        Operation::Automate(command) => {
            return super::automation::run(page, command, timeout, closed, interrupt, epoch);
        }
        Operation::ProfileContract => OperationResult::Value(page.profile_contract()?),
        Operation::ProfileReport => OperationResult::Value(page.profile_report()?),
        Operation::ShapeManifest => OperationResult::Value(page.shape_manifest()),
        Operation::Diagnostics(view) => OperationResult::Value(page.diagnostics(view)),
        Operation::AdvanceTime {
            milliseconds,
            max_tasks,
        } => OperationResult::Value(page.advance_time(milliseconds, max_tasks)?),
        Operation::DrainTasks { max_tasks } => OperationResult::Value(page.drain_tasks(max_tasks)?),
        Operation::NetworkContext => OperationResult::NetworkContext(page.network_context()),
        Operation::Input { target, command } => {
            let command = command.to_string();
            match target {
                Some(token) => {
                    let target = page
                        .call_native("(_, box) => box.value", "", &page.bridge_get(&token)?)?
                        .to_object()?;
                    page.dispatch_input_object(&command, &target)?;
                }
                None => {
                    page.dispatch_input(&command)?;
                }
            }
            OperationResult::Value(Value::Null)
        }
        Operation::Evaluate { source, by_value } => {
            let source = serde_json::to_string(&source).expect("string serialization");
            let pending = page.eval(&format!(
                    "(() => {{ const box = {{ done: false }}; Promise.resolve((0, eval)({source})).then(value => {{ box.value = value; box.done = true; }}, error => {{ box.error = String(error); box.failed = true; box.done = true; }}); return box; }})()"
                ))?.to_object()?;
            wait(page, &pending, timeout, closed, interrupt, epoch)?;
            if by_value {
                OperationResult::Value(json_value(page, &pending)?)
            } else {
                OperationResult::Handle(retain_handle(page, &pending)?)
            }
        }
        Operation::Query {
            root,
            selector,
            all,
        } => {
            let shadow = root.is_none();
            let document;
            let root = match root {
                Some(token) => {
                    document = page.bridge_get(&token)?;
                    &document
                }
                None => {
                    document = page.eval("({value: document})")?.to_object()?;
                    &document
                }
            };
            let nodes = page.call_native(
                    "(input, root) => { const { selector, all } = JSON.parse(input); return all ? Array.from(root.value.querySelectorAll(selector)) : [root.value.querySelector(selector)].filter(Boolean); }",
                    &json!({ "selector": selector, "all": all }).to_string(), root,
                )?.to_object()?;
            let mut tokens = node_handles(page, &nodes)?;
            // Page queries stop at shadow boundaries. The realm's host hook
            // reaches every root, closed ones included; append those matches.
            if shadow && (all || tokens.is_empty()) {
                let matches = page.shadow_query(&selector)?;
                tokens.extend(node_handles(page, &matches)?);
            }
            if !all {
                tokens.truncate(1);
            }
            OperationResult::Handles(tokens)
        }
    };
    Ok(result)
}

fn node_handles(
    page: &mut Page,
    nodes: &ProtectedJsObject,
) -> Result<Vec<JSHandle>, AutomationError> {
    let len = page
        .call_native("(_, nodes) => nodes.length", "", nodes)?
        .to_number()? as usize;
    let mut tokens = Vec::with_capacity(len);
    for index in 0..len {
        let node = page
            .call_native(
                "(index, nodes) => ({value: nodes[Number(index)]})",
                &index.to_string(),
                nodes,
            )?
            .to_object()?;
        tokens.push(retain_handle(page, &node)?);
    }
    Ok(tokens)
}

fn json_value(page: &Page, value: &ProtectedJsObject) -> Result<Value, AutomationError> {
    let json = page.call_native(
        "(_, box) => { const json = JSON.stringify(box.value); if (json === undefined) throw new TypeError('Value is not JSON serializable'); return json; }",
        "", value,
    )?.to_string()?;
    serde_json::from_str(&json).map_err(|error| AutomationError::Internal(error.to_string()))
}

fn wait(
    page: &mut Page,
    pending: &ProtectedJsObject,
    timeout: Duration,
    closed: &AtomicBool,
    interrupt: &AtomicU64,
    epoch: u64,
) -> Result<(), AutomationError> {
    let started = Instant::now();
    loop {
        page.check_operation()?;
        if interrupt.load(Ordering::Acquire) != epoch {
            return Err(AutomationError::Cancellation);
        }
        if closed.load(Ordering::Acquire) {
            return Err(AutomationError::Closed);
        }
        let state = page.call_native(
            "(_, box) => JSON.stringify({done: box.done, failed: box.failed, error: box.error})", "", pending,
        )?.to_string()?;
        let state: Value = serde_json::from_str(&state)
            .map_err(|error| AutomationError::Internal(error.to_string()))?;
        if state["done"] == true {
            if state["failed"] == true {
                return Err(AutomationError::JavaScript(
                    state["error"].as_str().unwrap_or("Promise rejected").into(),
                ));
            }
            return Ok(());
        }
        if !timeout.is_zero() && started.elapsed() >= timeout {
            return Err(AutomationError::Timeout(timeout));
        }
        if !page.run_one_task()? && !page.advance_to_next_timer() {
            // Nothing is queued: this is where the engine's own deferred work
            // runs, e.g. an asynchronous WebAssembly compilation completing.
            page.pump_engine_jobs();
            let pause = Duration::from_millis(10);
            page.wait_for_work(Some(if timeout.is_zero() {
                pause
            } else {
                timeout.saturating_sub(started.elapsed()).min(pause)
            }));
        }
    }
}

impl From<brimp_jsc::JsException> for AutomationError {
    fn from(error: brimp_jsc::JsException) -> Self {
        Self::JavaScript(error.to_string())
    }
}
