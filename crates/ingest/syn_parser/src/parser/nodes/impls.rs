use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use crate::parser::types::{GenericParamNode, WherePredicate};
use derive_test_helpers::ExpectedData;
use ploke_mbe::STANDARD_RELEASE;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Impl Node ---

// Removed the macro invocation for ImplNodeInfo

/// Whose code a `#[derive(..)]` puts into its impls.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum DerivedBy {
    /// One of `std`: rustc makes the same for every type.
    Compiler(DerivedCode),
    /// A procedural macro, and a build has recorded what it made here. That is read like all other code.
    Recorded,
    /// A procedural macro. The headers of its impls are known from its rules, and what its methods run is not.
    Package,
}

/// Whether it is known what the methods of a derive of `std` run.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum DerivedCode {
    /// Their code is read like all other code.
    Known,
    /// The last build was not with the release of rustc whose derives `ploke_mbe` knows, or there was none.
    OtherCompiler,
    /// `Clone` is another one beside `Copy`, and `PartialOrd` beside `Ord`. Some derive of the item is not known, and can be
    /// that one.
    OtherDerive,
    /// `fmt` hands the fields over as `&dyn Debug`, and nothing says yet what then runs. The code alone would look as if it
    /// named all.
    HandsOver,
}

impl DerivedCode {
    /// The text of the gap. `None` if there is none.
    pub fn why_unknown(self) -> Option<String> {
        Some(match self {
            Self::Known => return None,
            // The release that it has to be, and not the one of the last build: a build with a third one changes nothing
            // else, so the package is not parsed again, and that text would be wrong.
            Self::OtherCompiler => {
                format!("the last build was not with rustc {STANDARD_RELEASE}")
            }
            Self::OtherDerive => "another derive on the item is not known".to_string(),
            Self::HandsOver => "it hands the fields over as `&dyn Debug`".to_string(),
        })
    }
}

// Represents an implementation block
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct ImplNode {
    #[expected(skip = "made again from the header of the impl, and used to find the node")]
    pub id: ImplNodeId, // Use typed ID
    #[expected(skip = "checked in type_relations_v2")]
    pub self_type: OrdinaryTypeUseId,
    #[expected(text)]
    pub span: ItemSpan,
    #[expected(has_trait: bool = Option::is_some)]
    pub trait_type: Option<TraitTypeUseId>,
    /// `impl !Send for X`, which says that `X` never has the trait.
    #[expected(skip = "checked in `a_negative_impl_is_not_an_impl_of_the_trait`")]
    pub is_negative: bool,
    /// `unsafe impl Tr for X`.
    pub is_unsafe: bool,
    /// `None` for an impl that is written, or that a `macro_rules!` macro made.
    #[expected(skip = "checked in `the_derives_of_serde_and_thiserror_are_made_by_their_rules`")]
    pub derived_by: Option<DerivedBy>,
    #[expected(methods: Vec<String> = expected::method_names)]
    pub methods: Vec<MethodNode>, // Changed from FunctionNode
    #[expected(assoc_consts: Vec<String> = expected::const_names)]
    pub assoc_consts: Vec<AssocConstNode>,
    #[expected(assoc_types: Vec<String> = expected::type_names)]
    pub assoc_types: Vec<AssocTypeNode>,
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(where_bounds: Vec<usize> = expected::bound_counts)]
    pub where_predicates: Vec<WherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub cfgs: Vec<String>,
}

impl ImplNode {
    /// Returns the typed ID for this impl node.
    pub fn impl_id(&self) -> ImplNodeId {
        self.id
    }

    pub fn id(&self) -> ImplNodeId {
        self.id
    }

    pub fn self_type(&self) -> OrdinaryTypeUseId {
        self.self_type
    }

    pub fn span(&self) -> ItemSpan {
        self.span
    }

    pub fn trait_type(&self) -> Option<TraitTypeUseId> {
        self.trait_type
    }

    pub fn methods(&self) -> &[MethodNode] {
        &self.methods
    }

    pub fn generic_params(&self) -> &[GenericParamNode] {
        &self.generic_params
    }

    pub fn cfgs(&self) -> &[String] {
        &self.cfgs
    }

    pub fn cfgs_str_iter(&self) -> impl Iterator<Item = &str> {
        self.cfgs().iter().map(|c| c.as_str())
    }

    /// The methods, consts and types in the braces.
    pub fn associated_items(&self) -> impl Iterator<Item = &dyn GraphNode> {
        let methods = self.methods.iter().map(|n| n as &dyn GraphNode);
        let consts = self.assoc_consts.iter().map(|n| n as &dyn GraphNode);
        let types = self.assoc_types.iter().map(|n| n as &dyn GraphNode);
        methods.chain(consts).chain(types)
    }
}

impl GraphNode for ImplNode {
    fn visibility(&self) -> &VisibilityKind {
        &VisibilityKind::Public // Impls don't have inherent visibility in the same way items do
    }

    fn name(&self) -> &str {
        // Placeholder
        // TODO: Think through this and improve it
        "impl block"
    }

    fn any_id(&self) -> AnyNodeId {
        self.id.into() // Return base NodeId
    }
    fn cfgs(&self) -> &[String] {
        &self.cfgs
    }

    fn as_impl(&self) -> Option<&ImplNode> {
        Some(self)
    }
}
