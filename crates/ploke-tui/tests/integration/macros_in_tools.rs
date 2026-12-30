//! What an agent is told of macros: who made an item, where a macro is used, what is missing, and what an edit did.

use std::collections::BTreeSet;
use std::sync::Arc;

use ploke_core::ArcStr;
use ploke_core::rag_types::RequestCodeContextResult;
use ploke_core::tool_types::ToolName;
use ploke_db::NodeType;
use ploke_tui::app_state::events::SystemEvent;
use ploke_tui::app_state::{scan_for_change_for_test, scan_paths_for_change_for_test};
use ploke_tui::rag::editing::approve_edits;
use ploke_tui::rag::tools::apply_code_edit_tool;
use ploke_tui::rag::utils::{ApplyCodeEditRequest, Edit, ToolCallParams};
use ploke_tui::tools::code_item_lookup::CodeItemLookup;
use ploke_tui::tools::get_code_edges::{CodeItemEdges, NeighborGroup, NodeEdgeInfo};
use ploke_tui::tools::macro_info::{ItemList, MacroEffects, MacroInfo, MissingInfo};
use ploke_tui::tools::request_code_context::RequestCodeContextGat;
use ploke_tui::tools::{Ctx, Tool};
use ploke_tui::{AppEvent, EventPriority};
use uuid::Uuid;

use super::search_after_indexing::Indexed;

const LAMPS: &str = r#"
macro_rules! lamps {
    ($($(#[$note:meta])* $name:ident $bulb:literal)*) => {
        $(
            $(#[$note])*
            pub struct $name;
            impl $name {
                pub fn glow(&self) -> &'static str { $bulb }
                pub fn off(&self) {}
            }
            unsafe impl Send for $name {}
        )*
    };
}

lamps! {
    /// Stands on a table.
    Desk "tungsten"
    Floor "zanzibar"
}

pub mod room {
    pub struct Chair;
    lamps! { Wall "patagonia" }
    absent! { Hidden }
    impl Chair { gone::legs!(four); }
}
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
as_is! { pub fn written() {} }
pub mod full {}
"#;

fn ctx(indexed: &Indexed) -> Ctx {
    Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("macros"),
    }
}

fn arguments(kind: &str, file: &str, module: &str, name: &str) -> String {
    serde_json::json!({
        "item_name": name, "file_path": file, "node_kind": kind, "module_path": module,
    })
    .to_string()
}

async fn macros(
    indexed: &Indexed,
    kind: &str,
    file: &str,
    module: &str,
    name: &str,
) -> Option<MacroInfo> {
    let arguments = arguments(kind, file, module, name);
    let params = CodeItemEdges::deserialize_params(&arguments).expect("valid arguments");
    let result = CodeItemEdges::execute(params, ctx(indexed)).await;
    let content = result
        .unwrap_or_else(|e| panic!("{arguments}: {e}"))
        .content;
    let found: NodeEdgeInfo = serde_json::from_str(&content).expect("a result");
    if let Some(macros) = &found.macros {
        let text = serde_json::to_string(macros).expect("text");
        println!("{kind} {module}::{name}: {} characters\n{text}", text.len());
    }
    found.macros
}

async fn lookup(indexed: &Indexed, arguments: &str) -> Result<String, String> {
    let params = CodeItemLookup::deserialize_params(arguments).expect("valid arguments");
    let result = CodeItemLookup::execute(params, ctx(indexed)).await;
    result.map(|found| found.content).map_err(|e| e.to_string())
}

fn names(groups: &[NeighborGroup]) -> BTreeSet<String> {
    let names = groups.iter().flat_map(|group| {
        let names = group.item_names.iter();
        names.map(|name| format!("{} {}::{name}", group.node_kind, group.module_path))
    });
    names.collect()
}

fn listed(list: &ItemList) -> BTreeSet<String> {
    assert_eq!(list.not_shown, 0);
    let names = names(&list.items);
    assert_eq!(names.len(), list.count);
    names
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| item.to_string()).collect()
}

/// Each call with its reason.
fn reasons(missing: &MissingInfo) -> BTreeSet<String> {
    let all = missing.reasons.iter().flat_map(|missing| {
        let calls = missing.calls.iter();
        calls.map(|call| format!("{call}: {}", missing.reason))
    });
    all.collect()
}

const ABSENT: &str = "absent! src/lib.rs:25: no macro with this name is in scope";
const LEGS: &str = "gone::legs! src/lib.rs:26: ";

#[tokio::test]
async fn a_made_item_says_who_made_it_and_what_to_edit() {
    let indexed = Indexed::with_files(&[("lib.rs", LAMPS)]).await;
    let file = "src/lib.rs";
    let found = macros(&indexed, "method", file, "crate::Desk", "glow").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert_eq!(made.call, "lamps! src/lib.rs:16");
    assert_eq!(made.from_call, ["\"tungsten\""]);
    assert!(made.edit.contains("edit the call"), "{}", made.edit);
    let definition = made.definition.expect("the macro");
    assert_eq!(names(&[definition]), set(&["macro crate::lamps"]));
    let expected = [
        "impl crate::Desk",
        "impl crate::Floor",
        "impl crate::Send for Desk",
        "impl crate::Send for Floor",
        "method crate::Desk::off",
        "method crate::Floor::glow",
        "method crate::Floor::off",
        "struct crate::Desk",
        "struct crate::Floor",
    ];
    assert_eq!(listed(&made.also_made), set(&expected));
    assert_eq!(made.missing, None);

    let found = macros(&indexed, "method", file, "crate::Desk", "off").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert!(made.from_call.is_empty(), "{:?}", made.from_call);
    assert!(made.edit.starts_with("Nothing of it is in the call."));

    let found = macros(&indexed, "struct", file, "crate", "Desk").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert_eq!(made.from_call, ["/// Stands on a table.", "Desk"]);

    let found = macros(&indexed, "function", file, "crate", "written").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert!(made.edit.contains("word for word"), "{}", made.edit);
    assert_eq!(made.also_made.count, 0);
}

#[tokio::test]
async fn an_item_says_what_is_missing_in_it() {
    let indexed = Indexed::with_files(&[("lib.rs", LAMPS)]).await;
    let file = "src/lib.rs";
    for (kind, module, name, calls) in [
        ("module", "crate", "crate", 2),
        ("module", "crate::room", "room", 2),
        ("struct", "crate::room", "Chair", 1),
    ] {
        let missing = macros(&indexed, kind, file, module, name).await;
        let missing = missing.expect("macros").missing.expect("gaps");
        assert_eq!(missing.calls, calls, "{name}");
        let found = reasons(&missing);
        assert_eq!(found.len(), calls);
        assert!(found.iter().any(|line| line.starts_with(LEGS)), "{found:?}");
        assert_eq!(found.contains(ABSENT), calls == 2, "{found:?}");
    }
    assert_eq!(
        macros(&indexed, "module", file, "crate::full", "full").await,
        None
    );
}

/// The item is there as it is written, and only the macro knows what it makes of it.
#[tokio::test]
async fn an_item_says_which_attribute_macro_can_change_it() {
    let source = "#[gone::wrap(1)] pub fn start() {}\npub fn stop() {}\n\
        pub struct Lamp;\nimpl Lamp { #[gone::wrap] pub fn glow(&self) {} }\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let file = "src/lib.rs";
    let reason = "no macro with this name is in scope";
    for (kind, module, name, line) in [
        ("function", "crate", "start", 1),
        ("method", "crate::Lamp", "glow", 4),
        ("struct", "crate", "Lamp", 4),
    ] {
        let missing = macros(&indexed, kind, file, module, name).await;
        let missing = missing.expect("macros").missing.expect("a gap");
        let expected = format!("#[gone::wrap] src/lib.rs:{line}: {reason}");
        assert_eq!(reasons(&missing), set(&[&expected]), "{name}");
    }
    let stop = macros(&indexed, "function", file, "crate", "stop").await;
    assert_eq!(stop, None);
    // The method can come from an attribute of the type or its impls. A function next to `start` does not.
    let ask = async |kind, module, name| {
        let arguments = arguments(kind, file, module, name);
        lookup(&indexed, &arguments).await.expect_err("not there")
    };
    let error = ask("method", "crate::Lamp", "dim").await;
    assert!(error.contains("#[gone::wrap]"), "{error}");
    let error = ask("function", "crate", "pause").await;
    assert!(!error.contains("#[gone::wrap]"), "{error}");
}

#[tokio::test]
async fn a_lookup_that_finds_nothing_says_what_is_missing_there() {
    let indexed = Indexed::with_files(&[("lib.rs", LAMPS)]).await;
    let ask = async |kind, module, name| {
        let arguments = arguments(kind, "src/lib.rs", module, name);
        lookup(&indexed, &arguments).await.expect_err("not there")
    };
    let proof = "This does not prove that it does not exist";
    let error = ask("struct", "crate::room", "Hidden").await;
    assert!(error.contains(proof), "{error}");
    let named = "`Hidden` stands in the call absent! src/lib.rs:25: no macro";
    assert!(error.contains(named), "{error}");
    // Such a module is not there, and it could come from the calls in the one around it
    let error = ask("struct", "crate::room::inner", "Deep").await;
    assert!(
        error.contains(proof) && error.contains("absent!"),
        "{error}"
    );
    let error = ask("method", "crate::room::Chair", "sit").await;
    assert!(
        error.contains(proof) && error.contains("gone::legs!"),
        "{error}"
    );
    // All of these two is known
    for module in ["crate", "crate::full"] {
        let error = ask("struct", module, "Hidden").await;
        assert!(!error.contains(proof), "{error}");
    }
}

#[tokio::test]
async fn a_search_that_finds_nothing_names_the_calls_with_its_words() {
    let source = "pub mod room { gone::legs!(four); }\npub fn door() {}\n\nabsent! { Hidden }\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let ask = async |term: &str| {
        let arguments = serde_json::json!({ "search_term": term }).to_string();
        let params = RequestCodeContextGat::deserialize_params(&arguments).expect("arguments");
        let result = RequestCodeContextGat::execute(params, ctx(&indexed)).await;
        let content = result.expect("an answer").content;
        serde_json::from_str::<RequestCodeContextResult>(&content).expect("a result")
    };
    let note = ask("Hidden").await;
    assert!(note.context.is_empty(), "{:?}", note.context);
    let note = note.note.expect("a note");
    assert!(
        note.contains("2 macro calls") && note.contains("absent! src/lib.rs:4"),
        "{note}"
    );
}

const LAMP: &str = r#"
#[macro_export]
macro_rules! lamp {
    ($name:ident $bulb:literal) => { pub fn $name() -> &'static str { concat!($bulb, "tungsten") } };
}
lamp!(own "cellar");
"#;
const HOUSE: &str = "lamps_pkg::lamp!(porch \"veranda\");\npub fn door() {}\n";

#[tokio::test]
async fn a_macro_says_where_it_is_used_in_all_packages() {
    let indexed = Indexed::workspace(LAMP, HOUSE).await;
    let file = "lamps_pkg/src/lib.rs";
    let found = macros(&indexed, "macro", file, "crate", "lamp").await;
    let used = found.expect("macros").used_by.expect("uses");
    assert_eq!((used.calls, used.items_made), (2, 2));
    let files = used.files.iter();
    let files: Vec<_> = files
        .map(|file| (&*file.file_path, &file.lines[..], file.item_names.join(" ")))
        .collect();
    let expected = [
        ("house/src/lib.rs", &[1][..], "porch".to_string()),
        (file, &[6][..], "own".to_string()),
    ];
    assert_eq!(files, expected);
    let found = macros(&indexed, "function", "house/src/lib.rs", "crate", "porch").await;
    let definition = found.expect("macros").made_by.expect("a call").definition;
    assert_eq!(definition.expect("the macro").file_path, file);
}

/// Edits the item through `apply_code_edit`, as an agent does, and gives what the edit did.
async fn edit(indexed: &Indexed, canon: &str, code: &str) -> Option<MacroEffects> {
    let request_id = Uuid::new_v4();
    let mut events = indexed.event_bus.subscribe(EventPriority::Realtime);
    apply_code_edit_tool(ToolCallParams {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id,
        parent_id: Uuid::new_v4(),
        name: ToolName::ApplyCodeEdit,
        typed_req: ApplyCodeEditRequest {
            confidence: None,
            edits: vec![Edit::Canonical {
                file: indexed.source_file.display().to_string(),
                canon: canon.to_string(),
                node_type: NodeType::Macro,
                code: code.to_string(),
            }],
        },
        call_id: ArcStr::from(request_id.to_string()),
    })
    .await;
    let proposals = indexed.state.proposals.read().await;
    let proposal = proposals
        .values()
        .find(|found| found.request_id == request_id);
    let Some(proposal) = proposal.map(|found| found.proposal_id) else {
        while let Ok(event) = events.try_recv() {
            println!("{event:?}");
        }
        panic!("no proposal");
    };
    drop(proposals);
    approve_edits(&indexed.state, &indexed.event_bus, proposal).await;
    loop {
        let event = events.recv().await.expect("event bus");
        if let AppEvent::System(SystemEvent::ToolCallFailed { error, .. }) = &event {
            panic!("{error}");
        }
        let AppEvent::System(SystemEvent::ToolCallCompleted { content, .. }) = event else {
            continue;
        };
        let content: serde_json::Value = serde_json::from_str(&content).expect("json");
        if content["results"].is_array() {
            println!("{}", content["macro_effects"]);
            return serde_json::from_value(content["macro_effects"].clone()).expect("effects");
        }
    }
}

#[tokio::test]
async fn an_edit_of_a_macro_says_which_items_are_gone() {
    let source = "macro_rules! lamp { ($name:ident) => { pub struct $name; impl $name { pub fn glow(&self) {} } }; }\nlamp!(Desk);\npub fn kept() {}\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    // Another text of one item
    let effects = edit(
        &indexed,
        "crate::lamp",
        "macro_rules! lamp { ($name:ident) => { pub struct $name; impl $name { pub fn glow(&self) { loop {} } } }; }",
    )
    .await
    .expect("effects");
    let changed = effects.changed.as_ref().expect("a changed item");
    assert_eq!(listed(changed), set(&["method crate::Desk::glow"]));
    assert_eq!(
        (effects.gone, effects.new, effects.broken_calls),
        (None, None, None)
    );
    // One item less, one more
    let effects = edit(
        &indexed,
        "crate::lamp",
        "macro_rules! lamp { ($name:ident) => { pub struct $name; impl $name { pub fn dim(&self) {} } }; }",
    )
    .await
    .expect("effects");
    let (gone, new) = (effects.gone.expect("gone"), effects.new.expect("new"));
    assert_eq!(listed(&gone), set(&["method crate::Desk::glow"]));
    assert_eq!(listed(&new), set(&["method crate::Desk::dim"]));
    // The macro no longer fits its call
    let effects = edit(
        &indexed,
        "crate::lamp",
        "macro_rules! lamp { ($name:literal) => { pub struct Lamp; }; }",
    )
    .await
    .expect("effects");
    let gone = effects.gone.expect("gone");
    let expected = [
        "impl crate::Desk",
        "method crate::Desk::dim",
        "struct crate::Desk",
    ];
    assert_eq!(listed(&gone), set(&expected));
    let broken = effects.broken_calls.expect("the call");
    assert_eq!(broken.calls, 1);
    let reason = "lamp! src/lib.rs:2: the call does not fit the macro: ";
    assert!(
        reasons(&broken).iter().all(|line| line.starts_with(reason)),
        "{broken:?}"
    );
    // It changes nothing that a macro makes
    let effects = edit(
        &indexed,
        "crate::lamp",
        "macro_rules! lamp { ($name:literal) => { pub struct Bulb; }; }",
    )
    .await;
    assert_eq!(effects, None);
}

/// Some reasons for a gap stay after `house` is read again. Then it counts as current, and it is read for a change of
/// `lamps_pkg` only.
#[tokio::test]
async fn a_macro_that_stays_missing_does_not_make_a_package_stale() {
    // There is a public macro `lamp`, and not at this path
    let house = "lamps_pkg::room::lamp!(porch \"veranda\");\npub fn door() {}\n";
    let lamps = format!("{LAMP}pub mod room {{}}\n");
    let indexed = Indexed::workspace(&lamps, house).await;
    let door = arguments("function", "house/src/lib.rs", "crate", "door");
    for lamps in [lamps.replace("tungsten", "neon"), lamps] {
        lookup(&indexed, &door).await.expect("a current package");
        std::fs::write(&indexed.source_file, lamps).expect("write");
        let (tx, rx) = tokio::sync::oneshot::channel();
        scan_for_change_for_test(&indexed.state, &indexed.event_bus, tx)
            .await
            .expect("scan");
        assert_eq!(
            rx.await.expect("paths"),
            Some(vec![indexed.source_file.clone()])
        );
        lookup(&indexed, &door).await.expect("a current package");
        let house = indexed
            .source_file
            .ancestors()
            .nth(3)
            .expect("root")
            .join("house");
        let is_current = ploke_tui::parser::is_crate_current(&indexed.state.db, &house);
        assert!(is_current.expect("an answer"));
    }
}

/// The files of `house` do not change, but what its call makes does.
#[tokio::test]
async fn a_changed_macro_reaches_the_packages_that_use_it() {
    let porch = arguments("function", "house/src/lib.rs", "crate", "porch");
    for is_targeted in [true, false] {
        let indexed = Indexed::workspace(LAMP, HOUSE).await;
        assert!(
            lookup(&indexed, &porch)
                .await
                .expect("porch")
                .contains("tungsten")
        );
        let steps = [
            ("halogen", LAMP.replace("tungsten", "halogen")),
            // It is gone, and `house` has a gap
            ("", LAMP.replace("lamp", "torch")),
            ("neon", LAMP.replace("tungsten", "neon")),
        ];
        for (word, lamps) in steps {
            std::fs::write(&indexed.source_file, lamps).expect("write");
            let (tx, _rx) = tokio::sync::oneshot::channel();
            let (state, bus) = (&indexed.state, &indexed.event_bus);
            match is_targeted {
                true => {
                    let paths = vec![indexed.source_file.clone()];
                    scan_paths_for_change_for_test(state, bus, paths, tx).await
                }
                false => scan_for_change_for_test(state, bus, tx).await,
            }
            .expect("scan");
            let outdated = ploke_db::macro_calls::outdated_users(&indexed.state.db);
            assert!(outdated.expect("a list").is_empty(), "{word}");
            match (word, lookup(&indexed, &porch).await) {
                ("", Err(error)) => assert!(error.contains("lamps_pkg::lamp!"), "{error}"),
                ("", Ok(found)) => panic!("{found}"),
                (word, found) => assert!(found.expect("porch").contains(word), "{word}"),
            }
        }
    }
}

/// Indexing succeeds, and the user is told what the index lacks.
#[tokio::test]
async fn indexing_tells_how_many_calls_are_not_expanded() {
    let indexed = Indexed::with_files(&[("lib.rs", LAMPS)]).await;
    let mut events = indexed.event_bus.subscribe(EventPriority::Background);
    let mut realtime = indexed.event_bus.subscribe(EventPriority::Realtime);
    indexed.index(true).await;
    let mut told = Vec::new();
    for receiver in [&mut events, &mut realtime] {
        while let Ok(event) = receiver.try_recv() {
            if let AppEvent::Error(error) = event {
                told.push(error.message);
            }
        }
    }
    let [told] = &told[..] else {
        panic!("{told:?}");
    };
    let expected = "2 macro calls, derives and attributes are not expanded, so what they make cannot be found:\n2: no macro with this name is in scope (absent!, gone::legs!)";
    assert_eq!(told, expected);
}

/// The counts are of all items, and only some have their names.
#[tokio::test]
async fn a_call_that_makes_hundreds_of_items_has_a_short_answer() {
    let names: Vec<_> = (0..300).map(|index| format!("Lamp{index}")).collect();
    let source = format!(
        "macro_rules! lamps {{ ($($name:ident)*) => {{ $(pub struct $name;)* }}; }}\nlamps!({});\n",
        names.join(" ")
    );
    let indexed = Indexed::with_files(&[("lib.rs", &source)]).await;
    let file = "src/lib.rs";
    let made = macros(&indexed, "struct", file, "crate", "Lamp7").await;
    let made = made.expect("macros").made_by.expect("a call").also_made;
    let shown = names_of(&made);
    assert_eq!((made.count, made.not_shown, shown), (299, 259, 40));
    let used = macros(&indexed, "macro", file, "crate", "lamps").await;
    let used = used.expect("macros").used_by.expect("uses");
    assert_eq!((used.calls, used.items_made), (1, 300));
    assert_eq!(used.files[0].item_names.len(), 40);
}

fn names_of(list: &ItemList) -> usize {
    list.items.iter().map(|group| group.item_names.len()).sum()
}

/// A derive makes impls. So it says who made a method, and it is no reason for a missing struct.
#[tokio::test]
async fn derives_are_told_apart_from_calls() {
    let source = "#[derive(Clone, Nowhere)]\npub struct Desk { pub lamp: u8 }\npub fn kept() {}\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let file = "src/lib.rs";
    let made = macros(&indexed, "method", file, "crate::Desk", "clone").await;
    let made = made.expect("macros").made_by.expect("a derive");
    assert_eq!(made.call, "derive(Clone) src/lib.rs:1");
    assert!(made.edit.starts_with("A derive made it"), "{}", made.edit);
    let missing = macros(&indexed, "struct", file, "crate", "Desk").await;
    let missing = missing.expect("macros").missing.expect("a gap");
    let expected = "derive(Nowhere) src/lib.rs:1: no macro with this name is in scope";
    assert_eq!(reasons(&missing), set(&[expected]));

    let ask = async |kind, module, name| {
        let arguments = arguments(kind, file, module, name);
        lookup(&indexed, &arguments).await.expect_err("not there")
    };
    let proof = "This does not prove";
    let error = ask("struct", "crate", "Chair").await;
    assert!(!error.contains(proof), "{error}");
    let error = ask("method", "crate::Desk", "nowhere").await;
    assert!(
        error.contains(proof) && error.contains("derive(Nowhere)"),
        "{error}"
    );
}

const SCRIPT: &str = "fn main() {
    let file = format!(\"{}/made.rs\", std::env::var(\"OUT_DIR\").unwrap());
    std::fs::write(file, \"pub struct Made;\").unwrap();
}
";

/// No macro has the text of an included item, and a file that the build script writes is there after a build only.
#[tokio::test]
async fn an_included_item_says_which_file_to_edit() {
    let lib = "macro_rules! lamp { ($name:ident) => { pub struct $name { pub bulb: u8 } }; }\n\
        include!(\"parts/shelves.in\");\n\
        pub mod built { include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\")); }\n";
    let indexed = Indexed::with_files(&[("lib.rs", lib)]).await;
    let root = indexed.root();
    std::fs::create_dir(root.join("src/parts")).expect("a folder");
    let shelves = "#[derive(Clone)]\npub struct Shelf;\nlamp!(Desk);\n";
    std::fs::write(root.join("src/parts/shelves.in"), shelves).expect("the file");
    std::fs::write(root.join("build.rs"), SCRIPT).expect("the script");
    indexed.index(true).await;

    let file = "src/lib.rs";
    let made = async |name: &str| {
        let found = macros(&indexed, "struct", file, "crate", name).await;
        found.expect("macros").made_by.expect("a call")
    };
    let shelf = made("Shelf").await;
    assert_eq!(shelf.call, "include! src/lib.rs:2");
    assert_eq!(
        shelf.edit,
        "Its text is in src/parts/shelves.in, which the call brings in. Edit that file."
    );
    let found = macros(&indexed, "method", file, "crate::Shelf", "clone").await;
    let clone = found.expect("macros").made_by.expect("a derive");
    assert!(
        clone.edit.starts_with("`derive(Clone)` made it"),
        "{}",
        clone.edit
    );
    let desk = made("Desk").await;
    assert_eq!(desk.call, "include! src/lib.rs:2");
    assert_eq!(
        desk.edit,
        "The call of `lamp!` is in src/parts/shelves.in. Edit that file. The rest is in the definition of `lamp!`."
    );
    assert_eq!(
        names(&[desk.definition.expect("the macro")]),
        set(&["macro crate::lamp"])
    );

    let missing = macros(&indexed, "module", file, "crate::built", "built").await;
    let missing = missing.expect("macros").missing.expect("a gap");
    let [reason] = &missing.reasons[..] else {
        panic!("{missing:?}")
    };
    assert!(
        reason.reason.contains("cargo check -p lamps@0.1.0"),
        "{}",
        reason.reason
    );

    super::parts_together::build(&root);
    indexed.index(true).await;
    let found = macros(&indexed, "struct", file, "crate::built", "Made").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert!(
        made.edit.contains("edit the script and build again"),
        "{}",
        made.edit
    );
}
