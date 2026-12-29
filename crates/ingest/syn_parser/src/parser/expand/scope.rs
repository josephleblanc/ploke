//! The macros that can be called by their name alone at one place in the text.

use std::fmt;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use ploke_mbe::{DefinitionError, Edition, PackageIndex, Rules};

use super::Source;

/// A `macro_rules!`. Its rules are read when the first call needs them.
#[derive(Clone)]
pub(crate) struct Definition(Arc<Inner>);

struct Inner {
    name: String,
    source: Source,
    rules: Range<usize>,
    only_in_tests: bool,
    read: OnceLock<Result<Rules, String>>,
}

impl Definition {
    pub(crate) fn new(
        name: &str,
        source: Source,
        rules: Range<usize>,
        only_in_tests: bool,
    ) -> Self {
        Self(Arc::new(Inner {
            name: name.to_string(),
            source,
            rules,
            only_in_tests,
            read: OnceLock::new(),
        }))
    }

    /// The rules, or why they cannot be read.
    pub(super) fn rules(&self, edition: Edition) -> Result<&Rules, &String> {
        let read = || {
            let tokens = self.0.source.tokens(self.0.rules.clone());
            let tokens = tokens.map_err(|error| error.to_string())?;
            // Only macros of the package itself are looked up so far.
            let rules = Rules::new(tokens, edition, PackageIndex(0));
            rules.map_err(|error: DefinitionError| error.to_string())
        };
        self.0.read.get_or_init(read).as_ref()
    }
}

/// The definitions above a place in the text, the last one first. A later one hides an earlier one with
/// the same name. Places share what they have in common.
#[derive(Clone, Default)]
pub(crate) struct Scope(Option<Arc<Link>>);

struct Link {
    definition: Definition,
    above: Scope,
}

impl Scope {
    pub(super) fn with(&self, definition: Definition) -> Self {
        let above = self.clone();
        Self(Some(Arc::new(Link { definition, above })))
    }

    /// A call that a normal build has cannot mean a definition that only a test build has.
    pub(super) fn find(&self, name: &str, only_in_tests: bool) -> Option<&Definition> {
        let mut scope = self;
        while let Some(link) = &scope.0 {
            let inner = &link.definition.0;
            if inner.name == name && (only_in_tests || !inner.only_in_tests) {
                return Some(&link.definition);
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
    use super::*;

    fn definition(name: &str, only_in_tests: bool) -> Definition {
        Definition::new(name, Source::File("".into()), 0..0, only_in_tests)
    }

    fn is_same(found: Option<&Definition>, expected: &Definition) -> bool {
        found.is_some_and(|found| Arc::ptr_eq(&found.0, &expected.0))
    }

    #[test]
    fn a_name_means_the_last_definition_above() {
        let (first, second) = (definition("m", false), definition("m", false));
        let above = Scope::default().with(first.clone());
        let below = above.with(second.clone()).with(definition("n", false));
        assert!(is_same(above.find("m", false), &first));
        assert!(is_same(below.find("m", false), &second));
        assert!(above.find("n", false).is_none());
    }

    #[test]
    fn a_normal_build_does_not_see_the_definitions_of_a_test_build() {
        let (normal, test) = (definition("m", false), definition("m", true));
        let scope = Scope::default().with(normal.clone()).with(test.clone());
        assert!(is_same(scope.find("m", false), &normal));
        assert!(is_same(scope.find("m", true), &test));
    }

    #[test]
    fn a_long_scope_is_dropped_in_a_small_stack() {
        let mut scope = Scope::default();
        for _ in 0..200_000 {
            scope = scope.with(definition("m", false));
        }
        drop(scope);
    }
}
