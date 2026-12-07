//! FIELD_REPORTS 2026-12-06 #15: files no `mod` reaches.

pub mod packs;

#[cfg(windows)]
mod platform;

cfg_if::cfg_if! {
    if #[cfg(unix)] {
        mod unix_only;
    }
}

#[path = "elsewhere_named.rs"]
mod renamed;

pub fn run() -> u32 {
    packs::live::emit()
}
