//! What one body can run. This follows `MirUsedCollector` of rustc (`rustc_monomorphize/src/collector.rs`), which finds all that has to be
//! compiled, with three differences:
//!
//! - It says how a function is used: called, or only handed on as a value.
//! - It keeps calls that rustc leaves to the running program: through `dyn`, and through a pointer to a function.
//! - It also reads generic code whose types nobody has filled in.
//!
//! Nothing here goes through a stored result of rustc: with one, the second run of a build saw less than the first.

use rustc_attr_ir::lang_items::LangItem;
use rustc_hir::def::DefKind;
use rustc_middle::mir::interpret::{AllocId, GlobalAlloc, Scalar};
use rustc_middle::mir::visit::Visitor;
use rustc_middle::mir::{self, Body, Location, traversal};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::{
    self, Instance, InstanceKind, ShimKind, Ty, TyCtxt, TypeFoldable, TypeVisitableExt, TypingEnv,
};
use rustc_span::def_id::DefId;
use rustc_span::{DUMMY_SP, Span};

/// Code with its types. `within` is the generic function whose parameters are still open in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item<'tcx> {
    Fn {
        instance: Instance<'tcx>,
        within: Option<DefId>,
    },
    Static(DefId),
}

/// The parameters and the result of a function pointer, without lifetimes.
pub type Shape<'tcx> = &'tcx ty::List<Ty<'tcx>>;

#[derive(Debug, Clone, Copy)]
pub enum Use<'tcx> {
    /// It runs.
    Call(Item<'tcx>),
    /// It runs, and the code does not say which one: it is a method of a value whose type is open there, as `f()` with an `F: Fn()`.
    /// Somebody else made that value.
    CallBack(Item<'tcx>),
    /// A method of a trait that the code names, whichever one runs.
    Named(DefId),
    /// Its address is taken, or it is a method of a value that becomes `dyn`. Whoever gets the value can run it.
    Given(Item<'tcx>),
    /// A function in a pointer of this shape, for [`Use::Pointer`].
    Shaped(Item<'tcx>, Shape<'tcx>),
    /// `transmute` to a pointer of the second shape, from one of the first or from something that was no such pointer.
    Turned(Option<Shape<'tcx>>, Shape<'tcx>),
    /// The method `method` of a value that became `dyn`, for [`Use::Dyn`].
    Behind {
        item: Item<'tcx>,
        method: DefId,
        args: ty::GenericArgs<'tcx>,
    },
    /// The end of a value that became `dyn` of this trait, for [`Use::DropDyn`].
    DropBehind(Item<'tcx>, Option<DefId>),
    /// `x.method()` on a `dyn`.
    Dyn {
        method: DefId,
        args: ty::GenericArgs<'tcx>,
    },
    /// A `dyn` of this trait ends.
    DropDyn(Option<DefId>),
    /// A call of a function pointer.
    Pointer(Shape<'tcx>),
    /// A C function, or a function of the compiler. `syscall` comes with its number.
    Foreign(DefId, Option<u128>),
    /// The one who fills in the types decides. If a method is asked for, it is this one of a trait.
    Caller(Option<DefId>),
    Panics,
    Assembly,
    /// Not understood. Never "nothing".
    Unknown(&'static str),
}

pub struct Used<'tcx> {
    pub what: Use<'tcx>,
    pub span: Span,
}

pub fn env_of<'tcx>(tcx: TyCtxt<'tcx>, within: Option<DefId>) -> TypingEnv<'tcx> {
    match within {
        None => TypingEnv::fully_monomorphized(),
        Some(id) => TypingEnv::post_analysis(tcx, id),
    }
}

pub fn has_body(tcx: TyCtxt<'_>, id: DefId) -> bool {
    match tcx.def_kind(id) {
        DefKind::Ctor(..) => true,
        _ => !tcx.is_foreign_item(id) && tcx.is_mir_available(id),
    }
}

struct Reader<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    body: &'a Body<'tcx>,
    instance: Instance<'tcx>,
    within: Option<DefId>,
    env: TypingEnv<'tcx>,
    out: Vec<Used<'tcx>>,
}

pub fn uses_of<'tcx>(tcx: TyCtxt<'tcx>, item: Item<'tcx>) -> Vec<Used<'tcx>> {
    let mut out = Vec::new();
    match item {
        Item::Static(id) => {
            if tcx.is_foreign_item(id) {
                return out;
            }
            match tcx.eval_static_initializer(id) {
                Ok(alloc) => {
                    let mut maker = Maker {
                        tcx,
                        env: env_of(tcx, None),
                        within: None,
                        span: DUMMY_SP,
                        out: &mut out,
                    };
                    let mut seen = Vec::new();
                    for one in alloc.inner().provenance().ptrs().values() {
                        maker.alloc(one.alloc_id(), &mut seen);
                    }
                }
                Err(_) => out.push(Used {
                    what: Use::Unknown("a static without a value"),
                    span: tcx.def_span(id),
                }),
            }
        }
        Item::Fn { instance, within } => {
            let env = env_of(tcx, within);
            let made;
            let (body, instance) = match instance.def {
                // rustc makes this body only for types without open parameters.
                InstanceKind::Shim(ShimKind::DropGlue(def, Some(ty))) if ty.has_param() => {
                    match *ty.kind() {
                        ty::Coroutine(id, args) => {
                            let Some(body) = tcx.optimized_mir(id).coroutine_drop() else {
                                return out;
                            };
                            (
                                body,
                                Instance {
                                    def: InstanceKind::Item(id),
                                    args,
                                },
                            )
                        }
                        _ => {
                            made = rustc_mir_transform::build_drop_shim(tcx, def, Some(ty), env);
                            (&made, instance)
                        }
                    }
                }
                _ => (tcx.instance_mir(instance.def), instance),
            };
            let mut reader = Reader {
                tcx,
                body,
                instance,
                within,
                env,
                out,
            };
            if within.is_none() {
                for (block, data) in traversal::mono_reachable(body, tcx, instance) {
                    reader.visit_basic_block_data(block, data);
                }
            } else {
                for (block, data) in body.basic_blocks.iter_enumerated() {
                    reader.visit_basic_block_data(block, data);
                }
            }
            out = reader.out;
        }
    }
    out
}

impl<'tcx> Reader<'_, 'tcx> {
    fn filled<T: TypeFoldable<TyCtxt<'tcx>> + Clone>(&mut self, value: T, span: Span) -> Option<T> {
        let value = ty::EarlyBinder::bind(self.tcx, value);
        let filled = self
            .instance
            .try_instantiate_mir_and_normalize_erasing_regions(self.tcx, self.env, value);
        if filled.is_err() {
            self.push(Use::Unknown("a type that rustc cannot work out"), span);
        }
        filled.ok()
    }

    fn push(&mut self, what: Use<'tcx>, span: Span) {
        self.out.push(Used { what, span });
    }

    fn maker(&mut self, span: Span) -> Maker<'_, 'tcx> {
        Maker {
            tcx: self.tcx,
            env: self.env,
            within: self.within,
            span,
            out: &mut self.out,
        }
    }

    fn call(
        &mut self,
        func: &mir::Operand<'tcx>,
        args: &[rustc_span::Spanned<mir::Operand<'tcx>>],
        span: Span,
    ) {
        let Some(ty) = self.filled(func.ty(self.body, self.tcx), span) else {
            return;
        };
        match *ty.kind() {
            ty::FnDef(id, of) => {
                let of = of.no_bound_vars().expect("a call has no open lifetimes");
                if self.tcx.is_foreign_item(id) {
                    let number = args.first().and_then(|one| self.number(&one.node));
                    return self.push(Use::Foreign(id, number), span);
                }
                let is_open = self.is_value_of_open_type(func, id);
                if self.tcx.trait_of_assoc(id).is_some() {
                    self.push(Use::Named(id), span);
                }
                self.maker(span).call(id, of, is_open);
            }
            ty::FnPtr(sig, _) => {
                let shape = shape_of(self.tcx, sig.map_bound(|sig| sig.inputs_and_output));
                self.push(Use::Pointer(shape), span);
            }
            _ => self.push(
                Use::Unknown("a call of something that is no function"),
                span,
            ),
        }
    }

    /// `x.method()` where the type of `x` is a parameter of this code.
    fn is_value_of_open_type(&self, func: &mir::Operand<'tcx>, id: DefId) -> bool {
        let tcx = self.tcx;
        let ty::FnDef(_, args) = *func.ty(self.body, tcx).kind() else {
            return false;
        };
        // `T::default()` makes a value, so nobody else did.
        let takes_value = tcx.trait_of_assoc(id).is_some() && tcx.associated_item(id).is_method();
        takes_value
            && args
                .skip_binder()
                .types()
                .next()
                .is_some_and(|own| own.has_param())
    }

    /// The value of a number that is written there, also through one local variable or cast.
    fn number(&self, operand: &mir::Operand<'tcx>) -> Option<u128> {
        let constant = match operand {
            mir::Operand::Constant(constant) => constant,
            mir::Operand::Copy(place) | mir::Operand::Move(place) => {
                let local = place.as_local()?;
                let mut written = self
                    .body
                    .basic_blocks
                    .iter()
                    .flat_map(|block| &block.statements)
                    .filter_map(|one| match &one.kind {
                        mir::StatementKind::Assign(assign)
                            if assign.0.as_local() == Some(local) =>
                        {
                            Some(&assign.1)
                        }
                        _ => None,
                    });
                let (value, None) = (written.next()?, written.next()) else {
                    return None;
                };
                match value {
                    mir::Rvalue::Use(operand, ..) | mir::Rvalue::Cast(_, operand, _) => {
                        match operand {
                            mir::Operand::Constant(constant) => constant,
                            _ => return None,
                        }
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        let scalar = constant.const_.try_eval_scalar_int(self.tcx, self.env)?;
        Some(scalar.to_bits_unchecked())
    }
}

/// The shape of a `fn(..)` or an `Option<fn(..)>`.
pub fn pointer_in<'tcx>(tcx: TyCtxt<'tcx>, ty: Ty<'tcx>) -> Option<Shape<'tcx>> {
    match *ty.kind() {
        ty::FnPtr(sig, _) => Some(shape_of(tcx, sig.map_bound(|sig| sig.inputs_and_output))),
        ty::Adt(of, args) if tcx.is_lang_item(of.did(), LangItem::Option) => {
            pointer_in(tcx, args.type_at(0))
        }
        _ => None,
    }
}

impl<'tcx> Visitor<'tcx> for Reader<'_, 'tcx> {
    fn visit_rvalue(&mut self, rvalue: &mir::Rvalue<'tcx>, location: Location) {
        let span = self.body.source_info(location).span;
        match rvalue {
            mir::Rvalue::Cast(mir::CastKind::PointerCoercion(how, _), operand, target) => {
                let source = operand.ty(self.body, self.tcx);
                if let (Some(source), Some(target)) =
                    (self.filled(source, span), self.filled(*target, span))
                {
                    self.maker(span).coerce(*how, source, target);
                }
            }
            mir::Rvalue::Cast(mir::CastKind::Transmute, operand, target) => {
                let source = operand.ty(self.body, self.tcx);
                if let (Some(source), Some(target)) =
                    (self.filled(source, span), self.filled(*target, span))
                    && let Some(to) = pointer_in(self.tcx, target)
                {
                    self.push(Use::Turned(pointer_in(self.tcx, source), to), span);
                }
            }
            mir::Rvalue::Aggregate(kind, _) => match **kind {
                mir::AggregateKind::Closure(id, args)
                | mir::AggregateKind::Coroutine(id, args)
                | mir::AggregateKind::CoroutineClosure(id, args) => {
                    if let Some(args) = self.filled(args, span) {
                        let item = self.maker(span).item(Instance::new_raw(id, args));
                        self.push(Use::Given(item), span);
                    }
                }
                _ => {}
            },
            mir::Rvalue::ThreadLocalRef(id) => self.push(Use::Given(Item::Static(*id)), span),
            _ => {}
        }
        self.super_rvalue(rvalue, location);
    }

    fn visit_const_operand(&mut self, constant: &mir::ConstOperand<'tcx>, location: Location) {
        let span = self.body.source_info(location).span;
        let Some(value) = self.filled(constant.const_, span) else {
            return;
        };
        self.maker(span).constant(value, constant.span);
    }

    fn visit_terminator(&mut self, terminator: &mir::Terminator<'tcx>, location: Location) {
        let span = self.body.source_info(location).span;
        match &terminator.kind {
            mir::TerminatorKind::Call { func, args, .. }
            | mir::TerminatorKind::TailCall { func, args, .. } => {
                self.call(func, args, span);
                // `const DOOR: fn() = door; DOOR()`: the function stands in the constant.
                if let mir::Operand::Constant(constant) = func
                    && !matches!(constant.const_.ty().kind(), ty::FnDef(..))
                {
                    self.visit_operand(func, location);
                }
                // The name of the callee is no value that is handed on. All else in the call can be.
                for one in args {
                    self.visit_operand(&one.node, location);
                }
                return;
            }
            mir::TerminatorKind::Drop { place, .. } => {
                if let Some(ty) = self.filled(place.ty(self.body, self.tcx).ty, span) {
                    self.maker(span).end_of(ty, false);
                }
            }
            mir::TerminatorKind::InlineAsm { operands, .. } => {
                self.push(Use::Assembly, span);
                for operand in operands {
                    match operand {
                        mir::InlineAsmOperand::SymFn { value } => {
                            self.visit_const_operand(value, location)
                        }
                        mir::InlineAsmOperand::SymStatic { def_id } => {
                            self.push(Use::Given(Item::Static(*def_id)), span)
                        }
                        _ => {}
                    }
                }
            }
            mir::TerminatorKind::Assert { .. } => self.push(Use::Panics, span),
            _ => {}
        }
        self.super_terminator(terminator, location);
    }
}

/// Finds what stands behind a type, a constant or a conversion.
struct Maker<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    env: TypingEnv<'tcx>,
    within: Option<DefId>,
    span: Span,
    out: &'a mut Vec<Used<'tcx>>,
}

impl<'tcx> Maker<'_, 'tcx> {
    fn push(&mut self, what: Use<'tcx>) {
        self.out.push(Used {
            what,
            span: self.span,
        });
    }

    fn item(&self, instance: Instance<'tcx>) -> Item<'tcx> {
        let within = if instance.has_param() {
            self.within
        } else {
            None
        };
        Item::Fn { instance, within }
    }

    fn resolve(&self, id: DefId, args: ty::GenericArgs<'tcx>) -> Option<Instance<'tcx>> {
        Instance::try_resolve(self.tcx, self.env, id, args)
            .ok()
            .flatten()
    }

    fn call(&mut self, id: DefId, args: ty::GenericArgs<'tcx>, is_open: bool) {
        match self.resolve(id, args) {
            Some(instance) => self.run(instance, is_open),
            // With all types filled in, rustc always finds one.
            None if args.has_param() => self.push(Use::Caller(Some(id))),
            None => self.push(Use::Unknown("a call that rustc cannot settle")),
        }
    }

    fn run(&mut self, instance: Instance<'tcx>, is_open: bool) {
        match instance.def {
            InstanceKind::Virtual(method, _) => {
                let of_trait = self.tcx.parent(method);
                let args = behind(self.tcx, self.env, of_trait, instance.args);
                self.push(Use::Dyn { method, args });
            }
            InstanceKind::Intrinsic(id) => {
                let intrinsic = self.tcx.intrinsic(id).expect("an intrinsic");
                match !intrinsic.must_be_overridden && has_body(self.tcx, id) {
                    true => {
                        let own = self.item(Instance::new_raw(id, instance.args));
                        self.push(Use::Call(own));
                    }
                    false => self.push(Use::Foreign(id, None)),
                }
                // `const_eval_select` runs one of the functions that it is given as types.
                for ty in instance.args.types() {
                    self.runs_type(ty);
                }
            }
            InstanceKind::LlvmIntrinsic(id) => self.push(Use::Foreign(id, None)),
            InstanceKind::Shim(ShimKind::DropGlue(_, None)) => {}
            InstanceKind::Shim(ShimKind::DropGlue(_, Some(ty))) => self.end_of(ty, false),
            InstanceKind::Item(id) if self.tcx.is_foreign_item(id) => {
                self.push(Use::Foreign(id, None))
            }
            _ => {
                let own = self.item(instance);
                self.push(if is_open {
                    Use::CallBack(own)
                } else {
                    Use::Call(own)
                });
            }
        }
    }

    fn runs_type(&mut self, ty: Ty<'tcx>) {
        match *ty.kind() {
            ty::FnDef(id, args) => {
                if let Some(args) = args.no_bound_vars() {
                    self.call(id, args, true);
                }
            }
            ty::Closure(id, args) => {
                let own = self.item(Instance::new_raw(id, args));
                self.push(Use::CallBack(own));
            }
            _ => {}
        }
    }

    /// A value of this type ends here, or can end where nobody knows its type any more.
    fn end_of(&mut self, ty: Ty<'tcx>, is_given: bool) {
        if !ty.needs_drop(self.tcx, self.env) {
            return;
        }
        match *ty.kind() {
            ty::Dynamic(traits, ..) => {
                let of = traits.principal_def_id();
                self.push(Use::DropDyn(of));
            }
            ty::Param(_) | ty::Alias(..) => self.push(Use::Caller(None)),
            _ => {
                let glue = self.item(Instance::resolve_drop_glue(self.tcx, ty));
                self.push(if is_given {
                    Use::Given(glue)
                } else {
                    Use::Call(glue)
                });
            }
        }
    }

    fn coerce(&mut self, how: PointerCoercion, source: Ty<'tcx>, target: Ty<'tcx>) {
        match how {
            PointerCoercion::ReifyFnPointer(_) => {
                let ty::FnDef(id, args) = *source.kind() else {
                    return self.push(Use::Unknown("a pointer to something that is no function"));
                };
                self.address(
                    id,
                    args.no_bound_vars().expect("no open lifetimes"),
                    Some(target),
                );
            }
            PointerCoercion::ClosureFnPointer(_) => {
                let ty::Closure(id, args) = *source.kind() else {
                    return self.push(Use::Unknown("a pointer to something that is no closure"));
                };
                let instance =
                    Instance::resolve_closure(self.tcx, id, args, ty::ClosureKind::FnOnce);
                self.shaped(instance, target);
            }
            PointerCoercion::Unsize => self.unsize(source, target),
            PointerCoercion::UnsafeFnPointer
            | PointerCoercion::MutToConstPointer
            | PointerCoercion::ArrayToPointer => {}
        }
    }

    fn address(&mut self, id: DefId, args: ty::GenericArgs<'tcx>, target: Option<Ty<'tcx>>) {
        if self.tcx.is_foreign_item(id) || self.tcx.is_intrinsic(id, self.tcx.item_name(id)) {
            return self.push(Use::Foreign(id, None));
        }
        match Instance::resolve_for_fn_ptr(self.tcx, self.env, id, args) {
            Some(instance) => match target {
                Some(target) => self.shaped(instance, target),
                None => self.given(instance),
            },
            None if args.has_param() => self.push(Use::Caller(Some(id))),
            None => self.push(Use::Unknown("a function that rustc cannot settle")),
        }
    }

    fn given(&mut self, instance: Instance<'tcx>) {
        match instance.def {
            InstanceKind::Virtual(..)
            | InstanceKind::Intrinsic(_)
            | InstanceKind::LlvmIntrinsic(_) => self.run(instance, false),
            _ => {
                let item = self.item(instance);
                self.push(Use::Given(item));
            }
        }
    }

    fn shaped(&mut self, instance: Instance<'tcx>, pointer: Ty<'tcx>) {
        self.given(instance);
        let ty::FnPtr(sig, _) = *pointer.kind() else {
            return self.push(Use::Unknown("a function in a value of another type"));
        };
        let item = self.item(instance);
        self.push(Use::Shaped(
            item,
            shape_of(self.tcx, sig.map_bound(|sig| sig.inputs_and_output)),
        ));
    }

    fn unsize(&mut self, source: Ty<'tcx>, target: Ty<'tcx>) {
        let tcx = self.tcx;
        // `Rc<T>` to `Rc<dyn Tr>`: both types are walked side by side to the place where they differ.
        let (from, to) = match (source.kind(), target.kind()) {
            (&ty::Pat(from, _), &ty::Pat(to, _)) => return self.unsize(from, to),
            (
                &ty::Ref(_, from, _) | &ty::RawPtr(from, _),
                &ty::Ref(_, to, _) | &ty::RawPtr(to, _),
            ) => (from, to),
            (&ty::Adt(of, from), &ty::Adt(also, to)) if of == also => {
                if let (Some(from), Some(to)) = (source.boxed_ty(), target.boxed_ty()) {
                    (from, to)
                } else {
                    // Exactly one field differs in a type that can be converted. All that differ are followed.
                    for field in &of.non_enum_variant().fields {
                        let of_field = |args| {
                            tcx.try_normalize_erasing_regions(self.env, field.ty(tcx, args))
                                .ok()
                        };
                        let (Some(from), Some(to)) = (of_field(from), of_field(to)) else {
                            self.push(Use::Unknown("a field whose type rustc cannot work out"));
                            continue;
                        };
                        if from != to && !to.is_phantom_data() {
                            self.unsize(from, to);
                        }
                    }
                    return;
                }
            }
            _ if source.has_param() || target.has_param() => return self.push(Use::Caller(None)),
            _ => return self.push(Use::Unknown("a conversion to `dyn` of another form")),
        };
        let (from, to) = tcx.struct_lockstep_tails_for_codegen(from, to, self.env);
        // The table also holds the end of the value, but nobody can end a value through a shared `&`, not even with `unsafe` that is right.
        // Through a `&mut` some packages do, so that counts.
        let is_shared = matches!(source.kind(), ty::Ref(_, _, change) if change.is_not());
        self.table(from, to, !is_shared);
    }

    /// All that the table of methods of `from` as `to` holds.
    fn table(&mut self, from: Ty<'tcx>, to: Ty<'tcx>, can_end: bool) {
        let tcx = self.tcx;
        let ty::Dynamic(traits, ..) = *to.kind() else {
            return;
        };
        if from.is_trait() {
            // From one `dyn` to another: the value was made elsewhere, with all that stands above it.
            return;
        }
        if matches!(from.kind(), ty::Param(_) | ty::Alias(..)) {
            self.push(Use::Caller(None));
        }
        let mut above = vec![None];
        if let Some(principal) = traits.principal() {
            let own = principal.with_self_ty(tcx, from);
            for one in rustc_middle::ty::elaborate::supertraits(tcx, own) {
                let of =
                    tcx.erase_and_anonymize_regions(tcx.instantiate_bound_regions_with_erased(one));
                let Ok(of) =
                    tcx.try_normalize_erasing_regions(self.env, ty::Unnormalized::new_wip(of))
                else {
                    self.push(Use::Unknown("a trait that rustc cannot work out"));
                    continue;
                };
                above.push(Some(of.def_id));
                for &method in tcx.own_existential_vtable_entries(of.def_id) {
                    let args =
                        ty::GenericArgs::for_item(tcx, method, |param, _| match param.kind {
                            ty::GenericParamDefKind::Lifetime => tcx.lifetimes.re_erased.into(),
                            _ => of.args[param.index as usize],
                        });
                    if !args.has_param()
                        && tcx.instantiate_and_check_impossible_clauses((method, args))
                    {
                        continue;
                    }
                    match self.resolve(method, args) {
                        Some(instance) => {
                            self.given(instance);
                            let item = self.item(instance);
                            let args = behind(tcx, self.env, of.def_id, of.args);
                            if !matches!(instance.def, InstanceKind::Virtual(..)) {
                                self.push(Use::Behind { item, method, args });
                            }
                        }
                        None if args.has_param() => self.push(Use::Caller(None)),
                        None => {
                            self.push(Use::Unknown("a method of a `dyn` that rustc cannot settle"))
                        }
                    }
                }
            }
        }
        if can_end
            && from.needs_drop(tcx, self.env)
            && !matches!(from.kind(), ty::Param(_) | ty::Alias(..))
        {
            self.end_of(from, true);
            let glue = self.item(Instance::resolve_drop_glue(tcx, from));
            for one in above {
                self.push(Use::DropBehind(glue, one));
            }
        }
    }

    fn constant(&mut self, value: mir::Const<'tcx>, span: Span) {
        let ty = value.ty();
        if let ty::FnDef(id, args) = *ty.kind() {
            return self.address(id, args.no_bound_vars().expect("no open lifetimes"), None);
        }
        if ty.is_primitive()
            || ty.is_unit()
            || matches!(ty.kind(), ty::Ref(_, to, _) if to.is_str())
        {
            return;
        }
        if value.has_param() {
            return self.push(Use::Caller(None));
        }
        match value.eval(self.tcx, self.env, span) {
            Ok(mir::ConstValue::Scalar(Scalar::Ptr(at, _))) => {
                self.alloc(at.provenance.alloc_id(), &mut Vec::new())
            }
            Ok(
                mir::ConstValue::Indirect { alloc_id, .. }
                | mir::ConstValue::Slice { alloc_id, .. },
            ) => self.alloc(alloc_id, &mut Vec::new()),
            Ok(_) => {}
            Err(_) => self.push(Use::Unknown("a constant without a value")),
        }
    }

    fn alloc(&mut self, id: AllocId, seen: &mut Vec<AllocId>) {
        if seen.contains(&id) {
            return;
        }
        seen.push(id);
        match self.tcx.global_alloc(id) {
            GlobalAlloc::Static(id) => self.push(Use::Given(Item::Static(id))),
            GlobalAlloc::Memory(alloc) => {
                for one in alloc.inner().provenance().ptrs().values() {
                    self.alloc(one.alloc_id(), seen);
                }
            }
            GlobalAlloc::Function { instance, .. } => {
                if let InstanceKind::Item(id) = instance.def
                    && self.tcx.is_foreign_item(id)
                {
                    return self.push(Use::Foreign(id, None));
                }
                let ty = match instance.def {
                    // `call_once` of a closure, with the closure as one more parameter that no caller sees.
                    InstanceKind::Shim(ShimKind::ClosureOnce { .. }) => instance.args.type_at(0),
                    _ => instance.ty(self.tcx, self.env),
                };
                match *ty.kind() {
                    ty::FnDef(..) => {
                        self.shaped(instance, Ty::new_fn_ptr(self.tcx, ty.fn_sig(self.tcx)))
                    }
                    ty::Closure(_, args) => {
                        let sig = self
                            .tcx
                            .signature_unclosure(args.as_closure().sig(), rustc_hir::Safety::Safe);
                        self.shaped(instance, Ty::new_fn_ptr(self.tcx, sig));
                    }
                    _ => {
                        self.given(instance);
                        self.push(Use::Unknown("a pointer to a function of another form"));
                    }
                }
            }
            GlobalAlloc::VTable(from, traits) => {
                let to = Ty::new_dynamic(self.tcx, traits, self.tcx.lifetimes.re_erased);
                self.table(from, to, true);
            }
            GlobalAlloc::TypeId { .. } => {}
        }
    }
}

/// What tells two `dyn` of a trait apart: the arguments of the trait without `Self`, as in `dyn Handler<..>`, and the types that it names, as in
/// `dyn Iterator<Item = ..>`. A type that is not known stands as a parameter, which fits all.
fn behind<'tcx>(
    tcx: TyCtxt<'tcx>,
    env: TypingEnv<'tcx>,
    of_trait: DefId,
    args: ty::GenericArgs<'tcx>,
) -> ty::GenericArgs<'tcx> {
    let count = tcx.generics_of(of_trait).count();
    let args = tcx.erase_and_anonymize_regions(args);
    let of_trait_only = tcx.mk_args(&args.as_slice()[..count]);
    let mut all = args.as_slice()[1..count].to_vec();
    // The result of a `dyn FnMut()` belongs to `FnOnce`, the trait above it.
    let own = ty::Binder::dummy(ty::TraitRef::new_from_args(tcx, of_trait, of_trait_only));
    for of in ty::elaborate::supertraits(tcx, own) {
        let of = tcx.erase_and_anonymize_regions(tcx.instantiate_bound_regions_with_erased(of));
        for one in tcx
            .associated_items(of.def_id)
            .in_definition_order()
            .filter(|one| one.is_type())
        {
            let is_plain = tcx.generics_of(one.def_id).own_params.is_empty()
                && !tcx.generics_require_sized_self(one.def_id);
            let filled = is_plain
                .then(|| {
                    ty::Unnormalized::new_wip(Ty::new_projection(
                        tcx,
                        ty::IsRigid::No,
                        one.def_id,
                        of.args,
                    ))
                })
                .and_then(|ty| tcx.try_normalize_erasing_regions(env, ty).ok());
            let unknown = Ty::new_param(tcx, u32::MAX, one.name());
            all.push(
                filled
                    .map_or(unknown, |ty| tcx.erase_and_anonymize_regions(ty))
                    .into(),
            );
        }
    }
    tcx.mk_args(&all)
}

pub fn shape_of<'tcx>(tcx: TyCtxt<'tcx>, sig: ty::Binder<'tcx, Shape<'tcx>>) -> Shape<'tcx> {
    tcx.erase_and_anonymize_regions(tcx.instantiate_bound_regions_with_erased(sig))
}

/// What a caller hands to a protected function in the form of types: `save::<T: Render>` can run each method of `Render` for the `T`
/// that it was given, and end a value of it. That counts for the caller, as the walk stops at the protected function.
pub fn handed_as_types<'tcx>(tcx: TyCtxt<'tcx>, item: Item<'tcx>) -> Vec<Used<'tcx>> {
    let Item::Fn { instance, within } = item else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut maker = Maker {
        tcx,
        env: env_of(tcx, within),
        within,
        span: DUMMY_SP,
        out: &mut out,
    };
    let id = instance.def_id();
    if tcx.is_closure_like(id) || !matches!(instance.def, InstanceKind::Item(_)) {
        return out;
    }
    let bounds = tcx.clauses_of(id).instantiate(tcx, instance.args);
    let bounds = bounds.clauses.into_iter().map(|one| one.skip_norm_wip());
    for bound in
        rustc_middle::ty::elaborate::elaborate(tcx, bounds.collect::<Vec<ty::Clause<'tcx>>>())
    {
        let Some(bound) = bound.as_trait_clause() else {
            continue;
        };
        let of = tcx.erase_and_anonymize_regions(
            tcx.instantiate_bound_regions_with_erased(bound).trait_ref,
        );
        if tcx.is_lang_item(of.def_id, LangItem::Sized) {
            continue;
        }
        let Ok(of) = tcx.try_normalize_erasing_regions(maker.env, ty::Unnormalized::new_wip(of))
        else {
            maker.push(Use::Unknown("a bound that rustc cannot work out"));
            continue;
        };
        for method in tcx
            .associated_items(of.def_id)
            .in_definition_order()
            .filter(|one| one.is_fn())
        {
            if tcx
                .generics_of(method.def_id)
                .own_params
                .iter()
                .any(|one| !matches!(one.kind, ty::GenericParamDefKind::Lifetime))
            {
                // `fn serialize<S>(..)`: which `S` it is, the protected code decides.
                let open = ty::GenericArgs::for_item(tcx, method.def_id, |param, _| {
                    match of.args.get(param.index as usize) {
                        Some(one) => one,
                        None => tcx.mk_param_from_def(param),
                    }
                });
                match maker.resolve(method.def_id, open) {
                    // So its code is read for all types, as a function of ours that nobody calls.
                    Some(Instance {
                        def: InstanceKind::Item(id),
                        ..
                    }) => {
                        let args = tcx.erase_and_anonymize_regions(
                            ty::GenericArgs::identity_for_item(tcx, id),
                        );
                        maker.push(Use::Given(Item::Fn {
                            instance: Instance::new_raw(id, args),
                            within: Some(id),
                        }));
                    }
                    _ if instance.args.has_param() => maker.push(Use::Caller(None)),
                    _ => maker.push(Use::Unknown(
                        "a generic method that is handed to protected code",
                    )),
                }
                continue;
            }
            let args = ty::GenericArgs::for_item(tcx, method.def_id, |param, _| {
                match of.args.get(param.index as usize) {
                    Some(one) => one,
                    None => tcx.lifetimes.re_erased.into(),
                }
            });
            // `flatten` where the items are no iterators.
            if !args.has_param()
                && tcx.instantiate_and_check_impossible_clauses((method.def_id, args))
            {
                continue;
            }
            match maker.resolve(method.def_id, args) {
                Some(instance) => maker.given(instance),
                None if args.has_param() => maker.push(Use::Caller(None)),
                None => {}
            }
        }
    }
    for ty in instance.args.types() {
        maker.end_of(ty, true);
    }
    out
}
