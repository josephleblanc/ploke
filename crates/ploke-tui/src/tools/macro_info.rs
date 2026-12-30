//! What tools say of macros: where an item comes from, where a macro is used, and what is missing.
//!
//! The lists are cut short, since a model reads them. The counts never are.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ploke_core::{IncludedPlace, ItemText};
use ploke_db::macro_calls::{
    CallSite, ContainerName, Gap, GapCount, GapCounts, GapsInside, ItemGaps, MacroUse, MadeBy,
    MadeChanges, MadeItems, OpenAttribute, Place, TextOrigin, UsedMacro, call_gaps, gap_counts,
    gaps_at, gaps_in, gaps_in_items, made_by, made_containers, uses_of,
};
use ploke_db::neighbors::ItemAddress;
use ploke_error::{DomainError, Error, InternalError};
use ploke_io::IoManagerHandle;
use serde::{Deserialize, Serialize};
use syn_parser::parser::nodes::AttributeState;
use uuid::Uuid;

use super::get_code_edges::{NeighborGroup, group};
use crate::app_state::AppState;
use crate::rag::utils::NodeKind;

/// How many names of items one list has.
const NAMES: usize = 40;
/// How many files or reasons one list has, and how many calls for each.
const GROUPS: usize = 10;
const CALLS: usize = 5;
/// How much is shown of a piece of text, in characters.
const LENGTH: usize = 120;
/// The same for a reason. At its end it can say what to do.
const REASON: usize = 600;

/// What there is to say about the macros around one item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<MadeByInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<UsedByInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<MissingInfo>,
    /// Attribute macros on the impl, trait or modules around the item. The item is shown as it is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub may_change_it: Option<MissingInfo>,
    /// Attributes on the item or around it that can change it and are no macros of a package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_attributes: Vec<String>,
}

/// The macro call that an item came through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeByInfo {
    /// `lamps! src/lib.rs:13`
    pub call: String,
    /// Which text has to be edited to change the item.
    pub edit: String,
    /// The parts of the item that are written in the call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from_call: Vec<String>,
    /// The arguments to look up the macro.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<NeighborGroup>,
    pub also_made: ItemList,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<MissingInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemList {
    pub count: usize,
    pub items: Vec<NeighborGroup>,
    /// How many of `count` are not in `items`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_shown: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// Where a macro is used. All of this can change with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsedByInfo {
    pub note: String,
    pub calls: usize,
    pub items_made: usize,
    pub files: Vec<UsesInFile>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub files_not_shown: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<MissingInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsesInFile {
    pub file_path: String,
    pub lines: Vec<usize>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lines_not_shown: usize,
    pub items_made: usize,
    pub item_names: Vec<String>,
}

/// Macro calls that are not expanded, so that the graph lacks what they make.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingInfo {
    pub calls: usize,
    pub reasons: Vec<Missing>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub reasons_not_shown: usize,
    /// How many derives, attributes and calls in types are not expanded at the items in a module, or at those that a
    /// call made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_items: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Missing {
    pub reason: String,
    /// `absent! src/lib.rs:7`
    pub calls: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub calls_not_shown: usize,
}

const USES_NOTE: &str = "Calls that stand in the place of an item, in all loaded packages. \
     Calls in the bodies of functions, in types and in expressions are not in the graph: search the text for those.";

/// The texts of the files with these calls. A file that changed since it was read has none.
struct Texts<'a> {
    root: &'a Path,
    files: BTreeMap<PathBuf, String>,
}

impl<'a> Texts<'a> {
    async fn read(
        io: &IoManagerHandle,
        root: &'a Path,
        sites: Vec<CallSite>,
    ) -> Result<Self, Error> {
        let wanted = sites.into_iter();
        let wanted: BTreeMap<_, _> = wanted.map(|site| (site.file_path.clone(), site)).collect();
        let mut files = BTreeMap::new();
        for (file, site) in wanted {
            let read = io.read_full_verified(file.clone(), site.file_hash, site.namespace);
            let read = read.await.map_err(|error| {
                Error::Internal(InternalError::CompilerError(format!(
                    "io channel error: {error}"
                )))
            })?;
            // The calls in it are named without a line
            if let Ok(text) = read {
                files.insert(file, text);
            }
        }
        Ok(Self { root, files })
    }

    fn relative(&self, file: &Path) -> String {
        file.strip_prefix(self.root)
            .unwrap_or(file)
            .display()
            .to_string()
    }

    fn text<'b>(&'b self, site: &'b CallSite) -> Option<&'b str> {
        if let Some(included) = &site.included {
            return Some(&included.text);
        }
        self.files.get(&site.file_path)?.get(site.bytes.clone())
    }

    fn line(&self, site: &CallSite) -> Option<usize> {
        if let Some(included) = &site.included {
            return Some(included.place.line);
        }
        self.line_of_call(site)
    }

    /// Of the call that is written in a file of the package.
    fn line_of_call(&self, site: &CallSite) -> Option<usize> {
        let before = self.files.get(&site.file_path)?.get(..site.bytes.start)?;
        Some(before.matches('\n').count() + 1)
    }

    /// `lamps! src/lib.rs:13` or `#[derive(Clone)] src/lib.rs:13`
    fn place(&self, site: &CallSite) -> String {
        let name = site.place.shown(&site.path);
        let file = self.relative(&site.file_path);
        match self.line_of_call(site) {
            Some(line) => format!("{name} {file}:{line}"),
            None => format!("{name} {file} (changed since it was indexed)"),
        }
    }

    fn gap_place(&self, gap: &Gap) -> String {
        if let Some(included) = &gap.site.included {
            let name = gap.place.shown(&gap.path);
            return format!("{name} {}", self.included(&included.place));
        }
        let place = self.place(&gap.site);
        match gap.path == gap.site.path {
            true => place,
            false => {
                let name = gap.place.shown(&gap.path);
                format!("{name} inside {place}")
            }
        }
    }

    /// `src/parts.rs:3`, and if an edit there is lost, why.
    fn included(&self, place: &IncludedPlace) -> String {
        let written = match place.is_built {
            true => " (written by build.rs)",
            false => "",
        };
        format!(
            "{}:{}{written}",
            self.relative(&place.file_path),
            place.line
        )
    }

    fn missing(&self, gaps: &[Gap]) -> Option<MissingInfo> {
        if gaps.is_empty() {
            return None;
        }
        let mut by_reason = BTreeMap::<String, Vec<&Gap>>::new();
        for gap in gaps {
            let reason = cut_at(REASON, &gap.cause.to_string());
            by_reason.entry(reason).or_default().push(gap);
        }
        let reasons_not_shown = by_reason.len().saturating_sub(GROUPS);
        let mut by_reason: Vec<_> = by_reason.into_iter().collect();
        by_reason.sort_by_key(|(_, gaps)| std::cmp::Reverse(gaps.len()));
        let shown = by_reason.into_iter().take(GROUPS);
        let shown = shown.map(|(reason, gaps)| Missing {
            reason,
            calls: gaps
                .iter()
                .take(CALLS)
                .map(|gap| self.gap_place(gap))
                .collect(),
            calls_not_shown: gaps.len().saturating_sub(CALLS),
        });
        Some(MissingInfo {
            calls: gaps.len(),
            reasons: shown.collect(),
            reasons_not_shown,
            on_items: None,
        })
    }
}

/// Adds what is not expanded at `items`. It is only counted: a list could have hundreds of lines, and hides no item.
fn with_items(
    missing: Option<MissingInfo>,
    items: &str,
    gaps: Option<ItemGaps>,
) -> Option<MissingInfo> {
    let Some(gaps) = gaps else {
        return missing;
    };
    let mut missing = missing.unwrap_or_default();
    missing.on_items = Some(on_items_line(items, &gaps));
    Some(missing)
}

/// `items`: whose macros they are, such as "The items in this module".
fn on_items_line(items: &str, gaps: &ItemGaps) -> String {
    let counts = [
        (gaps.derives, "derives"),
        (gaps.attributes, "attribute macros"),
        (gaps.types, "calls in the place of a type"),
    ];
    let counts = counts.iter().filter(|(count, _)| *count > 0);
    let counts: Vec<_> = counts
        .map(|(count, what)| format!("{what}: {count}"))
        .collect();
    format!(
        "{items} have macros that are not expanded ({}). Most frequent reason: {}. `code_item_edges` of an item has the details.",
        counts.join(", "),
        cut(&gaps.cause.to_string())
    )
}

fn cut(text: &str) -> String {
    cut_at(LENGTH, text)
}

fn cut_at(length: usize, text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(length) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

fn list(items: Vec<ItemAddress>, unnamed: usize, root: &Path) -> ItemList {
    let count = items.len() + unnamed;
    let shown = items.into_iter().take(NAMES).collect();
    ItemList {
        count,
        items: group(shown, root),
        not_shown: unnamed + (count - unnamed).saturating_sub(NAMES),
    }
}

impl MacroInfo {
    /// `None` if macros have nothing to do with the item.
    pub(super) async fn find(
        state: &AppState,
        kind: NodeKind,
        item: &ItemText,
        root: &Path,
    ) -> Result<Option<Self>, Error> {
        let made = made_by(&state.db, item.id())?;
        let uses = match kind {
            NodeKind::Macro => Some(uses_of(&state.db, item.id())?),
            _ => None,
        };
        let GapsInside {
            gaps,
            on_items,
            around,
            attributes,
        } = gaps_in(&state.db, item.id())?;
        let mut all = sites(&gaps);
        all.extend(sites(&around));
        for made in made.iter() {
            all.push(made.site.clone());
            all.extend(sites(&made.gaps));
        }
        for found in uses.iter().flatten() {
            all.push(found.site.clone());
            all.extend(sites(&found.gaps));
        }
        let texts = Texts::read(&state.io_handle, root, all).await?;
        let missing = with_items(texts.missing(&gaps), "The items in this module", on_items);
        let info = Self {
            made_by: made.map(|made| made_by_info(made, &texts)),
            used_by: uses.map(|uses| used_by_info(&uses, &texts)),
            missing,
            may_change_it: texts.missing(&around),
            open_attributes: attributes
                .iter()
                .map(|found| attribute_note(found, item.id()))
                .collect(),
        };
        Ok((info != Self::default()).then_some(info))
    }
}

fn attribute_note(attribute: &OpenAttribute, item: Uuid) -> String {
    let place = match attribute.on == item {
        true => "on the item",
        false => "on its impl or on what is around it",
    };
    let effect = match attribute.state {
        AttributeState::Unknown => {
            "nothing here has this name. A macro on the item or around it has to take it away"
        }
        _ => {
            "rustc can change the item for it or leave it out, as `#[test]` in a build without tests"
        }
    };
    format!("#[{}] {place}: {effect}", attribute.name)
}

fn sites(gaps: &[Gap]) -> Vec<CallSite> {
    gaps.iter().map(|gap| gap.site.clone()).collect()
}

fn made_by_info(made: MadeBy, texts: &Texts) -> MadeByInfo {
    let MadeBy {
        site,
        included,
        from,
        text,
        others: MadeItems { items, unnamed, .. },
        gaps,
        on_items,
    } = made;
    let name = &from.path;
    let definition = match (&from.definition, &from.package) {
        (Some(_), _) => format!("the definition of `{name}!`"),
        (None, Some(package)) => format!(
            "the definition of `{name}!` in the package {package}, which is not loaded and not to be edited"
        ),
        (None, None) => format!("the definition of `{name}!`"),
    };
    let mut from_call = Vec::new();
    let edit = match (text, &included) {
        _ if from.is_derive && site.place == Place::Derive => format!(
            "A derive made it from the type. Change the type, or write the impl instead of `derive({name})`."
        ),
        _ if from.is_derive && included.is_none() => format!(
            "`derive({name})` made it from a type that another call brings in. Look up the type to see what to edit."
        ),
        (_, Some(included)) => included_edit(&from, &included.place, &definition, texts),
        (TextOrigin::InCall, None) => {
            "The item stands word for word in the call. Edit it like any other.".to_string()
        }
        (TextOrigin::Pieces(pieces), None) => {
            let file = texts.files.get(&site.file_path);
            let words = pieces.iter().filter_map(|piece| file?.get(piece.clone()));
            for word in words.map(cut) {
                if !from_call.contains(&word) {
                    from_call.push(word);
                }
            }
            match pieces.is_empty() {
                true => {
                    format!("Nothing of it is in the call. All of its text is in {definition}.")
                }
                false => format!(
                    "`from_call` is in the call: to change that, edit the call. The rest is in {definition}."
                ),
            }
        }
    };
    from_call.truncate(GROUPS);
    MadeByInfo {
        call: texts.place(&site),
        edit,
        from_call,
        definition: from
            .definition
            .and_then(|found| group(vec![found], texts.root).pop()),
        also_made: list(items, unnamed, texts.root),
        missing: with_items(
            texts.missing(&gaps),
            "The items that this call made",
            ItemGaps::of(&on_items),
        ),
    }
}

/// What to edit for an item that stands in an included file, or that a call or a derive in one made.
fn included_edit(
    from: &UsedMacro,
    included: &IncludedPlace,
    definition: &str,
    texts: &Texts,
) -> String {
    let place = texts.included(included);
    let edit = match included.is_built {
        true => "An edit there is lost: edit `build.rs` or what that reads, and build again.",
        false => "Edit that file.",
    };
    let name = &from.path;
    match name.rsplit("::").next() {
        _ if from.is_derive => {
            format!("`derive({name})` made it from the type in {place}. {edit}")
        }
        Some("include") => format!("Its text is in {place}, which the call brings in. {edit}"),
        _ => format!("The call of `{name}!` is in {place}. {edit} The rest is in {definition}."),
    }
}

fn used_by_info(uses: &[MacroUse], texts: &Texts) -> UsedByInfo {
    let mut by_file = BTreeMap::<_, Vec<&MacroUse>>::new();
    for found in uses {
        let included = found.site.included.as_ref();
        by_file
            .entry(included.map_or(&found.site.file_path, |text| &text.place.file_path))
            .or_default()
            .push(found);
    }
    let mut names_left = NAMES;
    let mut files = Vec::new();
    for (file, uses) in by_file.iter().take(GROUPS) {
        let lines: BTreeSet<_> = uses
            .iter()
            .filter_map(|found| texts.line(&found.site))
            .collect();
        let made = || uses.iter().flat_map(|found| &found.made.items);
        let item_names: Vec<_> = made().take(names_left).map(short_name).collect();
        names_left -= item_names.len();
        files.push(UsesInFile {
            file_path: texts.relative(file),
            lines_not_shown: lines.len().saturating_sub(GROUPS),
            lines: lines.into_iter().take(GROUPS).collect(),
            items_made: uses.iter().map(|found| found.made.count()).sum(),
            item_names,
        });
    }
    let gaps = uses.iter().flat_map(|found| found.gaps.iter().cloned());
    let gaps: Vec<_> = gaps.collect();
    let on_items = uses.iter().flat_map(|found| found.on_items.iter().cloned());
    let on_items: Vec<_> = on_items.collect();
    UsedByInfo {
        note: USES_NOTE.to_string(),
        calls: uses.len(),
        items_made: uses.iter().map(|found| found.made.count()).sum(),
        files,
        files_not_shown: by_file.len().saturating_sub(GROUPS),
        missing: with_items(
            texts.missing(&gaps),
            "The items that these calls made",
            ItemGaps::of(&on_items),
        ),
    }
}

/// `Lamp::glow` for a method, `impl Shape for Lamp` for an impl, and else the name.
fn short_name(item: &ItemAddress) -> String {
    match (item.kind, item.module_path.last()) {
        ("impl", _) => format!("impl {}", item.name),
        ("method" | "assoc_const" | "assoc_type", Some(owner)) => {
            format!("{owner}::{}", item.name)
        }
        _ => item.name.clone(),
    }
}

/// Whether the text has this name as a whole word.
fn has_word(text: &str, word: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    text.split(|c| !is_part(c)).any(|found| found == word)
}

/// For an item that a lookup does not find: what is missing at that place, or nothing if all of it is known.
pub(super) async fn missing_note(
    state: &AppState,
    root: &Path,
    file: &Path,
    module_path: &[String],
    name: &str,
) -> Result<String, Error> {
    let gaps = gaps_at(&state.db, file, module_path)?;
    let texts = Texts::read(&state.io_handle, root, sites(&gaps)).await?;
    let has_name = |gap: &&Gap| {
        texts
            .text(&gap.site)
            .is_some_and(|text| has_word(text, name))
    };
    let (with_name, others): (Vec<_>, Vec<_>) = gaps.iter().partition(has_name);
    let Some(missing) = texts.missing(&gaps) else {
        return Ok(String::new());
    };
    let mut note = format!(
        " This does not prove that it does not exist: {} macro calls there are not expanded, and the graph lacks what they make.",
        missing.calls
    );
    if let [first, ..] = with_name[..] {
        note += &format!(
            " `{name}` stands in the call {}: {}.",
            texts.gap_place(first),
            cut(&first.cause.to_string())
        );
    }
    let others: Vec<_> = others.into_iter().cloned().collect();
    note += &reasons(texts.missing(&others));
    Ok(note)
}

fn reasons(missing: Option<MissingInfo>) -> String {
    let Some(missing) = missing else {
        return String::new();
    };
    let mut text = String::new();
    for Missing {
        reason,
        calls,
        calls_not_shown,
    } in missing.reasons
    {
        text += &format!(" {}", calls.join(", "));
        if calls_not_shown > 0 {
            text += &format!(" and {calls_not_shown} more");
        }
        text += &format!(": {reason}.");
    }
    if missing.reasons_not_shown > 0 {
        text += &format!(" And {} other reasons.", missing.reasons_not_shown);
    }
    text
}

/// For a search that finds nothing: which calls have words of the search and are not expanded.
pub(super) async fn search_note(
    state: &AppState,
    root: &Path,
    search: &str,
) -> Result<Option<String>, Error> {
    // A search for an item is not for the impl of a derive or for a type, so these are only counted
    let on_items = gap_counts(&state.db)?.on_items();
    let on_items = on_items.map(|gaps| on_items_line("The items in the loaded packages", &gaps));
    let gaps = call_gaps(&state.db)?;
    if gaps.is_empty() {
        return Ok(on_items);
    }
    let texts = Texts::read(&state.io_handle, root, sites(&gaps)).await?;
    let words = search.split(|c: char| !c.is_alphanumeric() && c != '_');
    let words: Vec<_> = words.filter(|word| word.len() > 2).collect();
    let found = gaps.iter().filter(|gap| {
        let text = texts.text(&gap.site);
        text.is_some_and(|text| words.iter().any(|word| has_word(text, word)))
    });
    let found: Vec<_> = found.cloned().collect();
    let mut note = format!(
        "The search does not cover what {} macro calls make, since they are not expanded.",
        gaps.len()
    );
    note += &match texts.missing(&found) {
        None => " None of them has a word of the search. `code_item_edges` of a module lists them."
            .to_string(),
        found => format!(" Words of the search are in:{}", reasons(found)),
    };
    if let Some(on_items) = on_items {
        note += &format!(" {on_items}");
    }
    Ok(Some(note))
}

/// For a search that finds something: the calls that are not expanded and are in a found item, or have a name of the
/// search. An ordinary word stands in too many calls to say something.
pub(super) async fn found_note(
    state: &AppState,
    root: &Path,
    search: &str,
    found: &BTreeSet<Uuid>,
) -> Result<Option<String>, Error> {
    let mut gaps = call_gaps(&state.db)?;
    let inside = gaps_in_items(&state.db, found)?;
    let on_items = inside.on_items;
    let on_items =
        on_items.map(|gaps| on_items_line("The found items or what is around them", &gaps));
    let inside: BTreeSet<_> = inside.gaps.iter().map(|gap| gap.call).collect();
    let texts = Texts::read(&state.io_handle, root, sites(&gaps)).await?;
    let words = search.split(|c: char| !c.is_alphanumeric() && c != '_');
    let words: Vec<_> = words.filter(|word| word.len() > 2).collect();
    let is_name = |word: &str| word.contains('_') || word.contains(char::is_uppercase);
    let names = words
        .iter()
        .filter(|word| is_name(word) || words.len() == 1);
    let names: Vec<_> = names.collect();
    gaps.retain(|gap| {
        let text = texts.text(&gap.site);
        inside.contains(&gap.call)
            || text.is_some_and(|text| names.iter().any(|name| has_word(text, name)))
    });
    let calls = texts.missing(&gaps).map(|missing| {
        format!(
            "More can exist: {} macro calls that bear on this search are not expanded.{}",
            gaps.len(),
            reasons(Some(missing))
        )
    });
    let notes: Vec<_> = calls.into_iter().chain(on_items).collect();
    Ok((!notes.is_empty()).then(|| notes.join(" ")))
}

/// Why the text of a file shows no such module, trait or impl, for the end of a sentence. It can stand in a macro call, or
/// come from one. `path`: the module that has it, or for a module its own.
pub(super) async fn why_no_container(
    state: &AppState,
    root: &Path,
    file: &Path,
    path: &[String],
    name: ContainerName<'_>,
) -> Result<String, Error> {
    let found = made_containers(&state.db, file, path, name)?;
    let shown = match name {
        ContainerName::Module => path.last().map_or("", String::as_str),
        ContainerName::Trait(name) | ContainerName::Impl(name) => name,
    };
    let Some(first) = found.first() else {
        let around = match name {
            ContainerName::Module => &path[..path.len() - 1],
            _ => path,
        };
        let missing = missing_note(state, root, file, around, shown).await?;
        return Ok(match missing.is_empty() {
            true => missing,
            false => format!(".{missing}"),
        });
    };
    let texts = Texts::read(&state.io_handle, root, vec![first.site.clone()]).await?;
    let place = texts.place(&first.site);
    let what = match first.is_in_call {
        true => format!(
            "it stands in the macro call {place}, where this tool inserts nothing. Edit that call"
        ),
        false => format!("no file has its text: {place} made it. Edit that call or the macro"),
    };
    let instead = match name {
        ContainerName::Impl(_) => ", or insert an impl block of your own into the file",
        _ => "",
    };
    Ok(format!(": {what}{instead}."))
}

/// What an edit did to the items that macros make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroEffects {
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<ItemList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<ItemList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<ItemList>,
    /// Calls that made items before, and why they do not now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_calls: Option<MissingInfo>,
}

impl MacroEffects {
    /// `None` if there is no difference.
    pub(crate) async fn show(
        io: &IoManagerHandle,
        changes: MadeChanges,
        root: &Path,
    ) -> Result<Option<Self>, Error> {
        if changes.is_empty() {
            return Ok(None);
        }
        let MadeChanges {
            gone,
            new,
            changed,
            broken,
        } = changes;
        let texts = Texts::read(io, root, sites(&broken)).await?;
        let shown = |items: Vec<_>| (!items.is_empty()).then(|| list(items, 0, root));
        let note = match (gone.is_empty(), broken.is_empty()) {
            (_, false) => {
                "The edit broke macro calls: `broken_calls` are not expanded any more, and what they made is `gone`."
            }
            (false, true) => "Macros no longer make the items in `gone`.",
            (true, true) => "The edit changed what macros make.",
        };
        Ok(Some(Self {
            note: note.to_string(),
            gone: shown(gone),
            changed: shown(changed),
            new: shown(new),
            broken_calls: texts.missing(&broken),
        }))
    }
}

/// For the user, after a change of files: the calls that made items before and do not now.
pub(crate) async fn broken_calls_note(
    io: &IoManagerHandle,
    changes: &MadeChanges,
    root: &Path,
) -> Result<Option<String>, Error> {
    let broken = &changes.broken;
    let texts = Texts::read(io, root, sites(broken)).await?;
    let missing = texts.missing(broken);
    Ok(missing.is_some().then(|| {
        format!(
            "{} macro calls no longer make their items, and {} items are gone:{}",
            broken.len(),
            changes.gone.len(),
            reasons(missing)
        )
    }))
}

/// Macros that are named for one reason, in what the user is told.
const NAMED_CALLS: usize = 3;

/// For the user, after indexing: how many calls are not expanded, the most frequent reasons, and of which macros.
/// Derives and attributes have parts of their own: they are so many that they would hide the calls.
pub(crate) fn gaps_note(counts: GapCounts) -> Option<String> {
    let GapCounts {
        calls,
        types,
        derives,
        attributes,
    } = counts;
    let parts = [
        (
            "macro calls are not expanded, so what they make cannot be found",
            calls,
        ),
        (
            "macro calls in the place of a type are not expanded, so these types are not known",
            types,
        ),
        (
            "derives are not expanded, so their impls are missing",
            derives,
        ),
        (
            "attribute macros are not expanded, so their items are known only as they are written",
            attributes,
        ),
    ];
    let parts = parts.into_iter().filter(|(_, counts)| !counts.is_empty());
    let parts: Vec<_> = parts
        .map(|(what, counts)| {
            let all: usize = counts.iter().map(|found| found.count).sum();
            format!("{all} {what}:\n{}", reasons_with_names(counts))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn reasons_with_names(counts: Vec<GapCount>) -> String {
    let mut reasons = BTreeMap::<String, (usize, BTreeSet<String>)>::new();
    for GapCount {
        cause,
        path,
        place,
        count,
    } in counts
    {
        let (all, names) = reasons.entry(cut(&cause.to_string())).or_default();
        *all += count;
        names.insert(place.shown(&path));
    }
    let mut reasons: Vec<_> = reasons.into_iter().collect();
    reasons.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    let shown = reasons.iter().take(CALLS);
    let shown: Vec<_> = shown
        .map(|(why, (count, names))| {
            let some: Vec<_> = names.iter().take(NAMED_CALLS).cloned().collect();
            let more = match names.len().saturating_sub(NAMED_CALLS) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            format!("{count}: {why} ({}{more})", some.join(", "))
        })
        .collect();
    let others = match reasons.len().saturating_sub(CALLS) {
        0 => String::new(),
        others => format!("\nAnd {others} other reasons."),
    };
    shown.join("\n") + others.as_str()
}

/// The folder that shown paths start from.
pub(crate) async fn shown_root(state: &AppState) -> Result<PathBuf, Error> {
    let context = state.with_system_read(|sys| sys.tool_path_context()).await;
    let root = context.map(|(root, _)| root);
    root.ok_or_else(|| {
        Error::Domain(DomainError::Ui {
            message: "No workspace is loaded.".to_string(),
        })
    })
}
