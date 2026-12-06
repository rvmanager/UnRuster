//! Readers for the two macro bodies that are markup or data rather than Rust:
//! Leptos `view!` (RSX) and `serde_json::json!`.
//!
//! Neither body parses as an expression list, so before this module both were
//! blind spots — on a Leptos portal, nearly every component. KeelRoad reported
//! 1276 dark `view!` bodies and 177 dark `json!` bodies: every call, field read
//! and closure inside them was invisible to `callers`, `field-uses` and the
//! audit checks, so the web code passed the gate largely unread.
//!
//! What these readers recover is **the Rust inside the markup**, as ordinary
//! `syn::Expr`s with their source spans, handed to every check through
//! [`crate::macro_scan::macro_body`] like any other macro's arguments:
//!
//! * `view!`: every `{…}` block (children, attribute values, `{..spread}`),
//!   every bare attribute value (`on:click=move |_| …`, `prop:value=x.get()`,
//!   `class=("a", move || …)`), a component tag as a call to the component fn
//!   (`<RowCard row=r/>` reads as `RowCard()` at the tag), and a valueless prop
//!   on a component as the variable it puns (`<Rows grant/>` reads `grant`).
//! * `json!`: every value and every non-literal key, through nested objects and
//!   arrays.
//!
//! BEST-EFFORT, in two named places. The markup structure itself — which tag
//! closes which, which attribute is valid where — is not checked; only the
//! expressions are extracted. And a bare `view!` attribute value has no
//! delimiter, so its end is found by trying the longest token run that parses
//! as an expression and is followed by something that can follow a value (an
//! attribute name, `{…}`, `>` or `/>`); a value written as an unparenthesised
//! comparison against a following child can read too far (`x>{y}`), which
//! still visits both sides. Any block or value that does not parse is counted
//! in [`Reading::dark`], so the body stays a reported blind spot rather than
//! being silently half-read.

use proc_macro2::{Delimiter, Group, Spacing, TokenStream, TokenTree};

use crate::macro_scan::Reading;

/// A bare attribute value longer than this many top-level tokens is not
/// believed: real values are a closure or a method chain, and the cap bounds
/// the longest-prefix search on a body thousands of tokens long.
const MAX_BARE_VALUE: usize = 64;

/// How many following comma-separated pieces a `json!` value may absorb when it
/// does not parse alone — `HashMap::<K, V>::new()` splits on its own comma.
const MAX_JSON_MERGE: usize = 4;

/// Read a Leptos `view!` body, or `None` when it does not look like RSX at all
/// (no top-level tag and no `{…}` block), so the caller keeps its generic
/// expression reading for an unrelated macro that happens to be called `view`.
pub fn read_view(tokens: &TokenStream) -> Option<Reading> {
    let t: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let looks_like_rsx = t.iter().any(|tt| {
        is_punct(tt, '<') || matches!(tt, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
    });
    if !looks_like_rsx {
        return None;
    }
    let mut r = Reading::default();
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            TokenTree::Punct(p) if p.as_char() == '<' => i = tag(&t, i + 1, &mut r),
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                block(g, &mut r);
                i += 1;
            }
            // Text (`"Save"`), unquoted text, a leading `cx,` or `class = X,`:
            // nothing in them is an expression worth reading.
            _ => i += 1,
        }
    }
    Some(r)
}

/// Read a `json!` body, or `None` when its top level is not JSON-shaped.
pub fn read_json(tokens: &TokenStream) -> Option<Reading> {
    json_value(tokens.clone())
}

// ── view! ──────────────────────────────────────────────────────────────────

fn is_punct(tt: &TokenTree, c: char) -> bool {
    matches!(tt, TokenTree::Punct(p) if p.as_char() == c)
}

fn is_punct_at(t: &[TokenTree], i: usize, c: char) -> bool {
    t.get(i).is_some_and(|tt| is_punct(tt, c))
}

/// Would `t[k..e]` read its last `{…}` as a struct literal that is really the
/// next attribute? `data-id=id {..attrs}` and `value=x {prop}` parse as
/// `id { ..attrs }` and `x { prop }`; a type is CamelCase, so a brace after a
/// lowercase, non-keyword name is a spread or shorthand — unless the value is
/// an `if`/`match`, whose scrutinee is followed by a block.
fn swallows_next_attribute(t: &[TokenTree], k: usize, e: usize) -> bool {
    if e < k + 2 || !matches!(&t[e - 1], TokenTree::Group(g) if g.delimiter() == Delimiter::Brace) {
        return false;
    }
    let TokenTree::Ident(before) = &t[e - 2] else {
        return false;
    };
    let name = before.to_string();
    let keyword = matches!(
        name.as_str(),
        "else" | "move" | "async" | "unsafe" | "loop" | "try" | "const"
    );
    let lowercase = name
        .chars()
        .next()
        .is_some_and(|c| c.is_lowercase() || c == '_');
    let branches = t[k..e]
        .iter()
        .any(|tt| matches!(tt, TokenTree::Ident(i) if i == "if" || i == "match" || i == "while" || i == "for"));
    lowercase && !keyword && !branches
}

/// A `{…}` block: a child, an attribute value, or a `{..spread}`. Parsed as a
/// block expression so `let` statements inside it keep their scoping.
fn block(g: &Group, r: &mut Reading) {
    if g.stream().is_empty() {
        return;
    }
    let whole = TokenStream::from(TokenTree::Group(g.clone()));
    match syn::parse2::<syn::Expr>(whole) {
        Ok(e) => r.exprs.push(e),
        Err(_) => {
            let exprs = crate::macro_scan::parse_exprs(&g.stream());
            if exprs.is_empty() {
                r.dark += 1;
            }
            r.exprs.extend(exprs);
        }
    }
}

/// Skip to just past the next top-level `>` (a closing tag, a doctype, a
/// comment). Groups are single tokens, so a `>` inside one is never seen.
fn skip_past_gt(t: &[TokenTree], mut i: usize) -> usize {
    while i < t.len() {
        if is_punct(&t[i], '>') {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// A tag, from the token after `<`. Returns the index to resume child reading
/// at. Tags are not matched to their closers: only the expressions matter.
fn tag(t: &[TokenTree], i: usize, r: &mut Reading) -> usize {
    let Some(first) = t.get(i) else {
        return i;
    };
    match first {
        // `<>` — a fragment.
        TokenTree::Punct(p) if p.as_char() == '>' => return i + 1,
        // `</name>`, `<!DOCTYPE html>`, `<!-- … -->`.
        TokenTree::Punct(p) if p.as_char() == '/' || p.as_char() == '!' => {
            return skip_past_gt(t, i + 1)
        }
        TokenTree::Ident(_) => {}
        // Not a tag after all (a stray `<` in unquoted text).
        _ => return i,
    }
    let (name_end, component) = tag_name(t, i);
    if component {
        component_call(&t[i..name_end], r);
    }
    let mut j = name_end;
    // `<Foo<T> …>` — generics on a component.
    if j < t.len() && is_punct(&t[j], '<') {
        let mut depth = 0usize;
        while j < t.len() {
            if is_punct(&t[j], '<') {
                depth += 1;
            } else if is_punct(&t[j], '>') {
                depth -= 1;
                if depth == 0 {
                    j += 1;
                    break;
                }
            }
            j += 1;
        }
    }
    attributes(t, j, component, r)
}

/// The end of a tag name starting at `i`, and whether it names a component
/// (its last segment starts with an uppercase letter). Names are paths
/// (`leptos_router::A`) or dashed custom elements (`my-widget`).
fn tag_name(t: &[TokenTree], i: usize) -> (usize, bool) {
    let mut j = i + 1;
    let mut last = match &t[i] {
        TokenTree::Ident(id) => id.to_string(),
        _ => String::new(),
    };
    let mut dashed = false;
    loop {
        let path_sep = j + 2 < t.len()
            && matches!(&t[j], TokenTree::Punct(p) if p.as_char() == ':' && p.spacing() == Spacing::Joint)
            && is_punct(&t[j + 1], ':')
            && matches!(t[j + 2], TokenTree::Ident(_));
        if path_sep {
            last = t[j + 2].to_string();
            j += 3;
            continue;
        }
        if j + 1 < t.len()
            && is_punct(&t[j], '-')
            && matches!(t[j + 1], TokenTree::Ident(_) | TokenTree::Literal(_))
        {
            dashed = true;
            j += 2;
            continue;
        }
        break;
    }
    let component = !dashed && last.chars().next().is_some_and(char::is_uppercase);
    (j, component)
}

/// `<RowCard …/>` is a call to `fn RowCard` — Leptos's `#[component]` keeps
/// the name. Read as `RowCard()` spanned at the tag, so `callers RowCard` and
/// dead-code see it. BEST-EFFORT: the props are not matched to parameters.
fn component_call(name: &[TokenTree], r: &mut Reading) {
    let Some(span) = name.last().map(TokenTree::span) else {
        return;
    };
    let mut args = Group::new(Delimiter::Parenthesis, TokenStream::new());
    args.set_span(span);
    let mut ts: TokenStream = name.iter().cloned().collect();
    ts.extend([TokenTree::Group(args)]);
    // A name that is not a path (it always is, but the parse is the proof)
    // contributes nothing rather than a failure: the tag itself is markup.
    if let Ok(e) = syn::parse2::<syn::Expr>(ts) {
        r.exprs.push(e);
    }
}

/// Attributes from `j` to the end of the tag. Returns the index after `>` or
/// `/>`, or the index of a token that cannot continue a tag.
fn attributes(t: &[TokenTree], mut j: usize, component: bool, r: &mut Reading) -> usize {
    while j < t.len() {
        match &t[j] {
            TokenTree::Punct(p) if p.as_char() == '>' => return j + 1,
            TokenTree::Punct(p)
                if p.as_char() == '/' && t.get(j + 1).is_some_and(|n| is_punct(n, '>')) =>
            {
                return j + 2
            }
            // `{..}`, `{..attrs}`, `{prop}`.
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                block(g, r);
                j += 1;
            }
            TokenTree::Ident(_) => j = attribute(t, j, component, r),
            // A stray literal is not an attribute; skip it rather than abandon
            // the tag.
            TokenTree::Literal(_) => j += 1,
            // Anything else ends the tag: resume child reading there.
            _ => return j,
        }
    }
    j
}

/// One attribute, from its name at `j`. Returns the index after it.
fn attribute(t: &[TokenTree], j: usize, component: bool, r: &mut Reading) -> usize {
    // The name: `class`, `aria-label`, `on:click`, `class:deal-stalled`,
    // `let:item`, `attr:data-x`.
    let mut k = j + 1;
    while k + 1 < t.len()
        && (is_punct(&t[k], ':') || is_punct(&t[k], '-'))
        && matches!(t[k + 1], TokenTree::Ident(_) | TokenTree::Literal(_))
    {
        k += 2;
    }
    // `use:highlight` applies the directive fn `highlight` to the element: a
    // call, spelled as an attribute name.
    if k == j + 3 && matches!(&t[j], TokenTree::Ident(i) if i == "use") && is_punct(&t[j + 1], ':')
    {
        if let Ok(e) = syn::parse2::<syn::Expr>(TokenStream::from(t[j + 2].clone())) {
            r.exprs.push(e);
        }
    }
    // `=`, but not the first half of `==` or `=>`. Its spacing is no guide:
    // `key=|i| i.id` makes it joint with the `|`.
    let is_eq =
        is_punct_at(t, k, '=') && !is_punct_at(t, k + 1, '=') && !is_punct_at(t, k + 1, '>');
    if !is_eq {
        // A valueless prop on a component puns a variable: `<Rows grant/>`
        // passes `grant`. On an element (`required`) or with a namespace
        // (`let:item`) it names nothing in scope.
        if component && k == j + 1 {
            if let Ok(e) = syn::parse2::<syn::Expr>(TokenStream::from(t[j].clone())) {
                r.exprs.push(e);
            }
        }
        return k;
    }
    value(t, k + 1, r)
}

/// Can a value end just before index `e`?
fn follows_value(t: &[TokenTree], e: usize) -> bool {
    match t.get(e) {
        None => true,
        Some(TokenTree::Ident(_)) => true,
        Some(TokenTree::Group(g)) => g.delimiter() == Delimiter::Brace,
        Some(TokenTree::Punct(p)) => {
            p.as_char() == '>'
                || (p.as_char() == '/' && t.get(e + 1).is_some_and(|n| is_punct(n, '>')))
        }
        Some(TokenTree::Literal(_)) => false,
    }
}

/// An attribute value from `k`. Returns the index after it.
fn value(t: &[TokenTree], k: usize, r: &mut Reading) -> usize {
    let Some(first) = t.get(k) else {
        return k;
    };
    if follows_value(t, k + 1) {
        match first {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                block(g, r);
                return k + 1;
            }
            // `class="row"` — markup, not code.
            TokenTree::Literal(_) => return k + 1,
            _ => {}
        }
    }
    // A bare expression. It cannot run into a closing tag (`</` never
    // continues an expression), and it is not believed past the cap.
    let mut limit = (k + MAX_BARE_VALUE).min(t.len());
    if let Some(close) =
        (k..limit).find(|&x| is_punct(&t[x], '<') && t.get(x + 1).is_some_and(|n| is_punct(n, '/')))
    {
        limit = close;
    }
    let ends: Vec<usize> = (k + 1..=limit).filter(|&e| follows_value(t, e)).collect();
    for &e in ends.iter().rev() {
        if swallows_next_attribute(t, k, e) {
            continue;
        }
        let ts: TokenStream = t[k..e].iter().cloned().collect();
        if let Ok(expr) = syn::parse2::<syn::Expr>(ts) {
            r.exprs.push(expr);
            return e;
        }
    }
    r.dark += 1;
    ends.first().copied().unwrap_or(limit)
}

// ── json! ──────────────────────────────────────────────────────────────────

/// One JSON value: an object, an array, `null`/`true`/`false`, or a Rust
/// expression. `None` when the tokens are none of these — the caller may then
/// try absorbing the next comma-separated piece.
fn json_value(ts: TokenStream) -> Option<Reading> {
    let toks: Vec<TokenTree> = ts.clone().into_iter().collect();
    if let [only] = toks.as_slice() {
        match only {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                return Some(json_object(g.stream()))
            }
            TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket => {
                let mut r = Reading::default();
                json_list(g.stream(), &mut r, json_value);
                return Some(r);
            }
            TokenTree::Ident(id) if id == "null" || id == "true" || id == "false" => {
                return Some(Reading::default())
            }
            _ => {}
        }
    }
    let e = syn::parse2::<syn::Expr>(ts).ok()?;
    Some(Reading {
        exprs: vec![e],
        dark: 0,
    })
}

/// `{ "key": value, … }`.
fn json_object(ts: TokenStream) -> Reading {
    let mut r = Reading::default();
    json_list(ts, &mut r, json_entry);
    r
}

/// One `key: value` entry. Keys are string literals, identifiers or any
/// expression (`(k)`); only the non-literal ones can name code.
fn json_entry(ts: TokenStream) -> Option<Reading> {
    let toks: Vec<TokenTree> = ts.into_iter().collect();
    // The first lone `:` — the second half of a `::` is preceded by a joint
    // `:`, and that one belongs to a path.
    let colon = (0..toks.len()).find(|&i| {
        is_punct(&toks[i], ':')
            && !matches!(&toks[i], TokenTree::Punct(p) if p.spacing() == Spacing::Joint)
            && !(i > 0 && matches!(&toks[i - 1], TokenTree::Punct(p) if p.as_char() == ':' && p.spacing() == Spacing::Joint))
    })?;
    let key: TokenStream = toks[..colon].iter().cloned().collect();
    let val: TokenStream = toks[colon + 1..].iter().cloned().collect();
    let mut r = json_value(val)?;
    if !matches!(toks[..colon], [TokenTree::Literal(_)]) {
        r.exprs.push(syn::parse2::<syn::Expr>(key).ok()?);
    }
    Some(r)
}

/// Comma-separated pieces, each read by `read`. A piece that does not read
/// absorbs the next few (`HashMap::<K, V>::new()` splits on its own comma)
/// before it is counted dark.
fn json_list(ts: TokenStream, r: &mut Reading, read: fn(TokenStream) -> Option<Reading>) {
    let pieces = crate::macro_scan::split_at_top_level(&ts, &[',']);
    let mut i = 0;
    while i < pieces.len() {
        let mut acc = pieces[i].clone();
        let mut took = 1;
        let got = loop {
            if let Some(got) = read(acc.clone()) {
                break Some(got);
            }
            if took > MAX_JSON_MERGE || i + took >= pieces.len() {
                break None;
            }
            acc.extend(std::iter::once(TokenTree::Punct(proc_macro2::Punct::new(
                ',',
                Spacing::Alone,
            ))));
            acc.extend(pieces[i + took].clone());
            took += 1;
        };
        match got {
            Some(got) => {
                r.exprs.extend(got.exprs);
                r.dark += got.dark;
                i += took;
            }
            None => {
                r.dark += 1;
                i += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exprs(r: &Reading) -> Vec<String> {
        r.exprs
            .iter()
            .map(|e| {
                quote::ToTokens::to_token_stream(e)
                    .to_string()
                    .replace(' ', "")
            })
            .collect()
    }

    fn view(src: &str) -> Reading {
        read_view(&src.parse().unwrap()).expect("RSX-shaped")
    }

    fn json(src: &str) -> Reading {
        read_json(&src.parse().unwrap()).expect("JSON-shaped")
    }

    #[test]
    fn children_blocks_and_attribute_blocks_are_read() {
        let r = view(r#"<li class="row" title={tip(x)}>{label(&row)}" · "{n}</li>"#);
        assert_eq!(r.dark, 0);
        assert_eq!(exprs(&r), ["{tip(x)}", "{label(&row)}", "{n}"]);
    }

    #[test]
    fn bare_values_end_where_the_next_attribute_or_the_tag_does() {
        let r = view(
            "<ul on:click=move |_| set(on_press(1)) class:here=move || cur.get() == id \
             prop:value=x.get()/><input value=v/>",
        );
        assert_eq!(r.dark, 0, "{:?}", exprs(&r));
        assert_eq!(
            exprs(&r),
            [
                "move|_|set(on_press(1))",
                "move||cur.get()==id",
                "x.get()",
                "v"
            ]
        );
    }

    #[test]
    fn a_turbofish_in_a_bare_value_is_not_a_tag() {
        let r =
            view("<Rows requests=r.iter().map(|w| w.0.clone()).collect::<Vec<_>>() may=r.may/>");
        assert_eq!(r.dark, 0);
        assert_eq!(
            exprs(&r),
            [
                "Rows()",
                "r.iter().map(|w|w.0.clone()).collect::<Vec<_>>()",
                "r.may"
            ]
        );
    }

    #[test]
    fn a_component_tag_is_a_call_and_a_valueless_prop_puns_a_variable() {
        let r = view("<RequestRows may_grant=g grant reject/><input required/><leptos_router::A href=\"/\">\"x\"</leptos_router::A>");
        assert_eq!(
            exprs(&r),
            [
                "RequestRows()",
                "g",
                "grant",
                "reject",
                "leptos_router::A()"
            ]
        );
    }

    #[test]
    fn namespaced_and_dashed_names_spreads_fragments_and_doctype() {
        let r = view(
            "<!DOCTYPE html><><my-widget aria-label=\"a\" data-id=id {..attrs}/>\
             <For each=move || items.get() key=|i| i.id let:item>{item.name}</For></>",
        );
        assert_eq!(r.dark, 0);
        assert_eq!(
            exprs(&r),
            [
                "id",
                "{..attrs}",
                "For()",
                "move||items.get()",
                "|i|i.id",
                "{item.name}"
            ]
        );
    }

    #[test]
    fn a_use_directive_names_its_fn() {
        let r = view("<div use:highlight=level use:focus/>");
        assert_eq!(exprs(&r), ["highlight", "level", "focus"]);
    }

    #[test]
    fn a_nested_view_stays_an_expression_for_the_checks_to_descend() {
        let r =
            view("<ul>{rows.into_iter().map(|r| view! { <RowCard row=r/> }).collect_view()}</ul>");
        assert_eq!(r.exprs.len(), 1);
        assert!(exprs(&r)[0].contains("view!"));
    }

    #[test]
    fn an_unreadable_block_is_counted_dark_not_dropped() {
        let r = view("<p>{ let = ; }</p><b>{ok()}</b>");
        assert_eq!(r.dark, 1);
        assert_eq!(exprs(&r), ["{ok()}"]);
    }

    #[test]
    fn a_view_macro_that_is_not_rsx_is_left_to_the_generic_reader() {
        assert!(read_view(&"a, b".parse().unwrap()).is_none());
    }

    #[test]
    fn json_values_and_non_literal_keys_are_read_through_nesting() {
        let r = json(
            r#"{ "title": format!("R {}", p.number), "facts": [ { "label": "Date", "value": day(date) } ],
                 "n": null, "ok": true, code: 200, "m": HashMap::<String, i64>::new(),
                 "label": if employee { "a" } else { "b" }, }"#,
        );
        assert_eq!(r.dark, 0, "{:?}", exprs(&r));
        assert_eq!(
            exprs(&r),
            [
                "format!(\"R{}\",p.number)",
                "\"Date\"",
                "day(date)",
                "200",
                "code",
                "HashMap::<String,i64>::new()",
                "ifemployee{\"a\"}else{\"b\"}"
            ]
        );
    }

    #[test]
    fn a_json_scalar_or_array_body_is_read_too() {
        assert_eq!(exprs(&json("[a(), 1, [b]]")), ["a()", "1", "b"]);
        assert_eq!(exprs(&json("total(x)")), ["total(x)"]);
    }
}
