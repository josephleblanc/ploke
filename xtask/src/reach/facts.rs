//! What each piece of code can run, and what is not known of it. The check knows the code only through [`Facts`].

use ploke_core::Answer;

use super::closures::Number;

/// All code that can run, also code that nobody could read. Whatever is missing here cannot be reported as open, so each source
/// of facts has to add a piece with a gap for it.
#[derive(Debug, Default)]
pub struct Facts {
    pub pieces: Vec<Piece>,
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
        }
    }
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
        Coercion "coercion" "a reference that is passed on: the compiler can put a `Deref` there"
        Question "question-mark" "`?` can run a `From`"
        ForLoop "for" "`for` runs an iterator that is not known"
        Await "await" "`.await` runs a future that is not known"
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
    }
    Graph {
        MayReach "may-reach" "one of several functions that it can be is on the list, or leads there"
        DoubtfulLink "doubtful-link" "a link that the graph can have wrong"
        SharedFile "shared-file" "a file of several targets: what a name means in one can be missing"
        NameUnknown "name" "a name that the graph could not follow"
        InBody "item-in-code" "an item that stands inside a body, or came from there"
        NotInGraph "not-in-graph" "written in the source, and the graph does not mention it"
        Unread "unread" "code that could not be read"
        LeftOut "left-out" "code under a `cfg` that is off here or in one of two builds, and can be on in another"
        UnreadFeature "unread-feature" "the build has code in this package under a feature with which it was not read"
    }
    Memory {
        Unsafe "unsafe" "`unsafe` code can break every other statement here"
    }
}

/// Who says what runs without being written, and what `x.name()` leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The rules of `tree.rs`, which know little more than what is written.
    Text,
    /// The stored answers, which come from the types.
    Types,
}

impl By {
    /// Whether the stored rows answer for what the reader of the text has this reason for.
    pub fn is_stored(self, reason: Reason) -> bool {
        use Reason::*;
        self == Self::Types
            && matches!(
                reason,
                Method | Dyn | Operator | Deref | Coercion | Question | ForLoop | Await | Drop
            )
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
