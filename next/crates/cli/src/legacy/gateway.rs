//! Use the same per-worker socket and bounded frame as managed_calls/cli.rs.
//! A failed exchange never repeats an effect or falls back to the owner.
use clock::timeout;
use rustix::{
    fs::{Mode, OFlags, open},
    process::geteuid,
};
use serde_json::{Value, json};
use std::{io::Read, os::unix::fs::MetadataExt, path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

pub(super) type Reply = Result<Value, String>;
fn context(path: &Path) -> Option<Value> {
    if !path.is_absolute() {
        return None;
    }
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let file = std::fs::File::from(fd);
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.mode() & 0o077 != 0
        || meta.uid() != geteuid().as_raw()
        || meta.len() > 8192
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 8192 {
        return None;
    }
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    let grant = data["capability"].as_str()?;
    (data["schema"] == 1
        && Path::new(data["socket"].as_str()?).is_absolute()
        && grant.len() == 64
        && grant
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then_some(data)
}
pub(super) async fn invoke(action: &str, arguments: Value, operation: Option<&str>) -> Reply {
    let path = std::env::var_os("MATRIX_CALL_CONTEXT")
        .or_else(|| std::env::var_os("COWBOY_CALL_CONTEXT"))
        .ok_or("context_unavailable")?;
    exchange(Path::new(&path), action, arguments, operation).await
}
async fn exchange(path: &Path, action: &str, arguments: Value, operation: Option<&str>) -> Reply {
    let data = context(path).ok_or("invalid_context")?;
    let mut stream = timeout(
        Duration::from_secs(5),
        UnixStream::connect(data["socket"].as_str().ok_or("invalid_context")?),
    )
    .await
    .map_err(|_| "gateway_unavailable")?
    .map_err(|_| "gateway_unavailable")?;
    if stream.peer_cred().map_err(|_| "gateway_unavailable")?.uid() != geteuid().as_raw() {
        return Err("gateway_unavailable".into());
    }
    let mut body = json!({"kind":"agent_invoke","action":action,"arguments":arguments});
    if let Some(op) = operation {
        body["operation"] = json!(op);
    }
    let mut frame =
        serde_json::to_vec(&json!({"schema":1,"capability":data["capability"],"action":body}))
            .map_err(|_| "invalid_request")?;
    frame.push(b'\n');
    timeout(Duration::from_secs(75), async {
        stream.write_all(&frame).await.ok()?;
        let mut buf = Vec::new();
        BufReader::new(stream.take(4194305))
            .read_until(b'\n', &mut buf)
            .await
            .ok()?;
        if buf.last() != Some(&b'\n') || buf.len() > 4194304 {
            return None;
        }
        let reply: Value = serde_json::from_slice(&buf).ok()?;
        (reply["schema"] == 1 && matches!(reply["state"].as_str(), Some("ok" | "error")))
            .then_some(reply)
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| "outcome_unknown; check the original operation".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[tokio::test]
    async fn private_gateway_receives_one_frame_and_no_retry_after_lost_reply() {
        let dir = std::env::temp_dir().join(format!("matrix-cli-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let socket = dir.join("s");
        let context_file = dir.join("context");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        std::fs::write(
            &context_file,
            json!({"schema":1,"capability":"a".repeat(64),"socket":socket}).to_string(),
        )
        .unwrap();
        std::fs::set_permissions(&context_file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(context(&context_file).is_none());
        std::fs::set_permissions(&context_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut line = String::new();
            BufReader::new(stream).read_line(&mut line).await.unwrap();
            let frame: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(frame["action"]["operation"], "op");
            assert_eq!(frame["action"]["kind"], "agent_invoke");
            assert!(
                timeout(Duration::from_millis(75), listener.accept())
                    .await
                    .is_err()
            );
        });
        let result = exchange(&context_file, "control.apply", json!({}), Some("op")).await;
        assert!(result.unwrap_err().starts_with("outcome_unknown"));
        server.await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
