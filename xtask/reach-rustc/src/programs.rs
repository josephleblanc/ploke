//! `--programs`: the small programs in `tests/rustc_reach`. rustc has run each, so it is known which of them open a door.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::launch::{Request, Toolchain, check, root};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\noff = []\n[workspace]\n";

struct Program {
    file: String,
    name: String,
    files: String,
    opens_door: bool,
}

fn all(only: &[String]) -> Result<Vec<Program>, String> {
    let folder = root().join("tests/rustc_reach");
    let mut found = Vec::new();
    let entries = std::fs::read_dir(&folder).map_err(|e| e.to_string())?;
    let mut paths: Vec<_> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    paths.sort();
    // Each file has its answers beside it. `cases.txt` is the oldest, and has them in `ran.txt`.
    for path in paths {
        let file = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if file == "ran" || file.ends_with("_ran") {
            continue;
        }
        let answers = folder.join(if file == "cases" {
            "ran.txt".into()
        } else {
            format!("{file}_ran.txt")
        });
        let read = |path: &Path| {
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
        };
        let answers = read(&answers)?;
        let answers: BTreeMap<_, _> = answers
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('\t'))
            .collect();
        for case in read(&path)?.split("\n== ").skip(1) {
            let (name, files) = case.split_once('\n').ok_or(case)?;
            if !only.is_empty() && !only.iter().any(|one| one == name) {
                continue;
            }
            let answer = answers
                .get(name)
                .ok_or_else(|| format!("{file}: rustc was not asked about `{name}`"))?;
            let opens_door = answer.starts_with("door");
            found.push(Program {
                file: file.clone(),
                name: name.into(),
                files: files.into(),
                opens_door,
            });
        }
    }
    Ok(found)
}

fn write(folder: &Path, files: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join("Cargo.toml"), MANIFEST)?;
    for file in format!("\n{files}").split("\n--- ").skip(1) {
        let (path, text) = file.split_once('\n').unwrap_or((file, ""));
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(folder))?;
        std::fs::write(path, text)?;
    }
    Ok(())
}

struct Answer {
    /// Of `start`, or of the whole program if it has none.
    verdict: String,
    why: String,
    /// Who else is refused, if `start` is clear. The rule holds for all code that may be changed, so one of them is enough to stop it.
    others: Vec<String>,
}

/// Not `door` itself, and not who only calls all the others.
fn is_at_fault(verdict: &str, name: &str) -> bool {
    verdict == "not judged"
        || verdict == "forbidden" && !name.ends_with("::door") && name != "(the program)"
        || ["holds a door", "can't tell"].contains(&verdict)
            && !["app::main", "(the program)"].contains(&name)
}

fn answer(toolchain: &Toolchain, one: &Program, folder: PathBuf) -> Result<Answer, String> {
    write(&folder, &one.files).map_err(|e| format!("{}: {e}", folder.display()))?;
    let target_dir = folder.join("target");
    let protected = Some(folder.join("protected.txt")).filter(|list| list.exists());
    let request = Request {
        folder,
        package: "app".into(),
        bin: "app".into(),
        target_dir,
        protected,
        with_causes: false,
    };
    let out = check(toolchain, &request, true)?;
    let text = std::fs::read_to_string(out.join("pieces.txt")).map_err(|e| e.to_string())?;
    let lines: Vec<Vec<&str>> = text
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    let mut starts: Vec<_> = lines
        .iter()
        .filter(|line| line[1].ends_with("::start"))
        .collect();
    if starts.is_empty() {
        starts = lines
            .iter()
            .filter(|line| line[1] == "(the program)")
            .collect();
    }
    // Several with this name: the worst answer.
    starts.sort_by_key(|line| {
        ["forbidden", "holds a door", "can't tell", "clear"]
            .iter()
            .position(|one| *one == line[0])
    });
    let start = starts.first().ok_or("no function `start`")?;
    let why: Vec<_> = start[4..]
        .iter()
        .map(|step| step.split(" @ ").next().unwrap_or_default())
        .collect();
    let others = lines.iter().filter(|line| is_at_fault(line[0], line[1]));
    let others = others
        .map(|line| format!("{} {}", line[0], line[1]))
        .collect();
    Ok(Answer {
        verdict: start[0].into(),
        why: format!("[{}] {}", start[3], why.join(" > ")),
        others,
    })
}

pub fn run(toolchain: &Toolchain, only: &[String]) -> Result<ExitCode, String> {
    let programs = all(only)?;
    let folder = std::env::temp_dir().join(format!("reach-rustc-programs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    // The first one alone makes the standard library for all.
    let first = Request {
        folder: folder.join("first"),
        package: "app".into(),
        bin: "app".into(),
        target_dir: root().join("target/reach-rustc-programs"),
        protected: None,
        with_causes: false,
    };
    write(&first.folder, "--- src/main.rs\nfn main() {}\n").map_err(|e| e.to_string())?;
    check(toolchain, &first, true)?;
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var(crate::compiler::SYSROOT, first.target_dir.join("sysroot")) };

    let next = AtomicUsize::new(0);
    let answers = Mutex::new(BTreeMap::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                while let Some(one) = programs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let own = folder.join(&one.file).join(&one.name);
                    let answer = answer(toolchain, one, own.clone());
                    let _ = std::fs::remove_dir_all(own);
                    answers
                        .lock()
                        .expect("no panic")
                        .insert((&one.file, &one.name), (one.opens_door, answer));
                }
            });
        }
    });
    let _ = std::fs::remove_dir_all(&folder);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut is_wrong = false;
    for ((file, name), (opens_door, answer)) in answers.into_inner().expect("no panic") {
        let answer = answer.unwrap_or_else(|why| Answer {
            verdict: "no answer".into(),
            why,
            others: Vec::new(),
        });
        let Answer {
            verdict,
            mut why,
            others,
        } = answer;
        let result = match (opens_door, &verdict[..]) {
            (_, "no answer") => "no answer",
            (true, "clear") if others.is_empty() => "MISSED",
            // Only what runs during the build is refused. So of the program itself nothing was found.
            (true, "clear") if others.iter().all(|one| one.starts_with("not judged")) => {
                why += &others.join("; ");
                "door, not judged"
            }
            (true, "clear") => {
                why += &others.join("; ");
                "door, by another"
            }
            (true, "forbidden") => "found",
            (true, "holds a door") => "door, held",
            (true, _) => "door, can't tell",
            (false, "clear") => "cleared",
            (false, "forbidden") => "WRONGLY FORBIDDEN",
            (false, "holds a door") => "quiet, held",
            (false, _) => "quiet, can't tell",
        };
        *counts.entry(result).or_default() += 1;
        is_wrong |= matches!(result, "MISSED" | "no answer");
        println!("{result:<18} {file:<9} {name:<45} {why}");
    }
    println!("\n{counts:?}");
    Ok(if is_wrong {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
