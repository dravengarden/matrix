#[cfg(test)]
use std::collections::BTreeSet;

pub(super) const TABLES: [(&str, &str); 2] = [
    ("sqlite", include_str!("sqlite.txt")),
    ("evals_sqlite", include_str!("evals_sqlite.txt")),
];

#[cfg(test)]
pub(super) fn historical(db: &str) -> &'static str {
    match db {
        "sqlite" => include_str!("sqlite_historical.txt"),
        _ => "",
    }
}

#[cfg(test)]
pub(super) fn compare(actual: BTreeSet<String>, manifest: &str) {
    let expected: BTreeSet<_> = manifest.lines().map(String::from).collect();
    assert_eq!(expected.len(), manifest.lines().count());
    assert_eq!(actual, expected);
    let mut missing = expected;
    assert!(missing.pop_first().is_some());
    assert_ne!(missing, actual);
}
