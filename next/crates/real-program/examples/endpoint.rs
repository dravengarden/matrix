//! Disposable guest test endpoint. The harness owns the WebSocket and cuts
//! this process on either side of an atomic file replacement.

use account_authority::{Authority, Signal, Stream};
use actor_contract::{AnswerPermission, AnswerPermissionTag, Attempt, Outcome, WorkerLink};
use machine_fake::Store;
use machine_link::{
    Action, Admission, Challenge, Channel, Error, Gate, History, Ledger, Link, Request, Session,
    Trust,
};
use machine_wire::{MachineEnrollRequest, MachineEnrollResponse, MachineHello, StartSession};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    fs, io,
    path::Path,
    task::{Context, Poll},
};

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(future)
}

#[path = "endpoint/account.rs"]
mod account;
#[derive(Clone)]
struct Disk(Store, Arc<Authority<account::File, account::Time>>);
impl Gate for Guest {
    fn valid(&self) -> bool {
        true
    }
}
impl Stream for Guest {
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

fn checkpoint(stage: &str, rev: u64) {
    println!("{stage} {rev}");
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line, "continue\n");
}

impl Channel for Guest {
    fn control(&mut self, text: &str) -> Result<(), Error> {
        println!("send {text}");
        Ok(())
    }
}

fn request(i: usize) -> Request {
    let (id, action) = match i {
        1 => ("create", Action::Start),
        2 => ("first", Action::Prompt("one".into())),
        3 => (
            "approve",
            Action::Permission {
                answer: "answer".into(),
                request: "ask".into(),
                option: "yes".into(),
            },
        ),
        4 => ("second", Action::Prompt("two".into())),
        5 => ("stop", Action::Cancel),
        _ => panic!("bad operation"),
    };
    Request {
        attempt: Attempt {
            attempt_id: id.into(),
            session: "n-test".into(),
            epoch: 1,
            number: i as u64,
        },
        action,
    }
}

impl Ledger for Disk {
    type Guard = Guest;
    type Accounts = account::File;
    type Time = account::Time;
    fn authority(&self) -> Arc<Authority<Self::Accounts, Self::Time>> {
        self.1.clone()
    }
    fn accounts(&self, machine: &str) -> Result<Vec<String>, Error> {
        self.0.accounts(machine)
    }
    fn admission(&self, req: &Request) -> Result<Admission, Error> {
        self.0.admission(req)
    }
    fn refusal(
        &self,
        machine: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Option<(String, Signal)>, Error> {
        self.0.refusal(machine, frame)
    }
    fn load(&self) -> Result<History, Error> {
        match fs::read("history") {
            Ok(data) => serde_json::from_slice(&data).map_err(|_| Error::Storage),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(History::default()),
            _ => Err(Error::Storage),
        }
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        use std::io::Write;
        let mut log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("observations")
            .map_err(|_| Error::Storage)?;
        writeln!(log, "{raw}").map_err(|_| Error::Storage)
    }
    fn commit(&mut self, next: &History, req: Option<&Request>) -> Result<Guest, Error> {
        let rev = next.revision();
        assert_eq!(self.load()?.revision() + 1, rev);
        if let Some(r) = req {
            assert!(request(r.attempt.number as usize) == *r);
            assert!(next.request(&r.attempt.attempt_id) == Some(r));
        }
        fs::write("pending", serde_json::to_vec(next).unwrap()).unwrap();
        checkpoint("before", rev);
        fs::rename("pending", "history").unwrap();
        checkpoint("after", rev);
        Ok(Guest)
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

fn issue(link: &Link<Disk>, i: usize) {
    let Request { attempt, action } = request(i);
    match action {
        Action::Start => run(link.start(&attempt)),
        Action::Prompt(text) => run(link.write(&attempt, &text)),
        Action::Permission {
            answer,
            request,
            option,
        } => run(link.answer(&AnswerPermission {
            tag: AnswerPermissionTag::AnswerPermission,
            attempt,
            answer_id: answer,
            request_id: request,
            option_id: option,
        })),
        Action::Cancel => run(link.stop(&attempt)),
        _ => unreachable!(),
    };
}

fn enqueue(events: &[Value]) {
    let state = real_program::enqueue(events);
    fs::write("incoming", serde_json::to_vec(&state).unwrap()).unwrap();
    checkpoint("before", 0);
    fs::rename("incoming", "queued").unwrap();
    checkpoint("after", 0);
}

fn release(events: &[Value], stopped: bool) -> Option<String> {
    let state = serde_json::from_slice(&fs::read("queued").unwrap()).unwrap();
    real_program::release(
        if stopped {
            real_program::stop(state)
        } else {
            state
        },
        events,
    )
}

fn inspect(disk: &Disk, link: &Link<Disk>) -> Value {
    let state = disk.load().unwrap();
    let mut visible = vec![];
    for i in 1..=5 {
        let r = request(i);
        let id = &r.attempt.attempt_id;
        if let Some(saved) = state.request(id) {
            assert!(*saved == r);
            visible.push(json!([
                id,
                match state.outcome(id) {
                    Outcome::Written(_) => "written",
                    Outcome::NotWritten(_) => "refused",
                    Outcome::Unknown(_) => "unknown",
                }
            ]));
        }
    }
    let events = if state.revision() == 0 {
        vec![]
    } else {
        run(link.follow("n-test", ""))
            .unwrap()
            .events
            .into_iter()
            .map(|e| serde_json::from_str::<Value>(&e.payload).unwrap()["frame"]["event"].clone())
            .collect()
    };
    let queued = if Path::new("queued").exists() && state.request("second").is_none() {
        let cursor: Value = serde_json::from_slice(&fs::read("queued").unwrap()).unwrap();
        cursor["queue"].clone()
    } else {
        json!([])
    };
    json!({"revision":state.revision(),"attempts":visible,"events":events,"queued":queued})
}

fn main() {
    assert!(Path::new("/run/real-program-guest").is_file());
    assert!(
        std::env::current_dir()
            .unwrap()
            .starts_with("/run/user/1000/story")
    );
    let store = Store::default();
    let disk = Disk(store, Arc::new(account::open()));
    let link = Link::new("node".into(), disk.clone(), Guest);
    let mut connection = None;
    loop {
        let mut line = String::new();
        if io::stdin().read_line(&mut line).unwrap() == 0 {
            return;
        }
        match line.trim_end() {
            "open" => {
                connection = Some(
                    link.connect(
                        Guest,
                        Challenge {
                            id: "fixture".into(),
                            nonce: "nonce".into(),
                            expires_at_ms: 4_000_000_000_000,
                        },
                        0,
                    )
                    .unwrap(),
                );
            }
            "disconnect" => link.disconnect(connection.take().unwrap()).unwrap(),
            "create" => {
                if disk.load().unwrap().revision() == 0 {
                    link.bind(session(None)).unwrap();
                }
                issue(&link, 1);
            }
            "bind" => link.bind(session(Some("epoch".into()))).unwrap(),
            "first" => issue(&link, 2),
            "approve" => issue(&link, 3),
            "queue" => enqueue(inspect(&disk, &link)["events"].as_array().unwrap()),
            "drain" => {
                if let Some(text) = release(
                    inspect(&disk, &link)["events"].as_array().unwrap(),
                    disk.load().unwrap().request("stop").is_some(),
                ) {
                    run(link.write(&request(4).attempt, &text));
                }
            }
            "stop" => issue(&link, 5),
            "duplicates" => {
                for i in 1..=5 {
                    if disk
                        .load()
                        .unwrap()
                        .request(&request(i).attempt.attempt_id)
                        .is_some()
                    {
                        issue(&link, i);
                    }
                }
            }
            "inspect" => {}
            text => link.receive(connection.unwrap(), text, 1).unwrap(),
        }
        println!("state {}", inspect(&disk, &link));
    }
}
