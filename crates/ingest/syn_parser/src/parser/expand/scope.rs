//! The macros that can be called by their name alone at one place in the text.

use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use ploke_mbe::{DefinitionError, Edition, Rules, Toolchain};

use ploke_core::TrackingHash;

use super::Source;
use crate::parser::nodes::{MacroNodeId, ReadFile};
use crate::parser::types::VisibilityKind;

/// Whose syntax a macro can have. What the stable rustc refuses is a gap.
const TOOLCHAIN: Toolchain = Toolchain::Stable;

/// Builds of the package that can have different definitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Builds {
    pub(crate) normal: bool,
    /// With `cfg(test)`.
    pub(crate) test: bool,
}

impl Builds {
    pub(crate) fn and(self, other: Self) -> Self {
        Self {
            normal: self.normal && other.normal,
            test: self.test && other.test,
        }
    }

    /// The graph shows the normal build. So the test build only counts for what no normal one has. A file under
    /// `#![cfg(feature = "..")]` can be in no build and still be in the graph: a call there sees everything.
    pub(super) fn shown(self) -> Self {
        Self {
            normal: self.normal,
            test: self.test && !self.normal,
        }
    }

    /// Each of them alone. A file can be in none, which is one case too.
    pub(super) fn each(self) -> impl Iterator<Item = Self> {
        let normal = Self {
            normal: true,
            test: false,
        };
        let test = Self {
            normal: false,
            test: true,
        };
        let has_it = move |one: &Self| self.has_all_of(*one);
        let none = (!self.has_any()).then_some(self);
        [normal, test].into_iter().filter(has_it).chain(none)
    }

    pub(crate) fn has_any(self) -> bool {
        self.normal || self.test
    }

    pub(crate) fn has_all_of(self, other: Self) -> bool {
        self.and(other) == other
    }
}

/// How a macro of the standard library is defined.
#[derive(Debug, Clone)]
pub(crate) struct StdMacro {
    /// `#[rustc_builtin_macro]`: the compiler has it, and the rules only show how it is called.
    pub(crate) is_built_in: bool,
    /// `Some` for `macro name { .. }`: an item like a function, which is found by its path.
    pub(crate) item: Option<VisibilityKind>,
    /// Whether a name of an item in its rules means what it means where the macro is defined.
    pub(crate) has_own_names: bool,
}

/// What the attributes of a `macro_rules!` say.
#[derive(Debug, Clone)]
pub(crate) struct Marks {
    /// `false` if it may be absent, since it stands under an attribute macro.
    pub(crate) is_sure: bool,
    /// `#[macro_export]`
    pub(crate) is_exported: bool,
    /// `#[macro_export(local_inner_macros)]`: a call `name!` in it means `$crate::name!`.
    pub(crate) calls_own: bool,
    /// `None` in all other packages.
    pub(crate) std: Option<StdMacro>,
}

/// A `macro_rules!`. Its rules are read when the first call needs them.
#[derive(Clone)]
pub(crate) struct Definition(Arc<Inner>);

struct Inner {
    id: MacroNodeId,
    /// Without `r#`, which does not make it another name.
    name: String,
    hash: TrackingHash,
    file: Arc<ReadFile>,
    source: Source,
    rules: Range<usize>,
    builds: Builds,
    marks: Marks,
    read: OnceLock<Result<Rules, String>>,
    /// See [`super::names::Names::can_declare`].
    declares: OnceLock<bool>,
}

/// Where the opening bracket of these rules stands.
pub(super) fn before(rules: &Range<usize>) -> usize {
    rules.start.saturating_sub(1)
}

impl Definition {
    pub(crate) fn new(
        id: MacroNodeId,
        name: &str,
        hash: TrackingHash,
        file: Arc<ReadFile>,
        source: Source,
        rules: Range<usize>,
        builds: Builds,
        marks: Marks,
    ) -> Self {
        // It can live longer than the file, which has much else in it.
        let (source, rules) = match source {
            Source::File(text) => {
                let text: Arc<str> = text[rules].into();
                let rules = 0..text.len();
                (Source::File(text), rules)
            }
            made => (made, rules),
        };
        Self(Arc::new(Inner {
            id,
            name: name.trim_start_matches("r#").to_string(),
            hash,
            file,
            source,
            rules,
            builds,
            marks,
            read: OnceLock::new(),
            declares: OnceLock::new(),
        }))
    }

    pub(super) fn id(&self) -> MacroNodeId {
        self.0.id
    }

    pub(super) fn hash(&self) -> TrackingHash {
        self.0.hash
    }

    /// With the path in its package.
    pub(super) fn file(&self) -> &ReadFile {
        &self.0.file
    }

    pub(super) fn name(&self) -> &str {
        &self.0.name
    }

    pub(super) fn builds(&self) -> Builds {
        self.0.builds
    }

    pub(super) fn is_sure(&self) -> bool {
        self.0.marks.is_sure
    }

    pub(super) fn is_exported(&self) -> bool {
        self.0.marks.is_exported
    }

    /// Who can see it, if it is found by its path and not by its place in the text.
    pub(super) fn item(&self) -> Option<&VisibilityKind> {
        self.0.marks.std.as_ref()?.item.as_ref()
    }

    pub(super) fn has_own_names(&self) -> bool {
        let std = self.0.marks.std.as_ref();
        std.is_some_and(|std| std.has_own_names)
    }

    pub(super) fn is_built_in(&self) -> bool {
        self.0.marks.std.as_ref().is_some_and(|std| std.is_built_in)
    }

    pub(super) fn text(&self) -> &str {
        self.0.source.text(self.0.rules.clone())
    }

    pub(super) fn declares(&self) -> &OnceLock<bool> {
        &self.0.declares
    }

    pub(super) fn is_made(&self) -> bool {
        matches!(self.0.source, Source::Made(_))
    }

    /// For the crate that has it, that of who wrote it: `SyntaxExtension::edition` in rustc, from the span of the item. For all
    /// others it is that of the crate, `of_crate` (`load_macro_untracked` in `rustc_metadata`).
    pub(super) fn edition(&self, of_crate: Edition) -> Edition {
        let by_macro = match &self.0.source {
            Source::File(_) => None,
            // The rules can come from elsewhere: `macro_rules! made { $($rules)* }`.
            Source::Made(made) => made.edition_at(before(&self.0.rules)),
        };
        by_macro.unwrap_or(of_crate)
    }

    /// The rules, or why they cannot be read.
    pub(super) fn rules(&self, edition: Edition) -> Result<&Rules, &String> {
        let read = || {
            let tokens = self.0.source.tokens(self.0.rules.clone());
            // Their numbers count in the text that has the definition, and not in the one that uses it
            let tokens = tokens
                .map_err(|error| error.to_string())?
                .without_contexts();
            let rules = match &self.0.marks.std {
                None => Rules::for_toolchain(tokens, edition, TOOLCHAIN),
                Some(StdMacro { item: None, .. }) => {
                    Rules::for_toolchain(tokens, edition, Toolchain::Nightly)
                }
                Some(StdMacro { item: Some(_), .. }) => Rules::of_item(tokens, edition),
            };
            let rules = rules.map_err(|error: DefinitionError| error.to_string())?;
            Ok(match self.0.marks.calls_own {
                true => rules.with_own_calls(),
                false => rules,
            })
        };
        self.0.read.get_or_init(read).as_ref()
    }
}

/// The definitions above a place in the text, the last one first. A later one hides an earlier one with
/// the same name. Places share what they have in common.
#[derive(Clone, Default)]
pub(crate) struct Scope(Option<Arc<Link>>);

struct Link {
    /// `Err` for something that is not read: a `#[macro_use]` file, or what only the build script could bring. With the one
    /// name that it can define, if it is known.
    definition: Result<Definition, Option<Arc<str>>>,
    is_sure: bool,
    builds: Builds,
    above: Scope,
}

/// What a name means at one place.
pub(super) struct Found<'a> {
    pub(super) definition: &'a Definition,
    /// `false` if the definition may be absent, or something below it is not read.
    pub(super) is_sure: bool,
}

impl Scope {
    /// `around`: the builds that have the file. `is_sure`: of the calls that make the definition.
    pub(super) fn with(&self, definition: Definition, around: Builds, is_sure: bool) -> Self {
        let builds = definition.0.builds.and(around);
        let is_sure = is_sure && definition.is_sure();
        self.with_link(Ok(definition), builds, is_sure)
    }

    /// The scope below something that is not read, which can define this macro, or any if `name` is `None`.
    pub(super) fn with_unread(&self, name: Option<Arc<str>>, builds: Builds) -> Self {
        self.with_link(Err(name), builds, false)
    }

    fn with_link(
        &self,
        definition: Result<Definition, Option<Arc<str>>>,
        builds: Builds,
        is_sure: bool,
    ) -> Self {
        let above = self.clone();
        Self(Some(Arc::new(Link {
            definition,
            is_sure,
            builds,
            above,
        })))
    }

    /// Whether something above is not read, that these builds have and that can define `name`. That one goes before all but
    /// what a module has, which rustc refuses (`AmbiguityKind::MacroRulesVsModularized`).
    pub(super) fn is_open(&self, name: &str, builds: Builds) -> bool {
        let name = name.trim_start_matches("r#");
        let shown = builds.shown();
        let mut scope = self;
        while let Some(link) = &scope.0 {
            if let Err(hidden) = &link.definition
                && hidden.as_deref().is_none_or(|hidden| hidden == name)
                && link.builds.has_all_of(shown)
            {
                return true;
            }
            scope = &link.above;
        }
        false
    }

    /// What the name means for a call that these builds have.
    pub(super) fn find(&self, name: &str, builds: Builds) -> Option<Found<'_>> {
        let name = name.trim_start_matches("r#");
        let shown = builds.shown();
        let mut is_sure = true;
        let mut scope = self;
        while let Some(link) = &scope.0 {
            if link.builds.has_all_of(shown) {
                match &link.definition {
                    Err(hidden) => {
                        is_sure &= hidden.as_deref().is_some_and(|hidden| hidden != name);
                    }
                    Ok(definition) if definition.0.name == name => {
                        return Some(Found {
                            definition,
                            is_sure: is_sure && link.is_sure,
                        });
                    }
                    Ok(_) => {}
                }
            }
            scope = &link.above;
        }
        None
    }
}

/// One link after the other: each inside of the drop of the last one would take the stack of a thread.
impl Drop for Scope {
    fn drop(&mut self) {
        let mut next = self.0.take();
        while let Some(link) = next {
            next = Arc::into_inner(link).and_then(|mut link| link.above.0.take());
        }
    }
}

impl PartialEq for Definition {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Definition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "macro_rules! {}", self.0.name)
    }
}

#[cfg(test)]
mod tests {
    use ploke_core::NodeId;
    use uuid::Uuid;

    use super::*;
    use crate::parser::nodes::test_ids::TestIds as _;

    const MARKS: Marks = Marks {
        is_sure: true,
        is_exported: false,
        calls_own: false,
        std: None,
    };
    const ALL: Builds = Builds {
        normal: true,
        test: true,
    };
    const IN_TESTS: Builds = Builds {
        normal: false,
        test: true,
    };

    use ploke_core::file_hash::FileHash;

    const HASH: TrackingHash = TrackingHash(Uuid::nil());

    fn definition(name: &str, builds: Builds) -> Definition {
        let id = MacroNodeId::new_test(NodeId::Synthetic(Uuid::nil()));
        let file = Arc::new(ReadFile {
            path: "src/lib.rs".into(),
            hash: FileHash::from_bytes(b""),
        });
        let source = Source::File("".into());
        Definition::new(id, name, HASH, file, source, 0..0, builds, MARKS)
    }

    fn is_same(found: Option<Found>, expected: &Definition) -> bool {
        found.is_some_and(|found| found.definition == expected)
    }

    #[test]
    fn a_name_means_the_last_definition_above() {
        let (first, second) = (definition("m", ALL), definition("m", ALL));
        let above = Scope::default().with(first.clone(), ALL, true);
        let below = above
            .with(second.clone(), ALL, true)
            .with(definition("n", ALL), ALL, true);
        assert!(is_same(above.find("m", ALL), &first));
        assert!(is_same(below.find("m", ALL), &second));
        assert!(above.find("n", ALL).is_none());
    }

    #[test]
    fn a_normal_build_does_not_see_the_definitions_of_a_test_build() {
        let (normal, test) = (definition("m", ALL), definition("m", IN_TESTS));
        let scope = Scope::default()
            .with(normal.clone(), ALL, true)
            .with(test.clone(), ALL, true);
        assert!(is_same(scope.find("m", ALL), &normal));
        assert!(is_same(scope.find("m", IN_TESTS), &test));
    }

    #[test]
    fn a_long_scope_is_dropped_in_a_small_stack() {
        let mut scope = Scope::default();
        for _ in 0..200_000 {
            scope = scope.with(definition("m", ALL), ALL, true);
        }
        drop(scope);
    }
}
