//! Audit the recorded dispositions against the existing ordered site signatures.
//! No database access, scanner registration or regeneration path.
use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};

const CENSUS: &str = include_str!("census.txt");
const FILES: &str = include_str!("../../session_state_tests/files.txt");
const OWNERS: &str = include_str!("../../session_state_tests/owners.rs");

fn stamp(text: &str) -> String {
    let digest = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, c| {
        (h ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{digest:016x}")
}

// A second, small probe independent of the supplied signatures. Report the
// candidate sites as well as the count so a new call in a known file is visible.
fn probes(source: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut join = false;
    for (index, line) in source.lines().enumerate() {
        let lower = line.to_ascii_lowercase();
        for word in lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty())
        {
            if (join
                && matches!(
                    word,
                    "sessions" | "session_agents" | "session_agent_segments" | "main"
                ))
                || matches!(
                    word,
                    "set_setting" | "put_setting" | "compare_and_put_setting" | "putsetting"
                )
            {
                found.push(format!("{}:{word}", index + 1));
            }
            join = word == "join";
        }
    }
    found
}

fn audit_file(
    path: &str,
    source: &str,
    rows: &[&str],
    signature: &str,
    count: usize,
) -> Result<()> {
    let found = probes(source);
    ensure!(
        found.len() == count,
        "{path}: unclassified access {found:?}"
    );
    let mut lines = source.lines().map(str::trim);
    let mut sites = Vec::new();
    for row in rows {
        let fields: Vec<_> = row.split('\t').collect();
        ensure!(
            fields.len() == 10 && fields.iter().all(|v| !v.trim().is_empty()),
            "{path}: missing disposition at {row}"
        );
        let line = lines
            .find(|text| stamp(text) == fields[1])
            .with_context(|| format!("{path}: missing site {} {}", fields[0], fields[3]))?;
        let scope = if fields[2] == "-" { "" } else { fields[2] };
        sites.push(format!("{scope} {} {line}", fields[3]));
    }
    let actual = format!("{} {}", sites.len(), stamp(&sites.join("\n")));
    ensure!(
        actual == signature,
        "{path}: site inventory changed near {:?} ({actual} vs {signature})",
        rows.last()
    );
    Ok(())
}

fn audit(text: &str) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut expected = BTreeMap::new();
    for line in FILES.lines() {
        let (part, rest) = line.split_once(' ').unwrap();
        let (path, signature) = rest.split_once(' ').unwrap();
        ensure!(
            expected.insert(path, (part, signature)).is_none(),
            "{path}: duplicate file"
        );
    }
    ensure!(expected.len() == 416, "review changed candidate set");
    let mut parts = [0; 6];
    let mut counts = [0; 3];
    let mut dynamic = 0;
    let mut edges = 0;
    let mut lines = text.lines().filter(|l| !l.starts_with('#')).peekable();
    while let Some(line) = lines.next() {
        let fields: Vec<_> = line.split('\t').collect();
        if fields[0] == "+" {
            ensure!(
                fields.len() == 11 && fields.iter().all(|v| !v.trim().is_empty()),
                "incomplete edge {line}"
            );
            edges += 1;
            continue;
        }
        let ["@", path, part, tables, caller, probe_count] = fields.as_slice() else {
            anyhow::bail!("missing file disposition {line}")
        };
        let (owner, signature) = expected
            .remove(path)
            .with_context(|| format!("unclassified file {path}"))?;
        ensure!(
            owner == *part && !caller.is_empty(),
            "{path}: owner or caller"
        );
        if *tables != "-" {
            parts[part.parse::<usize>()? - 1] += 1;
            if *tables == "dynamic" {
                dynamic += 1;
            } else {
                for (n, key) in "SAG".chars().enumerate() {
                    counts[n] += usize::from(tables.contains(key));
                }
            }
        }
        let mut rows = Vec::new();
        while let Some(row) = lines.next_if(|l| !l.starts_with(['@', '+'])) {
            rows.push(row);
        }
        let source =
            std::fs::read_to_string(root.join(path)).with_context(|| format!("read {path}"))?;
        audit_file(path, &source, &rows, signature, probe_count.parse()?)?;
    }
    ensure!(expected.is_empty(), "missing paths {:?}", expected.keys());
    ensure!(
        parts == [8, 22, 22, 22, 25, 7] && counts == [101, 28, 5] && dynamic == 1,
        "direct file split changed"
    );
    ensure!(edges == 76, "indirect edge inventory changed");
    for line in OWNERS.lines().filter(|line| line.ends_with(':')) {
        let prefix = line
            .split_whitespace()
            .last()
            .unwrap()
            .trim_end_matches(':');
        ensure!(
            text.contains(&format!("{prefix}_prefix")),
            "missing {prefix}"
        );
    }
    Ok(())
}

#[test]
fn state_census_has_a_disposition() {
    audit(CENSUS).unwrap();
    let path = "fixture.rs";
    let source = "fn load() { hub.setting(key); }";
    let sig = format!("1 {}", stamp(&format!("load setting {source}")));
    let row = format!(
        "1\t{}\tload\tsetting\t=\t=\tkey\tR\tsetting\tcheck owner",
        stamp(source)
    );
    audit_file(path, source, &[&row], &sig, 0).unwrap();
    let incomplete = row.trim_end_matches("check owner");
    let failure = audit_file(path, source, &[incomplete], &sig, 0)
        .unwrap_err()
        .to_string();
    assert!(failure.contains(path) && failure.contains("load"));
    for (extra, site) in [
        (
            "SELECT s.id FROM events e JOIN sessions AS s ON e.session_id=s.id",
            "2:sessions",
        ),
        ("hub.set_setting(other, value);", "2:set_setting"),
    ] {
        let edited = format!("{source}\n{extra}");
        let failure = audit_file(path, &edited, &[&row], &sig, 0)
            .expect_err(site)
            .to_string();
        assert!(
            failure.contains(path) && failure.contains(site),
            "{failure}"
        );
    }
}
