//! Moving through the module tree with `code_item_edges`, across files.

use std::collections::BTreeSet;
use std::sync::Arc;

use ploke_core::ArcStr;
use ploke_tui::tools::get_code_edges::{
    CodeItemEdges, EdgesParamsOwned, NeighborGroup, NodeEdgeInfo,
};
use ploke_tui::tools::{Ctx, Tool};
use uuid::Uuid;

use super::search_after_indexing::Indexed;

const LIB: &str = r#"
pub mod lamps;
#[path = "odd.rs"]
pub mod mounted;
pub mod inner {
    pub struct Deep;
    pub mod inner {}
}
pub trait Shape { fn area(&self) -> u8; }
pub fn free() {}
"#;
const LAMPS: &str = r#"
pub struct Lamp;
pub struct Torch;
impl Lamp { pub fn glow(&self) {} }
impl Lamp { pub const WATTS: u8 = 1; }
impl crate::Shape for Lamp { fn area(&self) -> u8 { 0 } }
impl crate::Shape for u8 { fn area(&self) -> u8 { 1 } }
"#;
// The same type name as in `lamps`, with items of its own.
const ODD: &str = "pub struct Lamp;\nimpl Lamp { pub fn flicker(&self) {} }\n";

async fn edges(indexed: &Indexed, item: &EdgesParamsOwned) -> NodeEdgeInfo {
    let arguments = serde_json::to_string(item).expect("arguments");
    let params = CodeItemEdges::deserialize_params(&arguments).expect("valid arguments");
    let ctx = Ctx {
        state: Arc::clone(&indexed.state),
        event_bus: Arc::clone(&indexed.event_bus),
        request_id: Uuid::new_v4(),
        parent_id: Uuid::new_v4(),
        call_id: ArcStr::from("edges"),
    };
    let result = CodeItemEdges::execute(params, ctx).await;
    let content = result.unwrap_or_else(|e| panic!("{item:?}: {e}")).content;
    serde_json::from_str(&content).expect("a result")
}

fn item(kind: &str, file: &str, module: &str, name: &str) -> EdgesParamsOwned {
    EdgesParamsOwned {
        item_name: name.into(),
        file_path: format!("src/{file}"),
        node_kind: kind.into(),
        module_path: module.into(),
    }
}

/// The arguments of the next call for each item in the groups.
fn calls(groups: &[NeighborGroup]) -> impl Iterator<Item = EdgesParamsOwned> {
    groups.iter().flat_map(|group| {
        let call = |name: &String| EdgesParamsOwned {
            item_name: name.clone(),
            file_path: group.file_path.clone(),
            node_kind: group.node_kind.clone(),
            module_path: group.module_path.clone(),
        };
        group.item_names.iter().map(call)
    })
}

fn show(item: &EdgesParamsOwned) -> String {
    let EdgesParamsOwned {
        item_name,
        file_path,
        node_kind,
        module_path,
    } = item;
    format!("{node_kind} {item_name} in {module_path} ({file_path})")
}

fn shown(groups: &[NeighborGroup]) -> BTreeSet<String> {
    calls(groups).map(|item| show(&item)).collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| item.to_string()).collect()
}

async fn indexed() -> Indexed {
    Indexed::with_files(&[("lib.rs", LIB), ("lamps.rs", LAMPS), ("odd.rs", ODD)]).await
}

#[tokio::test]
async fn neighbors_are_found_across_files() {
    let indexed = indexed().await;
    let root = "module crate in crate (src/lib.rs)";
    let lamps = "module lamps in crate::lamps (src/lamps.rs)";
    let lamp = "struct Lamp in crate::lamps (src/lamps.rs)";
    let torch = "struct Torch in crate::lamps (src/lamps.rs)";
    // The type of this impl is not an item of the package, so its items are in the module.
    let of_u8 = "method area in crate::lamps::u8 (src/lamps.rs)";
    let glow = "method glow in crate::lamps::Lamp (src/lamps.rs)";
    let watts = "assoc_const WATTS in crate::lamps::Lamp (src/lamps.rs)";
    let area = "method area in crate::lamps::Lamp (src/lamps.rs)";
    let beside_lamps = [
        "module mounted in crate::mounted (src/odd.rs)",
        "module inner in crate::inner (src/lib.rs)",
        "trait Shape in crate (src/lib.rs)",
        "function free in crate (src/lib.rs)",
    ];

    let module = edges(
        &indexed,
        &item("module", "lamps.rs", "crate::lamps", "lamps"),
    )
    .await;
    assert_eq!(shown(&module.neighbors.parents), set(&[root]));
    assert_eq!(shown(&module.neighbors.siblings), set(&beside_lamps));
    assert_eq!(
        shown(&module.neighbors.children),
        set(&[lamp, torch, of_u8])
    );

    // The `mod lamps;` line stands for the same module.
    let line = edges(&indexed, &item("module", "lib.rs", "crate::lamps", "lamps")).await;
    assert_eq!(line.neighbors, module.neighbors);

    let ty = edges(
        &indexed,
        &item("struct", "lamps.rs", "crate::lamps", "Lamp"),
    )
    .await;
    assert_eq!(shown(&ty.neighbors.parents), set(&[lamps]));
    assert_eq!(shown(&ty.neighbors.siblings), set(&[torch, of_u8]));
    assert_eq!(shown(&ty.neighbors.children), set(&[glow, watts, area]));

    let method = edges(
        &indexed,
        &item("method", "lamps.rs", "crate::lamps::Lamp", "glow"),
    )
    .await;
    assert_eq!(shown(&method.neighbors.parents), set(&[lamp]));
    assert_eq!(shown(&method.neighbors.siblings), set(&[watts, area]));
    assert!(method.neighbors.children.is_empty());
}

#[tokio::test]
async fn every_neighbor_can_be_the_next_call() {
    let indexed = indexed().await;
    let mut open = vec![item("module", "lib.rs", "crate", "crate")];
    let mut seen = BTreeSet::new();
    while let Some(next) = open.pop() {
        if !seen.insert(show(&next)) {
            continue;
        }
        let found = edges(&indexed, &next).await.neighbors;
        for groups in [&found.parents, &found.siblings, &found.children] {
            open.extend(calls(groups));
        }
    }
    // Every item of the package, each under one address.
    assert_eq!(seen.len(), 17, "{seen:#?}");
}

#[tokio::test]
async fn a_module_is_named_by_its_own_path() {
    let indexed = indexed().await;
    for (file, path) in [
        ("lamps.rs", "crate::lamps"),
        ("lib.rs", "crate::inner"),
        ("lib.rs", "crate::inner::inner"),
    ] {
        let name = path.rsplit("::").next().expect("a name");
        let found = edges(&indexed, &item("module", file, path, name)).await;
        assert_eq!(found.node_info.canon_path.as_ref(), path);
    }
    let outer = edges(&indexed, &item("module", "lib.rs", "crate::inner", "inner")).await;
    assert_eq!(calls(&outer.neighbors.children).count(), 2);
}

#[tokio::test]
async fn a_module_in_its_own_file_is_among_the_edges() {
    let indexed = indexed().await;
    let found = edges(&indexed, &item("module", "lib.rs", "crate::lamps", "lamps")).await;
    let to_file = |edge: &&ploke_db::typed_rows::ResolvedEdgeData| {
        edge.relation_kind == "ResolvesToDefinition" && edge.file_path.ends_with("lamps.rs")
    };
    assert_eq!(found.edge_info.iter().filter(to_file).count(), 1);
}

/// `r#match` and `match` are one name. Before, the first was an error of the query, and the second was not found.
#[tokio::test]
async fn a_name_that_is_a_keyword_is_found_by_both_spellings() {
    const KEYWORDS: &str = r#"
pub fn r#match() {}
pub mod r#type {
    pub struct r#struct;
    impl r#struct { pub fn r#fn(&self) {} }
    pub struct Other;
    impl Other { pub fn r#fn(&self) {} }
}
"#;
    let indexed = Indexed::with_files(&[("lib.rs", KEYWORDS)]).await;
    for (kind, module, name) in [
        ("function", "crate", "r#match"),
        ("struct", "crate::r#type", "r#struct"),
        ("method", "crate::r#type::r#struct", "r#fn"),
        ("module", "crate::r#type", "r#type"),
    ] {
        let plain = |text: &str| text.replace("r#", "");
        let raw = edges(&indexed, &item(kind, "lib.rs", module, name)).await;
        let bare = edges(
            &indexed,
            &item(kind, "lib.rs", &plain(module), &plain(name)),
        )
        .await;
        assert_eq!(raw.node_info.id, bare.node_info.id, "{name}");
        assert_eq!(raw.neighbors, bare.neighbors, "{name}");
        assert_eq!(raw.neighbors.parents.len(), 1, "{name}");
    }
}
