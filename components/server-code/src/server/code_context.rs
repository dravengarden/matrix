//! Workspaces, worktrees and code context resolution, and the Zed adapter
//! requests behind the code plane.

use super::*;
use std::io;
use std::process::{Command, Output};

mod diagnostics;
mod snapshot;
pub use diagnostics::{CodeDiagnostic, CodePoint};
pub use snapshot::{BufferSnapshot, SourceState};

#[derive(Deserialize)]
struct VascoVersion {
    #[serde(default)]
    features: Vec<String>,
}

#[derive(Deserialize)]
struct VascoDiagnostic {
    code: String,
    file: String,
    message: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum VascoDiagnosticOutput {
    List(Vec<VascoDiagnostic>),
    Object { diagnostics: Vec<VascoDiagnostic> },
}

impl VascoDiagnosticOutput {
    fn diagnostics(&self) -> &[VascoDiagnostic] {
        match self {
            Self::List(diagnostics) | Self::Object { diagnostics } => diagnostics,
        }
    }
}

#[derive(Deserialize)]
struct VascoSpecIndexResponse {
    index: VascoSpecIndex,
    #[serde(default)]
    diagnostics: Vec<VascoDiagnostic>,
}

#[derive(Deserialize)]
struct VascoSpecIndex {
    changes: Vec<VascoChangePackage>,
}

#[derive(Deserialize)]
struct VascoChangePackage {
    meta: VascoChangeMeta,
}

#[derive(Deserialize)]
struct VascoChangeMeta {
    id: String,
    title: String,
    kind: String,
}

fn diagnostic_summary(diagnostics: &[VascoDiagnostic]) -> Option<String> {
    // Vasco's structured diagnostics are already credential-redacted. Don't
    // include arbitrary CLI stderr or raw JSON (which can contain documents).
    let mut messages: Vec<_> = diagnostics
        .iter()
        .take(4)
        .map(|d| {
            format!("{} ({}): {}", d.code, d.file, d.message)
                .chars()
                .filter(|ch| !ch.is_control())
                .take(512)
                .collect::<String>()
        })
        .collect();
    if diagnostics.len() > messages.len() {
        messages.push(format!(
            "{} more diagnostics",
            diagnostics.len() - messages.len()
        ));
    }
    (!messages.is_empty()).then(|| messages.join("; "))
}

fn cli_output(executable: &FsPath, root: Option<&FsPath>, args: &[&str]) -> io::Result<Output> {
    let mut command = Command::new(executable);
    if let Some(root) = root {
        command.arg("--root").arg(root);
    }
    command.args(args).output()
}

fn cli_json<T: serde::de::DeserializeOwned>(
    executable: &FsPath,
    args: &[&str],
    output: io::Result<Output>,
) -> Result<T, String> {
    let label = format!("{} {}", executable.display(), args.join(" "));
    let output = output.map_err(|error| format!("{label}: {error}"))?;
    if !output.status.success() {
        let details = serde_json::from_slice::<VascoDiagnosticOutput>(&output.stdout)
            .ok()
            .and_then(|payload| diagnostic_summary(payload.diagnostics()))
            .unwrap_or_else(|| "check the workspace configuration and installed CLI".to_owned());
        return Err(format!("{label} failed ({}): {details}", output.status));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| {
        format!(
            "{label}: invalid JSON response (line {}, column {})",
            error.line(),
            error.column()
        )
    })
}

struct VascoCli {
    executable: PathBuf,
    version_diagnostic: Option<String>,
}

impl VascoCli {
    fn detect(primary: &FsPath, fallback: &FsPath) -> Self {
        let args = ["version", "--format=json"];
        let (executable, output) = match cli_output(primary, None, &args) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                (fallback, cli_output(fallback, None, &args))
            }
            result => (primary, result),
        };
        let version_diagnostic = match cli_json::<VascoVersion>(executable, &args, output) {
            // `vasco` resolves from PATH, so its revision follows the host configuration
            // rather than Matrix's flake pin. Accept the pre-unversioned `spec-v1` name
            // until every host runs current Vasco.
            Ok(version)
                if !version
                    .features
                    .iter()
                    .any(|feature| matches!(feature.as_str(), "spec" | "spec-v1")) =>
            {
                Some(format!(
                    "{} does not advertise the spec feature required for workspace discovery",
                    executable.display()
                ))
            }
            Ok(_) => None,
            Err(message) => Some(message),
        };
        Self {
            executable: executable.to_owned(),
            version_diagnostic,
        }
    }

    fn json<T: serde::de::DeserializeOwned>(
        &self,
        root: &FsPath,
        args: &[&str],
    ) -> Result<T, String> {
        cli_json(
            &self.executable,
            args,
            cli_output(&self.executable, Some(root), args),
        )
    }

    fn active_specs(&self, root: &FsPath, project: Option<&str>) -> WorkItemProjection {
        if let Some(diagnostic) = &self.version_diagnostic {
            return WorkItemProjection::failed(diagnostic.clone());
        }
        // The picker reads only registered stable checkouts, not session
        // worktrees. Leave projects that have not adopted specs/ alone.
        match root.join("specs").try_exists() {
            Ok(false) => return WorkItemProjection::default(),
            Err(error) => {
                return WorkItemProjection::failed(format!("cannot inspect specs/: {error}"));
            }
            Ok(true) => {}
        }
        let index: VascoSpecIndexResponse =
            match self.json(root, &["spec", "index", "--format=json"]) {
                Ok(index) => index,
                Err(message) => return WorkItemProjection::failed(message),
            };
        WorkItemProjection {
            items: index
                .index
                .changes
                .into_iter()
                .map(|change| WorkspaceWorkItem {
                    id: change.meta.id,
                    title: change.meta.title,
                    projects: project.into_iter().map(str::to_owned).collect(),
                    recipe: change.meta.kind,
                    blocked: false,
                })
                .collect(),
            diagnostic: diagnostic_summary(&index.diagnostics),
        }
    }
}

#[derive(Default)]
struct WorkItemProjection {
    items: Vec<WorkspaceWorkItem>,
    diagnostic: Option<String>,
}

impl WorkItemProjection {
    fn failed(message: String) -> Self {
        Self {
            items: Vec::new(),
            diagnostic: Some(message),
        }
    }
}

struct WorkspaceDiscovery {
    cli: VascoCli,
}

/// Project active Vasco spec changes (`specs/changes/*`) and their discovery
/// diagnostic onto each workspace, preserving the existing `active_work_items`
/// and `work_item_diagnostic` fields and the array shape of GET /api/workspaces.
#[derive(Serialize)]
struct WorkspaceProjection {
    #[serde(flatten)]
    workspace: Workspace,
    #[serde(skip_serializing_if = "Option::is_none")]
    work_item_diagnostic: Option<String>,
}

impl WorkspaceDiscovery {
    fn workspace(&self, root: &FsPath, project: Option<&str>) -> WorkspaceProjection {
        let specs = self.cli.active_specs(root, project);
        let path = root.display().to_string();
        WorkspaceProjection {
            workspace: Workspace {
                value: project.map_or_else(|| "columbus".to_owned(), |_| path.clone()),
                label: project.unwrap_or("columbus").to_owned(),
                help: path,
                project: project.map(str::to_owned),
                active_work_items: specs.items,
            },
            work_item_diagnostic: specs.diagnostic,
        }
    }
}

/// Compatibility helper for callers that only need the active Vasco spec
/// changes (`specs/changes/*`) at the Columbus root. The workspace endpoint
/// below additionally preserves per-workspace diagnostics.
pub fn projected_work_items(columbus: &std::path::Path) -> Vec<WorkspaceWorkItem> {
    let cli = VascoCli::detect(FsPath::new("vasco"), FsPath::new("harness-cli"));
    let specs = cli.active_specs(columbus, None);
    if let Some(diagnostic) = specs.diagnostic {
        tracing::warn!(%diagnostic, "workspace spec discovery");
    }
    specs.items
}

/// Resolve a registered project's current stable checkout through Columbus,
/// with a registry-backed fallback when the harness CLI is not on `PATH`.
/// Returns `None` for a registered project whose checkout has not been cloned.
pub fn project_worktree(columbus: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    crate::workspace::current_project_checkout(columbus, name)
}

/// `GET /api/workspaces` — the selectable session roots for the New Session
/// dialog: Columbus plus one entry per
/// columbus-managed project, read from `<workspace-root>/columbus/project-defs/*`
/// (the registry is the source of truth for which projects exist) and resolved
/// to each project's stable checkout, with its active Vasco spec changes
/// (`specs/changes/*`). The selected Machine prepares an isolated session
/// worktree before the worker starts. The frontend keeps a fallback for when
/// this is unreachable.
pub async fn api_workspaces(State(state): State<Arc<AppState>>) -> Response {
    let columbus = state.supervisor.workspace_root().join("columbus");
    match tokio::task::spawn_blocking(move || workspace_projections(&columbus)).await {
        Ok(out) => Json(out).into_response(),
        Err(error) => {
            tracing::warn!(%error, "workspace discovery task failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "workspace discovery failed",
            )
                .into_response()
        }
    }
}

fn workspace_projections(columbus: &FsPath) -> Vec<WorkspaceProjection> {
    let discovery = WorkspaceDiscovery {
        cli: VascoCli::detect(FsPath::new("vasco"), FsPath::new("harness-cli")),
    };
    let mut out = vec![discovery.workspace(columbus, None)];
    if let Ok(entries) = std::fs::read_dir(columbus.join("project-defs")) {
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "schema" && n != "cue.mod")
            .collect();
        names.sort();
        for name in names {
            if let Some(dir) = project_worktree(columbus, &name) {
                out.push(discovery.workspace(&dir, Some(&name)));
            }
        }
    }
    out
}

#[cfg(test)]
mod discovery_tests {
    use super::*;
    use std::io::Write as _;
    use std::process::Stdio;

    const SPEC_VERSION: &str = r#"{"features":["spec"]}"#;

    fn reply(path: &FsPath, json: &str, status: u8) {
        std::fs::write(path.with_extension("json"), json).unwrap();
        std::fs::write(path.with_extension("status"), status.to_string()).unwrap();
    }

    fn install_cli(path: &FsPath, version: &str) {
        // The separate writer avoids ETXTBSY from another concurrently
        // forked test inheriting an executable's write descriptor.
        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(
                br#"#!/bin/sh
if [ "$#" = 2 ] && [ "$1" = version ] && [ "$2" = --format=json ]; then
    response="$0-version"
elif [ "$#" = 5 ] && [ "$1" = --root ] && [ "$5" = --format=json ]; then
    case "$3/$4" in
        work-item/*)
            echo "unexpected legacy work-item invocation" >&2
            : > "$0.work-item-called"
            exit 99 ;;
        spec/index) response="$2/spec-index" ;;
        *) exit 64 ;;
    esac
else
    exit 64
fi
cat "$response.json" || exit 65
exit "$(cat "$response.status")"
"#,
            )
            .unwrap();
        assert!(writer.wait().unwrap().success());
        let version_reply = path.with_file_name(format!(
            "{}-version",
            path.file_name().unwrap().to_string_lossy()
        ));
        reply(&version_reply, version, 0);
    }

    struct Fixture {
        _root: tempfile::TempDir,
        columbus: PathBuf,
        vasco: PathBuf,
        harness: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let columbus = root.path().join("columbus");
            std::fs::create_dir(&columbus).unwrap();
            Self {
                vasco: root.path().join("vasco"),
                harness: root.path().join("harness-cli"),
                columbus,
                _root: root,
            }
        }

        fn project(&self, name: &str) -> PathBuf {
            let path = self.columbus.join("projects").join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        }

        fn discover(&self) -> WorkspaceDiscovery {
            WorkspaceDiscovery {
                cli: VascoCli::detect(&self.vasco, &self.harness),
            }
        }

        fn assert_no_work_item_calls(&self) {
            for cli in [&self.vasco, &self.harness] {
                assert!(
                    !cli.with_extension("work-item-called").exists(),
                    "{} invoked a legacy work-item command",
                    cli.display()
                );
            }
        }
    }

    fn active_spec(root: &FsPath, id: &str) {
        std::fs::create_dir_all(root.join("specs/changes")).unwrap();
        reply(
            &root.join("spec-index"),
            &serde_json::json!({
                "index": {
                    "config": {"version": 1},
                    "livingSpecs": [],
                    "changes": [{
                        "dir": format!("specs/changes/{id}-reader"),
                        "meta": {"id": id, "title": "Reader", "kind": "feature"},
                        "state": "Draft",
                        "text": "# Reader"
                    }]
                },
                "diagnostics": []
            })
            .to_string(),
            0,
        );
    }

    #[test]
    fn spec_feature_projects_active_specs() {
        for version in [
            SPEC_VERSION,
            r#"{"features":["dsl","spec","doc-graph"]}"#,
            // Host Vasco from before unversioned capability discovery.
            r#"{"api_version":3,"features":["dsl-v1","spec-v1"]}"#,
        ] {
            let fixture = Fixture::new();
            install_cli(&fixture.vasco, version);
            install_cli(&fixture.harness, "{}");
            active_spec(&fixture.columbus, "chg-ab12cd");
            let matrix = fixture.project("matrix");
            active_spec(&matrix, "chg-ef34gh");
            let other = fixture.project("other");
            let discovery = fixture.discover();
            let root = discovery.workspace(&fixture.columbus, None);
            assert_eq!(root.workspace.active_work_items.len(), 1);
            assert_eq!(root.workspace.active_work_items[0].id, "chg-ab12cd");
            assert!(root.workspace.active_work_items[0].projects.is_empty());
            assert!(root.work_item_diagnostic.is_none());
            let project = discovery.workspace(&matrix, Some("matrix"));
            // The serialized API keeps the existing workspace/work-item shape.
            let json = serde_json::to_value(project).unwrap();
            assert_eq!(json["project"], "matrix");
            assert_eq!(
                json["active_work_items"],
                serde_json::json!([{
                    "id": "chg-ef34gh", "title": "Reader", "projects": ["matrix"],
                    "recipe": "feature", "blocked": false
                }])
            );
            assert!(json.get("work_item_diagnostic").is_none());
            let other = discovery.workspace(&other, Some("other"));
            assert!(other.workspace.active_work_items.is_empty());
            assert!(other.work_item_diagnostic.is_none());
            fixture.assert_no_work_item_calls();
        }
    }

    #[test]
    fn harness_fallback_requires_the_advertised_spec_feature() {
        for missing_feature in [r#"{"features":["dsl"]}"#, "{}"] {
            let fixture = Fixture::new();
            install_cli(&fixture.harness, missing_feature);
            let matrix = fixture.project("matrix");
            active_spec(&matrix, "chg-ef34gh");
            let workspace = fixture.discover().workspace(&matrix, Some("matrix"));
            assert!(workspace.workspace.active_work_items.is_empty());
            assert!(
                workspace.work_item_diagnostic.unwrap().contains(
                    "does not advertise the spec feature required for workspace discovery"
                )
            );
            // A compatible executable under the old name is also accepted.
            reply(
                &fixture.harness.with_file_name("harness-cli-version"),
                SPEC_VERSION,
                0,
            );
            let workspace = fixture.discover().workspace(&matrix, Some("matrix"));
            assert_eq!(workspace.workspace.active_work_items.len(), 1);
            assert_eq!(workspace.workspace.active_work_items[0].id, "chg-ef34gh");
            assert!(workspace.work_item_diagnostic.is_none());
            fixture.assert_no_work_item_calls();
        }
    }

    #[test]
    fn spec_config_failure_and_malformed_index_are_diagnosed_per_workspace() {
        let fixture = Fixture::new();
        install_cli(&fixture.vasco, SPEC_VERSION);
        active_spec(&fixture.columbus, "chg-ab12cd");
        let matrix = fixture.project("matrix");
        std::fs::create_dir(matrix.join("specs")).unwrap();
        reply(
            &matrix.join("spec-index"),
            r#"{"index":{"changes":[]},"diagnostics":[
                {"code":"UNKNOWN_KEY","file":"specs/vasco-spec.ts","message":"Unknown config key"}
            ]}"#,
            1,
        );
        let discovery = fixture.discover();
        let workspace = discovery.workspace(&matrix, Some("matrix"));
        assert!(workspace.workspace.active_work_items.is_empty());
        let json = serde_json::to_value(workspace).unwrap();
        let diagnostic = json["work_item_diagnostic"].as_str().unwrap();
        assert!(diagnostic.contains("spec index --format=json failed"));
        assert!(diagnostic.contains("UNKNOWN_KEY (specs/vasco-spec.ts)"));
        // Malformed successful JSON is diagnosed too, rather than an empty list.
        reply(&matrix.join("spec-index"), "not JSON", 0);
        let workspace = discovery.workspace(&matrix, Some("matrix"));
        assert!(workspace.workspace.active_work_items.is_empty());
        assert!(
            workspace
                .work_item_diagnostic
                .unwrap()
                .contains("invalid JSON response")
        );
        let root = discovery.workspace(&fixture.columbus, None);
        assert_eq!(root.workspace.active_work_items.len(), 1);
        assert_eq!(root.workspace.active_work_items[0].id, "chg-ab12cd");
        assert!(root.work_item_diagnostic.is_none());
        fixture.assert_no_work_item_calls();
    }

    #[test]
    fn spec_index_warnings_do_not_hide_active_specs() {
        let fixture = Fixture::new();
        install_cli(&fixture.vasco, SPEC_VERSION);
        let matrix = fixture.project("matrix");
        std::fs::create_dir(matrix.join("specs")).unwrap();
        reply(
            &matrix.join("spec-index"),
            r#"{"index":{"changes":[{"meta":{"id":"chg-ef34gh","title":"Reader","kind":"feature"}}]},
                "diagnostics":[{"code":"SPEC_WARNING","file":"specs/ui.md","message":"Advisory warning"}]}"#,
            0,
        );
        let workspace = fixture.discover().workspace(&matrix, Some("matrix"));
        assert_eq!(workspace.workspace.active_work_items.len(), 1);
        assert_eq!(workspace.workspace.active_work_items[0].id, "chg-ef34gh");
        assert_eq!(
            workspace.work_item_diagnostic.as_deref(),
            Some("SPEC_WARNING (specs/ui.md): Advisory warning")
        );
        fixture.assert_no_work_item_calls();
    }

    #[test]
    fn missing_or_invalid_cli_version_is_diagnosed() {
        let fixture = Fixture::new();
        let matrix = fixture.project("matrix");
        active_spec(&matrix, "chg-ef34gh");
        let workspace = fixture.discover().workspace(&matrix, Some("matrix"));
        assert!(workspace.workspace.active_work_items.is_empty());
        assert!(workspace.work_item_diagnostic.is_some());
        install_cli(&fixture.vasco, "not JSON");
        let workspace = fixture.discover().workspace(&matrix, Some("matrix"));
        assert!(workspace.workspace.active_work_items.is_empty());
        assert!(
            workspace
                .work_item_diagnostic
                .unwrap()
                .contains("version --format=json: invalid JSON")
        );
        fixture.assert_no_work_item_calls();
    }

    #[test]
    fn incompatible_features_are_diagnosed_across_workspaces() {
        for version in [r#"{"features":["spec-v2"]}"#, r#"{"features":["specify"]}"#] {
            let fixture = Fixture::new();
            install_cli(&fixture.vasco, version);
            let matrix = fixture.project("matrix");
            active_spec(&matrix, "chg-ef34gh");
            let discovery = fixture.discover();
            let workspace = discovery.workspace(&matrix, Some("matrix"));
            assert!(workspace.workspace.active_work_items.is_empty());
            let diagnostic = format!(
                "{} does not advertise the spec feature required for workspace discovery",
                fixture.vasco.display()
            );
            assert_eq!(
                workspace.work_item_diagnostic.as_deref(),
                Some(diagnostic.as_str())
            );
            // The failed CLI version probe is shared by every workspace.
            let root = discovery.workspace(&fixture.columbus, None);
            assert!(root.workspace.active_work_items.is_empty());
            assert_eq!(root.work_item_diagnostic, workspace.work_item_diagnostic);
            fixture.assert_no_work_item_calls();
        }
    }
}

/// Whether this Machine's Code reads may execute on the Controller's own
/// filesystem. Both halves are required and neither is sufficient: a Machine
/// must ask by declaring local mode, and an operator must have permitted it.
/// Naming a Machine does not make a remote one local, and declaring local mode
/// does not make an unpermitted Machine readable here.
pub fn colocated_execution_permitted(
    declared_local: bool,
    machine_id: &str,
    permitted: &std::collections::BTreeSet<String>,
) -> bool {
    declared_local && permitted.contains(machine_id)
}

/// Machine-owned root identities travel with the workspace list they describe.
/// A component-only refresh preserves both; a workspace observation replaces
/// both, so an old identity can never outlive the roots it was minted for.
pub fn apply_workspace_inventory(
    current: &mut Vec<crate::machine_protocol::MachineWorkspace>,
    current_identities: &mut Vec<crate::machine_protocol::WorkspaceRootIdentity>,
    current_revision: &mut Option<String>,
    workspaces: Option<Vec<crate::machine_protocol::MachineWorkspace>>,
    identities: Option<Vec<crate::machine_protocol::WorkspaceRootIdentity>>,
    revision: Option<String>,
) {
    if let Some(workspaces) = workspaces {
        *current = workspaces;
        *current_identities = identities.unwrap_or_default();
        *current_revision = revision;
    }
}

pub fn default_machine_id() -> String {
    "local".to_owned()
}

pub fn web_session_is_missing_machine(machine_id: &str, origin: &SessionOrigin) -> bool {
    machine_id == "local" && matches!(origin, SessionOrigin::Web)
}

pub async fn api_reconcile_project_sessions(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReconcileProjectSessionsRequest>,
) -> Response {
    let project = req.project.trim();
    if project.is_empty() {
        return (StatusCode::BAD_REQUEST, "project cannot be empty").into_response();
    }
    match state
        .supervisor
        .reconcile_project_sessions(project, req.dry_run)
    {
        Ok(session_ids) => {
            let native_thread_ids = state
                .hub
                .session_list()
                .into_iter()
                .filter(|meta| session_ids.contains(&meta.id))
                .filter_map(|meta| meta.agent_session_id.map(|thread| (meta.id, thread)))
                .collect();
            Json(ReconcileProjectSessionsResponse {
                session_ids,
                native_thread_ids,
            })
            .into_response()
        }
        Err(message) => (StatusCode::CONFLICT, message).into_response(),
    }
}

pub fn resolve_machine_workspace<'a>(
    workspaces: &'a [crate::machine_protocol::MachineWorkspace],
    requested_id: Option<&str>,
) -> Result<&'a crate::machine_protocol::MachineWorkspace, String> {
    let requested_id = requested_id
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "remote session requires a trusted workspace id".to_owned())?;
    workspaces
        .iter()
        .find(|workspace| workspace.id == requested_id)
        .ok_or_else(|| {
            let ids: Vec<&str> = workspaces.iter().take(8).map(|w| w.id.as_str()).collect();
            if ids.is_empty() {
                format!(
                    "unknown trusted workspace {requested_id:?}; no trusted workspaces are registered on this machine (see projects.workspaces)"
                )
            } else {
                let more = if workspaces.len() > ids.len() {
                    ", …"
                } else {
                    ""
                };
                format!(
                    "unknown trusted workspace {requested_id:?}; pass a workspace id (not a path) such as {}{more} (see projects.workspaces)",
                    ids.join(", ")
                )
            }
        })
}

pub fn default_file_limit() -> usize {
    20
}

pub fn default_file_tree_limit() -> usize {
    200
}

pub fn file_tree_revision(path: &str, entries: &[FileTreeEntry], truncated: bool) -> String {
    let mut digest = Sha256::new();
    digest.update(path.as_bytes());
    digest.update([u8::from(truncated)]);
    for entry in entries {
        digest.update(entry.name.as_bytes());
        digest.update([0]);
        digest.update(entry.path.as_bytes());
        digest.update([0]);
        digest.update(entry.kind.as_bytes());
        digest.update([0]);
        digest.update([u8::from(entry.ignored)]);
    }
    format!("{:x}", digest.finalize())
}

pub fn file_tree_http_response(headers: &HeaderMap, revision: &str, bytes: Vec<u8>) -> Response {
    const TREE_CACHE_CONTROL: &str = "private, max-age=15, stale-while-revalidate=120";
    let etag = format!("\"{revision}\"");
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains(etag.as_str()))
    {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, etag.as_str()),
                (header::CACHE_CONTROL, TREE_CACHE_CONTROL),
            ],
        )
            .into_response();
    }
    let mut response = Response::new(Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static(TREE_CACHE_CONTROL),
    );
    if let Ok(value) = etag.parse() {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

/// Which document version a language server's diagnostics were computed
/// against, relative to the text they are reported on. Never project-wide.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisState {
    DocumentCurrent,
    Stale,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAnalysis {
    pub server_id: u64,
    pub name: String,
    pub state: AnalysisState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ZedAdapterResponse {
    AgentBufferRefreshed {
        api_version: u8,
        #[serde(rename = "leaseId")]
        lease_id: String,
    },
    AgentBufferBudget {
        api_version: u8,
        state: String,
    },
    Worktree {
        api_version: u8,
        state: String,
    },
    Buffer {
        api_version: u8,
        path: String,
        leases: usize,
    },
    BufferLanguage {
        api_version: u8,
        path: String,
        version: Vec<CodeBufferVersion>,
        #[serde(default, rename = "bufferSnapshot")]
        buffer_snapshot: Option<Box<snapshot::BufferSnapshot>>,
        #[serde(default, rename = "sourceState")]
        source_state: SourceState,
        diagnostics: Vec<CodeDiagnostic>,
        inlay_hints: Vec<CodeInlayHint>,
        semantic_tokens: Vec<u32>,
        /// Per-server analysis evidence; absent from engines without it.
        #[serde(default)]
        analysis: Option<Vec<ServerAnalysis>>,
        /// Outcome of a requested agent-owned reload; absent otherwise.
        #[serde(default)]
        refresh: Option<String>,
    },
    BufferHover {
        api_version: u8,
        path: String,
        contents: Vec<CodeHoverBlock>,
    },
    BufferNavigation {
        api_version: u8,
        path: String,
        locations: Vec<CodeLocation>,
    },
    BufferSymbols {
        api_version: u8,
        path: String,
        symbols: Vec<CodeDocumentSymbol>,
    },
    Error {
        message: String,
    },
    #[serde(other)]
    Other,
}

#[cfg(test)]
pub async fn zed_adapter_request(
    socket: &FsPath,
    request: serde_json::Value,
) -> anyhow::Result<ZedAdapterResponse> {
    zed_session::local_request(socket, request).await
}

pub fn validate_zed_adapter_response(
    response: ZedAdapterResponse,
) -> anyhow::Result<ZedAdapterResponse> {
    match response {
        response @ ZedAdapterResponse::AgentBufferRefreshed { api_version: 1, .. } => Ok(response),
        response @ (ZedAdapterResponse::Worktree { api_version: 1, .. }
        | ZedAdapterResponse::Buffer { api_version: 1, .. }
        | ZedAdapterResponse::BufferLanguage { api_version: 1, .. }
        | ZedAdapterResponse::BufferHover { api_version: 1, .. }
        | ZedAdapterResponse::BufferNavigation { api_version: 1, .. }
        | ZedAdapterResponse::BufferSymbols { api_version: 1, .. }) => Ok(response),
        ZedAdapterResponse::AgentBufferBudget {
            api_version: 1,
            state,
        } if matches!(state.as_str(), "saturated" | "unavailable") => {
            Ok(ZedAdapterResponse::AgentBufferBudget {
                api_version: 1,
                state,
            })
        }
        ZedAdapterResponse::AgentBufferBudget { .. } => {
            anyhow::bail!("invalid Code resource admission receipt")
        }
        ZedAdapterResponse::AgentBufferRefreshed { api_version, .. }
        | ZedAdapterResponse::Worktree { api_version, .. }
        | ZedAdapterResponse::Buffer { api_version, .. }
        | ZedAdapterResponse::BufferLanguage { api_version, .. }
        | ZedAdapterResponse::BufferHover { api_version, .. }
        | ZedAdapterResponse::BufferNavigation { api_version, .. }
        | ZedAdapterResponse::BufferSymbols { api_version, .. } => {
            anyhow::bail!("unsupported Zed adapter API version {api_version}")
        }
        ZedAdapterResponse::Error { message } => anyhow::bail!("{message}"),
        ZedAdapterResponse::Other => anyhow::bail!("unexpected Zed adapter response"),
    }
}

pub async fn zed_request_in_scope(
    hub: &Hub,
    control: &MachineControl,
    local_socket: Option<&FsPath>,
    scope: &crate::core::SessionCodeScope,
    request: serde_json::Value,
) -> anyhow::Result<ZedAdapterResponse> {
    zed_session::Operation::connect(hub, control, local_socket, scope)
        .await?
        .request(request)
        .await
}

pub async fn remote_code_request(
    state: &AppState,
    scope: &CodeReadScope,
    operation: CodeOperation,
) -> anyhow::Result<Option<crate::code_adapter::CodeAdapterResponse>> {
    let value = match scope {
        CodeReadScope::Workspace(workspace) => {
            if state
                .machine_control
                .workspace_scope_is_colocated(workspace)
                .map_err(anyhow::Error::msg)?
            {
                return Ok(None);
            }
            Some(
                state
                    .machine_control
                    .code_request_in_workspace(workspace, operation)
                    .await
                    .map_err(anyhow::Error::msg)?,
            )
        }
        CodeReadScope::Session(session) => {
            anyhow::ensure!(
                code_reads::session::current(&state.hub, &state.machine_control, session),
                "code context changed"
            );
            state
                .machine_control
                .code_request_in_session(session, operation)
                .await
                .map_err(anyhow::Error::msg)?
        }
    };
    value
        .map(serde_json::from_value)
        .transpose()
        .map_err(Into::into)
}

pub async fn ensure_zed_worktree_for_session(
    state: &AppState,
    context: &ResolvedCodeContext,
) -> anyhow::Result<bool> {
    let CodeReadScope::Session(scope) = &context.scope else {
        anyhow::bail!("language request requires a Session scope");
    };
    code_reads::session::worktree_ready(
        &state.hub,
        &state.machine_control,
        state.zed_adapter_socket.as_deref(),
        scope,
    )
    .await
}

#[cfg(test)]
pub async fn ensure_zed_worktree(socket: &FsPath, cwd: &str) -> anyhow::Result<bool> {
    match zed_adapter_request(
        socket,
        serde_json::json!({
            "type": "ensureWorktree",
            "path": cwd,
            "trusted": true,
        }),
    )
    .await?
    {
        ZedAdapterResponse::Worktree { state, .. } => Ok(state == "ready"),
        _ => anyhow::bail!("unexpected Zed adapter response"),
    }
}

pub fn default_code_context() -> usize {
    6
}

/// Rank files under a session's working directory for the `@` reference picker.
///
/// The cwd comes from the session itself (never from the client) so a browser
/// can't walk arbitrary paths. The walk + fuzzy match is blocking, so it runs
/// on a blocking thread; a missing session is `404`, an empty tree is `200`
/// with `[]`.
pub async fn api_search_files(
    State(state): State<Arc<AppState>>,
    authority: code_reads::Authority,
    Path(session_id): Path<String>,
    Query(query): Query<FileSearchQuery>,
) -> Response {
    let context_id = session_id.clone();
    code_reads::scoped(authority, &context_id, |context| async move {
        let cwd = context.cwd;
        let limit = query.limit.clamp(1, 100);
        let files = match remote_code_request(
            &state,
            &context.scope,
            CodeOperation::Search {
                query: query.q.clone(),
                limit,
            },
        )
        .await
        {
            Ok(Some(crate::code_adapter::CodeAdapterResponse::Search(files))) => files,
            Ok(Some(_)) | Err(_) => {
                return (StatusCode::BAD_GATEWAY, "remote code search unavailable").into_response();
            }
            Ok(None) => tokio::task::spawn_blocking(move || {
                crate::files::search(std::path::Path::new(&cwd), &query.q, limit)
            })
            .await
            .unwrap_or_default(),
        };
        Json(FileSearchResponse { files }).into_response()
    })
    .await
}

pub fn parse_workspace_code_context(value: &str) -> Option<(&str, &str)> {
    let value = value.strip_prefix(WORKSPACE_CODE_CONTEXT_PREFIX)?;
    let (machine_id, workspace_id) = value.split_once("::")?;
    (!machine_id.is_empty() && !workspace_id.is_empty() && !workspace_id.contains("::"))
        .then_some((machine_id, workspace_id))
}

/// `worktree::<machine>::<workspace>::<hex path>`, so a path is one URL segment.
pub fn parse_worktree_code_context(value: &str) -> Option<(&str, &str, String)> {
    let mut parts = value.strip_prefix("worktree::")?.split("::");
    let (machine_id, workspace_id, encoded) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || machine_id.is_empty()
        || workspace_id.is_empty()
        || encoded.len() > 8192
    {
        return None;
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(encoded.get(index..index + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    let path = String::from_utf8(bytes).ok()?;
    (path.starts_with('/') && !path.contains('\0')).then_some((machine_id, workspace_id, path))
}

/// A session's worktree is read as that session, under its owner's visibility;
/// the workspace policy must not become a second way in.
pub fn worktree_belongs_to_a_session(state: &AppState, path: &str) -> bool {
    state.hub.session_list().iter().any(|session| {
        session.cwd == path
            || state
                .hub
                .session_code_scope(&session.id)
                .is_some_and(|scope| scope.cwd() == path)
    })
}

pub async fn resolve_code_context(state: &AppState, id: &str) -> Option<ResolvedCodeContext> {
    if let Some((machine_id, workspace_id, path)) = parse_worktree_code_context(id) {
        if worktree_belongs_to_a_session(state, &path) {
            return None;
        }
        let store = state.store.as_ref()?;
        let scope = code_reads::workspace::resolve_worktree(
            store,
            &state.machine_control,
            &state.service_id,
            machine_id,
            workspace_id,
            &path,
        )
        .await?;
        return Some(ResolvedCodeContext {
            cwd: scope.cwd().into(),
            scope,
        });
    }
    if let Some((machine_id, workspace_id)) = parse_workspace_code_context(id) {
        let store = state.store.as_ref()?;
        let scope = code_reads::workspace::resolve(
            store,
            &state.machine_control,
            &state.service_id,
            machine_id,
            workspace_id,
        )
        .await?;
        return Some(ResolvedCodeContext {
            cwd: scope.cwd().into(),
            scope,
        });
    }
    let scope =
        code_reads::session::resolve(&state.hub, &state.machine_control, &state.service_id, id)?;
    Some(ResolvedCodeContext {
        cwd: scope.cwd().to_owned(),
        scope,
    })
}

/// Fetch the compared branch into Review's own refs. This is a mutation, so it
/// sits under the session's write authorization, not the read-only Code guard.
pub async fn api_review_fetch(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    Json(request): Json<CodeFetchRequest>,
) -> Response {
    let Some(context) = resolve_code_context(&state, &session_id).await else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if !matches!(context.scope, CodeReadScope::Session(_)) {
        return (
            StatusCode::CONFLICT,
            "only a session worktree can be fetched",
        )
            .into_response();
    }
    match remote_code_request(&state, &context.scope, CodeOperation::Manifest).await {
        Ok(None) => {}
        Ok(Some(_)) => {
            return (
                StatusCode::CONFLICT,
                "this Machine cannot fetch from Review yet",
            )
                .into_response();
        }
        Err(_) => {
            return (
                StatusCode::BAD_GATEWAY,
                "the session's Machine is unavailable",
            )
                .into_response();
        }
    }
    let cwd = context.cwd.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::code_review::LocalCodeProvider::new(FsPath::new(&cwd))
            .fetch_comparison(&request.comparison)
    })
    .await;
    match result {
        Ok(Ok(fetched)) => {
            state.diff_snapshots.forget(&context.scope).await;
            Json(fetched).into_response()
        }
        Ok(Err(error)) => (StatusCode::CONFLICT, error).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "fetch failed").into_response(),
    }
}

/// Resolve a browser buffer path on the host that owns the session.
///
/// Local sessions can be canonicalized here, including Columbus aggregate
/// projections. A remote Machine path does not exist on the Controller, so the
/// Controller only applies the portable relative-path boundary and leaves the
/// authoritative canonical/trusted-root check to that Machine's Zed adapter.
pub use cowboy_server_code_buffers::server::zed_language_target;
