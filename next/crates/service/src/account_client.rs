//! Both local operator commands use the running service's private socket.
//! Never open a second ledger owner or accept a bearer token here.
#[path = "../account/src/generated.rs"]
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
    let view: AccountView = serde_json::from_slice(&reply)
        .map_err(|_| "account operation refused or outcome unknown, check status")?;
    println!("{}", serde_json::to_string(&view)?);
    Ok(())
}
