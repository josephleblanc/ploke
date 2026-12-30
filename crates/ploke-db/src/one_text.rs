//! Items that are one piece of text.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use cozo::{DataValue, ScriptMutability, UuidWrapper};
use ploke_core::ItemText;
use uuid::Uuid;

use crate::database::to_string;
use crate::helpers::HasItemId;
use crate::multi_embedding::db_ext::{COMPUTE_ONCE, outer_rules};
use crate::{Database, DbError};

/// A piece of text in a file, with each item that it is.
///
/// A file that several `mod` lines lead to is a module of its own for each line, as in rustc, so what is written once
/// can be several items. To read or edit the text, they are one. What it *means* is another question for each: its calls,
/// types, links and users can differ. So there is no ID for all of them here, and who asks for that has to go through
/// [`Self::items`].
#[derive(Debug, Clone)]
pub struct OneText {
    first: ItemText,
    others: Vec<ItemText>,
}

impl OneText {
    /// In the order of the first item of each.
    pub fn of_items(items: impl IntoIterator<Item = ItemText>) -> Vec<Self> {
        let all = group_by_text(items, |item| item).into_iter();
        all.map(|(first, others)| Self { first, others }).collect()
    }

    pub fn text(&self) -> &ItemText {
        &self.first
    }

    pub fn into_text(self) -> ItemText {
        self.first
    }

    /// Each in a module of its own.
    pub fn items(&self) -> impl Iterator<Item = &ItemText> {
        std::iter::once(&self.first).chain(&self.others)
    }
}

/// All its items have the same name, and the same impl or trait around them.
impl HasItemId for OneText {
    fn item_id(&self) -> Uuid {
        self.first.id()
    }
}

/// Where a text stands.
#[derive(PartialEq, Eq, Hash)]
struct TextPlace {
    file: PathBuf,
    bytes: (usize, usize),
    name: String,
    /// Of an item that no file has word for word, with how many of the same call come before it.
    made: Option<(String, usize)>,
}

/// Puts together what is the same text at the same place of a file. The first of each group comes first.
pub fn group_by_text<T>(
    items: impl IntoIterator<Item = T>,
    text_of: impl Fn(&T) -> &ItemText,
) -> Vec<(T, Vec<T>)> {
    let mut groups = Vec::<(T, Vec<T>)>::new();
    let mut places = HashMap::<TextPlace, usize>::new();
    // Two items that one call makes are two texts, also if they are equal.
    let mut of_call = HashMap::<_, usize>::new();
    for item in items {
        let place = match text_of(&item) {
            ItemText::InFile(item) => TextPlace {
                file: item.file_path.clone(),
                bytes: (item.start_byte, item.end_byte),
                name: item.name.clone(),
                made: None,
            },
            ItemText::Docs(item) => TextPlace {
                file: item.file_path.clone(),
                bytes: (item.start_byte.unwrap_or(0), 0),
                name: item.name.clone(),
                made: Some((item.text.clone(), 0)),
            },
            ItemText::Made(item) => {
                let key = (item.call.id, item.name.clone(), item.text.clone());
                let before = of_call.entry(key).or_default();
                *before += 1;
                TextPlace {
                    file: item.call.file_path.clone(),
                    bytes: (item.call.start_byte, item.call.end_byte),
                    name: item.name.clone(),
                    made: Some((item.text.clone(), *before)),
                }
            }
        };
        match places.get(&place) {
            Some(&group) => groups[group].1.push(item),
            None => {
                places.insert(place, groups.len());
                groups.push((item, Vec::new()));
            }
        }
    }
    groups
}

/// The root files of the targets that have this item, from the `mod` lines up. It tells items of [`OneText`] apart that have
/// the same path in their targets, such as `crate::common::help` in two programs of `tests/`.
pub fn target_roots(db: &Database, item: Uuid) -> Result<Vec<PathBuf>, DbError> {
    let script = [
        r#"
climbed[id] := id = $id
climbed[outer] := outer_of[_, outer]
climbed[line] := climbed[file], *file_mod{ owner_id: file, declared_by @ 'NOW' }, line in declared_by
"#,
        outer_rules!("outer_of", "climbed"),
        r#"
?[path] := climbed[file], *file_mod{ owner_id: file, file_path: path, declared_by @ 'NOW' }, declared_by == []
"#,
        COMPUTE_ONCE,
    ]
    .concat();
    let params = BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(item)))]);
    let rows = db
        .run_script(&script, params, ScriptMutability::Immutable)
        .map_err(|error| DbError::Cozo(error.to_string()))?
        .rows;
    let paths = rows.iter().map(|row| to_string(&row[0]).map(PathBuf::from));
    paths.collect()
}
