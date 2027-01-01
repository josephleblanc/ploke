//! Uses of the derives of ploke itself, for `modelled/own.rs`. Each way through their code is taken once.
#![allow(dead_code)]

extern crate self as ploke_core;
extern crate self as ploke_db;

use derive_test_helpers::ExpectedData;
use ploke_db_derive::CozoRow;
use syn_parser_macros::GenerateNodeInfo;

#[derive(Debug, Clone, PartialEq)]
pub struct TrackingHash;
#[derive(Debug, Clone, PartialEq)]
pub struct NodeId;
pub struct Own(NodeId);
impl Own {
    fn create(id: NodeId) -> Self {
        Self(id)
    }
}

pub enum DbError {
    Cozo(String),
}
pub struct QueryResult {
    rows: Vec<u8>,
}
impl QueryResult {
    fn row_refs(&self) -> impl Iterator<Item = result::Row<'_>> {
        self.rows.iter().map(result::Row)
    }
}
pub mod result {
    pub struct Row<'a>(pub &'a u8);
    impl Row<'_> {
        pub fn get<T: Default>(&self, _: &str) -> Result<T, crate::DbError> {
            Ok(T::default())
        }
    }
}

pub mod parser {
    pub mod nodes {
        #[derive(Clone, Copy)]
        pub struct ItemSpan;
        pub mod expected {
            pub struct Mismatch;
            #[derive(Debug, Clone, Copy, PartialEq)]
            pub struct ItemText;
            pub trait HasExpected {
                type Expected;
                fn compare(&self, of: &Self::Expected, at: &str, found: &mut Vec<Mismatch>);
            }
            pub trait InFile: HasExpected {
                fn span(&self) -> super::ItemSpan;
                fn hash(&self) -> Option<&Option<crate::TrackingHash>>;
                fn text(row: &Self::Expected) -> ItemText;
            }
            pub fn field_at(at: &str, field: &str) -> String {
                format!("{at}.{field}")
            }
            impl<T: PartialEq> HasExpected for T {
                type Expected = T;
                fn compare(&self, _: &T, _: &str, _: &mut Vec<Mismatch>) {}
            }
        }
    }
}
use parser::nodes::ItemSpan;

fn is_some<T>(of: &Option<T>) -> bool {
    of.is_some()
}

#[derive(ExpectedData)]
pub struct WholeNode {
    #[expected(skip = "a reason")]
    id: u8,
    /// A comment
    name: String,
    #[expected(text)]
    pub span: ItemSpan,
    #[expected(hash)]
    pub(crate) tracking_hash: Option<TrackingHash>,
    #[expected(has_kind: bool = is_some)]
    kind: Option<Vec<u8>>,
    #[expected(lens: Vec<usize> = Vec::<usize>::clone)]
    list: Vec<usize>,
    r#type: Option<u8>,
    #[cfg(not(feature = "test_tables"))]
    absent: Absent,
    #[cfg(feature = "test_tables")]
    #[allow(unused)]
    present: u16,
}

#[derive(ExpectedData)]
struct WithoutHash {
    #[expected(text)]
    place: ItemSpan,
}

#[derive(ExpectedData)]
struct WithoutText {
    #[expected(hash)]
    hash: u8,
    name: String,
}

#[derive(ExpectedData)]
struct Empty {}

// For `struct r#try` the macro panics: "`Expectedr#try` is not a valid identifier".

#[derive(GenerateNodeInfo)]
pub struct InfoNode {
    /// Another comment
    pub name: String,
    pub id: Own,
    pub(crate) near: u8,
    own: Vec<Option<u8>>,
    pub(in crate) r#type: &'static str,
    #[cfg(not(feature = "test_tables"))]
    absent: Absent,
}

#[derive(GenerateNodeInfo)]
struct r#gen {
    id: Own,
}

#[derive(CozoRow)]
pub struct Lamp {
    name: String,
    #[cozo(col = "size_of_lamp")]
    size: u8,
    #[allow(unused)]
    r#type: Vec<u8>,
}

#[derive(CozoRow)]
struct NoColumn {}
