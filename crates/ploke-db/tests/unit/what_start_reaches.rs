//! What the code of `start` can reach, in the small packages of `tests/rustc_reach/cases.txt`.
//!
//! The door is code that names `std::process`. `ran.txt` there says which of the programs open it, by running them:
//! `cargo xtask compare-rustc --record-reach`. A case that is not solved is ignored, with what is wrong.

use std::collections::BTreeSet;
use std::path::Path;

use ploke_db::code_uses::{Unlinked, uses_of};
use ploke_db::{Database, to_uuid};
use syn_parser::parse_workspace;
use tempfile::TempDir;

use super::links_between_packages::{store, write};

const CASES: &str = include_str!("../../../../tests/rustc_reach/cases.txt");
const RAN: &str = include_str!("../../../../tests/rustc_reach/ran.txt");
const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                        [features]\noff = []\n[workspace]\n";

#[derive(Debug, PartialEq, Eq)]
enum Reached {
    Door,
    /// Not the door as far as is known, but these names can lead anywhere: exactly these, with their cause.
    Unsure(Vec<String>),
    Nothing,
}
use Reached::*;

fn files(case: &str) -> TempDir {
    let start = format!("\n== {case}\n");
    let (_, files) = CASES.split_once(&start).expect("a case with this name");
    let files = files.split("\n== ").next().expect("the files");
    let folder = tempfile::tempdir().expect("a folder");
    write(folder.path(), "Cargo.toml", MANIFEST);
    for file in format!("\n{files}").split("\n--- ").skip(1) {
        let (path, text) = file.split_once('\n').expect("a path");
        write(folder.path(), path, text);
    }
    folder
}

fn indexed(root: &Path) -> Database {
    let db = Database::init_with_schema().expect("database");
    if root.join("ext").is_dir() {
        let parsed = parse_workspace(root, None).expect("the workspace parses");
        db.store_workspace(parsed).expect("stored");
    } else {
        store(&db, root);
    }
    db
}

/// Follows all links from `start`.
fn reached(db: &Database) -> Reached {
    let starts = "?[id] := *function{ id, name: 'start' @ 'NOW' }";
    let starts = db.raw_query(starts).expect("functions").rows;
    assert_eq!(starts.len(), 1, "one function `start`");
    let mut todo = vec![to_uuid(&starts[0][0]).expect("an ID")];
    let mut seen: BTreeSet<_> = todo.iter().copied().collect();
    let (mut door, mut gaps) = (false, BTreeSet::new());
    while let Some(id) = todo.pop() {
        // A struct has no code.
        let Ok(uses) = uses_of(db, id) else { continue };
        for name in uses.unlinked {
            match name.cause {
                Unlinked::NotStored => door |= name.path.starts_with("std::process"),
                cause => {
                    gaps.insert(format!("{cause:?} {}", name.path));
                }
            }
        }
        let new = uses.known.into_iter().map(|one| one.id);
        todo.extend(new.filter(|id| seen.insert(*id)));
    }
    match (door, gaps.is_empty()) {
        (true, _) => Door,
        (false, false) => Unsure(gaps.into_iter().collect()),
        (false, true) => Nothing,
    }
}

fn check(case: &str, wanted: Reached) {
    let start = format!("\n{case}\t");
    let (_, ran) = RAN.split_once(&start).expect("rustc was asked");
    assert!(
        wanted != Nothing || ran.starts_with('-'),
        "the program opens the door"
    );
    let folder = files(case);
    assert_eq!(reached(&indexed(folder.path())), wanted);
}

macro_rules! cases {
    ($($(#[$why:meta])* $case:ident $wanted:ident $([$($gap:literal),+])?)*) => {
        mod of {
            use super::{Reached::*, check};
            $(#[test] $(#[$why])* fn $case() { check(stringify!($case), $wanted$((vec![$($gap.to_string()),+]))?) })*
        }

        #[test]
        fn each_case_has_a_test() {
            let names = CASES.split("\n== ").skip(1).map(|case| case.lines().next().expect("a name"));
            assert_eq!(names.collect::<Vec<_>>(), [$(stringify!($case)),*]);
        }
    };
}

cases! {
    direct Door
    import_alias Door
    reexport Door
    // The closure `door` is known here, but not what a value holds.
    shadow_closure Unsure["OfValue door"]
    nested_fn Door
    impl_in_fn Door
    closure Door
    fn_pointer Door
    static_table Door
    const_pointer Door
    lazy_static Door
    #[ignore = "a link to an item of a trait ends there: the items of its impls are not offered"]
    trait_default_overridden Door
    #[ignore = "a link to an item of a trait ends there: the items of its impls are not offered"]
    qualified_trait Door
    #[ignore = "a link to an item of a trait ends there: the items of its impls are not offered"]
    default_calls_hook Door
    generic_bound Unsure["Other(\"needs types\") X::go"]
    dyn_value Unsure["MethodCall go"]
    #[ignore = "a call that nobody writes: no row"]
    drop Door
    #[ignore = "a call that nobody writes: no row"]
    std_drop Door
    #[ignore = "a call that nobody writes: no row"]
    operator Door
    #[ignore = "a call that nobody writes: no row"]
    question_mark Door
    #[ignore = "a call that nobody writes: no row"]
    for_loop Door
    #[ignore = "a call that nobody writes: no row"]
    deref Door
    #[ignore = "a call that nobody writes: no row"]
    index Door
    macro_in_body Unsure["MacroCall m"]
    macro_makes_fn_in_body Unsure["MacroCall d"]
    path_attr Door
    cfg_pair Door
    cfg_off_statement Nothing
    #[ignore = "wrong link: `go` of the type is private there"]
    private_inherent Door
    #[ignore = "wrong link: the impl is for `L<u8>`"]
    impl_for_other_argument Door
    #[ignore = "wrong link: the impl is for `L<X>` with `X: Copy`"]
    impl_with_bound Door
    #[ignore = "an item of a trait outside counts as known, and derived code has no row"]
    derived_clone Door
    #[ignore = "an item of a trait outside counts as known, though it can run an impl here"]
    default_of_std_trait Door
    type_alias_outside Unsure["MacroCall println", "Other(\"other crate\") C::new"]
    extern_crate_alias Door
    include Door
    mod_in_body Unsure["Other(\"in the body\") m::go"]
    #[ignore = "a foreign function has no row, so only `println` is not known"]
    foreign_fn Unsure["Foreign abs", "MacroCall println"]
    #[ignore = "a link to an item of a trait ends there: the items of its impls are not offered"]
    trait_const_pointer Door
    spawn_value Door
    #[ignore = "a call that nobody writes: no row"]
    impl_drop_in_other_fn Door
    generic_const_arg Door
    #[ignore = "`.await` has no row, so only `as_mut` is not known"]
    async_await Door
    #[ignore = "a call that nobody writes: no row"]
    partial_eq_match Door
    shared_file_two_targets Door
    shared_file_gap_in_one Door
    #[ignore = "what a name means in one target is dropped when another target has a link for it"]
    shared_file_outside_in_one Door
    drop_in_body_block_glob Door
    #[ignore = "code that an attribute macro changes has no row that says so"]
    attribute_macro Unsure["Attribute ext::add"]
    #[ignore = "wrong link: the glob import in the block leads to another package"]
    glob_of_member_in_block Door
    #[ignore = "a link to an item of a trait ends there: the items of its impls are not offered"]
    generic_calls_ours Door
    #[ignore = "wrong link: the impl is for `L<u8>`"]
    member_private_and_argument Door
    // Derived code has no row, so this is known to be unsure only by the name `clone`.
    derived_method Unsure["MethodCall clone"]
    // `max` runs `partial_cmp`, never `cmp`.
    closure_handed_over Nothing
    #[ignore = "code outside that calls ours back: no row"]
    outside_calls_ours Door
}
