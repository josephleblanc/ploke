use std::borrow::Cow;
use std::ops::Range;
use std::path::PathBuf;

use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use ploke_core::file_hash::FileHash;
use ploke_mbe::KnownMacro;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.
use crate::parser::bodies::{BlockKey, BodyOwnerId, DefnScope};

// --- Macro Node ---

// Removed the macro invocation for MacroNodeInfo

// Represents a macro definition
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct MacroNode {
    #[expected(skip = "made again from the path of the row, and used to find the node")]
    pub id: MacroNodeId, // Use typed ID
    pub name: String,
    #[expected(text)]
    pub span: ItemSpan,
    pub visibility: VisibilityKind,
    pub kind: MacroKind,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub body: Option<String>,
    #[expected(hash)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

/// A macro call where an item could stand or in the place of a type of an item, or an entry of a `#[derive(..)]` or an
/// attribute macro on one.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct MacroCall {
    pub id: MacroCallNodeId,
    /// The macro, as written: `["std", "thread_local"]`.
    pub path: Vec<String>,
    pub place: CallPlace,
    /// The whole call. Of a derive its name, and of an attribute what is in its brackets. An attribute without a node
    /// has the item with it.
    pub span: ItemSpan,
    pub cfgs: Vec<String>,
    /// The call that made this one.
    pub outer: Option<MacroCallNodeId>,
    /// Of a `name!(..)` among items: whether `impl` stands in the brackets, or a call of a macro that is not one of `std`. That
    /// is so too if ploke has the rules of that macro, as it does not expand it there. Of a derive or an attribute: whether
    /// there can be one in what the macro is given beside the code that ploke reads.
    pub has_impl: bool,
    /// Of a `name!(..)` among items: the names that `thread_local!` makes of what stands in the brackets. `None` if that macro
    /// would not take it.
    pub statics: Option<Vec<LocalStatic>>,
    /// Of a derive or an attribute: whether the macro is sure to have the source that was compared with what ploke knows of it, and
    /// so has all that it uses. See `Packages::is_compared`.
    pub is_compared: bool,
    /// What the name means at this place, if ploke has read it.
    pub definition: Option<UsedMacro>,
    /// The package that has the definition, if it is another one, with the version that was read:
    /// `bitflags 2.9.1`.
    pub package: Option<String>,
    /// The file that the call brings in, if it is an `include!`.
    pub included: Option<IncludedFile>,
    /// What the call made: always for a type, and for items if some of it is not in the file.
    pub made_text: Option<String>,
    /// Which pieces of `made_text` stand in the call that is written in the file.
    pub written: Vec<WrittenPiece>,
    pub outcome: CallOutcome,
}

/// What a macro call stands for.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum CallPlace {
    /// `name!`: items that belong to this.
    Items(MacroCallOwner),
    /// `name!`: a type.
    Type {
        owner: TypeOwner,
        /// The type that the call makes. `None` if the call is not expanded: the type is then the call itself.
        made: Option<OrdinaryTypeUseId>,
    },
    /// An entry of `#[derive(..)]`: impls beside the item. rustc refuses it if the item is not a type.
    Derive {
        owner: MacroCallOwner,
        /// The item that it is on. The impls follow from it. `None` as below.
        on: Option<AttributeInputId>,
    },
    /// `#[name(..)]`: what replaces the item. Nobody but the macro knows what that is, and the node is the item as it is
    /// written.
    Attribute {
        owner: MacroCallOwner,
        /// `None`: there is no node. That is so for an `extern` block, for another macro call, and for an item whose
        /// name occurs twice until the macro gives it another one.
        on: Option<AttributeInputId>,
        /// Its place among the attributes of the node.
        index: usize,
    },
}

impl CallPlace {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Items(_) => "Items",
            Self::Type { .. } => "Type",
            Self::Derive { .. } => "Derive",
            Self::Attribute { .. } => "Attribute",
        }
    }

    /// The item that has the derive or the attribute.
    pub fn on(self) -> Option<AttributeInputId> {
        match self {
            Self::Derive { on, .. } | Self::Attribute { on, .. } => on,
            Self::Items(_) | Self::Type { .. } => None,
        }
    }

    /// The item that has the derive.
    pub fn derives_on(self) -> Option<AttributeInputId> {
        match self {
            Self::Derive { on, .. } => on,
            Self::Items(_) | Self::Type { .. } | Self::Attribute { .. } => None,
        }
    }

    /// The item that has the attribute.
    pub fn attribute_on(self) -> Option<AttributeInputId> {
        match self {
            Self::Attribute { on, .. } => on,
            Self::Items(_) | Self::Type { .. } | Self::Derive { .. } => None,
        }
    }
}

/// The narrowest item that has a type: not the field or the parameter.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeOwner {
    Item(PrimaryNodeId),
    /// A method, const or type of an impl or a trait.
    AssocItem(AssociatedItemNodeId),
}

impl TypeOwner {
    pub(crate) fn in_scope(scope: DefnScope) -> Self {
        let owner = match scope {
            DefnScope::Item(id) => return Self::Item(id),
            DefnScope::Code(block) => block.owner,
        };
        match owner {
            BodyOwnerId::Function(id) => Self::Item(id.into()),
            BodyOwnerId::Const(id) => Self::Item(id.into()),
            BodyOwnerId::Static(id) => Self::Item(id.into()),
            BodyOwnerId::Macro(id) => Self::Item(id.into()),
            BodyOwnerId::Method(id) => Self::AssocItem(id.into()),
            BodyOwnerId::AssocConst(id) => Self::AssocItem(id.into()),
        }
    }
}

impl From<TypeOwner> for AnyNodeId {
    fn from(owner: TypeOwner) -> Self {
        match owner {
            TypeOwner::Item(id) => id.into(),
            TypeOwner::AssocItem(id) => id.into(),
        }
    }
}

impl MacroCall {
    /// What the macro makes, if ploke knows it. `None`: it can be anything, as also the user can write an impl into the
    /// attribute.
    pub fn known_macro(&self) -> Option<&'static KnownMacro> {
        let CallOutcome::Gap(CallGap::Procedural { package, name }) = &self.outcome else {
            return None;
        };
        self.place
            .on()
            .filter(|_| self.is_compared && !self.has_impl)?;
        KnownMacro::find(package, name)
    }

    /// Whether it is on a function or method that others see as it is written: the macro only changes the code in the braces, and
    /// makes nothing beside it.
    pub fn keeps_signature(&self) -> bool {
        let on = self.place.attribute_on();
        let is_on_code = matches!(
            on,
            Some(AttributeInputId::Function(_) | AttributeInputId::Method(_))
        );
        is_on_code
            && self
                .known_macro()
                .is_some_and(|known| known.keeps_signature)
    }

    /// Of a derive whose impls ploke makes by rules: whether the user may have written another one into its attributes. The rules
    /// leave out the code there.
    pub fn leaves_out_impl(&self) -> bool {
        let is_made = !matches!(self.outcome, CallOutcome::Gap(_));
        let is_derive = matches!(self.place, CallPlace::Derive { .. });
        is_made && is_derive && self.package.is_some() && self.has_impl
    }

    /// What the made items belong to, or the item that has the type.
    pub fn owner(&self) -> AnyNodeId {
        match self.place {
            CallPlace::Items(owner)
            | CallPlace::Derive { owner, .. }
            | CallPlace::Attribute { owner, .. } => owner.into(),
            CallPlace::Type { owner, .. } => owner.into(),
        }
    }
}

/// The `macro_rules!` that a call uses.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct UsedMacro {
    pub id: MacroNodeId,
    /// Its `tracking_hash` when the call was expanded.
    pub hash: TrackingHash,
    /// The folder of the package that has it.
    pub root: PathBuf,
    /// Where it is written, or the outermost call that made it.
    pub file: ReadFile,
}

/// A file as it was when it was read.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ReadFile {
    pub path: PathBuf,
    pub hash: FileHash,
}

/// The file of an `include!`, as it was when the call was expanded.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct IncludedFile {
    pub path: PathBuf,
    /// `None` if there was no such file.
    pub hash: Option<FileHash>,
    /// Which line of the file each byte of the `made_text` is from: the first byte of each line that has some, and
    /// the number of the line, from 1. The text has the tokens of the file, not its spaces and comments.
    pub lines: Vec<(usize, usize)>,
}

/// Bytes of a made text, and those of the file that they come from.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct WrittenPiece {
    pub made: Range<usize>,
    pub file: Range<usize>,
}

/// What became of a macro call.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub enum CallOutcome {
    /// What it makes is in the graph, but for the items in `CodeGraph::unread_items`.
    Expanded,
    Gap(CallGap),
    /// Between the call and the definition above it is a `#[macro_use]` file that is not read. If that defines
    /// a macro of the same name, the items are not the right ones. Or the definition itself is not certain: a macro of a
    /// guessed version made it, or only a build script could say whether it is there.
    ExpandedUnsure,
    /// No `Cargo.lock` names the version of the package that has the macro, or the one that it names is not on
    /// disk. The items are those of the highest version on disk that the manifest takes. Or the version is right,
    /// but a package that is not on disk can ask it for more features, and then the macro can be another one.
    ExpandedVersionGuess,
}

impl CallOutcome {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Expanded => "Expanded",
            Self::Gap(_) => "Gap",
            Self::ExpandedUnsure => "ExpandedUnsure",
            Self::ExpandedVersionGuess => "ExpandedVersionGuess",
        }
    }
}

/// What tells more about a [`CallGap`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GapDetail<'a> {
    /// The package that is meant.
    pub package: Option<&'a str>,
    /// The name in the package, the error or the limit.
    pub detail: Option<Cow<'a, str>>,
}

impl CallGap {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::TurnedOff => "TurnedOff",
            Self::NotReached => "NotReached",
            Self::Circular => "Circular",
            Self::NotFound => "NotFound",
            Self::OtherPackage(_) => "OtherPackage",
            Self::NotOnDisk(_) => "NotOnDisk",
            Self::NotInPackage(_) => "NotInPackage",
            Self::Unreadable { .. } => "Unreadable",
            Self::Procedural { .. } => "Procedural",
            Self::BuiltIn(_) => "BuiltIn",
            Self::Late => "Late",
            Self::Definition(_) => "Definition",
            Self::Call(_) => "Call",
            Self::Derive(_) => "Derive",
            Self::Items(_) => "Items",
            Self::Type(_) => "Type",
            Self::Include(_) => "Include",
            Self::BuildScript(_) => "BuildScript",
            Self::TooDeep(_) => "TooDeep",
            Self::TooLarge(_) => "TooLarge",
        }
    }

    /// The gap that [`Self::kind_str`] and [`Self::detail`] describe. `None` if they do not fit each other.
    pub fn from_parts(kind: &str, package: Option<&str>, detail: Option<&str>) -> Option<Self> {
        let package = package.map(str::to_string);
        let detail = detail.map(str::to_string);
        let limit = || detail.as_ref()?.parse().ok();
        Some(match kind {
            "TurnedOff" => Self::TurnedOff,
            "NotReached" => Self::NotReached,
            "Circular" => Self::Circular,
            "NotFound" => Self::NotFound,
            "OtherPackage" => Self::OtherPackage(package?),
            "NotOnDisk" => Self::NotOnDisk(package?),
            "NotInPackage" => Self::NotInPackage(package?),
            "Unreadable" => Self::Unreadable {
                package: package?,
                error: detail?,
            },
            "Procedural" => Self::Procedural {
                package: package?,
                name: detail?,
            },
            "BuiltIn" => Self::BuiltIn(detail?),
            "Late" => Self::Late,
            "Definition" => Self::Definition(detail?),
            "Call" => Self::Call(detail?),
            "Derive" => Self::Derive(detail?),
            "Items" => Self::Items(detail?),
            "Type" => Self::Type(detail?),
            "Include" => Self::Include(detail?),
            "BuildScript" => Self::BuildScript(detail?),
            "TooDeep" => Self::TooDeep(limit()?),
            "TooLarge" => Self::TooLarge(limit()?),
            _ => return None,
        })
    }

    pub fn detail(&self) -> GapDetail<'_> {
        let (package, detail) = match self {
            Self::TurnedOff | Self::NotReached | Self::Circular | Self::NotFound | Self::Late => {
                (None, None)
            }
            Self::OtherPackage(package)
            | Self::NotOnDisk(package)
            | Self::NotInPackage(package) => (Some(package.as_str()), None),
            Self::Procedural { package, name } => (Some(package.as_str()), Some(name.into())),
            Self::Unreadable { package, error } => (Some(package.as_str()), Some(error.into())),
            Self::BuiltIn(error)
            | Self::Definition(error)
            | Self::Call(error)
            | Self::Derive(error)
            | Self::Items(error)
            | Self::Type(error)
            | Self::Include(error)
            | Self::BuildScript(error) => (None, Some(error.into())),
            Self::TooDeep(limit) | Self::TooLarge(limit) => (None, Some(limit.to_string().into())),
        };
        GapDetail { package, detail }
    }
}

/// Why what a macro call makes is not in the graph.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallGap {
    #[error("macro calls are not expanded in this build of ploke")]
    TurnedOff,
    #[error("no target of the package leads to the file")]
    NotReached,
    #[error("files of the package wait for the macros of each other")]
    Circular,
    #[error("no macro with this name is in scope")]
    NotFound,
    #[error("the macro is from the package `{0}`, which is not read")]
    OtherPackage(String),
    #[error("the source of the package `{0}`, which can have the macro, is not on disk")]
    NotOnDisk(String),
    #[error("the package `{0}` has no macro with this name")]
    NotInPackage(String),
    /// The manifest, or a file that can have the macro.
    #[error("the package `{package}`, which can have the macro, cannot be read: {error}")]
    Unreadable { package: String, error: String },
    #[error("what `#[{0}]`, an attribute of rustc, does to this is not known")]
    BuiltIn(String),
    /// Only running it would tell what it makes, and no record of a build says it for this call.
    #[error("the output of `{name}`, a procedural macro of the package `{package}`, is not known")]
    Procedural { package: String, name: String },
    #[error("the macro is made by a call that waits for this one")]
    Late,
    #[error("the definition of the macro cannot be read: {0}")]
    Definition(String),
    #[error("the call does not fit the macro: {0}")]
    Call(String),
    #[error("the derive makes no impl: {0}")]
    Derive(String),
    #[error("what the macro makes is not a list of items: {0}")]
    Items(String),
    #[error("what the macro makes is not a type: {0}")]
    Type(String),
    #[error("the file that is included cannot be read: {0}")]
    Include(String),
    #[error("the file that is included is one that the build script writes: {0}")]
    BuildScript(String),
    #[error("more than {0} calls inside of each other")]
    TooDeep(usize),
    #[error("one call in the file makes more than {0} tokens")]
    TooLarge(usize),
}

/// Where the items that a macro call defines belong.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacroCallOwner {
    Module(ModuleNodeId),
    Impl(ImplNodeId),
    Trait(TraitNodeId),
    /// The call is in the block of a const or static.
    Initializer(InitializerId),
    /// The call is in another block in code whose items are in the graph.
    Code(BlockKey),
}

impl MacroCallOwner {
    /// The narrowest item around a macro call, if the call is in the place of an item there.
    pub(crate) fn in_scope(scope: DefnScope) -> Option<Self> {
        let scope = match scope {
            DefnScope::Item(id) => id,
            DefnScope::Code(block) => return Some(Self::Code(block)),
        };
        match scope {
            PrimaryNodeId::Module(id) => Some(Self::Module(id)),
            PrimaryNodeId::Impl(id) => Some(Self::Impl(id)),
            PrimaryNodeId::Trait(id) => Some(Self::Trait(id)),
            _ => InitializerId::try_from(scope).ok().map(Self::Initializer),
        }
    }
}

impl From<MacroCallOwner> for AnyNodeId {
    fn from(owner: MacroCallOwner) -> Self {
        match owner {
            MacroCallOwner::Module(id) => id.into(),
            MacroCallOwner::Impl(id) => id.into(),
            MacroCallOwner::Trait(id) => id.into(),
            MacroCallOwner::Initializer(id) => PrimaryNodeId::from(id).into(),
            MacroCallOwner::Code(block) => block.owner.into(),
        }
    }
}

impl MacroNode {
    /// Returns the typed ID for this macro node.
    pub fn macro_id(&self) -> MacroNodeId {
        self.id
    }

    /// Whether this is a `macro_rules!` with `#[macro_export]`, which makes it an item of the root of its crate.
    pub fn is_exported(&self) -> bool {
        self.kind == MacroKind::DeclarativeMacro && self.visibility == VisibilityKind::Public
    }

    /// The name by which other crates use the macro. For a derive that is `Name` in `#[proc_macro_derive(Name, ..)]`, and
    /// not the name of its function. `None` if the attribute has no name, which rustc refuses.
    pub fn name_for_users(&self) -> Option<&str> {
        let MacroKind::ProcedureMacro {
            kind: ProcMacroKind::Derive,
        } = self.kind
        else {
            return Some(&self.name);
        };
        let mut attributes = self.attributes.iter();
        let derive = attributes.find(|attribute| attribute.name == "proc_macro_derive")?;
        derive.args.first().map(String::as_str)
    }

    /// Of a derive: the attributes that it reads, from `#[proc_macro_derive(Name, attributes(..))]`.
    pub fn derive_helpers(&self) -> Vec<String> {
        let attributes = self.attributes.iter();
        let derives = attributes.filter(|attribute| attribute.name == "proc_macro_derive");
        let lists = derives.flat_map(|derive| derive.args.iter().skip(1));
        let lists = lists.filter_map(|list| {
            let names = list.strip_prefix("attributes")?.trim();
            names.strip_prefix('(')?.strip_suffix(')')
        });
        let names = lists.flat_map(|names| names.split(','));
        let names = names.map(|name| name.trim().trim_start_matches("r#").to_string());
        names.filter(|name| !name.is_empty()).collect()
    }
}

impl GraphNode for MacroNode {
    fn any_id(&self) -> AnyNodeId {
        self.id.into() // Return base NodeId
    }
    fn visibility(&self) -> &VisibilityKind {
        &self.visibility
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn cfgs(&self) -> &[String] {
        &self.cfgs // Simply return a slice reference to the stored cfgs
    }

    fn as_macro(&self) -> Option<&MacroNode> {
        Some(self)
    }
}

impl HasAttributes for MacroNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}

// Removed MacroRuleNode for now (complex to implement)

// Different kinds of macros
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub enum MacroKind {
    DeclarativeMacro,
    ProcedureMacro { kind: ProcMacroKind },
}

// Different kinds of procedural macros
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub enum ProcMacroKind {
    Derive,
    Attribute,
    Function,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_is_the_same_after_storing() {
        let text = || "a text".to_string();
        let gaps = [
            CallGap::TurnedOff,
            CallGap::NotReached,
            CallGap::Circular,
            CallGap::NotFound,
            CallGap::OtherPackage(text()),
            CallGap::NotOnDisk(text()),
            CallGap::NotInPackage(text()),
            CallGap::Unreadable {
                package: text(),
                error: "an error".to_string(),
            },
            CallGap::Procedural {
                package: text(),
                name: "a name".to_string(),
            },
            CallGap::BuiltIn(text()),
            CallGap::Late,
            CallGap::Definition(text()),
            CallGap::Call(text()),
            CallGap::Derive(text()),
            CallGap::Items(text()),
            CallGap::Type(text()),
            CallGap::Include(text()),
            CallGap::BuildScript(text()),
            CallGap::TooDeep(1),
            CallGap::TooLarge(2),
        ];
        for gap in gaps {
            // A new cause does not compile here. Add it to the list above too.
            match &gap {
                CallGap::TurnedOff
                | CallGap::NotReached
                | CallGap::Circular
                | CallGap::NotFound
                | CallGap::OtherPackage(_)
                | CallGap::NotOnDisk(_)
                | CallGap::NotInPackage(_)
                | CallGap::Unreadable { .. }
                | CallGap::Procedural { .. }
                | CallGap::BuiltIn(_)
                | CallGap::Late
                | CallGap::Definition(_)
                | CallGap::Call(_)
                | CallGap::Derive(_)
                | CallGap::Items(_)
                | CallGap::Type(_)
                | CallGap::Include(_)
                | CallGap::BuildScript(_)
                | CallGap::TooDeep(_)
                | CallGap::TooLarge(_) => {}
            }
            let GapDetail { package, detail } = gap.detail();
            let read = CallGap::from_parts(gap.kind_str(), package, detail.as_deref());
            assert_eq!(read, Some(gap));
        }
        assert_eq!(CallGap::from_parts("OtherPackage", None, None), None);
    }
}
