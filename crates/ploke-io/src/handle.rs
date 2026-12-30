use crate::write::NsWriteResult;

use super::*;
use ploke_core::{
    CallDoubt, CallPlace, CreateFileData, CreateFileResult, IncludedPlace, ItemDocs, ItemText,
    MadeItem, TrackingHash, WriteResult, WriteSnippetData,
};
use std::time::Instant;

/**
A handle to the IoManager actor.

This is the primary public-facing API. It spawns and communicates with an internal
actor running on a dedicated Tokio runtime thread. Cloneable and cheap to pass.

Typical usage:
- Call `IoManagerHandle::new()` for defaults, or use `IoManagerHandle::builder()` for config.
- Use `get_snippets_batch` to read UTF-8 safe slices with per-request hash verification.
- Use `scan_changes_batch` to recompute hashes and detect changed files.
- Use `write_snippets_batch` to apply atomic edits (splice + fsync + rename).

Notes
- When roots are configured via the builder, all operations enforce absolute paths and
  root containment using the configured symlink policy (default: DenyCrossRoot).
- Shutdown is cooperative; pending operations complete where possible.

Example (builder)
```rust,ignore
use ploke_io::IoManagerHandle;
use ploke_io::path_policy::SymlinkPolicy;

let handle = IoManagerHandle::builder()
    .with_fd_limit(64)
    .with_roots([std::env::current_dir().unwrap()])
    .with_symlink_policy(SymlinkPolicy::DenyCrossRoot)
    .build();
# futures::executor::block_on(async { handle.shutdown().await; });
```
*/
#[derive(Clone, Debug)]
pub struct IoManagerHandle {
    /// Channel sender to send requests to the IoManager
    pub(crate) request_sender: mpsc::Sender<IoManagerMessage>,
    #[cfg(feature = "watcher")]
    pub(crate) events_tx: Option<tokio::sync::broadcast::Sender<FileChangeEvent>>,
}

impl Default for IoManagerHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl IoManagerHandle {
    /// Spawns the IoManager on a dedicated runtime thread and returns a handle.
    ///
    /// The default configuration derives a bounded concurrency limit from the OS soft NOFILE
    /// rlimit with a clamp, and does not configure roots or watcher integration.
    ///
    /// For custom configuration (roots, symlink policy, permits, watcher), use `builder()`.
    ///
    /// Example
    /// ```rust,ignore
    /// let handle = ploke_io::IoManagerHandle::new();
    /// // Use the handle, then shutdown to stop the actor thread.
    /// # futures::executor::block_on(async { handle.shutdown().await; });
    /// ```
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(100);

        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("Failed to build Tokio runtime"); // TODO: Add proper error handling

            rt.block_on(async {
                let manager = IoManager::new(rx);
                manager.run().await;
            });
        });

        Self {
            request_sender: tx,
            #[cfg(feature = "watcher")]
            events_tx: None,
        }
    }

    /// Create a builder to configure IoManager before starting it.
    ///
    /// Builder precedence:
    /// - with_semaphore_permits > env PLOKE_IO_FD_LIMIT (clamped 4..=1024) > soft NOFILE/3 > 50
    /// - roots may be provided to enforce path containment; symlink policy defaults to DenyCrossRoot.
    ///
    /// ```rust,ignore
    /// use ploke_io::path_policy::SymlinkPolicy;
    /// let handle = ploke_io::IoManagerHandle::builder()
    ///     .with_semaphore_permits(32)
    ///     .with_roots([std::env::current_dir().unwrap()])
    ///     .with_symlink_policy(SymlinkPolicy::DenyCrossRoot)
    ///     .build();
    /// # futures::executor::block_on(async { handle.shutdown().await; });
    /// ```
    pub fn builder() -> IoManagerBuilder {
        IoManagerBuilder::default()
    }

    /// Update the configured roots and symlink policy at runtime for the running IoManager.
    ///
    /// Pass `None` to clear roots/policy and disable path scoping enforcement.
    pub async fn update_roots(
        &self,
        roots: Option<Vec<std::path::PathBuf>>,
        policy: Option<crate::path_policy::SymlinkPolicy>,
    ) {
        let _ = self
            .request_sender
            .send(IoManagerMessage::UpdateRoots { roots, policy })
            .await;
    }

    /// Read a batch of UTF-8-safe snippets from files with per-request hash verification.
    ///
    /// - Preserves input order in the returned vector.
    /// - Each item is `Ok(String)` or `Err(ploke_error::Error)`.
    /// - Errors include content mismatches, invalid ranges, parse failures, and path-policy violations.
    ///
    /// ```rust,ignore
    /// use ploke_core::{EmbeddingData, TrackingHash, PROJECT_NAMESPACE_UUID, file_hash::FileHash};
    /// use uuid::Uuid;
    ///
    /// let dir = tempfile::tempdir().unwrap();
    /// let file = dir.path().join("ex.rs");
    /// let src = "fn foo() {}\n";
    /// std::fs::write(&file, src).unwrap();
    /// let file_hash = FileHash::from_bytes(&std::fs::read(&file).unwrap());
    /// let start = src.find("foo").unwrap();
    /// let end = start + "foo".len();
    ///
    /// let req = EmbeddingData {
    ///     id: Uuid::new_v4(),
    ///     name: "n".into(),
    ///     file_path: file.clone(),
    ///     file_hash,
    ///     start_byte: start,
    ///     end_byte: end,
    ///     node_tracking_hash: TrackingHash(Uuid::new_v4()),
    ///     namespace: PROJECT_NAMESPACE_UUID,
    /// };
    ///
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// let handle = ploke_io::IoManagerHandle::new();
    /// let out = handle.get_snippets_batch(vec![req]).await.unwrap();
    /// assert_eq!(out[0].as_ref().unwrap(), "foo");
    /// handle.shutdown().await;
    /// # });
    /// ```
    pub async fn get_snippets_batch(
        &self,
        requests: Vec<EmbeddingData>,
    ) -> Result<Vec<Result<String, PlokeError>>, errors::RecvError> {
        use tracing::{Level, span};
        let tracing_span = span!(Level::TRACE, "get_snippets_batch");
        let _enter = tracing_span.enter();

        let (responder, response_rx) = oneshot::channel();
        let request = IoRequest::ReadSnippetBatch {
            requests,
            responder,
        };
        self.request_sender
            .send(IoManagerMessage::Request(request))
            .await
            .map_err(|_| RecvError::SendError)?;
        response_rx.await.map_err(|_| RecvError::RecvError)
    }

    /// The text of each item, in order: read like [`Self::get_snippets_batch`], or what the macro made.
    pub async fn read_items(
        &self,
        items: Vec<ItemText>,
    ) -> Result<Vec<Result<String, PlokeError>>, errors::RecvError> {
        let in_files = items.iter().filter_map(|item| match item {
            ItemText::InFile(item) => Some(item.clone()),
            ItemText::Made(_) | ItemText::Docs(_) => None,
        });
        let mut read = self
            .get_snippets_batch(in_files.collect())
            .await?
            .into_iter();
        let texts = items.into_iter().map(|item| match item {
            ItemText::InFile(_) => read.next().ok_or(RecvError::RecvError),
            ItemText::Made(item) => Ok(Ok(item.text)),
            ItemText::Docs(item) => Ok(Ok(item.text)),
        });
        texts.collect()
    }

    /// Like [`Self::read_items`], for a reader: above a made item it says which call made it, and above the docs of an
    /// impl where that is. The file is read for that, so these are refused too if their file changed.
    pub async fn show_items(
        &self,
        items: Vec<ItemText>,
    ) -> Result<Vec<Result<String, PlokeError>>, errors::RecvError> {
        let requests = items.iter().map(|item| match item {
            ItemText::InFile(item) => item.clone(),
            ItemText::Made(item) => text_before_call(item),
            ItemText::Docs(item) => text_before_docs(item),
        });
        let read = self.get_snippets_batch(requests.collect()).await?;
        let shown = items.iter().zip(read).map(|(item, read)| match item {
            ItemText::InFile(_) => read,
            ItemText::Made(item) => read.map(|before| {
                let line = line_after(&before);
                format!(
                    "// Made by `{}` in line {line} of this file. {}\n{}{}",
                    item.call.shown(),
                    item.call.advice(),
                    doubt_note(&item.call),
                    item.text
                )
            }),
            ItemText::Docs(item) => read.map(|before| match item.start_byte {
                None => item.text.clone(),
                Some(_) => {
                    let line = line_after(&before);
                    format!("// In line {line} of this file.\n{}", item.text)
                }
            }),
        });
        Ok(shown.collect())
    }

    /// Read and verify the entire file content against an expected FileHash.
    ///
    /// Normalizes the path against configured roots and symlink policy (if set),
    /// reads the file as UTF-8, and compares the hash of its bytes to expected_hash.
    #[tracing::instrument(skip(self))]
    pub async fn read_full_verified(
        &self,
        file_path: std::path::PathBuf,
        expected_hash: FileHash,
        namespace: uuid::Uuid,
    ) -> Result<Result<String, PlokeError>, errors::RecvError> {
        let (responder, response_rx) = oneshot::channel();
        let request = IoRequest::ReadFullVerified {
            file_path,
            expected_hash,
            namespace,
            responder,
        };
        self.request_sender
            .send(IoManagerMessage::Request(request))
            .await
            .map_err(|_| RecvError::SendError)?;
        response_rx.await.map_err(|_| RecvError::RecvError)
    }

    /// Read a workspace file through the IoManager, enforcing root policy and truncation limits.
    pub async fn read_file(
        &self,
        request: ReadFileRequest,
    ) -> Result<Result<ReadFileResponse, PlokeError>, errors::RecvError> {
        let (responder, response_rx) = oneshot::channel();
        let io_request = IoRequest::ReadFile {
            req: request,
            responder,
        };
        self.request_sender
            .send(IoManagerMessage::Request(io_request))
            .await
            .map_err(|_| RecvError::SendError)?;
        response_rx.await.map_err(|_| RecvError::RecvError)
    }

    /// Scan a batch of files for content changes (tracking-hash mismatch).
    ///
    /// Returns `Ok(Ok(Vec<Option<ChangedFileData>>))` on success; the inner vector preserves
    /// input order and uses `Some` for changed files and `None` for unchanged. IO/parse/policy
    /// errors are propagated as `Err(PlokeError)`.
    ///
    /// ```rust,ignore
    /// use ploke_core::{FileData, PROJECT_NAMESPACE_UUID, file_hash::FileHash};
    /// use uuid::Uuid;
    ///
    /// let dir = tempfile::tempdir().unwrap();
    /// let file = dir.path().join("scan.rs");
    /// let initial = "fn a() {}\n";
    /// std::fs::write(&file, initial).unwrap();
    /// let old_hash = FileHash::from_bytes(initial.as_bytes());
    /// let req = FileData { id: Uuid::new_v4(), namespace: PROJECT_NAMESPACE_UUID, file_hash: old_hash, file_path: file.clone() };
    /// std::fs::write(&file, "fn a() { let _ = 1; }\n").unwrap();
    ///
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// let handle = ploke_io::IoManagerHandle::new();
    /// let changed = handle.scan_changes_batch(vec![req]).await.unwrap().unwrap();
    /// assert!(changed[0].is_some());
    /// handle.shutdown().await;
    /// # });
    /// ```
    pub async fn scan_changes_batch(
        &self,
        requests: Vec<FileData>,
    ) -> Result<Result<Vec<Option<ChangedFileData>>, PlokeError>, IoError> {
        let (responder, response_rx) = oneshot::channel();
        let request = IoRequest::ScanChangeBatch {
            requests,
            responder,
        };
        self.request_sender
            .send(IoManagerMessage::Request(request))
            .await
            .map_err(|_| RecvError::SendError)
            .map_err(IoError::from)?;
        response_rx
            .await
            .map_err(|_| RecvError::RecvError)
            .map_err(IoError::from)
    }

    /// Subscribe to debounced file change events (requires `watcher` feature).
    ///
    /// The watcher is enabled via the builder and emits coalesced events with basic precedence
    /// (Removed > Renamed > Created > Modified). See watcher module docs for details.
    ///
    /// ```rust,ignore
    /// // Requires building your handle with the "watcher" feature enabled and roots configured.
    /// // let mut rx = handle.subscribe_file_events();
    /// // let evt = rx.recv().await.unwrap();
    /// // println!("File event: {:?} {:?}", evt.kind, evt.path);
    /// ```
    #[cfg(feature = "watcher")]
    pub fn subscribe_file_events(&self) -> tokio::sync::broadcast::Receiver<FileChangeEvent> {
        self.events_tx
            .as_ref()
            .expect("Watcher not enabled; use IoManagerBuilder::enable_watcher(true)")
            .subscribe()
    }

    /// Write a batch of snippets atomically (splice + fsync + rename).
    ///
    /// - Each write validates the expected file hash before applying changes.
    /// - Paths are normalized against configured roots with symlink policy enforcement.
    /// - Writes to the same file are serialized in-process via an async lock.
    /// - On success (and when the watcher feature is enabled), a Modified event is broadcast.
    ///
    /// ```rust,ignore
    /// use ploke_core::{WriteSnippetData, PROJECT_NAMESPACE_UUID, file_hash::FileHash};
    /// use uuid::Uuid;
    ///
    /// let dir = tempfile::tempdir().unwrap();
    /// let file = dir.path().join("w.rs");
    /// let initial = "fn hello() {}\n";
    /// std::fs::write(&file, initial).unwrap();
    /// let expected = FileHash::from_bytes(initial.as_bytes());
    /// let start = initial.find("hello").unwrap();
    /// let end = start + "hello".len();
    /// let req = WriteSnippetData {
    ///     id: Uuid::new_v4(),
    ///     name: "node".into(),
    ///     file_path: file.clone(),
    ///     expected_file_hash: expected,
    ///     start_byte: start,
    ///     end_byte: end,
    ///     replacement: "goodbye".into(),
    ///     namespace: PROJECT_NAMESPACE_UUID,
    /// };
    ///
    /// # tokio::runtime::Runtime::new().unwrap().block_on(async {
    /// let handle = ploke_io::IoManagerHandle::new();
    /// let out = handle.write_snippets_batch(vec![req]).await.unwrap();
    /// assert!(out[0].is_ok());
    /// handle.shutdown().await;
    /// # });
    /// ```
    pub async fn write_snippets_batch(
        &self,
        requests: Vec<WriteSnippetData>,
    ) -> Result<Vec<Result<WriteResult, PlokeError>>, IoError> {
        let (responder, response_rx) = oneshot::channel();
        let request = IoRequest::WriteSnippetBatch {
            requests,
            responder,
        };
        self.request_sender
            .send(IoManagerMessage::Request(request))
            .await
            .map_err(|_| RecvError::SendError)
            .map_err(IoError::from)?;
        response_rx
            .await
            .map_err(|_| RecvError::RecvError)
            .map_err(IoError::from)
    }

    pub async fn write_batch_ns(
        &self,
        requests: Vec<NsWriteSnippetData>,
    ) -> Result<Vec<Result<NsWriteResult, PlokeError>>, IoError> {
        let request_count = requests.len();
        let started_at = Instant::now();
        tracing::debug!(
            target: "dbg_tools",
            request_count,
            "IoManagerHandle::write_batch_ns sending request"
        );
        let (responder, response_rx) = oneshot::channel();
        let request = IoRequest::NsWriteSnippetBatch {
            requests,
            responder,
        };
        self.request_sender
            .send(IoManagerMessage::Request(request))
            .await
            .map_err(|_| RecvError::SendError)
            .map_err(IoError::from)?;
        let response = response_rx
            .await
            .map_err(|_| RecvError::RecvError)
            .map_err(IoError::from);
        match &response {
            Ok(results) => tracing::debug!(
                target: "dbg_tools",
                request_count,
                result_count = results.len(),
                elapsed_ms = started_at.elapsed().as_millis(),
                "IoManagerHandle::write_batch_ns received response"
            ),
            Err(err) => tracing::debug!(
                target: "dbg_tools",
                request_count,
                elapsed_ms = started_at.elapsed().as_millis(),
                error = %err,
                "IoManagerHandle::write_batch_ns failed"
            ),
        }
        response
    }

    /// Create (or overwrite) a Rust source file atomically, enforcing path policy.
    pub async fn create_file(
        &self,
        request: CreateFileData,
    ) -> Result<Result<CreateFileResult, PlokeError>, IoError> {
        let (responder, response_rx) = oneshot::channel();
        let req = IoRequest::CreateFile { request, responder };
        self.request_sender
            .send(IoManagerMessage::Request(req))
            .await
            .map_err(|_| RecvError::SendError)
            .map_err(IoError::from)?;
        response_rx
            .await
            .map_err(|_| RecvError::RecvError)
            .map_err(IoError::from)
    }

    /// Sends a shutdown signal to the IoManager.
    pub async fn shutdown(&self) {
        let _ = self.request_sender.send(IoManagerMessage::Shutdown).await;
    }
}

fn doubt_note(call: &CallPlace) -> String {
    match call.doubt {
        None => String::new(),
        Some(CallDoubt::OtherTarget) => format!(
            "// In another target or in the tests, `{}!` means something else, so this item can be \
             different there.\n",
            call.path
        ),
        Some(CallDoubt::UnreadFile) => format!(
            "// Not certain: a file that is not read can define another `{}!`.\n",
            call.path
        ),
        Some(CallDoubt::OtherVersion) => format!(
            "// Not certain: no `Cargo.lock` says which version of its package `{}!` is from.\n",
            call.path
        ),
    }
}

/// The line of what comes after this text.
fn line_after(before: &str) -> usize {
    before.matches('\n').count() + 1
}

fn text_before_docs(item: &ItemDocs) -> EmbeddingData {
    EmbeddingData {
        id: item.id,
        name: item.name.clone(),
        file_path: item.file_path.clone(),
        file_hash: item.file_hash,
        start_byte: 0,
        end_byte: item.start_byte.unwrap_or(0),
        node_tracking_hash: item.node_tracking_hash,
        namespace: item.namespace,
    }
}

fn text_before_call(item: &MadeItem) -> EmbeddingData {
    let call = &item.call;
    EmbeddingData {
        id: call.id,
        name: call.path.clone(),
        file_path: call.file_path.clone(),
        file_hash: call.file_hash,
        start_byte: 0,
        end_byte: call.start_byte,
        node_tracking_hash: item.node_tracking_hash,
        namespace: call.namespace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ploke_core::PROJECT_NAMESPACE_UUID;
    use uuid::Uuid;

    #[tokio::test]
    async fn made_items_and_docs_are_shown_with_their_place() {
        let folder = tempfile::tempdir().expect("a folder");
        let file_path = folder.path().join("lib.rs");
        let source = "fn written() {}\n\nlamp!(desk);\n";
        std::fs::write(&file_path, source).expect("lib.rs");
        let file_hash = FileHash::from_bytes(source.as_bytes());
        let written = ItemText::InFile(EmbeddingData {
            id: Uuid::from_u128(1),
            name: "written".to_string(),
            file_path: file_path.clone(),
            file_hash,
            start_byte: 0,
            end_byte: 15,
            node_tracking_hash: TrackingHash(Uuid::nil()),
            namespace: PROJECT_NAMESPACE_UUID,
        });
        let made = ItemText::Made(MadeItem {
            id: Uuid::from_u128(2),
            name: "desk".to_string(),
            node_tracking_hash: TrackingHash(Uuid::nil()),
            text: "fn desk() {}".to_string(),
            call: CallPlace {
                id: Uuid::from_u128(3),
                path: "lamp".to_string(),
                is_derive: false,
                included: None,
                file_path: file_path.clone(),
                file_hash,
                start_byte: 17,
                end_byte: 29,
                namespace: PROJECT_NAMESPACE_UUID,
                doubt: None,
            },
        });
        let mut doubtful = made.clone();
        if let ItemText::Made(item) = &mut doubtful {
            item.call.doubt = Some(CallDoubt::UnreadFile);
        }
        let mut derived = made.clone();
        if let ItemText::Made(item) = &mut derived {
            item.call.path = "Clone".to_string();
            item.call.is_derive = true;
        }
        let mut included = made.clone();
        if let ItemText::Made(item) = &mut included {
            item.call.path = "include".to_string();
            item.call.included = Some(IncludedPlace {
                file_path: "/out/parts.rs".into(),
                line: 7,
                is_built: true,
            });
        }
        let docs = |text: &str, start_byte| {
            ItemText::Docs(ItemDocs {
                id: Uuid::from_u128(4),
                name: "Lamp".to_string(),
                node_tracking_hash: TrackingHash(Uuid::nil()),
                text: text.to_string(),
                file_path: file_path.clone(),
                file_hash,
                namespace: PROJECT_NAMESPACE_UUID,
                start_byte,
            })
        };
        let of_impl = docs("/// Glows.\nimpl Lamp", Some(17));
        let of_file = docs("//! Lamps.", None);
        let made_ones = [made.clone(), written.clone(), doubtful, derived, included];
        let items = [made_ones.as_slice(), &[of_impl, of_file]].concat();
        let io = IoManagerHandle::new();
        let texts = |read: Vec<Result<String, PlokeError>>| {
            let read = read.into_iter().collect::<Result<Vec<_>, _>>();
            read.expect("the texts")
        };

        let read = io.read_items(items.clone()).await.expect("an answer");
        assert_eq!(
            texts(read),
            [
                "fn desk() {}",
                "fn written() {}",
                "fn desk() {}",
                "fn desk() {}",
                "fn desk() {}",
                "/// Glows.\nimpl Lamp",
                "//! Lamps."
            ]
        );
        let shown = io.show_items(items.clone()).await.expect("an answer");
        let note = "// Made by `lamp!` in line 3 of this file. To change it, edit that call or the macro.\n";
        let doubt = "// Not certain: a file that is not read can define another `lamp!`.\n";
        let derive = "// Made by `#[derive(Clone)]` in line 3 of this file. \
             To change it, write the impl by hand and take `Clone` out of the derive.\n";
        let built = "// Made by `include!` in line 3 of this file. It comes from line 7 of `/out/parts.rs`, \
             which the build script wrote. To change it, edit `build.rs` or what that reads.\n";
        let expected = [
            format!("{note}fn desk() {{}}"),
            "fn written() {}".to_string(),
            format!("{note}{doubt}fn desk() {{}}"),
            format!("{derive}fn desk() {{}}"),
            format!("{built}fn desk() {{}}"),
            "// In line 3 of this file.\n/// Glows.\nimpl Lamp".to_string(),
            "//! Lamps.".to_string(),
        ];
        assert_eq!(texts(shown), expected);

        std::fs::write(&file_path, "\nlamp!(desk);\n").expect("lib.rs");
        let shown = io.show_items(items).await.expect("an answer");
        assert!(shown.iter().all(|item| item.is_err()), "{shown:?}");
        io.shutdown().await;
    }
}
