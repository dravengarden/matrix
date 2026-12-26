/// Text without test modules, line breaks and continuations. A module ends
/// at the brace below its first letter; what follows it counts again.
fn production(text: &str) -> String {
    let mut words = Vec::new();
    let mut module_end = None;
    for line in text.lines() {
        if let Some(end) = &module_end {
            if line == end {
                module_end = None;
            }
        } else if line.contains("mod ") && line.ends_with("tests {") {
            let indent = line.len() - line.trim_start().len();
            module_end = Some(format!("{}}}", &line[..indent]));
        } else {
            words.extend(
                line.split(|c: char| c.is_whitespace() || c == '\\')
                    .filter(|word| !word.is_empty()),
            );
        }
    }
    words.join(" ")
}

pub(super) fn names(tables: &[&str], text: &str) -> bool {
    let text = production(text);
    tables.iter().any(|table| {
        // A list of tables is a way to build a statement. A single word such as
        // "machines" is also the key of many documents.
        table.contains('_') && text.contains(&format!("\"{table}\""))
            || ["FROM", "JOIN", "INTO", "UPDATE"].iter().any(|verb| {
                text.match_indices(&format!("{verb} {table}"))
                    .any(|(at, found)| {
                        let next = text[at + found.len()..].chars().next();
                        next.is_none_or(|c| !c.is_alphanumeric() && c != '_')
                    })
            })
    })
}
