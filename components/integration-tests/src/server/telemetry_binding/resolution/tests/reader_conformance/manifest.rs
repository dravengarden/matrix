use super::*;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Lane {
    Controller,
    Machine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Role {
    Supplied,
    Active,
    Rollback,
    Cold,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Readers {
    active: PathBuf,
    rollback: PathBuf,
    cold: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Matrix {
    schema: u16,
    controller: Readers,
    machine: Readers,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ControllerMatrix {
    schema: u16,
    controller: Readers,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MachineMatrix {
    schema: u16,
    machine: Readers,
}

#[derive(Serialize)]
pub(super) struct Artifact {
    pub lane: Lane,
    pub role: Role,
    pub release: PathBuf,
    pub executable: PathBuf,
    source: serde_json::Value,
    source_sha256: String,
    executable_sha256: String,
    executable_chain: Vec<Executable>,
}

impl Artifact {
    pub(super) fn writer_host(&self) -> bool {
        self.lane == Lane::Machine && self.source["sessionDeletionJournal"]["writerSchema"] == 1
    }

    pub(super) fn incarnation_writer(&self) -> bool {
        self.source["sessionIncarnations"]["writerSchema"] == 1
    }

    pub(super) fn revision(&self) -> &str {
        self.source["revision"]
            .as_str()
            .expect("validated provenance")
    }

    pub(super) fn test_artifact(lane: Lane, role: Role, writer: bool) -> Self {
        Self {
            lane,
            role,
            release: PathBuf::from("/nix/store/fixture-release"),
            executable: PathBuf::from("/fixture-reader"),
            source: serde_json::json!({
                "revision": "0123456789012345678901234567890123456789",
                "sessionDeletionJournal": {"readerSchema": 1, "writerSchema": u8::from(writer)},
                "sessionIncarnations": {"readerSchema": 1, "writerSchema": u8::from(writer)}
            }),
            source_sha256: String::new(),
            executable_sha256: String::new(),
            executable_chain: Vec::new(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct Executable {
    pub path: PathBuf,
    sha256: String,
}

pub(super) fn ssh_keygen() -> Result<Executable> {
    tool("ssh-keygen")
}

pub(super) fn tool(name: &str) -> Result<Executable> {
    for directory in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let Ok(path) = directory.join(name).canonicalize() else {
            continue;
        };
        if path.starts_with("/nix/store") && path.is_file() {
            return Ok(Executable {
                sha256: sha256(&std::fs::read(&path)?),
                path,
            });
        }
    }
    anyhow::bail!("pinned shell must supply the immutable helper")
}

fn executable_chain(lane: Lane, release: &Path, entry: &Path) -> Result<Vec<Executable>> {
    let mut paths = vec![entry.to_owned()];
    if lane == Lane::Machine {
        let launcher = release.join("libexec/cowboy-machine").canonicalize()?;
        let name = launcher.file_name().unwrap().to_string_lossy();
        let payload = launcher.with_file_name(format!(".{name}-wrapped"));
        paths.extend([launcher, payload.canonicalize()?]);
    }
    let payload = std::fs::read(paths.last().unwrap())?;
    ensure!(
        payload.starts_with(b"\x7fELF"),
        "actual ELF reader required"
    );
    paths
        .into_iter()
        .map(|path| {
            ensure!(
                path.starts_with("/nix/store") && path.canonicalize()? == path,
                "immutable executable chain required"
            );
            Ok(Executable {
                sha256: sha256(&std::fs::read(&path)?),
                path,
            })
        })
        .collect()
}

fn immutable(path: &Path) -> bool {
    path.parent() == Some(Path::new("/nix/store"))
        && path.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name.len() > 33
                && name.as_bytes()[32] == b'-'
                && name.as_bytes()[..32]
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric())
        })
}

impl Matrix {
    pub(super) fn resolve(self) -> Result<Vec<Artifact>> {
        ensure!(self.schema == 1, "unsupported matrix schema");
        resolve([
            (Lane::Controller, self.controller),
            (Lane::Machine, self.machine),
        ])
    }
}

impl ControllerMatrix {
    pub(super) fn resolve(self) -> Result<Vec<Artifact>> {
        ensure!(self.schema == 1, "unsupported matrix schema");
        resolve([(Lane::Controller, self.controller)])
    }
}

impl MachineMatrix {
    pub(super) fn resolve(self) -> Result<Vec<Artifact>> {
        ensure!(self.schema == 1, "unsupported matrix schema");
        resolve([(Lane::Machine, self.machine)])
    }
}

fn resolve(lanes: impl IntoIterator<Item = (Lane, Readers)>) -> Result<Vec<Artifact>> {
    resolve_roles(lanes.into_iter().flat_map(|(lane, readers)| {
        [
            (lane, Role::Active, readers.active),
            (lane, Role::Rollback, readers.rollback),
            (lane, Role::Cold, readers.cold),
        ]
    }))
}

pub(super) fn supplied_pair(controller: PathBuf, machine: PathBuf) -> Result<Vec<Artifact>> {
    resolve_roles([
        (Lane::Controller, Role::Supplied, controller),
        (Lane::Machine, Role::Supplied, machine),
    ])
}

fn resolve_roles(lanes: impl IntoIterator<Item = (Lane, Role, PathBuf)>) -> Result<Vec<Artifact>> {
    let mut artifacts = Vec::new();
    for (lane, role, release) in lanes {
        ensure!(
            immutable(&release) && release.canonicalize()? == release,
            "exact immutable release required"
        );
        let source_bytes = std::fs::read(release.join("etc/cowboy-release/source.json"))?;
        let source: serde_json::Value = serde_json::from_slice(&source_bytes)?;
        validate_provenance(lane, role, &release, &source)?;
        let executable = release
            .join("bin")
            .join(if lane == Lane::Controller {
                "cowboy"
            } else {
                "cowboy-machine"
            })
            .canonicalize()?;
        ensure!(
            executable.starts_with("/nix/store") && executable.is_file(),
            "immutable executable required"
        );
        let executable_chain = executable_chain(lane, &release, &executable)?;
        artifacts.push(Artifact {
            lane,
            role,
            release,
            executable_sha256: sha256(&std::fs::read(&executable)?),
            executable,
            source_sha256: sha256(&source_bytes),
            source,
            executable_chain,
        });
    }
    Ok(artifacts)
}

const RELEASE_COMPONENT: &str = "cowboy";
const RELEASE_REPOSITORY: &str = "git@github.com:dravengarden/cowboy.git";

fn validate_provenance(
    lane: Lane,
    role: Role,
    release: &Path,
    source: &serde_json::Value,
) -> Result<()> {
    let expected_lane = if lane == Lane::Controller {
        "controller"
    } else {
        "machine"
    };
    ensure!(
        source["schema"] == 1
            && source["component"] == RELEASE_COMPONENT
            && source["lane"] == expected_lane
            && source["dirty"] == false
            && source["repository"] == RELEASE_REPOSITORY
            && source["revision"].as_str().is_some_and(revision_valid),
        "invalid release provenance"
    );
    ensure!(
        source["bootstrap"].is_null()
            || (source["bootstrap"] == true && role == Role::Cold && lane == Lane::Machine),
        "bootstrap is only a cold Machine reader"
    );
    // Do not copy arbitrary manifest fields into evidence.
    let allowed = [
        "schema",
        "component",
        "lane",
        "dirty",
        "repository",
        "revision",
        "workerGeneration",
        "bootstrap",
        "sessionDeletionJournal",
        "sessionIncarnations",
        "actorLedger",
        "projectEnvironments",
    ];
    ensure!(
        source
            .as_object()
            .is_some_and(|o| o.keys().all(|key| allowed.contains(&key.as_str()))),
        "unknown provenance field"
    );
    if let Some(ledger) = source.get("actorLedger") {
        let reader = ledger["readerSchema"].as_u64();
        let writer = ledger["writerSchema"].as_u64();
        ensure!(
            lane == Lane::Controller
                && ledger.as_object().is_some_and(|fields| fields.len() == 2)
                && matches!((reader, writer), (Some(r), Some(w))
                    if r > 0 && r < u64::from(crate::ledger_format::PROVISIONAL) && w <= r),
            "invalid Controller actor ledger provenance"
        );
    }
    if let Some(projects) = source.get("projectEnvironments") {
        ensure!(
            lane == Lane::Controller
                && projects.as_object().is_some_and(|fields| fields.len() == 1)
                && matches!(projects["readerSchema"].as_u64(), Some(1 | 2)),
            "invalid Controller project environment provenance"
        );
    }
    validate_session_journals(lane, role, release, source)?;
    ensure!(
        if lane == Lane::Machine {
            source["workerGeneration"].as_str().is_some_and(|value| {
                value.len() == 27
                    && value.starts_with("worker-")
                    && value[7..].bytes().all(|b| b.is_ascii_hexdigit())
            })
        } else {
            source["workerGeneration"].is_null()
        },
        "invalid worker provenance"
    );
    Ok(())
}

// These declarations describe release capabilities, not admission to write
// the disposable fixtures. Only the dedicated writer releases can carry
// schema-one writers in active/rollback roles; cold and supplied readers must
// remain reader-only. Older releases may lack either declaration.
fn validate_session_journals(
    lane: Lane,
    role: Role,
    release: &Path,
    source: &serde_json::Value,
) -> Result<()> {
    let writer_host = matches!(role, Role::Active | Role::Rollback)
        && source["bootstrap"].is_null()
        && release.file_name().is_some_and(|name| {
            matches!(
                name.to_string_lossy().get(33..),
                Some("cowboy-machine-writer-host-release" | "matrix-machine-writer-release")
            )
        });
    let schema_one_writer = serde_json::json!(1);
    let reader_only = serde_json::json!(0);
    let valid = |declaration: &serde_json::Value| {
        lane == Lane::Machine
            && declaration.as_object().is_some_and(|fields| {
                fields.len() == 2
                    && fields.get("readerSchema") == Some(&schema_one_writer)
                    && (fields.get("writerSchema") == Some(&reader_only)
                        || (writer_host && fields.get("writerSchema") == Some(&schema_one_writer)))
            })
    };
    if let Some(deletion) = source.get("sessionDeletionJournal") {
        ensure!(
            valid(deletion),
            "invalid Machine deletion-reader provenance"
        );
    }
    if let Some(incarnation) = source.get("sessionIncarnations") {
        ensure!(
            valid(incarnation)
                && (incarnation["writerSchema"] == reader_only
                    || source["sessionDeletionJournal"]["writerSchema"] == schema_one_writer),
            "invalid Machine incarnation-reader provenance"
        );
    }
    Ok(())
}

fn revision_valid(revision: &str) -> bool {
    revision.len() == 40
        && revision
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn clean_revision() -> Result<String> {
    let status = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=normal"])
        .output()?;
    ensure!(
        status.status.success() && status.stdout.is_empty(),
        "conformance requires clean committed source"
    );
    let head = Command::new("git").args(["rev-parse", "HEAD"]).output()?;
    let revision = String::from_utf8(head.stdout)?.trim().to_owned();
    ensure!(
        head.status.success() && revision_valid(&revision),
        "invalid harness revision"
    );
    Ok(revision)
}

pub(super) fn require_isolation() -> Result<()> {
    require_loopback()?;
    ensure!(
        !rustix::process::geteuid().is_root(),
        "non-root isolation required"
    );
    Ok(())
}

pub(super) fn require_loopback() -> Result<()> {
    // /sys may still be the outer namespace's mount. proc net is scoped to
    // this process even without a separate mount namespace.
    let devices = std::fs::read_to_string("/proc/self/net/dev")?;
    let interfaces: Vec<_> = devices
        .lines()
        .filter_map(|line| line.split_once(':').map(|(name, _)| name.trim()))
        .collect();
    ensure!(interfaces == ["lo"], "isolated loopback required");
    Ok(())
}

#[test]
fn matrix_is_closed_and_requires_every_role_without_mutable_paths() {
    let valid = serde_json::json!({"schema":1, "controller":{"active":"a", "rollback":"b", "cold":"c"}, "machine":{"active":"d", "rollback":"e", "cold":"f"}});
    for lane in ["controller", "machine"] {
        for role in ["active", "rollback", "cold"] {
            let mut missing = valid.clone();
            missing[lane].as_object_mut().unwrap().remove(role);
            assert!(serde_json::from_value::<Matrix>(missing).is_err());
        }
    }
    let mut extra = valid.clone();
    extra["environment"] = serde_json::json!({"TOKEN":"forbidden"});
    assert!(serde_json::from_value::<Matrix>(extra).is_err());
    assert!(
        serde_json::from_value::<Matrix>(valid)
            .unwrap()
            .resolve()
            .is_err()
    );
    for path in [
        "/run/cowboy-machine",
        "/tmp/release",
        "/nix/store/bad",
        "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-release/../other",
    ] {
        assert!(!immutable(Path::new(path)), "{path}");
    }
}

#[test]
fn background_matrix_requires_all_controller_roles_and_no_ambient_settings() {
    let valid =
        serde_json::json!({"schema":1, "controller":{"active":"a", "rollback":"b", "cold":"c"}});
    for role in ["active", "rollback", "cold"] {
        let mut missing = valid.clone();
        missing["controller"].as_object_mut().unwrap().remove(role);
        assert!(serde_json::from_value::<ControllerMatrix>(missing).is_err());
    }
    for field in ["machine", "environment", "policy", "credentials"] {
        let mut extra = valid.clone();
        extra[field] = serde_json::json!({});
        assert!(serde_json::from_value::<ControllerMatrix>(extra).is_err());
    }
    assert!(
        serde_json::from_value::<ControllerMatrix>(valid)
            .unwrap()
            .resolve()
            .is_err()
    );
}

#[cfg(test)]
mod journal_provenance_tests {
    use super::*;
    use serde_json::{Value, json};

    const WRITER: &str =
        "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-cowboy-machine-writer-host-release";
    const WORKER_WRITER: &str =
        "/nix/store/dddddddddddddddddddddddddddddddd-matrix-machine-writer-release";
    const READER: &str = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-cowboy-machine-release";
    const BOOTSTRAP: &str =
        "/nix/store/cccccccccccccccccccccccccccccccc-cowboy-machine-bootstrap-release";

    fn journals(writer: u16) -> Value {
        json!({
            "sessionDeletionJournal": {"readerSchema": 1, "writerSchema": writer},
            "sessionIncarnations": {"readerSchema": 1, "writerSchema": writer},
        })
    }

    fn validate(role: Role, path: &str, source: &Value) -> Result<()> {
        validate_session_journals(Lane::Machine, role, Path::new(path), source)
    }

    #[test]
    fn active_and_rollback_writer_hosts_can_pair_with_cold_reader() {
        for role in [Role::Active, Role::Rollback] {
            validate(role, WRITER, &journals(1)).unwrap();
            validate(role, WORKER_WRITER, &journals(1)).unwrap();
            validate(role, READER, &journals(0)).unwrap();
            // Older writer hosts preceded the incarnation writer.
            let mut historical = journals(1);
            historical["sessionIncarnations"]["writerSchema"] = json!(0);
            validate(role, WRITER, &historical).unwrap();
            historical
                .as_object_mut()
                .unwrap()
                .remove("sessionIncarnations");
            validate(role, WRITER, &historical).unwrap();
        }
        let mut cold = journals(0);
        cold["bootstrap"] = json!(true);
        validate(Role::Cold, BOOTSTRAP, &cold).unwrap();
    }

    #[test]
    fn cold_bootstrap_and_supplied_fixture_roles_stay_reader_only() {
        for role in [Role::Cold, Role::Supplied] {
            validate(role, READER, &journals(0)).unwrap();
            assert!(validate(role, WRITER, &journals(1)).is_err());
            for field in ["sessionDeletionJournal", "sessionIncarnations"] {
                let mut source = journals(0);
                source[field]["writerSchema"] = json!(1);
                assert!(validate(role, WRITER, &source).is_err());
            }
        }
        let mut cold = journals(1);
        cold["bootstrap"] = json!(true);
        assert!(validate(Role::Cold, BOOTSTRAP, &cold).is_err());
        for role in [Role::Active, Role::Rollback] {
            assert!(validate(role, READER, &journals(1)).is_err());
            assert!(validate(role, WRITER, &cold).is_err());
        }
    }

    #[test]
    fn unsupported_or_malformed_journal_declarations_fail_closed() {
        for field in ["sessionDeletionJournal", "sessionIncarnations"] {
            for (key, value) in [
                ("writerSchema", json!(2)),
                ("writerSchema", json!(-1)),
                ("writerSchema", json!("1")),
                ("readerSchema", json!(2)),
                ("extra", json!(true)),
            ] {
                let mut source = journals(1);
                source[field][key] = value;
                assert!(
                    validate(Role::Active, WRITER, &source).is_err(),
                    "{field}/{key}"
                );
            }
            let mut missing = journals(1);
            missing[field]
                .as_object_mut()
                .unwrap()
                .remove("writerSchema");
            assert!(validate(Role::Active, WRITER, &missing).is_err());
        }
        let mut incarnation_only = journals(1);
        incarnation_only["sessionDeletionJournal"]["writerSchema"] = json!(0);
        assert!(validate(Role::Active, WRITER, &incarnation_only).is_err());
        assert!(
            validate_session_journals(
                Lane::Controller,
                Role::Active,
                Path::new(WRITER),
                &journals(0)
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod controller_provenance_tests {
    use super::*;
    use serde_json::{Value, json};

    fn source(lane: Lane) -> Value {
        let mut source = json!({
            "schema": 1, "component": RELEASE_COMPONENT, "lane": lane, "dirty": false,
            "repository": RELEASE_REPOSITORY,
            "revision": "0123456789012345678901234567890123456789",
        });
        if lane == Lane::Machine {
            source["workerGeneration"] = json!("worker-0123456789abcdef0123");
        }
        source
    }

    fn valid(lane: Lane, source: &Value) -> bool {
        validate_provenance(lane, Role::Supplied, Path::new("release"), source).is_ok()
    }

    #[test]
    fn controller_declarations_are_optional_and_lane_specific() {
        let mut controller = source(Lane::Controller);
        assert!(valid(Lane::Controller, &controller));
        for (field, declaration) in [
            (
                "actorLedger",
                json!({"readerSchema": crate::ledger_format::READER, "writerSchema": crate::ledger_format::WRITER}),
            ),
            ("projectEnvironments", json!({"readerSchema": 2})),
        ] {
            let mut machine = source(Lane::Machine);
            assert!(valid(Lane::Machine, &machine));
            machine[field] = declaration.clone();
            assert!(!valid(Lane::Machine, &machine), "{field}");
            let mut single = source(Lane::Controller);
            single[field] = declaration.clone();
            assert!(valid(Lane::Controller, &single));
            controller[field] = declaration;
        }
        assert!(valid(Lane::Controller, &controller));
        controller["extra"] = json!(true);
        assert!(!valid(Lane::Controller, &controller));
    }

    #[test]
    fn controller_declarations_require_exact_fields_and_integer_schemas() {
        let mut controller = source(Lane::Controller);
        for field in ["actorLedger", "projectEnvironments"] {
            for value in [Value::Null, json!(2), json!({}), json!("2"), json!([])] {
                controller[field] = value;
                assert!(!valid(Lane::Controller, &controller));
            }
            let mut declaration = json!({"readerSchema": 1});
            if field == "actorLedger" {
                declaration["writerSchema"] = json!(0);
            }
            controller[field] = declaration.clone();
            assert!(valid(Lane::Controller, &controller));
            controller[field]["extra"] = json!(true);
            assert!(!valid(Lane::Controller, &controller));
            controller[field] = declaration;
            for value in [json!(0), json!(-1), json!(true), json!("1"), json!(1.5)] {
                controller[field]["readerSchema"] = value;
                assert!(!valid(Lane::Controller, &controller));
            }
            controller.as_object_mut().unwrap().remove(field);
        }
        for value in [
            json!({"readerSchema": 1}),
            json!({"writerSchema": 1}),
            json!({"readerSchema": 1, "writerSchema": 2}),
            json!({"readerSchema": 1, "writerSchema": "1"}),
        ] {
            controller["actorLedger"] = value;
            assert!(!valid(Lane::Controller, &controller));
        }
    }
}
