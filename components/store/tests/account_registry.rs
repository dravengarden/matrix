//! Standalone R0 inventory. Cargo discovers this test without changing the
//! shared source-scan registrations. The manifest is evidence, not permission.
#[cfg(feature = "full")]
#[path = "registry/fixtures.rs"]
mod fixtures;
#[path = "registry/scan.rs"]
mod scan;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[test]
fn every_registry_access_has_an_owner() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let observed = scan::Scan::new().inventory(root);
    let mut expected = BTreeMap::new();
    let mut owners = BTreeMap::new();
    for line in include_str!("registry/access.tsv").lines() {
        let (owner, rest) = line.split_once('\t').unwrap();
        assert!(matches!(owner, "1" | "2" | "3" | "4" | "5"));
        let (file, edges) = rest.split_once('\t').unwrap();
        owners.insert(file, owner);
        assert!(expected.insert(file.to_owned(), edges.to_owned()).is_none());
    }
    // Keep the group 6 inventory exact on the original branch. Pin the
    // additional settings sites on each integration tree as a set, never
    // as optional lines. Fold these into access.tsv after integration.
    for (module, additions) in [
        (
            "retained_settings.rs",
            include_str!("registry/retained.tsv"),
        ),
        (
            "session_lineage/moved_purge/kept.rs",
            include_str!("registry/session_settings.tsv"),
        ),
    ] {
        if !root
            .join("components/store/src/store")
            .join(module)
            .is_file()
        {
            continue;
        }
        for line in additions.lines() {
            let (file, extra) = line.split_once('\t').unwrap();
            let current = expected.entry(file.to_owned()).or_default();
            let mut edges: Vec<_> = current
                .split_whitespace()
                .chain(extra.split_whitespace())
                .collect();
            edges.sort_unstable();
            *current = edges.join(" ");
        }
    }
    let mut differences = 0;
    for file in expected
        .keys()
        .chain(observed.keys())
        .collect::<BTreeSet<_>>()
    {
        if expected.get(file) != observed.get(file) {
            differences += 1;
            eprintln!(
                "{file}\nreviewed: {:?}\nobserved: {:?}",
                expected.get(file),
                observed.get(file)
            );
        }
    }
    assert_eq!(
        differences, 0,
        "review new, changed and obsolete registry callers"
    );
    let mut callers = BTreeSet::new();
    for line in include_str!("registry/service.tsv").lines() {
        let mut fields = line.split('\t');
        let owner = fields.next().unwrap();
        assert!(matches!(
            fields.next(),
            Some("asks again at commit" | "never decides" | "display only")
        ));
        let path = fields.next().unwrap();
        assert_eq!(owners[path], owner, "{path}");
        assert!(fields.next().is_none() && callers.insert(path));
        assert!(
            observed[path].contains(":service:") || observed[path].contains(":guard:"),
            "{path}"
        );
    }
    assert_eq!(callers.len(), 41);
}

#[test]
fn registry_inventory_tracks_indirect_and_repeated_access() {
    let scan = scan::Scan::new();
    for source in [
        "SELECT * FROM x JOIN provider_account_registries r",
        "select * FrOm main.identity_links",
        "DELETE FROM core_retained_settings",
        "DELETE FROM core_account_registry_provider_account_stops",
        "format!(\"UPDATE {table} SET field=?\")",
        "rows::insert_custom_metadata!(tx, owner, id, key)",
        "use service::provider_accounts as accounts;",
        "state.account_controls.signal_pending(id)",
        "runtime.set_account_gate(gate, recorder)",
        "keys::PROVIDER_ACCOUNT_LOGOUT_PREFIX",
        "env.setting(&dynamic_key)",
        "other.set_setting(name, value)",
        "db.registry_row_for_change(owner)",
    ] {
        let first = scan.edges("new.rs", source);
        assert!(!first.is_empty(), "{source}");
        let twice = scan.edges("new.rs", &format!("{source}\n{source}"));
        assert_ne!(first, twice, "{source}");
    }
}

#[cfg(feature = "full")]
#[test]
fn registry_shared_inputs_cover_all_tables_and_opposing_copies() -> rusqlite::Result<()> {
    use fixtures::*;
    let absent = empty()?;
    let old = populated(1, false, "revoked")?;
    let new = populated(2, true, "ready")?;
    let tables = scan::tables();
    assert_eq!(tables.len(), 23);
    for table in tables {
        let suffix = if table == "provider_account_registries" {
            "rows"
        } else {
            table
        };
        let sql = format!("SELECT EXISTS(SELECT 1 FROM core_account_registry_{suffix})");
        for (db, present) in [(&absent, false), (&old, true), (&new, true)] {
            assert_eq!(
                db.query_row(&sql, [], |row| row.get::<_, bool>(0))?,
                present,
                "{table}"
            );
        }
    }
    for (db, enabled, lifecycle) in [(&old, false, "revoked"), (&new, true, "ready")] {
        let (raw, state, result): (String, String, String) = db.query_row(
            "SELECT r.value,m.credential_lifecycle,o.result FROM core_account_registry_rows r
             JOIN core_account_registry_account_metadata m USING(owner_user_id)
             JOIN core_account_registry_provider_account_operations o USING(owner_user_id)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let registry: matrix_store::store::provider_accounts::Registry =
            serde_json::from_str(&raw).unwrap();
        assert_eq!(registry.accounts[0].enabled, enabled);
        assert_eq!(registry.defaults["fake"].as_str(), ACCOUNT);
        assert_eq!(state, lifecycle);
        assert_eq!(result, OPERATION);
    }
    assert!(LOGOUT.ends_with(ACCOUNT));
    assert_eq!(pending_logout()["targets"][0]["state"], "pending");
    Ok(())
}
