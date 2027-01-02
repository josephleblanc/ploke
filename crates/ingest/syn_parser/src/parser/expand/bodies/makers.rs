//! The derives and attribute macros on items in code. For rustc an impl counts in the whole crate, wherever it stands
//! (`inherent_impls.rs` goes through all items). So a macro there can give any type a method or a `Drop`, unless it is known.
//!
//! [`Attribute::can_make_impl`](crate::parser::code::Attribute::can_make_impl) starts as yes, and only what is looked up here
//! for certain changes it.

use ploke_mbe::{BuiltinDerive, KnownMacro, ModelledDerive};

use super::*;
use crate::parser::code::lower::{OpenMaker, OpenMakers};
use crate::parser::visitor::attribute_processing::is_standard_macro;

/// What a macro is that stands on an item.
enum Maker {
    /// It can make any impl.
    Unknown,
    /// It is known, so it leaves other types alone, unless the user writes an impl into it: a macro of a package, with the
    /// attributes that it reads.
    Known(Vec<String>),
    /// One of the compiler.
    BuiltIn,
}

/// One of the texts of the code, as far as a name in it needs that.
pub(super) struct InText<'t, 'a> {
    pub(super) text: &'t Text<'a>,
    pub(super) lowering: &'t Lowering<'t>,
    pub(super) state: &'t State<'a>,
}

impl Body<'_> {
    /// Gives the numbers of the attributes that make no impl for another type, and whether it is certain that they make no trait:
    /// each derive that is known, each attribute that such a one reads, and each macro of a package that is known.
    pub(super) fn harmless(
        &self,
        makers: &OpenMakers,
        place: &InText,
    ) -> Result<Vec<(usize, bool)>, Vec<Needed>> {
        let (mut harmless, mut helpers) = (Vec::new(), Vec::new());
        let mut others = Vec::new();
        for maker in &makers.all {
            let Some(derives) = &maker.derives else {
                others.push(maker);
                continue;
            };
            // `derive` itself can be another macro, see `Names::hides_derive`.
            let (list, start) = &maker.path;
            let mut is_known = match &list[..] {
                [_] => {
                    let list = (&list[..], *start);
                    let list = self.maker(list, NameKind::Attribute, makers.here, place)?;
                    matches!(list, Maker::BuiltIn)
                }
                // `#[std::prelude::v1::derive(..)]`
                _ => true,
            };
            for (path, start) in derives {
                match self.maker((path, *start), NameKind::Derive, makers.here, place)? {
                    Maker::Unknown => is_known = false,
                    Maker::Known(names) => {
                        is_known &= !makers.has_impl;
                        helpers.extend(names);
                    }
                    Maker::BuiltIn => {}
                }
            }
            harmless.extend(is_known.then_some((maker.attribute, true)));
        }
        for maker in others {
            let OpenMaker {
                attribute,
                derives: _,
                path: (path, start),
                has_impl,
            } = maker;
            let is_helper =
                matches!(&path[..], [name] if helpers.iter().any(|own| own == plain(name)));
            let makes_no_trait = match is_helper {
                true => Some(true),
                false => {
                    match self.maker((path, *start), NameKind::Attribute, makers.here, place)? {
                        Maker::Unknown => None,
                        Maker::Known(_) => (!has_impl).then_some(true),
                        Maker::BuiltIn => Some(false),
                    }
                }
            };
            harmless.extend(makes_no_trait.map(|is_known| (*attribute, is_known)));
        }
        Ok(harmless)
    }

    fn maker(
        &self,
        (path, start): (&[String], usize),
        kind: NameKind,
        here: Link,
        place: &InText,
    ) -> Result<Maker, Vec<Needed>> {
        let home = place.text.crate_at(start);
        if home.and_then(StandardCrate::from_index).is_some() {
            return Ok(Maker::Unknown);
        }
        match self.meant_by(path, home, kind, here, place) {
            Ok(Some(Meant::Elsewhere(Elsewhere::DeriveList))) if path == ["derive"] => {
                Ok(Maker::BuiltIn)
            }
            Ok(Some(Meant::Elsewhere(found))) => Ok(Maker::of(&found)),
            Ok(Some(Meant::Macro { .. } | Meant::BuiltIn(_))) => Ok(Maker::Unknown),
            Ok(None) => Ok(match (path, kind) {
                ([name], NameKind::Derive) if BuiltinDerive::from_name(plain(name)).is_some() => {
                    Maker::BuiltIn
                }
                (path, NameKind::Attribute) if is_standard_macro(path) || path == ["derive"] => {
                    Maker::BuiltIn
                }
                _ => Maker::Unknown,
            }),
            Err(Stop::Not(_)) => Ok(Maker::Unknown),
            Err(Stop::Needs(needed)) => Err(needed),
        }
    }

    /// What the name of a derive or attribute means. `None` if nothing in the package has it.
    fn meant_by(
        &self,
        path: &[String],
        home: Option<PackageIndex>,
        kind: NameKind,
        here: Link,
        place: &InText,
    ) -> Result<Option<Meant>, Stop> {
        let links = place.lowering.links();
        if let ([name], None) = (path, home) {
            // Nightly Rust has `macro_rules!` for these too
            let in_code = above(plain(name), here, links, place.state)?;
            let around = self.agreed(|here, builds| {
                let found = here.scope.find(plain(name), builds);
                Ok(found.map(|_| ()))
            })?;
            if in_code.is_some() || around.is_some() {
                return Err(NotExpanded::Unsure.into());
            }
        }
        let at_path = |path: &[String]| self.asked(path, None, kind, |found, _| Some(found));
        match home {
            Some(_) => self.asked(path, home, kind, |found, _| Some(found)),
            None => match self.in_blocks((path, kind), here, links, &mut Vec::new(), &at_path)? {
                Some(found) => Ok(Some(found)),
                None => at_path(path),
            },
        }
    }
}

impl Maker {
    fn of(found: &Elsewhere) -> Self {
        match found {
            Elsewhere::Derive(_) | Elsewhere::Standard(_) => Self::BuiltIn,
            Elsewhere::Procedural {
                package,
                name,
                helpers,
                ..
            } => {
                let is_known = KnownMacro::find(package, name).is_some()
                    || ModelledDerive::find(package, name).is_some_and(ModelledDerive::is_for_item);
                match found.is_compared() && is_known {
                    true => Self::Known(helpers.clone()),
                    false => Self::Unknown,
                }
            }
            Elsewhere::StandardMacro { .. }
            | Elsewhere::NotOnDisk(_)
            | Elsewhere::Missing(_)
            | Elsewhere::Unreadable { .. }
            | Elsewhere::BehindUse { .. }
            | Elsewhere::DeriveList
            | Elsewhere::NotAsked => Self::Unknown,
        }
    }
}
