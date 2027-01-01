//! How often the solver is asked, and how often it knew the answer. Counted only after [`start`], which `xtask check-reach`
//! does with `PLOKE_XTASK_TIMES` in the environment; nothing is counted otherwise, and the answers are the same.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub const NAMES: [&str; 13] = [
    "a question from a body",
    "trait goal asked",
    "trait goal known in the question",
    "trait goal known in all code",
    "trait goal known with unknowns",
    "trait goal met itself (a circle)",
    "trait goal worked out",
    "equal goal asked",
    "equal goal known",
    "drops asked",
    "drops known",
    "method asked",
    "associated item asked",
];

static ON: AtomicBool = AtomicBool::new(false);
static COUNTS: [AtomicU64; NAMES.len()] = [const { AtomicU64::new(0) }; NAMES.len()];

pub fn start() {
    ON.store(true, Relaxed);
}

/// The counts since [`start`], in the order of [`NAMES`]. Empty if nothing is counted.
pub fn read() -> Vec<(&'static str, u64)> {
    if !ON.load(Relaxed) {
        return Vec::new();
    }
    NAMES
        .iter()
        .zip(&COUNTS)
        .map(|(name, count)| (*name, count.load(Relaxed)))
        .collect()
}

#[inline]
pub(super) fn count(counter: &AtomicU64) {
    if ON.load(Relaxed) {
        counter.fetch_add(1, Relaxed);
    }
}

pub(super) fn counter(at: usize) -> &'static AtomicU64 {
    &COUNTS[at]
}
