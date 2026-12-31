//! Each setting that lets the service act later, alone and all together. The
//! real dispatcher meets every wish that such a setting can leave behind. For
//! Claude none of them sends, and a press of the person still sends once.
use super::*;

const EACH: [&[&str]; 8] = [
    &[],
    &["queue_lease"],
    &["session_replace"],
    &["queue_control"],
    &["schedule_draft"],
    &["session_reload"],
    &["automatic_updates"],
    &[
        "queue_lease",
        "session_replace",
        "queue_control",
        "schedule_draft",
        "session_reload",
        "automatic_updates",
    ],
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Moment {
    Running,
    Ready,
    Exited,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    SignedOut,
    Restart,
}

impl Lab {
    /// Rows as an earlier release, another provider or a cut could leave them.
    /// `rest` also ends the worker of an idle session, as a reload does, and
    /// marks a queue that waits for a wake. A later prompt then rests behind it.
    fn old_wishes(&self, rest: bool) -> Result<()> {
        let person = serde_json::to_vec(&json!({"Person":"reader"}))?;
        let body = serde_json::to_vec(&json!({"text":"timed","content":null}))?;
        let plan = serde_json::to_vec(&json!({"fire_at_ms":0,"delivery":"back"}))?;
        self.db.write_with(|tx| {
            tx.execute(
                "INSERT INTO queue_leases VALUES(?,'one','t','o','reader',0)",
                [SESSION],
            )?;
            tx.execute("INSERT INTO queue_edit_wakes VALUES(?,'reader')", [SESSION])?;
            tx.execute(
                "INSERT INTO service_again VALUES(?,1,'old',?)",
                (SESSION, &person),
            )?;
            tx.execute(
                "INSERT INTO service_reloads VALUES(?,1,'old',?)",
                (SESSION, &person),
            )?;
            if rest {
                tx.execute("INSERT INTO service_idle_queue VALUES(?,1)", [SESSION])?;
                tx.execute("INSERT INTO service_rest VALUES(?,1)", [SESSION])?;
            }
            tx.execute("INSERT INTO service_auto_policy VALUES(?,1,1)", [SESSION])?;
            tx.execute(
                "INSERT INTO service_provider_updates VALUES(?,1,'old',?,'digest','newer',0)",
                (SESSION, &person),
            )?;
            self.timer(tx, &body, &plan)
        })
    }
    fn timer(&self, tx: &rusqlite::Transaction<'_>, body: &[u8], plan: &[u8]) -> Result<()> {
        tx.execute(
            "INSERT INTO service_drafts VALUES(?,'d',1,?)",
            (SESSION, body),
        )?;
        tx.execute(
            "INSERT INTO draft_timers VALUES(?,'d',1,0,?,'timed','fixture')",
            (SESSION, plan),
        )?;
        Ok(())
    }
    /// What can start or feed the program.
    fn given(&self) -> usize {
        let sent = self.sent();
        let given = |c: &&String| *c == "ensure_session" || *c == "prompt";
        sent.iter().filter(given).count()
    }
}

/// Buttons of these settings that are no send of a message.
fn other_presses() -> Vec<Value> {
    let press = |tag: &str, more: Value| {
        let mut body = json!({"tag":tag,"session":SESSION,"operation":format!("{tag}-{more}")
            .replace(|c: char| !c.is_ascii_alphanumeric(), "-").chars().take(40).collect::<String>()});
        for (name, value) in more.as_object().unwrap() {
            body[name] = value.clone();
        }
        body
    };
    vec![
        press("hibernate", json!({"reload":true})),
        press(
            "hibernate",
            json!({"automatic":{"enabled":true,"revision":1}}),
        ),
        press(
            "hibernate",
            json!({"update":{"source":"digest","target":"newer","epoch":1,"when_idle":true},"reload":true}),
        ),
        press("send_now", json!({"prompt":"one"})),
        press("pause", json!({"paused":true})),
        press("pause", json!({"paused":false})),
    ]
}

async fn one(switches: &'static [&'static str], moment: Moment, fault: Fault) -> Result<()> {
    let at = format!("{switches:?} {moment:?} {fault:?}");
    let mut lab = Lab::switched("fixture", switches, |_| ()).await?;
    let first = lab.running().await?;
    if moment != Moment::Running {
        lab.finish(2, &first).await;
    }
    if moment == Moment::Exited {
        let exited = event(3, json!({"event":"status","state":"exited"}));
        lab.peer.deliver(&lab.link, lab.line, &exited, 7).unwrap();
        lab.work(200).await;
    }
    let mut before = lab.given();
    assert_eq!(before, 2, "{at}");
    let rest = moment != Moment::Ready || fault != Fault::None;
    lab.old_wishes(rest)?;
    match fault {
        Fault::None => {}
        Fault::SignedOut => lab.s.person_left(),
        Fault::Restart => {
            lab = lab.restart().await?;
            before = 0;
        }
    }
    lab.work(1300).await;
    assert_eq!(
        lab.given(),
        before,
        "a stored wish sent: {at} {:?}",
        lab.sent()
    );
    for body in other_presses() {
        // Refused or stored, none of them is a message.
        let _ = lab.person(body.clone()).await;
        lab.work(60).await;
        assert_eq!(lab.given(), before, "{body} sent: {at}");
    }
    lab.work(1300).await;
    assert_eq!(
        lab.given(),
        before,
        "a button sent later: {at} {:?}",
        lab.sent()
    );
    assert_eq!(history(&lab.s).await?["summary"]["queued"], 0, "{at}");
    // One press of the right kind, given three times, is one command.
    if fault != Fault::Restart && (moment == Moment::Exited || !rest) {
        let body = if moment == Moment::Ready {
            prompt("mine")
        } else {
            json!({"tag":"resume","session":SESSION,"operation":"mine"})
        };
        let mut answers = Vec::new();
        for _ in 0..3 {
            answers.push(lab.person(body.clone()).await);
        }
        lab.work(1300).await;
        let seen = history(&lab.s).await?;
        assert_eq!(lab.given(), before + 1, "{at} {answers:?} {seen}");
    }
    Ok(())
}

#[test]
#[ignore = "staged Pack"]
fn no_setting_sends_later_alone_or_together() {
    // Nearly all of the time is waiting, so each setting has its own thread.
    let story = |switches| {
        let clock = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for moment in [Moment::Running, Moment::Ready, Moment::Exited] {
            for fault in [Fault::None, Fault::SignedOut, Fault::Restart] {
                clock.block_on(one(switches, moment, fault)).unwrap();
            }
        }
    };
    std::thread::scope(|scope| {
        for switches in EACH {
            scope.spawn(move || story(switches));
        }
    });
}

/// The same stored wish does send for another provider. So the settings of
/// this fixture are really on, and the test above could fail.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_due_message_of_another_provider_is_sent() -> Result<()> {
    for (kind, sent) in [
        (service::join::ProviderKind::Codex, 3),
        (service::join::ProviderKind::Claude, 2),
    ] {
        let digest = catalog().await?.pin("fixture").unwrap().digest().to_owned();
        let lab = Lab::switched("fixture", EACH[7], |s| {
            *s = s.clone().with_provider_kinds([(digest, kind)]);
        })
        .await?;
        let first = lab.running().await?;
        lab.finish(2, &first).await;
        lab.db.write_with(|tx| {
            let body = serde_json::to_vec(&json!({"text":"timed","content":null}))?;
            let plan = serde_json::to_vec(&json!({"fire_at_ms":0,"delivery":"back"}))?;
            lab.timer(tx, &body, &plan)
        })?;
        lab.work(1300).await;
        assert_eq!(lab.given(), sent, "{:?}", lab.sent());
    }
    Ok(())
}
