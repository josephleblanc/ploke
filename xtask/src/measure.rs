//! `cargo xtask measure`: what a change costs in indexing, rescanning and looking things up.
//!
//! Builds `crates/ploke-tui/examples/ingest_cost.rs` at two commits, runs both on the same packages and
//! compares. Counts of allocations hardly vary between runs, so they show a cost that times would hide.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::compare_rustc::{failed, package_dir};
use crate::{XtaskError, workspace_root};

const PROGRAM: &str = "crates/ploke-tui/examples/ingest_cost.rs";
/// Published packages: unlike ploke's own crates, they are the same at every commit.
const PACKAGES: [&str; 3] = ["semver-1.0.27", "syn-2.0.100", "tokio-1.52.3"];
/// Files of the generated packages. Each has four times as many as the one before.
const SIZES: [usize; 3] = [25, 100, 400];
/// Members of the generated workspace, each a generated package of the smallest size. Shows a cost that grows with
/// the crates that are stored beside the one that is worked on.
const MEMBERS: usize = 30;
const TIME: &str = "time_us";
const USAGE: &str = "usage: cargo xtask measure <base commit> [<head commit>] [--runs N] [--all]\n\
    Without a head commit, the working tree is measured. --all also lists what did not change.";

type Figure = (String, String);
/// Every value that was measured for a step and metric.
type Figures = BTreeMap<Figure, Vec<u64>>;

struct Version {
    label: String,
    program: PathBuf,
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let (mut commits, mut runs, mut all) = (Vec::new(), 3, false);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--all" => all = true,
            "--runs" => {
                let count = args.next().and_then(|n| n.parse().ok());
                runs = count.filter(|n| *n > 0).ok_or_else(|| usage("--runs"))?;
            }
            _ if arg.starts_with('-') => return Err(usage(&arg)),
            _ => commits.push(arg),
        }
    }
    let (base, head) = match commits.as_slice() {
        [base] => (build(&short_hash(base)?, None)?, build_working_tree()?),
        [base, head] => (
            build(&short_hash(base)?, None)?,
            build(&short_hash(head)?, None)?,
        ),
        _ => return Err(usage("commits")),
    };

    let folder = workspace_root()?.join("target/measure");
    let mut inputs = Vec::new();
    for package in PACKAGES {
        inputs.push((package.to_string(), package_dir(package)?));
    }
    let name = format!("workspace-{MEMBERS}");
    inputs.push((name.clone(), generate_workspace(&folder.join(name))?));
    // Last, since the growth is that between the last two
    for size in SIZES {
        let name = format!("generated-{size}");
        let root = generate(&folder.join(&name), "generated", size)?;
        inputs.push((name, root));
    }

    println!("base {}, head {}", base.label, head.label);
    let mut measured = Vec::new();
    for (name, package) in &inputs {
        eprintln!("measuring {name}");
        let (mut old, mut new) = (Figures::new(), Figures::new());
        for _ in 0..2 {
            measure(&base, "counts", package, &mut old)?;
            measure(&head, "counts", package, &mut new)?;
        }
        // Alternating, so that a machine that gets slower slows both.
        for _ in 0..runs {
            measure(&base, "time", package, &mut old)?;
            measure(&head, "time", package, &mut new)?;
        }
        measured.push((name.as_str(), old, new));
    }
    print_growth(&measured);
    print_rescan_share(&measured);
    print_changes(&measured, all);
    Ok(())
}

fn usage(wrong: &str) -> XtaskError {
    failed(wrong, USAGE)
}

// ---- Building ----------------------------------------------------------------------------------

fn output(command: &mut Command) -> Result<String, XtaskError> {
    let done = command
        .output()
        .map_err(|e| failed(format!("{command:?}"), e))?;
    if !done.status.success() {
        let error = String::from_utf8_lossy(&done.stderr);
        return Err(failed(format!("{command:?}"), error));
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

fn git(folder: &Path, args: &[&str]) -> Result<String, XtaskError> {
    let printed = output(Command::new("git").current_dir(folder).args(args))?;
    Ok(printed.trim().to_string())
}

fn short_hash(commit: &str) -> Result<String, XtaskError> {
    let commit = format!("{commit}^{{commit}}");
    git(&workspace_root()?, &["rev-parse", "--short", &commit])
}

/// Builds a commit that has the files of the working tree, new ones too. It is on no branch, and the index of
/// the user is not touched.
fn build_working_tree() -> Result<Version, XtaskError> {
    let root = workspace_root()?;
    let index = git(&root, &["rev-parse", "--git-path", "measure-index"])?;
    let with_index = |args: &[&str]| {
        let mut command = Command::new("git");
        command.current_dir(&root).env("GIT_INDEX_FILE", &index);
        output(command.args(args)).map(|printed| printed.trim().to_string())
    };
    with_index(&["read-tree", "HEAD"])?;
    with_index(&["add", "--all"])?;
    let files = with_index(&["write-tree"])?;
    let commit = git(
        &root,
        &["commit-tree", &files, "-p", "HEAD", "-m", "measured"],
    )?;
    build(&commit, Some("working tree"))
}

/// Builds a commit, with the measuring program as it is now. All versions are built in the same folder, and
/// nothing else is built there: Cargo tells by the times of files what is up to date, so with a second source
/// folder it can take the code of one for that of the other.
fn build(commit: &str, label: Option<&str>) -> Result<Version, XtaskError> {
    let root = workspace_root()?;
    let folder = root.join("target/measure");
    let source = folder.join("source");
    if source.exists() {
        let checkout = ["checkout", "--quiet", "--force", "--detach", commit];
        git(&source, &checkout)?;
    } else {
        let path = source.display().to_string();
        git(&root, &["worktree", "prune"])?;
        git(
            &root,
            &["worktree", "add", "--quiet", "--detach", &path, commit],
        )?;
    }
    let program = source.join(PROGRAM);
    std::fs::create_dir_all(program.parent().expect("a file in a folder"))
        .and_then(|()| std::fs::copy(root.join(PROGRAM), &program))
        .map_err(|e| failed(program.display(), e))?;

    let label = label.unwrap_or(commit).to_string();
    eprintln!("building {label}");
    let target = folder.join("build");
    let args = "build --release --locked -p ploke-tui --example ingest_cost";
    output(
        Command::new("cargo")
            .current_dir(&source)
            .env("CARGO_TARGET_DIR", &target)
            .args(args.split(' ')),
    )?;
    // The next build overwrites it.
    let kept = folder.join(label.replace(' ', "-"));
    std::fs::copy(target.join("release/examples/ingest_cost"), &kept)
        .map_err(|e| failed(kept.display(), e))?;
    Ok(Version {
        label,
        program: kept,
    })
}

fn write(path: PathBuf, text: &str) -> Result<(), XtaskError> {
    std::fs::create_dir_all(path.parent().expect("a file in a folder"))
        .and_then(|()| std::fs::write(&path, text))
        .map_err(|e| failed(path.display(), e))
}

fn generate_workspace(root: &Path) -> Result<PathBuf, XtaskError> {
    for number in 0..MEMBERS {
        let name = format!("member{number}");
        generate(&root.join(&name), &name, SIZES[0])?;
    }
    let manifest = "[workspace]\nmembers = [\"member*\"]\nresolver = \"2\"\n";
    write(root.join("Cargo.toml"), manifest)?;
    Ok(root.to_path_buf())
}

/// A package of `size` files with the same content, to see how a cost grows.
fn generate(root: &Path, name: &str, size: usize) -> Result<PathBuf, XtaskError> {
    let mut lib = String::new();
    for number in 0..size {
        lib += &format!("pub mod part{number};\n");
        let next = (number + 1) % size;
        write(
            root.join(format!("src/part{number}.rs")),
            &format!(
                "use crate::part{next}::Lamp as Other;\n\
                 pub struct Lamp {{ pub watts: u32, pub next: Option<Box<Other>> }}\n\
                 pub trait Shine {{ fn shine(&self) -> u32; }}\n\
                 impl Shine for Lamp {{ fn shine(&self) -> u32 {{ self.watts }} }}\n\
                 impl Lamp {{ pub fn new(watts: u32) -> Self {{ Self {{ watts, next: None }} }} }}\n\
                 pub fn swap(lamp: &Lamp, other: Other) -> Vec<Other> {{ vec![other] }}\n"
            ),
        )?;
    }
    write(root.join("src/lib.rs"), &lib)?;
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write(root.join("Cargo.toml"), &manifest)?;
    Ok(root.to_path_buf())
}

// ---- Measuring ---------------------------------------------------------------------------------

fn measure(
    version: &Version,
    mode: &str,
    package: &Path,
    figures: &mut Figures,
) -> Result<(), XtaskError> {
    let printed = output(Command::new(&version.program).arg(mode).arg(package))?;
    for line in printed.lines() {
        let [step, metric, value] = line.split(' ').collect::<Vec<_>>()[..] else {
            return Err(failed(line, "not `step metric value`"));
        };
        let value = value.parse().map_err(|e| failed(line, e))?;
        let figure = (step.to_string(), metric.to_string());
        figures.entry(figure).or_default().push(value);
    }
    Ok(())
}

fn least(figures: &Figures, step: &str, metric: &str) -> Option<u64> {
    let values = figures.get(&(step.to_string(), metric.to_string()))?;
    values.iter().min().copied()
}

#[derive(Debug, PartialEq)]
enum Moved {
    /// Runs of one version reach into those of the other, or it is below 1%.
    No,
    /// Outside the runs of the other version, but small enough to be chance.
    Perhaps,
    Yes,
}

fn moved(metric: &str, old: &[u64], new: &[u64]) -> Moved {
    let range = |values: &[u64]| (values.iter().min().copied(), values.iter().max().copied());
    let ((old_min, old_max), (new_min, new_max)) = (range(old), range(new));
    let (Some(from), Some(to)) = (old_min, new_min) else {
        return Moved::Yes;
    };
    let share = from.abs_diff(to) as f64 / from.max(1) as f64;
    // The peak depends on which files happen to be parsed at the same moment.
    let varies = metric == TIME || metric == "peak_bytes";
    if new_min <= old_max && new_max >= old_min || metric != "rows" && share < 0.01 {
        Moved::No
    } else if varies && share < 0.10 {
        Moved::Perhaps
    } else {
        Moved::Yes
    }
}

// ---- Report ------------------------------------------------------------------------------------

type Measured<'a> = (&'a str, Figures, Figures);

/// 0: the cost does not depend on the size of the package. 1: it doubles with it. More: it grows faster.
fn growth(small: Option<u64>, large: Option<u64>) -> Option<f64> {
    let times = SIZES[2] as f64 / SIZES[1] as f64;
    Some((large? as f64 / small?.max(1) as f64).ln() / times.ln())
}

fn print_growth(measured: &[Measured]) {
    let [.., (_, old_small, new_small), (_, old_large, new_large)] = measured else {
        return;
    };
    println!("\nGrowth with the number of files (0: none, 1: in proportion)");
    println!("{:<18} {:>17} {:>17}", "", "base", "head");
    println!(
        "{:<18} {:>8} {:>8} {:>8} {:>8}",
        "", "allocs", "bytes", "allocs", "bytes"
    );
    let steps: BTreeSet<_> = new_large.keys().map(|(step, _)| step).collect();
    for step in steps {
        let of = |small, large, metric| {
            let growth = growth(least(small, step, metric), least(large, step, metric));
            growth.map_or("-".to_string(), |growth| format!("{growth:.2}"))
        };
        println!(
            "{step:<18} {:>8} {:>8} {:>8} {:>8}",
            of(old_small, old_large, "allocations"),
            of(old_small, old_large, "allocated_bytes"),
            of(new_small, new_large, "allocations"),
            of(new_small, new_large, "allocated_bytes")
        );
    }
}

fn print_rescan_share(measured: &[Measured]) {
    println!("\nRescan after one comment, as a share of indexing the whole package");
    println!("{:<18} {:>17} {:>17}", "", "base", "head");
    println!(
        "{:<18} {:>8} {:>8} {:>8} {:>8}",
        "", "alloc", "time", "alloc", "time"
    );
    for (package, old, new) in measured {
        let share = |figures, metric| {
            let rescan = least(figures, "rescan_comment", metric);
            match (rescan, least(figures, "index", metric)) {
                (Some(rescan), Some(index)) => format!("{}%", rescan * 100 / index.max(1)),
                _ => "-".to_string(),
            }
        };
        println!(
            "{package:<18} {:>8} {:>8} {:>8} {:>8}",
            share(old, "allocated_bytes"),
            share(old, TIME),
            share(new, "allocated_bytes"),
            share(new, TIME)
        );
    }
}

fn print_changes(measured: &[Measured], all: bool) {
    const METRICS: [&str; 6] = [
        TIME,
        "allocations",
        "allocated_bytes",
        "peak_bytes",
        "resting_bytes",
        "rows",
    ];
    println!(
        "\nWhat changed, head against base. `.`: runs of the two overlap, or less than 1%. `?`: no overlap, but\n\
         less than 10%, which can be chance: measure again with more --runs. `peak`: above the start of the step"
    );
    println!(
        "{:<14} {:<17} {:>21} {:>9} {:>9} {:>9} {:>9} {:>9} {:>9}",
        "", "", "ms", "time", "allocs", "bytes", "peak", "resting", "rows"
    );
    for (package, old, new) in measured {
        let steps: BTreeSet<_> = old.keys().chain(new.keys()).map(|(step, _)| step).collect();
        for step in steps {
            let changes = METRICS.map(|metric| change(old, new, step, metric));
            if !all && changes.iter().all(|change| change == "." || change == "-") {
                continue;
            }
            let ms = |figures| {
                let time = least(figures, step, TIME);
                time.map_or("-".to_string(), |us| format!("{:.1}", us as f64 / 1000.0))
            };
            print!(
                "{package:<14} {step:<17} {:>21}",
                format!("{} -> {}", ms(old), ms(new))
            );
            for change in changes {
                print!(" {change:>9}");
            }
            println!();
        }
    }
}

/// How much a figure changed, `.` if it did not, and `-` if the step has no such figure.
fn change(old: &Figures, new: &Figures, step: &str, metric: &str) -> String {
    let figure = (step.to_string(), metric.to_string());
    match (old.get(&figure), new.get(&figure)) {
        (None, None) => "-".to_string(),
        (None, Some(_)) => "new".to_string(),
        (Some(_), None) => "gone".to_string(),
        (Some(from), Some(to)) => {
            let mark = match moved(metric, from, to) {
                Moved::No => return ".".to_string(),
                Moved::Perhaps => "?",
                Moved::Yes => "",
            };
            let (from, to) = (least(old, step, metric), least(new, step, metric));
            let (from, to) = (from.unwrap_or(0) as f64, to.unwrap_or(0) as f64);
            format!("{:+.0}%{mark}", (to / from.max(1.0) - 1.0) * 100.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_figure_moved_only_beyond_its_spread() {
        assert_eq!(moved(TIME, &[100, 120], &[110, 130]), Moved::No, "overlap");
        let steady = moved(TIME, &[100, 101], &[108, 109]);
        assert_eq!(steady, Moved::Perhaps, "shown, since it can be real");
        assert_eq!(moved(TIME, &[100, 120], &[121, 130]), Moved::Yes);
        let calls = |old: &[u64], new: &[u64]| moved("allocations", old, new);
        assert_eq!(calls(&[1000, 1000], &[1011, 1012]), Moved::Yes);
        assert_eq!(calls(&[1000, 1000], &[1009, 1009]), Moved::No);
        assert_eq!(calls(&[1000], &[900]), Moved::Yes, "less is a change");
        let one_lost = moved("rows", &[100_000], &[99_999]);
        assert_eq!(one_lost, Moved::Yes, "no row is lost by chance");
    }

    #[test]
    fn growth_is_zero_for_a_constant_and_one_for_a_proportional_cost() {
        assert_eq!(growth(Some(70), Some(70)), Some(0.0));
        assert_eq!(growth(Some(70), Some(280)), Some(1.0));
        assert_eq!(growth(Some(70), Some(1120)), Some(2.0));
        assert_eq!(growth(None, Some(1)), None);
    }
}
