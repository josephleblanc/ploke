//! What runs where a value of a type is dropped: its own `Drop`, and then that of each thing in it.
//!
//! A value can also hold what its type does not show: `Box<dyn Shape>`, `T`, a future. Then the answer has a gap that names
//! this type, and is never "nothing runs". See `design-runs-compared.md`.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock},
};

use ploke_core::Answer;

use super::{
    CodeSite, ImplKey, Impls, counts,
    handed::{Running, method_of_std},
    known::StdItem,
    lives::Lives,
    methods::Method,
    operation::{opened, without_vars},
    solve::{AssocValue, Eval, MAX_SIZE, Numbers, Solver, has_end, is_same_everywhere},
    std_runs::StdRun,
    ty::{Arg, Const, Doubt, Goal, OpaqueId, StdId, TraitKey, TraitRef, Ty, TypeKey},
};
use crate::{
    error::SynParserError,
    parser::nodes::{OrdinaryTypeDefId, TypeDefNode},
};

type Found<T> = Result<T, SynParserError>;

/// What runs when a value of a type is dropped. That of a large type is long, and much code has such a value.
pub type Drops = Arc<Answer<Vec<Method>, Doubt>>;

/// Those that are the same in all code, as in `solve::Shared`.
pub(super) type Shared = RwLock<HashMap<Ty, Drops>>;

/// The most types that one can hold.
const MOST: usize = 2000;

/// They have a value in them, or its type, and never drop it.
const HOLD_NOTHING: [&str; 3] = [
    "marker::PhantomData",
    "mem::ManuallyDrop",
    "mem::MaybeUninit",
];

/// What they drop is behind a pointer to code that only the value knows: `Wake for Lamp` runs through a `Waker`.
const HIDE: [&str; 1] = ["task::Waker"];

impl<'a> Impls<'a> {
    /// What runs if a value of type `ty` is dropped. `All` with nothing in it says that nothing runs. Of the `Drop` of a type
    /// of another package, such as `tempfile::TempDir`, which removes a folder, only the package is known here.
    pub fn drops(&self, site: &CodeSite<'a>, ty: &Ty) -> Found<Answer<Vec<Method>, Doubt>> {
        counts::count(counts::counter(9));
        let mut solver = Solver::new(self, site.known());
        Ok(Answer::clone(&*self.drops_of(&mut solver, ty)?))
    }

    /// The same among the unknowns of `solver`.
    pub(super) fn drops_of(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<Drops> {
        let ty = &solver.resolve(ty);
        let is_shared = solver.is_general && is_same_everywhere(ty);
        if is_shared {
            let drops = self.drops.read().expect("no panic");
            if let Some(known) = drops.get(ty) {
                counts::count(counts::counter(10));
                return Ok(known.clone());
            }
        }
        let (methods, gaps) = opened(self.drops_in(solver, ty)?);
        let is_whole = has_end(&gaps);
        let methods = methods.into_iter().map(without_vars).collect();
        let found = Arc::new(self.as_far_as_known(Answer::new(methods, gaps)));
        if is_shared && is_whole {
            let mut drops = self.drops.write().expect("no panic");
            drops.insert(ty.clone(), found.clone());
        }
        Ok(found)
    }

    /// The same among the unknowns of `solver`, which stay as they are.
    pub(super) fn drops_in(
        &self,
        solver: &mut Solver<'_, 'a>,
        ty: &Ty,
    ) -> Found<Answer<Vec<Method>, Doubt>> {
        let mut running = Running::default();
        let mut seen = HashSet::new();
        let mut next = vec![ty.clone()];
        while let Some(ty) = next.pop() {
            let ty = solver.normal(&ty)?;
            if !seen.insert(ty.clone()) {
                continue;
            }
            if seen.len() > MOST || ty.size() > MAX_SIZE {
                running.doubt([Doubt::TooDeep]);
                break;
            }
            match &ty {
                Ty::Builtin(_)
                | Ty::Never
                | Ty::Reference(..)
                | Ty::Pointer(..)
                | Ty::Function { .. } => {}
                Ty::Array(_, Const::Value(length)) if length.is_zero() => {}
                Ty::Array(inner, _) | Ty::Slice(inner) => next.push((**inner).clone()),
                Ty::Tuple(parts) => next.extend(parts.iter().cloned()),
                // What an `async` block keeps while it waits is a value in the code of its owner, which has it in its own list.
                Ty::Code(own) => next.extend(own.held().cloned()),
                // rustc has looked at each field, also those of other packages: `struct NodeId(Uuid)`.
                Ty::Item(TypeKey::Own(_), _) if self.is_copy(solver, &ty)? => {}
                Ty::Item(TypeKey::Own(id), args) => {
                    self.own_drop(*id, &mut running);
                    if !matches!(self.links.def(*id)?, TypeDefNode::Union(_)) {
                        next.extend(self.parts_of(*id, args)?);
                    }
                }
                Ty::Item(TypeKey::Std(id), args) => {
                    self.drop_of_std(solver, *id, args, &mut next, &mut running)?;
                }
                Ty::Open(id) => running.doubt([Doubt::Type(*id)]),
                Ty::Assoc(of) => match solver.value_of(of)? {
                    AssocValue::Unknown(doubts) => running.doubt(doubts),
                    AssocValue::None => running.doubt([Doubt::NothingFits]),
                    AssocValue::Known(_) | AssocValue::Fixed => {
                        self.unless_copy(solver, ty, &mut running)?;
                    }
                },
                Ty::Param(_) | Ty::Opaque(OpaqueId::Written(_) | OpaqueId::Std(_), _) => {
                    self.unless_copy(solver, ty, &mut running)?;
                }
                Ty::Var(_)
                | Ty::Object(_)
                | Ty::Outside { .. }
                | Ty::Opaque(OpaqueId::Async(_), _) => running.doubt([Doubt::Dropped(ty)]),
            }
        }
        Ok(Answer::new(running.methods, running.gaps))
    }

    /// A type with `Copy` has no `Drop`, and holds nothing that has one.
    fn is_copy(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<bool> {
        let copy = TraitRef {
            key: self.trait_of_std("marker", "Copy"),
            args: Vec::new(),
            lives: Lives::NONE,
        };
        let mark = solver.mark();
        let is_copy = solver.prove(vec![Goal::Has(ty.clone(), copy)])? == Eval::Yes;
        solver.undo(mark);
        Ok(is_copy)
    }

    fn unless_copy(&self, solver: &mut Solver<'_, 'a>, ty: Ty, running: &mut Running) -> Found<()> {
        if !self.is_copy(solver, &ty)? {
            running.doubt([Doubt::Dropped(ty)]);
        }
        Ok(())
    }

    /// The `Drop` of a type of the package. Rust allows just one for all `Lamp<_>`, so the arguments do not matter.
    fn own_drop(&self, id: OrdinaryTypeDefId, running: &mut Running) {
        let mut has_one = false;
        for def in self.own_of_trait(&self.trait_of_std("ops", "Drop")) {
            let ImplKey::Own(of) = def.key else {
                continue;
            };
            let is_about = match &def.self_type {
                Ty::Item(TypeKey::Own(own), _) => *own == id,
                Ty::Open(_) => {
                    running.doubt([Doubt::Dropped(def.self_type.clone())]);
                    false
                }
                _ => false,
            };
            let of_trait = def.of_trait.as_ref().map(|of_trait| &of_trait.key);
            let is_open = !matches!(of_trait, Some(TraitKey::Std(_)));
            // `other::Release` can be another name of `Drop`, but only if it has that method.
            let has_drop = || {
                let mut methods = self.links.impl_nodes[&of].methods.iter();
                methods.any(|method| method.name == "drop")
                    || self.unread.in_impls.contains_key(&of)
            };
            if !is_about || is_open && !has_drop() {
                continue;
            }
            self.all_of(of, &["std", "ops", "Drop"].map(str::to_string), running);
            match of_trait {
                Some(of_trait) if is_open => running.doubt([Doubt::ForeignTrait(of_trait.clone())]),
                _ => has_one = true,
            }
        }
        // An attribute can also change the fields.
        let drop = self.trait_of_std("ops", "Drop");
        running.doubt(self.macros_on(id, &drop).map(Doubt::Macro));
        if !has_one {
            let of_trait = TraitRef {
                key: self.trait_of_std("ops", "Drop"),
                args: Vec::new(),
                lives: Lives::NONE,
            };
            let ty = Ty::Item(TypeKey::Own(id), Vec::new());
            running.doubt(self.hidden_impl((&ty, &of_trait), &Numbers::new()));
        }
    }

    /// Code of `std` knows our types only as its parameters. So its `Drop` can run what it asks of them, and drop them.
    fn drop_of_std(
        &self,
        solver: &mut Solver<'_, 'a>,
        id: StdId,
        args: &[Arg],
        next: &mut Vec<Ty>,
        running: &mut Running,
    ) -> Found<()> {
        let of = self.links.known.type_of(id);
        if HOLD_NOTHING.contains(&of.std_path()) {
            return Ok(());
        }
        let ty = Ty::Item(TypeKey::Std(id), args.to_vec());
        if HIDE.contains(&of.std_path()) {
            running.doubt([Doubt::Dropped(ty.clone())]);
            if !self.lists_runs() {
                return Ok(());
            }
        }
        let parts = of.parts_with(args);
        let of_trait = TraitRef {
            key: self.trait_of_std("ops", "Drop"),
            args: Vec::new(),
            lives: Lives::NONE,
        };
        for def in self.of_trait(&of_trait.key, &ty) {
            let ImplKey::Std(key) = def.key else {
                continue;
            };
            if let Some((_, asks)) = solver.fit(def, &ty, &of_trait)? {
                running.add([method_of_std("ops::Drop", "drop", self.runs_outside(key))]);
                if self.lists_runs() {
                    running.add([StdRun::One(StdItem::OfImpl(key, 0)).as_method()]);
                }
                // `io::Error` and `Waker` hold their value behind a pointer that does not say what it is.
                let mut is_pointer = |part: &Ty| match part {
                    Ty::Pointer(..) => true,
                    Ty::Item(TypeKey::Std(id), _) => {
                        self.links.known.type_of(*id).std_path() == "ptr::NonNull"
                    }
                    _ => false,
                };
                if args.is_empty() && parts.iter().any(|part| part.any(&mut is_pointer)) {
                    running.doubt([Doubt::Dropped(ty.clone())]);
                }
                self.through(solver, asks, running)?;
                next.append(&mut running.made);
                next.extend(args.iter().filter_map(|arg| match arg {
                    Arg::Type(ty) => Some(ty.clone()),
                    Arg::Open(id) => Some(Ty::Open(*id)),
                    Arg::Const(_) => None,
                }));
            }
        }
        if !of.is_union {
            next.extend(parts);
        }
        Ok(())
    }

    pub(super) fn trait_of_std(&self, module: &str, name: &str) -> TraitKey {
        let path = ["std", module, name].map(str::to_string);
        let id = self.links.known.trait_at(&path);
        TraitKey::Std(id.unwrap_or_else(|| panic!("`std_items.rs` has no `{module}::{name}`")))
    }
}
