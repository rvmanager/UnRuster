//! Never declared: rustc never compiles this file.
pub fn emit_quiz() -> u32 {
    let mut total = 0;
    for i in 0..10 {
        total += build_question(i) * 2 + build_question(i + 1);
    }
    total
}

fn build_question(i: u32) -> u32 {
    i * 3 + 1
}
