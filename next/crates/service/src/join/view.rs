use super::*;
use a::Outcome;
use ledger::Status;

fn unknown(session: &str, id: &str) -> Unknown {
    Unknown {
        tag: UnknownTag::Unknown,
        attempt_id: id.into(),
        link: format!("/sessions/{session}"),
    }
}
fn waiting(reason: Wait) -> Visible {
    Visible::Waiting(Waiting {
        tag: WaitingTag::Waiting,
        reason,
    })
}
fn can_read(owner: &Principal, reg: &Registration) -> bool {
    owner == &reg.owner || matches!(owner, Principal::Person(_))
}

impl Joined {
    pub(super) fn summary(&self, session: &str, reg: &Registration) -> Result<Summary> {
        let first = self.db.read(&key(session), Some(1))?;
        let start = match first {
            None => Start::Pending(Pending {
                tag: PendingTag::Waiting,
                reason: "waiting for admission".into(),
            }),
            Some(t) => match t.proposal.effects.first() {
                None => Start::Held(Held {
                    tag: HeldTag::Held,
                    reason: t
                        .proposal
                        .log
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "held".into()),
                }),
                Some(e) => match self.db.attempt(&e.effect_id)? {
                    Some((_, _, Some(Outcome::Written(_)))) => Start::Ready(Ready {
                        tag: ReadyTag::Ready,
                    }),
                    Some((_, _, Some(Outcome::NotWritten(n)))) => Start::Refused(Refused {
                        tag: RefusedTag::Refused,
                        reason: n.proof,
                    }),
                    Some(_) => Start::Unknown(unknown(session, &e.effect_id)),
                    None => Start::Starting(Starting {
                        tag: StartingTag::Starting,
                        attempt_id: e.effect_id.clone(),
                    }),
                },
            },
        };
        Ok(Summary {
            session: session.into(),
            provider: reg.provider.clone(),
            start,
        })
    }

    fn visible(&self, session: &str, status: Status, state: &Value) -> Result<Visible> {
        let unavailable = |s: &str| {
            waiting(Wait::Unavailable(Unavailable {
                tag: UnavailableTag::Unavailable,
                reason: s.into(),
            }))
        };
        Ok(match status {
            Status::Waiting | Status::Evaluated(_)
                if state.is_null() || self.catalog.pin("session").is_err() =>
            {
                unavailable("session Pack unavailable")
            }
            Status::Waiting | Status::Evaluated(_) if state["cursor"]["stopped"] == true => {
                unavailable("stopped, waiting for a person to resume")
            }
            Status::Waiting | Status::Evaluated(_) => waiting(Wait::Queued(Queued {
                tag: QueuedTag::Queued,
            })),
            Status::Held(reason) => Visible::Held(Held {
                tag: HeldTag::Held,
                reason: reason.trim().chars().take(512).collect(),
            }),
            Status::Possible(attempt) => Visible::Sending(Sending {
                tag: SendingTag::Sending,
                attempt_id: attempt.attempt_id,
            }),
            Status::Recorded(attempt, Outcome::Unknown(_)) => {
                Visible::Unknown(unknown(session, &attempt.attempt_id))
            }
            Status::Recorded(_, Outcome::NotWritten(n)) => Visible::Kept(Kept {
                tag: KeptTag::Kept,
                reason: n.proof,
            }),
            Status::Recorded(attempt, Outcome::Written(_)) => {
                let id = attempt.attempt_id;
                let ended = self.db.read_with(|tx| {
                    Ok(tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM service_end WHERE session=? AND attempt=?)",
                        (session, &id),
                        |r| r.get::<_, bool>(0),
                    )?)
                })?;
                if ended {
                    return Ok(Visible::Ended(Ended {
                        tag: EndedTag::Ended,
                        reason: "worker ended the turn without a reply".into(),
                    }));
                }
                let open = state["decisions"].as_array().and_then(|all| {
                    all.iter().find(|d| {
                        (d["closed"].is_null() || d["closed"] == false)
                            && d["answer_id"].is_null()
                            && d["question"]["source"]["attempt_id"] == id
                    })
                });
                let approval=open.and_then(|d|{
                    let q=&d["question"];
                    serde_json::from_value(json!({"tag":"approval","epoch":q["source"]["epoch"],"sequence":q["source"]["sequence"],"request":q["request"],"question":q["text"],"options":q["options"]})).ok()
                });
                Visible::Running(Running {
                    tag: RunningTag::Running,
                    approval,
                })
            }
        })
    }

    pub(super) fn prompt_status(&self, session: &str, id: &str) -> Result<Status> {
        let effect: Option<String> = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT attempt FROM service_ops WHERE session=? AND id=?",
                (session, id),
                |row| row.get(0),
            )?)
        })?;
        if let Some(effect) = effect
            && let Some((scope, attempt, result)) = self.db.attempt(&effect)?
        {
            ensure!(
                scope == self.scope && attempt.session == session,
                "wrong scope"
            );
            return Ok(match result {
                Some(o) => Status::Recorded(attempt, o),
                None => Status::Possible(attempt),
            });
        }
        Ok(if self.db.needs_review() {
            Status::Held("review required".into())
        } else {
            Status::Waiting
        })
    }

    fn page(&self, session: &str, reg: &Registration) -> Result<RecordPage> {
        let operations = self.db.read_with(|tx| {
            let mut stmt =
                tx.prepare("SELECT id FROM service_ops WHERE session=? ORDER BY rowid")?;
            Ok(stmt
                .query_map([session], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })?;
        let actor = key(session);
        let state = match self.db.read(&actor, None)? {
            Some(t) => serde_json::from_str(&t.proposal.state).unwrap_or(Value::Null),
            None => json!({}),
        };
        let mut cursor = 0;
        let held = loop {
            let page = self.db.items(&actor, cursor, 128)?;
            let Some(last) = page.last() else { break None };
            cursor = last.cursor;
            if let Some(block) = page.iter().find(|i| i.blocks) {
                break Some(
                    block
                        .reason
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "review required".into()),
                );
            }
        };
        let mut items = Vec::new();
        for id in operations {
            let op = id.strip_prefix("command:").context("invalid operation")?;
            let data = self.message(session, &id)?;
            let Some(text) = data["first"]["text"]
                .as_str()
                .or_else(|| data["prompt"]["text"].as_str())
            else {
                continue;
            };
            let mut status = self.prompt_status(session, &id)?;
            if let Some(reason) = &held
                && matches!(status, Status::Waiting)
            {
                status = Status::Held(reason.clone());
            }
            items.push(Entry {
                prompt: op.into(),
                text: text.into(),
                state: self.visible(session, status, &state)?,
            });
        }
        Ok(RecordPage {
            tag: RecordTag::Record,
            summary: self.summary(session, reg)?,
            items,
        })
    }

    pub(super) fn check_action(
        &self,
        session: &str,
        reg: &Registration,
        r: &Request,
    ) -> Result<()> {
        let page = self.page(session, reg)?;
        match r{
            Request::Prompt(x)=>{
                ensure!(page.items.len()<32,"history full");
                ensure!(!page.items.iter().any(|i|i.text==x.text && matches!(i.state,Visible::Unknown(_)|Visible::Sending(_))),"unknown attempt");
            }
            Request::Approve(x)=>ensure!(page.items.iter().any(|i|matches!(&i.state,Visible::Running(Running{approval:Some(q),..}) if q.epoch==x.epoch && q.sequence==x.sequence && q.request==x.request && q.options.contains(&x.option))),"stale approval"),
            Request::Stop(x)=>ensure!(page.items.iter().any(|i| i.prompt==x.prompt && matches!(i.state,Visible::Running(_))),"not running"),
            Request::Resume(_)=>{},
            _=>bail!("invalid action"),
        }
        Ok(())
    }

    pub(super) fn read(&self, owner: &Principal, r: &Request) -> Result<Response> {
        let directory = self.register()?;
        let session = match r {
            Request::ListSessions(_) => {
                return Ok(Response::Listing(Listing {
                    tag: ListingTag::Listing,
                    sessions: directory
                        .iter()
                        .filter(|(_, reg)| can_read(owner, reg))
                        .map(|(s, reg)| self.summary(s, reg))
                        .collect::<Result<_>>()?,
                }));
            }
            Request::History(h) => &h.session,
            Request::Lookup(h) => &h.session,
            Request::Reasons(h) => &h.session,
            _ => bail!("not a read"),
        };
        let reg = directory
            .get(session)
            .filter(|r| can_read(owner, r))
            .context("missing session")?;
        let mut page = self.page(session, reg)?;
        if let Request::Lookup(x) = r {
            ensure!(
                x.operation == reg.creation
                    || self
                        .db
                        .attempt(&x.operation)?
                        .is_some_and(|(_, a, _)| a.session == *session),
                "unknown attempt"
            );
            return Ok(Response::LookupResult(LookupResult {
                tag: LookupResultTag::LookupResult,
                operation: x.operation.clone(),
                record: page,
            }));
        }
        if matches!(r, Request::Reasons(_)) {
            page.items
                .retain(|i| !matches!(i.state, Visible::Delivered(_)))
        }
        Ok(Response::RecordPage(page))
    }
}
