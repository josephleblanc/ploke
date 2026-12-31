//! Items by a path that no code has to have written, such as a line of a list.

use super::*;

/// Where a path leads in one crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedItems {
    /// With all that others can name below them. The `modules` have more, which only their own crate can name.
    Found {
        items: BTreeSet<Uuid>,
        modules: BTreeSet<Uuid>,
    },
    /// It goes on inside this type or trait.
    InsideItem(Uuid),
    /// Something that was not read can bring it.
    Maybe(String),
    Nowhere(String),
}

/// `path` starts with the name of a library. One answer for each stored crate that has such a library.
pub fn items_named(
    db: &Db<MemStorage>,
    path: &[String],
) -> Result<Vec<NamedItems>, TransformError> {
    let script = "?[crate_id] := *exported_name{ owner_id: crate_id, name @ 'NOW' }, name == $name,
        *crate_context{ namespace: crate_id @ 'NOW' }";
    let name = path.first().map_or("", String::as_str);
    let params = BTreeMap::from([("name".to_string(), name.into())]);
    let crates = query(db, script, params)?;
    let crates = crates.iter().map(|row| first_id(row));
    let crates: BTreeSet<_> = crates.collect::<Result<_, _>>()?;
    let packages = Packages::read(db, &crates)?;
    let mut offers = HashMap::new();
    let mut lookup = Lookup {
        db,
        packages: &packages,
        offers: &mut offers,
        names: Names::of_items(),
        open: Vec::new(),
    };
    let mut all = Vec::new();
    for package in crates {
        all.push(match lookup.within(package, path)? {
            Ok(items) => lookup.with_all_below(items)?,
            Err(Gap::InsideItem(id)) => NamedItems::InsideItem(id),
            Err(Gap::NotStored(package) | Gap::MaybeFromGlob(package)) => {
                NamedItems::Maybe(format!("`{package}` was not read"))
            }
            Err(Gap::MaybeFromMacro(_)) => {
                NamedItems::Maybe("a macro call there is not expanded".to_string())
            }
            Err(Gap::MaybeHidden(_)) => {
                NamedItems::Maybe("a name there that is not public may hide it".to_string())
            }
            Err(Gap::StandardLibrary(paths)) => {
                let paths = paths.iter().map(|path| path.join("::")).join(" or ");
                NamedItems::Nowhere(format!("it is `{paths}`"))
            }
            Err(gap) => NamedItems::Nowhere(gap.columns().0.to_string()),
        });
    }
    Ok(all)
}

impl Lookup<'_> {
    fn with_all_below(&mut self, items: BTreeSet<Item>) -> Result<NamedItems, TransformError> {
        let (mut found, mut modules) = (BTreeSet::new(), BTreeSet::new());
        let mut todo = Vec::from_iter(items);
        while let Some(item) = todo.pop() {
            if item.table != "module" {
                found.insert(item.id);
                continue;
            }
            if !modules.insert(item.id) {
                continue;
            }
            // The path to it went through the crate that has it.
            let mut crates = self.offers.iter();
            let Some((package, offers)) = crates.find(|(_, offers)| {
                offers.names.contains_key(&item.id) || offers.more.contains_key(&item.id)
            }) else {
                continue;
            };
            let globs = offers.more.get(&item.id).into_iter().flatten().flatten();
            let mut outside: Vec<_> = globs.cloned().collect();
            for offer in offers.names.get(&item.id).into_iter().flatten() {
                for offer in offer.1 {
                    match offer {
                        Offer::Item { item, .. } => todo.push(item.clone()),
                        Offer::Outside(path) => outside.push(path.clone()),
                        // What is listed can be more than what is there.
                        Offer::Hidden(_) => {}
                    }
                }
            }
            let package = *package;
            for path in outside {
                // What leads to a package that is not stored has no item to be found.
                todo.extend(self.follow(package, &path)?.into_iter().flatten());
            }
        }
        Ok(NamedItems::Found {
            items: found,
            modules,
        })
    }
}
