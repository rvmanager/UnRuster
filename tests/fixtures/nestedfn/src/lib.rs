//! Fixture for FIELD_REPORTS 2026-12-07 #38: a row names a fn nested in a
//! method through the method, and `show` resolves that path.

pub mod secrets {
    use std::fs;
    use std::path::Path;

    pub struct DirStore;

    impl DirStore {
        pub fn names_under(root: &Path) -> std::io::Result<Vec<String>> {
            fn walk(dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
                let Ok(entries) = fs::read_dir(dir) else {
                    return Ok(());
                };
                for e in entries.flatten() {
                    out.push(e.file_name().to_string_lossy().into_owned());
                }
                Ok(())
            }
            let mut out = Vec::new();
            walk(root, &mut out)?;
            Ok(out)
        }
    }
}
