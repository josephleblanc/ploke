//! D3, D4, D5, D14 (packages)
use super::driver::*;
use std::path::PathBuf;

const NAMES: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

fn four() -> Folder {
    let folder = Folder::named("four", &[(
        "Cargo.toml",
        "[workspace]\nmembers = [\"alpha\", \"beta\", \"gamma\", \"delta\"]\nresolver = \"2\"\n",
    )]);
    for name in NAMES {
        folder.write(&format!("{name}/Cargo.toml"), &package(name));
        folder.write(&format!("{name}/src/lib.rs"), &format!("pub fn {name}_one() -> &'static str {{ \"{name}word\" }}\n"));
    }
    folder
}

fn last(path: Option<PathBuf>) -> String {
    path.map_or("none".into(), |p| p.file_name().unwrap().to_string_lossy().into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d3_focus_and_edits() {
    let folder = four();
    let mut user = Session::new(&folder.1).await;
    let shown = user.index().await;
    note("D3", format!("after /index in the root: members {:?}, focus {} ## {shown}", user.members().await, last(user.focus().await)));

    // An edit outside of ploke, in each member in turn, then what the app does before it answers a message.
    let mut missed = Vec::new();
    for name in NAMES {
        let file = folder.path(&format!("{name}/src/lib.rs"));
        folder.write(&format!("{name}/src/lib.rs"), &format!("pub fn {name}_one() -> &'static str {{ \"{name}edited\" }}\n"));
        let (changed, shown) = user.rescan().await;
        let found = user.lookup("function", "crate", &format!("{name}_one"), &file).await;
        let words = user.words(&format!("{name}edited")).await;
        if !found.as_ref().is_ok_and(|f| f.contains("edited")) || words.is_empty() {
            missed.push(format!("{name}: scan says {changed:?}, lookup {:?}, words {words:?}, shown {shown}", found.map(|f| f.chars().take(200).collect::<String>())));
        }
    }
    say("D3.1 an outside edit in each of 4 loaded packages", missed.is_empty(), format!("missed {} of 4: {}", missed.len(), missed.join("; ")));

    // Two at once.
    for name in ["alpha", "delta"] {
        folder.write(&format!("{name}/src/lib.rs"), &format!("pub fn {name}_one() -> &'static str {{ \"{name}twice\" }}\n"));
    }
    let (changed, _) = user.rescan().await;
    let words = [user.words("alphatwice").await, user.words("deltatwice").await];
    say("D3.2 outside edits in two packages at once", words == [["alpha_one"], ["delta_one"]], format!("scan {:?}; {words:?}", changed.map(|c| c.len())));

    // One package that does not parse must not hide an edit in another.
    folder.write("alpha/src/lib.rs", "pub fn alpha_one( {\n");
    folder.write("beta/src/lib.rs", "pub fn beta_one() -> &'static str { \"betathird\" }\n");
    let (_, shown) = user.rescan().await;
    let words = user.words("betathird").await;
    let lookup = user.lookup("function", "crate", "beta_one", &folder.path("beta/src/lib.rs")).await;
    note("D3.3", format!("alpha broken, beta edited: words {words:?}, lookup {:?} ## {shown}", lookup.map(|f| f.contains("betathird"))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d3_chosen() {
    // With all of them loaded: the program is started in the `src` folder of one.
    let mut wrong = Vec::new();
    for name in NAMES {
        let folder = four();
        let mut user = Session::new(&folder.path(&format!("{name}/src"))).await;
        user.index().await;
        let (focus, members) = (last(user.focus().await), user.members().await.len());
        if focus != name || members != 4 {
            wrong.push(format!("started in {name}/src: focus is {focus}, {members} loaded"));
        }
    }
    say("D3.6 started inside one of 4 members: focus", wrong.is_empty(), wrong.join("; "));

    // The folder decides the ID, and so the order: choose every member in turn, in two places.
    let mut wrong = Vec::new();
    let mut lost = Vec::new();
    for round in 0..2 {
        let folder = four();
        let mut user = Session::new(&folder.1).await;
        user.index().await;
        for name in NAMES {
            let shown = user.type_command(&format!("/index crate {name}")).await;
            let (focus, members) = (last(user.focus().await), user.members().await);
            if focus != name {
                wrong.push(format!("{round}: chose {name}, focus is {focus} ({shown})"));
            }
            if members.len() != 4 {
                lost.push(format!("{round}: after /index crate {name}: {members:?}"));
                user = Session::new(&folder.1).await;
                user.index().await;
            }
        }
    }
    say("D3.4 /index crate <name>: focus is the chosen one", wrong.is_empty(), wrong.join("; "));
    note("D3.4", format!("other packages no longer loaded after `/index crate <name>`: {} of 8, first: {:?}", lost.len(), lost.first()));

    // Chosen, then something else that does not choose: a refresh, a save and a load.
    let mut wrong = Vec::new();
    for name in NAMES {
        let folder = four();
        let _ = std::fs::remove_file(config_folder().join("config/ploke/workspaces.toml"));
        let mut user = Session::new(&folder.1).await;
        user.index().await;
        user.state.system.set_crate_focus_for_test(folder.path(name)).await;
        let chosen = last(user.focus().await);
        folder.write("beta/src/lib.rs", "pub fn beta_two() {}\n");
        user.rescan().await;
        let rescanned = last(user.focus().await);
        user.update().await;
        let updated = last(user.focus().await);
        user.save().await;
        let mut next = Session::new(&folder.1).await;
        next.type_command("/load workspace four").await;
        let loaded = last(next.focus().await);
        if [&chosen, &rescanned, &updated, &loaded].iter().any(|f| *f != name) {
            wrong.push(format!("chose {name}: at once {chosen}, after a rescan {rescanned}, after an update {updated}, after save and load {loaded}"));
        }
    }
    say("D3.5 the choice stays", wrong.is_empty(), wrong.join("; "));
}

/// The members that cargo sees, by name.
fn cargo_members(folder: &Folder) -> Result<Vec<String>, String> {
    let out = std::process::Command::new(std::env::var("CARGO").unwrap_or("cargo".into()))
        .args(["metadata", "--no-deps", "--offline", "--format-version", "1"])
        .current_dir(&folder.1)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(text.lines().take(3).collect::<Vec<_>>().join(" "));
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut names: Vec<_> = json["packages"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    Ok(names)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d4_shapes() {
    let dep = |name: &str, more: &str| format!("{}{more}", package(name));
    let code = |name: &str| format!("pub fn {name}_fn() {{}}\n");
    type Files = Vec<(&'static str, String)>;
    let shapes: Vec<(&str, Files)> = vec![
        ("package with an empty [workspace]", vec![
            ("Cargo.toml", dep("app", "[workspace]\n")),
            ("src/lib.rs", code("app")),
        ]),
        ("package that is the root of a workspace with a member", vec![
            ("Cargo.toml", dep("app", "[workspace]\nmembers = [\"sub\"]\n")),
            ("src/lib.rs", code("app")),
            ("sub/Cargo.toml", package("sub")),
            ("sub/src/lib.rs", code("sub")),
        ]),
        ("path dependencies of the root package that no list names", vec![
            ("Cargo.toml", dep("app", "[dependencies]\nsub = { path = \"libs/sub\" }\n[workspace]\n")),
            ("src/lib.rs", code("app")),
            ("libs/sub/Cargo.toml", dep("sub", "[dependencies]\ndeep = { path = \"../deep\" }\n")),
            ("libs/sub/src/lib.rs", code("sub")),
            ("libs/deep/Cargo.toml", package("deep")),
            ("libs/deep/src/lib.rs", code("deep")),
        ]),
        ("path dependency of a member of a virtual workspace", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"one\"]\nresolver = \"2\"\n".into()),
            ("one/Cargo.toml", dep("one", "[dev-dependencies]\ntwo = { path = \"../two\" }\n")),
            ("one/src/lib.rs", code("one")),
            ("two/Cargo.toml", package("two")),
            ("two/src/lib.rs", code("two")),
        ]),
        ("workspace.dependencies with a path", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"one\"]\nresolver = \"2\"\n[workspace.dependencies]\ntwo = { path = \"two\" }\n".into()),
            ("one/Cargo.toml", dep("one", "[dependencies]\ntwo = { workspace = true }\n")),
            ("one/src/lib.rs", code("one")),
            ("two/Cargo.toml", package("two")),
            ("two/src/lib.rs", code("two")),
        ]),
        ("path dependency under a target", vec![
            ("Cargo.toml", dep("app", "[target.'cfg(unix)'.dependencies]\nsub = { path = \"sub\" }\n[workspace]\n")),
            ("src/lib.rs", code("app")),
            ("sub/Cargo.toml", package("sub")),
            ("sub/src/lib.rs", code("sub")),
        ]),
        ("exclude with a star in members", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/skip\"]\nresolver = \"2\"\n".into()),
            ("crates/one/Cargo.toml", package("one")),
            ("crates/one/src/lib.rs", code("one")),
            ("crates/skip/Cargo.toml", package("skip")),
            ("crates/skip/src/lib.rs", code("skip")),
        ]),
        ("crates/* with a folder and a file that are no package", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n".into()),
            ("crates/one/Cargo.toml", package("one")),
            ("crates/one/src/lib.rs", code("one")),
            ("crates/notes/readme.txt", "no package".into()),
            ("crates/README.md", "no package".into()),
        ]),
        ("members = crates/**", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/**\"]\nresolver = \"2\"\n".into()),
            ("crates/one/Cargo.toml", package("one")),
            ("crates/one/src/lib.rs", code("one")),
            ("crates/group/two/Cargo.toml", package("two")),
            ("crates/group/two/src/lib.rs", code("two")),
        ]),
        ("members = crates/** and only packages below", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/**\"]\nresolver = \"2\"\n".into()),
            ("crates/one/Cargo.toml", format!("{}[lib]\npath = \"lib.rs\"\n", package("one"))),
            ("crates/one/lib.rs", code("one")),
            ("crates/one/two/Cargo.toml", format!("{}[lib]\npath = \"lib.rs\"\n", package("two"))),
            ("crates/one/two/lib.rs", code("two")),
        ]),
        ("members = crates/**/pkg_*", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/**/pkg_*\"]\nresolver = \"2\"\n".into()),
            ("crates/pkg_one/Cargo.toml", package("one")),
            ("crates/pkg_one/src/lib.rs", code("one")),
            ("crates/group/pkg_two/Cargo.toml", package("two")),
            ("crates/group/pkg_two/src/lib.rs", code("two")),
        ]),
        ("members with ? and [ab]", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"on?\", \"[st]wo\"]\nresolver = \"2\"\n".into()),
            ("one/Cargo.toml", package("one")),
            ("one/src/lib.rs", code("one")),
            ("two/Cargo.toml", package("two")),
            ("two/src/lib.rs", code("two")),
        ]),
        ("member outside the folder of the root", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"one\", \"../outside\"]\nresolver = \"2\"\n".into()),
            ("one/Cargo.toml", package("one")),
            ("one/src/lib.rs", code("one")),
            ("../outside/Cargo.toml", format!("{}workspace = \"../ws\"\n", package("outside"))),
            ("../outside/src/lib.rs", code("outside")),
        ]),
        ("a member whose manifest cannot be read", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"one\", \"bad\"]\nresolver = \"2\"\n".into()),
            ("one/Cargo.toml", package("one")),
            ("one/src/lib.rs", code("one")),
            ("bad/Cargo.toml", "[package\n".into()),
            ("bad/src/lib.rs", code("bad")),
        ]),
        ("a member that is not there", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"one\", \"gone\"]\nresolver = \"2\"\n".into()),
            ("one/Cargo.toml", package("one")),
            ("one/src/lib.rs", code("one")),
        ]),
        ("a member without code", vec![
            ("Cargo.toml", "[workspace]\nmembers = [\"one\", \"empty\"]\nresolver = \"2\"\n".into()),
            ("one/Cargo.toml", package("one")),
            ("one/src/lib.rs", code("one")),
            ("empty/Cargo.toml", package("empty")),
        ]),
    ];
    for (label, files) in shapes {
        let folder = Folder::new(&[]);
        for (file, text) in &files {
            folder.write(file, text);
        }
        let cargo = cargo_members(&folder);
        let mut user = Session::new(&folder.1).await;
        let shown = user.index().await;
        let mut found: Vec<_> = user.functions().iter().map(|f| f.trim_end_matches("_fn").to_string()).collect();
        found.sort();
        let right = match &cargo {
            Ok(names) => &found == names,
            Err(_) => shown.contains("rror") || shown.contains("ailed"),
        };
        say(&format!("D4 {label}"), right, format!("cargo {cargo:?}; indexed {found:?}; loaded {:?} ## {shown}", user.members().await));
    }

    // From inside a member and from a folder below it.
    let folder = Folder::new(&[
        ("Cargo.toml", &dep("app", "[workspace]\nmembers = [\"sub\"]\n")),
        ("src/lib.rs", &code("app")),
        ("sub/Cargo.toml", &package("sub")),
        ("sub/src/lib.rs", &code("sub")),
    ]);
    for place in ["sub", "sub/src", "src"] {
        let mut user = Session::new(&folder.path(place)).await;
        let shown = user.index().await;
        note(&format!("D4 /index in {place}"), format!("indexed {:?}, focus {} ## {shown}", user.functions(), last(user.focus().await)));
    }
}

fn two_and(members: &str, more: &[&str]) -> Folder {
    let folder = Folder::named("some", &[("Cargo.toml", &format!("[workspace]\nmembers = [{members}]\nresolver = \"2\"\n"))]);
    for name in ["alpha", "beta"].iter().chain(more) {
        folder.write(&format!("{name}/Cargo.toml"), &package(name));
        folder.write(&format!("{name}/src/lib.rs"), &format!("pub fn {name}_one() -> &'static str {{ \"{name}word\" }}\n"));
    }
    folder
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d5_one_of_several() {
    let manifest = |members: &str| format!("[workspace]\nmembers = [{members}]\nresolver = \"2\"\n");
    // Both ways to have fewer members loaded than there are: `/workspace rm` down to one, and down to two of three.
    for (label, members, dropped, kept) in [
        ("1 of 2", "\"alpha\", \"beta\"", "beta", vec!["alpha"]),
        ("2 of 3", "\"alpha\", \"beta\", \"gamma\"", "gamma", vec!["alpha", "beta"]),
    ] {
        let folder = two_and(members, if kept.len() == 2 { &["gamma"] } else { &[] });
        let mut user = Session::new(&folder.1).await;
        user.index().await;
        let (typed, shown) = user.remove(dropped).await;
        note(&format!("D5 {label}"), format!("typed {typed}; loaded {:?} ## {shown}", user.members().await));
        let (_, shown) = user.status().await;
        note(&format!("D5 {label}"), format!("status at once: {shown}"));

        // Edit what is still loaded, then update.
        folder.write("alpha/src/lib.rs", "pub fn alpha_one() -> &'static str { \"alphaedited\" }\n");
        let (_, shown) = user.status().await;
        say(&format!("D5.1 {label}: status sees the edit after rm"), shown.contains("alpha [stale]"), &shown);
        // Refused until the owner decides (F124). The scan before the next message reads the edit.
        let (_, shown) = user.update().await;
        let refused = shown.contains(&format!("unloaded {}", folder.path(dropped).display()));
        let early = user.words("alphaedited").await;
        // Whether an update may run while a member is unloaded is with the owner (F124). Until then it is refused.
        say(&format!("D5.8 {label}: update after rm is refused and names the unloaded member"), refused && early.is_empty(), format!("words {early:?} ## {shown}"));
        let (_, shown) = user.rescan().await;
        let words = user.words("alphaedited").await;
        let back = user.functions().contains(&format!("{dropped}_one"));
        let loaded = user.members().await;
        say(&format!("D5.2 {label}: a message after rm and an edit"), words == ["alpha_one"] && !back && loaded == kept, format!("words {words:?}; {dropped} is back in the database: {back}; loaded {loaded:?} ## {shown}"));
        let lookup = user.lookup("function", "crate", "alpha_one", &folder.path("alpha/src/lib.rs")).await;
        say(&format!("D5.3 {label}: lookup after that"), lookup.is_ok(), format!("{:?}", lookup.err()));

        // A member is added to the manifest.
        folder.write("zeta/Cargo.toml", &package("zeta"));
        folder.write("zeta/src/lib.rs", "pub fn zeta_one() {}\n");
        folder.write("Cargo.toml", &manifest(&format!("{members}, \"zeta\"")));
        let (_, shown) = user.status().await;
        say(&format!("D5.4 {label}: status shows an added member"), shown.contains("zeta"), &shown);
        // Removed again, and with it a loaded one.
        folder.write("Cargo.toml", &manifest(&members.replace("\"alpha\", ", "")));
        let (_, shown) = user.status().await;
        say(&format!("D5.5 {label}: status shows that a loaded member was removed"), shown.contains("removed") && shown.contains("alpha"), &shown);
        // Renamed: the folder of a loaded one.
        std::fs::rename(folder.path("alpha"), folder.path("omega")).unwrap();
        folder.write("omega/Cargo.toml", &package("omega"));
        folder.write("Cargo.toml", &manifest(&members.replace("alpha", "omega")));
        let (_, shown) = user.status().await;
        say(&format!("D5.6 {label}: status shows a renamed member"), shown.contains("omega") && shown.contains("alpha"), &shown);
    }

    // All loaded: the same three questions, as the plain case.
    let folder = two_and("\"alpha\", \"beta\"", &[]);
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    folder.write("zeta/Cargo.toml", &package("zeta"));
    folder.write("zeta/src/lib.rs", "pub fn zeta_one() {}\n");
    folder.write("Cargo.toml", &manifest("\"alpha\", \"beta\", \"zeta\""));
    let (_, shown) = user.status().await;
    say("D5.7 all loaded: status shows an added member", shown.contains("zeta"), &shown);
    let (_, shown) = user.update().await;
    note("D5.7", format!("update with an added member: {shown}"));
    user.index().await;
    say("D5.8 all loaded: /index takes the added member", user.functions().contains(&"zeta_one".to_string()), format!("{:?}", user.functions()));

    // Only the name in the manifest of a member changes.
    folder.write("beta/Cargo.toml", &package("beta_new"));
    let (_, shown) = user.status().await;
    say("D5.9 the package of a member has another name: status", shown.contains("stale") || shown.contains("beta_new"), &shown);
    let (_, shown) = user.update().await;
    let (_, after) = user.status().await;
    say("D5.10 update takes the new name", after.contains("beta_new [fresh]") && !after.contains("- beta ["), format!("{shown} ## {after}"));

    // One crate of a workspace from its own folder.
    let folder = two_and("\"alpha\", \"beta\"", &[]);
    let mut user = Session::new(&folder.path("alpha")).await;
    let shown = user.index().await;
    note("D5.11", format!("/index in the folder of a member: loaded {:?} ## {shown}", user.members().await));
    folder.write("alpha/src/lib.rs", "pub fn alpha_one() -> &'static str { \"alphaedited\" }\n");
    let (_, status) = user.status().await;
    let (_, shown) = user.update().await;
    let words = user.words("alphaedited").await;
    say("D5.11 one member from its folder: status and update", status.contains("alpha [stale]") && words == ["alpha_one"], format!("{status} ## {shown} ## {words:?}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d14_removed_package() {
    let folder = Folder::named("some", &[
        ("Cargo.toml", "[workspace]\nmembers = [\"alpha\", \"beta\"]\nresolver = \"2\"\n"),
        ("alpha/Cargo.toml", &package("alpha")),
        ("alpha/src/lib.rs", "pub fn alpha_one() -> &'static str { \"alphaword\" }\n"),
        ("beta/Cargo.toml", &format!("{}[dependencies]\nalpha = {{ path = \"../alpha\" }}\n", package("beta"))),
        ("beta/src/lib.rs", "pub struct Widget;\nimpl Widget { pub fn turn(&self) -> &'static str { \"betaword\" } }\npub fn beta_one(w: Widget) -> Widget { w }\n"),
    ]);
    const TURN: &str = "pub fn turn(&self) -> &'static str { \"betaword\" }";
    let file = folder.path("beta/src/lib.rs");
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    let before = (user.words("betaword").await, user.dense(TURN).await);
    note("D14", format!("before the removal: words {:?}, dense {:?}", before.0, before.1));
    let (typed, shown) = user.remove("beta").await;
    ask_for_the_gone(&user, "D14.1 after /workspace rm", &file, TURN, format!("typed {typed} ## {shown}")).await;
    // And after the next indexing of the others.
    folder.write("alpha/src/lib.rs", "pub fn alpha_one() -> &'static str { \"alphaedited\" }\n");
    user.rescan().await;
    ask_for_the_gone(&user, "D14.2 after /workspace rm and an edit elsewhere", &file, TURN, String::new()).await;
    let words = user.words("alphaedited").await;
    say("D14.3 the others are still found", words == ["alpha_one"], format!("{words:?}"));
}

async fn ask_for_the_gone(user: &Session, label: &str, file: &std::path::Path, code: &str, shown: String) {
    let mut found = Vec::new();
    for (kind, module, name) in [("struct", "crate", "Widget"), ("method", "crate::Widget", "turn"), ("function", "crate", "beta_one")] {
        if let Ok(text) = user.lookup(kind, module, name, file).await {
            found.push(format!("lookup of {name}: {}", text.chars().take(100).collect::<String>()));
        }
        if user.edges(kind, module, name, file).await.is_ok() {
            found.push(format!("edges of {name}"));
        }
    }
    let words = user.words("betaword").await;
    if words.contains(&"turn".to_string()) || words.iter().any(|w| w.starts_with("<<")) {
        found.push(format!("word search {words:?}"));
    }
    let dense = user.dense(code).await;
    if dense.contains(&"turn".to_string()) || dense.iter().any(|w| w.starts_with("<<")) {
        found.push(format!("vector search {dense:?}"));
    }
    match user.context("betaword").await {
        Ok(json) if json["context"].to_string().contains("betaword") => found.push(format!("request_code_context {}", json["context"])),
        Ok(_) => {}
        Err(error) => found.push(format!("request_code_context: {error}")),
    }
    match user.state.db.get_crate_files("beta") {
        Ok(files) if !files.is_empty() => found.push("files of the package".into()),
        _ => {}
    }
    // Rows that belong to nothing.
    let vectors = user.state.db.with_active_set(|set| set.rel_name.clone()).unwrap();
    let rows = user.rows(&format!("?[id] := *{vectors} {{ node_id: id @ 'NOW' }}")).len();
    say(label, found.is_empty(), format!("{}; vectors now {rows}, functions {:?} ## {shown}", found.join("; "), user.functions()));
}
