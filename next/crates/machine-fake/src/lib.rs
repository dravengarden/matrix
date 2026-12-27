//! Scripted text transport. Receipt storage outlives both endpoints. No sockets,
//! clocks, external accounts or credentials are used.
use machine_link::{Challenge, Channel, Connection, Error, History, Ledger, Link, Request, Trust};
use machine_wire::{MachineEnrollRequest, MachineEnrollResponse, MachineHello};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Durable {
    history: History,
    committed: Vec<Request>,
    lost: Vec<String>,
    fail: Option<Edge>,
    leased: bool,
    enrolled: bool,
    used: BTreeSet<String>,
}

#[derive(Clone, Default)]
pub struct Store(Arc<Mutex<Durable>>);

impl Store {
    /// The caller role in tests. The link cannot mint a committed attempt.
    pub fn approve(&self, mut request: Request) -> actor_contract::Attempt {
        let mut stored = self.0.lock().unwrap();
        request.attempt.number = stored.committed.len() as u64 + 1;
        let attempt = request.attempt.clone();
        stored.committed.push(request);
        attempt
    }
    pub fn fail_commit(&self, edge: Edge) {
        self.0.lock().unwrap().fail = Some(edge);
    }
    pub fn kept(&self) -> Vec<String> {
        self.0.lock().unwrap().lost.clone()
    }
    pub fn leased(&self) -> bool {
        self.0.lock().unwrap().leased
    }
    pub fn link(&self) -> Link<Store> {
        Link::new("node".into(), self.clone(), self.clone())
    }
}

pub struct Guard(Store);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().leased = false;
    }
}

impl Ledger for Store {
    type Guard = Guard;
    fn load(&self) -> Result<History, Error> {
        Ok(self.0.lock().unwrap().history.clone())
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        self.0.lock().unwrap().lost.push(raw.into());
        Ok(())
    }
    fn commit(&mut self, next: &History, request: Option<&Request>) -> Result<Guard, Error> {
        let mut d = self.0.lock().unwrap();
        let fail = d.fail.take();
        if fail == Some(Edge::Before) || d.leased || d.history.revision() + 1 != next.revision() {
            return Err(Error::Storage);
        }
        if let Some(req) = request
            && !d.committed.contains(req)
        {
            return Err(Error::Untrusted);
        }
        let bytes = serde_json::to_vec(next).map_err(|_| Error::Storage)?;
        d.history = serde_json::from_slice(&bytes).map_err(|_| Error::Storage)?;
        if fail == Some(Edge::After) {
            return Err(Error::Storage);
        }
        d.leased = request.is_some();
        Ok(Guard(self.clone()))
    }
}

impl Trust for Store {
    fn enroll(&mut self, req: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error> {
        let mut d = self.0.lock().unwrap();
        if req.token != "ticket" || d.enrolled {
            return Err(Error::Untrusted);
        }
        d.enrolled = true;
        Ok(MachineEnrollResponse {
            service_id: "service".into(),
            machine_id: "node".into(),
            display_name: "fixture".into(),
            fingerprint: "test".into(),
        })
    }
    fn verify(&mut self, challenge: &Challenge, hello: &MachineHello) -> bool {
        let mut d = self.0.lock().unwrap();
        d.enrolled
            && hello.challenge_signature == Some(format!("fake-{}", challenge.nonce))
            && d.used.insert(challenge.id.clone())
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Edge {
    Before,
    After,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Default)]
struct Trace {
    cut: Option<(usize, Edge)>,
    closed: bool,
    count: usize,
    frames: Vec<(Direction, String)>,
}

impl Trace {
    fn cross(&mut self, d: Direction, text: &str) -> Result<bool, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.count += 1;
        if self.cut == Some((self.count, Edge::Before)) {
            self.closed = true;
            return Err(Error::Closed);
        }
        self.frames.push((d, text.into()));
        self.closed = self.cut == Some((self.count, Edge::After));
        Ok(self.closed)
    }
}

#[derive(Clone)]
pub struct Machine {
    trace: Arc<Mutex<Trace>>,
    store: Store,
}

impl Machine {
    pub fn new(store: &Store, cut: Option<(usize, Edge)>) -> Self {
        Self {
            store: store.clone(),
            trace: Arc::new(Mutex::new(Trace {
                cut,
                ..Trace::default()
            })),
        }
    }
    pub fn frames(&self) -> Vec<(Direction, String)> {
        self.trace.lock().unwrap().frames.clone()
    }
    pub fn sent(&self) -> Vec<Value> {
        self.frames()
            .into_iter()
            .filter(|(d, _)| *d == Direction::Outgoing)
            .map(|(_, t)| serde_json::from_str(&t).unwrap())
            .collect()
    }
    pub fn commands(&self) -> Vec<Value> {
        self.sent()
            .into_iter()
            .filter(|v| v["frame"]["type"] == "core_command")
            .map(|v| v["frame"]["command"].clone())
            .collect()
    }
    pub fn deliver(
        &self,
        link: &Link<Store>,
        conn: Connection,
        text: &str,
        now: i64,
    ) -> Result<(), Error> {
        let cut = self.trace.lock().unwrap().cross(Direction::Incoming, text);
        let result = match cut {
            Ok(_) => link.receive(conn, text, now),
            Err(error) => Err(error),
        };
        if cut != Ok(false) {
            let _ = link.disconnect(conn);
            return Err(Error::Closed);
        }
        result
    }
    /// Indices are the delivery order. Omit, delay, duplicate or reverse any
    /// recorded input without changing its contents.
    pub fn play(
        &self,
        link: &Link<Store>,
        conn: Connection,
        frames: &[&str],
        order: &[usize],
        now: i64,
    ) -> Result<(), Error> {
        for index in order {
            self.deliver(link, conn, frames.get(*index).ok_or(Error::Protocol)?, now)?;
        }
        Ok(())
    }
}

impl Channel for Machine {
    fn send(&mut self, text: &str) -> Result<(), Error> {
        let value: Value = serde_json::from_str(text).map_err(|_| Error::Protocol)?;
        if value["frame"]["type"] == "core_command" {
            assert!(self.store.leased());
        }
        if self
            .trace
            .lock()
            .unwrap()
            .cross(Direction::Outgoing, text)?
        {
            return Err(Error::Closed);
        }
        Ok(())
    }
}
