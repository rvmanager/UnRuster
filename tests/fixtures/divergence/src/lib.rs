//! Fixture for `divergence`, `// unruster: ok` waivers, and cast classing.
//! Kept separate from `fixtures/sample` so adding cases here can't shift the
//! row counts that the sample-fixture tests assert on.

use std::sync::Mutex;

static OPEN: Mutex<u32> = Mutex::new(0);

/// Two siblings that disagree about a poisoned lock — the shape that produced
/// a real defect: the reader recovered with a warning, the writer dropped the
/// value on the floor.
pub mod openfile {
    use super::OPEN;

    pub fn take_open_file() -> u32 {
        *OPEN.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn handle_open_file(v: u32) {
        if let Ok(mut g) = OPEN.lock() {
            *g = v;
        }
    }
}

pub enum Anchor {
    Corner,
    Knot,
    MiddleKnot,
}

/// Edit-mode delete handles two of three anchor kinds…
pub fn handle_anchor_delete(a: Anchor) -> bool {
    match a {
        Anchor::Knot | Anchor::MiddleKnot => true,
        _ => false,
    }
}

/// …and its animate-mode twin forgot `MiddleKnot`. One-variant gap between
/// siblings: the canonical divergence row.
pub fn handle_anchor_delete_anim(a: Anchor) -> bool {
    matches!(a, Anchor::Knot)
}

pub mod swallows {
    use std::fmt::Write;

    /// Infallible: `write!` into a `String` cannot fail.
    pub fn render(items: &[u32]) -> String {
        let mut s = String::new();
        for i in items {
            let _ = write!(s, "{}", i);
        }
        s
    }

    pub fn cleanup(p: &std::path::Path) {
        let _ = std::fs::remove_file(p);
        let _ = std::fs::remove_dir(p); // unruster: ok — best-effort, absence is fine
    }

    /// `.ok()?` discards the error *value* but propagates the failure — the
    /// caller never continues past it, so nothing is silently swallowed.
    /// A bare `.ok()` on the next line is the real thing.
    pub fn propagates(s: &str) -> Option<u32> {
        let n: u32 = s.parse().ok()?;
        let _ = "x".parse::<u32>().ok();
        Some(n)
    }

    /// A fallback that logs is a policy, not a silent drop.
    pub fn parse_or_warn(s: &str) -> u32 {
        s.parse().unwrap_or_else(|_| {
            eprintln!("bad number {s}, defaulting to 0");
            0
        })
    }
}

pub mod casting {
    /// A local `width()` returning f64. A name-only method-return guess would
    /// type every `.width()` in the tree as f64 — including the u32 one below.
    pub struct Rect {
        pub w: f64,
    }
    impl Rect {
        pub fn width(&self) -> f64 {
            self.w
        }
    }

    pub struct Bitmap;
    impl Bitmap {
        pub fn width(&self) -> u32 {
            0
        }
    }

    pub const BYTES_PER_PIXEL: u32 = 4;

    /// Source type must come out `_`, never `f64`.
    pub fn stride(b: &Bitmap) -> usize {
        let w = b.width();
        let unpadded = w * BYTES_PER_PIXEL;
        unpadded as usize
    }

    pub fn widening(n: u32) -> usize {
        n as usize
    }
    pub fn lossy(f: f64) -> usize {
        f as usize
    }
    pub fn narrowing(n: u64) -> u32 {
        n as u32
    }
}

/// FIELD_REPORTS 2026-12-07 #45: `deliver_votes` asks one question of one
/// variant with a guard and delivers every message whatever the answer; its
/// sibling sorts several variants. No `Resp` arm is missing from a question.
pub mod votes {
    pub struct Req {
        pub term: u64,
    }

    pub enum Msg {
        Req(Req),
        Resp,
        Beat,
    }

    pub fn send_votes(m: &Msg) -> bool {
        matches!(m, Msg::Req(_) | Msg::Resp)
    }

    pub fn deliver_votes(m: &Msg, now: u64) -> bool {
        matches!(m, Msg::Req(r) if r.term < now)
    }
}

/// FIELD_REPORTS 2026-12-08 #59: a printer over a wide parse-tree enum.
pub mod printer {
    pub enum Node {
        Star,
        List(Vec<String>),
        Text(String),
        Ret(u32),
        Num(i64),
        Flag(bool),
    }

    pub struct Unprintable(pub &'static str, pub usize);

    /// The whole body is one `Err(…)` built from the node it is given.
    pub fn unsupported<T>(node: &Node, place: &'static str) -> Result<T, Unprintable> {
        Err(Unprintable(place, std::mem::size_of_val(node)))
    }

    pub fn invalid<T>(what: &'static str) -> Result<T, Unprintable> {
        Err(Unprintable(what, 0))
    }

    pub struct Writer;

    impl Writer {
        /// (a) the catch-all rejects through the helper, with its binding.
        pub fn copy_in_words(&self, columns: &Node) -> Result<(), Unprintable> {
            match columns {
                Node::Star => Ok(()),
                Node::List(_) => Ok(()),
                other => unsupported(other, "columns of a COPY option"),
            }
        }

        pub fn copy_options(&self, arg: &Option<Node>) -> Result<(), Unprintable> {
            match arg {
                None => Ok(()),
                Some(Node::Text(_)) => Ok(()),
                Some(Node::Star) => Ok(()),
                Some(Node::List(_)) => Ok(()),
                Some(_) => invalid("an option"),
            }
        }

        /// (b) `create_` begins most of this impl's fns.
        pub fn create_trigger(&self, arg: &Option<Node>) -> Result<(), Unprintable> {
            match arg {
                Some(Node::List(_)) => Ok(()),
                _ => invalid("a filter without values"),
            }
        }

        pub fn create_function(&self, body: &Option<Node>) -> Result<(), Unprintable> {
            match body {
                None => Ok(()),
                Some(Node::Ret(_)) => Ok(()),
                Some(Node::List(_)) => Ok(()),
                Some(_) => invalid("a body"),
            }
        }

        pub fn create_table(&self) {}
        pub fn create_index(&self) {}
        pub fn create_view(&self) {}
        pub fn create_role(&self) {}
    }
}

/// FIELD_REPORTS 2026-12-08 #63: readers of different kinds of constant.
pub mod constants {
    pub enum Value {
        Text(String),
        Flag(bool),
        Num(i64),
        Null,
    }

    /// A constant written as a string.
    pub fn constant_text(v: &Value) -> Option<String> {
        match v {
            Value::Text(s) => Some(s.clone()),
            _ => None,
        }
    }

    /// A constant `true` or `false`, or a string that spells one.
    pub fn constant_flag(v: &Value) -> Option<bool> {
        match v {
            Value::Flag(b) => Some(*b),
            Value::Text(s) => Some(s == "on"),
            _ => None,
        }
    }
}
