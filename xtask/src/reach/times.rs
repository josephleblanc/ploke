//! Where the time of `check-reach` goes, by phase. With `PLOKE_XTASK_TIMES=1` in the environment the run keeps the time of
//! each span that it opens (`tracing::info_span!`), and prints a table at the end: the wall time of a phase, the time on all
//! threads together, and how many threads were busy meanwhile. Without the variable nothing is kept and the answers are the
//! same.
//!
//! A phase is a span name, and all the spans whose name begins with it and a `/`. The time of a span is counted without
//! that of the spans it contains on the same thread, so that the parts of a phase do not count twice. A thread that waits
//! for another counts as busy: the table says how many ran, not how many computed.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;

const VARIABLE: &str = "PLOKE_XTASK_TIMES";

struct Started(Instant);
struct Number(u64);
struct Parent(Option<u64>);

static NEXT: AtomicU64 = AtomicU64::new(1);
static NEXT_THREAD: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static THREAD: Cell<u64> = Cell::new(NEXT_THREAD.fetch_add(1, Relaxed));
}

struct Kept {
    name: &'static str,
    thread: u64,
    start: Instant,
    end: Instant,
    parent: Option<u64>,
    number: u64,
}

#[derive(Clone, Default)]
pub struct Times(Arc<Mutex<Vec<Kept>>>);

impl Times {
    /// Keeps the spans if the variable is set. `None` otherwise.
    pub fn install() -> Option<Self> {
        if std::env::var_os(VARIABLE).is_none() {
            return None;
        }
        let times = Self::default();
        tracing_subscriber::registry()
            .with(times.clone())
            .try_init()
            .ok()?;
        syn_parser::resolve::impls::counts::start();
        Some(times)
    }

    /// A span of the main thread around everything; printed as `all`.
    pub fn around<T>(&self, run: impl FnOnce() -> T) -> T {
        tracing::info_span!("all").in_scope(run)
    }

    /// The table. A row is a span with those it is in on its thread, by name, in the order in which the first began.
    pub fn report(&self) {
        let kept = std::mem::take(&mut *self.0.lock().expect("no panic"));
        let mut counts: HashMap<&'static str, usize> = HashMap::new();
        for kept in &kept {
            *counts.entry(kept.name).or_default() += 1;
        }
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        eprintln!("PLOKE_XTASK_TIMES: {} spans kept", kept.len());
        for (name, count) in counts.iter().take(40) {
            eprintln!("  {count:>10}  {name}");
        }
        let Some(all) = kept.iter().find(|kept| kept.name == "all") else {
            return;
        };
        let whole = all.end - all.start;
        let main = all.thread;
        let mut order: Vec<u32> = (0..kept.len() as u32).collect();
        order.sort_by_key(|&at| kept[at as usize].start);
        // Each span with those it is in, interned: the path of the span it is in and its own name. A span it is in is the
        // innermost span on the same thread, or, for a thread that started work for a phase, the innermost span of the main
        // thread at that time.
        let mut paths: Vec<String> = Vec::new();
        let mut ids: HashMap<(Option<u32>, &'static str), u32> = HashMap::new();
        let mut path_of = vec![0u32; kept.len()];
        // The time of each path outside of what it contains on the same thread.
        let mut own: Vec<Vec<(Instant, Instant)>> = Vec::new();
        // By thread: the spans that are open, each with the end of what was last done in it.
        let mut open: HashMap<u64, Vec<(u32, Instant)>> = HashMap::new();
        // A span that ends before `start` is closed: its last part is its own.
        fn close(
            open: &mut Vec<(u32, Instant)>,
            kept: &[Kept],
            path_of: &[u32],
            own: &mut Vec<Vec<(Instant, Instant)>>,
            start: Instant,
            all: bool,
        ) {
            while let Some(&(at, _)) = open.last() {
                if !all && kept[at as usize].end > start {
                    break;
                }
                let (at, until) = open.pop().expect("there is one");
                let end = kept[at as usize].end;
                if until < end {
                    own[path_of[at as usize] as usize].push((until, end));
                }
            }
        }
        for &at in &order {
            let span = &kept[at as usize];
            if span.thread != main {
                close(
                    open.entry(main).or_default(),
                    &kept,
                    &path_of,
                    &mut own,
                    span.start,
                    false,
                );
            }
            let of_main = (span.thread != main)
                .then(|| {
                    open[&main]
                        .last()
                        .map(|(inside, _)| path_of[*inside as usize])
                })
                .flatten();
            let thread = open.entry(span.thread).or_default();
            close(thread, &kept, &path_of, &mut own, span.start, false);
            let parent = match thread.last().map(|(inside, _)| path_of[*inside as usize]) {
                Some(inside) => Some(inside),
                None => of_main,
            };
            let key = (parent, span.name);
            let id = match ids.get(&key) {
                Some(id) => *id,
                None => {
                    let mut path = String::new();
                    if let Some(parent) = parent {
                        path.push_str(&paths[parent as usize]);
                    }
                    path.push_str(span.name);
                    path.push_str(" > ");
                    let id = paths.len() as u32;
                    paths.push(path);
                    own.push(Vec::new());
                    ids.insert(key, id);
                    id
                }
            };
            path_of[at as usize] = id;
            if let Some(&(inside, _)) = thread.last() {
                let (_, until) = thread.last_mut().expect("there is one");
                if span.start > *until {
                    own[path_of[inside as usize] as usize].push((*until, span.start));
                }
                *until = span.end;
            }
            thread.push((at, span.start));
        }
        for (_, thread) in open.iter_mut() {
            close(thread, &kept, &path_of, &mut own, Instant::now(), true);
        }
        drop(order);
        // Each path is a phase, and so is each beginning of a path.
        let mut phases: Vec<String> = paths.clone();
        for path in &paths {
            let mut length = path.len();
            while let Some(at) = path[..length].rfind(" > ") {
                phases.push(path[..at + 3].to_string());
                length = at;
            }
        }
        phases.sort();
        phases.dedup();
        let mut rows = Vec::new();
        for path in &phases {
            let mine: Vec<&Vec<(Instant, Instant)>> = paths
                .iter()
                .zip(&own)
                .filter(|(of, _)| of.starts_with(path.as_str()) || path == "all > ")
                .map(|(_, own)| own)
                .collect();
            let Some(start) = mine
                .iter()
                .filter_map(|own| own.iter().map(|piece| piece.0).min())
                .min()
            else {
                continue;
            };
            let end = mine
                .iter()
                .flat_map(|own| own.iter().map(|piece| piece.1))
                .max()
                .expect("a start has an end");
            let wall = end - start;
            if wall < Duration::from_millis(50) && path.matches(" > ").count() > 1 {
                continue;
            }
            let mut events: Vec<(Instant, i32)> = Vec::new();
            let mut thread_time = Duration::ZERO;
            for own in mine.iter().copied() {
                for (start, end) in own {
                    thread_time += *end - *start;
                    events.push((*start, 1));
                    events.push((*end, -1));
                }
            }
            events.sort();
            let pieces = events.len() / 2;
            let mut busy = [Duration::ZERO; 6];
            let mut active = 0usize;
            let mut most = 0usize;
            let mut at = start;
            for (time, change) in events {
                let bucket = match active {
                    0 => 0,
                    1 => 1,
                    2 => 2,
                    3..=4 => 3,
                    5..=8 => 4,
                    _ => 5,
                };
                busy[bucket] += time - at;
                active = (active as i32 + change) as usize;
                most = most.max(active);
                at = time;
            }
            rows.push((start, path.clone(), wall, thread_time, busy, most, pieces));
        }
        println!(
            "\nPhases of this run (PLOKE_XTASK_TIMES), {} spans. Share of the wall time by threads busy:",
            kept.len()
        );
        println!(
            "{:<70} {:>7} {:>7} {:>8} {:>5} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>4} {:>7}",
            "phase",
            "start s",
            "wall s",
            "thread-s",
            "busy",
            "1",
            "2",
            "3-4",
            "5-8",
            "9+",
            "none",
            "max",
            "pieces"
        );
        rows.sort_by_key(|(start, path, ..)| (*start, path.len()));
        for (start, path, wall, thread_time, busy, most, pieces) in rows {
            let share = |of: Duration| 100.0 * of.as_secs_f64() / wall.as_secs_f64().max(1e-9);
            let depth = path.matches(" > ").count();
            let name = path.trim_end_matches(" > ");
            let name = name.rsplit(" > ").next().unwrap_or(name);
            let wall_s = wall.as_secs_f64();
            println!(
                "{:<70} {:>7.2} {:>7.2} {:>8.1} {:>5.1} {:>5.0}% {:>5.0}% {:>5.0}% {:>5.0}% {:>5.0}% {:>5.0}% {:>4} {:>7}",
                format!("{}{name}", "  ".repeat(depth)),
                (start - all.start).as_secs_f64(),
                wall_s,
                thread_time.as_secs_f64(),
                thread_time.as_secs_f64() / wall_s.max(1e-9),
                share(busy[1]),
                share(busy[2]),
                share(busy[3]),
                share(busy[4]),
                share(busy[5]),
                share(busy[0]),
                most,
                pieces
            );
        }
        println!(
            "all: {:.2} s wall. The shares say how much of a phase's wall time ran on that many threads at once; `none` is the share with no thread of the phase busy (it waited on another phase or on a lock).",
            whole.as_secs_f32()
        );
        println!("\nQuestions of the solver, and how often the answer was known:");
        for (name, count) in syn_parser::resolve::impls::counts::read() {
            println!("  {count:>12}  {name}");
        }
    }
}

impl<S> Layer<S> for Times
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(
        &self,
        _attrs: &tracing::span::Attributes<'_>,
        id: &tracing::span::Id,
        ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let Some(span) = ctx.span(id) else {
            return;
        };
        let number = NEXT.fetch_add(1, Relaxed);
        let parent = span
            .parent()
            .and_then(|p| p.extensions().get::<Number>().map(|n| n.0));
        let mut extensions = span.extensions_mut();
        extensions.insert(Started(Instant::now()));
        extensions.insert(Number(number));
        extensions.insert(Parent(parent));
    }

    fn on_close(&self, id: tracing::span::Id, ctx: tracing_subscriber::layer::Context<'_, S>) {
        let Some(span) = ctx.span(&id) else {
            return;
        };
        let extensions = span.extensions();
        let (Some(started), Some(number), Some(parent)) = (
            extensions.get::<Started>(),
            extensions.get::<Number>(),
            extensions.get::<Parent>(),
        ) else {
            return;
        };
        let kept = Kept {
            name: span.metadata().name(),
            thread: THREAD.with(Cell::get),
            start: started.0,
            end: Instant::now(),
            parent: parent.0,
            number: number.0,
        };
        self.0.lock().expect("no panic").push(kept);
    }
}
