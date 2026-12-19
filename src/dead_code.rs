use std::collections::BTreeSet;

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::{self, Visit};

use crate::ast::{fn_visits, local_scope_visits, path_to_string, scope_visits, ScopeTracker};
use crate::callers::LocalScopes;
use crate::context::AnalysisCtx;
use crate::emit::row;
use crate::parse::ParsedFile;

/// Build a set of every "called" last-segment name we observe across the tree,
/// attributed to the item whose body named it.
///
/// The attribution is what `--transitive` runs on. A call set that is one flat
/// set of names cannot answer "and what would be dead once these three go",
/// because it cannot subtract the names those three contributed. Keeping the
/// per-item breakdown costs one map and makes the fixed point a set union.
struct CallSink {
    /// Names used outside any fn body: module-level consts and statics, struct
    /// field attributes, `macro_rules!` definitions. These never go away as a
    /// consequence of deleting a fn.
    outside: BTreeSet<String>,
    /// Per fn, the names its own body used.
    per_item: std::collections::BTreeMap<String, BTreeSet<String>>,
    /// Qualified path of the fn currently being walked, innermost last.
    stack: Vec<String>,
    scope: ScopeTracker,
    /// The bare names bound locally where the walk currently is. A `let dir`,
    /// a closure named `dir`, a `for dir in …` — every later `dir` in that
    /// scope names the binding, not `geom::dir`, and must not count as a call
    /// of it. Without this, one real project's `pub fn dir` stayed off the
    /// list for as long as any test kept a local of the same name, and the
    /// reader had to prove it dead with `grep`. Same tracker `callers` uses,
    /// so the two checks agree on what a local is.
    scopes: LocalScopes,
    /// What the tree's types declare, for typing a method call's receiver.
    facts: TypeFacts,
    /// Per fn being walked, innermost last: its locals whose type is certain.
    /// See [`TypeFacts::locals_of`].
    local_types: Vec<std::collections::HashMap<String, String>>,
}

/// What the tree's types declare: enough to say which type's method a call
/// on a local runs (FIELD_REPORTS 2026-12-08 #64).
#[derive(Default)]
struct TypeFacts {
    /// The tree's struct, enum and union names.
    types: BTreeSet<String>,
    /// Per type, the methods its own (non-trait) `impl` blocks declare.
    inherent: std::collections::HashMap<String, BTreeSet<String>>,
    /// `(Type, fn)` for an associated fn returning `Self` or `Type` (`false`),
    /// or a `Result`/`Option` of it (`true`, typed only after `?`).
    ctors: std::collections::HashMap<(String, String), bool>,
}

impl TypeFacts {
    fn of(files: &[ParsedFile]) -> Self {
        struct V(TypeFacts);
        impl<'ast> Visit<'ast> for V {
            fn visit_item_struct(&mut self, i: &'ast syn::ItemStruct) {
                self.0.types.insert(i.ident.to_string());
            }
            fn visit_item_enum(&mut self, i: &'ast syn::ItemEnum) {
                self.0.types.insert(i.ident.to_string());
            }
            fn visit_item_union(&mut self, i: &'ast syn::ItemUnion) {
                self.0.types.insert(i.ident.to_string());
            }
            fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
                if i.trait_.is_none() {
                    let ty = crate::ast::type_short(&i.self_ty);
                    for item in &i.items {
                        let syn::ImplItem::Fn(f) = item else { continue };
                        let name = f.sig.ident.to_string();
                        self.0
                            .inherent
                            .entry(ty.clone())
                            .or_default()
                            .insert(name.clone());
                        if let syn::ReturnType::Type(_, ret) = &f.sig.output {
                            if let Some(wrapped) = returns_self(ret, &ty) {
                                self.0.ctors.insert((ty.clone(), name), wrapped);
                            }
                        }
                    }
                }
                visit::visit_item_impl(self, i);
            }
        }
        let mut v = V(TypeFacts::default());
        for f in files {
            v.visit_file(&f.ast);
        }
        v.0
    }

    /// The type of `ty` if it is one of the tree's, references peeled.
    fn own_type(&self, ty: &syn::Type) -> Option<String> {
        let t = crate::ast::type_short(ty);
        self.types.contains(&t).then_some(t)
    }

    /// The type an initialiser certainly has: `Type { … }`, `Type::new(…)`
    /// where `new` returns `Self`, or `Type::open(…)?` where it returns a
    /// `Result` of it.
    fn type_of_init(&self, e: &syn::Expr) -> Option<String> {
        let (call, tried) = match crate::ast::peel_grouping(e) {
            syn::Expr::Struct(st) => {
                let t = st.path.segments.last()?.ident.to_string();
                return self.types.contains(&t).then_some(t);
            }
            syn::Expr::Try(t) => (crate::ast::peel_grouping(&t.expr), true),
            other => (other, false),
        };
        let syn::Expr::Call(c) = call else {
            return None;
        };
        let syn::Expr::Path(p) = crate::ast::peel_grouping(&c.func) else {
            return None;
        };
        let n = p.path.segments.len();
        if n < 2 {
            return None;
        }
        let ty = p.path.segments[n - 2].ident.to_string();
        let f = p.path.segments[n - 1].ident.to_string();
        (self.ctors.get(&(ty.clone(), f)) == Some(&tried) && self.types.contains(&ty)).then_some(ty)
    }

    /// A fn's locals and parameters whose type is certain, each bound once
    /// in it (any second binding of the name, in a closure, an arm or a
    /// shadowing `let`, leaves it untyped).
    fn locals_of(
        &self,
        sig: &syn::Signature,
        block: Option<&syn::Block>,
    ) -> std::collections::HashMap<String, String> {
        struct V<'f> {
            facts: &'f TypeFacts,
            seen: std::collections::HashMap<String, usize>,
            typed: std::collections::HashMap<String, String>,
        }
        impl<'ast> Visit<'ast> for V<'_> {
            fn visit_pat_ident(&mut self, p: &'ast syn::PatIdent) {
                *self.seen.entry(p.ident.to_string()).or_default() += 1;
                visit::visit_pat_ident(self, p);
            }
            fn visit_local(&mut self, l: &'ast syn::Local) {
                let (ident, ty) = match &l.pat {
                    syn::Pat::Ident(i) => (Some(&i.ident), None),
                    syn::Pat::Type(pt) => match &*pt.pat {
                        syn::Pat::Ident(i) => (Some(&i.ident), self.facts.own_type(&pt.ty)),
                        _ => (None, None),
                    },
                    _ => (None, None),
                };
                if let Some(ident) = ident {
                    let ty = ty.or_else(|| {
                        l.init
                            .as_ref()
                            .and_then(|i| self.facts.type_of_init(&i.expr))
                    });
                    if let Some(ty) = ty {
                        self.typed.insert(ident.to_string(), ty);
                    }
                }
                visit::visit_local(self, l);
            }
        }
        let mut v = V {
            facts: self,
            seen: std::collections::HashMap::new(),
            typed: std::collections::HashMap::new(),
        };
        for arg in &sig.inputs {
            if let syn::FnArg::Typed(pt) = arg {
                if let (syn::Pat::Ident(i), Some(ty)) = (&*pt.pat, self.own_type(&pt.ty)) {
                    v.typed.insert(i.ident.to_string(), ty);
                }
                v.visit_pat(&pt.pat);
            }
        }
        if let Some(b) = block {
            v.visit_block(b);
        }
        let seen = v.seen;
        v.typed.retain(|name, _| seen.get(name) == Some(&1));
        v.typed
    }
}

/// Does `ret` name `Self` or `ty`: `Some(false)` directly, `Some(true)` as
/// the first argument of a `Result` or `Option`?
fn returns_self(ret: &syn::Type, ty: &str) -> Option<bool> {
    let syn::Type::Path(p) = ret else { return None };
    let last = p.path.segments.last()?;
    let is_self = |id: &syn::Ident| id == "Self" || id == ty;
    if is_self(&last.ident) && matches!(last.arguments, syn::PathArguments::None) {
        return Some(false);
    }
    if last.ident == "Result" || last.ident == "Option" {
        if let syn::PathArguments::AngleBracketed(a) = &last.arguments {
            if let Some(syn::GenericArgument::Type(syn::Type::Path(inner))) = a.args.first() {
                let seg = inner.path.segments.last()?;
                if is_self(&seg.ident) && matches!(seg.arguments, syn::PathArguments::None) {
                    return Some(true);
                }
            }
        }
    }
    None
}

impl CallSink {
    fn new(facts: TypeFacts) -> Self {
        CallSink {
            outside: BTreeSet::new(),
            per_item: std::collections::BTreeMap::new(),
            stack: Vec::new(),
            scope: ScopeTracker::new(""),
            scopes: LocalScopes::default(),
            facts,
            local_types: Vec::new(),
        }
    }

    /// The type of a method call's receiver when it is a local of certain
    /// type that declares `method` itself: inherent methods are found first,
    /// so the call runs that type's and no other's.
    fn receiver_type(&self, receiver: &syn::Expr, method: &str) -> Option<String> {
        let mut e = crate::ast::peel_grouping(receiver);
        while let syn::Expr::Reference(r) = e {
            e = crate::ast::peel_grouping(&r.expr);
        }
        let syn::Expr::Path(p) = e else { return None };
        let name = p.path.get_ident()?.to_string();
        let ty = self.local_types.last()?.get(&name)?;
        self.facts
            .inherent
            .get(ty)
            .is_some_and(|m| m.contains(method))
            .then(|| ty.clone())
    }

    fn saw(&mut self, name: String) {
        match self.stack.last() {
            Some(owner) => {
                self.per_item.entry(owner.clone()).or_default().insert(name);
            }
            None => {
                self.outside.insert(name);
            }
        }
    }

    /// Every name in play once the bodies of `gone` are removed from the tree.
    fn called_without(&self, gone: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = self.outside.clone();
        for (owner, names) in &self.per_item {
            if gone.contains(owner) {
                continue;
            }
            out.extend(names.iter().cloned());
        }
        out
    }

    fn called(&self) -> BTreeSet<String> {
        self.called_without(&BTreeSet::new())
    }

    /// A written-as-called path, unless a local binding captures it. A bare
    /// `dir` under a `let dir` is that local; `geom::dir`, `Self::dir` and
    /// `.dir()` always name the item, however many locals share the name.
    fn saw_path(&mut self, path: &str) {
        if self.scopes.shadows_path(path) {
            return;
        }
        let last = crate::ast::last_segment(path).to_string();
        self.saw(last);
    }

    /// Open a fn: everything walked from here belongs to it until [`Self::leave_fn`].
    /// Shared by every fn-shaped visit method — see [`fn_visits`].
    fn enter_fn(&mut self, sig: &syn::Signature, block: Option<&syn::Block>) {
        let q = self.scope.qualify(&sig.ident.to_string());
        self.stack.push(q);
        let locals = self.facts.locals_of(sig, block);
        self.local_types.push(locals);
    }

    /// Close it.
    fn leave_fn(&mut self, _sig: &syn::Signature, _block: Option<&syn::Block>) {
        self.stack.pop();
        self.local_types.pop();
    }
}

impl<'ast> Visit<'ast> for CallSink {
    scope_visits!(item_mod, item_impl, item_trait);
    // The three fn shapes differ only in the `syn` type they carry, which is
    // what this macro is for. Written out, they were three bodies one edit
    // apart and `near-clones` said so on the first run over this file.
    fn_visits!(around enter_fn, leave_fn; item_fn, impl_item_fn, trait_item_fn);

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*e.func {
            self.saw_path(&path_to_string(&p.path));
        }
        visit::visit_expr_call(self, e);
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        let method = e.method.to_string();
        match self.receiver_type(&e.receiver, &method) {
            Some(ty) => self.saw(format!("typed:{ty}.{method}")),
            None => self.saw(method),
        }
        visit::visit_expr_method_call(self, e);
    }

    fn visit_expr_path(&mut self, e: &'ast syn::ExprPath) {
        // Track fn-references-as-values (`let f = some_fn; f();`) too.
        self.saw_path(&path_to_string(&e.path));
        visit::visit_expr_path(self, e);
    }

    // The binding walk — `let`, closure heads, arms, `for` and `if let`
    // patterns — shared with `callers`, so both checks draw the same line
    // between a local and an item. See the macro.
    local_scope_visits!();

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if let Some(last) = m.path.segments.last() {
            self.saw(last.ident.to_string());
        }
        let reading = crate::macro_scan::read(m);
        for expr in &reading.exprs {
            self.visit_expr(expr);
        }
        // A `view!` or `json!` body read in full has handed over every
        // expression in it, so its names went through the walk above — local
        // scoping included. Collecting its raw identifiers as well would count
        // `let check_in = ServerAction::<CheckIn>::new()` followed by
        // `<ActionForm action=check_in>` as a use of `fn check_in`
        // (FIELD_REPORTS 2026-12-06 #8).
        if crate::macro_scan::is_markup_macro(m) && reading.dark == 0 {
            return;
        }
        // Then every identifier in the raw tokens, whether or not the body
        // parsed as expressions.
        //
        // `macro_exprs` parses chunk-by-chunk and keeps what it can, so a body
        // like `row!(out, "age" => age_str(w))` yields `out` and silently drops
        // the arm containing the call — the fn then looks dead while being
        // called on that very line. It is not even reported as a blind spot,
        // because the parse partially succeeded.
        //
        // A call-set only needs "might this name be called", and the check
        // already declares itself heuristic. Over-collecting costs a missed
        // dead fn; under-collecting sends someone to delete live code. This is
        // the same treatment `visit_item_macro` already gives `macro_rules!`
        // bodies, for the same reason.
        let mut names = BTreeSet::new();
        collect_idents(&m.tokens, &mut names);
        for n in names {
            self.saw(n);
        }
    }

    /// Type-shaped names (CamelCase segments) in any path, recorded as
    /// `type:<Name>` so they never collide with a fn's name. They are what
    /// keeps a Leptos `#[server]` fn alive: its uses are its generated struct
    /// (`ServerAction::<OpenVisit>`, `OpenVisit { … }`), not its name.
    fn visit_path(&mut self, p: &'ast syn::Path) {
        for seg in &p.segments {
            if seg
                .ident
                .to_string()
                .starts_with(|c: char| c.is_ascii_uppercase())
            {
                self.saw(format!("type:{}", seg.ident));
            }
        }
        visit::visit_path(self, p);
    }

    /// Functions named inside an attribute — as a string, or as an expression.
    ///
    /// `#[serde(default = "default_true")]` is a real call — the derive expands
    /// it into one — but the name lives in a string literal, so no amount of
    /// expression walking finds it. Same for `with` / `serialize_with` /
    /// `deserialize_with`, and for the equivalents in other derive ecosystems.
    ///
    /// Rather than allow-list attribute names (the next crate spells it
    /// differently), take every string literal in every attribute and, if it
    /// parses as a path, count its last segment as called. A string that is a
    /// bare identifier is almost never prose, and the cost of being wrong is a
    /// missed dead fn rather than a live one reported dead.
    ///
    /// The other half is bare expressions. `clap` spells the same idea without
    /// quotes:
    ///
    /// ```ignore
    /// #[arg(long, default_value_t = default_points())]
    /// pub points: usize,
    /// ```
    ///
    /// The derive expands that into a call, but it lives in an attribute's
    /// token stream, which the AST walk does not enter — so on a real
    /// `clap`-derive CLI all four default helpers were reported dead, in a
    /// *gating* check, holding the agent loop open on code where deleting any
    /// of them is a compile error. Every identifier in the token stream is
    /// counted, the same treatment macro bodies already get above: the bias is
    /// deliberately toward missing a dead fn over reporting a live one.
    fn visit_attribute(&mut self, a: &'ast syn::Attribute) {
        match &a.meta {
            // `#[serde(default = "f", with = "m")]` — the interesting case.
            syn::Meta::List(ml) => {
                let mut names = BTreeSet::new();
                collect_path_strings(&ml.tokens, &mut names);
                // `#[arg(default_value_t = f())]`, `#[arg(value_parser = f)]`.
                // Doc comments are `Meta::NameValue`, so no prose reaches here.
                collect_idents(&ml.tokens, &mut names);
                for n in names {
                    self.saw(n);
                }
            }
            // `#[doc = "…"]` lands here too; prose fails the path test.
            syn::Meta::NameValue(nv) => {
                if let syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) = &nv.value
                {
                    let mut names = BTreeSet::new();
                    insert_if_path(&s.value(), &mut names);
                    for n in names {
                        self.saw(n);
                    }
                }
            }
            syn::Meta::Path(_) => {}
        }
        visit::visit_attribute(self, a);
    }

    fn visit_item_macro(&mut self, im: &'ast syn::ItemMacro) {
        // `macro_rules! foo { ... }` definitions: walk the body tokens and
        // treat every identifier as "potentially called." Otherwise a fn
        // referenced only from a custom macro expansion would look dead.
        let is_macro_rules = im
            .mac
            .path
            .segments
            .last()
            .map(|s| s.ident == "macro_rules")
            .unwrap_or(false);
        if is_macro_rules {
            let mut names = BTreeSet::new();
            collect_idents(&im.mac.tokens, &mut names);
            for n in names {
                self.saw(n);
            }
        }
        visit::visit_item_macro(self, im);
    }
}

/// Last segments of every string literal in `ts` that looks like a path
/// (`"default_true"`, `"crate::ser::as_secs"`). Non-path strings — sentences,
/// globs, format specs — are skipped.
fn collect_path_strings(ts: &TokenStream, out: &mut BTreeSet<String>) {
    for tt in ts.clone() {
        match tt {
            TokenTree::Literal(l) => {
                let s = l.to_string();
                if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                    insert_if_path(inner, out);
                }
            }
            TokenTree::Group(g) => collect_path_strings(&g.stream(), out),
            _ => {}
        }
    }
}

/// Record `s`'s last segment if `s` is shaped like a Rust path. Prose, globs,
/// and format strings all fail the test, so `#[doc = "…"]` contributes nothing.
fn insert_if_path(s: &str, out: &mut BTreeSet<String>) {
    if s.is_empty() {
        return;
    }
    let is_path = s.split("::").all(|seg| {
        !seg.is_empty()
            && !seg.starts_with(|c: char| c.is_ascii_digit())
            && seg.chars().all(|c| c.is_alphanumeric() || c == '_')
    });
    if is_path {
        if let Some(last) = s.rsplit("::").next() {
            out.insert(last.to_string());
        }
    }
}

fn collect_idents(ts: &TokenStream, out: &mut BTreeSet<String>) {
    for tt in ts.clone() {
        match tt {
            TokenTree::Ident(id) => {
                out.insert(id.to_string());
            }
            TokenTree::Group(g) => collect_idents(&g.stream(), out),
            _ => {}
        }
    }
}

/// Leptos `#[server]` fns, by `(file, line)` of their name → the struct the
/// attribute generates for them. Keyed by site, not name: a plain
/// `update_config` elsewhere in the tree is not kept alive by a `#[server]
/// update_config` in a portal. The fn's callers use the struct (`ServerAction::<OpenVisit>`,
/// `.dispatch(OpenVisit { … })`) and never spell the fn, so it is used when
/// the struct is. The struct is `#[server(Name, …)]` / `#[server(name =
/// Name)]` when the attribute says, otherwise the fn's name in PascalCase.
fn server_structs(files: &[ParsedFile]) -> std::collections::BTreeMap<(String, usize), String> {
    struct V<'a> {
        file: &'a str,
        out: std::collections::BTreeMap<(String, usize), String>,
    }
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            for a in &f.attrs {
                if a.path()
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == "server")
                {
                    let name = server_struct_name(a)
                        .unwrap_or_else(|| pascal_case(&f.sig.ident.to_string()));
                    self.out.insert(
                        (self.file.to_string(), crate::ast::line_of(&f.sig.ident)),
                        name,
                    );
                }
            }
            visit::visit_item_fn(self, f);
        }
    }
    let mut out = std::collections::BTreeMap::new();
    for f in files {
        let file = crate::parse::display_path(&f.path);
        let mut v = V {
            file: &file,
            out: std::mem::take(&mut out),
        };
        v.visit_file(&f.ast);
        out = v.out;
    }
    out
}

/// The struct name an `#[server(…)]` attribute gives: its first positional
/// identifier, or `name = Name`.
fn server_struct_name(a: &syn::Attribute) -> Option<String> {
    let syn::Meta::List(ml) = &a.meta else {
        return None;
    };
    let toks: Vec<TokenTree> = ml.tokens.clone().into_iter().collect();
    for (i, t) in toks.iter().enumerate() {
        if let TokenTree::Ident(id) = t {
            let is_assign =
                matches!(toks.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '=');
            if id == "name" && is_assign {
                if let Some(TokenTree::Ident(v)) = toks.get(i + 2) {
                    return Some(v.to_string());
                }
            }
            if i == 0 && !is_assign {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn pascal_case(snake: &str) -> String {
    snake
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect()
}

/// Every type-shaped name the tree refers to from *outside* that type's own
/// `impl` blocks: in a path, a signature, a field, a generic argument, or
/// (conservatively) any identifier in a macro body that was not read in full.
///
/// An `impl Foo` header is not a reference, and neither is `Foo` written
/// inside one of `Foo`'s own methods — `UserDomain::new` building a
/// `UserDomain` constructs nothing if nothing calls it. A `use` line is not a
/// path and is not walked. A type absent from this set is never constructed
/// or named, so none of its inherent methods can run (FIELD_REPORTS
/// 2026-12-06 #9).
fn referenced_types(files: &[ParsedFile]) -> BTreeSet<String> {
    struct V {
        own: Vec<String>,
        out: BTreeSet<String>,
    }
    impl V {
        fn note(&mut self, name: String) {
            if name.starts_with(|c: char| c.is_ascii_uppercase()) && self.own.last() != Some(&name)
            {
                self.out.insert(name);
            }
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
            let own = crate::ast::type_short(&i.self_ty);
            // A trait impl still names the trait; the self type is skipped.
            if let Some((tr, _)) = &i.trait_ {
                self.visit_path(tr);
            }
            for g in &i.generics.params {
                self.visit_generic_param(g);
            }
            self.own.push(own);
            for item in &i.items {
                self.visit_impl_item(item);
            }
            self.own.pop();
        }
        fn visit_path(&mut self, p: &'ast syn::Path) {
            for seg in &p.segments {
                self.note(seg.ident.to_string());
            }
            visit::visit_path(self, p);
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            let reading = crate::macro_scan::read(m);
            for e in &reading.exprs {
                self.visit_expr(e);
            }
            if !(crate::macro_scan::is_markup_macro(m) && reading.dark == 0) {
                let mut names = BTreeSet::new();
                collect_idents(&m.tokens, &mut names);
                for n in names {
                    self.note(n);
                }
            }
        }
        fn visit_item_macro(&mut self, im: &'ast syn::ItemMacro) {
            let mut names = BTreeSet::new();
            collect_idents(&im.mac.tokens, &mut names);
            for n in names {
                self.note(n);
            }
        }
        fn visit_attribute(&mut self, a: &'ast syn::Attribute) {
            if let syn::Meta::List(ml) = &a.meta {
                let mut names = BTreeSet::new();
                collect_idents(&ml.tokens, &mut names);
                collect_path_strings(&ml.tokens, &mut names);
                for n in names {
                    self.note(n);
                }
            }
        }
    }
    let mut v = V {
        own: Vec::new(),
        out: BTreeSet::new(),
    };
    for f in files {
        v.visit_file(&f.ast);
    }
    v.out
}

/// Candidate defns come from `ctx.idx` (built over the user-scoped files);
/// `call_source` is the FULL tree so production items called only from tests
/// aren't false-flagged as dead.
/// Every name `dead-code` believes is called, by its own independent
/// mechanism: raw identifier collection rather than call-site matching —
/// less the bare names a local binding has captured at the point of use,
/// which is the one thing both mechanisms agree is not a call.
///
/// Exposed so `self-check` can hold it against the AST call-site path. That
/// disagreement is not academic — it is what exposed a fn used only as
/// `.map(f)` and a fn called only from inside a `row!(… => f(x))` arm, both of
/// which the AST path reported as having zero callers while this set contained
/// them all along.
pub(crate) fn called_names(call_source: &[ParsedFile]) -> BTreeSet<String> {
    // A call typed to its receiver's type is still a call of the name.
    sink_over(call_source)
        .called()
        .into_iter()
        .map(
            |n| match n.strip_prefix("typed:").and_then(|t| t.split_once('.')) {
                Some((_, m)) => m.to_string(),
                None => n,
            },
        )
        .collect()
}

/// One walk of the whole tree, with per-item attribution.
fn sink_over(call_source: &[ParsedFile]) -> CallSink {
    let mut sink = CallSink::new(TypeFacts::of(call_source));
    for f in call_source {
        sink.scope = ScopeTracker::new(f.module.as_str());
        sink.visit_file(&f.ast);
    }
    sink
}

pub fn run(
    ctx: &AnalysisCtx,
    call_source: &[ParsedFile],
    vis: Option<crate::inventory::VisFilter>,
    include_trait_impls: bool,
    transitive: bool,
) -> anyhow::Result<usize> {
    let index = ctx.idx;
    let summary = ctx.summary;
    let sink = sink_over(call_source);

    // Everything about an item except whether anything calls it. Split out so
    // the transitive rounds re-ask only the one question that can change.
    let reportable = |d: &crate::index::Defn| -> bool {
        if !matches!(d.kind, "fn" | "impl-fn" | "trait-fn") {
            return false;
        }
        if let Some(v) = vis {
            if d.vis != v.as_str() {
                return false;
            }
        }
        if matches!(d.name.as_str(), "main" | "start") {
            return false;
        }
        // Trait-impl methods are skipped by default (dyn dispatch is
        // invisible to us); --include-trait-impls reports them when their
        // method name is never called anywhere in the tree.
        if d.kind == "trait-fn" || (d.in_trait_impl && !include_trait_impls) {
            return false;
        }
        if d.allow_dead {
            return false;
        }
        // An ABI export has no in-tree caller by construction — that is what
        // publishing a symbol means. Reporting one is a finding no edit can
        // clear, on the check whose every row holds the exit code open: a
        // macOS shell talking to its Rust core over a hand-written C API put
        // 30 such rows in one audit's 77-row gating tier, and the loop they
        // gated could never converge. See `ast::is_abi_export`.
        if d.is_exported {
            return false;
        }
        // The harness calls a `#[test]` fn, and the harness is in no call site.
        // Without this, `--scope all` — the scope every command's own note
        // recommends — answered with 600 rows of which every single one was a
        // test fn.
        !d.is_test
    };

    let called = sink.called();
    let servers = server_structs(call_source);
    let referenced = referenced_types(call_source);
    let declared_types: BTreeSet<&str> = index
        .iter()
        .filter(|d| matches!(d.kind, "struct" | "enum" | "union"))
        .map(|d| d.name.as_str())
        .collect();
    // An inherent method of a type the tree never names: dead whatever other
    // receivers call methods of the same name.
    let orphaned = |d: &crate::index::Defn| -> bool {
        d.kind == "impl-fn"
            && !d.in_trait_impl
            && d.owner
                .as_deref()
                .is_some_and(|t| declared_types.contains(t) && !referenced.contains(t))
    };
    // The names under which a call keeps `d` alive: its own, and for a
    // `#[server]` fn its generated struct as a type or a bare identifier.
    let alive_names = |d: &crate::index::Defn| -> Vec<String> {
        if orphaned(d) {
            return Vec::new();
        }
        let mut names = vec![d.name.clone()];
        // `s.m()` on a local `s` of certain type `T` runs `T::m` and keeps
        // only it alive (#64).
        if d.kind == "impl-fn" && !d.in_trait_impl {
            if let Some(owner) = &d.owner {
                names.push(format!("typed:{owner}.{}", d.name));
            }
        }
        if d.kind == "fn" {
            if let Some(st) = servers.get(&(d.file.clone(), d.line)) {
                names.push(format!("type:{st}"));
                names.push(st.clone());
            }
        }
        names
    };
    let is_called = |d: &crate::index::Defn, called: &BTreeSet<String>| -> bool {
        alive_names(d).iter().any(|n| called.contains(n))
    };
    // What the export rule above removed, so the footer can say so. A silent
    // filter on a gating check reads as "your FFI surface is reachable", which
    // is the opposite of true.
    let exported = index
        .iter()
        .filter(|d| {
            d.is_exported
                && matches!(d.kind, "fn" | "impl-fn")
                && !d.is_test
                && !called.contains(&d.name)
        })
        .count();
    // `(kind, defn, what would have to go first)`. `None` means nothing:
    // the item is dead as the tree stands.
    let mut hits: Vec<(&str, &crate::index::Defn, Option<String>)> = index
        .iter()
        .filter(|d| reportable(d) && !is_called(d, &called))
        .map(|d| (d.kind, d, None))
        .collect();
    let orphan_rows = hits
        .iter()
        .filter(|h| orphaned(h.1) && called.contains(&h.1.name))
        .count();

    // Deleting a dead `pub fn` exposes the private helpers only it called, and
    // deleting those exposes theirs. Verified locally that rustc's own
    // `dead_code` lint reports *zero* for a dead `pub fn` in a lib crate — it
    // cannot, since `pub` is API surface — so the first round of this cascade
    // is only visible here, and the rest of it cost four build-delete-rebuild
    // cycles to find by hand.
    //
    // Reachability from the roots, not "remove these, recount, repeat". The
    // round-based shrink asked *does anything still name this*, and two private
    // helpers that name each other answer yes for ever — so the whole dead
    // subgraph under such a pair, and everything only it called, stayed
    // invisible. A real session deleted a 1,098-line module on a `--transitive`
    // run that predicted no orphans at all and watched a `pub fn` in another
    // crate go dead the moment the file left the tree; the ~40 private
    // generators inside it referenced one another, which is all it takes. A
    // cycle nobody outside it reaches is not reachable, and mark-and-sweep says
    // so without needing a round cap.
    if transitive {
        let direct: BTreeSet<&str> = hits.iter().map(|h| h.1.qpath.as_str()).collect();

        // Candidates, by the bare name a call site would spell. Several items
        // can share one; the base pass matches on the name too, so a single
        // mention keeps every item wearing it, which is the conservative
        // reading and the one already in force above.
        let mut by_name: std::collections::BTreeMap<String, Vec<&crate::index::Defn>> =
            std::collections::BTreeMap::new();
        let mut candidates: BTreeSet<&str> = BTreeSet::new();
        for d in index.iter().filter(|d| reportable(d)) {
            for n in alive_names(d) {
                by_name.entry(n).or_default().push(d);
            }
            candidates.insert(d.qpath.as_str());
        }

        // Roots: every body that survives whatever gets deleted — `main`, test
        // fns, trait impls, ABI exports, anything `reportable` declined — plus
        // the names used outside a fn body at all. A `per_item` key that is not
        // a candidate is a root by definition, so a qpath this walk spells
        // differently from the index degrades to "treat its body as live",
        // which loses rows rather than inventing them.
        let mut live: BTreeSet<&str> = BTreeSet::new();
        let mut queue: Vec<&str> = sink.outside.iter().map(String::as_str).collect();
        for (owner, names) in &sink.per_item {
            if !candidates.contains(owner.as_str()) {
                queue.extend(names.iter().map(String::as_str));
            }
        }
        while let Some(name) = queue.pop() {
            for d in by_name.get(name).into_iter().flatten() {
                if !live.insert(d.qpath.as_str()) {
                    continue;
                }
                if let Some(names) = sink.per_item.get(&d.qpath) {
                    queue.extend(names.iter().map(String::as_str));
                }
            }
        }

        let mut fresh: Vec<&crate::index::Defn> = index
            .iter()
            .filter(|d| {
                reportable(d)
                    && !live.contains(d.qpath.as_str())
                    && !direct.contains(d.qpath.as_str())
            })
            .collect();
        fresh.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));

        let unreachable: BTreeSet<&str> = direct
            .iter()
            .copied()
            .chain(fresh.iter().map(|d| d.qpath.as_str()))
            .collect();
        for d in fresh {
            // "What would have to go first": a caller that is itself going.
            // A *direct* one when there is one — for a mutually recursive pair
            // the honest answer is the live entry point that went, not the
            // other half of the cycle, which is equally conditional.
            let mut fallback: Option<&str> = None;
            let mut blocker: Option<&str> = None;
            let keys = alive_names(d);
            for (owner, names) in &sink.per_item {
                if owner == &d.qpath
                    || !keys.iter().any(|k| names.contains(k))
                    || !unreachable.contains(owner.as_str())
                {
                    continue;
                }
                if direct.contains(owner.as_str()) {
                    blocker = Some(owner.as_str());
                    break;
                }
                fallback.get_or_insert(owner.as_str());
            }
            let via = blocker.or(fallback).unwrap_or("—").to_string();
            hits.push((d.kind, d, Some(via)));
        }
    }

    // A fn in a file a program wrote (`@generated`) is no edit anybody can
    // make: prost-build writes `as_str_name`/`from_str_name` for every enum
    // and has no switch to leave them out. Counted in the summary, not listed
    // (FIELD_REPORTS 2026-12-07 #56, the dead-code half of #55).
    let generated = ctx.generated_files();
    let in_generated = {
        let n = hits.len();
        hits.retain(|h| !generated.contains(&h.1.file));
        n - hits.len()
    };
    ctx.retain_changed(&mut hits, |h| &h.1.file);
    // Keyed by the item's own name, so `ok(dead-code/default_true)` retires one
    // fn while an unkeyed `ok(dead-code)` above an impl covers everything in it.
    // This check is a *gating* one and its remaining rows on a real codebase are
    // dominated by call paths no syntactic scan can see (serde attribute
    // strings, dyn dispatch, FFI) — without a waiver the audit loop could never
    // reach zero.
    //
    // A transitive row is not a gating finding: it is dead *conditionally*, and
    // the condition is an edit nobody has made yet.
    let waived = ctx.retain_unsuppressed_tiered(
        "dead-code",
        &mut hits,
        |h| crate::suppress::Site::keyed(h.1.file.as_str(), h.1.line, h.1.name.as_str()),
        |h| h.2.is_none(),
    );
    hits.sort_by(|a, b| {
        a.1.file
            .cmp(&b.1.file)
            .then_with(|| a.1.line.cmp(&b.1.line))
    });

    // Files no target root reaches through `mod`: never compiled, so dead as a
    // whole, and already left out of every check including the rows above —
    // their items calling one another kept them off this list before
    // (FIELD_REPORTS 2026-12-06 #15). No visibility applies to a file.
    //
    // Each row is filed at the file's first code line, under the module's own
    // name as key, so the waiver `--suggest-waivers` prints for it — at the
    // top of the file, the one place that can hold it — retires it
    // (FIELD_REPORTS 2026-12-18 #119).
    let mut orphans: Vec<(String, String, usize)> = if vis.is_none() {
        crate::orphans::found()
            .into_iter()
            .map(|(shown, path)| {
                let module = crate::orphans::module_of(&shown);
                let key = module.rsplit("::").next().unwrap_or(&module).to_string();
                let line = crate::suppress::head_site(&path);
                (shown, key, line)
            })
            .collect()
    } else {
        Vec::new()
    };
    ctx.retain_changed(&mut orphans, |f| f.0.as_str());
    let waived = waived
        + ctx.retain_unsuppressed_tiered(
            "dead-code",
            &mut orphans,
            |f| crate::suppress::Site::keyed(f.0.as_str(), f.2, f.1.as_str()),
            |_| true,
        );

    // The summary counts the whole result set; `--top` only bounds the list.
    let total = hits.len() + orphans.len();
    let cascaded = hits.iter().filter(|h| h.2.is_some()).count();
    if !summary {
        let today = crate::suppress::Date::today();
        for (f, key, line) in &orphans {
            let module = crate::orphans::module_of(f);
            if transitive {
                row!(ctx.out, "kind" => "file", "vis" => "-", "qpath" => module, "at" => crate::emit::site(f, 1), "via" => "direct");
            } else {
                row!(ctx.out, "kind" => "file", "vis" => "-", "qpath" => module, "at" => crate::emit::site(f, 1));
            }
            ctx.suggest("dead-code", Some(key), today, (f, *line));
        }
        for (kind, d, after) in &hits {
            // The `via` column exists only under `--transitive`: appending it
            // unconditionally would move every existing reader's `awk`, and it
            // says nothing when every row is direct.
            match after {
                None if !transitive => row!(
                    ctx.out,
                    "kind" => *kind,
                    "vis" => d.vis,
                    "qpath" => d.qpath.clone(),
                    "at" => ctx.at(&d.file, d.line, d.end),
                ),
                None => row!(
                    ctx.out,
                    "kind" => *kind,
                    "vis" => d.vis,
                    "qpath" => d.qpath.clone(),
                    "at" => ctx.at(&d.file, d.line, d.end),
                    "via" => "direct",
                ),
                Some(blocker) => row!(
                    ctx.out,
                    "kind" => *kind,
                    "vis" => d.vis,
                    "qpath" => d.qpath.clone(),
                    "at" => ctx.at(&d.file, d.line, d.end),
                    "via" => format!("transitive after {}", blocker),
                ),
            }
            ctx.suggest("dead-code", Some(&d.name), today, (&d.file, d.line));
        }
    }
    // A `pub use` re-export is a reference, not a call site: it does not keep
    // an item off this list, and it does not survive the item either. One
    // session deleted `stencil::engine::all_specs` on a row from this check,
    // broke the build on the `pub use` in the crate root two lines later, and
    // paid a 2m43s `cargo test --workspace` to find out. `callers` has printed
    // this note all along — the command that tells you to delete did not, and
    // the note it *did* print pointed at `tests --mentions`, which found
    // nothing.
    //
    // Computed only when there is something to say: the walk is over ASTs
    // already in hand, but a tree with no dead fns should not pay for it.
    if !hits.is_empty() {
        let imports = crate::callers::imported_names(call_source);
        // Rows for the fraction, distinct names for the list: two items can
        // wear one name, and both rows are equally undeletable.
        let mut affected = 0usize;
        let mut named: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for (_, d, _) in &hits {
            // A file importing an item it also defines is the `use self::…`
            // shape, not a reference a deletion has to reach.
            let n = imports
                .get(&d.name)
                .map_or(0, |files| files.iter().filter(|f| *f != &d.file).count());
            if n > 0 {
                affected += 1;
                named.entry(d.name.as_str()).or_insert(n);
            }
        }
        if !named.is_empty() {
            const SHOWN: usize = 5;
            let more = named.len().saturating_sub(SHOWN);
            let list = named
                .iter()
                .take(SHOWN)
                .map(|(n, f)| format!("`{}` in {} file(s)", n, f))
                .collect::<Vec<_>>()
                .join(", ");
            ctx.out.note(&format!(
                "(note: {} also imported by name elsewhere — {}{}. A `pub use` re-export is a \
                 reference and not a call site, so it neither keeps an item off this list nor \
                 survives its deletion: remove the `use` line in the same edit. \
                 `callers <name> --with-imports` lists them.)",
                if affected == total {
                    format!("every row ({})", total)
                } else {
                    format!("{} of {} row(s)", affected, total)
                },
                list,
                if more > 0 {
                    format!(", and {} more", more)
                } else {
                    String::new()
                },
            ));
        }
    }
    // Named where the deletion is about to happen. This check's call set is
    // identifier-based, so a fn a test only names *inside a string* — a fixture
    // literal, an expected-output assertion — is not a call and does not save
    // it from this list. `tests --mentions` reads those, and reads macro bodies
    // where an AST walk stops, which is where most assertions live.
    if let Some((_, first, _)) = hits.first() {
        ctx.out.note(&format!(
            "(note: `tests --mentions {}` lists the tests that name it — including inside \
             string literals and macro bodies, which are not call sites and so are not in \
             this check's call set. Worth one look before deleting.)",
            first.name
        ));
    }
    ctx.out.summary(&format!(
        "({} candidate dead fn(s){}{}{}; vis={}; include_trait_impls={}{}{}{}; heuristic — call-set \
         built from full tree incl. tests; `#[allow(dead_code)]` skipped; pub items may still \
         have external callers we can\'t see.{})",
        total,
        if cascaded > 0 {
            format!(", {} of them only once the others are gone", cascaded)
        } else {
            String::new()
        },
        if !orphans.is_empty() {
            format!(
                ", {} a file no `mod` declaration reaches (never compiled — delete it or declare \
                 it; its items are left out of every check)",
                orphans.len()
            )
        } else {
            String::new()
        },
        if orphan_rows > 0 {
            format!(
                ", {} a method of a type nothing in the tree names (another type's \
                 same-named method is called, which does not run this one)",
                orphan_rows
            )
        } else {
            String::new()
        },
        vis.map_or("any", crate::inventory::VisFilter::as_str),
        include_trait_impls,
        if exported > 0 {
            format!(
                "; {} ABI export(s) skipped (#[no_mangle] / pub extern \"C\" — the caller is \
                 outside the tree, so no edit here could ever clear them)",
                exported
            )
        } else {
            String::new()
        },
        if in_generated > 0 {
            format!(
                "; {in_generated} in generated file(s) not listed (`@generated`: a program writes \
                 them and nobody edits them)"
            )
        } else {
            String::new()
        },
        ctx.waived_note(waived),
        if transitive {
            ""
        } else {
            " `--transitive` also reports the orphans each deletion would expose."
        }
    ));
    Ok(total)
}
