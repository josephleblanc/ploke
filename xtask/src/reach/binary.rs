//! `--binary`: judges what `check-reach` says by the machine code of real programs. There each call names its target, with the
//! types filled in, and the calls are followed to the end.
//!
//! A judge and never a permission. It knows one debug build for one target, and only code that these programs use. A call of a
//! `dyn` or of a function in a value is unknown to it. A piece without a function in the programs is not judged at all.
//!
//! Run it after each merge that lets something new be `clear`: `cargo xtask check-reach --binary ploke-tui ploke-eval`. A `clear`
//! piece that reaches something on the list is a hole, and an error. Closures that it cannot tell from others of their function are
//! only listed, unless all of these are `clear`. After a change of the walk itself run `--binary --programs`.
//!
//! `xtask/reach/cut.txt` loosens the judge. A new line there needs a reason, and a second person or agent who has checked it.

mod bottom;
mod cases;
mod cut;
mod doors;
mod drops;
mod names;
mod program;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cargo_metadata::Message;
use itertools::Itertools;

use self::cut::Cuts;
use self::doors::Doors;
use self::drops::Below;
use self::names::Name;
use self::program::{Entry, Program};
use super::closures::Number;
use super::facts::{Facts, Piece, PieceKind};
use super::lists::{Forbidden, Guard};
use super::spread::{Verdict, spread};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// `HashMap` uses it, so it is counted on its own: a hole through something else must not be lost among these.
const ARCH: &str = "std::arch";
/// A `fmt` of ours writes into what somebody above has given to the `Formatter`, and that can be ours.
const FORMATS: [&str; 9] = [
    "Display", "Debug", "Pointer", "LowerHex", "UpperHex", "LowerExp", "UpperExp", "Octal",
    "Binary",
];
/// How many of a list are printed.
const SHOWN: usize = 25;

pub fn run(args: &[String], forbidden: &Forbidden) -> Result<(), XtaskError> {
    let cut = Cuts::read(Path::new("."))?;
    let (asked, args) = match args {
        [first, rest @ ..] if ["--drops", "--bottom"].contains(&&first[..]) => (&first[..], rest),
        _ => ("", args),
    };
    match args {
        [] => return Err(XtaskError::new(super::USAGE)),
        [one] if one == "--programs" => return cases::run(forbidden, &cut),
        _ => {}
    }
    let doors = Doors::ask(Path::new("."), forbidden, true)?;
    let facts = super::facts_of(Path::new("."), forbidden)?;
    let files = built(args)?;
    let ours = facts
        .pieces
        .iter()
        .map(|piece| piece.package.replace('-', "_"));
    let ours: HashSet<_> = ours.collect();
    if asked == "--bottom" {
        return bottom::print(&files, &doors, &cut, &ours);
    }
    // Each is a minute of `objdump`.
    let read = |file: &PathBuf| Program::read(file, &doors, &cut, &ours);
    let programs: Vec<_> = std::thread::scope(|scope| {
        let running: Vec<_> = files
            .iter()
            .map(|file| scope.spawn(|| read(file)))
            .collect();
        let ends = running.into_iter().map(|one| one.join().expect("no panic"));
        ends.collect::<Result<_, _>>()
    })?;
    if asked == "--drops" {
        drops::print(&programs, &Below::read(Path::new("."))?, &ours);
        return Ok(());
    }
    let compared = compare(&facts, forbidden, &programs);
    println!("{}", compared.text(&files, &doors));
    match compared.holes.len() + compared.by_arch.len() {
        0 => Ok(()),
        count => Err(XtaskError::new(format!(
            "{count} pieces are `clear` and reach something on the list"
        ))),
    }
}

/// Builds the programs of the packages. Their debug information would take gigabytes.
fn built(packages: &[String]) -> Result<Vec<PathBuf>, XtaskError> {
    let mut command = Command::new("cargo");
    command.args([
        "build",
        "--locked",
        "--quiet",
        "--bins",
        "--message-format=json",
    ]);
    for package in packages {
        let own = format!("profile.dev.package.{package}");
        command.args(["-p", package]);
        command.args(["--config", &format!("{own}.debug=0")]);
        command.args(["--config", &format!("{own}.strip=\"debuginfo\"")]);
    }
    let mut child = command
        .env("CARGO_INCREMENTAL", "0")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| failed("cargo", e))?;
    let output = BufReader::new(child.stdout.take().expect("it is piped"));
    let mut files = Vec::new();
    for message in Message::parse_stream(output) {
        if let Message::CompilerArtifact(made) = message.map_err(|e| failed("cargo", e))?
            && !made.target.is_custom_build()
        {
            files.extend(made.executable.map(PathBuf::from));
        }
    }
    let status = child.wait().map_err(|e| failed("cargo", e))?;
    match (status.success(), files.is_empty()) {
        (false, _) => Err(failed("cargo build", status)),
        (_, true) => Err(failed("cargo build", "no program in these packages")),
        _ => Ok(files),
    }
}

/// What the programs say of a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Judged {
    /// A const or static: rustc works it out while it compiles, and it leaves no function.
    Value,
    NotThere,
    /// What is reached stands in tables that it fills, and it calls nothing from a table.
    OnlyTables,
    /// Nothing is reached, but the code of an `async fn` or of a closure is missing, as nobody runs it.
    InPart,
    Nothing,
    Unknown,
    OnList,
}

impl Judged {
    const ALL: [Self; 7] = [
        Self::Nothing,
        Self::OnlyTables,
        Self::Unknown,
        Self::OnList,
        Self::InPart,
        Self::NotThere,
        Self::Value,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Value => "const or static",
            Self::NotThere => "not in the programs",
            Self::OnlyTables => "only fills tables",
            Self::InPart => "only a part is there",
            Self::Nothing => "reaches nothing",
            Self::Unknown => "none, more is unknown",
            Self::OnList => "on the list",
        }
    }
}

#[derive(Debug, Default)]
struct Compared {
    counts: BTreeMap<(Verdict, Judged), usize>,
    /// Pieces that cannot be told from one of another verdict, such as closures of a function whose numbers are not certain.
    mixed: usize,
    /// `clear` pieces that reach something on the list, with the way.
    holes: Vec<String>,
    /// Closures that are `clear`, and cannot be told from others of their function that are not. One of all these, or the code of
    /// an `async` block or `async fn` around them, reaches the list.
    together: Vec<String>,
    /// The same as `holes` if that is only `ARCH`.
    by_arch: Vec<String>,
    /// All pieces that reach only `ARCH` of the list.
    only_arch: BTreeMap<Verdict, usize>,
    /// `clear` pieces that can run something unknown.
    unknown: Vec<String>,
    /// For each reached entry the pieces that reach it, and those that reach nothing else on the list.
    entries: BTreeMap<String, (usize, usize)>,
    /// `forbidden` pieces that reach nothing.
    quiet: Vec<String>,
}

fn compare(facts: &Facts, forbidden: &Forbidden, programs: &[Program]) -> Compared {
    let spread = spread(facts, forbidden, &Guard::none(facts));
    let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (number, piece) in facts.pieces.iter().enumerate() {
        if !piece.is_test {
            let key = Name::read(&piece.path).key();
            by_name.entry(key).or_default().push(number);
        }
    }
    let is_other = |key: &str| by_name.contains_key(key);
    let mut compared = Compared::default();
    let of_name = by_name.values().flat_map(|pieces| {
        let number = |piece: &&usize| facts.pieces[**piece].closure.clone();
        pieces.iter().into_group_map_by(number).into_iter().sorted()
    });
    for (closure, pieces) in of_name {
        let verdicts = pieces.iter().map(|piece| spread.reach[**piece].verdict);
        let verdicts: BTreeSet<_> = verdicts.collect();
        let piece = &facts.pieces[*pieces[0]];
        let name = Name::read(&piece.path);
        let mut found = Vec::new();
        for program in programs {
            let own = match &closure {
                Some(number) => program.numbered(&name, number, is_other),
                None => program.named(&name, is_other),
            };
            found.extend(own.into_iter().map(|at| (program, at)));
        }
        let reached = found.iter().flat_map(|(program, at)| program.reached(*at));
        let reached: BTreeSet<_> = reached.collect();
        let is_door = |entry: &&Entry| **entry != Entry::Unknown;
        let doors: Vec<_> = reached.iter().filter(is_door).collect();
        let by = name.of_trait.as_deref();
        let judged = match () {
            () if piece.kind == PieceKind::Value => Judged::Value,
            () if found.is_empty() => Judged::NotThere,
            () if !doors.is_empty()
                && found
                    .iter()
                    .all(|(program, at)| program.only_fills_tables(*at)) =>
            {
                Judged::OnlyTables
            }
            () if !doors.is_empty() => Judged::OnList,
            () if !reached.is_empty() => Judged::Unknown,
            () if by.is_some_and(|by| FORMATS.contains(&names::last(by))) => Judged::Unknown,
            () if is_in_part(piece, &name, &by_name, programs) => Judged::InPart,
            () => Judged::Nothing,
        };
        for door in &doors {
            let (all, alone) = compared.entries.entry(door.to_string()).or_default();
            *all += pieces.len();
            *alone += if doors.len() == 1 { pieces.len() } else { 0 };
        }
        let place = format!("{} {}:{}", piece.path, piece.file, piece.line);
        let way = |entry: &Entry| {
            let mut ways = found
                .iter()
                .filter_map(|(program, at)| program.way(*at, entry));
            let way = ways.next().unwrap_or_default().join("\n      > ");
            format!("{place}\n      {entry}\n      {way}")
        };
        if verdicts.contains(&Verdict::Clear) {
            let is_certain = closure.as_ref().is_none_or(Number::is_certain);
            match judged {
                Judged::OnList if !is_certain && verdicts.len() > 1 => {
                    compared.together.push(way(doors[0]));
                }
                Judged::OnList => match doors.iter().find(|door| !is_arch(door)) {
                    Some(door) => compared.holes.push(way(door)),
                    None => compared.by_arch.push(way(doors[0])),
                },
                Judged::Unknown => compared.unknown.push(way(&Entry::Unknown)),
                _ => {}
            }
        }
        let Ok(verdict) = verdicts.into_iter().exactly_one() else {
            compared.mixed += pieces.len();
            continue;
        };
        if judged == Judged::OnList && doors.iter().all(|door| is_arch(door)) {
            *compared.only_arch.entry(verdict).or_default() += pieces.len();
        }
        if verdict == Verdict::Forbidden && judged == Judged::Nothing {
            compared.quiet.push(place);
        }
        *compared.counts.entry((verdict, judged)).or_default() += pieces.len();
    }
    compared
}

fn is_arch(entry: &Entry) -> bool {
    matches!(entry, Entry::Door(door) if door.path == ARCH)
}

/// Whether closures of a function, or the code of an `async fn`, have no function in the programs.
fn is_in_part(
    piece: &Piece,
    name: &Name,
    by_name: &BTreeMap<String, Vec<usize>>,
    programs: &[Program],
) -> bool {
    let inner = Name {
        path: format!("{}::{{closure}}", name.path),
        of_trait: name.of_trait.clone(),
    };
    let written = by_name.get(&inner.key()).map_or(0, Vec::len) + usize::from(is_async(piece));
    let is_other = |key: &str| by_name.contains_key(key);
    let made = programs
        .iter()
        .map(|program| program.versions(&inner, is_other));
    piece.kind != PieceKind::Closure && made.max().unwrap_or(0) < written
}

/// Says yes if the source is not found.
fn is_async(piece: &Piece) -> bool {
    // A piece has the path from the folder above its package.
    let folders = ["", "crates", "crates/ingest"].iter();
    let mut texts = folders
        .filter_map(|folder| std::fs::read_to_string(Path::new(folder).join(&piece.file)).ok());
    let Some(text) = texts.next() else {
        return true;
    };
    let mut lines = text.lines().skip(piece.line.saturating_sub(1));
    lines
        .find(|line| line.contains("fn "))
        .is_some_and(|line| line.contains("async "))
}

impl Compared {
    fn text(&self, files: &[PathBuf], doors: &Doors) -> String {
        let count = |verdict, judged| self.counts.get(&(verdict, judged)).copied().unwrap_or(0);
        let mut out = vec![
            "A judge and never a permission: one debug build, one target, only code that these programs use.".to_string(),
            "A call of a `dyn` or of a function in a value is unknown here. Panics are not followed.".to_string(),
            "What a `fmt` of ours writes into is given by its caller, so a `fmt` alone is unknown.".to_string(),
            format!("Programs: {}", files.iter().map(|file| file.display()).join(", ")),
            format!("Not visible in machine code: {}", doors.unseen.join(", ")),
            format!("Not in this build: {}\n", doors.elsewhere.join(", ")),
        ];
        let labels = Judged::ALL
            .iter()
            .map(|judged| format!("{:>22}", judged.label()));
        out.push(format!("{:<12}{}", "", labels.collect::<String>()));
        for verdict in Verdict::ALL {
            let counts = Judged::ALL.iter();
            let counts = counts.map(|judged| format!("{:>22}", count(verdict, *judged)));
            let counts: String = counts.collect();
            out.push(format!("{:<12}{counts}", verdict.label()));
        }
        let only = Verdict::ALL.iter().map(|verdict| {
            let count = self.only_arch.get(verdict).copied().unwrap_or(0);
            format!("{} {count}", verdict.label())
        });
        out.push(format!(
            "On the list only through `{ARCH}`: {}",
            only.collect_vec().join(", ")
        ));
        out.push(format!(
            "Not in the table, as pieces with one name have different answers: {}",
            self.mixed
        ));
        let judged = [
            Judged::Nothing,
            Judged::OnlyTables,
            Judged::Unknown,
            Judged::OnList,
        ];
        let judged = judged
            .into_iter()
            .map(|judged| count(Verdict::Clear, judged));
        let judged: usize = judged.sum();
        let not_there =
            count(Verdict::Clear, Judged::NotThere) + count(Verdict::Clear, Judged::InPart);
        out.push(format!(
            "\nOf {} `clear` functions {judged} were compared. {not_there} are not there, or not all of their code. Nothing is known of them.",
            judged + not_there,
        ));
        let mut list = |title: &str, all: &[String], shown: usize| {
            out.push(format!("\n{title}: {}", all.len()));
            out.extend(all.iter().take(shown).map(|one| format!("  {one}")));
        };
        list(
            "`clear`, and on the list in a program",
            &self.holes,
            usize::MAX,
        );
        list(
            "`clear`, and on the list only through `std::arch`",
            &self.by_arch,
            SHOWN,
        );
        list(
            "Closures that are `clear`, and cannot be told from others of their function, one of which is on the list. Not judged",
            &self.together,
            SHOWN,
        );
        list("`clear`, and something unknown runs", &self.unknown, SHOWN);
        list(
            "`forbidden`, and reaches nothing in a program",
            &self.quiet,
            SHOWN,
        );
        out.push(
            "\nWhat is reached: pieces that reach it, and those that reach nothing else on the list"
                .to_string(),
        );
        let entries = self
            .entries
            .iter()
            .sorted_by_key(|(_, (all, _))| usize::MAX - all);
        for (entry, (all, alone)) in entries.take(2 * SHOWN) {
            out.push(format!("  {all:>6} {alone:>6}  {entry}"));
        }
        out.join("\n")
    }
}
