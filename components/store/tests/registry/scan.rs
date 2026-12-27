//! Lexical discovery, deliberately conservative for mixed test/production files.
//! Count registry SQL by symbol. Other signals record presence per file and name.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const SCHEMA: &str = include_str!("../../src/store/provider_accounts/home/schema.rs");
const METHODS: &str = include_str!("methods.txt");

pub fn tables() -> BTreeSet<&'static str> {
    SCHEMA
        .lines()
        .filter_map(|line| line.trim().strip_prefix("name: \"")?.strip_suffix("\","))
        .collect()
}

fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
}

pub struct Scan {
    tables: BTreeSet<&'static str>,
    methods: BTreeSet<&'static str>,
}

impl Scan {
    pub fn new() -> Self {
        Self {
            tables: tables(),
            methods: METHODS.lines().collect(),
        }
    }

    pub fn edges(&self, path: &str, source: &str) -> BTreeMap<String, usize> {
        let mut edges = BTreeMap::new();
        let mut add = |edge| {
            edges.insert(edge, 1);
        };
        let mut sql = BTreeMap::new();
        let rust = path.ends_with(".rs");
        let mut prev = "";
        let mut before = "";
        let mut symbol = "";
        let registry = path.contains("/store/provider_accounts");
        let retained = path.contains("/store/retained_settings");
        let scoped = retained
            || path.split('/').any(|part| {
                matches!(
                    part.trim_end_matches(".rs"),
                    "provider_accounts" | "account_controls" | "account_holds"
                )
            });
        // Older integration trees still contain a PostgreSQL importer and
        // backend. Neither is a caller of the SQLite registry.
        if path == "components/store/src/store/copy.rs" && source.contains("fn postgres_to_sqlite(")
        {
            return edges;
        }
        let mut postgres = false;
        for line in source.lines() {
            if line.starts_with("impl PostgresStorage {") {
                postgres = true;
            }
            if postgres {
                postgres = line != "}";
                continue;
            }
            let line = line.trim();
            if line.starts_with("//") || line.starts_with("--") {
                continue;
            }
            let line = line.trim_end_matches('\\');
            for word in words(line) {
                if prev == "fn" {
                    symbol = word;
                    if registry && line.contains("pub") {
                        add(format!("api:{word}"));
                    }
                }
                if word.eq_ignore_ascii_case("main") && line.contains("main.") {
                    continue;
                }
                let access = match prev {
                    "FROM" | "from" if before.eq_ignore_ascii_case("delete") => "delete",
                    "FROM" | "from" | "JOIN" | "join" => "read",
                    "INTO" | "into" => "insert",
                    "UPDATE" | "update" => "update",
                    "REFERENCES" | "references" => "fk",
                    _ if prev.eq_ignore_ascii_case("from") || prev.eq_ignore_ascii_case("join") => {
                        "read"
                    }
                    _ if prev.eq_ignore_ascii_case("into")
                        || prev.eq_ignore_ascii_case("update") =>
                    {
                        "write"
                    }
                    _ => "",
                };
                if word.starts_with("core_account_registry_")
                    || self.tables.contains(word)
                    || (!access.is_empty()
                        && self.tables.contains(word.to_ascii_lowercase().as_str()))
                {
                    if !access.is_empty() {
                        *sql.entry(format!("{symbol}:{access}:{}", word.to_ascii_lowercase()))
                            .or_insert(0) += 1;
                    } else if line.contains(&format!("\"{word}\""))
                        || word.starts_with("core_account_registry_")
                    {
                        add(format!("name:{word}"));
                    }
                }
                if rust
                    && prev != "fn"
                    && self.methods.contains(word)
                    && (word != "provider_accounts" || line.contains(".provider_accounts"))
                {
                    add(format!(":call:{word}"));
                }
                if rust {
                    match word {
                        "provider_accounts"
                            if access.is_empty() && !line.contains("\"provider_accounts\"") =>
                        {
                            add(format!(":service:{word}"))
                        }
                        "LOGOUT" | "read_logout" | "merge_logout" | "logout" if retained => {
                            add(format!(":logout:{word}"))
                        }
                        "account_controls"
                        | "account_gate"
                        | "set_account_gate"
                        | "set_start_brake"
                        | "handoff_refusal"
                        | "revival_gate"
                        | "start_brake"
                        | "parked_reason"
                        | "send_gate"
                        | "signal_pending"
                        | "braked"
                        | "logout_record"
                        | "logout_key"
                        | "provider_account_logout"
                        | "PROVIDER_ACCOUNT_LOGOUT_PREFIX"
                        | "RegistryRows" => add(format!(":guard:{word}")),
                        "accounts" if line.contains("state.accounts") => {
                            add(format!(":service:accounts"))
                        }
                        "setting"
                        | "settings"
                        | "put_setting"
                        | "set_setting"
                        | "load_settings"
                        | "delete_setting"
                        | "remove_setting"
                        | "get_setting"
                        | "queue_setting"
                        | "with_settings_mut"
                        | "settings_snapshot"
                        | "settings_at"
                        | "commit_setting_locked"
                        | "publish_setting"
                        | "set_setting_durable"
                        | "settings_keys"
                            if scoped
                                && prev != "fn"
                                && (word != "settings" || !access.is_empty()) =>
                        {
                            add(format!(":settings:{word}"))
                        }
                        _ => {}
                    }
                }
                before = prev;
                prev = word;
            }
            if scoped && (line.contains('{') || line.contains("concat!")) {
                for op in ["FROM ", "JOIN ", "INTO ", "UPDATE "] {
                    if line.split(op).skip(1).any(|tail| {
                        tail.trim_start().starts_with('{')
                            || tail.trim_start().starts_with('"') && line.contains("concat!")
                    }) {
                        let op = op.trim();
                        add(format!(":dynamic:{op}"));
                    }
                }
            }
        }
        edges.extend(sql);
        edges
    }

    fn visit(&self, root: &Path, dir: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if path == root.join("components/machine")
                || (dir == root.join("tools") && name != "main-store.ts")
                || name.starts_with('.')
                || name.ends_with("_tests")
                || name == "integration-tests"
                || matches!(
                    name,
                    "tests" | "target" | "node_modules" | "fixtures" | "dist"
                )
                || entry.file_type().unwrap().is_symlink()
            {
                continue;
            }
            if path.is_dir() {
                self.visit(root, &path, found);
                continue;
            }
            if !matches!(
                path.extension().and_then(|x| x.to_str()),
                Some("rs" | "sql" | "ts" | "py" | "sh" | "js" | "mjs")
            ) || name.ends_with("_tests.rs")
                || name.ends_with("_test.ts")
                || name == "tests.rs"
            {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap().to_str().unwrap();
            let src = fs::read_to_string(&path).unwrap();
            let edges = self.edges(rel, &src);
            if !edges.is_empty() {
                let summary = edges
                    .into_iter()
                    .map(|(key, n)| if n == 1 { key } else { format!("{key}*{n}") })
                    .collect::<Vec<_>>()
                    .join(" ");
                found.insert(rel.to_owned(), summary);
            }
        }
    }

    pub fn inventory(&self, root: &Path) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        for dir in ["components", "src", "tools", "migrations"] {
            self.visit(root, &root.join(dir), &mut found);
        }
        found
    }
}
