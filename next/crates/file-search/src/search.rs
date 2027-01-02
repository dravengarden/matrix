//! The rules of the present file picker: ignored and hidden files stay out,
//! links are not followed, and the most central files come first.
use clock::Instant;
use std::{
    path::Path,
    time::{Duration, SystemTime},
};

use ignore::WalkBuilder;
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};

const SCANNED: usize = 20_000;
pub const WALK: Duration = Duration::from_secs(2);
pub const NAME_BYTES: usize = 1024;

struct Entry {
    path: String,
    depth: usize,
    modified: SystemTime,
}

pub fn search(root: &Path, query: &str, limit: usize) -> Vec<String> {
    let mut entries = collect(root);
    let query = query.trim();
    if query.is_empty() {
        entries.sort_by(|a, b| {
            (a.depth.cmp(&b.depth))
                .then_with(|| b.modified.cmp(&a.modified))
                .then_with(|| a.path.cmp(&b.path))
        });
    } else {
        entries = ranked(entries, query);
    }
    entries.truncate(limit);
    entries.into_iter().map(|entry| entry.path).collect()
}

fn collect(root: &Path) -> Vec<Entry> {
    let until = Instant::now() + WALK;
    WalkBuilder::new(root)
        .parents(true)
        .build()
        .take_while(|_| Instant::now() < until)
        .flatten()
        .filter(|found| found.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|found| {
            let path = found.path().strip_prefix(root).ok()?;
            let name = path.to_str()?;
            // Such a name cannot be written as a reference on one line.
            (name.len() <= NAME_BYTES && !name.chars().any(char::is_control)).then(|| Entry {
                path: name.to_owned(),
                depth: path.components().count(),
                modified: found
                    .metadata()
                    .ok()
                    .and_then(|data| data.modified().ok())
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .take(SCANNED)
        .collect()
}

fn ranked(entries: Vec<Entry>, query: &str) -> Vec<Entry> {
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut text = Vec::new();
    let mut scored: Vec<(u32, Entry)> = entries
        .into_iter()
        .filter_map(|entry| {
            let score = pattern.score(Utf32Str::new(&entry.path, &mut text), &mut matcher)?;
            Some((score, entry))
        })
        .collect();
    scored.sort_by(|(left, a), (right, b)| {
        (right.cmp(left))
            .then_with(|| a.depth.cmp(&b.depth))
            .then_with(|| a.path.len().cmp(&b.path.len()))
            .then_with(|| a.path.cmp(&b.path))
    });
    scored.into_iter().map(|(_, entry)| entry).collect()
}

#[cfg(test)]
mod tests {
    use super::search;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn keeps_the_rules_of_the_present_picker() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().join("checkout");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir_all(root.join("built")).unwrap();
        fs::create_dir_all(place.path().join("outside")).unwrap();
        for name in [
            "README.md",
            "src/main.rs",
            "src/deep/main.rs",
            "built/main.rs",
            ".env",
            "local.key",
            "two\nlines.rs",
            "../outside/main.rs",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        fs::write(root.join(".gitignore"), "built/\n*.key\n").unwrap();
        symlink(place.path().join("outside"), root.join("away")).unwrap();
        symlink(place.path().join("outside/main.rs"), root.join("main.rs")).unwrap();

        assert_eq!(
            search(&root, "", 20),
            ["README.md", "src/main.rs", "src/deep/main.rs"]
        );
        assert_eq!(
            search(&root, "MAIN", 20),
            ["src/main.rs", "src/deep/main.rs"]
        );
        assert_eq!(search(&root, "main", 1), ["src/main.rs"]);
        assert_eq!(search(&root, "deepmain", 20), ["src/deep/main.rs"]);
        for query in ["env", "key", "outside", "lines", "zzz"] {
            assert!(search(&root, query, 20).is_empty(), "{query}");
        }
    }
}
