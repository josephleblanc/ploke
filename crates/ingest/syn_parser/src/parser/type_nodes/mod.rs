//! The types of the type graph, as written in the source.
//!
//! Each kind of type has a struct with its content, such as [`NamedType`]. The node, such as [`NamedTypeNode`], is that
//! content with the ID made from it. Only [`TypeNodeOf`] makes IDs, so an ID always belongs to its kind and its content.

mod arguments;
mod bounds;

pub use arguments::{AssocValue, GenericArg, GenericArgs, SegmentArgs, types_in};
pub use bounds::{Bound, Polarity};

use crate::parser::nodes::{
    AnyTypeId, ArrayTypeId, FunctionTypeId, ImplTraitTypeId, InferredTypeId, MacroTypeId,
    NamedTypeId, NeverTypeId, ParenTypeId, RawPointerTypeId, ReferenceTypeId, SliceTypeId,
    TraitObjectTypeId, TraitRefId, TupleTypeId, TypeNodeOf, TypeShape, WritePart,
};
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use ploke_core::TypeIdInput;
use serde::{Deserialize, Serialize};

/// `<T>` or `<T as Trait>` in front of a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Qualifier {
    pub self_type: OrdinaryTypeUseId,
    pub of_trait: Option<TraitTypeUseId>,
}

impl WritePart for Qualifier {
    fn write_part(&self, out: &mut TypeIdInput) {
        let Self {
            self_type,
            of_trait,
        } = self;
        self_type.write_part(out);
        of_trait.write_part(out);
    }
}

/// Defines the content of each kind of type and [`TypeNode`], the sum of them.
///
/// The macro writes every field into the ID, in the order given here, so a new field cannot be forgotten there.
/// The number is the kind in the ID: the compiler refuses one that is used twice. Never reuse the number of a kind that
/// was removed.
macro_rules! type_shapes {
    ($(
        $(#[$doc:meta])*
        $Variant:ident = $tag:literal, $Node:ident, $Id:ident,
        struct $Shape:ident { $($(#[$about:meta])* $field:ident: $Type:ty,)* }
    )+) => {
        #[repr(u8)]
        enum Tag {
            $($Variant = $tag,)+
        }

        $(
            $(#[$doc])*
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
            pub struct $Shape {
                $($(#[$about])* pub $field: $Type,)*
            }

            pub type $Node = TypeNodeOf<$Shape>;

            impl TypeShape for $Shape {
                type Id = $Id;

                const TAG: u8 = Tag::$Variant as u8;

                fn write(&self, _out: &mut TypeIdInput) {
                    let Self { $($field,)* } = self;
                    $($field.write_part(_out);)*
                }
            }

            impl From<$Node> for TypeNode {
                fn from(node: $Node) -> Self {
                    Self::$Variant(node)
                }
            }
        )+

        /// Any type of the type graph.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        pub enum TypeNode {
            $($Variant($Node),)+
        }

        impl TypeNode {
            pub fn id(&self) -> AnyTypeId {
                match self {
                    $(Self::$Variant(node) => node.id().into(),)+
                }
            }
        }
    };
}

type_shapes! {
    /// `Foo`, `crate::m::Foo`, or `<T as Trait>::Assoc`.
    Named = 1, NamedTypeNode, NamedTypeId,
    struct NamedType {
        /// Starts with an empty name for `::Foo`, as the path of an import does.
        path: Vec<String>,
        args: Vec<SegmentArgs>,
        /// `<T as Trait>`, whose names are not in `path`.
        qualifier: Option<Qualifier>,
    }

    /// `&T` or `&'a mut T`.
    Reference = 2, ReferenceTypeNode, ReferenceTypeId,
    struct ReferenceType {
        lifetime: Option<String>,
        is_mutable: bool,
        referenced: OrdinaryTypeUseId,
    }

    /// `[T]`.
    Slice = 3, SliceTypeNode, SliceTypeId,
    struct SliceType {
        element: OrdinaryTypeUseId,
    }

    /// `[T; N]`.
    Array = 4, ArrayTypeNode, ArrayTypeId,
    struct ArrayType {
        element: OrdinaryTypeUseId,
        /// As written: a number, a name or an expression.
        length: String,
    }

    /// `(A, B)`.
    Tuple = 5, TupleTypeNode, TupleTypeId,
    struct TupleType {
        elements: Vec<OrdinaryTypeUseId>,
    }

    /// `for<'a> unsafe extern "C" fn(a: &'a A) -> B`.
    Function = 6, FunctionTypeNode, FunctionTypeId,
    struct FunctionType {
        for_lifetimes: Vec<String>,
        parameters: Vec<OrdinaryTypeUseId>,
        /// `fn(u8, ...)`.
        is_variadic: bool,
        return_type: Option<OrdinaryTypeUseId>,
        is_unsafe: bool,
        is_extern: bool,
        abi: Option<String>,
        names: ParamNames,
    }

    /// `!`.
    Never = 7, NeverTypeNode, NeverTypeId,
    struct NeverType {}

    /// `_`.
    Inferred = 8, InferredTypeNode, InferredTypeId,
    struct InferredType {}

    /// `*const T` or `*mut T`.
    RawPointer = 9, RawPointerTypeNode, RawPointerTypeId,
    struct RawPointerType {
        is_mutable: bool,
        pointee: OrdinaryTypeUseId,
    }

    /// `dyn Display + Send`.
    TraitObject = 10, TraitObjectTypeNode, TraitObjectTypeId,
    struct TraitObjectType {
        dyn_token: bool,
        bounds: Vec<Bound>,
        /// `dyn Display + 'a`.
        lifetimes: Vec<String>,
    }

    /// `impl Display + Send`.
    ImplTrait = 11, ImplTraitTypeNode, ImplTraitTypeId,
    struct ImplTraitType {
        bounds: Vec<Bound>,
        lifetimes: Vec<String>,
        /// `T` and `'a` of `use<'a, T>`.
        captures: Option<Vec<String>>,
    }

    /// A trait, wherever it is written: `T: Display`, `impl Display for X`, `<T as Display>` or `dyn Display`.
    TraitRef = 12, TraitRefNode, TraitRefId,
    struct TraitRef {
        /// Starts with an empty name for `::Display`.
        path: Vec<String>,
        args: Vec<SegmentArgs>,
    }

    /// `(T)`.
    Paren = 13, ParenTypeNode, ParenTypeId,
    struct ParenType {
        inner: OrdinaryTypeUseId,
    }

    /// `name!(tokens)` in the place of a type.
    Macro = 14, MacroTypeNode, MacroTypeId,
    struct MacroType {
        name: String,
        /// What is in the brackets.
        tokens: String,
        brackets: MacroBrackets,
    }
}

/// The names in `fn(a: u8, rest: ...)`. rustc keeps them beside the types too (`param_idents`). To its type checker they mean
/// nothing: `fn(a: u8)`, `fn(b: u8)` and `fn(u8)` are one type there, and three nodes here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParamNames {
    /// One for each parameter, or empty if none has a name.
    pub parameters: Vec<Option<String>>,
    pub variadic: Option<String>,
}

/// Writes nothing if there are no names. The names come last in the ID, so nothing can be mistaken for them.
impl WritePart for ParamNames {
    fn write_part(&self, out: &mut TypeIdInput) {
        let Self {
            parameters,
            variadic,
        } = self;
        if !parameters.is_empty() || variadic.is_some() {
            parameters.write_part(out);
            variadic.write_part(out);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroBrackets {
    /// `m!(..)`
    Paren,
    /// `m!{..}`
    Brace,
    /// `m![..]`
    Bracket,
}

impl MacroBrackets {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paren => "Paren",
            Self::Brace => "Brace",
            Self::Bracket => "Bracket",
        }
    }
}

/// Writes nothing for the usual `m!(..)`. The brackets come last in the ID, so nothing can be mistaken for them.
impl WritePart for MacroBrackets {
    fn write_part(&self, out: &mut TypeIdInput) {
        match self {
            Self::Paren => {}
            Self::Brace => out.count(1),
            Self::Bracket => out.count(2),
        }
    }
}

impl TypeNode {
    /// The types written directly inside of this one.
    pub fn child_type_ids(&self) -> Vec<AnyTypeId> {
        fn all<T: Copy + Into<AnyTypeId>>(ids: &[T]) -> Vec<AnyTypeId> {
            ids.iter().map(|id| (*id).into()).collect()
        }
        fn traits(bounds: &[Bound]) -> Vec<AnyTypeId> {
            bounds.iter().map(|bound| bound.trait_ref.into()).collect()
        }
        match self {
            Self::Named(node) => {
                let of_self = node.qualifier.iter().map(|of| of.self_type.into());
                let of_trait = node.qualifier.iter().filter_map(|of| of.of_trait);
                let qualifier = of_self.chain(of_trait.map(AnyTypeId::from));
                qualifier
                    .chain(arguments::any_types_in(&node.args))
                    .collect()
            }
            Self::Reference(node) => vec![node.referenced.into()],
            Self::Slice(node) => vec![node.element.into()],
            Self::Array(node) => vec![node.element.into()],
            Self::Tuple(node) => all(&node.elements),
            Self::Function(node) => {
                let mut ids = all(&node.parameters);
                ids.extend(node.return_type.map(AnyTypeId::from));
                ids
            }
            Self::Never(_) | Self::Inferred(_) | Self::Macro(_) => Vec::new(),
            Self::RawPointer(node) => vec![node.pointee.into()],
            Self::TraitObject(node) => traits(&node.bounds),
            Self::ImplTrait(node) => traits(&node.bounds),
            Self::TraitRef(node) => arguments::any_types_in(&node.args).collect(),
            Self::Paren(node) => vec![node.inner.into()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::nodes::TypePlace;
    use ploke_core::{IdTrait, NodeId, PackagePath};
    use std::path::Path;
    use uuid::Uuid;

    fn node<S: TypeShape>(shape: S) -> TypeNodeOf<S> {
        let place = TypePlace {
            crate_namespace: Uuid::nil(),
            file: &PackagePath::new(Path::new("/p"), Path::new("/p/src/lib.rs")).unwrap(),
            owner: NodeId::Synthetic(Uuid::nil()),
        };
        TypeNodeOf::new(shape, &place)
    }

    #[test]
    fn erased_type_node_projects_refined_id() {
        let named = node(NamedType {
            path: vec!["Example".into()],
            args: Vec::new(),
            qualifier: None,
        });
        let id = named.id();

        assert_eq!(TypeNode::from(named).id(), AnyTypeId::from(id));
    }

    /// If this fails, stored types no longer match newly parsed ones. Change the number in `TypeIdInput` if that is
    /// meant, so that no old ID can come up again for something else.
    #[test]
    fn ids_stay_the_same() {
        let never = node(NeverType {}).id();
        let array = node(ArrayType {
            element: never.into(),
            length: "3".into(),
        });
        assert_eq!(
            never.uuid().to_string(),
            "cc10e1c1-954d-5822-879f-059bea65e7e0"
        );
        assert_eq!(
            array.id().uuid().to_string(),
            "eb2eeb12-c8d2-5aa5-bd7e-de9e7ca1338c"
        );

        // `dyn ?B + for<'x> I<'a, u8, { N + 1 }, X = u8, Y: B> + 's`
        let u8_type = node(NamedType {
            path: vec!["u8".into()],
            args: Vec::new(),
            qualifier: None,
        })
        .id();
        let bound_trait = node(TraitRef {
            path: vec!["B".into()],
            args: Vec::new(),
        })
        .id();
        let bound = |polarity, for_lifetimes, trait_ref: TraitRefId| Bound {
            is_tilde_const: false,
            polarity,
            for_lifetimes,
            trait_ref: trait_ref.into(),
        };
        let impl_bound = node(ImplTraitType {
            bounds: vec![bound(Polarity::Positive, Vec::new(), bound_trait)],
            lifetimes: Vec::new(),
            captures: None,
        })
        .id();
        let assoc = |name: &str, value| GenericArg::Assoc {
            name: name.into(),
            own_args: None,
            value,
        };
        let args = vec![
            GenericArg::Lifetime("a".into()),
            GenericArg::Type(u8_type.into()),
            GenericArg::Const("{ N + 1 }".into()),
            assoc("X", AssocValue::Type(u8_type.into())),
            assoc("Y", AssocValue::Bounds(impl_bound)),
        ];
        let with_args = node(TraitRef {
            path: vec!["I".into()],
            args: vec![SegmentArgs {
                segment: 0,
                args: GenericArgs::Angle(args),
            }],
        })
        .id();
        let object = node(TraitObjectType {
            dyn_token: true,
            bounds: vec![
                bound(Polarity::Maybe, Vec::new(), bound_trait),
                bound(Polarity::Positive, vec!["x".into()], with_args),
            ],
            lifetimes: vec!["s".into()],
        });
        // Worked out by a script that shares no code with ploke
        for (id, expected) in [
            (
                AnyTypeId::from(u8_type),
                "8e0e4600-40d7-5749-8ec0-1be725812659",
            ),
            (bound_trait.into(), "c4bf5e34-386e-5a82-88cf-ec64f7f00d12"),
            (impl_bound.into(), "d868cb34-fd28-5968-b2d1-2ed9995494c5"),
            (with_args.into(), "f5c4cdd9-abda-5cee-be3b-0663a040116a"),
            (object.id().into(), "5317f5f2-a7bf-5427-9e59-42e9979ca974"),
        ] {
            assert_eq!(id.uuid().to_string(), expected);
        }
    }
}
