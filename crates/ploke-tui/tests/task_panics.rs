//! The hook for panics and the bus for errors are global, so these tests have a process of their own.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ploke_tui::event_bus::{EventBus, EventBusCaps, EventPriority};
use ploke_tui::panics::{hook, spawn_told};
use ploke_tui::{AppEvent, set_global_event_bus};

#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_panics_is_told_and_leaves_the_terminal_alone() {
    static RESTORED: AtomicUsize = AtomicUsize::new(0);
    static PRINTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let print = |info: &std::panic::PanicHookInfo<'_>| {
        PRINTED.lock().expect("printed").push(info.to_string());
    };
    let restore = || {
        RESTORED.fetch_add(1, Ordering::SeqCst);
    };
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(hook(std::thread::current().id(), restore, print)));

    let bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let mut events = bus.subscribe(EventPriority::Background);
    set_global_event_bus(bus).await;
    let task = spawn_told("The lamp", async { panic!("no light") });
    let error: tokio::task::JoinError = task.await.map(|()| ()).expect_err("the task panics");
    assert!(error.is_panic(), "whoever waits for it gets the panic");
    let event = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
    let Ok(Ok(AppEvent::Error(error))) = event else {
        panic!("{event:?}");
    };
    assert!(
        error.message.contains("The lamp stopped"),
        "{}",
        error.message
    );
    assert!(error.message.contains("no light"), "{}", error.message);
    assert_eq!(RESTORED.load(Ordering::SeqCst), 0);
    assert_eq!(*PRINTED.lock().expect("printed"), Vec::<String>::new());

    // One of the thread that runs the app ends the app
    let _ = std::panic::catch_unwind(|| panic!("the end"));
    std::panic::set_hook(before);
    assert_eq!(RESTORED.load(Ordering::SeqCst), 1);
    let printed = PRINTED.lock().expect("printed").join("\n");
    assert!(printed.contains("the end"), "{printed}");
}
