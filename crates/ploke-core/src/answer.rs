/// What was found, and whether that is all of it. `G` says what is missing and why.
///
/// Two types on purpose: code that needs all of them, such as a check of what can be reached, has to say what it does when
/// something is missing.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer<T, G> {
    /// There is nothing else.
    All(T),
    AtLeast(AtLeast<T, G>),
}

/// There can be more than `found`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtLeast<T, G> {
    pub found: T,
    /// Never empty.
    gaps: Vec<G>,
}

impl<T, G> Answer<T, G> {
    /// It is all if there are no `gaps`.
    pub fn new(found: T, gaps: Vec<G>) -> Self {
        match gaps.is_empty() {
            true => Self::All(found),
            false => Self::AtLeast(AtLeast { found, gaps }),
        }
    }
}

impl<T, G> AtLeast<T, G> {
    /// Why there can be more.
    pub fn gaps(&self) -> &[G] {
        &self.gaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_all_only_without_a_gap() {
        let Answer::All(found) = Answer::<_, &str>::new([1, 2], Vec::new()) else {
            panic!("nothing is missing")
        };
        assert_eq!(found, [1, 2]);
        let Answer::AtLeast(more) = Answer::new([1, 2], vec!["a macro"]) else {
            panic!("something is missing")
        };
        assert_eq!((more.found, more.gaps()), ([1, 2], &["a macro"][..]));
    }
}
