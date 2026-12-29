//! A rustc that stops after macro expansion and says where each item comes from.
//!
//! This is no module of `xtask`. `cargo xtask compare-rustc --record` compiles it with the
//! compiler that it then acts as, which needs that compiler's `rustc-dev` component. It writes two
//! files into the folder named by `PLOKE_RECORD`: the expanded source, and a line with kind, name
//! and [`Origin`] for each item in the order of that source.

#![feature(rustc_private)]

extern crate rustc_ast;
extern crate rustc_ast_pretty;
extern crate rustc_attr_ir;
extern crate rustc_attr_parsing;
extern crate rustc_driver;
extern crate rustc_hir;
extern crate rustc_interface;
extern crate rustc_metadata;
extern crate rustc_middle;
extern crate rustc_session;
extern crate rustc_span;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;

use rustc_ast::ast::{
    AssocItemKind, AttrKind, Attribute, ForeignItemKind, Item, ItemKind, ModKind, NodeId,
    SyntheticAttr,
};
use rustc_ast_pretty::pprust::state::{PpAnn, print_crate};
use rustc_attr_ir::CfgEntry;
use rustc_attr_ir::find_attr;
use rustc_driver::{Callbacks, Compilation, catch_with_exit_code, compiler_entrypoint};
use rustc_hir::def_id::DefId;
use rustc_interface::interface::Compiler;
use rustc_metadata::creader::{CStore, LoadedMacro};
use rustc_middle::middle::resolve::ResolverAstLowering;
use rustc_middle::ty::TyCtxt;
use rustc_span::hygiene::{ExpnData, ExpnId, ExpnKind, MacroKind};
use rustc_span::{FileName, Ident, Span, Symbol};

#[allow(dead_code)] // The reading half is for `xtask`.
mod origin;
use origin::{Home, Maker, Origin};

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().collect();
    catch_with_exit_code(|| compiler_entrypoint(&args, &mut Recorder))
}

struct Recorder;

/// Prints the source without remarks.
struct Plain;

impl PpAnn for Plain {}

impl Callbacks for Recorder {
    fn after_expansion<'tcx>(&mut self, compiler: &Compiler, tcx: TyCtxt<'tcx>) -> Compilation {
        let folder = PathBuf::from(std::env::var_os("PLOKE_RECORD").expect("PLOKE_RECORD is set"));
        let (resolver, krate) = tcx.resolver_for_lowering();
        let (resolver, krate) = (resolver.borrow(), krate.borrow());
        let psess = &compiler.sess.psess;
        let expanded = print_crate(
            compiler.sess.source_map(),
            &krate,
            // Comments are looked up in the source under this name. None are needed.
            FileName::Custom("no comments".to_string()),
            String::new(),
            &Plain,
            true,
            psess.edition,
            &psess.attr_id_generator,
        );
        std::fs::write(folder.join("expanded.rs"), expanded).expect("write the expanded source");

        let mut walk = Walk {
            tcx,
            resolver: &resolver,
            from_script: script_names(),
            lines: String::new(),
        };
        walk.items(&krate.items, &[]);
        std::fs::write(folder.join("origins"), walk.lines).expect("write the origins");
        Compilation::Continue
    }
}

/// The `cfg` names that the build script sets. Cargo passes them like the features, and `--record`
/// turns off every other source of `--cfg`.
fn script_names() -> HashSet<(Symbol, Option<Symbol>)> {
    let args: Vec<String> = std::env::args().collect();
    let names = args.windows(2).filter(|pair| pair[0] == "--cfg");
    names
        .map(|pair| match pair[1].split_once('=') {
            Some((name, value)) => (name, Some(value.trim_matches('"'))),
            None => (pair[1].as_str(), None),
        })
        .filter(|(name, _)| *name != "feature")
        .map(|(name, value)| (Symbol::intern(name), value.map(Symbol::intern)))
        .collect()
}

struct Walk<'a, 'tcx> {
    tcx: TyCtxt<'tcx>,
    resolver: &'a ResolverAstLowering<'tcx>,
    from_script: HashSet<(Symbol, Option<Symbol>)>,
    lines: String,
}

impl Walk<'_, '_> {
    fn items(&mut self, items: &[Box<Item>], around: &[String]) {
        for item in items {
            let conditions = self.conditions(&item.attrs, around);
            let mut add = |kind: &str, name: &Ident| {
                self.add(kind, Some(name), item.id, item.span, &conditions);
            };
            match &item.kind {
                ItemKind::Use(_) | ItemKind::ExternCrate(..) => {}
                ItemKind::Const(part) => add("const", &part.ident),
                ItemKind::Static(part) => add("static", &part.ident),
                ItemKind::Fn(part) => add("fn", &part.ident),
                ItemKind::TyAlias(part) => add("type", &part.ident),
                ItemKind::Enum(name, ..) => add("enum", name),
                ItemKind::Struct(name, ..) => add("struct", name),
                ItemKind::Union(name, ..) => add("union", name),
                ItemKind::MacroDef(name, _) => add("macro", name),
                ItemKind::Mod(_, name, ModKind::Loaded(items, ..)) => {
                    add("mod", name);
                    self.items(items, &conditions);
                }
                ItemKind::Trait(part) => {
                    add("trait", &part.ident);
                    self.parts(&part.items, &conditions);
                }
                ItemKind::Impl(part) => {
                    let mut origin = self.origin(None, item.id, item.span, &conditions);
                    if let (Some(Maker::Derive { name }), Some(header)) =
                        (&origin.maker, &part.of_trait)
                    {
                        let path = self.resolver.partial_res_map.get(&header.trait_ref.ref_id);
                        let implemented = path
                            .and_then(|path| path.full_res()?.opt_def_id())
                            .unwrap_or_else(|| self.fail(item.span, "a trait without definition"));
                        let unstable = self.tcx.lookup_stability(implemented);
                        let unstable = unstable.is_some_and(|stability| stability.is_unstable());
                        if unstable && self.tcx.item_name(implemented).as_str() != name {
                            origin.maker = Some(Maker::Internal {
                                writer: format!("derive({name})"),
                            });
                        }
                    }
                    self.line("impl", "", &origin);
                    self.parts(&part.items, &conditions);
                }
                ItemKind::ForeignMod(part) => {
                    for part in &part.items {
                        let (kind, name) = match &part.kind {
                            ForeignItemKind::Fn(part) => ("fn", part.ident),
                            ForeignItemKind::Static(part) => ("static", part.ident),
                            ForeignItemKind::TyAlias(part) => ("extern type", part.ident),
                            ForeignItemKind::MacCall(_) => {
                                self.fail(part.span, "a macro call is left")
                            }
                        };
                        let conditions = self.conditions(&part.attrs, &conditions);
                        self.add(kind, Some(&name), part.id, part.span, &conditions);
                    }
                }
                _ => self.fail(item.span, "an item of a kind that is not known here"),
            }
        }
    }

    /// The items in the braces of an impl or a trait.
    fn parts(&mut self, parts: &[Box<rustc_ast::ast::AssocItem>], around: &[String]) {
        for part in parts {
            let (kind, name) = match &part.kind {
                AssocItemKind::Const(part) => ("assoc const", part.ident),
                AssocItemKind::Fn(part) => ("method", part.ident),
                AssocItemKind::Type(part) => ("assoc type", part.ident),
                _ => self.fail(part.span, "an associated item of a kind not known here"),
            };
            let conditions = self.conditions(&part.attrs, around);
            self.add(kind, Some(&name), part.id, part.span, &conditions);
        }
    }

    fn add(&mut self, kind: &str, name: Option<&Ident>, id: NodeId, span: Span, on: &[String]) {
        let origin = self.origin(name, id, span, on);
        let name = name.map(Ident::to_string).unwrap_or_default();
        self.line(kind, &name, &origin);
    }

    fn line(&mut self, kind: &str, name: &str, origin: &Origin) {
        writeln!(self.lines, "{kind}\t{name}\t{origin}").expect("write to a string");
    }

    fn fail(&self, span: Span, what: &str) -> ! {
        self.tcx.dcx().span_fatal(span, what.to_string())
    }

    // ---- macros ------------------------------------------------------------------------------

    /// rustc notes for each definition the expansion whose output it stands in, and for each
    /// expansion the one around it. This holds too for code that a macro only passes on.
    fn origin(&self, name: Option<&Ident>, id: NodeId, span: Span, on: &[String]) -> Origin {
        let definition = self.resolver.owners[&id].def_id.to_def_id();
        let mut makers = Vec::new();
        let mut inner = span;
        let mut next = self.tcx.expn_that_defined(definition);
        while next != ExpnId::root() {
            let expansion = next.expn_data();
            let named = name.map_or(span, |name| name.span);
            if !self.passes_on(&expansion, next, named, name) {
                makers.push(self.maker(&expansion, inner));
            }
            inner = expansion.call_site;
            next = expansion.parent;
        }
        // The first of several is the innermost one.
        let maker = makers.into_iter().rev().max_by_key(rank);
        Origin {
            maker,
            conditions: on.to_vec(),
        }
    }

    /// Whether an attribute only hands back the item it stands on, as `#[derive]` does.
    fn passes_on(&self, data: &ExpnData, id: ExpnId, at: Span, name: Option<&Ident>) -> bool {
        let ExpnKind::Macro(MacroKind::Attr, _) = data.kind else {
            return false;
        };
        let text = self.tcx.sess.source_map().span_to_snippet(at);
        let written = name.is_none_or(|name| text.is_ok_and(|text| text == name.to_string()));
        // `#[rustfmt::skip]` and the like are no macros.
        data.macro_def_id.is_none() || (written && at.ctxt().outer_expn() != id)
    }

    /// `inner` is code in the output of the expansion.
    fn maker(&self, expansion: &ExpnData, inner: Span) -> Maker {
        let kind = match expansion.kind {
            ExpnKind::Macro(kind, _) => kind,
            ExpnKind::AstPass(pass) => {
                return Maker::Internal {
                    writer: pass.descr().to_string(),
                };
            }
            _ => self.fail(expansion.call_site, "an item from no macro"),
        };
        let id = self.definition(expansion);
        let name = self.tcx.item_name(id).to_string();
        // Reading the attributes of a local item would lower the source that is being walked.
        if !id.is_local() && find_attr!(self.tcx, id, RustcBuiltinMacro { .. }) {
            return match (kind, generated_file(self.tcx, inner)) {
                (MacroKind::Derive, _) => Maker::Derive { name },
                (_, Some(file)) => Maker::Generated { file },
                (_, None) => Maker::BuiltIn { name },
            };
        }
        if let Some(package) = self.procedural(id) {
            return Maker::Procedural { package, name };
        }
        // The macro that was called, and not the helpers that it calls itself.
        let home = self.home(id);
        let (mut called, mut call) = (id, expansion.call_site);
        while call.from_expansion() {
            let writer = call.ctxt().outer_expn_data();
            let id = match writer.macro_def_id {
                Some(id) if self.home(id) == home && self.procedural(id).is_none() => id,
                _ => break,
            };
            (called, call) = (id, writer.call_site);
        }
        Maker::Rules {
            home,
            name: self.tcx.item_name(called).to_string(),
        }
    }

    fn definition(&self, expansion: &ExpnData) -> DefId {
        let id = expansion.macro_def_id;
        id.unwrap_or_else(|| self.fail(expansion.call_site, "a macro without definition"))
    }

    fn procedural(&self, id: DefId) -> Option<String> {
        if id.is_local() {
            return None;
        }
        let loaded = CStore::from_tcx(self.tcx).load_macro_untracked(self.tcx, id);
        matches!(loaded, LoadedMacro::ProcMacro(_))
            .then(|| self.tcx.crate_name(id.krate).to_string())
    }

    fn home(&self, id: DefId) -> Home {
        if id.is_local() {
            return Home::Own;
        }
        let mut files = self.tcx.used_crate_source(id.krate).paths();
        match files.any(|file| file.starts_with(self.tcx.sess.opts.sysroot.path())) {
            true => Home::Standard,
            false => Home::Package(self.tcx.crate_name(id.krate).to_string()),
        }
    }

    // ---- conditions --------------------------------------------------------------------------

    /// The conditions `around` an item, and those in its own attributes that need the build script.
    fn conditions(&self, attributes: &[Attribute], around: &[String]) -> Vec<String> {
        let mut conditions = around.to_vec();
        // Other attributes under a `cfg_attr` do not decide whether an item is found.
        let mut under = None;
        for attribute in attributes {
            match &attribute.kind {
                AttrKind::Synthetic(made) => match &**made {
                    SyntheticAttr::CfgTrace(condition) => {
                        conditions.extend(self.needs_script(condition));
                        under = None;
                    }
                    SyntheticAttr::CfgAttrTrace(condition) => under = self.needs_script(condition),
                },
                _ if attribute.has_name(Symbol::intern("path")) => conditions.extend(under.take()),
                _ => {}
            }
        }
        conditions
    }

    fn needs_script(&self, condition: &CfgEntry) -> Option<String> {
        let holds = |with_script| self.holds(condition, with_script);
        (holds(true) && !holds(false)).then(|| condition_text(condition))
    }

    fn holds(&self, condition: &CfgEntry, with_script: bool) -> bool {
        let holds = |part: &CfgEntry| self.holds(part, with_script);
        match condition {
            CfgEntry::All(parts, _) => parts.iter().all(holds),
            CfgEntry::Any(parts, _) => parts.iter().any(holds),
            CfgEntry::Not(part, _) => !holds(part),
            CfgEntry::NameValue { name, value, .. }
                if !with_script && self.from_script.contains(&(*name, *value)) =>
            {
                false
            }
            CfgEntry::NameValue { .. } | CfgEntry::Bool(..) | CfgEntry::Version(..) => {
                rustc_attr_parsing::eval_config_entry(self.tcx.sess, condition).as_bool()
            }
        }
    }
}

/// How late ploke learns to do such a step, in the order of the plan for macros
/// (`design-macros-wren.md`, section 9). An item inside several is missing until the last is done.
fn rank(maker: &Maker) -> u8 {
    match maker {
        Maker::Rules { home, .. } => match home {
            Home::Own => 0,
            Home::Package(_) => 1,
            Home::Standard => 2,
        },
        Maker::BuiltIn { .. } => 3,
        Maker::Derive { .. } => 4,
        Maker::Internal { .. } => 5,
        Maker::Procedural { .. } => 6,
        Maker::Generated { .. } => 7,
    }
}

/// The file with this code, if the build script wrote it.
fn generated_file(tcx: TyCtxt<'_>, code: Span) -> Option<String> {
    let folder = PathBuf::from(std::env::var_os("OUT_DIR")?);
    let file = tcx
        .sess
        .source_map()
        .span_to_filename(code.source_callsite());
    let file = file.into_local_path()?;
    let file = file.strip_prefix(folder).ok()?;
    Some(file.display().to_string())
}

fn condition_text(condition: &CfgEntry) -> String {
    let list = |parts: &[CfgEntry]| {
        let parts: Vec<String> = parts.iter().map(condition_text).collect();
        parts.join(", ")
    };
    match condition {
        CfgEntry::All(parts, _) => format!("all({})", list(parts)),
        CfgEntry::Any(parts, _) => format!("any({})", list(parts)),
        CfgEntry::Not(part, _) => format!("not({})", condition_text(part)),
        CfgEntry::Bool(value, _) => value.to_string(),
        CfgEntry::NameValue { name, value, .. } => match value {
            Some(value) => format!("{name} = {:?}", value.as_str()),
            None => name.to_string(),
        },
        CfgEntry::Version(version, _) => {
            let version = version.map(|version| version.to_string());
            format!("version({:?})", version.unwrap_or_default())
        }
    }
}
