//! Storing a parsed crate in the place of what the database has of it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use cozo::{DataValue, ScriptMutability, UuidWrapper};
use ploke_core::{CompilationUnitKey, file_hash::ParsedHash};
use ploke_transform::error::TransformError;
#[cfg(feature = "body_uses")]
use ploke_transform::transform::outdated_types;
use ploke_transform::transform::{
    CrateChange, CrateUpdate, compare_parsed_graph, compare_union_crate_and_structural_masks,
    has_neighbours, store_parsed_workspace, stored_inputs_hash,
};
use ploke_transform::transform::{Typed, store_typed_workspace};
use syn_parser::discovery::{CrateContext, discover_with_packages};
use syn_parser::parser::BuildFeatures;
use syn_parser::resolve::impls::RecordScan;
use syn_parser::resolve::module_tree::PathNormalize as _;
use syn_parser::{
    KnownPackages, ModelledDerive, ModuleTree, ParsedCodeGraph, ParsedFiles, ParsedWorkspace,
};
use uuid::Uuid;

use crate::Database;
use crate::database::{to_string, to_uuid};
use crate::error::DbError;
use crate::macro_calls::{outdated_users, uses_changed_file};
use crate::multi_embedding::db_ext::FILE_CONTENTS_RULES;

impl Database {
    /// For a package that has nothing to do with the stored ones. See [`Self::store_member`] for the others.
    pub fn store_crate(
        &self,
        graph: ParsedCodeGraph,
        trees: &[ModuleTree],
    ) -> Result<CrateChange, TransformError> {
        if let Some(context) = &graph.crate_context
            && has_neighbours(self, context)?
        {
            return Err(TransformError::HasNeighbours(context.name.clone()));
        }
        let update = compare_parsed_graph(self, graph, trees)?;
        self.write_update(update, |update| update.write(self))
    }

    /// Stores a crate and, for each compilation unit, which of its items are active in that unit.
    pub fn store_crate_with_units(
        &self,
        files: ParsedFiles,
        units: Option<Vec<CompilationUnitKey>>,
    ) -> Result<CrateChange, TransformError> {
        let update = compare_union_crate_and_structural_masks(self, files, units)?;
        self.write_update(update, |update| update.write(self))
    }

    /// If a member is refused, the workspace that is open can still be worked with: see [`store_parsed_workspace`].
    pub fn store_workspace(
        &self,
        workspace: ParsedWorkspace,
    ) -> Result<Vec<CrateChange>, TransformError> {
        store_parsed_workspace(self, workspace, |update| {
            self.write_update(update, |update| update.write_unlinked(self))
        })
    }

    /// The same for packages whose code was read before: `typed` is what was read of each, in the order of the crates, and
    /// their code is not read again. See `ploke_transform::transform::store_typed_workspace`.
    pub fn store_workspace_typed(
        &self,
        workspace: ParsedWorkspace,
        typed: Vec<Typed>,
    ) -> Result<Vec<CrateChange>, TransformError> {
        store_typed_workspace(self, workspace, typed, |update| {
            self.write_update(update, |update| update.write_unlinked(self))
        })
    }

    /// Whether the stored rows of a crate were made from its files as they are now, by this code, with the macros and the
    /// signatures that other packages have, with the features that they ask for, and with the record of the standard library
    /// that `known` has.
    pub fn is_crate_current(
        &self,
        context: &CrateContext,
        known: &KnownPackages,
    ) -> Result<bool, DbError> {
        let code = self.list_crate_context_rows()?.into_iter();
        let code = code.map(|one| PathBuf::from(one.root_path).normalize());
        self.is_current_in(context, &mut known.scan_records(code.collect()))
    }

    /// The same for one of several.
    pub(crate) fn is_current_in(
        &self,
        context: &CrateContext,
        scan: &mut RecordScan<'_>,
    ) -> Result<bool, DbError> {
        let Some((stored, files)) = self.crate_inputs(context.namespace)? else {
            return Ok(false);
        };
        let files = files.iter().map(PathBuf::as_path);
        if Some(stored) != stored_inputs_hash(scan.inputs_hash(context, files)) {
            return Ok(false);
        }
        let root = context.root_path.normalize();
        #[cfg(feature = "body_uses")]
        if outdated_types(self)
            .map_err(|error| DbError::QueryExecution(error.to_string()))?
            .contains_key(&context.namespace)
        {
            return Ok(false);
        }
        Ok(!outdated_users(self)?.contains(&root)
            && !uses_changed_file(self, context.namespace)?
            && self.features_in_build(context.namespace)? == scan.features_in_build(context)
            && !self.has_other_macros(context.namespace, scan)?)
    }

    /// The folders of the crates whose rows were made from other files than those that are there now: of their own, of the
    /// workspace around them, as its lock file, or of a package that is not stored. `except`: folders that are not asked about.
    ///
    /// Without those of which nothing can be said now, as a manifest is broken or the record of the standard library is not
    /// made yet: who reads one of them by itself gets told.
    pub(crate) fn crates_with_other_inputs(
        &self,
        known: &KnownPackages,
        except: impl Fn(&Path) -> bool,
    ) -> Result<Vec<PathBuf>, DbError> {
        let crates = self.list_crate_context_rows()?.into_iter();
        let roots = crates.map(|one| PathBuf::from(one.root_path).normalize());
        let roots: BTreeSet<_> = roots.collect();
        let asked = roots.iter().filter(|root| !except(root));
        let found = asked.filter_map(|root| discover_with_packages(root, known).ok());
        let found = found.flat_map(|found| found.crate_contexts.into_values());
        let found: Vec<_> = found.collect();
        let mut scan = known.scan_records(roots);
        let mut others = Vec::new();
        for context in found {
            let Some((stored, files)) = self.crate_inputs(context.namespace)? else {
                continue;
            };
            let files = files.iter().map(PathBuf::as_path);
            let now = stored_inputs_hash(scan.inputs_hash(&context, files));
            let is_other = now.is_some_and(|now| now != stored);
            if is_other || uses_changed_file(self, context.namespace)? {
                others.push(context.root_path.normalize());
            }
        }
        Ok(others)
    }

    /// The folders of the crates that were read while ploke knew what a derive of the workspace makes, and does not now, or the
    /// other way round. An edit in that macro changes this, and so does another version of a package that it needs, while all
    /// files of the crate stay the same: see [`ModelledDerive::SOURCES`](syn_parser::ModelledDerive::SOURCES).
    pub fn crates_with_other_macros(&self, known: &KnownPackages) -> Result<Vec<PathBuf>, DbError> {
        self.other_macros(None, &known.scan_records(BTreeSet::new()))
    }

    fn has_other_macros(&self, namespace: Uuid, scan: &RecordScan<'_>) -> Result<bool, DbError> {
        Ok(!self.other_macros(Some(namespace), scan)?.is_empty())
    }

    /// `only`: the crate that is asked about.
    fn other_macros(
        &self,
        only: Option<Uuid>,
        scan: &RecordScan<'_>,
    ) -> Result<Vec<PathBuf>, DbError> {
        let own = ModelledDerive::SOURCES.iter();
        let own = own.map(|own| DataValue::List(vec![own.package.into(), own.name.into()]));
        let only = only.into_iter();
        let only = only.map(|id| DataValue::List(vec![DataValue::Uuid(UuidWrapper(id))]));
        let crates = match only.len() {
            0 => "wanted[namespace] := *crate_context{ namespace @ 'NOW' }, $only == []",
            _ => "wanted[namespace] <- $only",
        };
        let params = BTreeMap::from([
            ("own".to_string(), DataValue::List(own.collect())),
            ("only".to_string(), DataValue::List(only.collect())),
        ]);
        let run = |script: &str, params| {
            let found = self.run_script(script, params, ScriptMutability::Immutable);
            found.map(|found| found.rows).map_err(DbError::from)
        };
        let uses = r#"
own[package, name] <- $own
use[id, package, is_known] := is_known = true, own[package, _], *macro_call{ id, macro_package: package, place: 'Derive', outcome @ 'NOW' },
    outcome != 'Gap'
use[id, package, is_known] := is_known = false, own[package, name],
    *macro_gap{ call_id: id, cause: 'Procedural', package, detail: name @ 'NOW' }
"#;
        // Most workspaces have none, and the lists are long.
        let some = format!("{uses}?[id] := use[id, _, _], $only == $only :limit 1");
        let some = run(&some, params.clone())?;
        if some.is_empty() {
            return Ok(Vec::new());
        }
        let script = format!(
            "{uses}{crates}
of[id, namespace] := wanted[namespace], *crate_ids{{ namespace, relation: 'macro_call', ids }}, id in ids
?[root, name, version, package, is_known] := use[id, package, is_known], of[id, namespace],
    *crate_context{{ namespace, root_path: root, name, version @ 'NOW' }}"
        );
        let mut uses = BTreeMap::<_, Vec<_>>::new();
        for row in run(&script, params)? {
            let [root, name, version, package] = [0, 1, 2, 3].map(|at| to_string(&row[at]));
            let user = (PathBuf::from(root?), name?, version?);
            let is_known = row[4].get_bool() == Some(true);
            uses.entry(user).or_default().push((package?, is_known));
        }
        let users = uses.keys();
        let users = users.map(|(root, name, version)| (&**root, &**name, &**version));
        let now = scan.own_macros_of(users);
        let others = uses.iter().zip(now).filter(|((_, uses), now)| {
            uses.iter()
                .any(|(package, is_known)| now.contains(&**package) != *is_known)
        });
        Ok(others
            .map(|(((root, ..), _), _)| root.normalize())
            .collect())
    }

    /// The folders of the crates that were read with other features than the build around them has now. The manifest of
    /// another package can change that while all files of the crate stay the same.
    pub fn crates_with_other_features(
        &self,
        known: &KnownPackages,
    ) -> Result<Vec<PathBuf>, DbError> {
        let rows = |script: &str| {
            let found = self.run_script(script, BTreeMap::new(), ScriptMutability::Immutable);
            found.map(|found| found.rows).map_err(DbError::from)
        };
        let mut read_with = BTreeMap::<Uuid, [BTreeSet<String>; 2]>::new();
        let script = "?[owner_id, name, is_on, in_tests] := *crate_feature { owner_id, name, is_on, in_tests @ 'NOW' }";
        for row in rows(script)? {
            let of_crate = read_with.entry(to_uuid(&row[0])?).or_default();
            for (names, is_on) in of_crate.iter_mut().zip(&row[2..]) {
                if is_on.get_bool() == Some(true) {
                    names.insert(to_string(&row[1])?);
                }
            }
        }
        let script = "?[id, root_path, name, version] := *crate_context { id, root_path, name, version @ 'NOW' }";
        let mut crates = Vec::new();
        for row in rows(script)? {
            let [root, name, version] = [1, 2, 3].map(|at| to_string(&row[at]));
            crates.push((to_uuid(&row[0])?, PathBuf::from(root?), name?, version?));
        }
        let places = crates.iter();
        let places = places.map(|(_, root, name, version)| (&**root, &**name, &**version));
        let now = known.features_of_builds(places);
        let others = crates.iter().zip(now).filter(|((id, ..), now)| {
            let [normal, tests] = read_with.remove(id).unwrap_or_default();
            *now != Some(BuildFeatures { normal, tests })
        });
        Ok(others.map(|((_, root, ..), _)| root.normalize()).collect())
    }

    /// As stored, see `CrateContext::features_in_build`.
    fn features_in_build(
        &self,
        namespace: Uuid,
    ) -> Result<BTreeMap<String, Option<bool>>, DbError> {
        let params = BTreeMap::from([(
            "namespace".to_string(),
            DataValue::Uuid(UuidWrapper(namespace)),
        )]);
        let script =
            "?[name, in_build] := *crate_feature { owner_id: $namespace, name, in_build @ 'NOW' }";
        let found = self.run_script(script, params, ScriptMutability::Immutable);
        let rows = found.map_err(DbError::from)?.rows;
        let features = rows
            .iter()
            .map(|row| Ok((to_string(&row[0])?, row[1].get_bool())));
        features.collect()
    }

    /// The hash of what a stored crate was made from, and its files.
    fn crate_inputs(&self, namespace: Uuid) -> Result<Option<(ParsedHash, Vec<PathBuf>)>, DbError> {
        let params = BTreeMap::from([(
            "namespace".to_string(),
            DataValue::Uuid(UuidWrapper(namespace)),
        )]);
        let script = "?[inputs_hash, files] := *crate_context { id, inputs_hash, files @ 'NOW' }, id = $namespace";
        let found = self
            .run_script(script, params, ScriptMutability::Immutable)
            .map_err(DbError::from)?;
        let Some([hash, DataValue::List(files)]) = found.rows.first().map(Vec::as_slice) else {
            return Ok(None);
        };
        match hash {
            DataValue::Null => Ok(None),
            DataValue::Bytes(bytes) => {
                let hash = bytes.as_slice().try_into().map_err(|_| {
                    DbError::QueryExecution(format!("inputs_hash has {} bytes", bytes.len()))
                })?;
                let files = files.iter().filter_map(DataValue::get_str);
                Ok(Some((ParsedHash(hash), files.map(PathBuf::from).collect())))
            }
            other => Err(DbError::QueryExecution(format!(
                "inputs_hash is not bytes: {other:?}"
            ))),
        }
    }

    /// Writes the rows of a crate with `write` and, in the same transaction, the removal of the embeddings and keyword
    /// search rows that become outdated: those of removed items, of items with another text, and of every item in a changed file.
    pub(crate) fn write_update<T>(
        &self,
        mut update: CrateUpdate,
        write: impl FnOnce(CrateUpdate) -> Result<T, TransformError>,
    ) -> Result<T, TransformError> {
        // The database still has the old items here. New ones have no such rows.
        let mut outdated = self.items_in_files(update.change.files.keys().copied().collect())?;
        outdated.extend(&update.change.removed);
        outdated.extend(&update.change.items);
        update.also_write(self.retracted_search_rows(&outdated)?)?;
        let written = write(update)?;
        // After the write, so that an update that fails leaves the index as it was
        self.leave_index(&outdated)?;
        Ok(written)
    }

    /// The files' modules and the items in them, without the items of other files below them.
    fn items_in_files(&self, files: BTreeSet<Uuid>) -> Result<BTreeSet<Uuid>, DbError> {
        if files.is_empty() {
            return Ok(files);
        }
        let script = format!(
            r#"
wanted_file[file] <- $ids
{FILE_CONTENTS_RULES}
?[id] := in_file[id, file]
"#
        );
        self.run_script(
            &script,
            Self::ids_param(&files),
            ScriptMutability::Immutable,
        )
        .map_err(DbError::from)?
        .rows
        .iter()
        .map(|row| to_uuid(&row[0]))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use itertools::Itertools;
    use ploke_core::TrackingHash;
    use ploke_transform::transform::{CrateRows, rows_of_crate};
    use syn_parser::parser::graph::GraphAccess;
    use tempfile::TempDir;

    use super::*;
    use crate::database::ImmutQuery;
    use crate::multi_embedding::{
        db_ext::EmbeddingExt, hnsw_ext::HnswExt, schema::EmbeddingSetExt,
    };

    const MANIFEST: &str = "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    const LIB: &str = "pub mod other;\npub fn kept(a: u8) -> Option<u8> { None }\n";
    const OTHER: &str = "pub mod doomed;\npub struct Lamp;\nimpl Lamp { pub const WATT: u8 = 1; pub fn glow(&self) {} }\npub trait Shape { type Unit; }\npub fn lit() {}\n";

    fn package() -> TempDir {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir_all(dir.path().join("src/other")).expect("src");
        write(dir.path(), "Cargo.toml", MANIFEST);
        write(dir.path(), "src/lib.rs", LIB);
        write(dir.path(), "src/other.rs", OTHER);
        write(dir.path(), "src/other/doomed.rs", "pub fn doomed() {}\n");
        dir
    }

    fn write(root: &Path, file: &str, text: &str) {
        std::fs::write(root.join(file), text).expect("write file");
    }

    fn store(db: &Database, root: &Path) -> Result<CrateChange, TransformError> {
        let mut output = syn_parser::try_run_phases_and_merge(root).expect("the package parses");
        let trees = output.extract_module_trees();
        db.store_crate(output.extract_merged_graph().expect("a graph"), &trees)
    }

    fn ids_by_name(db: &Database) -> BTreeMap<String, Uuid> {
        let script = "?[name, id] := *function { id, name @ 'NOW' }\n\
                      ?[name, id] := *method { id, name @ 'NOW' }";
        let rows = db.raw_query(script).expect("items").rows;
        rows.iter()
            .map(|row| (row[0].get_str().unwrap().into(), to_uuid(&row[1]).unwrap()))
            .collect()
    }

    fn embedded(db: &Database) -> BTreeSet<Uuid> {
        let table = db.with_active_set(|set| set.rel_name.to_string()).unwrap();
        let script = format!("?[node_id] := *{table} {{ node_id @ 'NOW' }}");
        let rows = db.raw_query(&script).expect("embeddings").rows;
        rows.iter().map(|row| to_uuid(&row[0]).unwrap()).collect()
    }

    fn namespace(db: &Database) -> Uuid {
        let found = db.list_crate_context_rows().expect("crates");
        found.iter().exactly_one().expect("one crate").namespace
    }

    fn stored_rows(db: &Database, namespace: Uuid) -> Vec<CrateRows> {
        let rows = rows_of_crate(db, namespace).expect("rows");
        rows.into_iter()
            .filter(|table| !table.rows.is_empty())
            .collect()
    }

    #[test]
    fn embeddings_of_changed_and_removed_files_are_dropped() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        db.setup_multi_embedding().expect("embedding tables");
        store(&db, package.path()).expect("stored");
        let ids = ids_by_name(&db);
        assert_eq!(ids.keys().join(" "), "doomed glow kept lit");
        let dims = db.with_active_set(|set| set.dims() as usize).unwrap();
        let vectors = ids.values().map(|id| (*id, vec![0.5; dims])).collect();
        db.update_embeddings_batch(vectors).expect("embedded");

        write(package.path(), "src/other.rs", &OTHER.replace("lit", "dim"));
        store(&db, package.path()).expect("stored again");
        assert_eq!(embedded(&db), [ids["doomed"], ids["kept"]].into());

        write(package.path(), "src/other.rs", "");
        std::fs::remove_file(package.path().join("src/other/doomed.rs")).expect("removed");
        store(&db, package.path()).expect("stored again");
        assert_eq!(embedded(&db), [ids["kept"]].into());
    }

    /// Discovery lists the `.rs` files of the usual folders. The parse finds the others.
    #[test]
    fn a_change_in_a_file_that_only_the_parse_finds_is_noticed() {
        let package = package();
        let root = package.path().to_path_buf();
        std::fs::create_dir_all(root.join("elsewhere/linked")).expect("a folder");
        write(
            &root,
            "src/lib.rs",
            "#[path = \"../elsewhere/part.rs\"] mod part;\nmod linked;\ninclude!(\"items.in\");\n",
        );
        let files = [
            "elsewhere/part.rs",
            "elsewhere/linked/mod.rs",
            "src/items.in",
        ];
        for file in files {
            write(&root, file, "");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("elsewhere/linked"), root.join("src/linked"))
            .expect("a link");
        let db = Database::init_with_schema().expect("database");
        let is_current = || {
            let found = syn_parser::discovery::run_discovery_phase(None, &[root.clone()]);
            let found = found.expect("discovery");
            db.is_crate_current(&found.crate_contexts[&root], &KnownPackages::default())
                .expect("an answer")
        };
        assert!(!is_current());
        for (index, file) in files.iter().enumerate() {
            store(&db, &root).expect("stored");
            assert!(is_current(), "{file}");
            write(&root, file, &format!("pub fn new_{index}() {{}}\n"));
            assert!(!is_current(), "{file}");
        }
        store(&db, &root).expect("stored");
        assert_eq!(ids_by_name(&db).keys().join(" "), "new_0 new_1 new_2");
        assert!(is_current());
        std::fs::remove_file(root.join("src/items.in")).expect("removed");
        assert!(!is_current());
    }

    /// A macro in one file can change what it makes in another, whose text stays the same.
    #[test]
    fn an_item_that_changed_in_an_unchanged_file_loses_its_embedding() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        db.setup_multi_embedding().expect("embedding tables");
        store(&db, package.path()).expect("stored");
        let ids = ids_by_name(&db);
        let dims = db.with_active_set(|set| set.dims() as usize).unwrap();
        let set = db.with_active_set(|set| set.clone()).unwrap();
        db.create_embedding_index(&set).expect("an index");
        let vectors = ids.values().map(|id| (*id, vec![0.5; dims])).collect();
        db.update_embeddings_batch(vectors).expect("embedded");

        let mut output = syn_parser::try_run_phases_and_merge(package.path()).expect("parsed");
        let trees = output.extract_module_trees();
        let mut graph = output.extract_merged_graph().expect("a graph");
        let mut functions = graph.functions_mut().iter_mut();
        let lit = functions
            .find(|node| node.name == "lit")
            .expect("the function");
        lit.tracking_hash = Some(TrackingHash(Uuid::from_u128(1)));
        let change = db.store_crate(graph, &trees).expect("stored again");

        assert!(change.files.is_empty(), "{:?}", change.files);
        assert_eq!(
            embedded(&db),
            [ids["doomed"], ids["glow"], ids["kept"]].into()
        );
        let [indexed, current] = indexed_and_current(&db);
        assert_eq!((indexed.len(), &indexed), (3, &current));
    }

    /// Each row of the table of embeddings: the item, and when it was written or retracted.
    fn vector_history(db: &Database) -> BTreeSet<Vec<DataValue>> {
        let table = db.with_active_set(|set| set.rel_name.to_string()).unwrap();
        let script = format!("?[node_id, at, vector] := *{table} {{ node_id, at, vector }}");
        let rows = db.raw_query(&script).expect("embeddings").rows;
        rows.into_iter().collect()
    }

    /// The items with their vectors in the vector index, and the current ones in the table of embeddings.
    fn indexed_and_current(db: &Database) -> [BTreeSet<Vec<DataValue>>; 2] {
        let table = db.with_active_set(|set| set.rel_name.to_string()).unwrap();
        let indexed = format!(
            "?[id, vector] := *{table}_distinct:hnsw_idx {{ layer: 0, fr_vector_id: at }},
                *{table}_distinct {{ vector_id: at, vector }},
                *{table}_distinct_items {{ vector_id: at, node_id: id }}"
        );
        let current = format!("?[id, vector] := *{table} {{ node_id: id, vector @ 'NOW' }}");
        [indexed, current].map(|script| {
            let rows = db.raw_query(&script).expect("vectors").rows;
            rows.into_iter().collect()
        })
    }

    #[test]
    fn the_vector_index_holds_current_vectors_only() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        db.setup_multi_embedding().expect("embedding tables");
        store(&db, package.path()).expect("stored");
        let set = db.with_active_set(|set| set.clone()).unwrap();
        db.create_embedding_index(&set).expect("an index");
        let embed = |value: f32| {
            let missing = ids_by_name(&db).into_values().collect::<BTreeSet<_>>();
            let missing = missing.difference(&embedded(&db)).copied().collect_vec();
            let vector = vec![value; set.dims() as usize];
            let vectors = missing.into_iter().map(|id| (id, vector.clone()));
            db.update_embeddings_batch(vectors.collect())
                .expect("embedded");
        };
        embed(0.5);

        let mut history = vector_history(&db);
        assert_eq!(history.len(), 4);
        // Each edit embeds `glow` again, and `lit` or the item in its place
        for (edit, name) in ["dim", "lit", "dark"].into_iter().enumerate() {
            write(package.path(), "src/other.rs", &OTHER.replace("lit", name));
            store(&db, package.path()).expect("stored again");
            let [indexed, current] = indexed_and_current(&db);
            assert_eq!(current.len(), 2);
            assert_eq!(indexed, current);

            embed(0.6 + edit as f32);
            let [indexed, current] = indexed_and_current(&db);
            assert_eq!(current.len(), 4);
            assert_eq!(indexed, current);

            let now = vector_history(&db);
            assert!(now.is_superset(&history), "history is kept");
            // Two retracted, two embedded
            assert_eq!(now.len(), history.len() + 4);
            history = now;
        }

        // As after loading a saved workspace, which has the history but no index
        let drop_index = format!("::hnsw drop {}", set.hnsw_rel_name());
        db.raw_query_mut(&drop_index).expect("dropped");
        db.create_embedding_index(&set).expect("an index");
        let [indexed, current] = indexed_and_current(&db);
        assert_eq!(current.len(), 4);
        assert_eq!(indexed, current);
        assert_eq!(vector_history(&db), history);
    }

    /// The edges between two items, by kind, source and target.
    fn stored_edges(db: &Database) -> BTreeSet<(String, Uuid, Uuid)> {
        let script = "?[kind, source, target] := *syntax_edge { relation_kind: kind, source_id: source, target_id: target @ 'NOW' }";
        let rows = db.raw_query(script).expect("edges").rows;
        let edge = |row: &Vec<DataValue>| {
            let (source, target) = (to_uuid(&row[1]), to_uuid(&row[2]));
            (
                row[0].get_str().unwrap().into(),
                source.unwrap(),
                target.unwrap(),
            )
        };
        rows.iter().map(edge).collect()
    }

    #[test]
    fn the_links_of_the_module_tree_are_stored() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        let mounted = "#[path = \"other/doomed.rs\"]\nmod mounted;\nuse mounted::doomed as gone;\n";
        write(package.path(), "src/other.rs", "pub struct Lamp;\n");
        for (lib, modules, links) in [
            (format!("{LIB}{mounted}pub use other::Lamp;\n"), 2, 2),
            (format!("{LIB}use other::*;\n"), 1, 1),
        ] {
            write(package.path(), "src/lib.rs", &lib);
            let mut output = syn_parser::try_run_phases_and_merge(package.path()).expect("parsed");
            let trees = output.extract_module_trees();
            let expected: BTreeSet<_> = trees[0]
                .tree_relations()
                .iter()
                .map(|relation| {
                    let (source, target) = (relation.rel().source(), relation.rel().target());
                    let kind = relation.rel().kind_str().to_string();
                    (kind, source.uuid(), target.uuid())
                })
                .collect();
            let graph = output.extract_merged_graph().expect("a graph");
            db.store_crate(graph, &trees).expect("stored");

            assert_eq!(stored_edges(&db), expected);
            let count = |kind: &str| expected.iter().filter(|edge| edge.0 == kind).count();
            assert_eq!(count("ResolvesToDefinition") + count("CustomPath"), modules);
            assert_eq!(count("ImportedBy"), links);
        }
    }

    #[test]
    fn the_same_crate_from_another_folder_is_refused() {
        let (first, second) = (package(), package());
        let db = Database::init_with_schema().expect("database");
        store(&db, first.path()).expect("stored");
        let before = stored_rows(&db, namespace(&db));

        let error = store(&db, second.path()).expect_err("already stored from the first folder");
        assert!(
            matches!(&error, TransformError::CrateInTwoPlaces { stored, parsed, .. }
                if stored == first.path() && parsed == second.path()),
            "{error}"
        );
        assert_eq!(stored_rows(&db, namespace(&db)), before);
    }

    #[test]
    fn a_renamed_package_takes_the_place_of_the_old_one() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        store(&db, package.path()).expect("stored");
        let old = namespace(&db);

        let manifest = MANIFEST.replace("lamp", "lantern");
        write(package.path(), "Cargo.toml", &manifest);
        store(&db, package.path()).expect("stored under the new name");

        let fresh = Database::init_with_schema().expect("database");
        store(&fresh, package.path()).expect("stored");
        let new = namespace(&db);
        assert_ne!(new, old);
        assert_eq!(stored_rows(&db, old), []);
        assert_eq!(stored_rows(&db, new), stored_rows(&fresh, new));
    }

    #[test]
    fn a_moved_package_takes_the_place_of_the_old_one() {
        let (old, new) = (package(), package());
        let db = Database::init_with_schema().expect("database");
        store(&db, old.path()).expect("stored");
        old.close().expect("removed");
        store(&db, new.path()).expect("the first folder has no package any more");

        let fresh = Database::init_with_schema().expect("database");
        store(&fresh, new.path()).expect("stored");
        let namespace = namespace(&db);
        assert_eq!(stored_rows(&db, namespace), stored_rows(&fresh, namespace));
    }

    #[test]
    fn embeddings_are_dropped_even_if_a_later_member_is_refused() {
        let workspace = tempfile::tempdir().expect("temporary folder");
        let root = workspace.path();
        // Members are stored in the order of their names.
        let members = "[workspace]\nmembers = [\"lamp\", \"vase\"]\n";
        write(root, "Cargo.toml", members);
        for (name, text) in [("lamp", "pub fn bright() {}\n"), ("vase", "")] {
            std::fs::create_dir_all(root.join(name).join("src")).expect("folders");
            let manifest = MANIFEST.replace("lamp", name);
            write(root, &format!("{name}/Cargo.toml"), &manifest);
            write(root, &format!("{name}/src/lib.rs"), text);
        }
        let vase = package();
        write(vase.path(), "Cargo.toml", &MANIFEST.replace("lamp", "vase"));

        let db = Database::init_with_schema().expect("database");
        db.setup_multi_embedding().expect("embedding tables");
        store(&db, &root.join("lamp")).expect("stored");
        let bright = ids_by_name(&db)["bright"];
        let dims = db.with_active_set(|set| set.dims() as usize).unwrap();
        db.update_embeddings_batch(vec![(bright, vec![0.5; dims])])
            .expect("embedded");
        store(&db, vase.path()).expect("stored");

        write(root, "lamp/src/lib.rs", "pub fn bright() { loop {} }\n");
        let parsed = syn_parser::parse_workspace(root, None).expect("the workspace parses");
        let error = db.store_workspace(parsed).expect_err("a second `vase`");
        assert!(
            matches!(error, TransformError::CrateInTwoPlaces { .. }),
            "{error}"
        );
        assert_eq!(ids_by_name(&db)["bright"], bright);
        assert_eq!(embedded(&db), [].into());
    }

    /// The row of a workspace whose crates are not there, or a crate that no row lists, would stop every later save.
    #[test]
    fn new_members_go_if_a_later_one_is_refused() {
        let open = package();
        let db = Database::init_with_schema().expect("database");
        store(&db, open.path()).expect("stored");
        let now = || {
            let mut rows = BTreeMap::new();
            for table in db.relations_vec().expect("tables") {
                let columns = db
                    .raw_query(&format!("::columns {table}"))
                    .expect("columns");
                let names = columns.rows.iter().filter_map(|row| row[0].get_str());
                let is_timed = names.clone().any(|name| name == "at");
                let names = names.filter(|name| *name != "at").join(", ");
                let when = if is_timed { " @ 'NOW'" } else { "" };
                let script = format!("?[{names}] := *{table} {{ {names}{when} }}");
                rows.insert(
                    table,
                    format!("{:?}", db.raw_query(&script).expect("rows").rows),
                );
            }
            rows
        };
        let before = now();

        let workspace = tempfile::tempdir().expect("temporary folder");
        let root = workspace.path();
        write(
            root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"desk\", \"lamp\"]\n",
        );
        for name in ["desk", "lamp"] {
            std::fs::create_dir_all(root.join(name).join("src")).expect("folders");
            let manifest = MANIFEST.replace("lamp", name);
            write(root, &format!("{name}/Cargo.toml"), &manifest);
            write(root, &format!("{name}/src/lib.rs"), "pub fn made() {}\n");
        }
        let parsed = syn_parser::parse_workspace(root, None).expect("the workspace parses");
        let error = db.store_workspace(parsed).expect_err("a second `lamp`");
        assert!(
            matches!(error, TransformError::CrateInTwoPlaces { .. }),
            "{error}"
        );
        assert_eq!(now(), before);
    }

    /// They would have the same IDs, so one would take the place of the other.
    #[test]
    fn two_members_with_one_name_are_refused() {
        let workspace = tempfile::tempdir().expect("temporary folder");
        let root = workspace.path();
        let members = "[workspace]\nmembers = [\"desk\", \"shelf\"]\n";
        write(root, "Cargo.toml", members);
        for folder in ["desk", "shelf"] {
            std::fs::create_dir_all(root.join(folder).join("src")).expect("folders");
            write(root, &format!("{folder}/Cargo.toml"), MANIFEST);
            write(root, &format!("{folder}/src/lib.rs"), "");
        }
        let db = Database::init_with_schema().expect("database");
        let parsed = syn_parser::parse_workspace(root, None).expect("the workspace parses");
        let error = db.store_workspace(parsed).expect_err("two times `lamp`");
        assert!(
            matches!(&error, TransformError::CrateInTwoPlaces { stored, parsed, .. }
                if stored.ends_with("desk") && parsed.ends_with("shelf")),
            "{error}"
        );
        assert_eq!(db.list_crate_context_rows().expect("crates"), []);
    }

    #[test]
    fn a_member_stored_alone_equals_one_stored_with_its_workspace() {
        let workspace = tempfile::tempdir().expect("temporary folder");
        let root = workspace.path();
        write(
            root,
            "Cargo.toml",
            "[workspace]\nmembers = [\"lamp\", \"desk\"]\n",
        );
        for (name, text) in [("lamp", LIB), ("desk", "pub fn desk() {}\n")] {
            std::fs::create_dir_all(root.join(name).join("src/other")).expect("folders");
            write(
                root,
                &format!("{name}/Cargo.toml"),
                &MANIFEST.replace("lamp", name),
            );
            write(root, &format!("{name}/src/lib.rs"), text);
        }
        write(root, "lamp/src/other.rs", OTHER);
        write(root, "lamp/src/other/doomed.rs", "pub fn doomed() {}\n");
        let index = |db: &Database| {
            let parsed = syn_parser::parse_workspace(root, None).expect("the workspace parses");
            db.store_workspace(parsed).expect("stored");
        };
        let db = Database::init_with_schema().expect("database");
        index(&db);

        write(root, "lamp/src/other.rs", &OTHER.replace("glow", "shine"));
        store(&db, &root.join("lamp")).expect("stored alone");

        let fresh = Database::init_with_schema().expect("database");
        index(&fresh);
        let crates = fresh.list_crate_context_rows().expect("crates");
        assert_eq!(crates.len(), 2);
        for found in crates {
            assert_eq!(
                stored_rows(&db, found.namespace),
                stored_rows(&fresh, found.namespace),
                "rows of `{}`",
                found.name
            );
        }
    }

    /// The tables that `crate_ids` lists for each ID of the crate.
    fn listed(db: &Database, namespace: Uuid) -> BTreeSet<(Uuid, String)> {
        let rows =
            db.raw_query("?[namespace, relation, ids] := *crate_ids { namespace, relation, ids }");
        let rows = rows.expect("lists").rows.into_iter();
        rows.filter(|row| to_uuid(&row[0]).unwrap() == namespace)
            .flat_map(|row| {
                let table = row[1].get_str().unwrap().to_string();
                let ids = row[2].get_slice().expect("a list").to_vec();
                ids.into_iter()
                    .map(move |id| (to_uuid(&id).unwrap(), table.clone()))
            })
            .collect()
    }

    /// Where the IDs really have rows, read from every table. Only one crate may be stored.
    fn found_in_tables(db: &Database) -> BTreeSet<(Uuid, String)> {
        let namespace = namespace(db);
        let tables = rows_of_crate(db, namespace).expect("tables");
        let mut found = BTreeSet::new();
        for table in tables.iter().filter(|table| table.table != "crate_ids") {
            let (key, name) = (&table.keys[0], &table.table);
            let ids = db.raw_query(&format!("?[{key}] := *{name} {{ {key} @ 'NOW' }}"));
            let ids = ids.expect("IDs").rows;
            found.extend(
                ids.iter()
                    .map(|row| (to_uuid(&row[0]).unwrap(), name.clone())),
            );
        }
        found
    }

    /// The row of `build_script`: state, whether there is a problem, conditions set, conditions left open.
    fn script_row(db: &Database) -> (String, bool, Vec<String>, Vec<String>) {
        let script = "?[state, problem, settings, undecided] :=
            *build_script { state, problem, settings, undecided @ 'NOW' }";
        let rows = db.raw_query(script).expect("rows").rows;
        let row = rows.iter().exactly_one().expect("one row");
        let list = |value: &DataValue| {
            let names = value.get_slice().expect("a list").iter();
            names.map(|name| name.get_str().unwrap().into()).collect()
        };
        let state = row[0].get_str().unwrap().into();
        (
            state,
            row[1] != DataValue::Null,
            list(&row[2]),
            list(&row[3]),
        )
    }

    #[test]
    fn what_is_known_about_a_build_script_is_stored() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        store(&db, package.path()).expect("stored");
        let rows = db.raw_query("?[id] := *build_script { id @ 'NOW' }");
        assert_eq!(rows.expect("rows").rows.len(), 0, "no build script");

        let lib = format!("{LIB}#[cfg(probed)]\npub fn found() {{}}\n");
        write(package.path(), "src/lib.rs", &lib);
        let script = "fn main() { println!(\"cargo:rustc-cfg=probed\"); }";
        write(package.path(), "build.rs", script);
        let change = store(&db, package.path()).expect("stored");
        let problem = change.build_script_problem.expect("a problem");
        assert!(problem.contains("`probed`"), "{problem}");
        assert!(problem.contains("cargo check"), "{problem}");
        let open = vec!["probed".to_string()];
        let expected = ("NotSaved".to_string(), true, vec![], open.clone());
        assert_eq!(script_row(&db), expected);
        assert!(!ids_by_name(&db).contains_key("found"));

        let done = std::process::Command::new("cargo")
            .args(["check", "--offline"])
            .current_dir(package.path())
            .env_remove("RUSTFLAGS")
            .output()
            .expect("cargo runs");
        assert!(done.status.success(), "{done:?}");
        let change = store(&db, package.path()).expect("stored");
        assert_eq!(change.build_script_problem, None);
        let expected = ("Read".to_string(), false, open, vec![]);
        assert_eq!(script_row(&db), expected);
        assert!(ids_by_name(&db).contains_key("found"));

        std::fs::remove_file(package.path().join("build.rs")).expect("removed");
        store(&db, package.path()).expect("stored");
        let namespace = namespace(&db);
        let fresh = Database::init_with_schema().expect("database");
        store(&fresh, package.path()).expect("stored");
        assert_eq!(stored_rows(&db, namespace), stored_rows(&fresh, namespace));
    }

    #[test]
    fn a_crate_lists_where_its_items_have_rows() {
        let package = package();
        let db = Database::init_with_schema().expect("database");
        let with_attribute = OTHER.replace("pub fn lit", "#[inline]\npub fn lit");
        for (step, source) in [
            ("stored", with_attribute.as_str()),
            ("an item leaves a table", OTHER),
            ("items are gone", "pub fn alone() {}\n"),
        ] {
            write(package.path(), "src/other.rs", source);
            store(&db, package.path()).expect(step);
            let namespace = namespace(&db);
            assert_eq!(listed(&db, namespace), found_in_tables(&db), "{step}");
            let fresh = Database::init_with_schema().expect("database");
            store(&fresh, package.path()).expect(step);
            assert_eq!(
                stored_rows(&db, namespace),
                stored_rows(&fresh, namespace),
                "{step}"
            );
        }
        let again = store(&db, package.path()).expect("stored again");
        assert_eq!(again.rows, 0, "nothing changed");
        db.raw_query_mut("?[namespace, relation] := *crate_ids { namespace, relation } :rm crate_ids { namespace, relation }")
            .expect("lists removed");
        let error = store(&db, package.path()).expect_err("a stored crate without its list");
        assert!(
            error
                .to_string()
                .contains("`lamp` has no list of its items"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_crate_can_be_removed_and_imported_without_loss() {
        let package = package();
        // Only a package that a workspace lists can be exported.
        write(
            package.path(),
            "Cargo.toml",
            &format!("{MANIFEST}[workspace]\n"),
        );
        let db = Database::init_with_schema().expect("database");
        db.setup_multi_embedding().expect("embedding tables");
        let parsed = syn_parser::parse_workspace(package.path(), None);
        db.store_workspace(parsed.expect("the workspace parses"))
            .expect("stored");
        let namespace = namespace(&db);
        let before = stored_rows(&db, namespace);
        let tables = before
            .iter()
            .map(|table| table.table.as_str())
            .collect_vec();
        for table in [
            "crate_ids",
            "type_use",
            "method",
            "assoc_const",
            "assoc_type",
            "syntax_edge",
            "crate_context",
        ] {
            assert!(tables.contains(&table), "no rows in `{table}`: {tables:?}");
        }

        let export = db.export_namespace(namespace).expect("exported");
        db.remove_namespace(namespace).await.expect("removed");
        for table in &tables {
            let key = &before
                .iter()
                .find(|rows| rows.table == *table)
                .unwrap()
                .keys[0];
            let now = if *table == "crate_ids" { "" } else { "@ 'NOW'" };
            let left = db.raw_query(&format!("?[{key}] := *{table} {{ {key} {now} }}"));
            assert_eq!(left.expect("rows").rows.len(), 0, "rows left in `{table}`");
        }

        db.import_namespace(&export).await.expect("imported");
        assert_eq!(stored_rows(&db, namespace), before);
    }
}
