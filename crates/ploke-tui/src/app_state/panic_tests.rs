//! A panic in a task of the app: the user is told, the database stays as it was, and the app goes on.
//!
//! The panics are planted, see [`crate::parser::planted_panic`]: no source is known that makes the parser panic.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ploke_core::ArcStr;
use ploke_embed::indexer::{IndexStatus, IndexingStatus};
use ploke_llm::response::FunctionCall;
use tempfile::TempDir;
use tokio::sync::{broadcast, mpsc, oneshot};
use uuid::Uuid;

use super::commands::StateCommand;
use super::events::SystemEvent;
use super::{AppState, IndexTargetDir};
use crate::chat_history::MessageKind;
use crate::event_bus::{EventBus, EventBusCaps, EventPriority};
use crate::parser::PLANTED;
use crate::test_utils::mock::create_mock_app_state;
use crate::tools::{Ctx, FunctionMarker, ToolCall, ToolName, process_told};
use crate::{AppEvent, RagEvent};

struct Session {
    folder: TempDir,
    state: Arc<AppState>,
    commands: mpsc::Sender<StateCommand>,
    reports: broadcast::Receiver<IndexingStatus>,
    events: broadcast::Receiver<AppEvent>,
}

impl Session {
    /// A package with the function `one`, indexed.
    async fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(folder.path().join("src")).expect("src");
        let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a manifest");
        let state = Arc::new(create_mock_app_state());
        let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
        let (commands, received) = mpsc::channel(32);
        let (context, _) = mpsc::channel::<RagEvent>(32);
        let reports = event_bus.index_subscriber();
        let events = event_bus.subscribe(EventPriority::Background);
        let manager = super::dispatcher::state_manager(state.clone(), received, event_bus, context);
        tokio::spawn(manager);
        let session = Self {
            folder,
            state,
            commands,
            reports,
            events,
        };
        session.write("pub fn one() {}\n");
        session.index().await;
        session.wait_for("one").await;
        // The rows are there before the package counts as loaded
        while !session
            .state
            .with_system_read(|sys| sys.has_loaded_crates())
            .await
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        session
    }

    fn root(&self) -> &Path {
        self.folder.path()
    }

    fn write(&self, text: &str) {
        std::fs::write(self.root().join("src/lib.rs"), text).expect("a source file");
    }

    fn plant(&self, stage: &str) {
        std::fs::write(self.root().join(PLANTED), stage).expect("planted");
    }

    fn dig_up(&self) {
        std::fs::remove_file(self.root().join(PLANTED)).expect("dug up");
    }

    async fn send(&self, command: StateCommand) {
        let sent = self.commands.send(command).await;
        sent.expect("somebody takes commands");
    }

    async fn index(&self) {
        let target_dir = Some(IndexTargetDir::new(self.root().to_path_buf()));
        self.send(StateCommand::IndexTargetDir {
            target_dir,
            needs_parse: true,
        })
        .await;
    }

    fn functions(&self) -> String {
        let script = "?[name] := *function { name @ 'NOW' } :order name";
        let rows = self.state.db.raw_query(script).expect("functions").rows;
        let names: Vec<_> = rows.iter().filter_map(|row| row[0].get_str()).collect();
        names.join(" ")
    }

    async fn wait_for(&self, functions: &str) {
        for _ in 0..500 {
            if self.functions() == functions {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{} after 10 s, not {functions}", self.functions());
    }

    async fn failure(&mut self) -> String {
        let failed = async {
            loop {
                let report = self.reports.recv().await.expect("a report");
                if let IndexStatus::Failed(detail) = report.status {
                    return detail;
                }
            }
        };
        let failed = tokio::time::timeout(Duration::from_secs(10), failed).await;
        failed.expect("the user is told that indexing failed")
    }

    async fn error(&mut self) -> String {
        let error = async {
            loop {
                if let AppEvent::Error(error) = self.events.recv().await.expect("an event") {
                    return error.message;
                }
            }
        };
        let error = tokio::time::timeout(Duration::from_secs(10), error).await;
        error.expect("the user is told of an error")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_while_parsing_or_storing_is_an_error_and_changes_nothing() {
    let mut session = Session::new().await;
    session.write("pub fn one() {}\npub fn two() {}\n");
    for stage in ["parse", "store"] {
        session.plant(stage);
        session.index().await;
        let detail = session.failure().await;
        assert!(detail.contains(&format!("planted: {stage}")), "{detail}");
        let root = session.root().display().to_string();
        assert!(detail.contains(&root), "{detail}");
        assert_eq!(session.functions(), "one");
        let failure = session
            .state
            .with_system_read(|sys| sys.last_parse_failure().cloned())
            .await;
        assert!(failure.is_some(), "search and edits are refused");
        session.dig_up();
    }
    session.index().await;
    session.wait_for("one two").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_after_the_parse_is_told_too() {
    let mut session = Session::new().await;
    session.plant("index");
    session.index().await;
    let detail = session.failure().await;
    assert!(detail.contains("planted: index"), "{detail}");
    session.dig_up();
    session.write("pub fn three() {}\n");
    session.index().await;
    session.wait_for("three").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panic_in_a_scan_is_told_and_the_next_scan_reads_the_edit() {
    let mut session = Session::new().await;
    session.write("pub fn one() {}\npub fn two() {}\n");
    session.plant("parse");
    let scan = || {
        let (scan_tx, done) = oneshot::channel();
        (StateCommand::ScanForChange { scan_tx }, done)
    };
    let (command, done) = scan();
    session.send(command).await;
    done.await.expect_err("the scan fails");
    let error = session.error().await;
    assert!(error.contains("planted: parse"), "{error}");
    assert_eq!(session.functions(), "one");
    session.dig_up();
    let (command, done) = scan();
    session.send(command).await;
    done.await.expect("the scan ends");
    assert_eq!(session.functions(), "one two");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_panics_is_told_and_the_next_ones_are_taken() {
    let mut session = Session::new().await;
    session
        .send(StateCommand::TestTodo {
            test_name: PLANTED.to_string(),
            message: "in a command".to_string(),
        })
        .await;
    let error = session.error().await;
    assert!(error.contains("planted: in a command"), "{error}");
    assert!(error.contains("TestTodo"), "{error}");
    session
        .send(StateCommand::AddMessageImmediate {
            msg: "still here".to_string(),
            kind: MessageKind::SysInfo,
            new_msg_id: Uuid::new_v4(),
        })
        .await;
    for _ in 0..500 {
        let chat = session.state.chat.0.read().await;
        let mut messages = chat.messages.values();
        if messages.any(|message| message.content == "still here") {
            return;
        }
        drop(chat);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no command is taken any more");
}

/// The model waits for the answer of each tool.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_panics_has_failed() {
    let event_bus = Arc::new(EventBus::new(EventBusCaps::default()));
    let mut events = event_bus.subscribe(EventPriority::Realtime);
    let call_id = ArcStr::from("a call");
    let ctx = Ctx {
        state: Arc::new(create_mock_app_state()),
        event_bus,
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: call_id.clone(),
    };
    let arguments = PLANTED.to_string();
    let tool_call = ToolCall {
        call_id,
        call_type: FunctionMarker,
        function: FunctionCall {
            name: ToolName::NsRead,
            arguments,
        },
        extra_content: None,
    };
    let _ = tokio::spawn(process_told(tool_call, ctx)).await;
    let Ok(AppEvent::System(SystemEvent::ToolCallFailed { error, .. })) = events.try_recv() else {
        panic!("the model is told nothing");
    };
    assert!(error.contains("planted: in a tool"), "{error}");
}
