//! Types and traits that code names. Who asks has looked up the names in them, since only the code has its own scopes.

use super::{
    lives::Lives,
    lower::{by_param, known_in},
    methods::Meant,
    *,
};

use crate::parser::code::PointerKind;

/// What the arguments are that nobody wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Their defaults, as in `let x: Lamp`.
    Default,
    /// Anything if no argument is written, as in `Lamp::new()`. After one that is, their defaults: `Lamp::<_>::new()`
    /// (`inferred_kind`, `rustc_hir_typeck/src/fn_ctxt/_impl.rs`).
    Open,
}

impl Missing {
    /// What it means for `count` arguments that are written.
    pub(super) fn after(self, count: usize) -> Self {
        match count {
            0 => self,
            _ => Self::Default,
        }
    }
}

impl<'a> Impls<'a> {
    /// The item of the graph that the type is.
    pub fn def_of(&self, ty: &Ty) -> Option<OrdinaryTypeDefId> {
        match ty {
            Ty::Item(TypeKey::Own(id), _) => Some(*id),
            Ty::Item(TypeKey::Std(id), _) => self.def_of_std(*id),
            _ => None,
        }
    }

    /// That of a type of `std`, if its own code is read. `alloc` is read without `core`, and has none for the types there.
    pub(super) fn def_of_std(&self, id: StdId) -> Option<OrdinaryTypeDefId> {
        let id = self.links.known.node_of_type(TypeKey::Std(id));
        id.filter(|id| self.links.defs.contains_key(id))
    }

    /// `id` with `args`. An alias gives the type behind it.
    pub fn item_type(
        &self,
        id: OrdinaryTypeDefId,
        args: Vec<Arg>,
        missing: Missing,
    ) -> Result<Ty, SynParserError> {
        let node = self.links.def(id)?;
        if self.links.by_script.contains(&id) {
            return Ok(Ty::UNREAD);
        }
        let inside = self.links.in_def(id)?;
        let args = args.into_iter().map(Some).collect();
        let params = params_of(node);
        let links = &self.links;
        let args = links.with_missing(None, params, args, &inside, None, missing)?;
        let TypeDefNode::TypeAlias(node) = node else {
            return Ok(Ty::Item(links.known.key_of_type(id), args));
        };
        let args = by_param(params, &args);
        let ty = links.lower(node.type_id, &inside)?;
        Ok(ty.replace(&|leaf| known_in(&args, leaf)))
    }

    /// Whether the standard library has `path`, of which the last `count` names start with that of a built-in type. `None`
    /// if it is not a path of the standard library.
    pub fn is_beside_type(&self, path: &[String], count: usize) -> Option<bool> {
        self.links.known.path_beside_type(path, count)
    }

    /// The type of another package at `path`.
    pub fn outside_type(&self, path: &[String], args: Vec<Arg>, missing: Missing) -> Ty {
        match self.links.known.type_at(path) {
            Some(known) => known.with_missing(args, missing).unwrap_or(Ty::UNREAD),
            None => Ty::Outside {
                path: path.to_vec(),
                args,
            },
        }
    }

    /// The trait `id` of this package, asked of `subject`.
    pub fn own_trait(
        &self,
        id: TraitNodeId,
        args: Vec<Arg>,
        subject: &Ty,
    ) -> Result<TraitRef, SynParserError> {
        let params = &self.links.trait_node(id)?.generic_params;
        let inside = self.links.in_trait(id)?;
        let args = args.into_iter().map(Some).collect();
        let subject = Some(subject);
        let missing = Missing::Default;
        let links = &self.links;
        let args = links.with_missing(None, params, args, &inside, subject, missing)?;
        Ok(TraitRef {
            key: links.known.key_of_trait(id),
            args,
            lives: Lives::NONE,
        })
    }

    /// The trait of another package at `path`.
    pub fn outside_trait(&self, path: &[String], args: Vec<Arg>, subject: &Ty) -> TraitRef {
        match self.links.known.trait_at(path) {
            Some(id) => TraitRef {
                key: self.links.known.trait_key(id),
                args: self.links.known.trait_args(id, args, subject),
                lives: Lives::NONE,
            },
            None => TraitRef {
                key: TraitKey::Outside {
                    path: path.to_vec(),
                },
                args,
                lives: Lives::NONE,
            },
        }
    }

    /// `fn(u8) -> u16` in code.
    pub fn function_type(
        &self,
        parameters: Vec<Ty>,
        output: Ty,
        abi: Option<&str>,
        kind: &PointerKind,
    ) -> Ty {
        Ty::Function {
            lives: match kind.has_names {
                true => Lives::UNSEEN,
                false => Lives::of_recorded(parameters.iter(), &output),
            },
            parameters,
            output: Box::new(output),
            is_unsafe: kind.is_unsafe,
            is_variadic: kind.is_variadic,
            abi: abi.filter(|abi| *abi != "Rust").map(str::to_string),
        }
    }

    /// `Fn(&u8) -> u16` in code, asked of something behind `dyn`.
    pub fn for_all(&self, mut of_trait: TraitRef, output: &Ty, has_names: bool) -> TraitRef {
        of_trait.lives = match &of_trait.args[..] {
            [Arg::Type(Ty::Tuple(inputs))] if !has_names => {
                Lives::of_recorded(inputs.iter(), output)
            }
            _ => Lives::UNSEEN,
        };
        if of_trait.lives == Lives::UNSEEN {
            of_trait.lives = Lives::in_record(&of_trait.args);
        }
        of_trait
    }

    /// What `subject: of_trait<name = ty>` says besides. `None` if it is not known which trait has the type.
    pub fn assoc_is(
        &self,
        site: &CodeSite<'a>,
        (subject, of_trait): (&Ty, &TraitRef),
        name: &str,
        ty: Ty,
    ) -> Result<Option<Goal>, SynParserError> {
        let asked = &site.place().asked;
        let declaring = self.links.declaring(of_trait, subject, name, asked)?;
        Ok(declaring.map(|of_trait| {
            let of = AssocOf {
                subject: subject.clone(),
                of_trait,
                name: name.to_string(),
            };
            Goal::Equal(of, ty)
        }))
    }

    /// The associated type `<subject as of_trait>::name`. Without a trait, the bounds at `site` say which one it is.
    pub fn assoc_type(
        &self,
        site: &CodeSite<'a>,
        subject: Ty,
        of_trait: Option<TraitRef>,
        name: &str,
    ) -> Result<Ty, SynParserError> {
        let of_trait = match of_trait {
            Some(of_trait) if self.links.declares(&of_trait.key, name)? == Some(false) => None,
            Some(of_trait) => Some(of_trait),
            None => {
                let asked = |is_self| {
                    self.links
                        .asked_with(site.place(), (&subject, is_self), name)
                };
                match (asked(true)?, asked(false)?) {
                    // `Self::Item` and `I::Item` in `impl<I: Iterator> IntoIterator for I`, and `subject` does not say which.
                    (Some(own), Some(of_bound)) if own != of_bound => None,
                    (own, _) => own,
                }
            }
        };
        Ok(of_trait.map_or(Ty::UNREAD, |of_trait| {
            Ty::Assoc(Box::new(AssocOf {
                subject,
                of_trait,
                name: name.to_string(),
            }))
        }))
    }

    /// The item `name` that the trait `id` itself declares.
    pub fn declared_in(&self, id: TraitNodeId, name: &str) -> Option<AssocId> {
        self.methods.declared_in(id, name)
    }

    /// The `pub` items in impls without a trait, with the type in the header.
    pub fn offered(&self) -> impl Iterator<Item = (OrdinaryTypeDefId, &'a str, AssocId)> {
        self.own.iter().flat_map(|def| {
            let id = match (def.key, &def.self_type) {
                (ImplKey::Own(own), Ty::Item(TypeKey::Own(id), _)) if def.of_trait.is_none() => {
                    Some((own, *id))
                }
                _ => None,
            };
            id.into_iter().flat_map(|(own, id)| {
                let items = methods::offered_by(self.links.impl_nodes[&own]);
                items.map(move |(name, item)| (id, name, item))
            })
        })
    }

    /// Whether an impl of this package can have an item of this name for a type of another one.
    pub fn may_have(&self, name: &str) -> bool {
        self.methods.is_given(name)
    }

    /// Whether `ty::name` is no function of this package, whichever of `found` it is. For a type of another package, the
    /// path itself is then all there is to say.
    pub fn is_elsewhere(&self, found: &Meant, ty: &Ty, name: &str) -> bool {
        let (all, gaps) = match found {
            Meant::All(all) => (all, &[][..]),
            Meant::AtLeast(some) => (&some.found, some.gaps()),
        };
        let known = self.links.known;
        let has_name =
            |of: &TraitKey| matches!(of, TraitKey::Std(id) if known.declares_item(*id, name));
        let is_given = || {
            self.methods.has_foreign(name)
                // What nobody has read can also be a trait of `std`. Then an impl of that trait can be meant.
                || !matches!(ty, Ty::Item(..)) && self.by_trait.keys().any(has_name)
        };
        let can_hide = |gap: &Doubt| match gap {
            Doubt::NothingFits => false,
            // `Paths` is about one of the candidates. The others are about traits of other packages.
            Doubt::Paths(..) | Doubt::Names(_) | Doubt::ForeignTrait(_) | Doubt::ForeignType(_) => {
                is_given()
            }
            _ => true,
        };
        !all.methods.iter().any(Method::can_be_ours)
            && (all.outside.is_some() || !gaps.iter().any(can_hide))
    }
}
