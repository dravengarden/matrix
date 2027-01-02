//! What a session changes in the queue, the drafts and the context of another
//! one: each is what the page does for the owner of both, with the receipt in
//! the same write. The record names the session that asked.
use super::*;
use crate::preferences::{SessionPolicy, ToolRead};

pub(super) const INVALID_COPY: &str = "a value of body is too long or not accepted";
const GONE: &str = "not accepted: no such draft";

pub enum QueueEdit {
    Replace {
        prompt: String,
        text: String,
    },
    Clear,
    Reorder(Vec<String>),
    /// After the turn that runs, also past a pause of the queue.
    Next(String),
    /// Instead of the turn that runs.
    Now(String),
}

pub enum DraftEdit {
    Add(content::Message),
    Change(String, content::Message),
    Drop(String),
    /// Away with a copy, if nobody has touched it since.
    Undo(String, content::Message),
    Move(String, String),
    Order(Vec<String>),
    /// A new draft or one that is there, with its new text if it has one.
    Time {
        draft: Option<String>,
        message: Option<content::Message>,
        at_ms: u64,
        front: bool,
    },
    Untime(String),
    /// Into the queue.
    Send(String),
}

impl Joined {
    pub(super) fn person_caller(&self, order: &Order) -> Result<(Principal, Caller)> {
        let owner = self.registration(&order.caller)?.owner;
        let Principal::Person(subject) = &owner else {
            bail!("person required")
        };
        let caller = Caller::Person {
            subject: subject.clone(),
        };
        Ok((owner, caller))
    }

    pub fn keeps_drafts(&self) -> bool {
        self.offers.drafts && self.offers.agent_sessions
    }

    pub fn edits_queues(&self) -> bool {
        self.offers.queue_control && self.offers.agent_sessions
    }

    pub fn copies_sessions(&self) -> bool {
        self.offers.session_replace && self.offers.agent_sessions
    }

    /// What was sent there may have arrived. Only a person looks at it. Asked
    /// of the service of its account, which knows what is on its way.
    pub(super) fn certain(&self, session: &str) -> Result<()> {
        self.db
            .read_with(|tx| self.free(tx, session, &past::state(tx, session)?))
    }

    pub async fn edit_queue(
        &self,
        session: &str,
        id: &str,
        order: &Order,
        edit: &QueueEdit,
    ) -> Result<()> {
        let service = self.lane(session)?;
        let (operation, session) = (id.to_owned(), session.to_owned());
        let (_, state) = service.latest(&session)?;
        let queue: Vec<String> = serde_json::from_value(state["cursor"]["queue"].clone())?;
        let request = match edit {
            QueueEdit::Replace { prompt, text } => Request::Replace(Replace {
                tag: ReplaceTag::Replace,
                operation,
                session: session.clone(),
                prompt: prompt.clone(),
                text: text.clone(),
            }),
            QueueEdit::Clear if queue.is_empty() => return self.keep(order),
            QueueEdit::Clear => Request::Clear(Clear {
                tag: ClearTag::Clear,
                operation,
                session: session.clone(),
                expected: queue,
            }),
            QueueEdit::Reorder(prompts) => Request::Reorder(Reorder {
                tag: ReorderTag::Reorder,
                operation,
                session: session.clone(),
                expected: queue,
                prompts: prompts.clone(),
            }),
            QueueEdit::Next(prompt) => {
                service.certain(&session)?;
                Request::SendNow(SendNow {
                    tag: SendNowTag::SendNow,
                    operation,
                    session: session.clone(),
                    prompt: prompt.clone(),
                    wrap: None,
                })
            }
            QueueEdit::Now(prompt) => {
                ensure!(
                    queue.contains(prompt),
                    "not accepted: this message no longer waits"
                );
                let mut past = service.before(&session, prompt, None)?;
                if past.turn.is_none() {
                    Box::pin(self.edit_queue(&session, id, order, &QueueEdit::Next(prompt.into())))
                        .await?;
                    return Ok(());
                }
                past.by = Some((order.caller.clone(), id.to_owned()));
                // First in the queue, then the turn before it ends.
                let mut first = vec![prompt.clone()];
                first.extend(queue.iter().filter(|id| *id != prompt).cloned());
                let mut order = order.clone();
                order.receipt["past"] = serde_json::to_value(&past)?;
                order.receipt["target"] = json!(session);
                if first == queue {
                    self.keep(&order)?;
                } else {
                    let request = Request::Reorder(Reorder {
                        tag: ReorderTag::Reorder,
                        operation,
                        session: session.clone(),
                        expected: queue,
                        prompts: first,
                    });
                    service.act(&session, &request, &order).await?;
                }
                service.push(&order.caller, &order.operation, &past).await;
                return Ok(());
            }
        };
        service.act(&session, &request, order).await
    }

    /// The draft as it is now.
    pub(super) fn draft_now(&self, owner: &Principal, session: &str, id: &str) -> Result<Draft> {
        self.drafts_now(owner, session)?
            .into_iter()
            .find(|draft| draft.id == id)
            .context(GONE)
    }

    fn drafts_now(&self, owner: &Principal, session: &str) -> Result<Vec<Draft>> {
        let (mut all, mut after) = (Vec::new(), None);
        loop {
            let q = Drafts {
                tag: DraftsTag::Drafts,
                session: session.into(),
                after: after.take(),
                expected: None,
            };
            let Response::DraftPage(page) = self.drafts(owner, &q)? else {
                bail!("no drafts")
            };
            all.extend(page.items);
            if page.next.is_none() {
                return Ok(all);
            }
            after = page.next;
        }
    }

    pub async fn edit_draft(
        &self,
        session: &str,
        id: &str,
        order: &Order,
        edit: &DraftEdit,
    ) -> Result<()> {
        let service = self.lane(session)?;
        let (owner, caller) = self.person_caller(order)?;
        let (operation, session) = (id.to_owned(), session.to_owned());
        let mark = |draft: &str| -> Result<DraftMark> {
            let draft = service.draft_now(&owner, &session, draft)?;
            Ok(DraftMark {
                id: draft.id,
                revision: draft.revision,
            })
        };
        match edit {
            DraftEdit::Add(message) | DraftEdit::Change(_, message) => {
                let draft = match edit {
                    DraftEdit::Change(id, _) => Some(mark(id)?),
                    _ => None,
                };
                let (content, added) = self.attach(&session, message)?;
                let wish = SaveDraft {
                    tag: SaveDraftTag::SaveDraft,
                    operation,
                    session: session.clone(),
                    text: message.text.clone(),
                    content,
                    draft,
                };
                let request = Request::SaveDraft(wish.clone());
                let saved = if request.validate().is_ok() {
                    service.save_draft(&owner, &wish, &request, Some(order))
                } else {
                    Err(anyhow::anyhow!(INVALID))
                };
                if let Err(error) = saved {
                    let _ = self.detach(&session, order, added);
                    return Err(error);
                }
            }
            DraftEdit::Drop(draft) => {
                let wish = DropDraft {
                    tag: DropDraftTag::DropDraft,
                    operation,
                    session: session.clone(),
                    draft: mark(draft)?,
                };
                service.drop_draft(&owner, &wish, Some(order))?;
            }
            DraftEdit::Undo(draft, message) => {
                let now = service.draft_now(&owner, &session, draft)?;
                ensure!(
                    message.only_text()
                        && now.text == message.text
                        && now.content.is_none()
                        && now.schedule.is_none(),
                    "not accepted: This draft was edited, scheduled, sent or removed; it has been kept"
                );
                let wish = DropDraft {
                    tag: DropDraftTag::DropDraft,
                    operation,
                    session: session.clone(),
                    draft: DraftMark {
                        id: now.id,
                        revision: now.revision,
                    },
                };
                service.drop_draft(&owner, &wish, Some(order))?;
            }
            DraftEdit::Move(draft, to) => {
                service.certain(&session)?;
                let wish = MoveDraft {
                    session: session.clone(),
                    to_session: to.clone(),
                    draft: mark(draft)?,
                    operation,
                };
                self.move_draft(caller, wish, Some(order))?;
            }
            DraftEdit::Order(wanted) => {
                let expected = self.db.read_with(|tx| drafts::changes(tx, &session))?;
                let wish = DraftOrder {
                    session: session.clone(),
                    expected,
                    order: wanted.clone(),
                };
                self.reorder_drafts(caller, wish, Some(order))?;
            }
            DraftEdit::Time {
                draft,
                message,
                at_ms,
                front,
            } => {
                let now = draft
                    .as_deref()
                    .map(|id| service.draft_now(&owner, &session, id))
                    .transpose()?;
                let (content, added) = match (message, &now) {
                    (Some(message), _) => self.attach(&session, message)?,
                    (None, Some(now)) => (now.content.clone(), content::Added::default()),
                    (None, None) => bail!("not accepted: a new draft needs its text"),
                };
                let text = message.as_ref().map(|m| m.text.clone());
                let wish = TimeDraft {
                    operation,
                    session: session.clone(),
                    draft: now.as_ref().map(|draft| DraftMark {
                        id: draft.id.clone(),
                        revision: draft.revision,
                    }),
                    text: text.or(now.map(|draft| draft.text)),
                    content,
                    schedule: Some(DraftSchedule {
                        fire_at_ms: *at_ms,
                        delivery: if *front {
                            DraftDelivery::Front
                        } else {
                            DraftDelivery::Back
                        },
                    }),
                };
                if let Err(error) = service.time_draft(caller, wish, Some(order)) {
                    let _ = self.detach(&session, order, added);
                    return Err(error);
                }
            }
            DraftEdit::Untime(draft) => {
                let wish = TimeDraft {
                    operation,
                    session: session.clone(),
                    draft: Some(mark(draft)?),
                    text: None,
                    content: None,
                    schedule: None,
                };
                service.time_draft(caller, wish, Some(order))?;
            }
            DraftEdit::Send(draft) => {
                let draft = service.draft_now(&owner, &session, draft)?;
                self.send_draft(&session, id, draft, order).await?;
            }
        }
        Ok(())
    }

    /// One prompt for each draft without a time, in their order. It ends at
    /// the first one that is refused. The receipt names what was sent and what
    /// is still a draft; it is open until then.
    pub async fn send_drafts(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        let service = self.lane(session)?;
        let (owner, _) = self.person_caller(order)?;
        let mut waiting = service.drafts_now(&owner, session)?;
        waiting.retain(|draft| {
            draft.schedule.is_none() && !draft.id.starts_with(library::UNCONFIRMED)
        });
        self.begin(order)?;
        let (mut sent, mut left, mut why) = (Vec::new(), Vec::new(), None);
        for (n, draft) in waiting.into_iter().enumerate() {
            let name = draft.id.clone();
            if why.is_some() {
                left.push(name);
                continue;
            }
            let prompt = match n {
                0 => id.to_owned(),
                _ => format!("{id}-{n}"),
            };
            match self.send_one(session, &prompt, draft, order).await {
                Ok(()) => sent.push(name),
                Err(error) => {
                    let said = error.to_string();
                    let said = said.strip_prefix("not accepted: ");
                    why = Some(said.unwrap_or("this draft could not be sent").to_owned());
                    left.push(name);
                }
            }
        }
        let mut order = order.clone();
        if sent.is_empty() && why.is_some() {
            order.receipt["status"] = json!("rejected");
        }
        order.receipt["result"] = json!({"activated":sent,"left":left});
        if let Some(why) = why {
            order.receipt["error"] = json!(why);
        }
        self.conclude(&order)
    }

    /// One of several. What was stored in spite of an error counts as sent.
    async fn send_one(
        &self,
        session: &str,
        prompt: &str,
        draft: Draft,
        order: &Order,
    ) -> Result<()> {
        let mut next = Order::helping(order.caller.clone(), &order.operation);
        next.plain = false;
        let mut pauses = [100, 300, 800].into_iter();
        loop {
            let done = self.send_draft(session, prompt, draft.clone(), &next).await;
            let Err(error) = done else { return Ok(()) };
            let stored = self.db.read_with(|tx| {
                Ok(tx
                    .prepare_cached("SELECT 1 FROM service_ops WHERE session=? AND id=?")?
                    .exists((session, command(prompt)))?)
            })?;
            if stored {
                return Ok(());
            }
            match pauses.next() {
                Some(pause) if busy(&error.to_string()) => {
                    clock::sleep(std::time::Duration::from_millis(pause)).await;
                }
                _ => return Err(error),
            }
        }
    }

    /// All of them or none.
    pub fn clear_drafts(&self, session: &str, order: &Order) -> Result<()> {
        let service = self.lane(session)?;
        let (owner, _) = self.person_caller(order)?;
        service.draft_person(&owner, session)?;
        let now = service.drafts_now(&owner, session)?;
        self.db.write_with(|tx| {
            shelved::open(tx, session)?;
            for draft in &now {
                let mark = DraftMark {
                    id: draft.id.clone(),
                    revision: draft.revision,
                };
                drafts::take(tx, session, &mark)?;
            }
            Order::also(Some(order), tx, self, session)
        })?;
        self.changed(session);
        Ok(())
    }

    async fn send_draft(&self, session: &str, id: &str, draft: Draft, order: &Order) -> Result<()> {
        let mark = DraftMark {
            id: draft.id,
            revision: draft.revision,
        };
        self.deliver(
            session,
            id,
            (&draft.text, draft.content),
            false,
            Some(mark),
            order,
        )
        .await?;
        Ok(())
    }

    /// A new conversation in the same session.
    pub fn clear_now(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        let service = self.lane(session)?;
        let (owner, _) = self.person_caller(order)?;
        let wish = ClearConversation {
            tag: ClearConversationTag::ClearConversation,
            operation: id.into(),
            session: session.into(),
        };
        service.clear_conversation(&owner, &wish, Some(order))?;
        Ok(())
    }

    /// The last prompt that the agent got, again, if it ended without an
    /// answer.
    pub async fn repeat_last(&self, session: &str, id: &str, order: &Order) -> Result<()> {
        let (owner, _) = self.person_caller(order)?;
        let (service, named) = (self.lane(session)?, session.to_owned());
        let found = tasks::blocking(move || service.to_repeat(&owner, &named)).await?;
        let (last, seen) = found?;
        let mut order = order.clone();
        order.seen = Some(seen);
        self.deliver(session, id, (&last.text, last.content), false, None, &order)
            .await?;
        Ok(())
    }

    fn to_repeat(&self, owner: &Principal, session: &str) -> Result<(Entry, rows::Seen)> {
        let now = self.summary(session, &self.registration(session)?)?;
        ensure!(
            matches!(now.activity, Activity::Idle) && now.queued == 0 && now.issue.is_none(),
            "not accepted: the session still works or waits"
        );
        self.certain(session)?;
        // The list can be a moment behind the session itself.
        let (_, state) = self.latest(session)?;
        ensure!(
            matches!(state["cursor"]["phase"].as_str(), Some("ready" | "cold")),
            "not accepted: the session still works or waits"
        );
        self.failed(owner, session)?
            .context("not accepted: there is no failed prompt to repeat")
    }

    /// Which delivery the next messages prefer.
    pub fn prefer_delivery(
        &self,
        session: &str,
        order: &Order,
        policy: DeliveryPolicy,
    ) -> Result<()> {
        ensure!(
            self.offers.delivery_policy,
            "not accepted: the delivery preference is not available"
        );
        let (_, caller) = self.person_caller(order)?;
        let wish = PolicyRequest {
            session: session.into(),
            policy: Some(policy),
        };
        let (status, _) = self.preference(caller, wish, Some(order))?;
        ensure!(
            status.is_success(),
            "not accepted: the preference changed, read queue.options again"
        );
        Ok(())
    }

    pub fn dismiss_now(
        &self,
        session: &str,
        id: &str,
        order: &Order,
        calls: Vec<String>,
        dismissed: bool,
    ) -> Result<()> {
        ensure!(self.offers.calls, "not accepted: calls are not available");
        let (_, caller) = self.person_caller(order)?;
        let wish = PersonDismiss {
            session: session.into(),
            operation: id.into(),
            call_ids: calls,
            dismissed,
        };
        self.dismiss_calls(caller, wish, Some(order))
            .map_err(|error| match error.to_string().as_str() {
                "no settled calls" => anyhow::anyhow!("not accepted: no such ended calls"),
                _ => error,
            })?;
        Ok(())
    }

    /// The automatic update of the session, or the one that waits for it.
    pub fn plan_update(
        &self,
        session: &str,
        id: &str,
        order: &Order,
        (automatic, when_idle): (Option<bool>, Option<bool>),
    ) -> Result<()> {
        const NONE: &str = "not accepted: no other release is installed for this session";
        let service = self.lane(session)?;
        let (owner, _) = self.person_caller(order)?;
        let reg = service.registration(session)?;
        let now = service.summary(session, &reg)?;
        let mut wish = Hibernate {
            tag: HibernateTag::Hibernate,
            automatic: None,
            update: None,
            reload: None,
            operation: id.into(),
            session: session.into(),
        };
        if let Some(enabled) = automatic {
            let revision = now.automatic.context(NONE)?.revision;
            wish.automatic = Some(AutoPolicy { enabled, revision });
        } else {
            let plan = now.update.context(NONE)?;
            wish.reload = Some(true);
            wish.update = Some(UpdateWish {
                source: plan.source,
                target: plan.target,
                epoch: plan.epoch,
                when_idle,
            });
        }
        service.hibernate_with(&owner, &wish, Some(order))?;
        Ok(())
    }

    /// What this session may use of the calls and the memory, or a change that
    /// takes some of it away.
    pub fn session_tools(
        &self,
        caller: &str,
        wish: ToolRead,
        order: Option<&Order>,
    ) -> Result<SessionPolicy> {
        ensure!(!self.db.needs_review(), "review required");
        let owner = self.person(caller)?;
        let session = wish.session.clone();
        let change = |tx: &Transaction<'_>| {
            let policy = session_tools::policy(self, tx, &owner, wish, true, false)?;
            Order::also(order, tx, self, &session)?;
            Ok(policy)
        };
        if order.is_some() {
            self.db.write_with(change)
        } else {
            self.db.read_with(change)
        }
    }

    /// The staged change of the agent, or a new one.
    pub async fn hand_over(&self, wish: Handoff, order: Option<Order>) -> Result<HandoffView> {
        ensure!(
            self.offers.session_replace,
            "not accepted: a change of the agent is not available"
        );
        let owner = self.registration(&wish.session)?.owner;
        self.handoff(owner, wish, None, order).await
    }

    /// A new session that begins as a copy of this one.
    pub async fn copy_now(&self, wish: Fork, order: &Order) -> Result<()> {
        let request = Request::Fork(wish.clone());
        ensure!(request.validate().is_ok(), INVALID);
        let (owner, _) = self.person_caller(order)?;
        let service = self.select_account(&request)?;
        let _guard = service
            .entering(&owner, &request)
            .map_err(|_| anyhow::anyhow!(BUSY))?;
        service
            .copy_to(owner, &wish, None, None, Some(order.clone()))
            .await?;
        Ok(())
    }
}
