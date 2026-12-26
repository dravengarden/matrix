use super::*;
use std::fmt::Write as _;

#[tokio::test]
async fn the_stores_of_one_database_wait_for_each_other() {
    let root = tempfile::tempdir().unwrap();
    let (main, other) = (root.path().join("main"), root.path().join("other"));
    for file in [&main, &other] {
        std::fs::write(file, "").unwrap();
    }
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&main, &link).unwrap();
    let first = Owners::of_database(Some(&main)).unwrap();
    for (again, same) in [
        (Some(main.as_path()), true),
        (Some(link.as_path()), true),
        (Some(other.as_path()), false),
        (None, false),
    ] {
        let again = Owners::of_database(again).unwrap();
        assert_eq!(Arc::ptr_eq(&first, &again), same);
    }
    assert!(Owners::of_database(Some(&root.path().join("none"))).is_err());
}

/// The functions of `source` that change the value of a registry, whether they take the
/// lock before their transaction, and whether a commit of theirs ends without it.
fn writers(source: &str) -> Vec<(String, bool, bool)> {
    let source = source.split("#[cfg(test)]\nmod tests {").next().unwrap();
    let mut functions = vec![(String::new(), String::new())];
    for line in source.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        if !line.trim_start().starts_with("//")
            && let Some(at) = words.iter().position(|word| *word == "fn")
            && let Some(name) = words.get(at + 1)
        {
            let name = name.split(['(', '<']).next().unwrap();
            functions.push((name.to_owned(), String::new()));
        }
        let text = &mut functions.last_mut().unwrap().1;
        for word in words.iter().filter(|word| **word != "\\") {
            write!(text, "{word} ").unwrap();
        }
    }
    let changes = |text: &str| {
        text.match_indices("provider_account_registries")
            .any(|(at, name)| {
                let (before, after) = (&text[..at], &text[at + name.len()..]);
                let after = after.replace(" = ", "=");
                // An owner is locked in the database like this. It changes nothing.
                let locks = (after.strip_prefix(" SET revision=revision")).is_some_and(|rest| {
                    !rest.starts_with([',', '+', ' ']) || rest.starts_with(" WHERE")
                });
                before.ends_with("INTO ")
                    || before.ends_with("DELETE FROM ")
                    || before.ends_with("UPDATE ") && !locks
            })
    };
    functions.retain(|(_, text)| changes(text));
    (functions.into_iter())
        .map(|(name, text)| {
            let begins = ["sql::begin(", "sql::immediate(", "write_backend!("];
            let begins = begins.iter().filter_map(|it| text.find(it)).min();
            let lock = text.find("let change = self.moved.account_writes.change(owner).await;");
            let locked = matches!((lock, begins), (Some(lock), Some(begins)) if lock < begins);
            let loose = ["sql::commit(", "write_backend!("]
                .iter()
                .any(|it| text.contains(it));
            (
                name,
                locked,
                loose || !text.contains("finish::commit(tx, change"),
            )
        })
        .collect()
}

fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name.ends_with("tests") || name == "postgres" {
            continue;
        }
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|it| it == "rs") {
            found.push(path);
        }
    }
}

/// One without the lock could change an account in the middle of a write for it.
#[test]
fn every_writer_of_the_accounts_takes_the_lock_before_its_transaction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let (mut locked, mut unlocked, mut leaves) = (Vec::new(), Vec::new(), Vec::new());
    for file in files {
        let path = file.strip_prefix(&root).unwrap().display().to_string();
        for (name, locks, loose) in writers(&std::fs::read_to_string(&file).unwrap()) {
            let to = if locks { &mut locked } else { &mut unlocked };
            to.push(format!("{path} {name}"));
            if loose {
                leaves.push(format!("{path} {name}"));
            }
        }
    }
    locked.sort();
    unlocked.sort();
    leaves.sort();
    // The same as below, without the one that works for others.
    assert_eq!(
        leaves,
        unlocked[..3],
        "a caller who is gone frees the accounts early"
    );
    assert_eq!(
        locked,
        [
            "store/provider_accounts.rs mutate_provider_accounts",
            "store/provider_accounts/browser_share_resets.rs finish_share_reset",
            "store/provider_accounts/browser_shares.rs mutate_browser_shares",
            "store/provider_accounts/grants.rs prepare_provider_grant",
            "store/provider_accounts/logins/native_binding.rs bind_native_login_identity",
            "store/supply/extensions.rs provision_or_reuse_custom_account",
        ]
    );
    assert_eq!(
        unlocked,
        [
            // Fixtures for the tests of other packages.
            "store/agents/sequence.rs seed",
            "store/agents/sequence/neighbours.rs agents_for_supply",
            // Before anything is served.
            "store/provider_accounts/legacy_cleanup.rs retire_legacy_card_rows",
            // `with_portable_account` and `commit_sign_in_with_source` call it under the lock.
            "store/provider_accounts/portable/sign_in.rs mark_portable",
        ]
    );
}

/// A command migrates beside a running Controller, out of reach of its lock.
#[test]
fn no_migration_changes_an_account_or_a_sign_in() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../migrations/sqlite");
    let mut read = 0;
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap().to_lowercase();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        for table in ["provider_account_registries", "provider_login_operations"] {
            for change in ["update", "into", "delete from", "drop table", "alter table"] {
                let change = format!("{change} {table}");
                assert!(!text.contains(&change), "{}: {change}", path.display());
            }
        }
        read += 1;
    }
    assert!(read > 100, "only {read} migrations");
}

#[test]
fn the_reader_of_the_source_knows_a_writer_when_it_sees_one() {
    let table = "provider_account_registries";
    for (query, writes) in [
        (
            format!("UPDATE {table} SET revision=revision WHERE 1"),
            false,
        ),
        (
            format!("UPDATE {table} SET revision = revision \\\n WHERE 1"),
            false,
        ),
        (format!("SELECT value FROM {table} WHERE 1"), false),
        (
            format!("UPDATE {table} SET revision=revision+1 WHERE 1"),
            true,
        ),
        (
            format!("UPDATE {table} SET revision=revision,value=$1"),
            true,
        ),
        (format!("UPDATE {table} \\\n SET value=$1"), true),
        (format!("INSERT OR REPLACE INTO {table} VALUES ($1)"), true),
        (format!("DELETE FROM {table}"), true),
    ] {
        let begin = "let mut tx = sql::begin(pool).await?;";
        let lock = "let change = self.moved.account_writes.change(owner).await;";
        let of = |body: String| writers(&format!("async fn it(\n) {{\n{body}\n}}"));
        let expected = |locks| {
            if writes {
                vec![("it".to_owned(), locks, true)]
            } else {
                vec![]
            }
        };
        assert_eq!(
            of(format!("{begin}\n\"{query}\"")),
            expected(false),
            "{query}"
        );
        assert_eq!(of(format!("{begin}\n{lock}\n\"{query}\"")), expected(false));
        assert_eq!(of(format!("{lock}\n{begin}\n\"{query}\"")), expected(true));
        let ends = of(format!(
            "{begin}\n\"{query}\"\nfinish::commit(tx, change).await?;"
        ));
        assert!(ends.iter().all(|(_, _, loose)| !loose), "{query}");
        let ends = of(format!("{begin}\n\"{query}\"\nsql::commit(tx).await?;"));
        assert!(ends.iter().all(|(_, _, loose)| *loose), "{query}");
    }
}
