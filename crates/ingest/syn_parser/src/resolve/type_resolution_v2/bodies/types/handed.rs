//! What a call hands to code that was compiled without knowing our types: `names.sort()` can run the `cmp` of ours that `T: Ord`
//! stands for, and `lamp.to_string()` the `fmt`. Which one follows from the type arguments of the called function, and these are
//! known only once all code of the body was read. See `impls/given.rs`.

use super::*;
use crate::resolve::impls::{Given, StdItem};

/// The call of a function of `std`.
pub(super) struct ToStd {
    /// That of the path or of `.name`.
    place: BodyPlace,
    item: StdItem,
    /// See [`Scheme::params`].
    args: Vec<Part>,
}

/// What such a call can run that its own signature does not name.
pub type HandedOver = (BodyPlace, Given);

impl Typing<'_, '_, '_> {
    pub(super) fn hands(&mut self, place: BodyPlace, item: StdItem, callee: &Callee) {
        // The record keeps what a function does for any types.
        if self.impls.reads_source() {
            return;
        }
        self.to_std.push(ToStd {
            place,
            item,
            args: callee.args.clone(),
        });
    }

    /// The same for a path of which ploke does not know what it is. In the code of `std` itself that is a gap of its own: no
    /// other list says that a step can be missing here.
    pub(super) fn hands_unknown(&mut self, place: BodyPlace, gap: &TypeGap) {
        if self.impls.lists_runs() {
            let given = Given {
                runs: Arc::new(self.unknown(gap.clone())),
                drops: Arc::new([]),
            };
            self.handed_over.push((place, given));
        }
    }

    /// Asks for each call since the last time.
    pub(super) fn note_handed(&mut self) -> Found<()> {
        for call in std::mem::take(&mut self.to_std) {
            let args = call.args.iter().map(|part| match part {
                Part::Type(ty) => Some(Arg::Type(self.tree(*ty))),
                Part::Const(at) => self.const_of(*at).map(Arg::Const),
            });
            let args = args.collect();
            let runs = self.impls.run_with(&self.site, call.item, args)?;
            self.handed_over.push((call.place, runs));
        }
        Ok(())
    }
}
