//! Local release operator only. One short lease, no durable switch and no
//! administrative operation on the public listener. Dropping the lease unblocks
//! the same service. Machine input and acknowledgements continue throughout.
use super::*;
use axum::middleware::{self, Next};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{FileTypeExt, PermissionsExt},
    path::Path,
};
use tokio::{
    io::AsyncWriteExt,
    net::{UnixListener, UnixStream},
};

impl Machines {
    pub(in crate::host) fn fence(
        self: &Arc<Self>,
        ledger: &Path,
        app: Router,
        login: signin::SignIn,
    ) -> Result<Router> {
        let path = ledger
            .parent()
            .context("missing state directory")?
            .join("rolling.sock");
        if let Ok(meta) = path.symlink_metadata() {
            ensure!(
                meta.file_type().is_socket()
                    && matches!(
                        std::os::unix::net::UnixStream::connect(&path),
                        Err(e) if e.kind()==io::ErrorKind::ConnectionRefused
                    ),
                "release socket occupied"
            );
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let service = self.clone();
        let mut stop = self.stop.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _=stop.changed()=>return,
                    result=listener.accept()=>{
                        let Ok((mut client,_))=result else {return};
                        let _=service.inspect(&mut client,&login).await;
                    }
                }
            }
        });
        let service = self.clone();
        Ok(
            app.layer(middleware::from_fn(move |req: Request, next: Next| {
                let peers = service.clone();
                async move {
                    if req.uri().path() == "/healthz" {
                        return next.run(req).await;
                    }
                    let mut stop = peers.stop.clone();
                    let _permit = tokio::select! {
                        biased;
                        _=stop.changed()=>return StatusCode::SERVICE_UNAVAILABLE.into_response(),
                        lock=peers.outgoing.read()=>lock,
                    };
                    next.run(req).await
                }
            })),
        )
    }

    async fn inspect(
        self: &Arc<Self>,
        client: &mut UnixStream,
        login: &signin::SignIn,
    ) -> Result<()> {
        ensure!(client.peer_cred()?.uid() == 0, "operator required");
        let mode = timeout(Duration::from_secs(1), client.read_u8()).await??;
        ensure!(matches!(mode, b'H' | b'S'), "unknown inspection");
        let mut stop = self.stop.clone();
        let _hold = if mode == b'H' {
            Some(tokio::select! {
                _=stop.changed()=>return Ok(()),
                result=timeout(Duration::from_secs(2),self.outgoing.write())=>result?,
            })
        } else {
            None
        };
        let service = self.clone();
        let login = login.clone();
        let state = timeout(
            Duration::from_secs(1),
            spawn_blocking(move || service.report(login.pending_signin())),
        )
        .await???;
        let mut bytes = serde_json::to_vec(&state)?;
        ensure!(bytes.len() < 1024 * 1024, "report too large");
        bytes.push(b'\n');
        timeout(Duration::from_secs(1), client.write_all(&bytes)).await??;
        if mode == b'H' {
            tokio::select! {
                _=stop.changed()=>{},
                _=timeout(Duration::from_secs(8),client.read_u8())=>{},
            }
        }
        Ok(())
    }

    fn report(&self, browser_login: bool) -> Result<Value> {
        ensure!(!self.db.needs_review(), "ledger unavailable");
        let mut workers = Vec::new();
        let mut online = Vec::new();
        let mut stable = true;
        let mut away = Vec::new();
        let mut blocked = Vec::new();
        for (id, peer) in &self.peers {
            let state = peer.presence.lock().unwrap();
            if peer
                .routes
                .iter()
                .filter_map(Route::login)
                .any(|l| l.exchanging())
            {
                blocked.push("credential exchange");
            }
            if state.active.is_none() || state.away.is_some() {
                away.push(id);
                continue;
            }
            online.push(id);
            // Machine resets its reconnect delay after a full 30 seconds.
            stable &= state
                .stable_since
                .is_some_and(|s| s.elapsed() >= Duration::from_secs(31));
            if !state.preparing.is_empty()
                || state.translation.is_some()
                || peer.link.gateway_writing()
            {
                blocked.push("machine work");
            }
            let Ok(rows) = peer.link.rolling_workers() else {
                blocked.push("snapshot or command pending");
                continue;
            };
            for w in rows {
                workers.push(json!({"machine":id,"session":w.session_id,"worker":w.worker_epoch,
                    "generation":w.generation,"seq":w.last_runtime_seq,"approvals":w.pending_permissions}));
            }
        }
        self.db.read_with(|tx| {
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM attempts WHERE outcome IS NULL)",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                blocked.push("worker write");
            }
            if pending_login(tx, now())? {
                blocked.push("provider sign-in");
            }
            let mut runs = tx.prepare("SELECT session,worker FROM service_runs WHERE exited=0")?;
            let mut rows = runs.query([])?;
            while let Some(row) = rows.next()? {
                let session = row.get::<_, String>(0)?;
                let worker = row.get::<_, Option<String>>(1)?;
                if !workers
                    .iter()
                    .any(|w| w["session"] == session && w["worker"].as_str() == worker.as_deref())
                {
                    blocked.push("unconfirmed worker");
                    break;
                }
            }
            Ok(())
        })?;
        if browser_login {
            blocked.push("browser sign-in");
        }
        if self.shared.iter().any(|s| s.wiping()) {
            blocked.push("credential wipe");
        }
        Ok(
            json!({"version":1,"pid":std::process::id(),"stable":stable,"online":online,"away":away,
            "workers":workers,"blocked":blocked}),
        )
    }
}

// Keep the same window as login::view and the operator's quiet.py.
// Expiry never changes the stored outcome of a login.
fn pending_login(db: &rusqlite::Connection, time: u64) -> rusqlite::Result<bool> {
    if !db.table_exists(None, "native_logins")? {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM native_logins WHERE state IN ('sending','sent') AND created > ?)",
        [i64::try_from(time).unwrap_or(i64::MAX) - 900_000],
        |r| r.get(0),
    )
}

#[test]
fn abandoned_login_stops_blocking_at_fifteen_minutes() -> Result<()> {
    let db = rusqlite::Connection::open_in_memory()?;
    assert!(!pending_login(&db, 1)?);
    db.execute_batch("CREATE TABLE native_logins(state TEXT,created INTEGER NOT NULL)")?;
    for state in ["sending", "sent", "completed"] {
        db.execute("DELETE FROM native_logins", [])?;
        db.execute("INSERT INTO native_logins VALUES(?,100)", [state])?;
        assert_eq!(pending_login(&db, 900_099)?, state != "completed");
        assert!(!pending_login(&db, 900_100)?);
    }
    Ok(())
}
