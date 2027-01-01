//! Both local operator commands use the running service's private socket.
//! Never open a second ledger owner or accept a bearer token here.
#[path = "account.rs"]
pub mod generated;
use generated::{AccountCommand, AccountView};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

pub const PERSON_REQUIRED: &[u8] = b"sign-in required";

pub fn account(
    socket: &Path,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let body = match args.as_slice() {
        ["status"] => json!({"tag":"status"}),
        ["open", n, proof] => json!({"tag":"open","number":n.parse::<u64>()?,"approval":proof}),
        ["adopt", account, generation, id] => json!({"tag":"adopt","account_id":account,"generation":generation.parse::<u64>()?,"request_id":id}),
        ["login", id] => json!({"tag":"begin_login","operation":id}),
        ["login-status"] => json!({"tag":"login_status"}),
        ["login-status", id] => json!({"tag":"login_status","request_id":id}),
        ["login-cancel", id] => json!({"tag":"cancel_login","request_id":id}),
        ["login-code", id] => {
            let mut code = String::new();
            std::io::stdin().take(514).read_to_string(&mut code).map_err(|_|"invalid code")?;
            if code.len()>513 {return Err("invalid code".into())}
            json!({"tag":"submit_login_code","request_id":id,"code":code.trim_end()})
        },
        ["release", id, reason] => json!({"tag":"release","id":id,"reason":reason}),
        ["handover", n, step] => json!({"tag":"handover","number":n.parse::<u64>()?,"step":step}),
        ["brake-seen"] => json!({"tag":"brake_seen"}),
        _ => return Err("expected status | open NUMBER APPROVAL | adopt UUID GENERATION REQUEST | login OPERATION | login-status [ID] | login-cancel ID | login-code ID | release ID REASON | handover NUMBER STEP_JSON | brake-seen".into()),
    };
    let cmd: AccountCommand =
        serde_json::from_value(body).map_err(|_| "invalid account request")?;
    let mut stream = UnixStream::connect(socket)?;
    let limit = Some(Duration::from_secs(5));
    stream.set_read_timeout(limit)?;
    stream.set_write_timeout(limit)?;
    stream.write_all(&serde_json::to_vec(&cmd)?)?;
    stream.shutdown(Shutdown::Write)?;
    let mut reply = Vec::new();
    stream
        .take(crate::MAX_RESPONSE as u64 + 1)
        .read_to_end(&mut reply)?;
    if reply == PERSON_REQUIRED {
        return Err("not accepted: signed-in person required".into());
    }
    let view: AccountView = serde_json::from_slice(&reply)
        .map_err(|_| "account operation refused or outcome unknown, check status")?;
    println!("{}", serde_json::to_string(&view)?);
    Ok(())
}

#[test]
fn local_release_reports_a_definite_person_only_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("account.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let command: AccountCommand = serde_json::from_reader(&mut stream).unwrap();
        assert!(matches!(command, AccountCommand::ReleaseHold(_)));
        stream.write_all(PERSON_REQUIRED).unwrap();
    });
    let error = account(&socket, &["release".into(), "1".into(), "hold".into()]).unwrap_err();
    peer.join().unwrap();
    assert_eq!(error.to_string(), "not accepted: signed-in person required");
}

#[test]
fn a_submitted_key_is_never_printed() {
    let key = "synthetic-key-never-a-real-one";
    let text = json!({"tag":"submit_login_code","request_id":"first","code":key}).to_string();
    let command: AccountCommand = serde_json::from_str(&text).unwrap();
    for shown in [format!("{command:?}"), format!("{command:#?}")] {
        assert!(!shown.contains(key) && shown.contains("first"), "{shown}");
    }
    assert!(serde_json::to_string(&command).unwrap().contains(key));
}
