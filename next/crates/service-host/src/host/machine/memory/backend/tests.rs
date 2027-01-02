use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

fn file(dir: &Path, mode: u32, value: &Value) -> PathBuf {
    let path = dir.join("binding.json");
    let _ = fs::remove_file(&path);
    fs::write(&path, value.to_string()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn binding(endpoint: &str) -> Value {
    json!({"schema":1,"provider":"codex","endpoint":endpoint,"token":"t".repeat(40),"projects":[
        {"workspace":"cow","machine":"one","project":"matrix"},
        {"workspace":"split","machine":"one","project":"a"},
        {"workspace":"split","machine":"two","project":"b"}]})
}

fn client(path: &Path) -> Client {
    Client::open(&Backend {
        bindings: [("codex".into(), path.into())].into(),
        machines: [("next-one".into(), "one".into())].into(),
    })
}

fn asked(provider: &str, machine: &str, workspace: Option<&str>) -> MemoryIdentity {
    MemoryIdentity {
        provider: provider.into(),
        session: "n-a".into(),
        machine: machine.into(),
        workspace: workspace.map(str::to_owned),
    }
}

fn recall() -> MemoryRequest {
    MemoryRequest {
        path: "/v1/context".into(),
        body: r#"{"binding":{"project":"secret"},"payload":1}"#.into(),
        headers: vec![],
    }
}

#[test]
fn only_an_exact_row_names_a_project() {
    let mut rows = binding("http://127.0.0.1:1");
    let list = rows["projects"].as_array_mut().unwrap();
    list.push(json!({"workspace":"everywhere","project":"c"}));
    let own: Binding = serde_json::from_value(rows).unwrap();
    for (machine, workspace, project) in [
        ("one", "cow", Some("matrix")),
        ("one", "split", Some("a")),
        ("two", "split", Some("b")),
        // Mapped for another machine only, or for none.
        ("two", "cow", None),
        ("one", "everywhere", None),
        // The name of a project which belongs to another workspace.
        ("one", "matrix", None),
        ("one", "a", None),
        ("one", "new", None),
    ] {
        assert_eq!(own.project(machine, workspace), project, "{workspace}");
    }
}

#[test]
fn only_a_private_fitting_binding_is_used() {
    let dir = tempfile::tempdir().unwrap();
    let good = binding("http://127.0.0.1:1");
    let read = |mode, value: &Value| Binding::read("codex", &file(dir.path(), mode, value));
    assert!(read(0o600, &good).is_ok());
    assert!(read(0o440, &good).is_ok());
    assert!(read(0o644, &good).is_err());
    let foreign = Binding::read("antigravity", &file(dir.path(), 0o600, &good));
    assert!(foreign.is_err());
    for endpoint in [
        "http://memory.example:7331",
        "http://127.0.0.1:1/path",
        "http://u:p@127.0.0.1:1",
        "missing",
    ] {
        assert!(read(0o600, &binding(endpoint)).is_err(), "{endpoint}");
    }
    assert!(read(0o600, &binding("https://memory.example")).is_ok());
    let Err(reason) = read(0o600, &json!("private-text")) else {
        panic!("accepted");
    };
    assert!(!format!("{reason:#}").contains("private-text"));
}

#[test]
fn names_belong_to_configured_machines() {
    let machines = [("next-one".to_owned(), String::new())].into();
    let fits = |bindings: Value, names: Value| {
        serde_json::from_value::<Backend>(json!({"bindings":bindings,"machines":names}))
            .is_ok_and(|b| b.fits(&machines))
    };
    let file = json!({"codex":"/run/binding"});
    assert!(fits(file.clone(), json!({"next-one":"one"})));
    assert!(!fits(file.clone(), json!({"other":"one"})));
    assert!(!fits(file.clone(), json!({"next-one":"a name"})));
    assert!(!fits(json!({"codex":"binding"}), json!({})));
    assert!(!fits(json!({"claude":"/run/binding"}), json!({})));
    assert!(!fits(json!({}), json!({})));
}

#[tokio::test]
async fn a_question_without_a_place_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let all = client(&file(dir.path(), 0o600, &binding(&at)));
    for who in [
        asked("antigravity", "next-one", Some("cow")),
        asked("codex", "next-two", Some("cow")),
        asked("codex", "next-one", None),
    ] {
        assert_eq!(all.ask(&who, &recall()).await.status, 503);
    }
    // The name of a granted project is no row: refused here, and no outage.
    let other = asked("codex", "next-one", Some("matrix"));
    assert_eq!(all.ask(&other, &recall()).await.status, 403);
    assert!(listener.accept().is_err());
    let missing = client(&dir.path().join("absent"));
    let who = asked("codex", "next-one", Some("cow"));
    assert_eq!(missing.ask(&who, &recall()).await.status, 503);
}

#[tokio::test(start_paused = true)]
async fn a_silent_backend_costs_a_bounded_wait() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let all = client(&file(dir.path(), 0o600, &binding(&at)));
    let began = tokio::time::Instant::now();
    let who = asked("codex", "next-one", Some("cow"));
    assert_eq!(all.ask(&who, &recall()).await.status, 503);
    assert!(began.elapsed() <= TURN + Duration::from_secs(1));
}
