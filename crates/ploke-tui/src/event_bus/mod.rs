use color_eyre::Result;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::instrument;

use ploke_embed::indexer::{self, IndexStatus};
use tokio::sync::broadcast;

use crate::utils::consts::DBG_EVENTS;
use crate::{AppEvent, INDEXING_FAILURE_CONTAINMENT_NOTE, error::ErrorSeverity};

#[derive(Clone, Copy, Debug)]
pub enum EventPriority {
    Realtime,
    Background,
}

#[derive(Debug, Clone)]
pub struct ErrorEvent {
    pub message: String,
    pub severity: ErrorSeverity,
}

#[derive(Debug)]
pub struct EventBus {
    pub realtime_tx: broadcast::Sender<AppEvent>,
    pub background_tx: broadcast::Sender<AppEvent>,
    error_tx: broadcast::Sender<ErrorEvent>,
    // NOTE: dedicated for indexing manager control
    pub index_tx: Arc<broadcast::Sender<indexer::IndexingStatus>>,
    // NOTE: Dedicated for context control
}

/// Convenience struct to help with the initialization of EventBus
#[derive(Clone, Copy)]
pub struct EventBusCaps {
    realtime_cap: usize,
    background_cap: usize,
    error_cap: usize,
    index_cap: usize,
}

impl Default for EventBusCaps {
    fn default() -> Self {
        Self {
            realtime_cap: 100,
            background_cap: 1000,
            error_cap: 1000,
            index_cap: 1000,
        }
    }
}

pub async fn run_event_bus(event_bus: Arc<EventBus>) -> Result<()> {
    use broadcast::error::RecvError;
    let mut index_rx = event_bus.index_subscriber();
    #[allow(unused_mut)]
    let mut bg_rx = event_bus.background_tx.subscribe();
    // more here?
    let mut started_sent = false;
    let mut last_lag_warn: Option<Instant> = None;
    // Signal readiness to subscribers/tests
    let _ = event_bus.realtime_tx.send(AppEvent::EventBusStarted);
    loop {
        tokio::select! {
            index_event = index_rx.recv() => {
            // let index_event = index_rx.recv().await;
            tracing::trace!("event bus received IndexStatus");
            match index_event {
                Ok(status) => {
                    match status.status {
                        IndexStatus::Running => {
                            if !started_sent {
                                let _ = event_bus.realtime_tx.send(AppEvent::IndexingStarted);
                                started_sent = true;
                            }
                            let _ = event_bus
                                .realtime_tx
                                .send(AppEvent::IndexingProgress(status));
                            continue;
                        }
                        IndexStatus::Completed => {
                            for message in status.errors {
                                event_bus.send(AppEvent::Error(ErrorEvent {
                                    message,
                                    severity: ErrorSeverity::Warning,
                                }));
                            }
                            let result = event_bus.realtime_tx.send(AppEvent::IndexingCompleted);
                            tracing::info!(
                                "event bus sending {:?} with result {:?}",
                                status.status,
                                result
                            );
                            // reset for next run
                            started_sent = false;
                            continue;
                        }
                        IndexStatus::Cancelled => {
                            let _ = event_bus
                                .realtime_tx
                                .send(AppEvent::IndexingCancelled(status));
                            // reset for next run
                            started_sent = false;
                            continue;
                        }
                        IndexStatus::Failed(err) => {
                            let message = format!(
                                "Indexing failed: {}. {}",
                                err, INDEXING_FAILURE_CONTAINMENT_NOTE
                            );
                            tracing::warn!("{}", message);
                            // Temporary containment path: surface the setup failure without
                            // letting the runtime stall or silently time out.
                            event_bus.send(AppEvent::Error(ErrorEvent {
                                message,
                                severity: ErrorSeverity::Warning,
                            }));
                            let _ = event_bus.realtime_tx.send(AppEvent::IndexingFailed);
                            // reset for next run
                            started_sent = false;
                            continue;
                        }
                        _ => {}
                    }
                }
                Err(e) => match e {
                    RecvError::Closed => {
                        tracing::trace!("indexing task event channel closed {}", e.to_string());
                        // break;
                    }
                    RecvError::Lagged(lag) => {
                        let now = Instant::now();
                        let should_emit = last_lag_warn
                            .map(|prev| now.duration_since(prev) >= Duration::from_secs(1))
                            .unwrap_or(true);
                        let msg = format!(
                            "indexing task event channel lagging with {} messages",
                            lag
                        );
                        if should_emit {
                            tracing::warn!("{}", msg);
                            let _ = event_bus
                                .realtime_tx
                                .send(AppEvent::Error(ErrorEvent {
                                    message: msg,
                                    severity: ErrorSeverity::Warning,
                                }));
                            last_lag_warn = Some(now);
                        } else {
                            tracing::debug!("{}", msg);
                        }
                    }
                },
            }
            }
            // };
        };
    }
    // Ok(())
}
impl EventBus {
    pub fn new(b: EventBusCaps) -> Self {
        Self {
            realtime_tx: broadcast::channel(b.realtime_cap).0,
            background_tx: broadcast::channel(b.background_cap).0,
            error_tx: broadcast::channel(b.error_cap).0,
            index_tx: Arc::new(broadcast::channel(b.index_cap).0),
        }
    }

    #[instrument(skip(self, event))]
    pub fn send(&self, event: AppEvent) {
        let priority = event.priority();
        tracing::trace!(target: DBG_EVENTS, "event_priority: {:?}", priority);
        let tx = match priority {
            EventPriority::Realtime => &self.realtime_tx,
            EventPriority::Background => &self.background_tx,
        };
        let _ = tx.send(event); // Ignore receiver count
    }

    pub fn send_error(&self, message: String, severity: ErrorSeverity) {
        let _ = self.error_tx.send(ErrorEvent { message, severity });
    }

    pub fn subscribe(&self, priority: EventPriority) -> broadcast::Receiver<AppEvent> {
        match priority {
            EventPriority::Realtime => self.realtime_tx.subscribe(),
            EventPriority::Background => self.background_tx.subscribe(),
        }
    }

    pub fn index_subscriber(&self) -> broadcast::Receiver<indexer::IndexingStatus> {
        self.index_tx.subscribe()
    }

    pub fn error_subscriber(&self) -> broadcast::Receiver<ErrorEvent> {
        self.error_tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SystemEvent;
    use ploke_core::ArcStr;
    use ploke_core::tool_types::{FunctionMarker, ToolName};
    use ploke_llm::response::{FunctionCall, ToolCall};
    use std::sync::Arc;
    use std::sync::Once;
    use tokio::time::{Duration, timeout};
    use tracing_subscriber::EnvFilter;
    use uuid::Uuid;

    fn init_test_tracing() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            let log_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/reports/tool_call_requested_realtime_trace.log");
            let file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_path);
            if let Ok(file) = file {
                let _ = tracing_subscriber::fmt()
                    .with_env_filter(EnvFilter::from_default_env())
                    .with_writer(file)
                    .try_init();
            }
        });
    }

    #[tokio::test]
    async fn ssot_forwards_indexing_completed_once() {
        let bus = Arc::new(EventBus::new(EventBusCaps::default()));
        let mut rx = bus.realtime_tx.subscribe();
        let bus_clone = Arc::clone(&bus);
        tokio::spawn(async move {
            let _ = run_event_bus(bus_clone).await;
        });

        // Wait for event bus readiness signal instead of sleeping
        timeout(Duration::from_secs(1), async {
            loop {
                match rx.recv().await {
                    Ok(AppEvent::EventBusStarted) => break,
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        })
        .await
        .expect("timeout waiting for EventBusStarted");

        // Inject a single Completed status into the indexing channel
        let _ = bus.index_tx.send(indexer::IndexingStatus {
            status: IndexStatus::Completed,
            recent_processed: 0,
            num_not_proc: 0,
            current_file: None,
            errors: vec![],
        });

        // Expect exactly one IndexingCompleted event
        let ev = timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("timeout waiting for event")
            .expect("realtime channel closed");

        match ev {
            AppEvent::IndexingCompleted => {}
            other => panic!("expected IndexingCompleted, got {:?}", other),
        }

        // No additional IndexingCompleted should be received immediately after
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn ssot_forwards_indexing_failed_once() {
        let bus = Arc::new(EventBus::new(EventBusCaps::default()));
        let mut rx = bus.realtime_tx.subscribe();
        let mut bg_rx = bus.background_tx.subscribe();
        let bus_clone = Arc::clone(&bus);
        tokio::spawn(async move {
            let _ = run_event_bus(bus_clone).await;
        });

        // Wait for event bus readiness signal instead of sleeping
        timeout(Duration::from_secs(1), async {
            loop {
                match rx.recv().await {
                    Ok(AppEvent::EventBusStarted) => break,
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        })
        .await
        .expect("timeout waiting for EventBusStarted");

        // Inject a single Failed status into the indexing channel
        let _ = bus.index_tx.send(indexer::IndexingStatus {
            status: IndexStatus::Failed("boom".to_string()),
            recent_processed: 0,
            num_not_proc: 0,
            current_file: None,
            errors: vec![],
        });

        let error_event = timeout(Duration::from_secs(1), bg_rx.recv())
            .await
            .expect("timeout waiting for background event")
            .expect("background channel closed");

        match error_event {
            AppEvent::Error(error) => {
                assert!(matches!(error.severity, ErrorSeverity::Warning));
                assert!(error.message.contains("Indexing failed: boom"));
                assert!(error.message.contains("before the next release"));
            }
            other => panic!("expected AppEvent::Error, got {:?}", other),
        }

        // Expect exactly one IndexingFailed event
        let ev = timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("timeout waiting for event")
            .expect("realtime channel closed");

        match ev {
            AppEvent::IndexingFailed => {}
            other => panic!("expected IndexingFailed, got {:?}", other),
        }

        // No additional IndexingFailed should be received immediately after
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn tool_call_requested_uses_realtime_channel() {
        init_test_tracing();
        let bus = Arc::new(EventBus::new(EventBusCaps::default()));
        let mut rt_rx = bus.subscribe(EventPriority::Realtime);
        let mut bg_rx = bus.subscribe(EventPriority::Background);
        let request_id = Uuid::new_v4();
        let parent_id = Uuid::new_v4();
        let tool_call = ToolCall {
            call_id: ArcStr::from("tool_call_requested_rt"),
            call_type: FunctionMarker,
            function: FunctionCall {
                name: ToolName::ApplyCodeEdit,
                arguments: "{}".to_string(),
            },
            extra_content: None,
        };

        bus.send(AppEvent::System(SystemEvent::ToolCallRequested {
            tool_call,
            request_id,
            parent_id,
        }));

        let ev = timeout(Duration::from_millis(200), rt_rx.recv())
            .await
            .expect("timeout waiting for ToolCallRequested")
            .expect("realtime channel closed");
        match ev {
            AppEvent::System(SystemEvent::ToolCallRequested { .. }) => {}
            other => panic!("expected ToolCallRequested, got {:?}", other),
        }
        assert!(bg_rx.try_recv().is_err());
    }
}
