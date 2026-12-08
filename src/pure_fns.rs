//! Which workspace fns touch nothing outside the process.
//!
//! error-swallows classifies a discarded `Result` by the names in its call
//! chain, so `let Ok(r) = starts::read(start) else { … }` read as I/O on the
//! word `read` alone — and gated — although `starts::read` is a workspace fn
//! that validates a decoded message against a table (FIELD_REPORTS 2026-12-07
//! #36). A callee that resolves to a workspace fn can answer the question
//! itself: this index says which ones are pure, so the call is a conversion of
//! data already in hand, whatever its name.
//!
//! "Pure" is proved, never assumed. A declaration is pure when it is sync, has
//! a body, takes no parameter whose type names a way out of the process (a
//! `Path`, a pool, a client, a socket…), and its body — closures and macro
//! arguments included — awaits nothing, reaches no I/O root (`std::fs`,
//! `self.db`, `client.…`), names no unambiguous I/O or mutation verb, and calls
//! only workspace fns that are pure in turn. A call that can name several
//! declarations is pure only when every one of them is.
//!
//! BEST-EFFORT: a method called on a value other than `self` is not followed,
//! so a sync repository method reached through a parameter whose type does not
//! name its store reads as pure. Anything not proved pure keeps the
//! classification its name gives it.

use std::collections::HashMap;

use syn::visit::{self, Visit};

use crate::error_swallows::is_io_root;
use crate::parse::ParsedFile;
use crate::semantic::{Semantic, UseMap};

/// What a declaration is found by: its owner — the enclosing type for a
/// method, the enclosing module for a free fn — and its name. A call is
/// matched on the same two segments, which is what a call site writes and what
/// survives a crate renamed by its manifest (`mq_estimate::starts::read`
/// against a module path `…::mq-estimate::starts`). `None` as a call's owner
/// matches every declaration of the name.
type FnKey = (Option<String>, String);

/// Every workspace fn declaration, by name, with its owner and whether it was
/// proved pure.
#[derive(Default)]
pub struct PureFns {
    decls: HashMap<String, Vec<(Option<String>, bool)>>,
    /// The workspace's trait names: all a type parameter's methods can be.
    traits: std::collections::HashSet<String>,
}

impl PureFns {
    pub fn build(files: &[ParsedFile], sem: &Semantic) -> Self {
        let mut decls: Vec<FnDecl> = Vec::new();
        for f in files {
            let mut c = DeclCollector {
                uses: sem.uses_for(&f.path),
                mods: f
                    .module
                    .split("::")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
                owner: None,
                in_trait: false,
                out: &mut decls,
            };
            c.visit_file(&f.ast);
        }
        // A trait method without a default body is the impls the workspace
        // gives it, each declared under the trait's name as well as its
        // type's (`Item::read` for `impl Item for Name { fn read … }`): pure
        // when every one of them is (FIELD_REPORTS 2026-12-08 #60). With no
        // impl in sight it dispatches to code nobody here can see.
        let keys: Vec<FnKey> = decls
            .iter()
            .filter(|d| !d.dispatch)
            .map(|d| d.key.clone())
            .collect();
        for d in decls.iter_mut().filter(|d| d.dispatch) {
            if keys.contains(&d.key) {
                d.clean = true;
                d.calls = vec![d.key.clone()];
            }
        }
        // Optimistic fixpoint: every locally clean declaration starts pure and
        // is demoted once it calls one that is not. Recursion stays pure.
        let mut pure: Vec<bool> = decls.iter().map(|d| d.clean).collect();
        loop {
            let index = Self::from_decls(&decls, &pure);
            let mut changed = false;
            for (i, d) in decls.iter().enumerate() {
                if pure[i] && d.calls.iter().any(|k| index.resolves(k) == Some(false)) {
                    pure[i] = false;
                    changed = true;
                }
            }
            if !changed {
                return index;
            }
        }
    }

    fn from_decls(decls: &[FnDecl], pure: &[bool]) -> Self {
        let mut out = PureFns {
            traits: decls
                .iter()
                .filter(|d| d.in_trait)
                .filter_map(|d| d.key.0.clone())
                .collect(),
            ..PureFns::default()
        };
        for (d, p) in decls.iter().zip(pure) {
            out.decls
                .entry(d.key.1.clone())
                .or_default()
                .push((d.key.0.clone(), *p));
        }
        out
    }

    /// `Some(true)` when every declaration the key can name is pure,
    /// `Some(false)` when one of them is not, `None` when it names no
    /// workspace fn (an external crate, std).
    fn resolves(&self, key: &FnKey) -> Option<bool> {
        let all = self.decls.get(&key.1)?;
        // `T::read(c)` names a type parameter, which declares nothing: every
        // trait method of the name is a candidate, and nothing else.
        let generic = key.0.as_deref().is_some_and(looks_like_type_param)
            && !all.iter().any(|(owner, _)| owner == &key.0);
        let mut matching = all
            .iter()
            .filter(|(owner, _)| {
                if generic {
                    owner.as_ref().is_some_and(|o| self.traits.contains(o))
                } else {
                    key.0.is_none() || owner == &key.0
                }
            })
            .peekable();
        matching.peek()?;
        Some(matching.all(|(_, p)| *p))
    }

    /// Does the call `path(…)`, written in a file with use-map `uses`, name
    /// only pure workspace fns?
    pub fn call_is_pure(&self, path: &syn::Path, uses: Option<&UseMap>) -> bool {
        callee_key(path, uses).is_some_and(|k| self.resolves(&k) == Some(true))
    }
}

/// `T`, `U`, `T2`: the way a type parameter is spelled, which no type of the
/// workspace is.
fn looks_like_type_param(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && s.len() <= 2
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

struct FnDecl {
    key: FnKey,
    /// Sync, with a body, and nothing in it or its parameters leaves the
    /// process — before the workspace fns it calls are considered.
    clean: bool,
    calls: Vec<FnKey>,
    /// A trait method with no default body: it runs whichever impl the
    /// value has. See [`PureFns::build`].
    dispatch: bool,
    /// Declared in a trait (with or without a default body).
    in_trait: bool,
}

/// Path heads that are never the workspace.
const EXTERNAL_HEADS: &[&str] = &["std", "core", "alloc", "tokio"];

/// The key a call path names, resolving its head through the file's `use`
/// lines. `None` for a path into std or through an I/O root (`fs::read`),
/// which keeps the classification its name gives it.
fn callee_key(path: &syn::Path, uses: Option<&UseMap>) -> Option<FnKey> {
    let split = |q: &str| -> Vec<String> {
        q.split("::")
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let mut segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    if let Some(q) = segs
        .first()
        .and_then(|h| uses.and_then(|u| u.aliases.get(h)))
    {
        let mut full = split(q);
        full.extend(segs.drain(1..));
        segs = full;
    }
    if segs
        .first()
        .is_some_and(|h| EXTERNAL_HEADS.contains(&h.as_str()))
    {
        return None;
    }
    let name = segs.pop()?;
    if segs.iter().any(|s| is_io_root(s)) {
        return None;
    }
    let owner = segs
        .pop()
        .filter(|s| !matches!(s.as_str(), "crate" | "self" | "super" | "Self"));
    Some((owner, name))
}

/// Verbs that are I/O or an external mutation wherever they appear in a body.
/// Narrower than the swallow classifier's lists on purpose: a body is full of
/// `map.get(k)` and `buf.write(…)` that are nothing of the kind, and an
/// ambiguous verb here would make every table lookup impure.
const BODY_EFFECT_VERBS: &[&str] = &[
    "read_to_string",
    "read_to_end",
    "read_dir",
    "metadata",
    "canonicalize",
    "connect",
    "fetch_one",
    "fetch_all",
    "fetch_optional",
    "query_as",
    "query_scalar",
    "execute",
    "commit",
    "rollback",
    "publish",
    "upsert",
    "persist",
    "write_all",
    "flush",
    "sync_all",
    "sync_data",
    "set_permissions",
    "create_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "hard_link",
    "symlink",
    "spawn",
    "kill",
];

/// Words in a parameter's type that say the fn was handed a way out of the
/// process. Matched case-insensitively inside each type segment.
const IO_TYPE_WORDS: &[&str] = &[
    "pool", "conn", "client", "socket", "stream", "file", "path", "database", "storage",
];

struct DeclCollector<'a> {
    uses: Option<&'a UseMap>,
    mods: Vec<String>,
    /// The type of the enclosing `impl`, or the enclosing trait.
    owner: Option<String>,
    /// Inside a `trait` item.
    in_trait: bool,
    out: &'a mut Vec<FnDecl>,
}

impl DeclCollector<'_> {
    fn declare(&mut self, sig: &syn::Signature, body: Option<&syn::Block>) {
        let owner = self.owner.clone().or_else(|| self.mods.last().cloned());
        self.declare_as(owner, sig, body);
    }

    fn declare_as(
        &mut self,
        owner: Option<String>,
        sig: &syn::Signature,
        body: Option<&syn::Block>,
    ) {
        let key = (owner, sig.ident.to_string());
        // A trait method without a default body dispatches to its impls.
        let Some(body) = body else {
            self.out.push(FnDecl {
                key,
                clean: false,
                calls: Vec::new(),
                dispatch: true,
                in_trait: self.in_trait,
            });
            return;
        };
        let mut b = FnBodyScan {
            uses: self.uses,
            self_ty: self.owner.clone(),
            effect: sig.asyncness.is_some() || sig.inputs.iter().any(param_leaves_process),
            calls: Vec::new(),
        };
        b.visit_block(body);
        self.out.push(FnDecl {
            key,
            clean: !b.effect,
            calls: b.calls,
            dispatch: false,
            in_trait: self.in_trait,
        });
    }
}

impl<'ast> Visit<'ast> for DeclCollector<'_> {
    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        self.mods.push(m.ident.to_string());
        visit::visit_item_mod(self, m);
        self.mods.pop();
    }
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.declare(&f.sig, Some(&f.block));
    }
    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        let prev = self.owner.take();
        if let syn::Type::Path(p) = &*i.self_ty {
            self.owner = p.path.segments.last().map(|s| s.ident.to_string());
        }
        let of_trait = i
            .trait_
            .as_ref()
            .and_then(|(_, path, _)| path.segments.last())
            .map(|s| s.ident.to_string());
        for item in &i.items {
            if let syn::ImplItem::Fn(f) = item {
                self.declare(&f.sig, Some(&f.block));
                if let Some(t) = &of_trait {
                    self.declare_as(Some(t.clone()), &f.sig, Some(&f.block));
                }
            }
        }
        self.owner = prev;
    }
    fn visit_item_trait(&mut self, t: &'ast syn::ItemTrait) {
        let prev = self.owner.replace(t.ident.to_string());
        self.in_trait = true;
        for item in &t.items {
            if let syn::TraitItem::Fn(f) = item {
                self.declare(&f.sig, f.default.as_ref());
            }
        }
        self.in_trait = false;
        self.owner = prev;
    }
}

fn param_leaves_process(arg: &syn::FnArg) -> bool {
    let syn::FnArg::Typed(t) = arg else {
        return false;
    };
    struct V(bool);
    impl<'ast> Visit<'ast> for V {
        fn visit_path_segment(&mut self, s: &'ast syn::PathSegment) {
            let name = s.ident.to_string();
            let lower = name.to_lowercase();
            if is_io_root(&name) || IO_TYPE_WORDS.iter().any(|w| lower.contains(w)) {
                self.0 = true;
            }
            visit::visit_path_segment(self, s);
        }
    }
    let mut v = V(false);
    v.visit_type(&t.ty);
    v.0
}

/// One fn body: does it show an effect, and which workspace fns does it call?
struct FnBodyScan<'a> {
    uses: Option<&'a UseMap>,
    self_ty: Option<String>,
    effect: bool,
    calls: Vec<FnKey>,
}

impl FnBodyScan<'_> {
    fn note_verb(&mut self, name: &str) {
        if BODY_EFFECT_VERBS.contains(&name) {
            self.effect = true;
        }
    }
}

impl<'ast> Visit<'ast> for FnBodyScan<'_> {
    fn visit_expr_await(&mut self, e: &'ast syn::ExprAwait) {
        self.effect = true;
        visit::visit_expr_await(self, e);
    }
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            let segs: Vec<String> = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            if let Some(last) = segs.last() {
                self.note_verb(last);
            }
            if segs.iter().rev().skip(1).any(|s| is_io_root(s)) {
                self.effect = true;
            }
            match (segs.first().map(String::as_str), &self.self_ty) {
                // `Self::helper(…)` is the enclosing type's own method.
                (Some("Self"), Some(ty)) if segs.len() == 2 => {
                    self.calls.push((Some(ty.clone()), segs[1].clone()));
                }
                _ => {
                    if let Some(k) = callee_key(&p.path, self.uses) {
                        self.calls.push(k);
                    } else if segs
                        .first()
                        .is_none_or(|h| !EXTERNAL_HEADS.contains(&h.as_str()))
                    {
                        // Through an I/O root once `use` lines are applied.
                        self.effect = true;
                    }
                }
            }
        }
        visit::visit_expr_call(self, c);
    }
    fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
        let method = c.method.to_string();
        self.note_verb(&method);
        match crate::ast::peel_grouping(&c.receiver) {
            // `self.db.insert(…)` — the receiver names the destination.
            syn::Expr::Field(f) => {
                if matches!(&f.member, syn::Member::Named(n) if is_io_root(&n.to_string())) {
                    self.effect = true;
                }
            }
            syn::Expr::Path(p) => {
                if p.path
                    .segments
                    .iter()
                    .any(|s| is_io_root(&s.ident.to_string()))
                {
                    self.effect = true;
                }
                // `self.helper(…)`: the enclosing type's own method.
                if p.path.is_ident("self") {
                    if let Some(ty) = &self.self_ty {
                        self.calls.push((Some(ty.clone()), method));
                    }
                }
            }
            _ => {}
        }
        visit::visit_expr_method_call(self, c);
    }
    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        // `sqlx::query!(…)`, `query_as!(…)`.
        if m.path.segments.iter().any(|s| {
            let n = s.ident.to_string();
            is_io_root(&n) || n.starts_with("query")
        }) {
            self.effect = true;
        }
        for e in crate::macro_scan::macro_exprs(m) {
            self.visit_expr(&e);
        }
    }
    // A nested item is its own declaration, collected on its own.
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_item_impl(&mut self, _: &'ast syn::ItemImpl) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(src: &str) -> PureFns {
        let files = vec![ParsedFile {
            path: std::path::PathBuf::from("src/lib.rs"),
            ast: syn::parse_str(src).expect("test source must parse"),
            module: String::new(),
            derived: Default::default(),
        }];
        let sem = Semantic::build(&files);
        PureFns::build(&files, &sem)
    }

    fn is_pure(p: &PureFns, owner: &str, name: &str) -> Option<bool> {
        p.resolves(&(Some(owner.to_string()), name.to_string()))
    }

    #[test]
    fn a_table_lookup_is_pure_and_io_is_not() {
        let p = build(
            "mod starts {
                 const T: &[(u32, &str)] = &[(1, \"a\")];
                 pub fn read(code: &u32) -> Result<&'static str, String> {
                     T.iter().find(|(k, _)| k == code).map(|(_, v)| *v).ok_or_else(|| format!(\"{code}\"))
                 }
             }
             mod disk {
                 pub fn read_text(p: &str) -> Result<String, String> { slurp(p) }
                 fn slurp(p: &str) -> Result<String, String> {
                     std::fs::read_to_string(p).map_err(|e| e.to_string())
                 }
                 pub async fn get(u: &str) -> Result<String, String> { Ok(u.into()) }
                 pub fn open(p: &std::path::Path) -> Result<(), String> { let _ = p; Ok(()) }
             }
             pub trait Source { fn load(&self) -> Result<String, String>; }",
        );
        assert_eq!(is_pure(&p, "starts", "read"), Some(true));
        for name in ["read_text", "slurp", "get", "open"] {
            assert_eq!(is_pure(&p, "disk", name), Some(false), "{name}");
        }
        assert_eq!(is_pure(&p, "Source", "load"), Some(false));
        assert_eq!(p.resolves(&(None, "read_to_string".into())), None);
    }

    /// FIELD_REPORTS 2026-12-08 #60: `T::read(c)` with `T: Item` runs one of
    /// the workspace's impls of `Item::read`, all of which parse bytes in
    /// hand; one impl that touches the disk makes the dispatch impure.
    #[test]
    fn a_trait_method_is_as_pure_as_its_impls() {
        let src = "pub struct Cursor<'a> { rest: &'a [u8] }
             pub trait Item: Sized { fn read(c: &mut Cursor<'_>) -> Result<Self, ()>; }
             impl Item for u8 {
                 fn read(c: &mut Cursor<'_>) -> Result<u8, ()> {
                     let (h, t) = c.rest.split_first().ok_or(())?; c.rest = t; Ok(*h)
                 }
             }
             impl Item for bool {
                 fn read(c: &mut Cursor<'_>) -> Result<bool, ()> { u8::read(c).map(|b| b != 0) }
             }";
        let p = build(src);
        assert_eq!(is_pure(&p, "Item", "read"), Some(true));
        assert_eq!(is_pure(&p, "T", "read"), Some(true));
        let p = build(&format!(
            "{src}
             impl Item for String {{
                 fn read(_: &mut Cursor<'_>) -> Result<String, ()> {{
                     std::fs::read_to_string(\"x\").map_err(|_| ())
                 }}
             }}"
        ));
        assert_eq!(is_pure(&p, "Item", "read"), Some(false));
        assert_eq!(is_pure(&p, "T", "read"), Some(false));
    }
}
