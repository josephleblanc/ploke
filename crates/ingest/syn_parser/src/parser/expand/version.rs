//! Versions as in manifests and lock files, and which ones a requirement such as `1.2` or `>=0.3, <0.5` takes.

use std::cmp::Ordering;

/// `1.2.3-alpha.1`. What follows a `+` does not count.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Version {
    numbers: [u64; 3],
    before: Before,
}

/// A version with a name comes before the one without.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Before {
    Release(Vec<Part>),
    None,
}

/// Numbers come before words.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

impl Version {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let (numbers, before) = parts(text)?;
        let [Some(major), Some(minor), Some(patch)] = numbers else {
            return None;
        };
        let numbers = [major, minor, patch];
        Some(Self { numbers, before })
    }
}

/// The numbers that are there, and the name of a version before a release.
fn parts(text: &str) -> Option<([Option<u64>; 3], Before)> {
    let text = text.split('+').next()?;
    let (numbers, before) = match text.split_once('-') {
        Some((numbers, before)) => {
            let part = |part: &str| match part.parse() {
                Ok(number) => Part::Number(number),
                Err(_) => Part::Word(part.to_string()),
            };
            (
                numbers,
                Before::Release(before.split('.').map(part).collect()),
            )
        }
        None => (text, Before::None),
    };
    let mut found = [None; 3];
    let mut places = found.iter_mut();
    for number in numbers.split('.') {
        let place = places.next()?;
        if !matches!(number, "*" | "x" | "X") {
            *place = Some(number.parse().ok()?);
        }
    }
    Some((found, before))
}

/// What a manifest asks for.
#[derive(Debug)]
pub(super) struct Requirement(Vec<Comparator>);

#[derive(Debug)]
struct Comparator {
    kind: Kind,
    numbers: [Option<u64>; 3],
    before: Before,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    /// `^1.2`, and a version alone.
    Compatible,
    /// `~1.2`
    Close,
    Equal,
    More,
    AtLeast,
    Less,
    AtMost,
}

impl Requirement {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let comparators = text.split(',').map(|part| {
            let part = part.trim();
            let kinds = [
                (">=", Kind::AtLeast),
                ("<=", Kind::AtMost),
                (">", Kind::More),
                ("<", Kind::Less),
                ("=", Kind::Equal),
                ("^", Kind::Compatible),
                ("~", Kind::Close),
            ];
            let mut kinds = kinds.into_iter();
            let found = kinds.find_map(|(mark, kind)| Some((kind, part.strip_prefix(mark)?)));
            // `1.2.*` takes no `1.3.0`, but `1.2` does.
            let alone = match part.ends_with('*') {
                true => Kind::Equal,
                false => Kind::Compatible,
            };
            let (kind, version) = found.unwrap_or((alone, part));
            let (numbers, before) = parts(version.trim())?;
            Some(Comparator {
                kind,
                numbers,
                before,
            })
        });
        comparators.collect::<Option<_>>().map(Self)
    }

    /// As in Cargo, a version before a release is only taken if the requirement names one of the same release.
    pub(super) fn takes(&self, version: &Version) -> bool {
        let names_it = |comparator: &Comparator| {
            comparator.before != Before::None && comparator.numbers == version.numbers.map(Some)
        };
        let is_open = version.before == Before::None || self.0.iter().any(names_it);
        is_open && self.0.iter().all(|comparator| comparator.takes(version))
    }
}

impl Comparator {
    fn takes(&self, version: &Version) -> bool {
        // Numbers that are not given are equal to any.
        let given = self.numbers.iter().take_while(|number| number.is_some());
        let count = given.count();
        let asked = self.numbers.map(Option::unwrap_or_default);
        let order = version.numbers[..count].cmp(&asked[..count]);
        let order = match (order, count) {
            (Ordering::Equal, 3) => version.before.cmp(&self.before),
            (order, _) => order,
        };
        let same = |numbers: usize| version.numbers[..numbers] == asked[..numbers];
        match self.kind {
            Kind::Equal => order.is_eq(),
            Kind::More => order.is_gt(),
            Kind::AtLeast => order.is_ge(),
            Kind::Less => order.is_lt(),
            Kind::AtMost => order.is_le(),
            Kind::Close => order.is_ge() && same(count.min(2)),
            // The first number that is not zero has to stay.
            Kind::Compatible => {
                let first = asked[..count].iter().position(|number| *number != 0);
                order.is_ge() && same(first.map_or(count, |first| first + 1))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_have_the_order_of_semver() {
        // The example of semver.org, section 11.
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.10",
            "1.2.0",
            "10.0.0",
        ];
        let versions = ordered.map(|text| Version::parse(text).expect(text));
        assert!(versions.is_sorted_by(|a, b| a < b));
        assert_eq!(Version::parse("1.0.0+a"), Version::parse("1.0.0+b"));
        for text in ["1.0", "1", "5-0.10.6", "a.b.c", ""] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    /// From the chapter "Specifying Dependencies" of the Cargo book.
    #[test]
    fn requirements_take_what_cargo_takes() {
        let cases: [(&str, &[&str], &[&str]); 18] = [
            ("1.2.3", &["1.2.3", "1.9.0"], &["1.2.2", "2.0.0"]),
            ("1.2", &["1.2.0", "1.9.0"], &["1.1.9", "2.0.0"]),
            ("^1", &["1.0.0", "1.9.0"], &["0.9.0", "2.0.0"]),
            ("0.2.3", &["0.2.3", "0.2.9"], &["0.2.2", "0.3.0"]),
            ("0.2", &["0.2.0", "0.2.9"], &["0.1.9", "0.3.0"]),
            ("0.0.3", &["0.0.3"], &["0.0.2", "0.0.4"]),
            ("0.0", &["0.0.0", "0.0.9"], &["0.1.0"]),
            ("0", &["0.0.1", "0.9.9"], &["1.0.0"]),
            ("~1.2.3", &["1.2.3", "1.2.9"], &["1.2.2", "1.3.0"]),
            ("~1.2", &["1.2.0", "1.2.9"], &["1.3.0"]),
            ("~1", &["1.0.0", "1.9.9"], &["0.9.0", "2.0.0"]),
            ("*", &["0.0.1", "9.9.9"], &["1.0.0-alpha"]),
            ("1.*", &["1.0.0", "1.9.9"], &["2.0.0"]),
            ("1.2.*", &["1.2.0", "1.2.9"], &["1.3.0"]),
            ("=1.2.3", &["1.2.3"], &["1.2.4"]),
            (">=1.2, <1.5", &["1.2.0", "1.4.9"], &["1.1.0", "1.5.0"]),
            (">1.2", &["1.3.0"], &["1.2.9"]),
            (
                "1.0.0-beta.1",
                &["1.0.0-beta.2", "1.0.0", "1.1.0"],
                &["1.0.0-alpha", "1.1.0-beta.2"],
            ),
        ];
        for (text, taken, refused) in cases {
            let requirement = Requirement::parse(text).expect(text);
            let takes = |version: &&&str| requirement.takes(&Version::parse(version).unwrap());
            assert_eq!(taken.iter().filter(takes).count(), taken.len(), "{text}");
            assert_eq!(refused.iter().filter(takes).count(), 0, "{text}");
        }
        assert!(Requirement::parse("one").is_none());
    }
}
