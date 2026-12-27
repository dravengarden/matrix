//! Disposable guest only. One Joined, Journal and dispatcher across reconnects.
#[path = "endpoint/account.rs"]
mod account;
#[path = "endpoint/api.rs"]
mod api;
use account_authority::Stream;
use actor_contract::WorkerLink;
use anyhow::{Result, ensure};
use ledger::Journal;
use machine_link::{Challenge, Channel, Error, Link, Session, Trust};
use machine_wire::{MachineEnrollRequest, MachineEnrollResponse, MachineHello, StartSession};
use serde_json::{Value, json};
use service::join::{Joined, StartGate};
use std::{
    fs,
    io::{self, BufRead},
    path::Path,
    task::{Context, Poll},
};
type Line = Link<account::Adapter>;
struct Socket;
impl Drop for Socket {
    fn drop(&mut self) {
        println!("closed socket");
    }
}
impl Stream for Socket {
    fn poll_write(&mut self, _: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        self.control(std::str::from_utf8(data).unwrap()).unwrap();
        Poll::Ready(Ok(data.len()))
    }
}

struct Guest;
impl Trust for Guest {
    fn enroll(&mut self, _: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error> {
        Err(Error::Untrusted)
    }
    // Only the private guest peer. No enrollment or real credentials here.
    fn verify(&mut self, c: &Challenge, h: &MachineHello) -> bool {
        h.machine_id == "node" && h.challenge_id.as_ref() == Some(&c.id) && h.browser.is_none()
    }
}

impl Channel for Socket {
    fn control(&mut self, text: &str) -> Result<(), Error> {
        println!("send {text}");
        Ok(())
    }
}

fn session(worker: Option<String>) -> Session {
    Session {
        account: "fixture".into(),
        epoch: 1,
        worker,
        launch: StartSession {
            session_id: "n-test".into(),
            provider: "fixture".into(),
            provider_version: "1".into(),
            provider_generation_digest: format!("sha256:{}", "a".repeat(64)),
            generation: "fixture".into(),
            cwd: "/run/user/1000/story/workspace".into(),
            ..Default::default()
        },
    }
}

async fn inspect(db: &Journal, service: &Joined, link: &Line) -> Result<Value> {
    let list = api::call(service, json!({"tag":"list"})).await?;
    let items = if db.item("session:n-test", "command:one")?.is_some() {
        api::call(service, json!({"tag":"history","session":"n-test"})).await?["items"].clone()
    } else {
        json!([])
    };
    let events = if db.read_with(|tx| {
        Ok(transcript::Stream::new("n-test", "epoch")?
            .position(tx)?
            .received)
    })? > 0
    {
        link.follow("n-test", "")
            .await
            .unwrap()
            .events
            .into_iter()
            .map(|e| serde_json::from_str::<Value>(&e.payload).unwrap()["frame"]["event"].clone())
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    let attempts=db.read_with(|tx|{
        let mut stmt=tx.prepare("SELECT attempt_id,action FROM attempts JOIN link_targets ON id=attempt_id ORDER BY number")?;
        let mut rows=stmt.query([])?;
        let mut out=vec![];
        while let Some(row)=rows.next()?{
            let action:Value=serde_json::from_slice(&row.get::<_,Vec<u8>>(1)?)?;
            out.push(json!([row.get::<_,String>(0)?,action]));
        }
        Ok(out)
    })?;
    Ok(json!({"sessions":list["sessions"],"items":items,"events":events,"attempts":attempts}))
}

async fn drive(db: &Journal, service: &Joined, link: &Line) -> Result<()> {
    let (mut conn, mut serial) = (None, 0);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    while let Some(line) = rx.recv().await {
        match line.as_str() {
            "open" => {
                serial += 1;
                conn = Some(
                    link.connect(
                        Socket,
                        Challenge {
                            id: format!("challenge-{serial}"),
                            nonce: format!("nonce-{serial}"),
                            expires_at_ms: 4_000_000_000_000,
                        },
                        0,
                    )
                    .unwrap(),
                );
            }
            "disconnect" => link.disconnect(conn.take().unwrap()).unwrap(),
            "inspect" => {
                println!("state {}", inspect(db, service, link).await?);
                continue;
            }
            _ if line.starts_with("call ") => {
                let result = api::call(service, serde_json::from_str(&line[5..])?).await?;
                println!("answer {result}");
                continue;
            }
            _ => {
                let input: Value = serde_json::from_str(&line)?;
                let frame = &input["frame"];
                if frame["type"] == "welcome" || frame["type"] == "snapshot" {
                    let worker = if frame["type"] == "welcome" {
                        &frame["workers"][0]
                    } else {
                        &frame["worker"]
                    };
                    if worker["worker_epoch"] == "epoch" {
                        link.bind(session(Some("epoch".into()))).unwrap();
                    }
                }
                link.receive(conn.unwrap(), &line, 1).unwrap();
                if frame["type"] == "welcome" {
                    service.wake_dispatch();
                }
            }
        }
        println!("ok -");
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    ensure!(
        Path::new("/run/real-program-guest").is_file()
            && std::env::current_dir()?.starts_with("/run/user/1000/story"),
        "guest only"
    );
    let path = Path::new("journal");
    let witness = Path::new("witness");
    let db = if path.exists() {
        fs::write("reopened", [])?;
        Journal::open(path, witness)?
    } else {
        Journal::create(path, witness)?
    };
    ensure!(!db.needs_review(), "unexpected review");
    Joined::install_events(&db)?;
    let service = Joined::new(db.clone(), api::catalog().await?, "fixture".into())
        .with_clock(|| 0)
        .with_admission(|_| StartGate::Open);
    let adapter = account::adapter(db.clone(), service.clone(), machine_fake::Store::default());
    let link = Link::new("node".into(), adapter, Guest);
    if !db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM link_views WHERE session='n-test')",
            [],
            |r| r.get::<_, bool>(0),
        )?)
    })? {
        link.bind(session(None)).unwrap();
    }
    let (_stop, rx) = tokio::sync::watch::channel(false);
    tokio::try_join!(
        service.dispatch_until(&link, rx),
        drive(&db, &service, &link)
    )?;
    Ok(())
}
