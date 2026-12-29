//! What each part of an action cost, told apart by the spans that ploke opens.
//!
//! The spans are those of commits before this tool too. Where one is missing, its work counts to
//! the part around it.

use std::collections::BTreeMap;
use std::ops::{AddAssign, Sub};
use std::sync::{Mutex, MutexGuard};
use std::thread::ThreadId;

use serde::Serialize;
use tracing::span::Id;
use tracing::subscriber::Interest;
use tracing::{Metadata, Subscriber};
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// Until ploke starts to parse.
    Check,
    Discover,
    Parse,
    Merge,
    LinkTypes,
    /// What follows on the parse, up to the search index.
    Store,
    SearchIndex,
}

/// What a span says about the work inside it.
enum Mark {
    Inside(Part),
    /// Parsing starts: what is not inside another part from here on is storing.
    Parsing,
    /// From here on it is the search index.
    Indexing,
}

fn mark(span: &Metadata<'_>) -> Option<Mark> {
    Some(match span.name() {
        "try_run_phases_and_merge_with_target" => Mark::Parsing,
        "run_discovery_phase_with_target" => Mark::Inside(Part::Discover),
        "analyze_files_parallel" => Mark::Inside(Part::Parse),
        "merge_targets" => Mark::Inside(Part::Merge),
        "resolve_types_of_trees" => Mark::Inside(Part::LinkTypes),
        "Indexer::run" => Mark::Indexing,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Spent {
    pub wall_ns: u64,
    pub cpu_ns: u64,
    pub visited: u64,
    /// The last two are 0 in the program that takes times.
    pub steps: u64,
    pub allocated_bytes: u64,
}

impl Sub for Spent {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self {
            wall_ns: self.wall_ns - other.wall_ns,
            cpu_ns: self.cpu_ns - other.cpu_ns,
            visited: self.visited - other.visited,
            steps: self.steps - other.steps,
            allocated_bytes: self.allocated_bytes - other.allocated_bytes,
        }
    }
}

impl AddAssign for Spent {
    fn add_assign(&mut self, other: Self) {
        self.wall_ns += other.wall_ns;
        self.cpu_ns += other.cpu_ns;
        self.visited += other.visited;
        self.steps += other.steps;
        self.allocated_bytes += other.allocated_bytes;
    }
}

#[derive(Debug, thiserror::Error)]
#[error("ploke ran {inner:?} on another thread while {outer:?} was running, so they overlap")]
pub struct Overlap {
    outer: Part,
    inner: Part,
}

/// The parts of the action that is running.
struct Ledger {
    now: fn() -> Spent,
    /// `Check`, `Store` or `SearchIndex`.
    phase: Part,
    open: Vec<(Part, ThreadId)>,
    since: Spent,
    spent: BTreeMap<Part, Spent>,
    overlap: Option<Overlap>,
}

static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);

fn ledger() -> MutexGuard<'static, Option<Ledger>> {
    LEDGER.lock().expect("no thread fails while it holds this")
}

/// Makes this process listen to the spans.
pub fn listen() {
    tracing_subscriber::registry().with(Listener).init();
}

/// `now` says what the process has spent since its start.
pub fn start(now: fn() -> Spent) {
    *ledger() = Some(Ledger {
        now,
        phase: Part::Check,
        open: Vec::new(),
        spent: BTreeMap::new(),
        overlap: None,
        since: now(),
    });
}

pub fn stop() -> Result<BTreeMap<Part, Spent>, Overlap> {
    let mut ledger = ledger().take().expect("started before");
    ledger.settle();
    match ledger.overlap {
        Some(overlap) => Err(overlap),
        None => Ok(ledger.spent),
    }
}

impl Ledger {
    /// Puts what was spent since the last call down to the part that was running.
    fn settle(&mut self) {
        let part = match (self.phase, self.open.last()) {
            // The check looks for the files too, which is not discovering for the parse.
            (Part::Check, _) | (_, None) => self.phase,
            (_, Some((part, _))) => *part,
        };
        let now = (self.now)();
        *self.spent.entry(part).or_default() += now - self.since;
        self.since = now;
    }
}

struct Listener;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Listener {
    /// No other span or event of ploke costs more than this one question.
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if metadata.is_span() && mark(metadata).is_some() {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        metadata.is_span() && mark(metadata).is_some()
    }

    fn on_enter(&self, id: &Id, context: Context<'_, S>) {
        let span = context
            .span(id)
            .expect("a span is entered while it is open");
        let mut ledger = ledger();
        let (Some(mark), Some(ledger)) = (mark(span.metadata()), ledger.as_mut()) else {
            return;
        };
        ledger.settle();
        match mark {
            Mark::Parsing => ledger.phase = Part::Store,
            Mark::Indexing => ledger.phase = Part::SearchIndex,
            Mark::Inside(inner) => {
                let thread = std::thread::current().id();
                if let Some((outer, other)) = ledger.open.last()
                    && *other != thread
                {
                    let outer = *outer;
                    ledger.overlap.get_or_insert(Overlap { outer, inner });
                }
                ledger.open.push((inner, thread));
            }
        }
    }

    fn on_exit(&self, id: &Id, context: Context<'_, S>) {
        let span = context.span(id).expect("a span is left while it is open");
        let mut ledger = ledger();
        if let (Some(Mark::Inside(_)), Some(ledger)) = (mark(span.metadata()), ledger.as_mut()) {
            ledger.settle();
            ledger.open.pop();
        }
    }
}
