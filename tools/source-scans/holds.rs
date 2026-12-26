use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
const SPEC: &str = "specs/changes/chg-n24pzc-hub-sunset/spec.md";

/// Where the Hub gives a prompt to the dispatcher, and how often.
const STARTS: &[(&str, usize)] = &[
    ("src/core/hub_in_flight.rs", 1),
    ("src/core/hub_queue.rs", 2),
    ("src/core/hub_queue/drafts.rs", 2),
    ("src/core/hub_queue/submit.rs", 3),
    ("src/core/hub_superagent.rs", 1),
    ("src/core/hub_wrap_up.rs", 2),
];

fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|it| it == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn no_new_place_gives_a_prompt_to_the_dispatcher() {
    let root = super::root();
    let mut files = Vec::new();
    sources(&root.join("src/core"), &mut files);
    let mut starts = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let direct = |line: &&str| {
            let line = line.trim();
            !line.starts_with("//")
                && ((line.contains("begin_direct_dispatch(") && !line.contains("fn "))
                    || line == "DispatchReq {")
        };
        let count = text.lines().filter(direct).count();
        if count > 0 {
            let name = file.strip_prefix(root).unwrap().to_str().unwrap();
            starts.insert(name.to_owned(), count);
        }
    }
    let known = STARTS
        .iter()
        .map(|(name, count)| ((*name).to_owned(), *count));
    assert_eq!(
        starts,
        known.collect(),
        "see \"What holds a prompt\" in {SPEC}"
    );
}

#[test]
fn every_hold_names_its_place_and_its_test() {
    let design = std::fs::read_to_string(super::root().join(SPEC)).unwrap();
    let section = design.split_once("#### What holds a prompt").unwrap().1;
    let section = section.split_once("\n#### ").unwrap().0;
    let mut tests = BTreeSet::new();
    let mut rows = 0;
    for row in section.lines().filter(|line| line.starts_with("| H")) {
        rows += 1;
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        assert!(!cells[2].is_empty() && !cells[3].is_empty(), "{row}");
        assert!(
            matches!(cells[4], "Rules" | "Controller" | "Handler" | "None"),
            "{row}"
        );
        for test in cells[6].split(", ") {
            match test.strip_prefix('`') {
                Some(name) => drop(tests.insert(name.trim_end_matches('`').to_owned())),
                // Not written yet: the slice that brings it.
                None => assert!(test.starts_with("Slice ") && test.contains('`'), "{row}"),
            }
        }
    }
    assert!(rows > 40, "{rows}");
    let mut files = Vec::new();
    for place in [
        "src",
        "components/server-runtime/src",
        "components/server/src",
    ] {
        sources(&super::root().join(place), &mut files);
    }
    sources(&super::root().join("components/session-rules"), &mut files);
    for file in files {
        let text = std::fs::read_to_string(file).unwrap();
        tests.retain(|name| !text.contains(&format!("fn {name}")));
    }
    assert!(tests.is_empty(), "no such test: {tests:?}");
}
