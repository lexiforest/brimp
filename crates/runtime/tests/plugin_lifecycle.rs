use brimp_runtime::runtime::{
    PageOptions,
    native::{Session, SessionOptions},
    plugins::{BridgeValue, Plugin, RealmScope, SessionScope, bundled},
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[test]
fn session_and_realm_resources_have_independent_state_and_ordered_cleanup() {
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let setups = Arc::new(AtomicUsize::new(0));
    let plugin = Plugin::new(
        "counter",
        r#"({global,host}) => {
        global.next = () => host.callSync('next');
        global.sessionValue = () => host.callSync('session');
        return () => host.callSync('jsDispose');
    }"#,
    )
    .with_session_setup(Arc::new({
        let log = log.clone();
        let setups = setups.clone();
        move |context| {
            let serial = setups.fetch_add(1, Ordering::SeqCst) + 1;
            let mut session = SessionScope::default();
            session.sync_handlers.insert(
                "session".into(),
                Arc::new(move |_| Ok(BridgeValue::Number(serial as f64))),
            );
            session.realm_setup = Some(Arc::new({
                let log = log.clone();
                move |context| {
                    let id = context.realm_id;
                    let mut realm = RealmScope::default();
                    // Rc<Cell> proves the resource need not be Send or Sync.
                    let count = Rc::new(Cell::new(0));
                    realm.sync_handlers.insert(
                        "next".into(),
                        Rc::new(move |_| {
                            count.set(count.get() + 1);
                            Ok(BridgeValue::Number(count.get() as f64))
                        }),
                    );
                    let js_log = log.clone();
                    realm.sync_handlers.insert(
                        "jsDispose".into(),
                        Rc::new(move |_| {
                            js_log.lock().unwrap().push(format!("js:{id}"));
                            Ok(BridgeValue::Null)
                        }),
                    );
                    let native_log = log.clone();
                    realm.dispose = Some(Box::new(move || {
                        native_log.lock().unwrap().push(format!("realm:{id}"))
                    }));
                    Ok(realm)
                }
            }));
            let log = log.clone();
            session.dispose = Some(Box::new(move || {
                log.lock()
                    .unwrap()
                    .push(format!("session:{}", context.session_id))
            }));
            Ok(session)
        }
    }));
    let options = SessionOptions {
        plugins: vec![plugin.clone()],
        ..Default::default()
    };
    let first = Session::new(options.clone()).unwrap();
    let second = Session::new(options).unwrap();
    let page_options = PageOptions::builder().plugins(vec![plugin]).build();
    let mut a = first.new_local_page(page_options.clone()).unwrap();
    let b = first.new_local_page(page_options).unwrap();
    assert_eq!(a.eval("next()+next()").unwrap().to_number().unwrap(), 3.);
    assert_eq!(b.eval("next()").unwrap().to_number().unwrap(), 1.);
    assert_eq!(a.eval("sessionValue()").unwrap().to_number().unwrap(), 1.);
    let c = second.new_page().unwrap();
    assert_eq!(c.evaluate("sessionValue()").unwrap(), 2);
    a.load_html(
        "<script>globalThis.initial = next()</script>",
        "https://hooks.test/",
    )
    .unwrap();
    assert_eq!(a.eval("next()").unwrap().to_number().unwrap(), 1.);
    first.close(); // Caller-owned local pages keep session resources alive.
    assert!(
        !log.lock()
            .unwrap()
            .iter()
            .any(|v| v.starts_with("session:"))
    );
    drop(a);
    drop(b);
    second.close();
    second.close();
    let log = log.lock().unwrap();
    assert_eq!(setups.load(Ordering::SeqCst), 2);
    assert_eq!(log.iter().filter(|v| v.starts_with("session:")).count(), 2);
    for (index, entry) in log.iter().enumerate() {
        if let Some(id) = entry.strip_prefix("realm:") {
            assert_eq!(log[index - 1], format!("js:{id}"));
        }
    }
    assert!(log.last().unwrap().starts_with("session:"));
}

#[test]
fn failed_setups_roll_back_in_reverse_order_and_cleanup_panics_are_contained() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let plugins: Vec<_> = (0..3)
        .map(|index| {
            Plugin::new(format!("p{index}"), "() => {}").with_session_setup(Arc::new({
                let log = log.clone();
                move |_| {
                    if index == 2 {
                        return Err("setup failed".into());
                    }
                    let log = log.clone();
                    Ok(SessionScope {
                        dispose: Some(Box::new(move || {
                            log.lock().unwrap().push(index);
                            if index == 1 {
                                panic!("cleanup panic");
                            }
                        })),
                        ..Default::default()
                    })
                }
            }))
        })
        .collect();
    assert!(
        Session::new(SessionOptions {
            plugins,
            ..Default::default()
        })
        .err()
        .unwrap()
        .to_string()
        .contains("setup failed")
    );
    assert_eq!(*log.lock().unwrap(), vec![1, 0]);
    for js_failure in [false, true] {
        log.lock().unwrap().clear();
        let plugins = (0..3)
            .map(|index| {
                Plugin::new(
                    format!("p{index}"),
                    if js_failure && index == 2 {
                        "() => { throw Error('JS setup failed'); }"
                    } else {
                        "() => {}"
                    },
                )
                .with_realm_setup(Arc::new({
                    let log = log.clone();
                    move |_| {
                        if !js_failure && index == 2 {
                            return Err("realm setup failed".into());
                        }
                        let log = log.clone();
                        Ok(RealmScope {
                            dispose: Some(Box::new(move || log.lock().unwrap().push(index))),
                            ..Default::default()
                        })
                    }
                }))
            })
            .collect();
        let session = Session::new(SessionOptions {
            plugins,
            ..Default::default()
        })
        .unwrap();
        assert!(session.new_page().is_err());
        assert_eq!(
            *log.lock().unwrap(),
            if js_failure {
                vec![2, 1, 0]
            } else {
                vec![1, 0]
            }
        );
        session.close();
    }
}

#[test]
fn synchronous_handlers_do_not_dispatch_async_handlers_and_contain_failures() {
    let calls = Arc::new(AtomicUsize::new(0));
    let plugin = Plugin::new("sync", r#"({global,host}) => {
        global.invoke = name => { try { return host.callSync(name); } catch(e) { return String(e); } };
    }"#).with_handler("async", Arc::new({ let calls = calls.clone(); move |call| {
        calls.fetch_add(1, Ordering::SeqCst); call.completion.resolve(BridgeValue::Null);
    }})).with_sync_handler("panic", Arc::new(|_| panic!("private panic")))
    .with_sync_handler("invalid", Arc::new(|_| Ok(BridgeValue::Number(f64::NAN))))
    .with_sync_handler("bytes", Arc::new(|call| {
        assert!(!call.context.is_cancelled());
        Ok(BridgeValue::Binary(vec![1, 2, 255]))
    }));
    let session = Session::new(SessionOptions {
        plugins: vec![plugin],
        ..Default::default()
    })
    .unwrap();
    let page = session.new_page().unwrap();
    assert!(
        page.evaluate("invoke('async')")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("unregistered")
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for name in ["panic", "invalid"] {
        assert_eq!(
            page.evaluate(&format!("invoke('{name}')")).unwrap(),
            "OperationError: The operation failed."
        );
    }
    assert_eq!(
        page.evaluate("Array.from(invoke('bytes'))").unwrap(),
        serde_json::json!([1, 2, 255])
    );
    session.close();
}

#[test]
fn canvas_backend_is_name_independent_and_isolated_between_local_realms() {
    let mut canvas = bundled::canvas(serde_json::json!({}));
    canvas.name = "my-renderer".into();
    let options = PageOptions::builder().plugins(vec![canvas]).build();
    let session = Session::new(SessionOptions {
        plugins: vec![],
        ..Default::default()
    })
    .unwrap();
    let mut a = session.new_local_page(options.clone()).unwrap();
    let b = session.new_local_page(options).unwrap();
    let create = "globalThis.c = document.createElement('canvas'); c.width=c.height=1; globalThis.ctx=c.getContext('2d');";
    a.eval(&format!(
        "{create} ctx.fillStyle='red'; ctx.fillRect(0,0,1,1)"
    ))
    .unwrap();
    b.eval(&format!(
        "{create} ctx.fillStyle='blue'; ctx.fillRect(0,0,1,1)"
    ))
    .unwrap();
    let pixels = "Array.from(ctx.getImageData(0,0,1,1).data).join(',')";
    assert_eq!(a.eval(pixels).unwrap().to_string().unwrap(), "255,0,0,255");
    assert_eq!(b.eval(pixels).unwrap().to_string().unwrap(), "0,0,255,255");
    a.load_html("", "https://canvas.test/").unwrap();
    a.eval(create).unwrap();
    assert_eq!(a.eval(pixels).unwrap().to_string().unwrap(), "0,0,0,0");
    assert_eq!(b.eval(pixels).unwrap().to_string().unwrap(), "0,0,255,255");
}

#[test]
fn session_cleanup_waits_for_cancelled_in_flight_host_work() {
    let disposed = Arc::new(AtomicUsize::new(0));
    let (sender, receiver) = std::sync::mpsc::channel();
    let plugin = Plugin::new(
        "work",
        "({global,host}) => { global.start = () => { host.call('wait').catch(() => {}); }; }",
    )
    .with_session_setup(Arc::new({
        let disposed = disposed.clone();
        move |_| {
            let mut scope = SessionScope::default();
            let sender = sender.clone();
            scope.handlers.insert(
                "wait".into(),
                Arc::new(move |call| sender.send(call).unwrap()),
            );
            let disposed = disposed.clone();
            scope.dispose = Some(Box::new(move || {
                disposed.fetch_add(1, Ordering::SeqCst);
            }));
            Ok(scope)
        }
    }));
    let session = Session::new(SessionOptions {
        plugins: vec![plugin],
        ..Default::default()
    })
    .unwrap();
    let page = session.new_page().unwrap();
    page.evaluate("start(); 0").unwrap();
    let call = receiver
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    session.close();
    assert!(call.context.is_cancelled());
    assert_eq!(disposed.load(Ordering::SeqCst), 0);
    drop(call.context);
    assert_eq!(disposed.load(Ordering::SeqCst), 0);
    call.completion.resolve(BridgeValue::Null);
    assert_eq!(disposed.load(Ordering::SeqCst), 1);
}

#[test]
fn direct_sync_handler_reentry_is_rejected_without_an_adapter_guard() {
    use brimp_runtime::runtime::{AutomationError, native::NativePage};
    let target = Arc::new(Mutex::new(None::<NativePage>));
    let plugin = Plugin::new(
        "reentry",
        "({global,host}) => { global.reenter = () => host.callSync('again'); }",
    )
    .with_sync_handler(
        "again",
        Arc::new({
            let target = target.clone();
            move |_| {
                let page = target.lock().unwrap().as_ref().unwrap().clone();
                Ok(BridgeValue::Boolean(matches!(
                    page.evaluate("1"),
                    Err(AutomationError::Reentry)
                )))
            }
        }),
    );
    let session = Session::new(SessionOptions {
        plugins: vec![plugin],
        ..Default::default()
    })
    .unwrap();
    let page = session.new_page().unwrap();
    *target.lock().unwrap() = Some(page.clone());
    assert_eq!(page.evaluate("reenter()").unwrap(), true);
    session.close();
}
