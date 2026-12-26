//! A prompt whose turn is over although nobody has seen it in the transcript. It returns
//! as a draft with everything in it, which the release before this one can show.
use super::*;

const TEXT: &str = "look at 'this'\nand at that";

fn attached() -> Vec<Value> {
    vec![
        json!({"type": "text", "text": TEXT}),
        json!({"type": "image", "data": "aGVsbG8=".repeat(2_000), "mimeType": "image/png"}),
        json!({"type": "resource_link", "name": "a.txt", "uri": "file:///tmp/a.txt"}),
    ]
}

impl Desk {
    async fn owner_sends(&mut self, id: &str, cmid: Option<&str>, content: Vec<Value>) {
        let new = New {
            id: id.into(),
            cmid: cmid.map(str::to_owned),
            kind: Kind::Prompt,
            text: Given::Given,
        };
        let rule = Rule::Submit {
            new,
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        };
        let command = Command::Decide {
            rule,
            open: true,
            unread: false,
            context: Ctx::Open,
            text: Some(Text {
                text: TEXT.into(),
                content,
            }),
            request: None,
            again: false,
        };
        self.turn(command).await.unwrap();
    }

    /// It arrived, and its turn is over.
    pub(super) async fn is_over(&mut self) {
        let epoch = self.state().sent.unwrap().epoch;
        let arrived = Rule::Delivered {
            epoch,
            from_seq: None,
        };
        self.give(arrived, None).await.unwrap();
        let over = Rule::Over { epoch: Some(epoch) };
        self.give(over, None).await.unwrap();
        assert!(self.state().unshown());
    }

    async fn refuses_to_return(&self, reason: &str) {
        let before = self.state();
        let error = self.moves().to_hub(S).await.unwrap_err();
        assert!(reasons(&error).contains(&reason), "{error:?}");
        assert_eq!((self.owned(), self.state()), (Some(1), before));
    }

    /// The only draft, with everything that was sent.
    async fn has_the_draft(&self) {
        let drafts = self.main().await.drafts().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].text, TEXT);
        assert_eq!(drafts[0].content, attached());
        assert!(drafts[0].cmid.is_none() && drafts[0].schedule.is_none());
    }
}

#[tokio::test]
async fn delivery_a4_return_keeps_an_unshown_prompt_with_its_attachments() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    desk.owner_sends("p", Some("p"), attached()).await;
    desk.owner_sends("next", Some("next"), Vec::new()).await;
    // It is on its way, and then its turn runs.
    desk.refuses_to_return("prompt_in_flight").await;
    let epoch = desk.state().sent.unwrap().epoch;
    let arrived = Rule::Delivered {
        epoch,
        from_seq: None,
    };
    desk.give(arrived, None).await.unwrap();
    desk.refuses_to_return("prompt_in_flight").await;
    let turn = "turn-1".to_owned();
    let started = Rule::TurnStarted { turn: turn.clone() };
    desk.give(started, None).await.unwrap();
    desk.refuses_to_return("turn").await;
    let (turn, normal) = (Some(turn), true);
    let ended = Rule::TurnEnded { turn, normal };
    desk.give(ended, None).await.unwrap();
    assert!(desk.state().unshown());

    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.sent(), 1, "the next one did not leave");
    desk.has_the_draft().await;
    let stored = desk.main().await;
    let queue = stored.queue().unwrap();
    // The release before this one was given these rows as they are here.
    println!(
        "ROWS {}",
        json!({"queue": queue, "drafts": stored.drafts()})
    );
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].cmid.as_deref(), Some("next"));
    let its = stored.dispatches.iter().find(|one| one.cmid == "p");
    assert!(its.unwrap().retired, "nobody waits for its echo");
    assert_eq!(desk.submit("p"), PromptAdmission::Duplicate);
    assert_eq!(desk.sent(), 1);
    desk.end().await;
}

#[tokio::test]
async fn delivery_a4_return_keeps_an_unshown_prompt_without_a_message_id() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    desk.owner_sends("p", None, attached()).await;
    desk.is_over().await;
    desk.moves().to_hub(S).await.unwrap();
    desk.has_the_draft().await;
    assert_eq!(desk.sent(), 1);
    desk.end().await;
}

/// The process ends between the export and the hand over. The actor still has the
/// session with the prompt, and the next attempt makes the same one draft.
#[tokio::test]
async fn delivery_a4_return_can_stop_half_way_with_an_unshown_prompt() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    desk.owner_sends("p", Some("p"), attached()).await;
    desk.is_over().await;
    let before = desk.state();
    for _ in 0..2 {
        desk.moves().export(S).await.unwrap();
        desk = desk.restarted().await;
        assert_eq!((desk.owned(), desk.state()), (Some(1), before.clone()));
    }
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.owned(), None);
    desk.has_the_draft().await;
    assert_eq!(desk.sent(), 1);
    desk.end().await;
}

#[tokio::test]
async fn delivery_a4_return_refuses_a_prompt_whose_text_is_gone() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    desk.owner_sends("p", Some("p"), attached()).await;
    desk.is_over().await;
    let forget = |tx: &CoreTx<'_, rows::SessionTables>| {
        tx.execute("DELETE FROM core_session_items WHERE item_id='p'", [])?;
        Ok(())
    };
    let gone = desk.host.ledger().core(WriteClass::Command, forget).await;
    gone.unwrap();
    let error = desk.moves().to_hub(S).await.unwrap_err();
    assert!(format!("{error:#}").contains("has no text"), "{error:#}");
    assert_eq!(desk.owned(), Some(1));
    assert!(desk.state().unshown());
    desk.end().await;
}

/// The transcript shows it after the return. Its draft goes, unless a person changed it,
/// and it is never sent again.
#[tokio::test]
async fn delivery_a4_return_lets_a_late_echo_take_the_draft() {
    for (unconfirmed, cmid, changed) in [
        (true, Some("p"), false),
        (false, Some("p"), false),
        (false, Some("p"), true),
        (false, None, false),
    ] {
        let mut desk = Desk::new(Seed::default()).await;
        desk.moves().to_actor(S).await.unwrap();
        desk.owner_sends("p", cmid, Vec::new()).await;
        let sent = desk.state().sent.unwrap();
        if unconfirmed {
            let epoch = sent.epoch;
            desk.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
        } else {
            desk.is_over().await;
        }
        desk.moves().to_hub(S).await.unwrap();
        let drafts = desk.main().await.drafts().unwrap();
        if changed {
            let other = "something else".to_owned();
            let by = RequestCaller::Person;
            (desk.hub).edit_draft(S, &drafts[0].id, other, Vec::new(), &by);
        }
        let shown = sought(S, 1, &sent).remove(0);
        desk.echo(Some(&shown), TEXT);
        // The connection of a Machine does so with every echo.
        desk.hub.withdraw_echoed_drafts(S, &[shown]);
        desk.flushed().await;
        let left = desk.main().await.drafts().unwrap();
        assert_eq!(left.len(), usize::from(changed), "{cmid:?}");
        assert_eq!(desk.sent(), 1);
        desk.end().await;
    }
}

impl Desk {
    /// The records of prompts that a Machine has, as its connection makes them.
    async fn records(&self, of: &[(&str, &str, Option<&str>)]) {
        let row = |(command, cmid, attempt): &(&str, &str, Option<&str>)| {
            json!({"command_id": command, "prompt": {
                "session_id": S, "turn_id": "turn", "cmid": cmid,
                "content": [{"type": "text", "text": TEXT}],
                "dispatch_boot_id": self.hub.boot_id(), "actor_attempt": attempt,
            }})
        };
        let rows: Vec<_> = of.iter().map(row).collect();
        let key = format!("{}{S}", keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX);
        self.hub
            .set_setting(key, json!({"prompts": rows, "seen_receipts": []}));
        self.flushed().await;
    }

    async fn commands(&self) -> Vec<String> {
        self.flushed().await;
        let state = self.store.load_in_flight_prompt_state(S).await.unwrap();
        state
            .prompts
            .into_iter()
            .map(|row| row.command_id)
            .collect()
    }
}

/// Where the text of the prompt is when its session returns.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Unconfirmed,
    Unshown,
    /// The search has made a draft of it already.
    Draft,
    /// It came back and waits to leave again.
    Queue,
}

/// The record of its attempt ends after its text is a row again. When the process ends
/// between the two, the next start ends it and makes no other row.
#[tokio::test]
async fn delivery_a4_return_ends_the_record_of_its_attempt() {
    for at in [
        Place::Unconfirmed,
        Place::Unshown,
        Place::Draft,
        Place::Queue,
    ] {
        // Its own ID was taken, or it has none: then it leaves under that of the attempt.
        for (cmid, renewed) in [(Some("p"), false), (Some("p"), true), (None, true)] {
            for killed in [false, true] {
                let case = format!("{at:?} {cmid:?} {renewed} {killed}");
                let mut desk = Desk::new(Seed::default()).await;
                desk.moves().to_actor(S).await.unwrap();
                desk.owner_sends("p", cmid, attached()).await;
                let sent = desk.state().sent.unwrap();
                let (epoch, left_as) = (sent.epoch, sought(S, 1, &sent));
                let attempt = left_as.last().unwrap();
                let id = if renewed { attempt } else { &left_as[0] };
                desk.records(&[("its", id, Some(attempt))]).await;
                match at {
                    Place::Unconfirmed => {
                        desk.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
                    }
                    Place::Unshown => desk.is_over().await,
                    Place::Draft => {
                        desk.is_over().await;
                        let (absent, own) = (left_as.clone(), left_as.clone());
                        let nothing = Rule::NoTrace { epoch, absent, own };
                        desk.give(nothing, None).await.unwrap();
                    }
                    Place::Queue => {
                        desk.give(Rule::Pause { on: true }, None).await.unwrap();
                        let back = Rule::Returned {
                            epoch,
                            keeps_request: false,
                            passes: false,
                            reason: None,
                        };
                        desk.give(back, None).await.unwrap();
                    }
                }
                if killed {
                    let (state, _) = desk.moves().export(S).await.unwrap();
                    assert_eq!(desk.commands().await, ["its"], "the actor may need it");
                    // As a return marks it before its commit.
                    let moving =
                        "UPDATE settings SET value='{\"state\":\"moving\",\"generation\":1}'
                         WHERE key='session_ledger:session:sess-1'";
                    desk.sql(moving).await;
                    desk.moves().hand_over(S, &state).await.unwrap();
                    assert_eq!(desk.commands().await, ["its"], "{case}");
                    desk = desk.restarted().await;
                    assert!(desk.hub.session_info(S).is_some(), "{case}");
                    assert!(desk.hub.lost_handoffs().is_empty(), "{case}");
                } else {
                    desk.moves().to_hub(S).await.unwrap();
                }
                assert_eq!(desk.owned(), None);
                assert_eq!(desk.commands().await, [""; 0], "{case}");
                if at == Place::Queue {
                    let stored = desk.main().await;
                    let (queue, drafts) = (stored.queue().unwrap(), stored.drafts().unwrap());
                    // A start that finds a waiting prompt with the record of its hand-over
                    // leaves it to a person. The record of another ID says nothing of it.
                    let parked = usize::from(killed && !renewed);
                    let counts = (queue.len(), drafts.len());
                    assert_eq!(counts, (1 - parked, parked), "{case}");
                    let row = queue.iter().chain(&drafts).next().unwrap();
                    assert_eq!((row.text.as_str(), &row.content), (TEXT, &attached()));
                } else {
                    desk.has_the_draft().await;
                }
                assert_eq!(desk.sent(), 1, "{case}");
                desk.end().await;
            }
        }
    }
}

/// The turn seemed over and the session has nothing of the prompt any more, but no
/// transcript shows it. Then the record is the last place with its text.
#[tokio::test]
async fn delivery_a4_return_waits_for_the_search_of_a_record_that_is_left() {
    for echoed in [false, true] {
        let mut desk = Desk::new(Seed::default()).await;
        desk.moves().to_actor(S).await.unwrap();
        desk.owner_sends("p", Some("p"), attached()).await;
        let sent = desk.state().sent.unwrap();
        let (epoch, attempt) = (sent.epoch, sought(S, 1, &sent).pop());
        desk.records(&[("its", "p", attempt.as_deref())]).await;
        desk.is_over().await;
        let (cmid, origin) = ("p".to_owned(), None);
        desk.give(Rule::Shown { cmid, origin }, None).await.unwrap();
        assert!(desk.state().sent.is_none() && desk.state().drafts.is_empty());
        desk.refuses_to_return("prompt_in_flight").await;
        assert_eq!(desk.commands().await, ["its"]);
        if echoed {
            let echo = |tx: &CoreTx<'_, TranscriptTables>| {
                tx.execute(
                    "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
                     VALUES(?,1,'{}')",
                    [S],
                )?;
                tx.execute(
                    "INSERT INTO core_transcript_rows(session_id,seq,event_kind,cmid,payload,
                     created_at_ms,updated_at_ms) VALUES(?,0,'update','p','{}',1,1)",
                    [S],
                )?;
                Ok(())
            };
            (desk.host.ledger().core(WriteClass::Command, echo).await).unwrap();
        } else {
            // What the search says when it has found nothing.
            let command = Command::Decide {
                rule: Rule::CameBack {
                    epoch,
                    new: New {
                        id: "p".into(),
                        cmid: Some("p".into()),
                        kind: Kind::Prompt,
                        text: Given::Given,
                    },
                    origin: Some(Origin::Owner),
                    by: None,
                    parked: true,
                    stored: None,
                },
                open: true,
                unread: false,
                context: Ctx::Open,
                text: Some(Text {
                    text: TEXT.into(),
                    content: attached(),
                }),
                request: None,
                again: false,
            };
            desk.turn(command).await.unwrap();
            assert_eq!(desk.state().drafts.len(), 1);
        }
        desk.moves().to_hub(S).await.unwrap();
        assert!(desk.commands().await.is_empty());
        if echoed {
            assert!(desk.main().await.drafts().unwrap().is_empty());
        } else {
            desk.has_the_draft().await;
        }
        assert_eq!(desk.sent(), 1);
        desk.end().await;
    }
}

/// The Hub sent another one before the actor had the session. Its fate is still open.
#[tokio::test]
async fn delivery_a4_return_leaves_a_record_of_the_hub_alone() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    desk.owner_sends("p", Some("p"), attached()).await;
    desk.is_over().await;
    let attempt = sought(S, 1, &desk.state().sent.unwrap()).pop();
    let of_the_hub = ("of-the-hub", "other", None);
    desk.records(&[("its", "p", attempt.as_deref()), of_the_hub])
        .await;
    desk.refuses_to_return("prompt_in_flight").await;
    assert_eq!(desk.commands().await, ["its", "of-the-hub"]);
    desk.end().await;
}

/// A notice stays with its session until its row says how it ended. Then its text is a
/// draft, and nobody tells it again.
#[tokio::test]
async fn delivery_a4_return_waits_for_the_end_of_an_unshown_notice() {
    for (notice, source) in [
        ("bg-command-notice:c", NoticeSource::BackgroundCommand),
        ("call-notice:c", NoticeSource::ManagedCall),
    ] {
        let mut desk = Desk::new(Seed::default()).await;
        desk.moves().to_actor(S).await.unwrap();
        let tell = ToSession::Tell {
            notice: notice.into(),
            text: TEXT.into(),
            source,
            clear_generation: None,
            ends: None,
        };
        desk.ask(tell.clone()).await;
        desk.is_over().await;
        desk.refuses_to_return("notice").await;
        let sent = desk.state().sent.unwrap();
        let no_trace = Rule::NoTrace {
            epoch: sent.epoch,
            absent: sought(S, 1, &sent),
            own: vec![notice.into()],
        };
        desk.give(no_trace, None).await.unwrap();
        let row = |desk: &Desk| {
            let read = |db: &crate::actor_ledger::Connection| rows::notice(db, S, notice);
            desk.host.ledger().read(read).unwrap().unwrap().state
        };
        assert_eq!(row(&desk), "unconfirmed");
        // The source asks again, and hears the same.
        desk.ask(tell).await;
        assert_eq!(row(&desk), "unconfirmed");
        desk.moves().to_hub(S).await.unwrap();
        let drafts = desk.main().await.drafts().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].text, TEXT);
        assert_eq!(desk.sent(), 1);
        desk.end().await;
    }
}
