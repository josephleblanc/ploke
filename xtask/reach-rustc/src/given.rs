//! What a piece of code can be handed. Whoever makes a function value or a `dyn` is charged with all that it runs. So the only values that
//! need a guess are those that a piece got from somebody else: through its parameters, through a global, or from an entry point. All of
//! these have a type, and the type says what can be in there.

use rustc_data_structures::fx::{FxIndexMap as HashMap, FxIndexSet as HashSet};
use std::rc::Rc;

use rustc_hir::def::DefKind;
use rustc_middle::mir::Mutability;
use rustc_middle::ty::{self, InstanceKind, Ty, TyCtxt, TypeVisitableExt, TypingEnv};
use rustc_span::def_id::DefId;

use crate::collect::{Item, Shape, env_of, shape_of};

/// What can stand in a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key<'tcx> {
    /// A `dyn` of this trait, with its methods.
    Dyn(DefId),
    /// The end of one.
    Drop(Option<DefId>),
    Pointer(Shape<'tcx>),
}

/// A call whose target stands in a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Site<'tcx> {
    Dyn {
        of: DefId,
        method: DefId,
        args: ty::GenericArgs<'tcx>,
    },
    Drop(Option<DefId>),
    Pointer(Shape<'tcx>),
    /// A question for the true type behind a `dyn` of this trait. After it, anything can come out.
    Peek(DefId),
}

#[derive(Debug, Default, Clone)]
pub struct Kinds<'tcx> {
    pub all: HashSet<Key<'tcx>>,
    /// More than the types say.
    pub is_everything: bool,
}

pub struct Types<'tcx> {
    tcx: TyCtxt<'tcx>,
    /// The bodies of `async fn` that are entry points. Whoever has one can only run it, and gets its result.
    pub closed: HashSet<DefId>,
    known: HashMap<(Ty<'tcx>, Way, Option<DefId>), Rc<Kinds<'tcx>>>,
}

/// No type of ploke comes near it.
const MOST: usize = 50_000;

impl<'tcx> Types<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>) -> Self {
        Self {
            tcx,
            closed: HashSet::default(),
            known: HashMap::default(),
        }
    }

    /// All values that this function is started with.
    pub fn handed(&mut self, item: Item<'tcx>) -> Kinds<'tcx> {
        self.of_call(item, Way::In)
    }

    /// All that somebody gets who calls this function: its result, and what it can put into what it is given.
    pub fn handed_back(&mut self, item: Item<'tcx>) -> Kinds<'tcx> {
        self.of_call(item, Way::Out)
    }

    fn of_call(&mut self, item: Item<'tcx>, way: Way) -> Kinds<'tcx> {
        let tcx = self.tcx;
        let unknown = Kinds {
            is_everything: true,
            ..Kinds::default()
        };
        let Item::Fn { instance, within } = item else {
            return unknown;
        };
        // The functions behind a `Waker` get a pointer to nothing in particular, and know from their own types what it is.
        let mut types: Vec<_> = instance.args.types().map(|ty| (ty, way)).collect();
        if matches!(instance.def, InstanceKind::Item(_)) {
            let ty = tcx
                .type_of(instance.def_id())
                .instantiate(tcx, instance.args);
            let Ok(ty) = tcx.try_normalize_erasing_regions(env_of(tcx, within), ty) else {
                return unknown;
            };
            match *ty.kind() {
                ty::FnDef(..) => types.extend(signature(tcx, ty.fn_sig(tcx), way)),
                ty::Closure(_, args) => {
                    types.push((args.as_closure().tupled_upvars_ty(), way));
                    types.extend(signature(tcx, args.as_closure().sig(), way));
                }
                ty::CoroutineClosure(_, args) => types.extend(args.types().map(|ty| (ty, way))),
                ty::Coroutine(_, args) => {
                    let args = args.as_coroutine();
                    types.extend([(args.tupled_upvars_ty(), way), (args.resume_ty(), way)]);
                    if way == Way::Out {
                        types.extend([(args.return_ty(), Way::In), (args.yield_ty(), Way::In)]);
                    }
                }
                _ => return unknown,
            }
        }
        // Without such types, nobody knows.
        let is_blank = |ty: Ty<'tcx>| matches!(*ty.kind(), ty::RawPtr(to, _) if to.is_unit() || to.is_c_void(tcx));
        let is_lost =
            instance.args.types().next().is_none() && types.iter().any(|(ty, _)| is_blank(*ty));
        let mut kinds = Kinds {
            is_everything: is_lost,
            ..Kinds::default()
        };
        for (ty, way) in types {
            let one = self.look(ty, way, within);
            kinds.all.extend(&one.all);
            kinds.is_everything |= one.is_everything;
        }
        kinds
    }

    /// All that comes from a place of this type.
    pub fn of(&mut self, ty: Ty<'tcx>) -> Rc<Kinds<'tcx>> {
        self.look(ty, Way::In, None)
    }

    fn look(&mut self, ty: Ty<'tcx>, way: Way, within: Option<DefId>) -> Rc<Kinds<'tcx>> {
        let ty = self.tcx.erase_and_anonymize_regions(ty);
        let within = if ty.has_param() { within } else { None };
        if let Some(known) = self.known.get(&(ty, way, within)) {
            return known.clone();
        }
        let kinds = Rc::new(look(
            self.tcx,
            (ty, way),
            env_of(self.tcx, within),
            &self.closed,
        ));
        self.known.insert((ty, way, within), kinds.clone());
        kinds
    }
}

/// What goes in at a call that we get (`In`), or what comes back from one that we make (`Out`).
fn signature<'tcx>(tcx: TyCtxt<'tcx>, sig: ty::PolyFnSig<'tcx>, way: Way) -> Vec<(Ty<'tcx>, Way)> {
    let shape = shape_of(tcx, sig.map_bound(|sig| sig.inputs_and_output));
    let mut all: Vec<_> = shape.iter().map(|ty| (ty, way)).collect();
    let result = all.last_mut().expect("a result");
    // The result goes the other way than the parameters.
    result.1 = if way == Way::In { Way::Out } else { Way::In };
    all
}

/// Which way values go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Way {
    /// Somebody else gives us such a value.
    In,
    /// We give one away. What comes back is what the other side can put into it.
    Out,
}

fn look<'tcx>(
    tcx: TyCtxt<'tcx>,
    asked: (Ty<'tcx>, Way),
    env: TypingEnv<'tcx>,
    closed: &HashSet<DefId>,
) -> Kinds<'tcx> {
    use Way::In;
    let mut kinds = Kinds::default();
    let mut seen = HashSet::default();
    let mut left = vec![asked];
    while let Some((ty, way)) = left.pop() {
        // `In` looks at more than `Out`.
        if seen.contains(&(ty, In)) || !seen.insert((ty, way)) {
            continue;
        }
        if seen.len() > MOST {
            kinds.is_everything = true;
            break;
        }
        match *ty.kind() {
            ty::Adt(of, args) => {
                // A `Cell` or a `Mutex` can be filled by everybody who sees it.
                let way = if of.is_unsafe_cell() { In } else { way };
                for field in of.all_fields() {
                    match tcx.try_normalize_erasing_regions(env, field.ty(tcx, args)) {
                        Ok(ty) => left.push((ty, way)),
                        // `<T as Trait>::Out`: who fills in the `T` is charged.
                        Err(_) if args.has_param() => {}
                        Err(_) => kinds.is_everything = true,
                    }
                }
                // A `Vec<T>` and the like keep a `T` that no field shows.
                left.extend(args.types().map(|ty| (ty, way)));
            }
            ty::Ref(_, ty, change) | ty::RawPtr(ty, change) => {
                left.push((ty, if change.is_mut() { In } else { way }))
            }
            ty::Slice(ty) | ty::Array(ty, _) | ty::Pat(ty, _) => left.push((ty, way)),
            ty::Tuple(all) => left.extend(all.iter().map(|ty| (ty, way))),
            ty::FnPtr(sig, _) => {
                let shape = shape_of(tcx, sig.map_bound(|sig| sig.inputs_and_output));
                if way == In {
                    kinds.all.insert(Key::Pointer(shape));
                }
                left.extend(call(shape, way));
            }
            ty::Closure(_, args) => left.push((args.as_closure().tupled_upvars_ty(), way)),
            ty::CoroutineClosure(_, args) => {
                left.push((args.as_coroutine_closure().tupled_upvars_ty(), way))
            }
            ty::Coroutine(id, args) if closed.contains(&id) => {
                left.push((args.as_coroutine().return_ty(), way))
            }
            ty::Coroutine(id, args) => {
                left.push((args.as_coroutine().tupled_upvars_ty(), way));
                // The variables that it keeps while it waits.
                let layout = tcx.mir_coroutine_witnesses(id);
                for field in layout.iter().flat_map(|layout| &layout.field_tys) {
                    let ty = ty::EarlyBinder::bind(tcx, field.ty).instantiate(tcx, args);
                    match tcx.try_normalize_erasing_regions(env, ty) {
                        Ok(ty) => left.push((ty, way)),
                        Err(_) if args.has_param() => {}
                        Err(_) => kinds.is_everything = true,
                    }
                }
            }
            ty::Dynamic(traits, ..) => {
                if way == In {
                    kinds.all.insert(Key::Drop(None));
                }
                let Some(principal) = traits.principal() else {
                    continue;
                };
                // `dyn Iterator<Item = Box<dyn Tool>>`
                for bound in traits.projection_bounds() {
                    let term = tcx
                        .instantiate_bound_regions_with_erased(bound)
                        .term
                        .as_type();
                    left.extend(term.map(|ty| (ty, way)));
                }
                for one in ty::elaborate::supertraits(tcx, principal.with_self_ty(tcx, ty)) {
                    let of = tcx.erase_and_anonymize_regions(
                        tcx.instantiate_bound_regions_with_erased(one),
                    );
                    if way == In {
                        kinds
                            .all
                            .extend([Key::Dyn(of.def_id), Key::Drop(Some(of.def_id))]);
                    }
                    for &method in tcx.own_existential_vtable_entries(of.def_id) {
                        let args =
                            ty::GenericArgs::for_item(tcx, method, |param, _| match param.kind {
                                ty::GenericParamDefKind::Lifetime => tcx.lifetimes.re_erased.into(),
                                _ => of.args[param.index as usize],
                            });
                        let sig = tcx.fn_sig(method).instantiate(tcx, args).skip_norm_wip();
                        for (ty, way) in call(
                            shape_of(tcx, sig.map_bound(|sig| sig.inputs_and_output)),
                            way,
                        ) {
                            let is_open = ty.has_param();
                            match tcx
                                .try_normalize_erasing_regions(env, ty::Unnormalized::new_wip(ty))
                            {
                                Ok(ty) => left.push((ty, way)),
                                Err(_) if is_open => {}
                                Err(_) => kinds.is_everything = true,
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    kinds
}

/// A function that we are given takes what we have and gives its result. For one that we give away it is the other way round.
fn call<'tcx>(shape: Shape<'tcx>, way: Way) -> impl Iterator<Item = (Ty<'tcx>, Way)> {
    let (takes, gives) = if way == Way::In {
        (Way::Out, Way::In)
    } else {
        (Way::In, Way::Out)
    };
    shape
        .iter()
        .enumerate()
        .map(move |(at, ty)| (ty, if at + 1 == shape.len() { gives } else { takes }))
}

/// The type of a global that can change while the program runs. Any other has only what stands in the source, and that is read there.
pub fn type_of_open_static<'tcx>(tcx: TyCtxt<'tcx>, id: DefId) -> Option<Ty<'tcx>> {
    let is_nested = |id| matches!(tcx.def_kind(id), DefKind::Static { nested: true, .. });
    let is_mutable = |id| {
        matches!(
            tcx.def_kind(id),
            DefKind::Static {
                mutability: Mutability::Mut,
                ..
            }
        )
    };
    // `static A: &Mutex<B> = &Mutex::new(..)` makes a second one without a name or a type, for what stands behind the `&`.
    let named = if is_nested(id) { tcx.parent(id) } else { id };
    let ty =
        tcx.erase_and_anonymize_regions(tcx.type_of(named).instantiate_identity().skip_norm_wip());
    let is_open = is_mutable(id)
        || tcx.is_foreign_item(id)
        || !is_nested(id) && !ty.is_freeze(tcx, TypingEnv::fully_monomorphized());
    is_open.then_some(ty)
}
