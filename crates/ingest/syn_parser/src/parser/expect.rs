//! Compares parsed nodes with rows that are written by hand from the source, for the node tables of the tests.
//!
//! How a value is compared follows from its Rust type, through [`Expect`]. `#[derive(ExpectedData)]` writes the
//! rule for a node struct from those of its fields, so a field whose type has no rule does not compile.
//!
//! The derive also has marks for fields that a row does not compare by value. The rules written by hand here use
//! the same words in a comment, so that `grep -rn 'expected(todo' src` lists everything that is left to do.

use std::collections::HashMap;
use std::fmt::{self, Debug};
use std::ops::Range;
use std::path::Path;

use ploke_core::file_hash::FileHash;
use ploke_core::{IdTrait, ItemKind, NodeId, PackagePath, TrackingHash};
use proc_macro2::TokenStream;
use quote::ToTokens;
use uuid::Uuid;

use super::nodes::{
    AnyNodeId, Attribute, GraphNode, ImportKind, MacroKind, ModuleKind, PrimaryNodeId,
};
use super::type_nodes::{Abi, LifetimeName};
use super::types::{
    ExpectedLifetimeWherePredicate, ExpectedTypeWherePredicate, GenericParamKind, GenericParamNode,
    LifetimeWherePredicate, TypeWherePredicate, VisibilityKind, WherePredicate,
};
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
    /// Each item in an impl or a trait, and each import, has a row in the table of its kind, and
    /// `every_item_of_..._has_an_entry` misses it if not. The row of the impl, trait or module has the names, in order.
    /// `the_imports_of_a_module_are_those_of_the_graph` ties the list of imports to the nodes with rows.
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
    /// What a row calls each node of the file, such as `fn five`. Only for nodes that hold the IDs of others.
    pub names: HashMap<AnyNodeId, String>,
}

impl SourceFile {
    /// Reads `file`, a file of the package in the folder `package`.
    pub fn read(package: &Path, file: &Path, namespace: Uuid) -> std::io::Result<Self> {
        Ok(Self {
            text: std::fs::read_to_string(file)?,
            namespace,
            path: PackagePath::new(package, file).map_err(std::io::Error::other)?,
            names: HashMap::new(),
        })
    }

    fn name_of(&self, id: AnyNodeId) -> String {
        let name = self.names.get(&id).cloned();
        name.unwrap_or_else(|| format!("{id}, which is no node of this file"))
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

/// Without the `'`, as the parser stores it.
impl Expect for LifetimeName {
    type Want = &'static str;

    fn diff(want: &&'static str, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        String::diff(want, &got.0, cx, at, out);
    }
}

/// A row for an [`Abi`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedAbi {
    Rust,
    ExternDefault,
    Named(&'static str),
}

impl Expect for Abi {
    type Want = ExpectedAbi;

    fn diff(want: &ExpectedAbi, got: &Self, _: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        let is_equal = match (want, got) {
            (ExpectedAbi::Rust, Self::Rust) | (ExpectedAbi::ExternDefault, Self::ExternDefault) => {
                true
            }
            (ExpectedAbi::Named(want), Self::Named(got)) => want == got,
            _ => false,
        };
        if !is_equal {
            out.push(Mismatch {
                path: at.to_string(),
                expected: format!("{want:?}"),
                found: format!("{got:?}"),
            });
        }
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
    /// Of the text `around` only `part`, which is there once. For one name in a `use`.
    Part {
        around: &'static str,
        part: &'static str,
    },
    /// The whole file.
    File,
}

impl Src {
    fn places(&self, text: &str) -> Vec<Range<usize>> {
        let (first, last, lines) = match *self {
            Src::Whole(item) => {
                let starts = text.match_indices(item);
                return starts.map(|(start, _)| start..start + item.len()).collect();
            }
            Src::Ends { first, last, lines } => (first, last, lines),
            Src::Part { around, part } => {
                let mut offsets = around.match_indices(part).map(|(offset, _)| offset);
                let (Some(offset), None) = (offsets.next(), offsets.next()) else {
                    return Vec::new();
                };
                let starts = text.match_indices(around).map(|(start, _)| start + offset);
                return starts.map(|start| start..start + part.len()).collect();
            }
            Src::File => return vec![0..text.len()],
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
        cx.check_place(&format!("{want:?}"), *got, at, out);
    }
}

impl Cx<'_> {
    /// Compares a span with the place of the present node. `want` is what the row calls it.
    fn check_place(&self, want: &str, got: (usize, usize), at: &str, out: &mut Vec<Mismatch>) {
        if self.places.contains(&(got.0..got.1)) {
            return;
        }
        let show = |place: &Range<usize>| match self.file.text.get(place.clone()) {
            Some(text) => format!("bytes {place:?}, {text:?}"),
            None => format!("bytes {place:?}, which is not text of this file"),
        };
        let expected = match self.places.as_slice() {
            [] => format!("{want}, which is not in this file"),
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
    /// Of all tokens of the file, in the same way.
    File,
}

impl Expect for TrackingHash {
    type Want = HashOf;

    fn diff(want: &HashOf, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        let hashes: Vec<_> = match want {
            HashOf::Source => {
                let texts = cx.places.iter().map(|place| &cx.file.text[place.clone()]);
                texts.map(|text| hash_of_item(text, cx.file)).collect()
            }
            HashOf::File => vec![hash_of_file(cx.file)],
        };
        if hashes.contains(&Ok(*got)) {
            return;
        }
        let expected = match hashes.first() {
            Some(Ok(hash)) => format!("{hash:?}, from the text of the item or file"),
            Some(Err(error)) => {
                format!("the hash of an item or file, but its text does not parse: {error}")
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

/// The rule for the block of a function, and for the text of a macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyOf {
    /// The tokens of the function that is written at the span in the same row, between and with its braces. Those of
    /// `macro_rules!` are without the braces.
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
        let bodies: Vec<_> = texts.map(body_of_item).collect();
        let is_same = |body: &Result<String, String>| body.as_ref().ok() == got.as_ref();
        if !bodies.iter().any(is_same) {
            report(match bodies.first() {
                Some(Ok(body)) => format!("{body:?}, from the text of the item"),
                Some(Err(error)) => {
                    format!("a block, but the text of the item has none: {error}")
                }
                None => "a block, but the text in the row is not in this file".to_string(),
            });
        }
    }
}

fn body_of_item(text: &str) -> Result<String, String> {
    if let Ok(item) = syn::parse_str::<syn::ItemMacro>(text) {
        return Ok(item.mac.tokens.to_string());
    }
    let function: syn::ItemFn = syn::parse_str(text).map_err(|error| error.to_string())?;
    Ok(function.block.to_token_stream().to_string())
}

/// The rule for the ID of another node of the file: a row has its name, see [`SourceFile::names`].
pub struct NameOf;

impl<T: Copy + Into<AnyNodeId>> Rule<T> for NameOf {
    type Want = &'static str;

    fn diff(want: &&'static str, got: &T, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        String::diff(want, &cx.file.name_of((*got).into()), cx, at, out);
    }
}

/// The names of the items in an impl or a trait and of the imports of a module, for the derive. Each has a row of its own.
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

fn hash_of_file(file: &SourceFile) -> Result<TrackingHash, String> {
    let tokens = syn::parse_file(&file.text).map_err(|error| error.to_string())?;
    let tokens = tokens.to_token_stream();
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
        /// Of traits and lifetimes.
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
        default: Option<&'static str>,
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
            Row::Const { name, .. } => format!("generic_const_{name}"),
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
            (
                Row::Const { name, default },
                Node::Const {
                    name: got,
                    type_id,
                    default: value,
                },
            ) => {
                check_name(name, got);
                synthetic(type_id, &field(at, "type_id"), out);
                let value = value.as_ref().map(|value| value.0.as_str());
                equal(default, &value, &field(at, "default"), out);
            }
            _ => out.push(Mismatch {
                path: at.to_string(),
                expected: format!("{want:?}"),
                found: format!("{kind:?}"),
            }),
        }
    }
}

/// A row for a [`WherePredicate`].
#[derive(Debug, Clone, PartialEq)]
pub enum ExpectedWherePredicate {
    Type(ExpectedTypeWherePredicate),
    Lifetime(ExpectedLifetimeWherePredicate),
}

impl Expect for WherePredicate {
    type Want = ExpectedWherePredicate;

    fn diff(want: &Self::Want, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        use ExpectedWherePredicate as Row;
        match (want, got) {
            (Row::Type(want), Self::Type(got)) => TypeWherePredicate::diff(want, got, cx, at, out),
            (Row::Lifetime(want), Self::Lifetime(got)) => {
                LifetimeWherePredicate::diff(want, got, cx, at, out);
            }
            _ => out.push(Mismatch {
                path: at.to_string(),
                expected: format!("{want:?}"),
                found: format!("{got:?}"),
            }),
        }
    }
}

/// A row for a [`ModuleKind`]. Two values of the parser are not in it, because they follow from others: the hash of the
/// bytes of a file, and the second copy of the span of any other module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedModuleDef {
    /// The contents of a file.
    File {
        /// The last part of it, from the folder of the package.
        path: &'static str,
        /// The names of the items in it, see [`SourceFile::names`].
        items: Vec<&'static str>,
        attributes: Vec<Attribute>,
        docs: Option<&'static str>,
    },
    /// `mod name { .. }`
    Inline { items: Vec<&'static str> },
    /// `mod name;`. The definition is not known until files are merged.
    Declaration,
}

impl Expect for ModuleKind {
    type Want = ExpectedModuleDef;

    fn diff(want: &Self::Want, got: &Self, cx: &mut Cx<'_>, at: &str, out: &mut Vec<Mismatch>) {
        use ExpectedModuleDef as Row;
        let names = |items: &[PrimaryNodeId]| -> Vec<String> {
            let names = items.iter().map(|id| cx.file.name_of((*id).into()));
            names.collect()
        };
        let own_place = "the span of the module";
        match (want, got) {
            (
                Row::File {
                    path,
                    items,
                    attributes,
                    docs,
                },
                ModuleKind::FileBased {
                    items: ids,
                    file_path,
                    file_hash,
                    file_attrs,
                    file_docs,
                },
            ) => {
                Vec::diff(items, &names(ids), cx, &field(at, "items"), out);
                if !file_path.ends_with(path) {
                    out.push(Mismatch {
                        path: field(at, "file_path"),
                        expected: format!("a path that ends with {:?}", Path::new(path)),
                        found: format!("{file_path:?}"),
                    });
                }
                let hash = FileHash::from_bytes(cx.file.text.as_bytes());
                equal(&hash, file_hash, &field(at, "file_hash"), out);
                Vec::diff(attributes, file_attrs, cx, &field(at, "file_attrs"), out);
                Option::diff(docs, file_docs, cx, &field(at, "file_docs"), out);
            }
            (Row::Inline { items }, ModuleKind::Inline { items: ids, span }) => {
                Vec::diff(items, &names(ids), cx, &field(at, "items"), out);
                cx.check_place(own_place, *span, &field(at, "span"), out);
            }
            (
                Row::Declaration,
                ModuleKind::Declaration {
                    declaration_span,
                    resolved_definition,
                },
            ) => {
                let span = field(at, "declaration_span");
                cx.check_place(own_place, *declaration_span, &span, out);
                let definition = field(at, "resolved_definition");
                equal(&None, resolved_definition, &definition, out);
            }
            _ => out.push(Mismatch {
                path: at.to_string(),
                expected: format!("{want:?}"),
                found: format!("{got:?}"),
            }),
        }
    }
}
