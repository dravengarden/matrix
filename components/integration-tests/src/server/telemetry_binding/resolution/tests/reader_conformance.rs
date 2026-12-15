//! Actual immutable readers, not a new production inspection or mutation API.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod admission;
mod authority;
mod connected;
mod fixtures;
// Reuse the isolated immutable-process harness for the core install journal;
// production installation does not depend on the telemetry domain.
mod installation;
mod installation_connected;
mod machine_installation;
mod manifest;
mod probe;
mod startup;

use fixtures::{Case, Fixture};
use manifest::{Artifact, Lane, Matrix, Role};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    Setup,
    Spawn,
    Timeout,
    ExitedBeforeReady,
    UnexpectedReadiness,
    MissingReaderFence,
    WrongProtocol,
    SocketUpgrade,
    ConnectionClosed,
    FrameDecode,
    FrameSend,
    ChallengeSignature,
    UnexpectedHandshake,
    WrongObservation,
    EvidenceChanged,
    WrongExportState,
    LocalRecording,
    Cleanup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum NotExercised {
    RequiresAdministratorOwnedWriterAuthority,
}

fn not_exercised(artifact: &Artifact, administrator_authority: bool) -> Option<NotExercised> {
    (artifact.writer_host() && !administrator_authority)
        .then_some(NotExercised::RequiresAdministratorOwnedWriterAuthority)
}

#[derive(Serialize)]
struct Check {
    lane: Lane,
    role: Role,
    case: Case,
    cold_read: u8,
    /// Successful Machine reads negotiate and exercise the newest supported
    /// query floor (17 or 18); Controller/corruption checks have no handshake.
    machine_protocol: Option<u16>,
    service_fixture_sha256: Option<String>,
    machine_fixture_sha256: Option<String>,
    accepted: bool,
    failure: Option<Failure>,
    not_exercised: Option<NotExercised>,
    stderr: Option<String>,
}

#[derive(Serialize)]
struct Receipt {
    schema: u16,
    purpose: &'static str,
    source_revision: String,
    artifacts: Vec<Artifact>,
    ssh_keygen: manifest::Executable,
    checks: Vec<Check>,
    accepted: bool,
    full_coverage: bool,
    not_checked: [&'static str; 6],
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

fn write_receipt(path: &Path, receipt: &impl Serialize) -> Result<()> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("receipt parent"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temporary, receipt)?;
    temporary.write_all(b"\n")?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path)?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[tokio::test]
#[ignore = "just telemetry-reader-conformance; immutable inputs and isolated loopback required"]
async fn immutable_telemetry_readers() -> Result<()> {
    let authority = authority::Authority::isolated()?;
    let matrix = PathBuf::from(std::env::var("MATRIX_TEST_TELEMETRY_READER_MATRIX")?);
    let path = PathBuf::from(std::env::var("MATRIX_TEST_TELEMETRY_READER_RECEIPT")?);
    ensure!(
        path.is_absolute() && path.symlink_metadata().is_err(),
        "new absolute receipt required"
    );
    let revision = manifest::clean_revision()?;
    let matrix: Matrix = serde_json::from_slice(&std::fs::read(matrix)?)?;
    let artifacts = matrix.resolve()?;
    // Fixture writers exist only in this test binary. Child release processes
    // receive no write/installation admission or mutation commands.
    let fixtures = Fixture::all().await?;
    let mut receipt = Receipt {
        schema: 3,
        purpose: "supplied_immutable_telemetry_reader_matrix",
        source_revision: revision,
        artifacts,
        ssh_keygen: manifest::ssh_keygen()?,
        checks: Vec::new(),
        accepted: false,
        full_coverage: false,
        not_checked: [
            "actual_host_active_rollback_and_cold_configuration",
            "production_data_and_postgres_startup",
            "plugin_installation_policy_and_external_otlp_delivery",
            "writer_admission_and_operator_confirmation_surfaces",
            "native_clients_provider_auth_and_existing_sessions",
            "host_activation_and_full_plugin_refactor",
        ],
    };
    let cold_reader = receipt
        .artifacts
        .iter()
        .find(|artifact| artifact.lane == Lane::Machine && artifact.role == Role::Cold)
        .expect("validated matrix requires cold Machine reader");
    for artifact in &receipt.artifacts {
        let skipped = not_exercised(artifact, authority.is_some());
        for fixture in &fixtures {
            // Reopen the SAME disposable state twice, including corrupt cases.
            let root = tempfile::tempdir()?;
            let setup = if skipped.is_some() {
                Ok(())
            } else {
                let result = probe::seed(root.path(), fixture, &receipt.ssh_keygen.path).await;
                result.and_then(|()| {
                    if artifact.writer_host() {
                        authority
                            .as_ref()
                            .expect("writer authority required")
                            .select(artifact, cold_reader, root.path())?;
                    }
                    Ok(())
                })
            };
            for cold_read in 1..=2 {
                let mut stderr = None;
                let result = if skipped.is_some() {
                    None
                } else if setup.is_ok() {
                    Some(probe::run(artifact, fixture, root.path(), &mut stderr).await)
                } else {
                    Some(Err(Failure::Setup))
                };
                eprintln!(
                    "{:?}/{:?}/{:?}/{cold_read}: {result:?} {skipped:?}",
                    artifact.lane, artifact.role, fixture.case
                );
                receipt.checks.push(Check {
                    lane: artifact.lane,
                    role: artifact.role,
                    case: fixture.case,
                    cold_read,
                    machine_protocol: result
                        .as_ref()
                        .and_then(|r| r.as_ref().ok())
                        .copied()
                        .flatten(),
                    service_fixture_sha256: fixture.document.as_ref().map(|s| sha256(s.as_bytes())),
                    machine_fixture_sha256: fixture.machine.as_deref().map(sha256),
                    accepted: result.as_ref().is_some_and(Result::is_ok),
                    failure: result.and_then(Result::err),
                    not_exercised: skipped,
                    stderr,
                });
            }
        }
    }
    receipt.accepted = receipt.checks.len() == 6 * Case::ALL.len() * 2
        && receipt
            .checks
            .iter()
            .all(|check| check.accepted || check.not_exercised.is_some());
    receipt.full_coverage = receipt
        .checks
        .iter()
        .all(|check| check.not_exercised.is_none());
    write_receipt(&path, &receipt)?;
    ensure!(
        receipt.accepted,
        "immutable telemetry reader matrix failed; inspect bounded receipt"
    );
    Ok(())
}

#[test]
fn receipt_is_private_and_create_only() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("receipt.json");
    write_receipt(&path, &Failure::WrongObservation).unwrap();
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(write_receipt(&path, &Failure::Cleanup).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let link = root.path().join("linked.json");
    symlink(&path, &link).unwrap();
    assert!(write_receipt(&link, &Failure::Cleanup).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn unprivileged_writer_hosts_are_not_exercised() {
    for role in [Role::Active, Role::Rollback] {
        let artifact = Artifact::test_artifact(Lane::Machine, role, true);
        assert_eq!(
            not_exercised(&artifact, false),
            Some(NotExercised::RequiresAdministratorOwnedWriterAuthority)
        );
        assert_eq!(not_exercised(&artifact, true), None);
        assert_eq!(
            serde_json::to_value(not_exercised(&artifact, false)).unwrap(),
            "requires_administrator_owned_writer_authority"
        );
    }
    for lane in [Lane::Controller, Lane::Machine] {
        assert_eq!(
            not_exercised(&Artifact::test_artifact(lane, Role::Cold, false), false),
            None
        );
    }
}
