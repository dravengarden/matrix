//! The source remains readable for linked context. The first prompt and
//! receipt for the destination are committed in the same transaction.
use super::*;
use axum::{
    Extension, Json, Router,
    http::{StatusCode, header},
    routing::post,
};
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_continuations(session TEXT PRIMARY KEY,source TEXT UNIQUE NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS service_handoffs(
      session TEXT PRIMARY KEY,active INTEGER NOT NULL,body BLOB NOT NULL,digest BLOB) STRICT;
      CREATE TABLE IF NOT EXISTS service_handoff_receipts(
      session TEXT NOT NULL,operation TEXT NOT NULL,destination TEXT NOT NULL,digest BLOB NOT NULL,body BLOB NOT NULL,
      PRIMARY KEY(session,operation)) STRICT;",
    )?;
    Ok(())
}

fn read(tx: &Transaction<'_>, s: &str) -> Result<HandoffView> {
    let raw: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM service_handoffs WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?;
    match raw {
        Some(raw) => Ok(serde_json::from_slice(&raw)?),
        None => Ok(HandoffView {
            available: vec![],
            revision: 0,
            applied: 0,
            target: None,
            machine: None,
            sources: vec![],
            operation: None,
            destination: None,
            resumed: false,
        }),
    }
}

pub(super) fn guard(tx: &Transaction<'_>, s: &str) -> Result<()> {
    ensure!(
        !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_handoffs WHERE session=? AND active=1)",
            [s],
            |r| r.get::<_, bool>(0)
        )?,
        "not accepted: finish or cancel the agent change first"
    );
    Ok(())
}

pub(super) fn accepted(tx: &Transaction<'_>, session: &str, op: &str) -> Result<bool> {
    let prior = tx
        .query_row(
            "SELECT body FROM service_handoffs WHERE session=? AND digest IS NOT NULL",
            [session],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    Ok(prior
        .map(|body| serde_json::from_slice::<HandoffView>(&body))
        .transpose()?
        .and_then(|v| v.operation)
        .as_deref()
        == Some(op))
}

fn digest(q: &Handoff) -> Result<Vec<u8>> {
    Ok(Sha256::digest(serde_json::to_vec(&(
        &q.session,
        q.revision,
        &q.operation,
        &q.text,
    ))?)
    .to_vec())
}

pub(super) fn destination(session: &str, operation: &str) -> Result<String> {
    let bytes = serde_json::to_vec(&("handoff", session, operation))?;
    Ok(format!(
        "n-{}",
        &format!("{:x}", Sha256::digest(bytes))[..32]
    ))
}

// A later Continue or Stage replaces the editor state, never an accepted send.
fn receipt(tx: &Transaction<'_>, q: &Handoff) -> Result<Option<HandoffView>> {
    let row: Option<(Vec<u8>, Vec<u8>)> = tx
        .query_row(
            "SELECT digest,body FROM service_handoff_receipts WHERE session=? AND operation=?",
            (&q.session, &q.operation),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((hash, body)) = row else {
        return Ok(None);
    };
    ensure!(hash == digest(q)?, "operation conflict");
    let v: HandoffView = serde_json::from_slice(&body)?;
    ensure!(
        v.operation == q.operation && Some(v.revision) == q.revision && v.destination.is_some(),
        "invalid receipt"
    );
    Ok(Some(v))
}

// Preserve the last pre-upgrade receipt before overwriting the editor.
fn remember(tx: &Transaction<'_>, s: &str, v: &HandoffView) -> Result<()> {
    if let Some(op) = &v.operation {
        let mut first = v.clone();
        first.resumed = false;
        tx.execute("INSERT INTO service_handoff_receipts SELECT session,?,?,digest,? FROM service_handoffs WHERE session=? AND digest IS NOT NULL ON CONFLICT(session,operation) DO NOTHING",(op,&first.destination,serde_json::to_vec(&first)?,s))?;
    }
    Ok(())
}

pub(super) fn commit(tx: &Transaction<'_>, q: &Handoff, destination: &str, now: u64) -> Result<()> {
    let mut v = read(tx, &q.session)?;
    ensure!(
        Some(v.revision) == q.revision
            && v.revision != v.applied
            && v.target == q.target
            && v.machine == q.machine
            && Some(&v.sources) == q.sources.as_ref(),
        "agent changed"
    );
    tx.execute("INSERT INTO service_continuations VALUES(?,?) ON CONFLICT(source) DO UPDATE SET session=excluded.session",(destination,&q.session))?;
    // The person chose it for this work, whichever agent goes on with it.
    if renewal::installed(tx)? {
        tx.execute("INSERT OR IGNORE INTO service_cache_choices SELECT ?,enabled FROM service_cache_choices WHERE session=?",(destination,&q.session))?;
    }
    tx.execute("INSERT INTO service_activity(session,created,changed,title) SELECT ?1,?2,?2,title FROM service_activity WHERE session=? AND title<>'' ON CONFLICT(session) DO UPDATE SET title=excluded.title",(destination,now,&q.session))?;
    v.operation = q.operation.clone();
    v.destination = Some(destination.into());
    v.applied = v.revision;
    v.target = None;
    v.machine = None;
    v.sources.clear();
    tx.execute(
        "UPDATE service_handoffs SET active=1,body=?,digest=? WHERE session=?",
        (serde_json::to_vec(&v)?, digest(q)?, &q.session),
    )?;
    tx.execute(
        "INSERT INTO service_handoff_receipts VALUES(?,?,?,?,?)",
        (
            &q.session,
            &q.operation,
            destination,
            digest(q)?,
            serde_json::to_vec(&v)?,
        ),
    )?;
    Ok(())
}

impl Joined {
    pub(super) fn describe_handoff(
        &self,
        owner: &Principal,
        reg: &Registration,
        row: &mut Summary,
    ) -> Result<()> {
        if !owner.signed_in() || reg.owner != *owner {
            return Ok(());
        }
        if self.offers.fork_target {
            row.fork_account = reg.account().map(str::to_owned);
        }
        if self.offers.session_replace {
            self.db.read_with(|tx| {
                row.continued_from = tx
                    .query_row(
                        "SELECT source FROM service_continuations WHERE session=?",
                        [&row.session],
                        |r| r.get(0),
                    )
                    .optional()?;
                let v = read(tx, &row.session)?;
                if v.revision > 0 {
                    row.handoff_version = Some(
                        3 * v.revision + u64::from(v.destination.is_some()) + u64::from(v.resumed),
                    );
                }
                row.handoff_resumed = v.resumed.then_some(true);
                Ok(())
            })?;
        }
        Ok(())
    }

    fn handoff_member(&self, s: &str, t: &ForkTarget, machine: Option<&str>) -> Result<Self> {
        ensure!(
            t.before.is_none()
                && t.tree.is_none()
                && t.linked == Some(true)
                && t.account.is_some()
                && t.provider.is_some(),
            "missing target"
        );
        let req = Request::Fork(Fork {
            tag: ForkTag::Fork,
            operation: "select".into(),
            session: String::new(),
            source: s.to_owned(),
            message: None,
            target: Some(t.clone()),
        });
        let member = self.select_account(&req)?;
        Self::check_name(t.provider.as_deref().context("missing provider")?)?;
        let project = t.project.as_ref().context("missing project")?;
        ensure!(
            Some(&member.scope) == t.account.as_ref()
                && member
                    .projects
                    .as_ref()
                    .and_then(|m| m.get(project))
                    .is_some_and(|p| Some(p.machine.as_str()) == machine),
            "different placement"
        );
        Ok(member)
    }

    fn edit_handoff(
        &self,
        owner: &Principal,
        q: &Handoff,
        order: Option<&control::Order>,
    ) -> Result<HandoffView> {
        let s = &q.session;
        let (revision, state) = self.latest(s)?;
        let source = self.registration(s)?;
        let reader = self.reader(&source);
        if let Some(t) = &q.target {
            self.handoff_member(s, t, q.machine.as_deref())?;
        }
        self.db.write_with(|tx|{
            shelved::open(tx,s)?;
            ensure!(linked::available(tx,owner,s)?,"session unavailable");
            let mut v=read(tx,s)?;
            remember(tx,s,&v)?;
            if q.action==HandoffAction::Resume {
                ensure!(v.destination.is_some() && q.revision==Some(v.revision),"no delivery");
                v.resumed=true;
                tx.execute("UPDATE service_handoffs SET active=0,body=? WHERE session=?",(serde_json::to_vec(&v)?,s))?;
                return Ok(v);
            }
            ensure!(q.revision==Some(v.revision) && (v.destination.is_none() || v.resumed),"stale revision");
            let sources=q.sources.clone().context("missing sources")?;
            ensure!(q.target.is_some() || sources.is_empty() || order.is_some(),"cannot drop sources");
            if q.target.is_none() && order.is_some() {
                linked::replace(tx,s,owner,&sources)?;
            }
            if let Some(target) = &q.target {
                if let Some(agent) = &target.agent {
                    ensure!(self.agent_profiles, "agent unavailable");
                    profiles::selected(tx, owner, &self.db.account(target.account.as_deref().context("missing account")?),
                        target.provider.as_deref().context("missing provider")?, agent)?;
                }
                Self::check_revision(tx,s,revision)?;
                // Staging records intent only. Stop and turn completion remain available.
                // store_fork still requires rest and an empty queue at actual delivery.
                if state["cursor"]["phase"] != "running" {
                    reader.check_rest(tx,s,&state["cursor"])?;
                }
                // What waits for a session's own choice is settled when that is sent.
                ensure!((order.is_some() || state["cursor"]["queue"]==json!([])) && source.project().is_some(),"session busy");
                ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM service_links WHERE session=? AND carrier IS NULL)",[s],|r|r.get::<_,bool>(0))?,"linked context pending");
                for (i,id) in sources.iter().enumerate(){
                    ensure!(!sources[..i].contains(id) && linked::available(tx,owner,id)?,"source unavailable");
                }
            }
            if q.target.is_none() && !sources.is_empty() {
                // Links alone: whatever went on elsewhere is as it was.
                v.revision+=1;
                v.applied=v.revision;
                v.target=None;v.machine=None;v.sources.clear();
                tx.execute("INSERT INTO service_handoffs VALUES(?,0,?,NULL) ON CONFLICT(session) DO UPDATE SET active=0,body=excluded.body",(s,serde_json::to_vec(&v)?))?;
                control::Order::also(order, tx, self, s)?;
                return Ok(v);
            }
            if v.resumed {
                tx.execute("DELETE FROM service_continuations WHERE source=?",[s])?;
            }
            v.revision+=1;
            if q.target.is_none(){v.applied=v.revision;}
            v.sources=sources;
            v.target=q.target.clone();
            v.machine=q.machine.clone();
            v.destination=None;v.operation=None;v.resumed=false;
            tx.execute("INSERT OR REPLACE INTO service_handoffs VALUES(?,?,?,NULL)",(s,v.target.is_some(),serde_json::to_vec(&v)?))?;
            control::Order::also(order, tx, self, s)?;
            Ok(v)
        })
    }

    pub(super) async fn handoff(
        &self,
        owner: Principal,
        mut q: Handoff,
        browser: Option<crate::http::Browser>,
        order: Option<control::Order>,
    ) -> Result<HandoffView> {
        let s = q.session.clone();
        ensure!(
            owner.signed_in() && self.registration(&s)?.owner == owner && !self.db.needs_review(),
            "session unavailable"
        );
        match q.action {
            HandoffAction::Read => return self.db.read_with(|tx| read(tx, &s)),
            HandoffAction::Resume | HandoffAction::Stage => {
                let view = self.edit_handoff(&owner, &q, order.as_ref())?;
                self.changed(&s);
                return Ok(view);
            }
            HandoffAction::Send => {}
        }
        let operation = q.operation.clone().context("missing operation")?;
        let v = self.db.read_with(|tx| {
            if let Some(first) = receipt(tx, &q)? {
                return Ok(first);
            }
            let text = q.text.as_deref().context("missing prompt")?.trim();
            ensure!(
                !text.is_empty()
                    && !text
                        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                        .starts_with('/'),
                "use an ordinary prompt"
            );
            let mut v = read(tx, &s)?;
            ensure!(q.revision == Some(v.revision), "stale revision");
            if v.destination.is_some() {
                v.resumed = false;
                ensure!(
                    tx.query_row(
                        "SELECT digest=? FROM service_handoffs WHERE session=?",
                        (digest(&q)?, &s),
                        |r| r.get::<_, bool>(0)
                    )?,
                    "operation conflict"
                );
            }
            Ok(v)
        })?;
        if v.destination.is_some() {
            return Ok(v);
        }
        let t = v.target.as_ref().context("no staged change")?;
        let member = self.handoff_member(&s, t, v.machine.as_deref())?;
        let session = destination(&s, &operation)?;
        q.sources = Some(v.sources);
        q.target = v.target.clone();
        q.machine = v.machine;
        let fork = Fork {
            tag: ForkTag::Fork,
            operation: operation.clone(),
            source: s.clone(),
            session: session.clone(),
            message: None,
            target: v.target,
        };
        let request = Request::Fork(fork.clone());
        let _submission = member
            .entering(&owner, &request)
            .map_err(|_| anyhow::anyhow!("check delivery"))?;
        let result = member
            .copy_to(owner, &fork, Some(q.clone()), browser, order)
            .await;
        if result.is_ok() {
            self.changed(&s);
        }
        let answer = self.db.read_with(|tx| receipt(tx, &q))?;
        if answer.is_none() {
            result?;
        }
        let answer = answer.context("check delivery")?;

        ensure!(
            answer.operation == Some(operation) && answer.destination == Some(session),
            "check delivery"
        );
        Ok(answer)
    }
    pub(crate) fn handoff_routes(&self, on: bool) -> Router {
        if !on || !self.offers.session_replace {
            return Router::new();
        }
        let root = self.clone();
        Router::new().route(
            "/v1/handoff",
            post(
                move |Extension(w): Extension<Caller>,
                      browser: Option<Extension<crate::http::Browser>>,
                      Json(q): Json<Handoff>| {
                    let service = root.clone();
                    async move {
                        let Caller::Person { subject } = w else {
                            return Err(shelved::Refused::from(StatusCode::FORBIDDEN));
                        };
                        let owner = Principal::Person(subject);
                        let mut v = service
                            .handoff(owner.clone(), q, browser.map(|Extension(b)| b), None)
                            .await
                            .map_err(shelved::conflict)?;
                        v.available = service
                            .db
                            .read_with(|tx| {
                                let mut out = vec![];
                                for id in &v.sources {
                                    if linked::available(tx, &owner, id)? {
                                        out.push(id.clone());
                                    }
                                }
                                Ok(out)
                            })
                            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
                        Ok(([(header::CACHE_CONTROL, "no-store")], Json(v)))
                    }
                },
            ),
        )
    }
}
