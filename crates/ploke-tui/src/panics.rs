//! What the app does with a panic: only one of the thread that runs the app ends it. Any other ends a task, which the
//! user has to be told.

use std::future::Future;
use std::panic::{AssertUnwindSafe, PanicHookInfo};
use std::thread::ThreadId;

use futures::FutureExt as _;
use ploke_core::panics::panic_text;
use tokio::task::JoinHandle;

use crate::error::ErrorSeverity;

/// Starts a task. If it panics, the user is told that `what` stopped, and whoever waits for the task gets the panic.
///
/// Every task of the app that nobody waits for starts here.
pub fn spawn_told<F>(what: impl Into<String>, task: F) -> JoinHandle<F::Output>
where
    F: Future<Output: Send> + Send + 'static,
{
    let what = what.into();
    tokio::spawn(async move {
        match AssertUnwindSafe(task).catch_unwind().await {
            Ok(output) => output,
            Err(payload) => {
                let message = stopped(&what, panic_text(&*payload));
                crate::emit_error_event(message, ErrorSeverity::Error).await;
                std::panic::resume_unwind(payload)
            }
        }
    })
}

pub(crate) fn stopped(what: &str, text: &str) -> String {
    format!("{what} stopped because of a fault in ploke: {text}")
}

/// The hook of the app. `app` is the thread that runs it: a panic there ends the app, so the terminal is put back with
/// `restore`, and `print` shows the panic. Any other thread leaves the screen alone and writes to the log.
pub fn hook(
    app: ThreadId,
    restore: impl Fn() + Send + Sync + 'static,
    print: impl Fn(&PanicHookInfo<'_>) + Send + Sync + 'static,
) -> impl Fn(&PanicHookInfo<'_>) + Send + Sync + 'static {
    move |info| {
        tracing::error!("{info}");
        if std::thread::current().id() == app {
            restore();
            print(info);
        }
    }
}
