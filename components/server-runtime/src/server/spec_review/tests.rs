use super::*;
use crate::core::{Hub, SessionOrigin, SessionRegistration};
use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, header},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path as FsPath, PathBuf},
    process::Command,
};
use tower::ServiceExt as _;

mod remote;

const ID: &str = "chg-a1b2c3";
const DIR: &str = "specs/changes/chg-a1b2c3-example";
const MD: &str = "specs/changes/chg-a1b2c3-example/spec.md";
const TS: &str = "specs/changes/chg-a1b2c3-example/spec.ts";

struct Fixture {
    temp: tempfile::TempDir,
    workspace: PathBuf,
    state: Arc<CodeState>,
    service: Arc<Service>,
}

impl Fixture {
    fn new(vasco: vasco::Vasco) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        let hub = Hub::new();
        let supervisor = Arc::new(crate::supervisor::Supervisor::new(
            hub.clone(),
            temp.path().to_path_buf(),
            0,
            crate::runtime_router::RuntimeRouter::new(),
        ));
        let state = Arc::new(CodeState {
            service_id: "service-test".into(),
            hub,
            store: None,
            supervisor,
            machine_control: Arc::new(crate::machine_control::MachineControl::default()),
            code_cache: crate::code_cache::CodeCache::open(temp.path().join("cache"), 1024)
                .unwrap(),
            diff_snapshots: Default::default(),
            file_cursors: Default::default(),
            zed_adapter_socket: None,
            colocated_machines: Default::default(),
            code_navigation_admission: false,
            product_auth_enabled: false,
            device_access: Arc::default(),
            product_authentication: Arc::new(
                crate::auth_plugins::ProductAuthentication::test_default(None),
            ),
        });
        Self {
            temp,
            workspace,
            state,
            service: Arc::new(Service {
                pins: Default::default(),
                vasco,
            }),
        }
    }

    fn without_vasco() -> Self {
        Self::new(vasco::Vasco::new(None))
    }

    fn register(&self, machine: &str, cwd: &str) {
        self.state.hub.create_session(SessionRegistration {
            id: "session".into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: Default::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: machine.into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: cwd.into(),
            title: "spec fixture".into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
    }

    fn local(&self) {
        self.register("local", self.workspace.to_str().unwrap());
    }

    fn init_git(&self) {
        self.git(&["init", "-q", "-b", "main", "--object-format=sha1"]);
        self.git(&["config", "user.email", "spec-test@example.invalid"]);
        self.git(&["config", "user.name", "Spec Test"]);
        self.git(&["config", "core.autocrlf", "false"]);
        self.write("baseline.txt", "base\n");
        self.commit("Base");
    }

    fn git(&self, args: &[&str]) -> String {
        git(&self.workspace, args)
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.workspace.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn change(&self, id: &str, slug: &str, text: &str) {
        let dir = format!("specs/changes/{id}-{slug}");
        self.write(&format!("{dir}/spec.md"), text);
        self.write(&format!("{dir}/spec.ts"), metadata(id, "other", None));
    }

    fn unauthed_router(&self) -> Router {
        service_routes(
            Arc::clone(&self.service),
            Arc::new(PluginCatalog::open(self.temp.path(), None).unwrap()),
        )
        .with_state(Arc::clone(&self.state))
    }

    fn router(&self) -> Router {
        self.unauthed_router()
            .layer(Extension(super::super::AuthenticatedProductRequest {
                principal: crate::product_auth::local_product_principal(),
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            }))
    }

    async fn get(&self, suffix: &str) -> (StatusCode, Value) {
        json_response(self.router().oneshot(request(suffix)).await.unwrap()).await
    }

    async fn pin(&self, id: Option<&str>) -> (StatusCode, Value) {
        json_response(self.router().oneshot(pin_request(id)).await.unwrap()).await
    }
}

fn metadata(id: &str, kind: &str, approval: Option<(&str, &str)>) -> String {
    // Static contract text; no repository code is executed by the evaluator.
    let mut meta = json!({
        "version": 1, "id": id, "title": format!("Review {id}"), "kind": kind,
        "areas": [], "targets": [], "created": "2026-12-09T00:00:00Z"
    });
    if let Some((digest, blob)) = approval {
        meta["approved"] = json!({
            "digest": digest, "blob": blob, "at": "2026-12-09T01:00:00Z", "by": "reviewer"
        });
    }
    format!(
        "import {{ defineSpecChange }} from \"vasco/dsl\";\nexport default defineSpecChange({meta});\n"
    )
}

fn git(root: &FsPath, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn request(suffix: &str) -> Request<Body> {
    Request::builder()
        .uri(format!("/api/sessions/session/specs{suffix}"))
        .body(Body::empty())
        .unwrap()
}

fn pin_request(id: Option<&str>) -> Request<Body> {
    Request::builder()
        .method(Method::PUT)
        .uri("/api/sessions/session/specs/pin")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"active_spec_id": id}).to_string()))
        .unwrap()
}

async fn json_response(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "non-JSON response {status}: {error}: {}",
                String::from_utf8_lossy(&bytes)
            )
        }),
    )
}

fn file_query(path: &str) -> String {
    format!("/file?path={path}")
}

#[test]
fn bundle_hash_is_path_content_and_head_bound() {
    use model::Bundle;
    use vasco::bundle_hash;
    let mut first = Bundle::default();
    first.files.insert(MD.into(), "abc\n".into());
    first.files.insert(TS.into(), "metadata\n".into());
    let mut second = Bundle::default();
    second.files.insert(TS.into(), "metadata\n".into());
    second.files.insert(MD.into(), "abc\n".into());
    let hash = |bundle: &Bundle, head| bundle_hash(head, &serde_json::to_vec(bundle).unwrap());
    let original = hash(&first, Some("a"));
    assert_eq!(original, hash(&second, Some("a")));
    assert_ne!(original, hash(&second, Some("b")));
    second.files.insert(MD.into(), "abd\n".into());
    assert_ne!(original, hash(&second, Some("a")));
    second.files.insert(MD.into(), "abc\n".into());
    second.files.insert(TS.into(), "metadatz\n".into());
    assert_ne!(original, hash(&second, Some("a")));
    second.files.insert(TS.into(), "metadata\n".into());
    second.touched_paths.push(MD.into());
    assert_ne!(original, hash(&second, Some("a")));
}

/// The hermetic checks.cowboy-tests graph ships Bun but not the Vasco package.
/// This tiny trusted fixture verifies the process isolation and caching
/// contract independently of the real Vasco integration tests below.
fn fixture_runtime(root: &FsPath) -> vasco::Runtime {
    let package = root.join("immutable-package");
    fs::create_dir(&package).unwrap();
    fs::write(package.join(".env"), "SPEC_FIXTURE_DOTENV=must-not-load\n").unwrap();
    let script = package.join("vasco.js");
    fs::write(&script, r#"
if (process.cwd() !== import.meta.dir || process.env.SPEC_FIXTURE_DOTENV !== undefined ||
    process.env.HOME !== undefined || process.env.PATH !== undefined) {
  throw new Error("non-isolated evaluator launch");
}
if (process.argv[2] === "version") {
  console.log(JSON.stringify({version:"fixture",features:["spec"]}));
} else {
  if (process.argv.slice(2).join(" ") !== "spec eval-bundle --stdin") throw new Error("unexpected arguments");
  JSON.parse(await Bun.stdin.text());
  console.log(JSON.stringify({index:{config:{},livingSpecs:[],changes:[]},status:[],diagnostics:[]}));
}
"#).unwrap();
    let bun = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("bun"))
        .find(|binary| binary.is_file())
        .expect("pinned Bun must be available");
    vasco::Runtime::script_from(bun, script).unwrap()
}

#[tokio::test]
async fn evaluated_bundles_cache_by_session_bytes_and_head_with_isolated_process() {
    let temp = tempfile::tempdir().unwrap();
    let vasco = vasco::Vasco::new(Some(fixture_runtime(temp.path())));
    let mut bundle = model::Bundle::default();
    bundle.files.insert(MD.into(), "first\n".into());
    bundle.files.insert(TS.into(), "metadata".into());
    assert_eq!(vasco.version().await.unwrap(), "fixture");
    let first = vasco.evaluate("one", Some("head"), &bundle).await.unwrap();
    let reused = vasco.evaluate("one", Some("head"), &bundle).await.unwrap();
    assert!(Arc::ptr_eq(&first, &reused));
    let other_session = vasco.evaluate("two", Some("head"), &bundle).await.unwrap();
    assert!(!Arc::ptr_eq(&first, &other_session));
    let other_head = vasco
        .evaluate("one", Some("new-head"), &bundle)
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&first, &other_head));
    bundle.files.insert(MD.into(), "other\n".into());
    let other_content = vasco.evaluate("one", Some("head"), &bundle).await.unwrap();
    assert!(!Arc::ptr_eq(&first, &other_content));
    bundle.files.insert(TS.into(), "different".into());
    let other_metadata = vasco.evaluate("one", Some("head"), &bundle).await.unwrap();
    assert!(!Arc::ptr_eq(&other_content, &other_metadata));
}

#[tokio::test]
async fn unavailable_specs_and_evaluator_are_diagnostic_not_route_failures() {
    let fixture = Fixture::without_vasco();
    fixture.local();
    fixture.init_git();
    let (status, missing) = fixture.get("").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(missing["available"], false);
    assert!(
        missing["diagnostic"]
            .as_str()
            .unwrap()
            .contains("No specs/")
    );
    assert_eq!(missing["active_changes"], json!([]));
    fixture.change(ID, "example", "# Draft\n");
    let (status, unavailable) = fixture.get("").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unavailable["available"], false);
    assert!(
        unavailable["diagnostic"]
            .as_str()
            .unwrap()
            .contains("Vasco")
    );
    let (status, file) = fixture.get(&file_query(MD)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(file["text"], "# Draft\n");
    assert_eq!(file["truncated"], false);
    assert_eq!(file["digest"], Value::Null);
    assert_eq!(file["blob_oid"], fixture.git(&["hash-object", MD]));
}

#[tokio::test]
async fn truncated_file_and_blob_are_never_approvable() {
    let fixture = Fixture::without_vasco();
    fixture.local();
    fixture.init_git();
    fixture.write(MD, "a".repeat(read::MAX_FILE_BYTES + 1));
    fixture.write(TS, metadata(ID, "other", None));
    let oid = fixture.git(&["hash-object", "-w", MD]);
    let (status, file) = fixture.get(&file_query(MD)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(file["truncated"], true);
    assert!(file["text"].as_str().unwrap().len() <= cowboy::code_review::FILE_PAGE_BYTES);
    for field in [
        "digest",
        "spec_meta",
        "approved_blob",
        "blob_oid",
        "derived_state",
    ] {
        assert_eq!(file[field], Value::Null, "{field}");
    }
    let (status, blob) = fixture.get(&format!("/blob/{oid}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(blob, json!({"oid": oid, "text": "", "truncated": true}));
}

#[tokio::test]
async fn pinned_closed_snapshot_is_the_exact_first_parent_not_current_worktree() {
    let fixture = Fixture::without_vasco();
    fixture.local();
    fixture.init_git();
    let markdown = "# Checkpoint\r\n\r\nExact text without final newline";
    let meta = metadata(ID, "other", None);
    fixture.write(MD, markdown);
    fixture.write(TS, &meta);
    fixture.commit("Checkpoint");
    assert_eq!(fixture.pin(Some(ID)).await.0, StatusCode::OK);
    fixture.git(&["rm", "-rq", DIR]);
    fixture.commit("Close change\n\nVasco-Closed: chg-a1b2c3");
    let closing = fixture.git(&["rev-parse", "HEAD"]);
    // No specs/ remains at all; the pin must still route into history.
    assert!(!fixture.workspace.join(DIR).exists());
    let (status, response) = fixture.get("").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(response["available"], true);
    assert_eq!(response["active_spec_id"], ID);
    assert_eq!(response["pinned_spec_id"], ID);
    assert_eq!(
        response["closed_snapshot"],
        json!({
            "chg_id": ID, "commit_sha": closing, "spec_md": markdown, "spec_ts": meta
        })
    );
    assert_eq!(fixture.pin(None).await.0, StatusCode::OK);
    assert_eq!(fixture.get("").await.1["closed_snapshot"], Value::Null);
}

#[tokio::test]
async fn pin_does_not_claim_other_branch_or_prose_mentioned_closure() {
    let fixture = Fixture::without_vasco();
    fixture.local();
    fixture.init_git();
    fixture.change(ID, "example", "# Checkpoint\n");
    fixture.commit("Checkpoint");
    fixture.git(&["checkout", "-qb", "other"]);
    fixture.git(&["rm", "-rq", DIR]);
    fixture.commit("Close elsewhere\n\nVasco-Closed: chg-a1b2c3");
    fixture.git(&["checkout", "-q", "main"]);
    fixture.git(&["rm", "-rq", DIR]);
    fixture.commit("Remove worktree copy\n\nVasco-Closed: chg-a1b2c3\nThis is a prose example.");
    fixture.pin(Some(ID)).await;
    let (_, response) = fixture.get("").await;
    assert_eq!(response["active_spec_id"], ID);
    assert_eq!(response["closed_snapshot"], Value::Null);
    assert!(response["diagnostic"].as_str().unwrap().contains("absent"));
}

// Real pinned Vasco is supplied by nix develop; the separately hermetic Nix
// Rust graph has no Vasco dependency. The isolation/cache/closed/error tests
// above still execute there.
async fn pinned_fixture() -> Option<Fixture> {
    if !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| dir.join("vasco").is_file())
    {
        eprintln!("Vasco integration fixture not installed in the hermetic Rust test graph");
        return None;
    }
    let vasco = vasco::Vasco::discover();
    vasco
        .version()
        .await
        .expect("the pinned dev shell Vasco must advertise the spec feature");
    let fixture = Fixture::new(vasco);
    fixture.local();
    fixture.init_git();
    Some(fixture)
}

#[tokio::test]
async fn worktree_and_branch_changes_promote_active_spec_and_pin_overrides() {
    let Some(fixture) = pinned_fixture().await else {
        return;
    };
    let branch_id = "chg-b1c2d3";
    let untracked_id = "chg-c1d2e3";
    fixture.change(ID, "example", "# Existing\n");
    fixture.write("specs/domains/example.md", "# Living\n");
    fixture.write("docs/transitional.md", "# Transitional\n");
    fixture.write("specs/vasco-spec.ts", r#"
import { defineSpecConfig } from "vasco/dsl";
export default defineSpecConfig({ version: 1, areas: { demo: { paths:["src/**"], specs:["docs/transitional.md"] } } });
"#);
    fixture.commit("Existing spec");
    fixture.git(&["checkout", "-qb", "topic"]);
    fixture.change(branch_id, "committed", "# Branch spec\n");
    fixture.commit("Session's branch change");
    let (status, branch) = fixture.get("").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(branch["available"], true, "{branch}");
    assert_eq!(branch["active_spec_id"], branch_id);
    assert_eq!(branch["worktree_changes"].as_array().unwrap().len(), 1);
    assert_eq!(branch["active_changes"].as_array().unwrap().len(), 2);
    assert!(
        branch["living_specs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|spec| spec["path"] == "docs/transitional.md")
    );
    let (status, living) = fixture.get(&file_query("docs/transitional.md")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(living["text"], "# Transitional\n");
    assert_eq!(living["digest"], Value::Null);
    fixture.change(untracked_id, "untracked", "# Untracked spec\n");
    let (_, working) = fixture.get("").await;
    assert_eq!(working["worktree_changes"].as_array().unwrap().len(), 2);
    assert!(
        working["worktree_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["id"] == untracked_id)
    );
    assert_eq!(fixture.pin(Some(ID)).await.0, StatusCode::OK);
    assert_eq!(fixture.get("").await.1["active_spec_id"], ID);
    assert_eq!(fixture.pin(None).await.0, StatusCode::OK);
    assert_eq!(fixture.get("").await.1["active_spec_id"], branch_id);
}

#[tokio::test]
async fn canonical_file_digest_binds_reviewed_bytes_and_metadata_and_approved_blob() {
    let Some(fixture) = pinned_fixture().await else {
        return;
    };
    let original = "# Example\r\n\r\nText  \r\n";
    fixture.change(ID, "example", original);
    let (_, draft) = fixture.get(&file_query(MD)).await;
    let digest = draft["digest"].as_str().unwrap();
    assert_eq!(
        digest,
        "sha256:607c0e6ca566413c6b504a5c12ab7152cdd7c19dff9eaa8747cf75be6d46e320"
    );
    assert_eq!(draft["derived_state"], "Draft");
    assert_eq!(draft["text"], original);
    let oid = fixture.git(&["hash-object", "-w", MD]);
    assert_eq!(draft["blob_oid"], oid);
    fixture.write(TS, metadata(ID, "other", Some((digest, &oid))));
    fixture.commit("Approved checkpoint");
    let (_, approved) = fixture.get(&file_query(MD)).await;
    assert_eq!(approved["digest"], digest);
    assert_eq!(approved["derived_state"], "Approved");
    assert_eq!(approved["approved_blob"], oid);
    assert_eq!(approved["spec_meta"]["approved"]["digest"], digest);
    let (status, previous) = fixture.get(&format!("/blob/{oid}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        previous,
        json!({"oid":oid,"text":original,"truncated":false})
    );
    let git_status = fixture.git(&["status", "--porcelain"]);
    assert!(git_status.is_empty(), "reads must not write the repository");
    fixture.write(MD, "# Example\r\n\r\nNext  \r\n");
    let (_, amended) = fixture.get(&file_query(MD)).await;
    assert_ne!(amended["digest"], digest);
    assert_eq!(amended["derived_state"], "Amended");
    assert_eq!(amended["approved_blob"], oid);
    fixture.write(MD, original);
    fixture.write(TS, metadata(ID, "ops", Some((digest, &oid))));
    let (_, governance_edit) = fixture.get(&file_query(MD)).await;
    assert_ne!(governance_edit["digest"], digest);
    assert_eq!(governance_edit["derived_state"], "Amended");
    let (_, raw_meta) = fixture.get(&file_query(TS)).await;
    assert_eq!(raw_meta["digest"], governance_edit["digest"]);
    assert_eq!(raw_meta["spec_meta"]["kind"], "ops");
}

#[tokio::test]
async fn paths_pins_and_blob_ids_are_validated_and_routes_require_session_auth() {
    let fixture = Fixture::without_vasco();
    fixture.local();
    fixture.init_git();
    fixture.write("specs/visible.md", "# Visible\n");
    let outside = fixture.temp.path().join("outside.md");
    fs::write(&outside, "must not escape").unwrap();
    std::os::unix::fs::symlink(outside, fixture.workspace.join("specs/escape.md")).unwrap();
    let (status, _) = fixture.get("/file?path=specs/escape.md").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for query in [
        "/file?path=specs%2F..%2Fbaseline.txt",
        "/file?path=%2Fetc%2Fpasswd",
        "/file?path=specs/.git/config",
        "/file?path=projects/other/specs/file.md",
        "/blob/not-an-oid",
    ] {
        assert_eq!(
            fixture.get(query).await.0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
    assert_eq!(
        fixture.pin(Some("chg-abcdef-extra")).await.0,
        StatusCode::BAD_REQUEST
    );
    for req in [
        request(""),
        request(&file_query(MD)),
        request(&format!("/blob/{}", "a".repeat(40))),
        pin_request(Some(ID)),
    ] {
        assert_eq!(
            fixture
                .unauthed_router()
                .oneshot(req)
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let unknown = Request::builder()
        .uri("/api/sessions/unknown/specs")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        fixture.router().oneshot(unknown).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}
