const TABLES: [&str; 2] = ["events", "transcript_anchors"];

/// How often SQL in `source` names one of the tables. It looks at words, so
/// line breaks and quotes between them do not matter.
pub(super) fn named(source: &str) -> usize {
    let code = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    let code = code.collect::<Vec<_>>().join("\n");
    let words: Vec<&str> = code
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect();
    let pairs = words.windows(2).filter(|pair| {
        let table = |word| TABLES.contains(&word);
        let before = matches!(pair[0], "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE");
        // A table name that is put into a query later.
        (before && table(pair[1])) || (table(pair[0]) && matches!(pair[1], "AS" | "INDEXED"))
    });
    // `FROM events AS e` is one query, not two.
    let mut tables: Vec<*const u8> = pairs
        .map(|pair| pair[usize::from(TABLES.contains(&pair[1]))].as_ptr())
        .collect();
    tables.dedup();
    tables.len()
}
