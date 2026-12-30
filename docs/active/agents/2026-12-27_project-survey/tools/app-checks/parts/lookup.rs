//! D7, D8, D11
use super::driver::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d7_raw_names_and_folders() {
    let source = "pub mod r#type;\npub fn r#match() -> &'static str { \"matchword\" }\npub struct r#struct { pub r#fn: u8 }\nimpl r#struct { pub fn r#loop(&self) -> &'static str { \"loopword\" } }\npub trait r#trait { fn r#move(&self); }\n#[path = \"c#/odd.rs\"]\npub mod odd;\n";
    // The package itself lies in a folder named `c#`, and so does one of its files.
    for place in ["plain", "c#", "with space", "ünï", "a%20b", "it's"] {
        let folder = Folder::named(place, &[
            ("Cargo.toml", &package("raw")),
            ("src/lib.rs", source),
            ("src/type.rs", "pub fn inner() -> &'static str { \"innerword\" }\n"),
            ("src/c#/odd.rs", "pub fn sharp() -> &'static str { \"sharpword\" }\n"),
        ]);
        let mut user = Session::new(&folder.1).await;
        let shown = user.index().await;
        let (lib, kind_file, odd) = (folder.path("src/lib.rs"), folder.path("src/type.rs"), folder.path("src/c#/odd.rs"));
        let mut wrong = Vec::new();
        let asked = if place == "plain" {
            vec![
                ("function", "crate", "r#match", &lib, "matchword"),
                ("function", "crate", "match", &lib, "matchword"),
                ("struct", "crate", "struct", &lib, "struct"),
                ("struct", "crate", "r#struct", &lib, "struct"),
                ("method", "crate::struct", "loop", &lib, "loopword"),
                ("method", "crate::r#struct", "r#loop", &lib, "loopword"),
                ("method", "crate::r#struct", "loop", &lib, "loopword"),
                ("method", "crate::struct", "r#loop", &lib, "loopword"),
                ("trait", "crate", "trait", &lib, "trait"),
                ("trait", "crate", "r#trait", &lib, "trait"),
                ("method", "crate::r#trait", "r#move", &lib, "move"),
                ("method", "crate::trait", "move", &lib, "move"),
                ("function", "crate::type", "inner", &kind_file, "innerword"),
                ("function", "crate::r#type", "inner", &kind_file, "innerword"),
                ("module", "crate", "type", &lib, "type"),
                ("module", "crate", "r#type", &lib, "type"),
                ("module", "crate::type", "r#type", &kind_file, "type"),
                ("module", "crate::r#type", "type", &kind_file, "type"),
                ("function", "crate::odd", "sharp", &odd, "sharpword"),
            ]
        } else {
            vec![
                ("function", "crate", "match", &lib, "matchword"),
                ("function", "crate::odd", "sharp", &odd, "sharpword"),
            ]
        };
        for (kind, module, name, file, word) in asked {
            match user.lookup(kind, module, name, file).await {
                Ok(text) if text.contains(word) => {}
                Ok(text) => wrong.push(format!("lookup {kind} {module}::{name}: other code: {}", text.chars().take(160).collect::<String>())),
                Err(error) => wrong.push(format!("lookup {kind} {module}::{name}: {}", error.chars().take(160).collect::<String>())),
            }
            if let Err(error) = user.edges(kind, module, name, file).await {
                wrong.push(format!("edges {kind} {module}::{name}: {}", error.chars().take(160).collect::<String>()));
            }
        }
        for (word, name) in [("matchword", "match"), ("sharpword", "sharp")] {
            let hits = user.words(word).await;
            if hits.len() != 1 || hits[0].trim_start_matches("r#") != name {
                wrong.push(format!("word search {word}: {hits:?}"));
            }
        }
        say(&format!("D7 folder `{place}`"), wrong.is_empty(), format!("{} ## {shown}", wrong.join("; ")));
        // How search spells the name that it shows, and whether a lookup takes that.
        if place == "plain" {
            let json = user.context("matchword").await.unwrap();
            let shown = json["context"][0]["canon_path"].as_str().unwrap_or("").to_string();
            let name = shown.rsplit("::").next().unwrap_or("").to_string();
            let ok = user.lookup("function", "crate", &name, &lib).await.is_ok();
            say("D7 lookup takes the name that search shows", ok, shown);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d8_edges() {
    let source = r#"
pub trait Shape {
    const SIDES: u32;
    type Unit;
    fn area(&self) -> f64;
    fn name(&self) -> String { String::new() }
}
pub struct Square;
impl Shape for Square {
    const SIDES: u32 = 4;
    type Unit = u8;
    fn area(&self) -> f64 { 1.0 }
}
impl Square {
    pub const EDGE: f64 = 1.0;
    pub fn grow(&self) {}
}
pub trait Lonely { fn only(&self); }
pub fn free(s: Square) -> Square { s }
"#;
    let folder = Folder::new(&[("Cargo.toml", &package("shapes")), ("src/lib.rs", source)]);
    let file = folder.path("src/lib.rs");
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    for (kind, module, name, wanted) in [
        ("trait", "crate", "Shape", vec!["SIDES", "Unit", "area", "name"]),
        ("trait", "crate", "Lonely", vec!["only"]),
        ("struct", "crate", "Square", vec!["grow", "EDGE", "area", "SIDES", "Unit"]),
        ("method", "crate::Shape", "area", vec!["Shape", "name", "SIDES", "Unit"]),
        ("method", "crate::Square", "grow", vec!["Square", "EDGE"]),
        ("assoc_const", "crate::Shape", "SIDES", vec!["Shape", "area"]),
        ("assoc_type", "crate::Shape", "Unit", vec!["Shape", "area"]),
    ] {
        match user.edges(kind, module, name, &file).await {
            Ok(text) => {
                let json: serde_json::Value = serde_json::from_str(&text).unwrap();
                // The item's own code would name them all, so only the neighbours count.
                let mut json = json;
                strip_code(&mut json);
                let text = json.to_string();
                let missing: Vec<_> = wanted.iter().filter(|w| !text.contains(&format!("::{w}\"")) && !text.contains(&format!("\"{w}\"")) && !text.contains(&format!("::{w} "))).collect();
                say(&format!("D8 edges of {kind} {name}"), missing.is_empty(), format!("missing {missing:?} in {text}"));
            }
            Err(error) => say(&format!("D8 edges of {kind} {name}"), false, error),
        }
    }
    // An impl has no name of its own. What does a user get who asks for one?
    for name in ["Square", "impl Square", "Shape for Square", "impl Shape for Square", ""] {
        let edges = user.edges("impl", "crate", name, &file).await;
        let lookup = user.lookup("impl", "crate", name, &file).await;
        let short = |r: Result<String, String>| format!("{:?}", r).chars().take(500).collect::<String>();
        note(&format!("D8 impl `{name}`"), format!("edges {} ## lookup {}", short(edges), short(lookup)));
    }
}

fn strip_code(json: &mut serde_json::Value) {
    match json {
        serde_json::Value::Object(map) => {
            map.remove("snippet");
            map.remove("node_info");
            map.values_mut().for_each(strip_code);
        }
        serde_json::Value::Array(list) => list.iter_mut().for_each(strip_code),
        _ => {}
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn d11_not_readable() {
    let good = "pub fn good() -> &'static str { \"goodword\" }\n";
    let cases: Vec<(&str, Vec<(&str, String)>, &str)> = vec![
        ("trait alias", vec![("src/lib.rs", format!("{good}pub trait Both = Clone + Send;\n"))], "Both"),
        ("method without a body under an attribute macro", vec![("src/lib.rs", format!("{good}pub struct S;\n#[some::macro_name]\nimpl S {{ pub fn later(&self); pub fn now(&self) {{}} }}\n"))], "later"),
        ("const without a value in an impl", vec![("src/lib.rs", format!("{good}pub struct S;\nimpl S {{\n #[given(later)]\n const LIMIT: u8;\n}}\n"))], "LIMIT"),
        ("test target that does not parse", vec![("src/lib.rs", good.into()), ("tests/bad.rs", "fn broken( {}\n".into())], "bad.rs"),
        ("example target that does not parse", vec![("src/lib.rs", good.into()), ("examples/bad.rs", "fn broken( {}\n".into())], "bad.rs"),
        ("library that does not parse", vec![("src/lib.rs", "pub fn broken( {\n".into())], "lib.rs"),
        ("module file that does not parse", vec![("src/lib.rs", format!("{good}pub mod bad;\n")), ("src/bad.rs", "pub fn broken( {\n".into())], "bad.rs"),
        ("module file that is missing", vec![("src/lib.rs", format!("{good}pub mod gone;\n"))], "gone"),
        ("binary that does not parse beside a library", vec![("src/lib.rs", good.into()), ("src/main.rs", "fn main( {\n".into())], "main.rs"),
        ("file that is not UTF-8", vec![("src/lib.rs", format!("{good}pub mod bytes;\n")), ("src/bytes.rs", "LATIN".into())], "bytes.rs"),
    ];
    for (label, files, word) in cases {
        let folder = Folder::new(&[("Cargo.toml", &package("part"))]);
        for (file, text) in &files {
            folder.write(file, text);
            if text == "LATIN" {
                std::fs::write(folder.path(file), b"// caf\xe9\npub fn latin() {}\n").unwrap();
            }
        }
        let mut user = Session::new(&folder.1).await;
        let shown = user.index().await;
        let named = shown.contains(word);
        let found = user.functions().contains(&"good".to_string());
        let looked = user.lookup("function", "crate", "good", &folder.path("src/lib.rs")).await.is_ok();
        let words = user.words("goodword").await;
        let mut stored = Vec::new();
        for (kind, module) in [("trait", "crate"), ("method", "crate::S"), ("assoc_const", "crate::S")] {
            if user.lookup(kind, module, word, &folder.path("src/lib.rs")).await.is_ok() {
                stored.push(kind);
            }
        }
        let searched = user.words(word).await;
        say(&format!("D11 {label}"), named || !stored.is_empty(), format!("found by lookup as {stored:?}, by word {searched:?}; the user is told about `{word}`: {named}; the rest is indexed: {found}, lookup {looked}, words {words:?} ## {shown}"));
    }

    // It breaks by an edit, and is repaired.
    let folder = Folder::new(&[("Cargo.toml", &package("part")), ("src/lib.rs", good)]);
    let file = folder.path("src/lib.rs");
    let mut user = Session::new(&folder.1).await;
    user.index().await;
    folder.write("src/lib.rs", &format!("{good}pub fn broken( {{\n"));
    let (_, shown) = user.rescan().await;
    let lookup = user.lookup("function", "crate", "good", &file).await;
    say("D11 breaks by an edit: told", shown.contains("lib.rs") || shown.contains("arse"), format!("lookup then: {lookup:?} ## {shown}"));
    note("D11", format!("request_code_context then: {:?}", user.context("goodword").await.map(|j| j["context"].to_string()).map_err(|e| e.chars().take(200).collect::<String>())));
    folder.write("src/lib.rs", good);
    let (_, shown) = user.rescan().await;
    let lookup = user.lookup("function", "crate", "good", &file).await;
    let context = user.context("goodword").await;
    say("D11 repaired by undoing the edit: search works again", lookup.is_ok() && context.is_ok(), format!("lookup {:?}, context {:?} ## {shown}", lookup.err(), context.err()));
}
