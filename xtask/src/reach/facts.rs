//! What each piece of code can run, and what is not known of it. The check knows the code only through [`Facts`].

use std::sync::Arc;

use ploke_core::Answer;

use super::c_names::CNames;
use super::closures::Number;

/// All code that can run, also code that nobody could read. Whatever is missing here cannot be reported as open, so each source
/// of facts has to add a piece with a gap for it.
#[derive(Debug)]
pub struct Facts {
    pub pieces: Vec<Piece>,
    /// Which packages give the linker a name. With one, no piece is clear.
    pub c_names: Arc<CNames>,
    /// Functions under a `cfg` that is off. Nothing is known about them.
    pub switched_off: usize,
    /// What to say about lines of the list that lead to no item here.
    pub list_notes: Vec<String>,
}

/// The number of a piece in [`Facts::pieces`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PieceId(pub u32);

impl PieceId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug)]
pub struct Piece {
    pub kind: PieceKind,
    pub package: String,
    /// `ploke_db::database::Database::raw_query`, `<ploke_db::Lamp as Drop>::drop`, or `..::{closure}`.
    pub path: String,
    pub file: String,
    pub line: usize,
    pub is_test: bool,
    /// For a closure: which one of its function.
    pub closure: Option<Number>,
    /// Whether its own code has something like `a + b` on numbers, which can panic. Macros, methods and `x[i]` have a gap anyway.
    pub can_panic: bool,
    /// What is refused in its own text, each kind once. Outside of protected code one of these makes it `forbidden`.
    pub refusals: Vec<Refusal>,
    pub runs: Answer<Vec<Step>, Gap>,
}

impl Piece {
    /// Whether it is among the functions that the report ranks reasons by: written by someone, and not a test.
    pub fn is_counted(&self) -> bool {
        use PieceKind::*;
        !self.is_test && matches!(self.kind, Function | Method | Closure | Value | ProcMacro)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PieceKind {
    Function,
    Method,
    Closure,
    /// A const or static, free or in an impl.
    Value,
    /// The function of a procedural macro.
    ProcMacro,
    /// `extern { fn .. }`
    Foreign,
    /// A method that a derive made.
    Derived,
    /// A macro call in the place of an item that is not expanded.
    ItemMacro,
    BuildScript,
    /// An item without code that is refused as written: an `unsafe impl`, an `unsafe trait`, an `extern` block, or an item that has
    /// one of the attributes of [`Unsafe`].
    Item,
}

impl PieceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Function => "functions",
            Self::Method => "methods",
            Self::Closure => "closures",
            Self::Value => "consts and statics",
            Self::ProcMacro => "procedural macros",
            Self::Foreign => "foreign functions",
            Self::Derived => "derived methods",
            Self::ItemMacro => "macro calls as items",
            Self::BuildScript => "build scripts",
            Self::Item => "items",
        }
    }
}

/// What is refused in editable code. rustc refuses, with the lint `unsafe_code` (`rustc_lint/src/builtin.rs`, `UnsafeCode`) and with
/// `rustc_attr_parsing/src/safety.rs` for the attributes: `Block`, `Fn`, `Impl`, `Trait`, `UnsafeExtern`, `Asm`, `Attribute`,
/// `AllowInternalUnsafe`, and `NoMangle`, `ExportName`, `LinkSection` and `Naked` written bare. `Extern` without the word is the rule
/// of the owner, as editions before 2024 take it; the others change what runs or is linked. None of it is a gap that better analysis
/// closes: outside of protected code it is `forbidden` (`design-clear.md`, section 4). Protected code may have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Unsafe {
    /// An `unsafe` block.
    Block,
    /// `unsafe fn`.
    Fn,
    /// `unsafe impl`.
    Impl,
    /// `unsafe trait`.
    Trait,
    /// `unsafe extern`.
    UnsafeExtern,
    /// An `extern` block without the word, which editions before 2024 take.
    Extern,
    /// `#[unsafe(..)]`, whatever is in it.
    Attribute,
    /// `asm!`, `global_asm!` and `naked_asm!`: instructions as they are written.
    Asm,
    NoMangle,
    ExportName,
    LinkSection,
    /// `#[global_allocator]`: what it names runs under every allocation, in protected code too.
    GlobalAllocator,
    /// `#[panic_handler]`: what it names runs at each panic.
    PanicHandler,
    /// `#[link(..)]`: links a foreign library.
    Link,
    /// `#[used]`: keeps a static in the object file, as one in `.init_array` that runs at the start.
    Used,
    /// `#[naked]`: the body is assembly.
    Naked,
    /// `#[target_feature(..)]`, `instruction_set` and `force_target_feature`.
    TargetFeature,
    /// `#[allow_internal_unsafe]`: a macro may write `unsafe` that the lint does not report.
    AllowInternalUnsafe,
    /// Links or changes the runtime of the program: the allocator, the panic runtime, builtins, a sanitizer, coverage.
    Runtime,
    /// Changes where the program starts.
    Entry,
    /// Changes the instructions that are made.
    Codegen,
    /// A promise to the compiler about what is safe, or a name of the language (`lang`).
    Promise,
    /// Switches a rule of the compiler off: `#![feature(..)]` and what is like it.
    Unstable,
    /// Changes the rules of types or of code that the compiler runs.
    Types,
    /// Changes the symbol or the linkage of an item.
    Symbol,
}

impl Unsafe {
    pub const ALL: &[Self] = &[
        Self::Block,
        Self::Fn,
        Self::Impl,
        Self::Trait,
        Self::UnsafeExtern,
        Self::Extern,
        Self::Attribute,
        Self::Asm,
        Self::NoMangle,
        Self::ExportName,
        Self::LinkSection,
        Self::GlobalAllocator,
        Self::PanicHandler,
        Self::Link,
        Self::Used,
        Self::Naked,
        Self::TargetFeature,
        Self::AllowInternalUnsafe,
        Self::Runtime,
        Self::Entry,
        Self::Codegen,
        Self::Promise,
        Self::Unstable,
        Self::Types,
        Self::Symbol,
    ];

    pub const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// A short name that stays the same, for comparing two runs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Block => "unsafe block",
            Self::Fn => "unsafe fn",
            Self::Impl => "unsafe impl",
            Self::Trait => "unsafe trait",
            Self::UnsafeExtern => "unsafe extern",
            Self::Extern => "extern block",
            Self::Attribute => "#[unsafe(..)]",
            Self::Asm => "asm",
            Self::NoMangle => "no_mangle",
            Self::ExportName => "export_name",
            Self::LinkSection => "link_section",
            Self::GlobalAllocator => "global_allocator",
            Self::PanicHandler => "panic_handler",
            Self::Link => "link",
            Self::Used => "used",
            Self::Naked => "naked",
            Self::TargetFeature => "target_feature",
            Self::AllowInternalUnsafe => "allow_internal_unsafe",
            Self::Runtime => "runtime",
            Self::Entry => "entry",
            Self::Codegen => "codegen",
            Self::Promise => "promise",
            Self::Unstable => "unstable",
            Self::Types => "type rules",
            Self::Symbol => "symbol",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Block => "an `unsafe` block",
            Self::Fn => "an `unsafe fn`",
            Self::Impl => "an `unsafe impl`",
            Self::Trait => "an `unsafe trait`",
            Self::UnsafeExtern => "an `unsafe extern` block",
            Self::Extern => "an `extern` block",
            Self::Attribute => "`#[unsafe(..)]`",
            Self::Asm => "assembly as it is written: `asm!`, `global_asm!` or `naked_asm!`",
            Self::NoMangle => "`#[no_mangle]`: the symbol is there for other code",
            Self::ExportName => "`#[export_name]`: the symbol is there for other code",
            Self::LinkSection => {
                "`#[link_section]`: the item is put in a section of the object file"
            }
            Self::GlobalAllocator => "`#[global_allocator]`: runs under every allocation",
            Self::PanicHandler => "`#[panic_handler]`: runs at each panic",
            Self::Link => "`#[link]`: a foreign library is linked",
            Self::Used => "`#[used]`: a static stays in the object file, whoever calls it",
            Self::Naked => "`#[naked]`: the body is assembly",
            Self::TargetFeature => {
                "`#[target_feature]`: other instructions, and the function is unsafe to call"
            }
            Self::AllowInternalUnsafe => {
                "`#[allow_internal_unsafe]`: the lint `unsafe_code` says nothing of this macro"
            }
            Self::Runtime => "changes what is linked as the runtime",
            Self::Entry => "changes where the program starts",
            Self::Codegen => "changes the instructions that are made",
            Self::Promise => "a promise to the compiler about what is safe",
            Self::Unstable => "an unstable feature, which switches a rule of the compiler off",
            Self::Types => "changes the rules of types or of code that the compiler runs",
            Self::Symbol => "changes the symbol or the linkage of an item",
        }
    }
}

/// Something refused in the own text of a piece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub kind: Unsafe,
    /// As written.
    pub name: String,
    pub line: usize,
}

/// Something that the piece can run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub to: Target,
    pub line: usize,
    /// Whether it is this one. If not, it is one of several that it can be.
    pub is_sure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Target {
    Piece(PieceId),
    /// The full path of a function whose code is not here.
    Outside(String),
}

/// Something that the piece can run, and it is not known what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub reason: Reason,
    /// As written.
    pub name: String,
    pub line: usize,
}

macro_rules! reasons {
    ($($group:ident { $($name:ident $key:literal $text:literal)* })*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Reason { $($($name),*),* }

        /// The work that would solve a reason.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Group { $($group),* }

        impl Group {
            pub const ALL: &[Self] = &[$(Self::$group),*];

            pub fn bits(self) -> u32 {
                match self { $(Self::$group => 0 $(| Reason::$name.bit())*),* }
            }
        }

        impl Reason {
            pub const ALL: &[Self] = &[$($(Self::$name),*),*];

            /// A short name that stays the same, for comparing two runs.
            pub fn key(self) -> &'static str {
                match self { $($(Self::$name => $key),*),* }
            }

            pub fn text(self) -> &'static str {
                match self { $($(Self::$name => $text),*),* }
            }
        }
    };
}
reasons! {
    Types {
        Method "method" "`x.name()`: the type of `x` is not known"
        TraitItem "trait-item" "an item of a trait: which impl runs is not known"
        Operator "operator" "an operator or `x[i]` on a type that is not known"
        Deref "deref" "`*x`, or `x.f` for an `x` that can have the field only through `Deref`"
        Drop "drop" "a value of a type that is not known is dropped"
        HeldValue "held-value" "a value is dropped whose type does not say what it holds, such as a `dyn`"
        PackageDrop "package-drop" "a value of a type of an outside package is dropped, which was not read"
        Parameter "parameter" "what runs depends on the type that the caller gives"
    }
    Values {
        Dyn "dyn" "`x.name()` for an `x` declared as `dyn`"
        FunctionValue "function-value" "a call of what a value holds: function pointer, closure, callback"
    }
    Macros {
        CodeMacro "macro" "a macro call in code that is not expanded"
        ItemMacro "item-macro" "a macro call in the place of an item that is not expanded"
        AttributeMacro "attribute-macro" "an attribute macro can have changed the code"
        Derived "derived" "code made by a derive, which was not read"
    }
    Outside {
        StdNotRead "std" "code of the standard library, which was not read"
        PackageNotRead "package" "code of an outside package, which was not read"
        Foreign "foreign" "a foreign function"
        BuildScript "build-script" "a build script, or code that it made"
        LinkerName "linker-name" "a package gives the linker a name, so its code can run in the place of a C function"
    }
    Graph {
        MayReach "may-reach" "one of several functions that it can be is on the list, or leads there"
        MayCross "may-cross" "one of several functions that it can be is protected code that is no entry point, or leads there"
        DoubtfulLink "doubtful-link" "a link that the graph can have wrong"
        SharedFile "shared-file" "a file of several targets: what a name means in one can be missing"
        NameUnknown "name" "a name that the graph could not follow"
        InBody "item-in-code" "an item that stands inside a body, or came from there"
        NotInGraph "not-in-graph" "written in the source, and the graph does not mention it"
        Unread "unread" "code that could not be read"
        LeftOut "left-out" "code under a `cfg` that is off here or in one of two builds, and can be on in another"
        UnreadFeature "unread-feature" "the build has code in this package under a feature with which it was not read"
    }
}

impl Reason {
    pub const fn bit(self) -> u32 {
        1 << self as u32
    }

    pub fn in_bits(bits: u32) -> impl Iterator<Item = Self> {
        Self::ALL
            .iter()
            .copied()
            .filter(move |reason| bits & reason.bit() != 0)
    }
}
