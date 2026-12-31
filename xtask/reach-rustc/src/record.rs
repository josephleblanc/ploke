//! What is written down while one of our packages is compiled: where it leaves the rules of safe Rust. Its functions stay readable later,
//! but not the word `unsafe`.

use std::path::{Path, PathBuf};

use rustc_hir as hir;
use rustc_hir::intravisit::{self, Visitor};
use rustc_middle::hir::nested_filter;
use rustc_middle::middle::codegen_fn_attrs::CodegenFnAttrFlags;
use rustc_middle::ty::TyCtxt;
use rustc_span::Span;
use rustc_span::def_id::{LOCAL_CRATE, LocalDefId};

use crate::lists::name;

#[derive(Debug, Clone)]
pub struct Unsafe {
    /// The item that it stands in: two halves of its number, which is the same in every build.
    pub hash: (u64, u64),
    pub what: String,
    pub within: String,
    pub place: String,
}

fn file(folder: &Path, package: &str, id: u64) -> PathBuf {
    folder.join(format!("{package}-{id:016x}.unsafe"))
}

pub fn read(folder: &Path, package: &str, id: u64) -> Result<Vec<Unsafe>, String> {
    let file = file(folder, package, id);
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut all = Vec::new();
    for line in text.lines() {
        let parts: Vec<_> = line.split('\t').collect();
        let one = match parts[..] {
            ["end"] => return Ok(all),
            [one, two, what, within, place] => {
                let number = |text| u64::from_str_radix(text, 16).ok();
                let hash = number(one).zip(number(two));
                hash.map(|hash| Unsafe {
                    hash,
                    what: what.into(),
                    within: within.into(),
                    place: place.into(),
                })
            }
            _ => None,
        };
        all.push(one.ok_or_else(|| format!("{}: `{line}`", file.display()))?);
    }
    Err(format!("{}: the end is missing", file.display()))
}

pub fn write(tcx: TyCtxt<'_>, folder: &Path) -> std::io::Result<()> {
    let mut finder = Finder {
        tcx,
        found: Vec::new(),
    };
    tcx.hir_walk_toplevel_module(&mut finder);
    finder.attributes();
    let mut text = String::new();
    for Unsafe {
        hash: (one, two),
        what,
        within,
        place,
    } in finder.found
    {
        text += &format!("{one:x}\t{two:x}\t{what}\t{within}\t{place}\n");
    }
    text += "end\n";
    std::fs::create_dir_all(folder)?;
    let file = file(
        folder,
        tcx.crate_name(LOCAL_CRATE).as_str(),
        tcx.stable_crate_id(LOCAL_CRATE).as_u64(),
    );
    // Whole or not at all.
    let new = file.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(new, file)
}

/// Rule 1 to 4 of `design-clear.md`, section 4, after all macros have run.
struct Finder<'tcx> {
    tcx: TyCtxt<'tcx>,
    found: Vec<Unsafe>,
}

impl<'tcx> Finder<'tcx> {
    fn add(&mut self, what: &str, id: LocalDefId, span: Span) {
        let place = self
            .tcx
            .sess
            .source_map()
            .span_to_diagnostic_string(span.source_callsite());
        let place = place.split(": ").next().unwrap_or_default().to_string();
        let (one, two) = self.tcx.def_path_hash(id.to_def_id()).0.split();
        self.found.push(Unsafe {
            hash: (one.as_u64(), two.as_u64()),
            what: what.into(),
            within: name(self.tcx, id.to_def_id()),
            place,
        });
    }

    /// A macro of an outside package wrote it, with nothing of the caller inside.
    fn is_from_outside(&self, block: &'tcx hir::Block<'tcx>) -> bool {
        if !is_outside(block.span) {
            return false;
        }
        struct Ours(bool);
        impl<'v> Visitor<'v> for Ours {
            fn visit_expr(&mut self, one: &'v hir::Expr<'v>) {
                self.0 |= !is_outside(one.span);
                intravisit::walk_expr(self, one);
            }
        }
        let mut ours = Ours(false);
        intravisit::walk_block(&mut ours, block);
        !ours.0
    }

    fn attributes(&mut self) {
        let tcx = self.tcx;
        for id in tcx.hir_crate_items(()).definitions() {
            let kind = tcx.def_kind(id);
            if !kind.has_codegen_attrs() {
                continue;
            }
            let attributes = tcx.codegen_fn_attrs(id);
            let is_outside = is_outside(tcx.def_span(id));
            if attributes.flags.contains(CodegenFnAttrFlags::NO_MANGLE)
                || attributes.symbol_name.is_some() && !tcx.is_foreign_item(id)
            {
                self.add("a name of its own for the linker", id, tcx.def_span(id));
            }
            if attributes.link_section.is_some() && !is_outside {
                self.add("a place of its own in the program", id, tcx.def_span(id));
            }
        }
        if tcx.has_global_allocator(LOCAL_CRATE) {
            self.add(
                "an allocator",
                rustc_span::def_id::CRATE_DEF_ID,
                tcx.def_span(rustc_span::def_id::CRATE_DEF_ID),
            );
        }
        if !tcx
            .features()
            .enabled_features_iter_stable_order()
            .collect::<Vec<_>>()
            .is_empty()
        {
            self.add(
                "#![feature]",
                rustc_span::def_id::CRATE_DEF_ID,
                tcx.def_span(rustc_span::def_id::CRATE_DEF_ID),
            );
        }
    }
}

fn is_outside(span: Span) -> bool {
    let from = span.ctxt().outer_expn_data();
    from.macro_def_id.is_some_and(|id| !id.is_local())
}

impl<'tcx> Visitor<'tcx> for Finder<'tcx> {
    type NestedFilter = nested_filter::All;

    fn maybe_tcx(&mut self) -> TyCtxt<'tcx> {
        self.tcx
    }

    fn visit_block(&mut self, block: &'tcx hir::Block<'tcx>) {
        if let hir::BlockCheckMode::UnsafeBlock(hir::UnsafeSource::UserProvided) = block.rules
            && !self.is_from_outside(block)
        {
            self.add("unsafe { }", block.hir_id.owner.def_id, block.span);
        }
        intravisit::walk_block(self, block);
    }

    fn visit_fn(
        &mut self,
        kind: intravisit::FnKind<'tcx>,
        decl: &'tcx hir::FnDecl<'tcx>,
        body: hir::BodyId,
        span: Span,
        id: LocalDefId,
    ) {
        if kind.header().is_some_and(|one| one.is_unsafe()) && !is_outside(span) {
            self.add("unsafe fn", id, span);
        }
        intravisit::walk_fn(self, kind, decl, body, id);
    }

    fn visit_item(&mut self, item: &'tcx hir::Item<'tcx>) {
        let what = match &item.kind {
            hir::ItemKind::ForeignMod { .. } => Some("extern { }"),
            hir::ItemKind::GlobalAsm { .. } => Some("global_asm!"),
            hir::ItemKind::Trait {
                safety: hir::Safety::Unsafe,
                ..
            } => Some("unsafe trait"),
            hir::ItemKind::Impl(one)
                if one
                    .of_trait
                    .is_some_and(|one| one.safety == hir::Safety::Unsafe) =>
            {
                Some("unsafe impl")
            }
            _ => None,
        };
        if let Some(what) = what
            && !is_outside(item.span)
        {
            self.add(what, item.owner_id.def_id, item.span);
        }
        intravisit::walk_item(self, item);
    }
}
