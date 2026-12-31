//! What the code of a package can see of the other members of its workspace: only their signatures, never their code.

use uuid::Uuid;

use super::super::super::impls::{Library, ModuleTraits};
use super::*;

/// The other members, as the caller has them.
#[derive(Clone, Copy)]
pub struct Around<'m, 'g> {
    /// Those that the package depends on, also through others.
    pub members: &'m [&'m Package<'g>],
    /// Their libraries, in the same order. See [`libraries`](crate::resolve::impls::libraries).
    pub libraries: &'m [Arc<Library<'g>>],
    /// The items of other packages at these paths, which are all that a name in the code can mean. `None` if one of the paths
    /// can lead to something that is not known.
    pub lookup: &'m (dyn Fn(&[OutsidePath]) -> Option<Vec<Uuid>> + Sync),
    /// What the packages have that are no members. `None` for what [`Package::impls`] knows of them.
    pub known: Option<&'m StdRecord>,
}

/// The same with the items by their IDs.
#[derive(Default)]
pub(super) struct Elsewhere<'m> {
    around: Option<Around<'m, 'm>>,
    items: HashMap<Uuid, Importable>,
    variants: HashMap<(EnumNodeId, &'m str), VariantNodeId>,
    /// Items of types and traits.
    parts: HashSet<AssocId>,
}

impl<'m> Elsewhere<'m> {
    pub(super) fn new(around: Around<'m, 'm>) -> Self {
        let mut found = Self {
            around: Some(around),
            ..Self::default()
        };
        for member in around.members {
            let items = member.items().filter_map(|(id, item)| {
                let item = match VariantNodeId::try_from(item) {
                    Ok(variant) => Importable::Variant(variant),
                    Err(_) => Importable::Item(PrimaryNodeId::try_from(item).ok()?),
                };
                Some((id, item))
            });
            found.items.extend(items);
            found.parts.extend(member.parts());
            for node in member.graph().defined_types() {
                if let TypeDefNode::Enum(node) = node {
                    let variants = node.variants.iter();
                    let variants = variants.map(|own| ((node.id, &own.name[..]), own.id));
                    found.variants.extend(variants);
                }
            }
        }
        found
    }

    /// The item at `paths`, if it is known that just one is meant.
    pub(super) fn item(&self, paths: &[OutsidePath], namespace: Namespace) -> Option<Importable> {
        let lookup = self.around?.lookup;
        let ids = lookup(paths).unwrap_or_default();
        let items = ids.iter().filter_map(|id| self.items.get(id).copied());
        let mut items = items.filter(|item| is_in(*item, namespace));
        if let Some(first) = items.next() {
            return items.next().is_none().then_some(first);
        }
        // `other::Mode::Off`: the names of a package end at the enum.
        let [path] = paths else { return None };
        let (name, of) = path.split_last()?;
        let ids = lookup(&[of.to_vec()])?;
        let [id] = &ids[..] else { return None };
        let Importable::Item(PrimaryNodeId::Enum(of)) = self.items.get(id)? else {
            return None;
        };
        let variant = self.variants.get(&(*of, &name[..]))?;
        Some(Importable::Variant(*variant))
    }

    /// Whether another package is known to have nothing with the name `path` in this namespace. rustc looks for a name in one
    /// (`visit_scopes` in `rustc_resolve/src/ident.rs`): `fn str() {}` is no `str` of `str::len`.
    pub(super) fn is_absent(&self, path: &OutsidePath, namespace: Namespace) -> bool {
        let found = self
            .around
            .and_then(|around| (around.lookup)(std::slice::from_ref(path)));
        let is_other = |id: &Uuid| match self.items.get(id) {
            // Where that leads is not known.
            None | Some(Importable::Item(PrimaryNodeId::Import(_))) => false,
            Some(item) => !is_in(*item, namespace),
        };
        found.is_some_and(|items| items.iter().all(is_other))
    }

    /// The traits that `use module::*` brings.
    pub(super) fn traits_in(&self, module: ModuleNodeId) -> ModuleTraits {
        let mut found = ModuleTraits::default();
        for member in self.around.iter().flat_map(|around| around.members) {
            member.add_traits_of(module, &mut found);
        }
        found
    }

    pub(super) fn has(&self, id: BodyTargetId) -> bool {
        match id {
            BodyTargetId::Method(id) => self.parts.contains(&AssocId::Method(id)),
            BodyTargetId::AssocConst(id) => self.parts.contains(&AssocId::Const(id)),
            id => self.items.contains_key(&AnyNodeId::from(id).uuid()),
        }
    }
}

fn is_in(item: Importable, namespace: Namespace) -> bool {
    let (is_type, is_value) = match item {
        // `Lamp { .. }` names it among the types, `Lamp(1)` among the values.
        Importable::Variant(_) => (true, true),
        Importable::Item(id) => match id {
            PrimaryNodeId::Struct(_) => (true, true),
            PrimaryNodeId::Enum(_)
            | PrimaryNodeId::Union(_)
            | PrimaryNodeId::TypeAlias(_)
            | PrimaryNodeId::Trait(_)
            | PrimaryNodeId::Module(_) => (true, false),
            PrimaryNodeId::Function(_) | PrimaryNodeId::Const(_) | PrimaryNodeId::Static(_) => {
                (false, true)
            }
            PrimaryNodeId::Macro(_) | PrimaryNodeId::Import(_) | PrimaryNodeId::Impl(_) => {
                (false, false)
            }
        },
    };
    match namespace {
        Namespace::Type => is_type,
        Namespace::Value => is_value,
        Namespace::Macro => false,
    }
}
