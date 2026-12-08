//! `uuid-not-v7` — Rust code minting a UUID whose version is not time-ordered
//! (`Uuid::new_v4()`, `Uuid::new_v1()`, `Uuid::now_v1()`), where
//! `Uuid::now_v7()` belongs.
//!
//! **Why it gates.** A v4 is 122 random bits. Used as a key, every insert lands
//! on a random leaf page of each btree that indexes it: once the index outgrows
//! memory that is a random read per insert, page splits leave pages half full,
//! and each first touch of a page after a checkpoint writes a full-page image
//! to the WAL. A v1 is no better — it stores the *low* bits of its timestamp
//! first, so consecutive ids are scattered too. A v7 begins with a millisecond
//! timestamp: it appends like a sequence and sorts by creation time.
//!
//! The SQL half of this question belongs to `dbsqler` (`uuid-not-v7`), which
//! reads column defaults and SQL text. An id minted in Rust and bound as `$1`
//! is invisible to it — `let id = Uuid::new_v4(); query(…).bind(id)` is plain
//! SQL with a parameter — so this check reads the Rust side.
//!
//! **What it leaves alone.**
//!
//! * *Secrets.* A v7 tells anyone holding it when it was made, and carries 74
//!   random bits where a v4 carries 122. A value headed for a name that says
//!   `token`, `secret`, `nonce`, `salt`, `password`, `otp`, `csrf`, `key`, …
//!   stays v4 — unless the name ends in `id`, so `api_key_id` is still an id.
//!   The name is the nearest binding the value flows into (a `let`, a struct
//!   field, an assignment, a `const`), together with any constructor or call
//!   it passes through on the way (`SessionToken::new(Uuid::new_v4())`) and,
//!   when there is no binding, the fn whose value it is.
//! * *Name-based versions.* `new_v3` / `new_v5` are deterministic by design.
//! * *Tests.* `--scope production` (the default) has already stripped them.
//!
//! The vocabulary is dbsqler's, so the two halves agree on which values are
//! ids.

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::ast::{
    fn_span, line_of_span, path_last, path_to_string, peel_expr, type_last_segment, ScopeTracker,
};
use crate::concepts::words_of;
use crate::context::AnalysisCtx;
use crate::emit::{row, site};
use crate::parse::display_path;
use crate::semantic::pat_first_ident;

/// The generators this check flags, with the version each produces.
const OLD_GENERATORS: &[(&str, &str)] = &[("new_v4", "v4"), ("new_v1", "v1"), ("now_v1", "v1")];

/// Name words that mark a value as a secret, which must stay v4.
///
/// dbsqler's list, word for word, so a column it skips and the Rust binding
/// that feeds it are skipped together.
const SECRET_WORDS: &[&str] = &[
    "token",
    "secret",
    "nonce",
    "salt",
    "password",
    "passwd",
    "passphrase",
    "otp",
    "csrf",
    "apikey",
    "key",
];

struct UuidSite {
    file: String,
    line: usize,
    /// The generator as written: `Uuid::new_v4`, `uuid::Uuid::now_v1`.
    call: String,
    version: &'static str,
    /// The names the value flows into, nearest first. Empty when nothing
    /// names it.
    into: Vec<String>,
    /// The enclosing fn label.
    in_fn: String,
    /// The binding the value was given (`let token_id = …`), whose later uses
    /// [`UuidVisitor::walk_fn`] follows one step further.
    bound: Option<String>,
}

impl UuidSite {
    /// The waiver key: the generator's own name, `new_v4`.
    fn generator(&self) -> &str {
        self.call.rsplit("::").next().unwrap_or("")
    }
}

/// One step on the way from a generated value to whatever it is stored in.
struct Destination {
    name: String,
    /// A binding ends the search: the value has a name of its own, and what
    /// encloses the binding says nothing about it (`let id = …` inside
    /// `fn create_session_token`).
    binding: bool,
}

struct UuidVisitor<'a> {
    file: &'a str,
    scope: ScopeTracker,
    dests: Vec<Destination>,
    sites: Vec<UuidSite>,
}

impl UuidVisitor<'_> {
    fn inside(&mut self, name: String, binding: bool, f: impl FnOnce(&mut Self)) {
        self.dests.push(Destination { name, binding });
        f(self);
        self.dests.pop();
    }

    /// The names that describe a value minted here, innermost outward through
    /// the first binding, and that binding's own name.
    fn flows_and_binding(&self) -> (Vec<String>, Option<String>) {
        let mut out = Vec::new();
        for d in self.dests.iter().rev() {
            if !d.name.is_empty() {
                out.push(d.name.clone());
            }
            if d.binding {
                return (out, (!d.name.is_empty()).then(|| d.name.clone()));
            }
        }
        (out, None)
    }

    /// Note a generation unless its destination names a secret. `key` is a
    /// name the caller found that the destination stack cannot see (a JSON key
    /// inside an unparsed macro body).
    fn note_site(&mut self, call: String, version: &'static str, line: usize, key: Option<String>) {
        let mut into: Vec<String> = key.into_iter().collect();
        let (flows, bound) = self.flows_and_binding();
        into.extend(flows);
        if into.iter().any(|n| names_a_secret(n) || never_stored(n)) {
            return;
        }
        self.sites.push(UuidSite {
            file: self.file.to_string(),
            line,
            call,
            version,
            into,
            in_fn: self.scope.enclosing(),
            bound,
        });
    }

    /// A fn body: the fn's own name and return type describe its value when no
    /// binding inside does (`fn new_session_token() -> String`).
    fn walk_fn(&mut self, sig: &syn::Signature, block: &syn::Block) {
        self.scope
            .enter_fn(sig.ident.to_string(), fn_span(sig, block));
        let mut name = sig.ident.to_string();
        if let syn::ReturnType::Type(_, t) = &sig.output {
            if let Some(r) = type_last_segment(t) {
                name = format!("{} -> {}", name, r);
            }
        }
        let before = self.sites.len();
        self.inside(name, true, |v| v.visit_block(block));
        // One step further than the first name: `let token_id = Uuid::new_v4()`
        // is half of `let token = format!("{}.{}", token_id.simple(), …)`, and
        // `let id = format!("pi_{}", Uuid::new_v4())` builds `client_secret:
        // format!("{id}_secret")` (FIELD_REPORTS 2026-12-06 #27). A value that
        // flows into a secret stays v4 whatever it was first called.
        let flows = later_flows(block);
        let fn_sites = self.sites.split_off(before);
        for site in fn_sites {
            let feeds_secret = site.bound.as_ref().is_some_and(|b| {
                let mut reached: Vec<&str> = vec![b.as_str()];
                for _ in 0..2 {
                    for (target, mentions) in &flows {
                        if !reached.contains(&target.as_str())
                            && reached.iter().any(|r| mentions.contains(*r))
                        {
                            reached.push(target.as_str());
                        }
                    }
                }
                reached.iter().skip(1).any(|n| names_a_secret(n))
            });
            if !feeds_secret {
                self.sites.push(site);
            }
        }
        self.scope.leave_fn();
    }

    /// Macro bodies are opaque to `syn`'s visitor. Most of the ones a UUID is
    /// minted inside take comma-separated expressions (`format!`, `vec!`,
    /// `sqlx::query!`), so try that first and get the full destination
    /// analysis; otherwise scan the tokens for the generator path and take the
    /// key just before it (`json!({ "token": Uuid::new_v4() })`).
    fn walk_macro_body(&mut self, m: &syn::Macro) {
        use syn::parse::Parser;
        let mac = m
            .path
            .segments
            .last()
            .map(|s| format!("{}!", s.ident))
            .unwrap_or_default();
        let parsed = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated
            .parse2(m.tokens.clone());
        if let Ok(exprs) = parsed {
            self.inside(mac, false, |v| {
                for e in &exprs {
                    v.visit_expr(e);
                }
            });
            return;
        }
        let toks = flatten(m.tokens.clone());
        for (i, window) in toks.windows(4).enumerate() {
            let [(Tok::Name(ty), line), (Tok::Punct(':'), _), (Tok::Punct(':'), _), (Tok::Name(f), _)] =
                window
            else {
                continue;
            };
            let Some(version) = generator_of(&[ty.clone(), f.clone()]) else {
                continue;
            };
            // Groups are flattened away, so `Uuid::new_v4().as_u128()` reads
            // `Uuid : : new_v4 . as_u128` here: the same entropy use the
            // parsed path leaves alone.
            if let [(Tok::Punct('.'), _), (Tok::Name(m), _), ..] = toks.get(i + 4..).unwrap_or(&[])
            {
                if RAW_BITS.contains(&m.as_str()) {
                    continue;
                }
            }
            // Back over a path prefix (`uuid::`, `sqlx::types::`) to where the
            // path starts, so the key is read in front of the whole of it.
            let mut start = i;
            let mut prefix: Vec<&str> = Vec::new();
            while start >= 3 && toks[start - 2].0.is_punct(':') && toks[start - 1].0.is_punct(':') {
                let Some(seg) = toks[start - 3].0.name() else {
                    break;
                };
                prefix.insert(0, seg);
                start -= 3;
            }
            // `"token": Uuid::new_v4()` / `token = Uuid::new_v4()`: the key
            // sits two tokens before the path, ahead of the `:` or `=`.
            let key = start
                .checked_sub(2)
                .filter(|&k| toks[k + 1].0.is_punct(':') || toks[k + 1].0.is_punct('='))
                .and_then(|k| toks[k].0.name())
                .map(str::to_string);
            prefix.extend([ty.as_str(), f.as_str()]);
            let call = prefix.join("::");
            let line = *line;
            self.inside(mac.clone(), false, |v| {
                v.note_site(call, version, line, key)
            });
        }
    }
}

fn member_name(m: &syn::Member) -> String {
    match m {
        syn::Member::Named(i) => i.to_string(),
        syn::Member::Unnamed(_) => String::new(),
    }
}

impl<'ast> Visit<'ast> for UuidVisitor<'_> {
    fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
        // Called (`Uuid::new_v4()`) and passed (`.unwrap_or_else(Uuid::new_v4)`)
        // alike: the callee of a call is an `ExprPath` too.
        let segs = path_segments(&p.path);
        if let Some(version) = generator_of(&segs) {
            self.note_site(segs.join("::"), version, line_of_span(p.span()), None);
        }
        visit::visit_expr_path(self, p);
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        let name = pat_first_ident(&l.pat).unwrap_or_default();
        if let Some(init) = &l.init {
            self.inside(name, true, |v| {
                v.visit_expr(&init.expr);
                if let Some((_, diverge)) = &init.diverge {
                    v.visit_expr(diverge);
                }
            });
        }
    }

    fn visit_field_value(&mut self, fv: &'ast syn::FieldValue) {
        self.inside(member_name(&fv.member), true, |v| v.visit_expr(&fv.expr));
    }

    fn visit_expr_struct(&mut self, s: &'ast syn::ExprStruct) {
        self.inside(path_last(&s.path), false, |v| {
            visit::visit_expr_struct(v, s)
        });
    }

    fn visit_expr_assign(&mut self, a: &'ast syn::ExprAssign) {
        let name = match &*a.left {
            syn::Expr::Field(f) => member_name(&f.member),
            syn::Expr::Path(p) => path_last(&p.path),
            _ => String::new(),
        };
        self.inside(name, true, |v| v.visit_expr(&a.right));
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        // The callee is visited outside the frame: it may itself be the
        // generator, and its own name is not a destination.
        self.visit_expr(&c.func);
        let name = match &*c.func {
            syn::Expr::Path(p) => path_to_string(&p.path),
            _ => String::new(),
        };
        self.inside(name, false, |v| {
            for a in &c.args {
                v.visit_expr(a);
            }
        });
    }

    /// `Uuid::new_v4().simple().to_string()[..12]` keeps a prefix, and the
    /// first 12 hex digits of a v7 are its millisecond timestamp: a short
    /// prefix needs the randomness up front (FIELD_REPORTS 2026-12-06 #27).
    fn visit_expr_index(&mut self, ix: &'ast syn::ExprIndex) {
        if short_prefix(&ix.index) && from_generator(&ix.expr) {
            return;
        }
        visit::visit_expr_index(self, ix);
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        // `Uuid::new_v4().into_bytes()` is a random-number source, not an id:
        // its bits become a code, a seed, a coordinate. A v7 would put its
        // timestamp in exactly the bytes such code reads first.
        let as_entropy = RAW_BITS.contains(&m.method.to_string().as_str())
            && matches!(peel_expr(&m.receiver), syn::Expr::Call(c)
                if matches!(&*c.func, syn::Expr::Path(p) if generator_of(&path_segments(&p.path)).is_some()));
        if !as_entropy {
            self.visit_expr(&m.receiver);
        }
        self.inside(m.method.to_string(), false, |v| {
            for a in &m.args {
                v.visit_expr(a);
            }
        });
    }

    fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
        self.scope.enter_mod(m.ident.to_string());
        visit::visit_item_mod(self, m);
        self.scope.leave_mod();
    }

    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.walk_fn(&f.sig, &f.block);
    }

    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.walk_fn(&f.sig, &f.block);
    }

    fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
        if let Some(b) = &f.default {
            self.walk_fn(&f.sig, b);
        }
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        let t = type_last_segment(&i.self_ty).unwrap_or_default();
        self.scope.enter_impl(t.clone());
        // `impl Default for SessionToken { fn default() -> Self { … } }` — the
        // type is what the value becomes.
        self.inside(t, false, |v| visit::visit_item_impl(v, i));
        self.scope.leave_impl();
    }

    fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
        self.inside(c.ident.to_string(), true, |v| v.visit_expr(&c.expr));
    }

    fn visit_item_static(&mut self, s: &'ast syn::ItemStatic) {
        self.inside(s.ident.to_string(), true, |v| v.visit_expr(&s.expr));
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.walk_macro_body(m);
        visit::visit_macro(self, m);
    }
}

/// Accessors that hand back a UUID's raw bits. A fresh v4 read through one of
/// these is being used as 122 bits of randomness, which a v7 does not have in
/// its leading bytes.
const RAW_BITS: &[&str] = &[
    "into_bytes",
    "as_bytes",
    "to_bytes_le",
    "as_u128",
    "to_u128_le",
    "as_u64_pair",
    "as_fields",
    "to_fields_le",
];

/// Names a value is never stored under: the JWT ID claim is written into a
/// signed token and nowhere else (RFC 7519 §4.1.7), the "never stored" case.
fn never_stored(name: &str) -> bool {
    name.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|i| i == "jti")
}

/// `[..n]` / `[0..n]` with `n` under 13 hex digits — inside a v7's timestamp.
fn short_prefix(index: &syn::Expr) -> bool {
    let syn::Expr::Range(r) = peel_expr(index) else {
        return false;
    };
    let start_ok = match r.start.as_deref() {
        None => true,
        Some(syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(i),
            ..
        })) => i.base10_digits() == "0",
        _ => false,
    };
    let end_small = matches!(r.end.as_deref(), Some(syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Int(i), .. }))
        if i.base10_parse::<u32>().is_ok_and(|n| n < 13));
    start_ok && end_small
}

/// Does this expression render a freshly generated UUID — a generator call
/// under `.simple()`, `.to_string()` and the like?
fn from_generator(e: &syn::Expr) -> bool {
    match peel_expr(e) {
        syn::Expr::MethodCall(m) => from_generator(&m.receiver),
        syn::Expr::Call(c) => {
            matches!(&*c.func, syn::Expr::Path(p) if generator_of(&path_segments(&p.path)).is_some())
        }
        _ => false,
    }
}

/// Every `let x = …`, struct field `f: …` and assignment in a fn body, with
/// the names its value mentions — `format!("{id}_secret")` mentions `id`.
fn later_flows(block: &syn::Block) -> Vec<(String, std::collections::BTreeSet<String>)> {
    struct V(Vec<(String, std::collections::BTreeSet<String>)>);
    fn mentions(e: &syn::Expr) -> std::collections::BTreeSet<String> {
        struct M(std::collections::BTreeSet<String>);
        impl<'ast> Visit<'ast> for M {
            fn visit_ident(&mut self, i: &'ast proc_macro2::Ident) {
                self.0.insert(i.to_string());
            }
            fn visit_macro(&mut self, m: &'ast syn::Macro) {
                tokens(&m.tokens, &mut self.0);
            }
        }
        fn tokens(ts: &proc_macro2::TokenStream, out: &mut std::collections::BTreeSet<String>) {
            for tt in ts.clone() {
                match tt {
                    proc_macro2::TokenTree::Ident(i) => {
                        out.insert(i.to_string());
                    }
                    proc_macro2::TokenTree::Literal(l) => {
                        // Inline captures: `{id}`, `{id:?}`.
                        let s = l.to_string();
                        for part in s.split('{').skip(1) {
                            let name: String = part
                                .chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect();
                            if !name.is_empty() {
                                out.insert(name);
                            }
                        }
                    }
                    proc_macro2::TokenTree::Group(g) => tokens(&g.stream(), out),
                    proc_macro2::TokenTree::Punct(_) => {}
                }
            }
        }
        let mut m = M(Default::default());
        m.visit_expr(e);
        m.0
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_local(&mut self, l: &'ast syn::Local) {
            if let (Some(name), Some(init)) = (pat_first_ident(&l.pat), &l.init) {
                self.0.push((name, mentions(&init.expr)));
            }
            visit::visit_local(self, l);
        }
        fn visit_field_value(&mut self, fv: &'ast syn::FieldValue) {
            self.0.push((member_name(&fv.member), mentions(&fv.expr)));
            visit::visit_field_value(self, fv);
        }
        fn visit_expr_assign(&mut self, a: &'ast syn::ExprAssign) {
            let name = match &*a.left {
                syn::Expr::Field(f) => member_name(&f.member),
                syn::Expr::Path(p) => path_last(&p.path),
                _ => String::new(),
            };
            self.0.push((name, mentions(&a.right)));
            visit::visit_expr_assign(self, a);
        }
    }
    let mut v = V(Vec::new());
    v.visit_block(block);
    v.0
}

fn path_segments(p: &syn::Path) -> Vec<String> {
    p.segments.iter().map(|s| s.ident.to_string()).collect()
}

/// `Some(version)` when a path names an old generator: `Uuid::new_v4` and
/// longer spellings of it (`uuid::Uuid::new_v4`, `sqlx::types::Uuid::new_v4`).
/// A bare `new_v4` is not taken — without the type it could be anything.
fn generator_of(segs: &[String]) -> Option<&'static str> {
    let [.., ty, f] = segs else {
        return None;
    };
    if ty != "Uuid" {
        return None;
    }
    OLD_GENERATORS
        .iter()
        .find(|(name, _)| name == f)
        .map(|(_, v)| *v)
}

/// Does this name say its value is a secret? A secret word anywhere in it,
/// unless the name's last word is `id` (`api_key_id`, `TokenId`).
///
/// A rendered path or signature (`SessionToken::new`, `issue -> SessionToken`)
/// is judged one identifier at a time, so the `id` exemption looks at the end
/// of each name rather than of the whole string.
fn names_a_secret(name: &str) -> bool {
    name.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|ident| !ident.is_empty())
        .any(|ident| {
            let w = words_of(ident);
            if w.last().map(String::as_str) == Some("id") {
                return false;
            }
            w.iter().any(|word| {
                let singular = word.strip_suffix('s').unwrap_or(word);
                SECRET_WORDS.contains(&word.as_str()) || SECRET_WORDS.contains(&singular)
            })
        })
}

/// A flattened macro token: just enough to find `Uuid :: new_v4` and the key in
/// front of it.
enum Tok {
    Name(String),
    Punct(char),
    Other,
}

impl Tok {
    /// The identifier or string-literal text, if this token is one.
    fn name(&self) -> Option<&str> {
        match self {
            Tok::Name(n) => Some(n),
            Tok::Punct(_) | Tok::Other => None,
        }
    }

    fn is_punct(&self, c: char) -> bool {
        match self {
            Tok::Punct(p) => *p == c,
            Tok::Name(_) | Tok::Other => false,
        }
    }
}

fn flatten(ts: proc_macro2::TokenStream) -> Vec<(Tok, usize)> {
    let mut out = Vec::new();
    for tt in ts {
        match tt {
            proc_macro2::TokenTree::Group(g) => out.extend(flatten(g.stream())),
            proc_macro2::TokenTree::Ident(i) => {
                out.push((Tok::Name(i.to_string()), line_of_span(i.span())))
            }
            proc_macro2::TokenTree::Punct(p) => {
                out.push((Tok::Punct(p.as_char()), line_of_span(p.span())))
            }
            proc_macro2::TokenTree::Literal(l) => {
                let s = l.to_string();
                // A string literal can be a key (`"token": …`); nothing else
                // can name a destination.
                let tok = match s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    Some(inner) => Tok::Name(inner.to_string()),
                    None => Tok::Other,
                };
                out.push((tok, line_of_span(l.span())))
            }
        }
    }
    out
}

pub fn run(ctx: &AnalysisCtx) -> anyhow::Result<usize> {
    let mut sites: Vec<UuidSite> = Vec::new();
    for f in ctx.files {
        let file = display_path(&f.path);
        let mut v = UuidVisitor {
            file: &file,
            scope: ScopeTracker::new(f.module.clone()).with_spans(ctx.spans),
            dests: Vec::new(),
            sites: Vec::new(),
        };
        v.visit_file(&f.ast);
        sites.extend(v.sites);
    }
    sites.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
    sites.dedup_by(|a, b| a.file == b.file && a.line == b.line && a.call == b.call);
    ctx.retain_changed(&mut sites, |s| s.file.as_str());

    // Keyed by the generator (`new_v4`), so a waiver above a line that mints
    // two kinds retires only the one it names.
    let waived = ctx.retain_unsuppressed("uuid-not-v7", &mut sites, |s| {
        crate::suppress::Site::keyed(s.file.as_str(), s.line, s.generator())
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for s in &sites {
            let into = if s.into.is_empty() {
                "-".to_string()
            } else {
                s.into.join(" ← ")
            };
            row!(
                ctx.out,
                "version" => s.version.to_string(),
                "call" => s.call.clone(),
                "into" => into,
                "in" => s.in_fn.clone(),
                "at" => site(&s.file, s.line),
            );
            ctx.suggest("uuid-not-v7", Some(s.generator()), today, (&s.file, s.line));
        }
    }
    ctx.out.summary(&format!(
        "({} non-time-ordered UUID generation(s){}; fix: Uuid::now_v7() with the uuid \
         crate's \"v7\" feature; explain: uuid-not-v7)",
        sites.len(),
        ctx.waived_note(waived)
    ));
    Ok(sites.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names_are_recognised_with_the_id_exemption() {
        for n in [
            "session_token",
            "nonce",
            "SessionToken::new",
            "api_key",
            "ApiKey",
            "apikey",
            "csrf",
            "reset_password",
            "issue -> SessionToken",
            "refresh_tokens",
        ] {
            assert!(names_a_secret(n), "{n} should read as a secret");
        }
        for n in [
            "id",
            "user_id",
            "api_key_id",
            "TokenId",
            "order",
            "Uuid::new_v4",
            "monkey",
        ] {
            assert!(!names_a_secret(n), "{n} should not read as a secret");
        }
    }

    #[test]
    fn only_typed_old_generators_match() {
        let s = |p: &str| p.split("::").map(String::from).collect::<Vec<_>>();
        assert_eq!(generator_of(&s("Uuid::new_v4")), Some("v4"));
        assert_eq!(generator_of(&s("uuid::Uuid::now_v1")), Some("v1"));
        assert_eq!(generator_of(&s("Uuid::now_v7")), None);
        assert_eq!(generator_of(&s("Uuid::new_v5")), None);
        assert_eq!(generator_of(&s("new_v4")), None);
    }
}
