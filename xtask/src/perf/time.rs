//! Time and memory of two commits, measured in turns, and whether a difference is more than noise.
//!
//! Each round runs A, B and A again. How far the two runs of A lie apart says how much of a
//! difference this machine makes by itself at this time.

use std::collections::BTreeMap;
use std::time::Duration;
use std::{fs, thread};

use itertools::Itertools;

use super::PerfError;
use super::build::Workshop;
use super::input::Input;
use super::measure::{ACTS, Act, Driver, Measured, PARTS, Times};

const ROUNDS: usize = 10;
/// Rounds in which another machine took this much of the processor's time are done again.
const STOLEN: f64 = 0.02;
/// Times are refused if this much of the processors is in use before anything runs.
const BUSY: f64 = 0.1;
/// Smaller differences are never called a change.
const LEAST: f64 = 0.03;
/// Above this, the report says that the noise hides too much.
const NOISY: f64 = 0.2;

/// Either the values of all rounds, or why there are none.
pub enum Timed {
    Refused(String),
    Done(Vec<Row>),
}

/// One quantity of an action.
pub struct Row {
    act: Act,
    name: String,
    unit: Unit,
    /// The medians of A and B.
    pub medians: [f64; 2],
    pub verdict: Verdict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Milliseconds,
    Megabytes,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    /// B took so many times what A took.
    Changed { factor: f64, limit: f64 },
    /// The first set of rounds showed a change, and the second did not.
    Unconfirmed { limit: f64 },
    /// A change by less than `limit` would not have shown.
    Unseen { limit: f64 },
}

/// The values of A, B and the second A.
type Round = [f64; 3];

pub fn measure(
    [a, b]: [&Driver; 2],
    input: &Input,
    workshop: &Workshop,
) -> Result<Timed, PerfError> {
    if let Some(busy) = wait_for_quiet()? {
        let percent = busy * 100.0;
        return Ok(Timed::Refused(format!(
            "{percent:.0} % of the processors are in use by something else"
        )));
    }
    let set = || rounds([a, b], input, workshop);
    let Some(first) = set()? else {
        return Ok(stolen());
    };
    let first_verdicts = first.iter().map(|(_, rounds)| judge(rounds));
    let first_verdicts = first_verdicts.collect_vec();
    let changed = |verdict: &Verdict| matches!(verdict, Verdict::Changed { .. });
    let mut second = None;
    if first_verdicts.iter().any(changed) {
        let Some(set) = set()? else {
            return Ok(stolen());
        };
        second = Some(set);
    }
    let rows = first.into_iter().zip(first_verdicts).enumerate();
    let rows = rows.map(|(at, ((quantity, rounds), verdict))| {
        let mut all = rounds;
        let mut verdict = verdict;
        if let Some(second) = &second {
            all.extend(&second[at].1);
            verdict = verdict.confirm(judge(&second[at].1));
        }
        let median = |side: usize| median(all.iter().map(|round| round[side]));
        Row {
            act: quantity.act,
            name: quantity.name,
            unit: quantity.unit,
            medians: [median(0), median(1)],
            verdict,
        }
    });
    Ok(Timed::Done(rows.collect()))
}

fn stolen() -> Timed {
    Timed::Refused("other machines took processor time in most rounds".to_string())
}

/// One set of rounds, by quantity. `None` if too many rounds were disturbed.
fn rounds(
    [a, b]: [&Driver; 2],
    input: &Input,
    workshop: &Workshop,
) -> Result<Option<Vec<(Quantity, Vec<Round>)>>, PerfError> {
    let run = |driver: &Driver| -> Result<Vec<(Quantity, f64)>, PerfError> {
        Ok(quantities(&driver.measure::<Times>(input, workshop, 0)?))
    };
    // Fills the caches.
    (run(a)?, run(b)?);
    let mut all: Vec<(Quantity, Vec<Round>)> = Vec::new();
    let (mut done, mut disturbed) = (0, 0);
    while done < ROUNDS {
        let before = Processor::now()?;
        // The order alternates, so that a machine that gets slower does not favour one side.
        let [first, second, third] = if done % 2 == 0 {
            [run(a)?, run(b)?, run(a)?]
        } else {
            let (second_a, b, first_a) = (run(a)?, run(b)?, run(a)?);
            [first_a, b, second_a]
        };
        if before.until(Processor::now()?).stolen > STOLEN {
            disturbed += 1;
            if disturbed > ROUNDS {
                return Ok(None);
            }
            continue;
        }
        done += 1;
        if all.is_empty() {
            let names = first.iter().map(|(quantity, _)| quantity.clone());
            all = names.map(|quantity| (quantity, Vec::new())).collect();
        }
        for (at, (quantity, rounds)) in all.iter_mut().enumerate() {
            // The parts depend on the spans of the commit. Those that both have stay.
            let of = |run: &[(Quantity, f64)]| {
                let same = run.get(at).filter(|(other, _)| other == quantity);
                same.or_else(|| run.iter().find(|(other, _)| other == quantity))
                    .map(|(_, value)| *value)
            };
            if let (Some(a), Some(b), Some(again)) = (of(&first), of(&second), of(&third)) {
                rounds.push([a, b, again]);
            }
        }
    }
    all.retain(|(_, rounds)| rounds.len() == ROUNDS);
    Ok(Some(all))
}

#[derive(Debug, Clone, PartialEq)]
struct Quantity {
    act: Act,
    name: String,
    unit: Unit,
}

fn quantities(measured: &Measured<Times>) -> Vec<(Quantity, f64)> {
    let mut all = Vec::new();
    for act in ACTS {
        let mut add = |name: String, unit, value: u64| {
            all.push((Quantity { act, name, unit }, value as f64));
        };
        let Some(times) = measured.cost(act) else {
            continue;
        };
        add("time".into(), Unit::Milliseconds, times.wall_ns);
        add("processor time".into(), Unit::Milliseconds, times.cpu_ns);
        if act.is_question() {
            continue;
        }
        add("peak memory".into(), Unit::Megabytes, times.peak_bytes);
        add(
            "resting memory".into(),
            Unit::Megabytes,
            times.resting_bytes,
        );
        for part in PARTS {
            if let Some(spent) = measured.part(act, part) {
                add(format!("time, {part}"), Unit::Milliseconds, spent.wall_ns);
            }
        }
    }
    all
}

/// Between two values, how much more the larger one is. The order does not matter.
fn apart(a: f64, b: f64) -> f64 {
    (a.max(b) / a.min(b).max(1.0)) - 1.0
}

fn judge(rounds: &[Round]) -> Verdict {
    let noise = rounds.iter().map(|[a, _, again]| apart(*a, *again));
    let noise = noise.sorted_by(f64::total_cmp).collect_vec();
    // One round may have been disturbed.
    let limit = noise[noise.len().saturating_sub(2)].max(LEAST);
    let factors = rounds.iter().map(|[a, b, _]| b.max(1.0) / a.max(1.0));
    let factor = median(factors.clone());
    let same_way = factors.filter(|other| (*other > 1.0) == (factor > 1.0));
    let clear = same_way.count() * 10 >= rounds.len() * 9;
    if clear && apart(1000.0, 1000.0 * factor) > limit {
        Verdict::Changed { factor, limit }
    } else {
        Verdict::Unseen { limit }
    }
}

/// The medians of A (0) or B (1), by action and quantity.
pub fn medians(timed: &Timed, side: usize) -> BTreeMap<String, BTreeMap<String, u64>> {
    let mut acts: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
    if let Timed::Done(rows) = timed {
        for row in rows {
            let quantities = acts.entry(row.act.to_string()).or_default();
            quantities.insert(row.name.clone(), row.medians[side] as u64);
        }
    }
    acts
}

impl Verdict {
    fn confirm(self, second: Self) -> Self {
        let limit = self.limit().max(second.limit());
        match (self, second) {
            (Self::Changed { factor: a, .. }, Self::Changed { factor: b, .. })
                if (a > 1.0) == (b > 1.0) =>
            {
                let factor = (a * b).sqrt();
                Self::Changed { factor, limit }
            }
            (Self::Unseen { .. }, Self::Unseen { .. }) => Self::Unseen { limit },
            _ => Self::Unconfirmed { limit },
        }
    }

    fn limit(self) -> f64 {
        match self {
            Self::Changed { limit, .. } | Self::Unconfirmed { limit } | Self::Unseen { limit } => {
                limit
            }
        }
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let limit = self.limit() * 100.0;
        match self {
            Self::Changed { factor, .. } => {
                let more = if *factor > 1.0 { "MORE" } else { "less" };
                write!(f, "{more}: x{factor:.2} (noise {limit:.0} %)")
            }
            Self::Unconfirmed { .. } => {
                write!(f, "no change confirmed; the second set of rounds disagrees")
            }
            Self::Unseen { limit: high } if *high > NOISY => {
                write!(f, "too noisy: a change by less than {limit:.0} % is hidden")
            }
            Self::Unseen { .. } => {
                write!(f, "no change seen; less than {limit:.0} % would not show")
            }
        }
    }
}

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let values = values.sorted_by(f64::total_cmp).collect_vec();
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        (values[middle - 1] + values[middle]) / 2.0
    }
}

pub fn show(name: &str, timed: &Timed) {
    let rows = match timed {
        Timed::Refused(reason) => {
            println!("\n{name}: NO TIMES. {reason}. Only the counts hold.");
            return;
        }
        Timed::Done(rows) => rows,
    };
    println!("\n{name}, {ROUNDS} rounds of A, B and A; medians");
    let totals = rows
        .iter()
        .filter(|row| row.unit == Unit::Milliseconds && !row.name.starts_with("time,"));
    let (noisy, clear): (Vec<_>, Vec<_>) = totals.partition(|row| row.verdict.limit() > NOISY);
    if noisy.len() > clear.len() {
        println!("THIS MACHINE IS TOO NOISY for most times now. Trust the counts.");
    }
    println!("{:<38} {:>12} {:>12}", "", "A", "B");
    for (act, rows) in &rows.iter().chunk_by(|row| row.act) {
        println!("{act}");
        for row in rows {
            let show = |value: f64| match row.unit {
                Unit::Milliseconds => format!("{:.1} ms", value / 1e6),
                Unit::Megabytes => format!("{:.1} MB", value / 1e6),
            };
            let [a, b] = row.medians.map(show);
            println!("  {:<36} {a:>12} {b:>12}  {}", row.name, row.verdict);
        }
    }
}

/// Waits up to a minute for other work on this machine to end, such as the build before this.
/// Returns the share of the processors that is still in use, if it is too much.
fn wait_for_quiet() -> Result<Option<f64>, PerfError> {
    let mut busy = 0.0;
    for _ in 0..12 {
        let before = Processor::now()?;
        thread::sleep(Duration::from_secs(5));
        busy = before.until(Processor::now()?).busy;
        if busy < BUSY {
            return Ok(None);
        }
    }
    Ok(Some(busy))
}

/// The first line of `/proc/stat`: ticks of all processors since the start.
struct Processor {
    total: u64,
    idle: u64,
    stolen: u64,
}

/// Shares of the ticks between two moments.
struct Shares {
    busy: f64,
    stolen: f64,
}

impl Processor {
    fn now() -> Result<Self, PerfError> {
        let path = "/proc/stat";
        let text = fs::read_to_string(path).map_err(super::file_error(path.as_ref()))?;
        let line = text.lines().next().unwrap_or_default();
        let ticks = line.split_whitespace().skip(1).map(str::parse);
        let ticks: Vec<u64> = ticks.collect::<Result<_, _>>().unwrap_or_default();
        // user, nice, system, idle, iowait, irq, softirq, steal
        let [.., stolen] = *ticks.get(..8).ok_or_else(|| PerfError::Format {
            path: path.into(),
            message: line.to_string(),
        })?
        else {
            unreachable!("eight are not none")
        };
        Ok(Self {
            total: ticks[..8].iter().sum(),
            idle: ticks[3] + ticks[4],
            stolen,
        })
    }

    fn until(&self, later: Self) -> Shares {
        let total = (later.total - self.total).max(1) as f64;
        Shares {
            busy: 1.0 - (later.idle - self.idle) as f64 / total,
            stolen: (later.stolen - self.stolen) as f64 / total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten rounds in which A takes 100 ms, its second run `noise` more or less, and B as given.
    fn rounds(noise: f64, b: impl Fn(usize) -> f64) -> Vec<Round> {
        let ms = |value: f64| value * 1e6;
        (0..10)
            .map(|at| {
                let again = if at % 2 == 0 {
                    1.0 + noise
                } else {
                    1.0 / (1.0 + noise)
                };
                [ms(100.0), ms(b(at)), ms(100.0 * again)]
            })
            .collect()
    }

    fn changed(rounds: &[Round]) -> bool {
        matches!(judge(rounds), Verdict::Changed { .. })
    }

    #[test]
    fn a_change_must_be_larger_than_the_noise() {
        assert!(changed(&rounds(0.05, |_| 110.0)));
        assert!(changed(&rounds(0.05, |_| 90.0)));
        assert!(!changed(&rounds(0.15, |_| 110.0)));
        assert!(!changed(&rounds(0.0, |_| 102.0)));
        assert!(!changed(&rounds(0.05, |_| 100.0)));
    }

    #[test]
    fn a_change_must_show_in_nine_of_ten_rounds() {
        let slower = |rare: usize| move |at: usize| if at < rare { 90.0 } else { 120.0 };
        assert!(changed(&rounds(0.05, slower(1))));
        assert!(!changed(&rounds(0.05, slower(2))));
    }

    #[test]
    fn one_disturbed_round_does_not_widen_the_limit() {
        let mut rounds = rounds(0.04, |_| 110.0);
        rounds[3][2] *= 3.0;
        assert!(changed(&rounds));
        rounds[4][2] *= 3.0;
        assert!(!changed(&rounds));
        assert!(judge(&rounds).to_string().starts_with("too noisy"));
    }

    #[test]
    fn a_change_counts_only_if_a_second_set_shows_it_the_same_way() {
        let more = Verdict::Changed {
            factor: 1.5,
            limit: 0.05,
        };
        let less = Verdict::Changed {
            factor: 0.5,
            limit: 0.05,
        };
        let unseen = Verdict::Unseen { limit: 0.05 };
        assert!(matches!(more.confirm(more), Verdict::Changed { .. }));
        for second in [less, unseen] {
            assert!(matches!(more.confirm(second), Verdict::Unconfirmed { .. }));
        }
        assert_eq!(unseen.confirm(unseen), unseen);
    }
}
