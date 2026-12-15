//! Offline downstream compilation. Use the actual shared graph and require a
//! successful control before accepting any diagnostic from the negative cases.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn libraries(dir: &Path, name: &str) -> Vec<PathBuf> {
    let prefix = format!("lib{name}-");
    let mut found: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .filter(|p| {
            let file = p.file_name().unwrap().to_string_lossy();
            file.starts_with(&prefix) && file.ends_with(".rlib")
        })
        .collect();
    found.sort();
    found
}
#[test]
fn downstream_cannot_forge_or_reuse_capabilities() {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("probe.rs");
    // Build from this module's exact sources. A concurrent incremental
    // rebuild can unlink the shared library between the control and negative cases.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/policy_floor/mod.rs");
    let rustc = || {
        let mut cmd = Command::new("rustc");
        cmd.args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=metadata",
            "--out-dir",
        ])
        .arg(tmp.path())
        .arg("-L")
        .arg(format!("dependency={}", dir.display()));
        cmd
    };
    let lib = tmp.path().join("libmatrix_policy_floor.rmeta");
    let compile = |json: &Path, body: &str| {
        let source = format!(
            "use matrix_policy_floor::*;
            fn probe(v:&mut Verifier,p:EffectPermit<Launch>,s:SignedEvidence<'_>,
                     f:SafetyFloor,t:Verified,cg:&ControllerGate,mg:&MachineGate,
                     dg:&DualGuardGate,ml:&MachineLocalStatus,o2:&Option2AContext,
                     e:EnforcedEffect<Launch>){{{body}}}"
        );
        fs::write(&path, source).unwrap();
        rustc()
            .arg("--extern")
            .arg(format!("matrix_policy_floor={}", lib.display()))
            .arg("--extern")
            .arg(format!("serde_json={}", json.display()))
            .arg(&path)
            .output()
            .unwrap()
    };
    let mut failure = String::new();
    for ring in libraries(dir, "ring") {
        for serde in libraries(dir, "serde") {
            for json in libraries(dir, "serde_json") {
                let build = rustc()
                    .args(["--crate-name", "matrix_policy_floor"])
                    .arg("--extern")
                    .arg(format!("ring={}", ring.display()))
                    .arg("--extern")
                    .arg(format!("serde={}", serde.display()))
                    .arg("--extern")
                    .arg(format!("serde_json={}", json.display()))
                    .arg(&root)
                    .output()
                    .unwrap();
                if !build.status.success() {
                    failure = String::from_utf8_lossy(&build.stderr).into_owned();
                    continue;
                }
                let control = compile(
                    &json,
                    "let _=serde_json::from_str::<Role>(\"null\"); let _=cg.enforce_launch(v,p,s,0,dg,o2); let _=e.effect_id(); let _=mg.mode(); let _=ml.lease_fenced;",
                );
                assert!(
                    control.status.success(),
                    "{}",
                    String::from_utf8_lossy(&control.stderr)
                );
                for (body, reason) in [
                    ("let _=Verified{..t};", "private"),
                    ("let _=SafetyFloor{..f};", "private"),
                    ("let _=EffectPermit::<Launch>{..p};", "private"),
                    ("let _=v.roots;", "private"),
                    ("let _=v.issue::<Launch>(Operation::Launch,s,0);", "private"),
                    (
                        "let _=serde_json::from_str::<SafetyFloor>(\"{}\");",
                        "Deserialize",
                    ),
                    (
                        "let _=serde_json::from_str::<EffectPermit<Launch>>(\"{}\");",
                        "Deserialize",
                    ),
                    ("let _=serde_json::to_string(&p);", "Serialize"),
                    ("let _=p.clone();", "E0599"),
                    ("drop(p); drop(p);", "E0382"),
                    ("let _=v.launch(s,0);", "E0061"),
                    ("let _=v.connect(p,s,0);", "E0308"),
                    (
                        "let _=serde_json::from_str::<Verifier>(\"{}\");",
                        "Deserialize",
                    ),
                    ("let _=v.sequence;", "private"),
                    ("let _=v.issued;", "private"),
                    (
                        "let _=Verifier{roots:todo!(),sequence:0,issued:Default::default(),issuer:Default::default()};",
                        "private",
                    ),
                    (
                        "let _=LocalRootPaths{manifest:todo!(),verifying_key:todo!(),floor_file:todo!()};",
                        "E0422",
                    ),
                    (
                        "let _=Verifier::from_local_root(std::path::Path::new(\"/tmp/a\"));",
                        "E0308",
                    ),
                    (
                        "let _=Verifier::from_local_root_for_test(todo!(),0);",
                        "E0599",
                    ),
                    ("let _=EnforcedEffect::<Launch>{..e};", "private"),
                    (
                        "let _=serde_json::from_str::<EnforcedEffect<Launch>>(\"{}\");",
                        "Deserialize",
                    ),
                    ("let _=serde_json::to_string(&e);", "Serialize"),
                    ("let _=e.clone();", "E0599"),
                    ("let _=cg.enforce_launch(v,s,0,dg,o2);", "E0061"),
                    ("let _=cg.enforce_connect(v,p,s,0,dg,o2);", "E0308"),
                    ("let _=mg.enforce_launch(v,s,0,ml,o2);", "E0061"),
                    ("let _=mg.enforce_connect(v,p,s,0,ml,o2);", "E0308"),
                    (
                        "let _=cg.enforce_launch(v,p,s,0,dg,o2); let _=mg.enforce_launch(v,p,s,0,ml,o2);",
                        "E0382",
                    ),
                    (
                        "let _=ControllerGate{mode:EnforcementMode::Active};",
                        "private",
                    ),
                    (
                        "let _=MachineGate{mode:EnforcementMode::Active};",
                        "private",
                    ),
                    ("let _=raw_launch_sink(todo!());", "E0425"),
                    ("let _=raw_apply_sink(todo!());", "E0425"),
                    ("let _=raw_project_sink(todo!());", "E0425"),
                    ("let _=raw_browse_sink(todo!());", "E0425"),
                    ("let _=raw_connect_sink(todo!());", "E0425"),
                ] {
                    let result = compile(&json, body);
                    let err = String::from_utf8_lossy(&result.stderr);
                    assert!(
                        !result.status.success() && err.contains(reason),
                        "{body}: {err}"
                    );
                }
                return;
            }
        }
    }
    panic!("shared graph control failed at {dir:?}: {failure}")
}

#[test]
fn no_raw_effect_adapter_or_public_issuer_in_shadow_module() {
    for source in [include_str!("mod.rs"), include_str!("permit.rs")] {
        for forbidden in [
            "pub fn issue",
            "pub fn consume",
            "pub(crate) fn issue",
            "pub fn raw_",
            "pub(crate) fn raw_",
            "Command::",
            "TcpStream",
            "reqwest::",
            "unsafe {",
        ] {
            assert!(!source.contains(forbidden), "{forbidden}");
        }
    }
}
