use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{TrackingHash, file_hash::FileHash};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddingData {
    pub id: Uuid,
    pub name: String,
    pub file_path: PathBuf,
    pub file_hash: FileHash,
    pub start_byte: usize,
    pub end_byte: usize,
    pub node_tracking_hash: TrackingHash,
    pub namespace: Uuid,
}

impl EmbeddingData {
    pub fn builder() -> EmbeddingDataBuilder {
        EmbeddingDataBuilder::default()
    }
}

/// An item with where its text is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ItemText {
    InFile(EmbeddingData),
    Made(MadeItem),
    Docs(ItemDocs),
}

/// The docs of something that search does not show whole: of a file, or of an impl.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemDocs {
    pub id: Uuid,
    /// That of the module, or `Shape for Lamp`.
    pub name: String,
    pub node_tracking_hash: TrackingHash,
    /// The lines of the docs, and below them the impl that they are of, without its items.
    pub text: String,
    pub file_path: PathBuf,
    pub file_hash: FileHash,
    pub namespace: Uuid,
    /// Where the impl starts. A file has none, and neither has an impl that a macro made.
    pub start_byte: Option<usize>,
}

/// An item that a macro call made. No file has its text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MadeItem {
    pub id: Uuid,
    pub name: String,
    pub node_tracking_hash: TrackingHash,
    pub text: String,
    pub call: CallPlace,
}

/// The macro call that stands in a file for what it makes. If that made further calls, it is still this one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallPlace {
    pub id: Uuid,
    /// The macro as written, such as `if_rt` or `a::if_rt`.
    pub path: String,
    /// It is a name in `#[derive(..)]`, not a call with `!`.
    pub is_derive: bool,
    /// Where the text of the item is, if `include!` has brought it. It is not the text of the call then.
    pub included: Option<IncludedPlace>,
    pub file_path: PathBuf,
    pub file_hash: FileHash,
    pub start_byte: usize,
    pub end_byte: usize,
    pub namespace: Uuid,
    pub doubt: Option<CallDoubt>,
}

impl CallPlace {
    pub fn shown(&self) -> String {
        shown_call(&self.path, self.is_derive)
    }

    /// What to edit to change an item that the call made.
    pub fn advice(&self) -> String {
        match (&self.included, self.is_derive) {
            (Some(included), _) => included.advice(),
            (None, true) => format!(
                "To change it, write the impl by hand and take `{}` out of the derive.",
                self.path
            ),
            (None, false) => "To change it, edit that call or the macro.".to_string(),
        }
    }
}

/// A place in a file that `include!` has brought.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncludedPlace {
    pub file_path: PathBuf,
    /// Counted from 1.
    pub line: usize,
    /// The build script wrote the file, so an edit of it is lost.
    pub is_built: bool,
}

impl IncludedPlace {
    pub fn advice(&self) -> String {
        let (line, file) = (self.line, self.file_path.display());
        match self.is_built {
            true => format!(
                "It comes from line {line} of `{file}`, which the build script wrote. \
                 To change it, edit `build.rs` or what that reads."
            ),
            false => {
                format!("It comes from line {line} of `{file}`. To change it, edit that file.")
            }
        }
    }
}

/// A macro call as a reader knows it: `lamps!` or `#[derive(Clone)]`.
pub fn shown_call(path: &str, is_derive: bool) -> String {
    match is_derive {
        true => format!("#[derive({path})]"),
        false => format!("{path}!"),
    }
}

/// Why the items can be others than the compiler makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallDoubt {
    /// Something that was not read can define a macro of the same name: a file, a macro call, what a build script says, or
    /// another version of a package whose macros define some.
    Unread,
    /// The macro is of a package that the build can have in another version.
    OtherVersion,
}

impl ItemText {
    pub fn id(&self) -> Uuid {
        match self {
            Self::InFile(item) => item.id,
            Self::Made(item) => item.id,
            Self::Docs(item) => item.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::InFile(item) => &item.name,
            Self::Made(item) => &item.name,
            Self::Docs(item) => &item.name,
        }
    }

    pub fn tracking_hash(&self) -> TrackingHash {
        match self {
            Self::InFile(item) => item.node_tracking_hash,
            Self::Made(item) => item.node_tracking_hash,
            Self::Docs(item) => item.node_tracking_hash,
        }
    }

    /// Of the file at [`Self::file_path`].
    pub fn file_hash(&self) -> FileHash {
        match self {
            Self::InFile(item) => item.file_hash,
            Self::Made(item) => item.call.file_hash,
            Self::Docs(item) => item.file_hash,
        }
    }

    /// The file with the item, or with the call that made it.
    pub fn file_path(&self) -> &Path {
        match self {
            Self::InFile(item) => &item.file_path,
            Self::Made(item) => &item.call.file_path,
            Self::Docs(item) => &item.file_path,
        }
    }
}

#[derive(Debug, Default)]
pub struct EmbeddingDataBuilder {
    id: Option<Uuid>,
    name: Option<String>,
    file_path: Option<PathBuf>,
    file_hash: Option<FileHash>,
    start_byte: Option<usize>,
    end_byte: Option<usize>,
    node_tracking_hash: Option<TrackingHash>,
    namespace: Option<Uuid>,
}

impl EmbeddingDataBuilder {
    pub fn id(mut self, id: Uuid) -> Self {
        self.id = Some(id);
        self
    }

    pub fn name<S: Into<String>>(mut self, name: S) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn file_path<P: Into<PathBuf>>(mut self, file_path: P) -> Self {
        self.file_path = Some(file_path.into());
        self
    }

    pub fn file_hash(mut self, file_hash: FileHash) -> Self {
        self.file_hash = Some(file_hash);
        self
    }

    pub fn start_byte(mut self, start_byte: usize) -> Self {
        self.start_byte = Some(start_byte);
        self
    }

    pub fn end_byte(mut self, end_byte: usize) -> Self {
        self.end_byte = Some(end_byte);
        self
    }

    pub fn node_tracking_hash(mut self, node_tracking_hash: TrackingHash) -> Self {
        self.node_tracking_hash = Some(node_tracking_hash);
        self
    }

    pub fn namespace(mut self, namespace: Uuid) -> Self {
        self.namespace = Some(namespace);
        self
    }

    pub fn build(self) -> Result<EmbeddingData, EmbeddingDataBuilderError> {
        let id = self.id.unwrap_or_else(Uuid::new_v4);
        let name = self
            .name
            .ok_or(EmbeddingDataBuilderError::MissingField("name"))?;
        let file_path = self
            .file_path
            .ok_or(EmbeddingDataBuilderError::MissingField("file_path"))?;
        let file_hash = self
            .file_hash
            .ok_or(EmbeddingDataBuilderError::MissingField("file_hash"))?;
        let start_byte = self
            .start_byte
            .ok_or(EmbeddingDataBuilderError::MissingField("start_byte"))?;
        let end_byte = self
            .end_byte
            .ok_or(EmbeddingDataBuilderError::MissingField("end_byte"))?;
        let node_tracking_hash =
            self.node_tracking_hash
                .ok_or(EmbeddingDataBuilderError::MissingField(
                    "node_tracking_hash",
                ))?;
        let namespace = self
            .namespace
            .ok_or(EmbeddingDataBuilderError::MissingField("namespace"))?;

        if start_byte >= end_byte {
            return Err(EmbeddingDataBuilderError::InvalidRange);
        }

        if name.is_empty() {
            return Err(EmbeddingDataBuilderError::EmptyName);
        }

        Ok(EmbeddingData {
            id,
            name,
            file_path,
            file_hash,
            start_byte,
            end_byte,
            node_tracking_hash,
            namespace,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EmbeddingDataBuilderError {
    #[error("missing required field: {0}")]
    MissingField(&'static str),
    #[error("start byte must be less than end byte")]
    InvalidRange,
    #[error("name cannot be empty")]
    EmptyName,
}

// TODO: Make these Typed Ids, and put the typed id definitions into ploke-core
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileData {
    /// Uuid is of the owner file-level module
    pub id: Uuid,
    pub namespace: Uuid,
    pub file_hash: FileHash,
    pub file_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangedFileData {
    /// Uuid is of the owner file-level module
    pub id: Uuid,
    pub namespace: Uuid,
    pub old_file_hash: FileHash,
    pub new_file_hash: FileHash,
    pub file_path: PathBuf,
}

impl ChangedFileData {
    pub fn from_file_data(value: FileData, new_file_hash: FileHash) -> Self {
        let FileData {
            id,
            namespace,
            file_hash,
            file_path,
        } = value;
        Self {
            id,
            namespace,
            old_file_hash: file_hash,
            new_file_hash,
            file_path,
        }
    }
}

/// Placeholder structures to be replaced by shared types in ploke-core.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteSnippetData {
    pub id: uuid::Uuid,
    pub name: String,
    pub file_path: PathBuf,
    pub expected_file_hash: FileHash,
    pub start_byte: usize,
    pub end_byte: usize,
    pub replacement: String,
    pub namespace: uuid::Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WriteResult {
    pub new_file_hash: FileHash,
}

impl WriteResult {
    pub fn new(new_file_hash: FileHash) -> Self {
        Self { new_file_hash }
    }
}

// Create-file support (IO-level)
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnExists {
    #[default]
    Error,
    Overwrite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFileData {
    pub id: uuid::Uuid,
    pub name: String,
    pub file_path: PathBuf,
    pub content: String,
    pub namespace: uuid::Uuid,
    #[serde(default)]
    pub on_exists: OnExists,
    #[serde(default)]
    pub create_parents: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateFileResult {
    pub new_file_hash: FileHash,
}
