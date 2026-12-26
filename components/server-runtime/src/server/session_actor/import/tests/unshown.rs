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

/// The transcript shows it after the return. Its draft then does what that of a prompt
/// does which nobody could confirm, and it is never sent again.
#[tokio::test]
async fn delivery_a4_return_treats_a_late_echo_as_for_an_unconfirmed_prompt() {
    let mut left = Vec::new();
    for unconfirmed in [true, false] {
        let mut desk = Desk::new(Seed::default()).await;
        desk.moves().to_actor(S).await.unwrap();
        desk.owner_sends("p", Some("p"), Vec::new()).await;
        if unconfirmed {
            let epoch = desk.state().sent.unwrap().epoch;
            desk.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
        } else {
            desk.is_over().await;
        }
        desk.moves().to_hub(S).await.unwrap();
        desk.echo(Some("p"), TEXT);
        desk.flushed().await;
        left.push(desk.main().await.drafts().unwrap().len());
        assert_eq!(desk.sent(), 1);
        desk.end().await;
    }
    println!("DRAFTS {left:?}");
    assert_eq!(left[0], left[1]);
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
