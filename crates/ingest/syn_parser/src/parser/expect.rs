//! Compares parsed nodes with rows that are written by hand from the source, for the node tables of the tests.
//!
//! How a value is compared follows from its Rust type, through [`Expect`]. `#[derive(ExpectedData)]` writes the
//! rule for a node struct from those of its fields, so a field whose type has no rule does not compile.
//!
//! The derive also has marks for fields that a row does not compare by value. The rules written by hand here use
//! the same words in a comment, so that `grep -rn 'expected(todo' src` lists everything that is left to do.

use std::fmt::{self, Debug};
use std::ops::Range;
use std::path::{Path, PathBuf};

use ploke_core::{IdTrait, ItemKind, NodeId, PackagePath, TrackingHash};
use proc_macro2::TokenStream;
use quote::ToTokens;
use uuid::Uuid;

use super::nodes::{AnyNodeId, Attribute, GraphNode, ImportKind, MacroKind, ModDisc, ModuleKind};
use super::types::{GenericParamKind, GenericParamNode, VisibilityKind};
use super::visitor::calculate_cfg_hash_bytes;

/// A type that the node tables can compare.
#[diagnostic::on_unimplemented(
    message = "the node tables have no rule to compare `{Self}`",
    note = "write `impl Expect for {Self}` in `parser/expect.rs`, or derive `ExpectedData` for it",
    note = "or mark the field with where it is checked instead: `#[expected(checked_by = ..)]`"
)]
pub trait Expect {
    /// What a row holds for a value of this type.
    type Want: Debug;

    /// Adds each difference to `out`. `at` is the path of `got`, such as `fields[1].name`.
    fn diff(want: &Self::Want, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>);
}

/// Every value of a node of `file` that differs from the row. Not the IDs of its parts: see [`all_mismatches`].
pub fn mismatches<N: Expect>(want: &N::Want, got: &N, file: &SourceFile) -> Vec<Mismatch> {
    let mut out = Vec::new();
    N::diff(want, got, &mut Cx::new(file, None), "", &mut out);
    out
}

/// Every difference between a row and a node of `file`, with the IDs of its fields, variants and generic parameters.
/// `scope` describes the node.
pub fn all_mismatches<N: Expect>(
    want: &N::Want,
    got: &N,
    file: &SourceFile,
    scope: Scope,
) -> Vec<Mismatch> {
    let mut out = Vec::new();
    N::diff(want, got, &mut Cx::new(file, Some(scope)), "", &mut out);
    out
}

/// A test that checks the value of a field in place of the node tables. `the_checks_behind_the_marks_exist` ties
/// each variant to that test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckedBy {
    /// The ID is made again from its parts, and the node is looked up with it.
    IdRegenerated,
    /// Each item in an impl or a trait has a row in the table of its kind, and `every_item_of_..._has_an_entry` misses
    /// it if not. The row of the impl or trait has the names, in order.
    OwnRow,
    /// `type_relations_v2.rs` checks what is in each place for a type.
    TypeSlots,
    /// The parser leaves it empty, and a row says so with a count of 0.
    NeverFilled,
}

/// One value that is not as expected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub path: String,
    pub expected: String,
    pub found: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            path,
            expected,
            found,
        } = self;
        write!(
            f,
            "  {path}\n    expected  {expected}\n    found     {found}"
        )
    }
}

/// The path of the field `name` of the node at `at`.
pub fn field(at: &str, name: &str) -> String {
    match at {
        "" => name.to_string(),
        _ => format!("{at}.{name}"),
    }
}

/// For values that a row holds as they are.
pub fn equal<T: Debug + PartialEq>(want: &T, got: &T, at: &str, out: &mut Vec<Mismatch>) {
    if want != got {
        out.push(Mismatch {
            path: at.to_string(),
            expected: format!("{want:?}"),
            found: format!("{got:?}"),
        });
    }
}

/// The parser only makes synthetic type IDs.
pub fn synthetic(id: &(impl IdTrait + Debug), at: &str, out: &mut Vec<Mismatch>) {
    if !id.is_synthetic() {
        out.push(Mismatch {
            path: at.to_string(),
            expected: "a synthetic ID".to_string(),
            found: format!("{id:?}"),
        });
    }
}

/// The file that the nodes come from.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub text: String,
    pub namespace: Uuid,
    pub path: PackagePath,
}

impl SourceFile {
    /// Reads `file`, a file of the package in the folder `package`.
    pub fn read(package: &Path, file: &Path, namespace: Uuid) -> std::io::Result<Self> {
        Ok(Self {
            text: std::fs::read_to_string(file)?,
            namespace,
            path: PackagePath::new(package, file).map_err(std::io::Error::other)?,
        })
    }

    /// The number of the line that holds this byte, and its text.
    pub fn line_at(&self, byte: usize) -> (usize, &str) {
        let before = &self.text.as_bytes()[..byte.min(self.text.len())];
        let index = before.iter().filter(|byte| **byte == b'\n').count();
        (index + 1, self.text.lines().nth(index).unwrap_or_default())
    }
}

/// What the IDs of the parts of a node are made from, besides the names in the row. A part is a field, a variant or a
/// generic parameter.
#[derive(Debug, Clone)]
pub struct Scope {
    /// The path of the module that the item is in.
    pub module: Vec<String>,
    /// The node that the parts belong to.
    pub owner: NodeId,
    /// The conditions on the item and around it. For an associated item only those around it.
    pub cfgs: Vec<String>,
}

/// What a comparison needs besides the two values.
pub struct Cx<'a> {
    file: &'a SourceFile,
    /// Where the row says that the present node is, for its hash and its body.
    places: Vec<Range<usize>>,
    /// `None` if the IDs of parts are not compared.
    scope: Option<Scope>,
    /// The variant around a field.
    variant: Option<&'static str>,
    /// The place of the present value in its list.
    index: usize,
}

impl<'a> Cx<'a> {
    fn new(file: &'a SourceFile, scope: Option<Scope>) -> Self {
        Self {
            file,
            places: Vec::new(),
            scope,
            variant: None,
            index: 0,
        }
    }

    /// For the derive: a node has a span and a hash of its own.
    pub fn for_node(&self) -> Cx<'a> {
        Cx::new(self.file, self.scope.clone())
    }

    /// For the derive: compares the ID `got` of a field or variant, and goes on with its parts.
    pub fn for_part(
        &self,
        kind: ItemKind,
        name: Option<&'static str>,
        cfgs: &[&str],
        got: AnyNodeId,
        at: &str,
        out: &mut Vec<Mismatch>,
    ) -> Cx<'a> {
        let index = self.index;
        let key = match (name, self.variant) {
            (Some(name), _) => name.to_string(),
            (None, None) => format!("unnamed_field_{index}"),
            (None, Some(variant)) => format!("unnamed_field_{index}_in_{variant}"),
        };
        let mut part = self.for_node();
        let owner = self.check_part_id(kind, &key, cfgs, got, at, out);
        if let (Some(scope), Some(owner)) = (&mut part.scope, owner) {
            scope.owner = owner;
        }
        part.variant = name.filter(|_| kind == ItemKind::Variant);
        part
    }

    /// Makes the ID of a part again, as the parser does, and compares it. Returns the right one.
    fn check_part_id(
        &self,
        kind: ItemKind,
        key: &str,
        cfgs: &[&str],
        got: AnyNodeId,
        at: &str,
        out: &mut Vec<Mismatch>,
    ) -> Option<NodeId> {
        let scope = self.scope.as_ref()?;
        let cfgs = cfgs.iter().map(ToString::to_string);
        let cfgs: Vec<_> = scope.cfgs.iter().cloned().chain(cfgs).collect();
        let want = NodeId::generate_synthetic(
            self.file.namespace,
            &self.file.path,
            &scope.module,
            key,
            kind,
            Some(scope.owner),
            calculate_cfg_hash_bytes(&cfgs).as_deref(),
        );
        if want.uuid() != got.uuid() {
            out.push(Mismatch {
                path: field(at, "id"),
                expected: format!("{want}, made from {kind:?} `{key}` in {}", scope.owner),
                found: got.to_string(),
            });
        }
        Some(want)
    }
}

macro_rules! expect_equal {
    ($($ty:ty),*) => {$(
        impl Expect for $ty {
            type Want = $ty;

            fn diff(want: &$ty, got: &$ty, _: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
                equal(want, got, at, out);
            }
        }
    )*};
}

expect_equal!(bool, Attribute, ImportKind, MacroKind, VisibilityKind);

impl Expect for String {
    type Want = &'static str;

    fn diff(want: &&'static str, got: &Self, _: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        equal(want, &got.as_str(), at, out);
    }
}

impl<T: Expect + Debug> Expect for Option<T> {
    type Want = Option<T::Want>;

    fn diff(want: &Self::Want, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        match (want, got) {
            (None, None) => {}
            (Some(want), Some(got)) => T::diff(want, got, cx, at, out),
            _ => out.push(Mismatch {
                path: at.to_string(),
                expected: format!("{want:?}"),
                found: format!("{got:?}"),
            }),
        }
    }
}

/// In order. A value too many or too few is reported at its own index.
impl<T: Expect + Debug> Expect for Vec<T> {
    type Want = Vec<T::Want>;

    fn diff(want: &Self::Want, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        for index in 0..want.len().max(got.len()) {
            cx.index = index;
            let path = format!("{at}[{index}]");
            let (expected, found) = match (want.get(index), got.get(index)) {
                (Some(want), Some(got)) => {
                    T::diff(want, got, cx, &path, out);
                    continue;
                }
                (want, got) => (
                    want.map_or("nothing".to_string(), |want| format!("{want:?}")),
                    got.map_or("nothing".to_string(), |got| format!("{got:?}")),
                ),
            };
            out.push(Mismatch {
                path,
                expected,
                found,
            });
        }
    }
}

/// The text of an item, copied by hand from the source. It starts with the doc comment or the attributes, if there
/// are any, and it says where the item is in the file. If the same text is there twice, either place is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Src {
    Whole(&'static str),
    /// For a long item: how it begins, how its last line ends, and the number of its lines.
    Ends {
        first: &'static str,
        last: &'static str,
        lines: usize,
    },
}

impl Src {
    fn places(&self, text: &str) -> Vec<Range<usize>> {
        let (first, last, lines) = match *self {
            Src::Whole(item) => {
                let starts = text.match_indices(item);
                return starts.map(|(start, _)| start..start + item.len()).collect();
            }
            Src::Ends { first, last, lines } => (first, last, lines),
        };
        let starts = text.match_indices(first).map(|(start, _)| start);
        let ends = starts.filter_map(|start| {
            // The line breaks before the last line are part of the item.
            let breaks = text[start..].match_indices('\n').map(|(at, _)| start + at);
            let line = match lines.checked_sub(2) {
                Some(before) => breaks.clone().nth(before)? + 1,
                None => start + first.len(),
            };
            let line = line..breaks.clone().find(|at| *at >= line).unwrap_or(text.len());
            let end = line.start + text[line].rfind(last)? + last.len();
            Some(start..end)
        });
        ends.collect()
    }
}

/// A span in bytes.
impl Expect for (usize, usize) {
    type Want = Src;

    fn diff(want: &Src, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        cx.places = want.places(&cx.file.text);
        if cx.places.contains(&(got.0..got.1)) {
            return;
        }
        let show = |place: &Range<usize>| match cx.file.text.get(place.clone()) {
            Some(text) => format!("bytes {place:?}, {text:?}"),
            None => format!("bytes {place:?}, which is not text of this file"),
        };
        let expected = match cx.places.as_slice() {
            [] => format!("{want:?}, which is not in this file"),
            places => places.iter().map(show).collect::<Vec<_>>().join(" or "),
        };
        out.push(Mismatch {
            path: at.to_string(),
            expected,
            found: show(&(got.0..got.1)),
        });
    }
}

/// What a row holds for a hash, which nobody can write by hand. As the ID, it is made again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashOf {
    /// Of all tokens of the item as it is written at the span in the same row: with its doc comment and attributes, and
    /// with the parts that a `cfg` switches off. Spaces, line breaks and other comments do not count.
    ///
    /// Not for an item with a `cfg_attr` that applies. The parser adds the attributes it stands for, and hashes those
    /// too.
    Source,
}

impl Expect for TrackingHash {
    type Want = HashOf;

    fn diff(want: &HashOf, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        let HashOf::Source = want;
        let texts = cx.places.iter().map(|place| &cx.file.text[place.clone()]);
        let hashes: Vec<_> = texts.map(|text| hash_of_item(text, cx.file)).collect();
        if hashes.contains(&Ok(*got)) {
            return;
        }
        let expected = match hashes.first() {
            Some(Ok(hash)) => format!("{hash:?}, from the text of the item"),
            Some(Err(error)) => {
                format!("the hash of an item, but its text does not parse: {error}")
            }
            None => "the hash of an item, but the text in the row is not in this file".to_string(),
        };
        out.push(Mismatch {
            path: at.to_string(),
            expected,
            found: format!("{got:?}"),
        });
    }
}

/// Compares a value whose type does not say how. For the mark `#[expected(rule = ..)]`.
pub trait Rule<T> {
    /// What a row holds.
    type Want: Debug + Clone + PartialEq;

    fn diff(want: &Self::Want, got: &T, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>);
}

/// The rule for the block of a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyOf {
    /// The tokens between and with the braces of the function that is written at the span in the same row.
    Source,
}

impl Rule<Option<String>> for BodyOf {
    /// `None` if the function has no block.
    type Want = Option<BodyOf>;

    fn diff(
        want: &Self::Want,
        got: &Option<String>,
        cx: &mut Cx<'_>,
        at: &str,
        out: &mut Vec<Mismatch>,
    ) {
        let mut report = |expected: String| {
            out.push(Mismatch {
                path: at.to_string(),
                expected,
                found: format!("{got:?}"),
            });
        };
        let Some(BodyOf::Source) = want else {
            if got.is_some() {
                report("None".to_string());
            }
            return;
        };
        let texts = cx.places.iter().map(|place| &cx.file.text[place.clone()]);
        let bodies: Vec<_> = texts.map(body_of_function).collect();
        let is_same = |body: &Result<String, String>| body.as_ref().ok() == got.as_ref();
        if !bodies.iter().any(is_same) {
            report(match bodies.first() {
                Some(Ok(body)) => format!("{body:?}, from the text of the function"),
                Some(Err(error)) => {
                    format!("a block, but the text of the function has none: {error}")
                }
                None => "a block, but the text in the row is not in this file".to_string(),
            });
        }
    }
}

fn body_of_function(text: &str) -> Result<String, String> {
    let function: syn::ItemFn = syn::parse_str(text).map_err(|error| error.to_string())?;
    Ok(function.block.to_token_stream().to_string())
}

/// The names of the items in an impl or a trait, for the derive. Each has a row of its own.
pub fn names<N: GraphNode>(items: &[N]) -> Vec<String> {
    items.iter().map(|item| item.name().to_string()).collect()
}

/// The hash of the item that is written as `text`.
pub fn hash_of_item(text: &str, file: &SourceFile) -> Result<TrackingHash, String> {
    // The parser hashes the tokens as `syn` writes them. The tokens of the text alone would differ in where `::` or
    // `>` touch the next token.
    let tokens = tokens_of_item(text).map_err(|error| error.to_string())?;
    Ok(TrackingHash::generate(file.namespace, &file.path, &tokens))
}

fn tokens_of_item(text: &str) -> syn::Result<TokenStream> {
    let item: syn::Item = match syn::parse_str(text) {
        Ok(item) => item,
        // In an impl the `where` of a type comes after the `=`.
        Err(error) => match (syn::parse_str(text), syn::parse_str(text)) {
            (Ok(syn::ImplItem::Type(item)), _) => return Ok(item.to_token_stream()),
            // `safe fn` is only for an `extern` block.
            (_, Ok(item @ syn::ForeignItem::Verbatim(_))) => return Ok(item.to_token_stream()),
            _ => return Err(error),
        },
    };
    if !matches!(item, syn::Item::Verbatim(_)) {
        return Ok(item.to_token_stream());
    }
    // Only a trait or an `extern` block can hold it, such as a function without a body.
    if let Ok(item) = syn::parse_str::<syn::TraitItem>(text)
        && !matches!(item, syn::TraitItem::Verbatim(_))
    {
        return Ok(item.to_token_stream());
    }
    let item: syn::ForeignItem = syn::parse_str(text)?;
    Ok(item.to_token_stream())
}

/// A row for a [`GenericParamNode`]. Which types and traits it names is checked by [`CheckedBy::TypeSlots`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedGenericParam {
    Type {
        name: &'static str,
        /// Of traits. The parser leaves out lifetimes, as in `T: 'a`.
        bounds_count: usize,
        default_is_some: bool,
    },
    /// The names are without the `'`, as the parser stores them.
    Lifetime {
        name: &'static str,
        bounds: Vec<&'static str>,
    },
    Const {
        name: &'static str,
    },
}

impl Expect for GenericParamNode {
    type Want = ExpectedGenericParam;

    fn diff(want: &Self::Want, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        use ExpectedGenericParam as Row;
        use GenericParamKind as Node;
        let GenericParamNode { id, kind } = got;
        let key = match want {
            // The number counts parameters that a `cfg` switches off too. No fixture has one before a type.
            Row::Type { name, .. } => format!("generic_type_{name}_{}", cx.index),
            Row::Lifetime { name, .. } => format!("generic_lifetime_{name}"),
            Row::Const { name } => format!("generic_const_{name}"),
        };
        cx.check_part_id(ItemKind::GenericParam, &key, &[], (*id).into(), at, out);
        let mut check_name = |want: &&'static str, got: &String| {
            String::diff(want, got, cx, &field(at, "name"), out);
        };
        match (want, kind) {
            (
                Row::Type {
                    name,
                    bounds_count,
                    default_is_some,
                },
                Node::Type {
                    name: got,
                    bounds,
                    default,
                },
            ) => {
                check_name(name, got);
                equal(bounds_count, &bounds.len(), &field(at, "bounds"), out);
                let default = default.is_some();
                equal(default_is_some, &default, &field(at, "default"), out);
            }
            (
                Row::Lifetime { name, bounds },
                Node::Lifetime {
                    name: got,
                    bounds: b,
                },
            ) => {
                check_name(name, got);
                Vec::diff(bounds, b, cx, &field(at, "bounds"), out);
            }
            (Row::Const { name }, Node::Const { name: got, type_id }) => {
                check_name(name, got);
                synthetic(type_id, &field(at, "type_id"), out);
            }
            _ => out.push(Mismatch {
                path: at.to_string(),
                expected: format!("{want:?}"),
                found: format!("{kind:?}"),
            }),
        }
    }
}

/// A row for a [`ModuleKind`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedModuleDef {
    pub mod_disc: ModDisc,
    /// Only for a file.
    pub expected_file_path_suffix: Option<&'static str>,
    pub items_count: usize,
    pub file_attrs_count: usize,
    pub file_docs_is_some: bool,
}

impl Expect for ModuleKind {
    type Want = ExpectedModuleDef;

    fn diff(want: &Self::Want, got: &Self, _: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        // `#[expected(todo = outline)]`: `items`, `file_attrs` and `file_docs`.
        // `#[expected(todo = ignored)]`: `file_hash`, `span`, `declaration_span` and `resolved_definition`, which stays
        // `None` until files are merged.
        let no_path = &PathBuf::new();
        let (disc, items, path, attributes, has_docs) = match got {
            ModuleKind::FileBased {
                items,
                file_path,
                file_hash: _,
                file_attrs,
                file_docs,
            } => {
                let numbers = (items.len(), file_attrs.len());
                let has_docs = file_docs.is_some();
                (
                    ModDisc::FileBased,
                    numbers.0,
                    file_path,
                    numbers.1,
                    has_docs,
                )
            }
            ModuleKind::Inline { items, span: _ } => {
                (ModDisc::Inline, items.len(), no_path, 0, false)
            }
            ModuleKind::Declaration {
                declaration_span: _,
                resolved_definition: _,
            } => (ModDisc::Declaration, 0, no_path, 0, false),
        };
        equal(&want.mod_disc, &disc, at, out);
        equal(&want.items_count, &items, &field(at, "items"), out);
        let count = &want.file_attrs_count;
        equal(count, &attributes, &field(at, "file_attrs"), out);
        let is_some = &want.file_docs_is_some;
        equal(is_some, &has_docs, &field(at, "file_docs"), out);
        let is_right_path = match want.expected_file_path_suffix {
            Some(suffix) => path.ends_with(suffix),
            None => disc != ModDisc::FileBased,
        };
        if !is_right_path {
            out.push(Mismatch {
                path: field(at, "file_path"),
                expected: format!("{:?}", want.expected_file_path_suffix),
                found: format!("{path:?}"),
            });
        }
    }
}
