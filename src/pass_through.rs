use syn::spanned::Spanned;
use syn::visit::Visit;

use crate::ast::{line_of, path_to_string, scope_visits, ScopeTracker};
use crate::context::AnalysisCtx;
use crate::emit::{row, site};
use crate::parse::display_path;

#[derive(Debug)]
struct Hit {
    qpath: String,
    file: String,
    line: usize,
    loc: usize,
    forwarded_to: String,
}

struct PTVisitor<'a> {
    max_loc: usize,
    file: &'a str,
    scope: ScopeTracker,
    hits: Vec<Hit>,
}

impl<'a> PTVisitor<'a> {
    fn qualify(&self, name: &str) -> String {
        self.scope.qualify(name)
    }

    fn check(&mut self, sig: &syn::Signature, body: &syn::Block) {
        let start = line_of(&sig.ident);
        let end = body.span().end().line.max(start);
        let loc = end.saturating_sub(start) + 1;
        if loc > self.max_loc {
            return;
        }
        let Some(call) = single_call_in_body(body) else {
            return;
        };
        let target = describe_call(&call);
        let qpath = self.qualify(&sig.ident.to_string());
        self.hits.push(Hit {
            qpath,
            file: self.file.to_string(),
            line: start,
            loc,
            forwarded_to: target,
        });
    }
}

/// Return the single call expression in `body` if `body` is "just a call".
/// Accepts:
///   { g(args) }
///   { let x = g(args); x }
///   { g(args); }
///   { return g(args); }
fn single_call_in_body(body: &syn::Block) -> Option<syn::Expr> {
    let stmts = &body.stmts;
    if stmts.len() == 1 {
        if let syn::Stmt::Expr(e, _) = &stmts[0] {
            if is_call_like(e) {
                return Some(e.clone());
            }
        }
    }
    None
}

fn is_call_like(e: &syn::Expr) -> bool {
    matches!(
        e,
        syn::Expr::Call(_) | syn::Expr::MethodCall(_) | syn::Expr::Macro(_)
    )
}

fn describe_call(e: &syn::Expr) -> String {
    match e {
        syn::Expr::Call(c) => {
            if let syn::Expr::Path(p) = &*c.func {
                return path_to_string(&p.path);
            }
            "<expr>".into()
        }
        syn::Expr::MethodCall(m) => format!(".{}", m.method),
        syn::Expr::Macro(m) => format!("{}!", path_to_string(&m.mac.path)),
        _ => "<expr>".into(),
    }
}

impl<'ast, 'a> Visit<'ast> for PTVisitor<'a> {
    scope_visits!(item_mod, item_impl, item_trait);
    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.check(&i.sig, &i.block);
    }
    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.check(&i.sig, &i.block);
    }
    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        if let Some(body) = &i.default {
            self.check(&i.sig, body);
        }
    }
}

pub fn run(ctx: &AnalysisCtx, max_loc: usize) -> anyhow::Result<usize> {
    let files = ctx.files;
    let summary = ctx.summary;
    let mut all: Vec<Hit> = Vec::new();
    for f in files {
        let mut v = PTVisitor {
            max_loc,
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()),
            hits: Vec::new(),
        };
        v.visit_file(&f.ast);
        all.extend(v.hits);
    }
    ctx.retain_changed(&mut all, |h| &h.file);
    all.sort_by(|a, b| a.qpath.cmp(&b.qpath));
    // The summary counts the whole result set; `--top` only bounds the list.
    let total = all.len();
    if !summary {
        for h in &all {
            row!(
                ctx.out,
                "qpath" => h.qpath.clone(),
                "arrow" => "->",
                "forwards_to" => h.forwarded_to.clone(),
                "loc" => format!("loc:{}", h.loc),
                "at" => site(&h.file, h.line),
            );
        }
    }
    ctx.out.summary(&format!(
        "({} pass-through fn(s); max_loc={})",
        total, max_loc
    ));
    Ok(total)
}
