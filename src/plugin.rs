//! Generic first-party Cowboy plugin metadata.
//!
//! Agent Plugins embed a typed, data-only Provider capability payload and Zed
//! keeps its GPL-isolated adapter process. The generic contract exclusively
//! owns identity and lifecycle for both kinds.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use anyhow::{Context as _, Result, ensure};
#[cfg(test)]
use cowboy_plugin_sdk::PluginKind;
use cowboy_plugin_sdk::{ComponentDependency, PluginManifest};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentRegistry {
    schema_version: u16,
    active_release: String,
    releases: Vec<ComponentRelease>,
}

/// Releases no in-tree Plugin or worker pin references any more. They stay
/// part of the one ordered history every reader validates.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentRegistryArchive {
    schema_version: u16,
    releases: Vec<ComponentRelease>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentRelease {
    version: String,
    /// Optional predecessor recorded by the 3.267.0 publisher.
    #[serde(default, deserialize_with = "deserialize_previous_release")]
    previous: Option<String>,
    components: Vec<ComponentRecord>,
    plugins: BTreeMap<String, String>,
    closure: Option<ComponentClosure>,
    #[serde(default, deserialize_with = "deserialize_component_additions")]
    component_additions: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_component_additions")]
    plugin_additions: Option<Vec<String>>,
    /// Explicit retirement of first-party Plugin identities. A retired identity
    /// never returns, and earlier releases that recorded it stay immutable.
    #[serde(default, deserialize_with = "deserialize_component_additions")]
    plugin_removals: Option<Vec<String>>,
}

fn deserialize_previous_release<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

fn deserialize_component_additions<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<String>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentClosure {
    component_dependencies: BTreeMap<String, Vec<String>>,
    plugins: BTreeMap<String, PluginSourceSnapshot>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PluginSourceSnapshot {
    component_release: String,
    components: Vec<ComponentDependency>,
    source_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentRecord {
    id: String,
    version: String,
    publisher: String,
    sources: Vec<String>,
    digest: String,
    package: Option<ComponentPackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentPackage {
    kind: ComponentPackageKind,
    name: String,
    manifest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ComponentPackageKind {
    Cargo,
    Npm,
}

const FIRST_PARTY_PLUGIN_SOURCES: &[&str] = crate::first_party_sources::PLUGIN_SOURCES;
const COMPONENT_REGISTRY_SOURCE: &str = include_str!("../components/registry.json");
const COMPONENT_REGISTRY_ARCHIVE_SOURCE: &str = include_str!("../components/registry-archive.json");

pub fn first_party_plugins() -> &'static [PluginManifest] {
    static PLUGINS: OnceLock<Vec<PluginManifest>> = OnceLock::new();
    PLUGINS.get_or_init(|| {
        FIRST_PARTY_PLUGIN_SOURCES
            .iter()
            .map(|source| {
                let manifest: PluginManifest =
                    serde_json::from_str(source).expect("first-party plugin manifest must parse");
                manifest
                    .validate()
                    .expect("first-party plugin manifest must validate");
                validate_against_active_release(&manifest)
                    .expect("first-party plugin must have an unchanged exact component closure");
                manifest
            })
            .collect()
    })
}

pub fn active_component_release() -> &'static str {
    component_registry().active_release.as_str()
}

fn component_registry() -> &'static ComponentRegistry {
    static REGISTRY: OnceLock<ComponentRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let registry =
            merged_component_registry(COMPONENT_REGISTRY_SOURCE, COMPONENT_REGISTRY_ARCHIVE_SOURCE);
        assert!(
            matches!(registry.schema_version, 2 | 3),
            "component registry schema must be supported"
        );
        let active = registry
            .releases
            .last()
            .expect("component registry must have a release");
        assert_eq!(
            active.version, registry.active_release,
            "active component release must be last"
        );
        registry
    })
}

/// The live registry plus its archive, as one history ordered by release.
fn merged_component_registry(live: &str, archive: &str) -> ComponentRegistry {
    let mut registry: ComponentRegistry =
        serde_json::from_str(live).expect("component registry must parse");
    let archive: ComponentRegistryArchive =
        serde_json::from_str(archive).expect("component registry archive must parse");
    assert_eq!(
        archive.schema_version, registry.schema_version,
        "component registry archive schema must match the live registry"
    );
    let active = registry
        .releases
        .last()
        .map(|release| release.version.clone());
    registry.releases.extend(archive.releases);
    let version = |release: &ComponentRelease| {
        semver::Version::parse(&release.version).expect("component release must be a version")
    };
    registry.releases.sort_by_key(version);
    let mut previous = None;
    for release in &registry.releases {
        if let Some(expected) = &release.previous {
            assert_eq!(Some(expected), previous, "incorrect component predecessor");
        }
        previous = Some(&release.version);
    }
    assert!(
        registry
            .releases
            .windows(2)
            .all(|pair| version(&pair[0]) < version(&pair[1])),
        "component releases must be unique"
    );
    assert_eq!(
        registry
            .releases
            .last()
            .map(|release| release.version.clone()),
        active,
        "the active component release must be the newest live release"
    );
    registry
}

fn validate_against_active_release(manifest: &PluginManifest) -> Result<()> {
    validate_against_registry(manifest, component_registry())
}

fn validate_against_registry(
    manifest: &PluginManifest,
    registry: &ComponentRegistry,
) -> Result<()> {
    manifest.validate()?;
    ensure!(
        matches!(registry.schema_version, 2 | 3),
        "unsupported component registry schema"
    );
    let release = registry
        .releases
        .last()
        .context("component release is missing")?;
    ensure!(
        release.version == registry.active_release,
        "active component release must be last"
    );
    ensure!(
        (registry.schema_version == 3) == release.closure.is_some(),
        "registry schema and closure policy disagree"
    );
    validate_component_identity_history(registry)?;
    let pinned = registry
        .releases
        .iter()
        .find(|candidate| candidate.version == manifest.component_release)
        .context("plugin references an unknown component release")?;
    ensure!(
        release.closure.is_some() || manifest.component_release == release.version,
        "plugin component release does not match active component release"
    );
    let minimum_version = release
        .plugins
        .get(&manifest.id)
        .context("plugin is absent from active component release")?;
    ensure!(
        semver::Version::parse(&manifest.version)? >= semver::Version::parse(minimum_version)?,
        "plugin version predates active component release"
    );
    let components = component_map(release)?;
    let pinned_components = component_map(pinned)?;
    for dependency in &manifest.components {
        ensure!(
            pinned_components
                .get(dependency.id.as_str())
                .map(|component| component.version.as_str())
                == Some(dependency.version.as_str()),
            "plugin component dependency does not match its declared release"
        );
    }
    let mut closure: BTreeSet<&str> = manifest
        .components
        .iter()
        .map(|dependency| dependency.id.as_str())
        .collect();
    if let Some(graph) = &release.closure {
        validate_dependency_graph(release, graph)?;
        let snapshot = graph
            .plugins
            .get(&manifest.id)
            .context("Plugin has no source snapshot")?;
        ensure!(
            valid_source_digest(&snapshot.source_digest),
            "invalid Plugin source digest"
        );
        if manifest.version == *minimum_version {
            ensure!(
                snapshot.component_release == manifest.component_release
                    && snapshot.components == manifest.components,
                "unchanged Plugin version has changed component binding"
            );
        }
        closure.clear();
        for dependency in &manifest.components {
            collect_dependencies(
                &dependency.id,
                &graph.component_dependencies,
                &mut BTreeSet::new(),
                &mut closure,
            )?;
        }
    }
    for id in closure {
        let active = components
            .get(id)
            .context("unknown component in Plugin closure")?;
        ensure!(
            pinned_components.get(id) == Some(active),
            "plugin has a changed component closure: {id}"
        );
    }
    Ok(())
}

fn validate_dependency_graph(release: &ComponentRelease, graph: &ComponentClosure) -> Result<()> {
    ensure!(
        graph
            .component_dependencies
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>()
            == release
                .components
                .iter()
                .map(|component| component.id.as_str())
                .collect(),
        "component closure node set differs from registry"
    );
    ensure!(
        graph.plugins.keys().eq(release.plugins.keys()),
        "Plugin closure node set differs from registry"
    );
    // Validate the whole finite graph, even nodes this Plugin doesn't use.
    let mut checked = BTreeSet::new();
    for id in graph.component_dependencies.keys() {
        collect_dependencies(
            id,
            &graph.component_dependencies,
            &mut BTreeSet::new(),
            &mut checked,
        )?;
    }
    Ok(())
}

/// Build metadata only. The additive migration does not grant Plugin/runtime
/// authority, rewrite old component identities or bypass exact closure checks.
fn validate_component_identity_history(registry: &ComponentRegistry) -> Result<()> {
    let mut seen_plugins: BTreeSet<&str> = BTreeSet::new();
    for (index, release) in registry.releases.iter().enumerate() {
        let previous = index.checked_sub(1).map(|index| &registry.releases[index]);
        for (migration, label) in [
            (&release.plugin_additions, "Plugin additions"),
            (&release.plugin_removals, "Plugin removals"),
        ] {
            if let Some(ids) = migration {
                ensure!(
                    registry.schema_version == 3
                        && release.closure.is_some()
                        && previous.is_some_and(|old| old.closure.is_some())
                        && !ids.is_empty(),
                    "{label} require a nonempty post-baseline migration"
                );
            }
        }
        if let Some(previous) = previous {
            let mut expected: BTreeSet<&str> =
                previous.plugins.keys().map(String::as_str).collect();
            for id in release.plugin_removals.as_deref().unwrap_or_default() {
                ensure!(
                    expected.remove(id.as_str()),
                    "Plugin removal duplicates or names an absent identity"
                );
            }
            for id in release.plugin_additions.as_deref().unwrap_or_default() {
                ensure!(
                    !seen_plugins.contains(id.as_str()) && expected.insert(id),
                    "Plugin addition duplicates or reuses an identity"
                );
            }
            ensure!(
                expected == release.plugins.keys().map(String::as_str).collect(),
                "Plugin identity change needs an exact declared addition or removal"
            );
        }
        seen_plugins.extend(release.plugins.keys().map(String::as_str));
        if let Some(additions) = &release.component_additions {
            ensure!(
                registry.schema_version == 3
                    && release.closure.is_some()
                    && previous.is_some_and(|old| old.closure.is_some())
                    && !additions.is_empty(),
                "component additions require a nonempty post-baseline migration"
            );
        }
        let Some(previous) =
            previous.filter(|old| old.closure.is_some() && release.closure.is_some())
        else {
            continue;
        };
        let mut expected: BTreeSet<&str> =
            previous.components.iter().map(|c| c.id.as_str()).collect();
        for id in release.component_additions.as_deref().unwrap_or_default() {
            ensure!(
                expected.insert(id.as_str()),
                "component addition duplicates or reuses an identity"
            );
        }
        let actual: BTreeSet<&str> = release.components.iter().map(|c| c.id.as_str()).collect();
        ensure!(
            actual.len() == release.components.len() && actual == expected,
            "component identity change needs exact additive migration; removal is forbidden"
        );
    }
    Ok(())
}

fn collect_dependencies<'a>(
    id: &'a str,
    graph: &'a BTreeMap<String, Vec<String>>,
    visiting: &mut BTreeSet<&'a str>,
    visited: &mut BTreeSet<&'a str>,
) -> Result<()> {
    ensure!(!visiting.contains(id), "component dependency cycle");
    if visited.contains(id) {
        return Ok(());
    }
    let edges = graph.get(id).context("missing component dependency node")?;
    ensure!(
        edges.iter().collect::<BTreeSet<_>>().len() == edges.len(),
        "duplicate component dependency"
    );
    visiting.insert(id);
    for edge in edges {
        collect_dependencies(edge, graph, visiting, visited)?;
    }
    visiting.remove(id);
    visited.insert(id);
    Ok(())
}

fn valid_source_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn component_map(release: &ComponentRelease) -> Result<BTreeMap<&str, &ComponentRecord>> {
    let components: BTreeMap<_, _> = release
        .components
        .iter()
        .map(|component| {
            ensure!(
                !component.sources.is_empty(),
                "component has no source roots"
            );
            ensure!(
                !component.publisher.is_empty(),
                "component has no publisher"
            );
            ensure!(
                valid_source_digest(&component.digest),
                "component has invalid digest"
            );
            let package = component
                .package
                .as_ref()
                .context("active component has no distributable package")?;
            ensure!(!package.name.is_empty(), "component package name is empty");
            ensure!(
                !package.manifest.is_empty(),
                "component package manifest is empty"
            );
            match package.kind {
                ComponentPackageKind::Cargo | ComponentPackageKind::Npm => {}
            }
            Ok((component.id.as_str(), component))
        })
        .collect::<Result<_>>()?;
    ensure!(
        components.len() == release.components.len(),
        "duplicate component identity"
    );
    Ok(components)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pin migration tests to their immutable matrix. Later SDK/Plugin releases
    // are allowed to adopt the then-active matrix without rewriting these tests.
    fn migration_registry() -> ComponentRegistry {
        let mut registry = component_registry().clone();
        let index = registry
            .releases
            .iter()
            .position(|release| release.version == "3.1.0")
            .unwrap();
        registry.releases.truncate(index + 1);
        registry.active_release = "3.1.0".to_owned();
        registry
    }

    /// Migration snapshots keep every historical identity; a retired Plugin
    /// has no current source manifest to rebind, so it is skipped explicitly.
    fn historical_plugin_ids(release: &ComponentRelease) -> Vec<&String> {
        let retired: BTreeSet<&str> = component_registry()
            .releases
            .iter()
            .flat_map(|release| release.plugin_removals.iter().flatten())
            .map(String::as_str)
            .collect();
        release
            .plugins
            .keys()
            .filter(|id| !retired.contains(id.as_str()))
            .collect()
    }

    fn migration_manifest(id: &str) -> PluginManifest {
        let registry = migration_registry();
        let active = registry.releases.last().unwrap();
        let snapshot = &active.closure.as_ref().unwrap().plugins[id];
        let mut manifest = first_party_plugins()
            .iter()
            .find(|plugin| plugin.id == id)
            .unwrap()
            .clone();
        manifest.version = active.plugins[id].clone();
        manifest.component_release = snapshot.component_release.clone();
        manifest.components = snapshot.components.clone();
        manifest
    }

    #[test]
    fn every_first_party_integration_is_a_valid_plugin() {
        let plugins = first_party_plugins();
        assert!(plugins.len() >= 7);
        assert!(plugins.iter().any(|plugin| plugin.id == "zed"));
        assert!(
            plugins
                .iter()
                .filter(|plugin| plugin.kind == PluginKind::AgentProvider)
                .count()
                >= 6
        );
    }

    #[test]
    fn component_dependencies_are_exact_and_unique() {
        let mut manifest = first_party_plugins()[0].clone();
        manifest.components.push(manifest.components[0].clone());
        assert!(manifest.validate().is_err());
        manifest.components.pop();
        manifest.components[0].version = "1.x".to_owned();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn web_component_release_preserves_historical_plugin_bindings() {
        let registry = migration_registry();
        assert_eq!(registry.schema_version, 3);
        for id in historical_plugin_ids(registry.releases.last().unwrap()) {
            let manifest = migration_manifest(id);
            assert_ne!(manifest.component_release, registry.active_release);
            validate_against_registry(&manifest, &registry).unwrap();
        }
    }

    #[test]
    fn component_registry_reader_retains_schema_two_support() {
        let mut registry = migration_registry();
        registry
            .releases
            .retain(|release| release.closure.is_none());
        registry.active_release = registry.releases.last().unwrap().version.clone();
        registry.schema_version = 2;
        for id in historical_plugin_ids(registry.releases.last().unwrap()) {
            validate_against_registry(&migration_manifest(id), &registry).unwrap();
        }
    }

    #[test]
    fn additive_registry_reader_preserves_all_historical_plugin_bindings() {
        let registry = component_registry();
        let addition = registry
            .releases
            .iter()
            .find(|release| release.version == "3.4.0")
            .unwrap();
        assert_eq!(
            addition.component_additions.as_deref(),
            Some(["cowboy.provider-authoring".to_owned()].as_slice())
        );
        for snapshot in addition.closure.as_ref().unwrap().plugins.values() {
            assert_eq!(snapshot.component_release, "2.9.0");
        }
        for manifest in first_party_plugins() {
            validate_against_registry(manifest, registry).unwrap();
        }
    }

    #[test]
    fn additive_registry_reader_rejects_undeclared_missing_reused_and_removed_identities() {
        for case in [
            "undeclared",
            "missing",
            "reuse",
            "duplicate",
            "remove",
            "empty",
            "baseline",
        ] {
            let mut registry = component_registry().clone();
            let active = registry
                .releases
                .iter_mut()
                .find(|release| release.version == "3.4.0")
                .unwrap();
            match case {
                "undeclared" => active.component_additions = None,
                "missing" => active.component_additions = Some(vec!["cowboy.missing".to_owned()]),
                "reuse" => active
                    .component_additions
                    .as_mut()
                    .unwrap()
                    .push("cowboy.state-store".to_owned()),
                "duplicate" => active
                    .component_additions
                    .as_mut()
                    .unwrap()
                    .push("cowboy.provider-authoring".to_owned()),
                "remove" => active.components.retain(|c| c.id != "cowboy.state-store"),
                "empty" => active.component_additions = Some(vec![]),
                _ => {
                    registry
                        .releases
                        .iter_mut()
                        .find(|release| release.version == "3.0.0")
                        .unwrap()
                        .component_additions = Some(vec!["cowboy.provider-authoring".to_owned()]);
                }
            }
            assert!(
                validate_against_registry(&first_party_plugins()[0], &registry).is_err(),
                "{case}"
            );
        }
    }

    #[test]
    fn retirement_registry_reader_requires_an_exact_removal_that_never_returns() {
        let retired = |registry: &mut ComponentRegistry| -> usize {
            registry
                .releases
                .iter()
                .position(|release| release.plugin_removals.is_some())
                .unwrap()
        };
        let mut registry = component_registry().clone();
        let index = retired(&mut registry);
        assert_eq!(
            registry.releases[index].plugin_removals.as_deref(),
            Some(["gemini".to_owned()].as_slice())
        );
        assert!(registry.releases[index - 1].plugins.contains_key("gemini"));
        assert!(!registry.releases[index].plugins.contains_key("gemini"));
        validate_against_registry(&first_party_plugins()[0], &registry).unwrap();
        for case in [
            "undeclared",
            "empty",
            "absent",
            "duplicate",
            "kept",
            "reintroduced",
        ] {
            let mut registry = component_registry().clone();
            let index = retired(&mut registry);
            match case {
                "undeclared" => registry.releases[index].plugin_removals = None,
                "empty" => registry.releases[index].plugin_removals = Some(vec![]),
                "absent" => registry.releases[index]
                    .plugin_removals
                    .as_mut()
                    .unwrap()
                    .push("missing".to_owned()),
                "duplicate" => registry.releases[index]
                    .plugin_removals
                    .as_mut()
                    .unwrap()
                    .push("gemini".to_owned()),
                "kept" => {
                    registry.releases[index]
                        .plugins
                        .insert("gemini".to_owned(), "3.1.46".to_owned());
                }
                _ => {
                    let mut later = registry.releases.last().unwrap().clone();
                    later.version = "99.0.0".to_owned();
                    later.plugin_removals = None;
                    later
                        .plugins
                        .insert("gemini".to_owned(), "99.0.0".to_owned());
                    later.plugin_additions = Some(vec!["gemini".to_owned()]);
                    registry.releases.push(later);
                    registry.active_release = "99.0.0".to_owned();
                }
            }
            let error = validate_against_registry(&first_party_plugins()[0], &registry)
                .expect_err(case)
                .to_string();
            if case == "reintroduced" {
                assert!(error.contains("reuses an identity"), "{error}");
            }
        }
    }

    #[test]
    fn archived_releases_rejoin_one_ordered_history() {
        let live: ComponentRegistry = serde_json::from_str(COMPONENT_REGISTRY_SOURCE).unwrap();
        let archive: ComponentRegistryArchive =
            serde_json::from_str(COMPONENT_REGISTRY_ARCHIVE_SOURCE).unwrap();
        let merged = component_registry();
        assert_eq!(
            merged.releases.len(),
            live.releases.len() + archive.releases.len()
        );
        assert_eq!(
            merged.releases.last().unwrap().version,
            merged.active_release
        );
        for release in live.releases.iter().chain(&archive.releases) {
            assert_eq!(
                merged
                    .releases
                    .iter()
                    .filter(|candidate| candidate.version == release.version)
                    .count(),
                1
            );
        }
    }

    #[test]
    #[should_panic(expected = "incorrect component predecessor")]
    fn component_predecessor_must_match_ordered_history() {
        let live = r#"{"schema_version":3,"active_release":"1.0.0","releases":[
            {"version":"1.0.0","previous":"0.1.0","components":[],"plugins":{}}
        ]}"#;
        let archive = r#"{"schema_version":3,"releases":[
            {"version":"0.2.0","components":[],"plugins":{}}
        ]}"#;
        merged_component_registry(live, archive);
    }

    #[test]
    fn additive_registry_reader_keeps_closed_decoding() {
        let source: serde_json::Value = serde_json::from_str(COMPONENT_REGISTRY_SOURCE).unwrap();
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!("cowboy.provider-authoring"),
            serde_json::json!([1]),
        ] {
            let mut input = source.clone();
            input["releases"]
                .as_array_mut()
                .unwrap()
                .last_mut()
                .unwrap()["component_additions"] = invalid;
            assert!(serde_json::from_value::<ComponentRegistry>(input).is_err());
        }
        let mut input = source;
        input["releases"]
            .as_array_mut()
            .unwrap()
            .last_mut()
            .unwrap()["arbitrary_authority"] = serde_json::json!(true);
        assert!(serde_json::from_value::<ComponentRegistry>(input).is_err());
    }

    #[test]
    fn component_closure_fences_changed_transitive_sdk_inputs() {
        let manifest = migration_manifest("zed");
        assert!(
            !manifest
                .components
                .iter()
                .any(|pin| pin.id == "cowboy.provider-sdk")
        );
        let mut registry = migration_registry();
        let active = registry.releases.last_mut().unwrap();
        active
            .components
            .iter_mut()
            .find(|component| component.id == "cowboy.provider-sdk")
            .unwrap()
            .digest = format!("sha256:{}", "0".repeat(64));
        assert!(
            validate_against_registry(&manifest, &registry)
                .unwrap_err()
                .to_string()
                .contains("changed component closure")
        );
    }

    #[test]
    fn component_closure_rejects_same_version_relabel_and_unknown_release() {
        let mut manifest = migration_manifest("codex");
        let registry = migration_registry();
        manifest.component_release = registry.active_release.clone();
        assert!(validate_against_registry(&manifest, &registry).is_err());
        manifest.version = "99.0.0".to_owned();
        validate_against_registry(&manifest, &registry).unwrap();
        manifest.component_release = "99.0.0".to_owned();
        assert!(validate_against_registry(&manifest, &registry).is_err());
    }

    #[test]
    fn component_closure_reader_rejects_cycles_missing_nodes_and_wrong_schema() {
        for case in ["cycle", "missing", "schema"] {
            let mut registry = migration_registry();
            let graph = &mut registry
                .releases
                .last_mut()
                .unwrap()
                .closure
                .as_mut()
                .unwrap()
                .component_dependencies;
            match case {
                "cycle" => {
                    graph.insert(
                        "cowboy.provider-sdk".to_owned(),
                        vec!["cowboy.plugin-sdk".to_owned()],
                    );
                }
                "missing" => {
                    graph.remove("cowboy.state-store");
                }
                _ => registry.schema_version = 2,
            }
            assert!(validate_against_registry(&migration_manifest("codex"), &registry).is_err());
        }
    }
}
