//! The bytes that the ID of a type node is made from.
//!
//! Two different payloads of one kind give different bytes, so two IDs can only be equal if SHA-1 collides.
//! For that, everything of variable length starts with its length, and every choice with a tag.
//! `std::hash::Hash` promises neither this nor the same bytes from another compiler or platform.

use ploke_core::PROJECT_NAMESPACE_UUID;
use uuid::Uuid;

/// Stands at the start of all bytes. The number goes up when a value is written in a new way; a change of
/// the fields shows by itself, since their names are written too.
const FORMAT: &str = "ploke type node, format 1";

/// Collects the bytes of one node.
pub struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    /// Starts a node of a kind in the scope with the UUID `scope`.
    pub(in crate::parser) fn new(scope: Uuid, kind: &str) -> Self {
        let mut encoder = Self {
            bytes: Vec::with_capacity(256),
        };
        FORMAT.encode(&mut encoder);
        scope.encode(&mut encoder);
        encoder.label(kind);
        encoder
    }

    /// Writes the name of a kind, a field or a variant.
    pub(in crate::parser) fn label(&mut self, name: &str) {
        name.encode(self);
    }

    pub(in crate::parser) fn finish(self) -> Uuid {
        Uuid::new_v5(&PROJECT_NAMESPACE_UUID, &self.bytes)
    }
}

/// Writes a value so that no two values of the type give the same bytes, and none gives the start of
/// another's.
///
/// Derive it for structs and enums. The derived code writes every field.
pub trait TypeEncoding {
    fn encode(&self, encoder: &mut Encoder);
}

impl TypeEncoding for bool {
    fn encode(&self, encoder: &mut Encoder) {
        encoder.bytes.push(u8::from(*self));
    }
}

impl TypeEncoding for Uuid {
    fn encode(&self, encoder: &mut Encoder) {
        encoder.bytes.extend_from_slice(self.as_bytes());
    }
}

impl TypeEncoding for str {
    fn encode(&self, encoder: &mut Encoder) {
        let length = self.len() as u64;
        encoder.bytes.extend_from_slice(&length.to_le_bytes());
        encoder.bytes.extend_from_slice(self.as_bytes());
    }
}

impl TypeEncoding for String {
    fn encode(&self, encoder: &mut Encoder) {
        self.as_str().encode(encoder);
    }
}

impl<T: TypeEncoding> TypeEncoding for Option<T> {
    fn encode(&self, encoder: &mut Encoder) {
        self.is_some().encode(encoder);
        if let Some(value) = self {
            value.encode(encoder);
        }
    }
}

impl<T: TypeEncoding> TypeEncoding for Vec<T> {
    fn encode(&self, encoder: &mut Encoder) {
        let length = self.len() as u64;
        encoder.bytes.extend_from_slice(&length.to_le_bytes());
        for value in self {
            value.encode(encoder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn_parser_macros::TypeEncoding;

    fn bytes(value: &impl TypeEncoding) -> Vec<u8> {
        let mut encoder = Encoder { bytes: Vec::new() };
        value.encode(&mut encoder);
        encoder.bytes
    }

    #[derive(TypeEncoding)]
    struct Before {
        on: bool,
    }

    #[derive(TypeEncoding)]
    struct After {
        on: bool,
        more: Option<bool>,
    }

    #[derive(TypeEncoding)]
    enum Choice {
        A(String),
        B(String),
        C { of: Vec<Choice> },
        D,
    }

    #[test]
    fn the_format_is_as_written_here() {
        let text = |text: &str| [&(text.len() as u64).to_le_bytes(), text.as_bytes()].concat();
        let value = After {
            on: true,
            more: Some(false),
        };
        let expected = [text("on"), vec![1], text("more"), vec![1, 0]].concat();
        assert_eq!(bytes(&value), expected);
        let value = Choice::C {
            of: vec![Choice::D, Choice::A("é".into())],
        };
        let expected = [
            text("C"),
            text("of"),
            2_u64.to_le_bytes().to_vec(),
            text("D"),
            [text("A"), text("0"), text("é")].concat(),
        ];
        assert_eq!(bytes(&value), expected.concat());
    }

    /// The derived code was not told about `more`. It changes the bytes with every value it can have.
    #[test]
    fn an_added_field_is_encoded_without_more_work() {
        let before = bytes(&Before { on: true });
        let after = [None, Some(false), Some(true)].map(|more| bytes(&After { on: true, more }));
        assert!(after.iter().all(|bytes| *bytes != before));
        assert!(after[0] != after[1] && after[1] != after[2] && after[0] != after[2]);
    }

    #[test]
    fn parts_do_not_run_into_each_other() {
        let list = |parts: &[&str]| bytes(&parts.iter().map(|p| p.to_string()).collect::<Vec<_>>());
        assert_ne!(list(&["ab", "c"]), list(&["a", "bc"]));
        assert_ne!(list(&["a", ""]), list(&["a"]));
        assert_ne!(bytes(&Choice::A("a".into())), bytes(&Choice::B("a".into())));
        assert_ne!(bytes(&None::<String>), bytes(&Some(String::new())));
    }
}
