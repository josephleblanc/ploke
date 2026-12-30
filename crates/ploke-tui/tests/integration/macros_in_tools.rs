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
use ploke_tui::tools::insert_rust_item::InsertRustItem;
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
    let root = macros(&indexed, "module", file, "crate", "crate").await;
    let root = root.expect("macros").missing.expect("a count");
    let line = "The items in this module have macros that are not expanded (attribute macros: 2). Most frequent reason: \
        no macro with this name is in scope. `code_item_edges` of an item has the details.";
    assert_eq!((root.calls, root.on_items.as_deref()), (0, Some(line)));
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

/// As with `#[async_trait]`: the method has no attribute, and still a macro writes it again.
#[tokio::test]
async fn an_item_says_which_macros_are_around_it() {
    let source = "pub struct Lamp;\n#[gone::wrap] impl Lamp { pub fn glow(&self) {} }\n\
        #[gone::wrap] pub mod room {\n#[gone::wrap] pub trait Shine { fn shine(&self); }\n}\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let file = "src/lib.rs";
    let place = |line: usize| {
        format!("#[gone::wrap] src/lib.rs:{line}: no macro with this name is in scope")
    };
    for (kind, module, name, lines) in [
        ("method", "crate::Lamp", "glow", vec![2]),
        ("method", "crate::room::Shine", "shine", vec![3, 4]),
        ("trait", "crate::room", "Shine", vec![3]),
    ] {
        let info = macros(&indexed, kind, file, module, name).await;
        let around = info.expect("macros").may_change_it.expect("a gap");
        let expected: BTreeSet<_> = lines.into_iter().map(place).collect();
        assert_eq!(reasons(&around), expected, "{name}");
    }
    let lamp = macros(&indexed, "struct", file, "crate", "Lamp").await;
    let lamp = lamp.expect("macros");
    assert_eq!(lamp.may_change_it, None);
    assert_eq!(
        reasons(&lamp.missing.expect("a gap")),
        BTreeSet::from([place(2)])
    );
}

#[tokio::test]
async fn a_test_says_that_a_build_can_leave_it_out() {
    let source = "#[inline] #[test] fn check() {}\n#[inline] fn plain() {}\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let info = macros(&indexed, "function", "src/lib.rs", "crate", "check").await;
    let found = info.expect("macros").open_attributes;
    assert!(
        found.len() == 1 && found[0].starts_with("#[test] on the item: rustc can"),
        "{found:?}"
    );
    let plain = macros(&indexed, "function", "src/lib.rs", "crate", "plain").await;
    assert_eq!(plain, None);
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
        let is_current = ploke_tui::parser::is_crate_current(
            &indexed.state.db,
            indexed.state.system.known_packages(),
            &house,
        );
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
    let indexed = Indexed::with_files(&[(
        "lib.rs",
        &format!("{LAMPS}#[derive(Nowhere)] struct Shelf; #[gone::wrap] fn open() {{}}"),
    )])
    .await;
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
    let expected = "2 macro calls are not expanded, so what they make cannot be found:\n2: no macro with this name is in scope (absent!, gone::legs!)\n\
        1 derives are not expanded, so their impls are missing:\n1: no macro with this name is in scope (#[derive(Nowhere)])\n\
        1 attribute macros are not expanded, so their items are known only as they are written:\n1: no macro with this name is in scope (#[gone::wrap])";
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
    assert_eq!(made.call, "#[derive(Clone)] src/lib.rs:1");
    assert!(made.edit.starts_with("A derive made it"), "{}", made.edit);
    let missing = macros(&indexed, "struct", file, "crate", "Desk").await;
    let missing = missing.expect("macros").missing.expect("a gap");
    let expected = "#[derive(Nowhere)] src/lib.rs:1: no macro with this name is in scope";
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

async fn insert(indexed: &Indexed, kind: &str, canon: &str, code: &str) -> Result<String, String> {
    let arguments = serde_json::json!({
        "file": "src/lib.rs", "container_kind": kind, "container_canon": canon,
        "item_kind": "function", "code": code,
    })
    .to_string();
    let mut ctx = ctx(indexed);
    ctx.call_id = ArcStr::from(Uuid::new_v4().to_string());
    let params = InsertRustItem::deserialize_params(&arguments).expect("valid arguments");
    let result = InsertRustItem::execute(params, ctx).await;
    result
        .map(|found| found.content)
        .map_err(|error| InsertRustItem::adapt_error(error.into()).to_string())
}

/// The text of the file has no such container, so the reason is in the graph.
#[tokio::test]
async fn an_insert_into_what_a_macro_made_names_the_macro() {
    let source = format!(
        "{LAMPS}as_is! {{ pub struct Stool; impl Stool {{ pub fn sit(&self) {{}} }} pub mod shed {{}} }}\n"
    );
    let indexed = Indexed::with_files(&[("lib.rs", &source)]).await;
    let code = "pub fn added() {}";
    let refused = async |kind, canon| {
        insert(&indexed, kind, canon, code)
            .await
            .expect_err("not in the file")
    };
    let error = refused("impl", "crate::room::Wall").await;
    let expected =
        "lamps! src/lib.rs:24 made it. Edit that call or the macro, or insert an impl block";
    assert!(error.contains(expected), "{error}");
    // Nothing made it, but a call that is not expanded could
    let error = refused("impl", "crate::room::Hidden").await;
    assert!(
        error.contains("`Hidden` stands in the call absent!"),
        "{error}"
    );
    let error = refused("trait", "crate::full::Nowhere").await;
    assert!(!error.contains("does not prove"), "{error}");

    // They stand in a call word for word
    for (kind, canon) in [("impl", "crate::Stool"), ("module", "crate::shed")] {
        let error = refused(kind, canon).await;
        let expected =
            "it stands in the macro call as_is! src/lib.rs:31, where this tool inserts nothing";
        assert!(error.contains(expected), "{error}");
    }
    assert!(indexed.state.proposals.read().await.is_empty());
}

/// Edits of what a derive or a call made are refused with what to do instead.
#[tokio::test]
async fn made_text_says_how_to_change_it() {
    let source = "#[derive(Clone)]\npub struct Desk { pub lamp: u8 }\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let arguments = arguments("method", "src/lib.rs", "crate::Desk", "clone");
    let shown = lookup(&indexed, &arguments).await.expect("the method");
    let expected = "Made by `#[derive(Clone)]` in line 1 of this file. To change it, write the impl by hand and take `Clone` out of the derive.";
    assert!(shown.contains(expected), "{shown}");
}

/// A gap is told of if it is in a found item or has a name of the search, and else not.
#[tokio::test]
async fn a_search_with_results_tells_only_of_gaps_that_matter() {
    let source = "pub struct Lantern;\nimpl Lantern { pub fn glow(&self) {} gone::legs!(four); }\n\
        pub fn veranda_door() {}\nabsent! { veranda_door light }\npub fn cellar_door() {}\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let ask = async |term: &str| {
        let arguments = serde_json::json!({ "search_term": term }).to_string();
        let params = RequestCodeContextGat::deserialize_params(&arguments).expect("arguments");
        let result = RequestCodeContextGat::execute(params, ctx(&indexed)).await;
        let content = result.expect("an answer").content;
        let found = serde_json::from_str::<RequestCodeContextResult>(&content).expect("a result");
        assert!(!found.context.is_empty(), "{term}");
        found.note.unwrap_or_default()
    };
    let note = ask("veranda_door").await;
    assert!(
        note.contains("absent! src/lib.rs:4") && !note.contains("legs"),
        "{note}"
    );
    let note = ask("Lantern").await;
    assert!(
        note.contains("gone::legs! src/lib.rs:2") && !note.contains("absent"),
        "{note}"
    );
    let note = ask("cellar_door").await;
    assert!(!note.contains("not expanded"), "{note}");
}

/// What is not expanded at an item hides no other one. No answer names it, but each says how much there is.
#[tokio::test]
async fn an_answer_counts_what_is_not_expanded_at_its_items() {
    let source = "macro_rules! rooms {\n\
        ($name:ident $door:ident) => { #[derive(Clone, gone::Paint)] pub struct $name; #[gone::wrap] pub fn $door() {} };\n}\n\
        rooms!(Attic attic_door);\nrooms!(Cellar cellar_door);\npub fn garden() {}\n";
    let indexed = Indexed::with_files(&[("lib.rs", source)]).await;
    let file = "src/lib.rs";
    let line = |items: &str, counts: &str| {
        format!(
            "{items} have macros that are not expanded ({counts}). Most frequent reason: \
             no macro with this name is in scope. `code_item_edges` of an item has the details."
        )
    };
    let made = macros(&indexed, "struct", file, "crate", "Attic").await;
    let missing = made.expect("macros").made_by.expect("a call").missing;
    let missing = missing.expect("a count");
    let expected = line(
        "The items that this call made",
        "derives: 1, attribute macros: 1",
    );
    assert_eq!((missing.calls, missing.on_items), (0, Some(expected)));
    let used = macros(&indexed, "macro", file, "crate", "rooms").await;
    let missing = used.expect("macros").used_by.expect("uses").missing;
    let missing = missing.expect("a count");
    let expected = line(
        "The items that these calls made",
        "derives: 2, attribute macros: 2",
    );
    assert_eq!((missing.calls, missing.on_items), (0, Some(expected)));

    let ask = async |term: &str| {
        let arguments = serde_json::json!({ "search_term": term }).to_string();
        let params = RequestCodeContextGat::deserialize_params(&arguments).expect("arguments");
        let result = RequestCodeContextGat::execute(params, ctx(&indexed)).await;
        let content = result.expect("an answer").content;
        serde_json::from_str::<RequestCodeContextResult>(&content).expect("a result")
    };
    let nothing = ask("Veranda").await;
    assert!(nothing.context.is_empty(), "{:?}", nothing.context);
    let expected = line(
        "The items in the loaded packages",
        "derives: 2, attribute macros: 2",
    );
    let note = nothing.note.expect("a note");
    assert!(note.contains(&expected), "{note}");
    let found = ask("Attic").await;
    let paths = found.context.iter().map(|part| part.canon_path.as_ref());
    let paths: Vec<&str> = paths.collect();
    let count = |end: &str| paths.iter().filter(|path| path.ends_with(end)).count();
    let (derives, attributes) = (count("Attic") + count("Cellar"), count("_door"));
    assert!(derives > 0, "{paths:?}");
    let counts = match attributes {
        0 => format!("derives: {derives}"),
        _ => format!("derives: {derives}, attribute macros: {attributes}"),
    };
    let note = found.note.expect("a note");
    assert!(
        note.contains(&line("The found items or what is around them", &counts)),
        "{note}"
    );
    let note = ask("garden").await.note.unwrap_or_default();
    assert!(!note.contains("not expanded"), "{note}");
}

// Some editors put a byte order mark in front.
const PARTS: &str = "\u{feff}// A comment.\n/// Docs.\npub fn brought() {}\nlamps! { Shelf \"cellar\" }\n\
    absent! { Pantry }\n#[macro_export]\nmacro_rules! hook { ($name:ident) => { pub fn $name() {} }; }\n";

/// What `include!` brings is told of with its own file and line, not with those of the `include!`.
#[tokio::test]
async fn an_included_item_is_told_of_with_its_own_file() {
    let source = format!("{LAMPS}include!(\"parts.rs\");\nhook!(coat);\n");
    let files = [("lib.rs", &*source), ("parts.rs", PARTS)];
    let indexed = Indexed::with_files(&files).await;
    let file = "src/lib.rs";
    let found = macros(&indexed, "function", file, "crate", "brought").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert_eq!(made.call, "include! src/lib.rs:31");
    let expected = "Its text is in src/parts.rs:2, which the call brings in. Edit that file.";
    assert_eq!(made.edit, expected);
    let missing = made.missing.expect("a gap");
    let absent = "absent! src/parts.rs:5: no macro with this name is in scope";
    assert_eq!(reasons(&missing), set(&[absent]));

    let found = macros(&indexed, "struct", file, "crate", "Shelf").await;
    let made = found.expect("macros").made_by.expect("a call");
    let expected = "The call of `lamps!` is in src/parts.rs:4. Edit that file. The rest is in the definition of `lamps!`.";
    assert_eq!(made.edit, expected);
    let found = macros(&indexed, "macro", file, "crate", "lamps").await;
    let used = found.expect("macros").used_by.expect("uses");
    let of_parts = used
        .files
        .iter()
        .find(|file| file.file_path == "src/parts.rs");
    assert_eq!(of_parts.expect("a use").lines, [4]);

    let arguments = arguments("function", file, "crate", "brought");
    let shown = lookup(&indexed, &arguments).await.expect("the function");
    assert!(
        shown.contains("It comes from line 2 of") && shown.contains("src/parts.rs`"),
        "{shown}"
    );
    let arguments = self::arguments("struct", file, "crate", "Pantry");
    let error = lookup(&indexed, &arguments).await.expect_err("not there");
    assert!(
        error.contains("`Pantry` stands in the call absent! src/parts.rs:5"),
        "{error}"
    );

    // The file with the macro is the one to compare when the package is not loaded
    let rows = indexed
        .state
        .db
        .raw_query("?[file_path, file_hash] := *used_macro{ file_path, file_hash @ 'NOW' }");
    let rows = rows.expect("the macros").rows;
    let files: BTreeSet<_> = rows
        .iter()
        .map(|row| {
            let path = row[0].get_str().expect("a path");
            let bytes = std::fs::read(path).expect("the file");
            let hash = ploke_core::file_hash::FileHash::from_bytes(&bytes)
                .0
                .to_vec();
            assert_eq!(row[1], cozo::DataValue::Bytes(hash), "{path}");
            path.rsplit('/').next().expect("a name").to_string()
        })
        .collect();
    assert_eq!(files, set(&["lib.rs", "parts.rs"]));
}

/// An edit of a file that the build script wrote is lost.
#[tokio::test]
async fn an_item_of_a_build_script_leads_to_the_script() {
    let source = "include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\npub fn kept() {}\n";
    let indexed = Indexed::with_build_script(source, "\npub fn made_by_script() {}\n").await;
    let file = "src/lib.rs";
    let found = macros(&indexed, "function", file, "crate", "made_by_script").await;
    let made = found.expect("macros").made_by.expect("a call");
    assert!(
        made.edit.contains("/out/made.rs:2 (written by build.rs)"),
        "{}",
        made.edit
    );
    assert!(made.edit.contains("edit `build.rs`"), "{}", made.edit);
    let arguments = arguments("function", file, "crate", "made_by_script");
    let shown = lookup(&indexed, &arguments).await.expect("the function");
    assert!(shown.contains("which the build script wrote"), "{shown}");
}

/// Every tool answers beside each cause of a gap that a small package can have, and an edit is read.
#[tokio::test]
async fn every_cause_of_a_gap_can_be_told() {
    let house = r#"
#[derive(Clone, Nowhere)]
pub struct Door { pub lamp: u8 }
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
macro_rules! deep { () => { deep!{} }; }
absent! { one }
pub fn sized(_size: absent!()) {}
as_is!(1);
deep! {}
include!("none.rs");
include!(concat!(env!("OUT_DIR"), "/made.rs"));
gone::lamp!();
lamps_pkg::nowhere!();
std::nowhere!();
late! {}
macro_rules! late { () => {}; }
"#;
    let build = ("house/build.rs", "fn main() {}\n");
    let gone = "gone = \"1\"\n";
    let indexed = Indexed::workspace_with(LAMP, house, gone, &[build]).await;
    let db = &indexed.state.db;
    let causes = || {
        let rows = db.raw_query("?[cause] := *macro_gap{ cause @ 'NOW' }");
        let rows = rows.expect("the causes").rows.into_iter();
        let causes = rows.map(|row| row[0].get_str().expect("a cause").to_string());
        causes.collect::<BTreeSet<_>>()
    };
    let expected = [
        "BuildScript",
        "Call",
        "Include",
        "NotFound",
        "NotInPackage",
        "NotOnDisk",
        "OtherPackage",
        "TooDeep",
    ];
    assert_eq!(causes(), set(&expected));

    let file = "house/src/lib.rs";
    let missing = macros(&indexed, "module", file, "crate", "crate").await;
    let missing = missing.expect("macros").missing.expect("gaps");
    // Not the derive and the type: they make no item of the module, which only counts them
    assert_eq!(missing.calls, 9);
    let line = "The items in this module have macros that are not expanded (derives: 1, calls in the place of a type: 1). Most frequent reason: \
        no macro with this name is in scope. `code_item_edges` of an item has the details.";
    assert_eq!(missing.on_items.as_deref(), Some(line));
    let missing = macros(&indexed, "struct", file, "crate", "Door").await;
    let missing = missing.expect("macros").missing.expect("a gap");
    assert_eq!((missing.calls, missing.on_items), (1, None));
    // The same for a call in the place of a type
    let missing = macros(&indexed, "function", file, "crate", "sized").await;
    let missing = missing.expect("macros").missing.expect("a gap");
    assert_eq!(missing.calls, 1);
    let arguments = arguments("struct", file, "crate", "Hidden");
    let error = lookup(&indexed, &arguments).await.expect_err("not there");
    assert!(
        error.contains("9 macro calls there are not expanded"),
        "{error}"
    );

    // Both the package with the gaps and the one whose macro is missing
    for (path, text) in [
        (file, format!("{house}pub fn added() {{}}\n")),
        (
            "lamps_pkg/src/lib.rs",
            format!(
                "{LAMP}#[macro_export]\nmacro_rules! nowhere {{ () => {{ pub fn found() {{}} }}; }}\n"
            ),
        ),
    ] {
        let path = indexed.root().join(path);
        std::fs::write(&path, text).expect("write source");
        let (sender, _receiver) = tokio::sync::oneshot::channel();
        let (state, bus) = (&indexed.state, &indexed.event_bus);
        let scanned = scan_paths_for_change_for_test(state, bus, vec![path], sender).await;
        scanned.expect("the scan");
    }
    for name in ["added", "found"] {
        let arguments = self::arguments("function", file, "crate", name);
        lookup(&indexed, &arguments).await.expect(name);
    }
    assert!(!causes().contains("NotInPackage"));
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
        "Its text is in src/parts/shelves.in:1, which the call brings in. Edit that file."
    );
    let found = macros(&indexed, "method", file, "crate::Shelf", "clone").await;
    let clone = found.expect("macros").made_by.expect("a derive");
    assert!(
        clone
            .edit
            .starts_with("`derive(Clone)` made it from the type in src/parts/shelves.in:1. Edit"),
        "{}",
        clone.edit
    );
    let desk = made("Desk").await;
    assert_eq!(desk.call, "include! src/lib.rs:2");
    assert_eq!(
        desk.edit,
        "The call of `lamp!` is in src/parts/shelves.in:3. Edit that file. The rest is in the definition of `lamp!`."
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
        made.edit
            .contains("edit `build.rs` or what that reads, and build again"),
        "{}",
        made.edit
    );
}
