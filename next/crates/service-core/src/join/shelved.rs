//! A session in the Trash takes nothing new until it is restored. Every command
//! and every route that writes to a session asks here, inside its own commit and
//! after it looked for its receipt: what was accepted before stays accepted.
use super::*;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response as Answer},
};
use rusqlite::Transaction;

pub(crate) const RESTORE: &str = "not accepted: this session is in Trash, restore it first";
pub(crate) const FULL: &str =
    "not accepted: storage is almost full, keep the text and send it again when there is room";

pub(super) fn open(tx: &Transaction<'_>, session: &str) -> Result<()> {
    ensure!(manage::trashed(tx, session)?.is_none(), RESTORE);
    Ok(())
}

impl Joined {
    /// The same before anything else is asked of a command, so that no other
    /// reason hides this one. A repeated one goes on to its receipt.
    pub(super) fn still_open(&self, session: &str, operation: &str) -> Result<()> {
        if self.db.item(&key(session), &command(operation))?.is_some()
            || self.review_exists(session, operation)?
        {
            return Ok(());
        }
        self.db.read_with(|tx| open(tx, session))
    }
}

/// Commands with a stored receipt that a session in the Trash takes as well.
/// Any other one is refused, a new one too until somebody names it here.
/// `hibernate` says itself what it needs.
pub(super) fn stays(kind: &str) -> bool {
    ["trash", "restore", "rename", "hibernate"].contains(&kind)
}

/// A conflict that says so if the Trash is the reason.
#[derive(Debug)]
pub struct Refused(StatusCode, &'static str);

pub fn conflict(error: anyhow::Error) -> Refused {
    said(StatusCode::CONFLICT, &error)
}
pub(super) fn said(status: StatusCode, error: &anyhow::Error) -> Refused {
    Refused(
        status,
        match error.to_string().as_str() {
            FULL => return Refused(StatusCode::INSUFFICIENT_STORAGE, FULL),
            RESTORE => RESTORE,
            timers::ACCEPTED => timers::ACCEPTED,
            "operation conflict" => "operation conflict",
            _ => "",
        },
    )
}
impl Refused {
    pub(super) fn stating(status: StatusCode, reason: &'static str) -> Self {
        Self(status, reason)
    }
}
impl From<StatusCode> for Refused {
    fn from(status: StatusCode) -> Self {
        Self(status, "")
    }
}
impl IntoResponse for Refused {
    fn into_response(self) -> Answer {
        (self.0, self.1).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::super::purge::shelf::Shelf;
    use super::*;
    use sha2::{Digest, Sha256};
    use tower::ServiceExt;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Does {
        /// Refused until the session is restored.
        Adds,
        /// Moves it, names it, or settles what keeps it there.
        Stays,
        Reads,
        /// Of no session that exists already.
        Else,
    }
    use Does::{Adds, Else, Reads, Stays};

    const MARK: &str = r#"{"id":"kept","revision":1}"#;

    /// Every command there is. A new one fails here until somebody says what it
    /// does with a session in the Trash.
    fn commands() -> Vec<(Does, Value)> {
        let mark: Value = serde_json::from_str(MARK).expect("mark");
        let list = [
            (Adds, "save_draft", json!({"text":"late"})),
            (Adds, "save_draft", json!({"text":"late","draft":mark})),
            (Adds, "drop_draft", json!({"draft":mark})),
            (Adds, "send_now", json!({"prompt":"p"})),
            (Adds, "clear", json!({"expected":["p"]})),
            (Adds, "pause", json!({"paused":true})),
            (Adds, "pause", json!({"paused":false})),
            (Adds, "mute", json!({"muted":true})),
            (Adds, "hibernate", json!({})),
            (Adds, "clear_conversation", json!({})),
            (Adds, "set_option", json!({"option":"model","value":"x"})),
            (Adds, "steer", json!({"prompt":"p","text":"late"})),
            (Adds, "resume", json!({})),
            (Adds, "prompt", json!({"text":"late"})),
            (Adds, "prompt", json!({"text":"kept","draft":mark})),
            (Adds, "withdraw", json!({"prompt":"p"})),
            (Adds, "replace", json!({"prompt":"p","text":"late"})),
            (
                Adds,
                "reorder",
                json!({"expected":["p","q"],"prompts":["q","p"]}),
            ),
            (Adds, "stop", json!({"prompt":"p"})),
            (
                Adds,
                "approve",
                json!({"epoch":1,"sequence":1,"request":"r","option":"o"}),
            ),
            (Adds, "fork", json!({"source":"n-a","session":"n-copy"})),
            (Stays, "trash", json!({})),
            (Stays, "restore", json!({})),
            (Stays, "restore_shown", json!({})),
            (Stays, "rename", json!({"title":"Named"})),
            (Stays, "end_anyway", json!({"end_id":"e"})),
            (Stays, "end_worker", json!({"attempt_id":"t"})),
            (Stays, "dismiss", json!({"input_id":"i"})),
            (Stays, "reevaluate", json!({"input_id":"i"})),
            (Reads, "info", json!({})),
            (Reads, "drafts", json!({})),
            (Reads, "reply", json!({"reference":"r","offset":0})),
            (Reads, "lookup", json!({"operation":"o"})),
            (Reads, "history", json!({})),
            (Reads, "reasons", json!({})),
            (Reads, "list", json!({})),
            (
                Else,
                "create",
                json!({"session":"n-new","provider":"fixture"}),
            ),
        ];
        list.into_iter()
            .map(|(does, tag, mut more)| {
                let all = more.as_object_mut().expect("fields");
                all.insert("tag".into(), tag.into());
                if tag != "list" {
                    all.entry("session").or_insert("n-a".into());
                }
                if does != Reads {
                    all.insert("operation".into(), "late".into());
                }
                (does, more)
            })
            .collect()
    }

    fn configured(shelf: Shelf) -> Result<Shelf> {
        shelf.with(|service| {
            let service = service.with_uploads().with_link("owner")?;
            Ok(service.with_offers(manage::Offers {
                drafts: true,
                queue_control: true,
                rename: true,
                mute: true,
                hibernate: true,
                clear: true,
                fork: true,
                folders: true,
                schedule_draft: true,
                session_replace: true,
                trash: true,
                delete_permanently: true,
                empty_trash: true,
                ..Default::default()
            }))
        })
    }

    fn shelf() -> Result<Shelf> {
        let shelf = configured(Shelf::new()?)?;
        for s in ["n-a", "n-b"] {
            shelf.add(s, &json!([]), &json!([]))?;
        }
        shelf.lift("n-b")?;
        for s in ["n-a", "n-b"] {
            for id in ["kept", "other"] {
                shelf.run(&format!(
                    "INSERT INTO service_drafts VALUES('{s}','{id}',1,CAST('{{\"text\":\"kept\"}}' AS BLOB))"
                ))?;
            }
        }
        Ok(shelf)
    }
    fn holds(shelf: &Shelf, s: &str) -> Result<Option<u64>> {
        shelf.db().read_with(|tx| content::version(tx, s))
    }
    fn person() -> Caller {
        Caller::Person {
            subject: "owner".into(),
        }
    }

    #[tokio::test]
    async fn every_command_says_what_it_does_in_the_trash() -> Result<()> {
        let source = include_str!("../../../service-wire/src/generated.rs");
        let (_, list) = source.split_once("pub enum Request {").context("list")?;
        let (list, _) = list.split_once('}').context("list")?;
        let mut left: std::collections::BTreeSet<&str> = list
            .split(',')
            .filter_map(|line| {
                line.trim()
                    .split('(')
                    .next()
                    .filter(|name| !name.is_empty())
            })
            .collect();
        let seed = shelf()?.close();
        for (does, raw) in commands() {
            let shelf = configured(Shelf::copy_from(&seed)?)?;
            let request: Request =
                serde_json::from_value(raw.clone()).with_context(|| raw.to_string())?;
            let name = format!("{request:?}");
            left.remove(name.split('(').next().context("name")?);
            let before = holds(&shelf, "n-a")?;
            assert!(before.is_some());
            let answer = shelf.service().execute(person(), request).await;
            let said = answer.err().map(|problem| problem.rule);
            match does {
                Adds => assert_eq!(said.as_deref(), Some(RESTORE), "{raw}"),
                _ => assert_ne!(said.as_deref(), Some(RESTORE), "{raw}"),
            }
            if does != Stays {
                assert_eq!(holds(&shelf, "n-a")?, before, "{raw}");
            }
        }
        assert!(left.is_empty(), "say what these do in the Trash: {left:?}");
        Ok(())
    }

    #[tokio::test]
    async fn dp_management_receipts_survive_disabling_the_offers() -> Result<()> {
        let shelf = shelf()?;
        let off = shelf
            .service()
            .clone()
            .with_offers(manage::Offers::default());
        for (i, mut raw) in [
            json!({"tag":"save_draft","text":"keep"}),
            json!({"tag":"drop_draft","draft":{"id":"kept","revision":1}}),
            json!({"tag":"mute","muted":true}),
            json!({"tag":"rename","title":"name"}),
            json!({"tag":"pause","paused":true}),
        ]
        .into_iter()
        .enumerate()
        {
            raw["session"] = json!("n-b");
            raw["operation"] = json!(format!("saved{i}"));
            let req: Request = serde_json::from_value(raw.clone())?;
            let first = shelf
                .service()
                .execute(person(), req.clone())
                .await
                .unwrap();
            let before = holds(&shelf, "n-b")?;
            let again = off.execute(person(), req.clone()).await.unwrap();
            assert_eq!(first, again);
            assert_eq!(holds(&shelf, "n-b")?, before);
            assert!(
                off.execute(
                    Caller::AgentSession {
                        session: "n-a".into()
                    },
                    req
                )
                .await
                .is_err()
            );
            raw["operation"] = json!("other");
            assert!(
                off.execute(person(), serde_json::from_value(raw)?)
                    .await
                    .is_err()
            );
        }
        Ok(())
    }
    #[tokio::test]
    async fn what_was_accepted_before_the_move_stays_accepted() -> Result<()> {
        let shelf = shelf()?;
        let save = |text: &str| {
            serde_json::from_value::<Request>(
                json!({"tag":"save_draft","session":"n-b","operation":"mine","text":text}),
            )
        };
        assert!(
            shelf
                .service()
                .execute(person(), save("text")?)
                .await
                .is_ok()
        );
        shelf.run("INSERT INTO service_trash VALUES('n-b',1)")?;
        let before = holds(&shelf, "n-b")?;
        // The page asks again because the answer was lost. The text is there.
        assert!(
            shelf
                .service()
                .execute(person(), save("text")?)
                .await
                .is_ok()
        );
        let other = shelf.service().execute(person(), save("other")?).await;
        assert_eq!(
            other.err().map(|p| p.rule).as_deref(),
            Some("operation conflict")
        );
        assert_eq!(holds(&shelf, "n-b")?, before);
        // The early answer leaves a repeated one to its receipt as well.
        shelf.run("INSERT INTO service_reviews VALUES('n-b','set','set_option',x'00')")?;
        for (operation, refused) in [("set", false), ("new", true)] {
            let ask = json!({"tag":"set_option","session":"n-b","operation":operation,"option":"model","value":"x"});
            let ask = serde_json::from_value(ask)?;
            let answer = shelf.service().execute(person(), ask).await;
            let said = answer.err().map(|problem| problem.rule);
            assert_eq!(said.as_deref() == Some(RESTORE), refused, "{operation}");
        }
        Ok(())
    }

    /// Every route that a page can use. `Adds` asks for the guard in its own file.
    const ROUTES: &[(Does, &str, &str)] = &[
        (Else, "/v1/commands", "../../service-wire/src/lib.rs"),
        (Else, "/v1/me", "../../signin/src/oidc.rs"),
        (Else, "/v1/timings", "../../timings/src/lib.rs"),
        (
            Else,
            "/v1/account",
            "../../service-host/src/host/account.rs",
        ),
        (
            Else,
            "/v1/account/{}",
            "../../service-host/src/host/account.rs",
        ),
        (
            Reads,
            "/v1/activity",
            "../../service-host/src/host/activity.rs",
        ),
        (
            Stays,
            "/v1/activity/stop",
            "../../service-host/src/host/activity.rs",
        ),
        (Adds, "/v1/calls/dismiss", "join/call_visibility.rs"),
        (Reads, "/v1/calls/hidden", "join/call_visibility.rs"),
        (
            Stays,
            "/v1/calls/stop",
            "../../service-host/src/host/call_stop.rs",
        ),
        (
            Reads,
            "/v1/changes",
            "../../service-host/src/host/checkout.rs",
        ),
        (Stays, "/v1/automations", "join/automations/mod.rs"),
        // Runs only beside a live worker, which such a session has not.
        (
            Stays,
            "/v1/checks/{session}",
            "../../service-host/src/host/checks.rs",
        ),
        (Adds, "/v1/commands/retry", "join/actor.rs"),
        (Reads, "/v1/children/lookup", "join/observations.rs"),
        (Reads, "/v1/children/read", "join/observations.rs"),
        (
            Else,
            "/v1/context",
            "../../service-host/src/host/machine/memory.rs",
        ),
        (Adds, "/v1/delivery-policy", "join/delivery_policy.rs"),
        (Reads, "/v1/diff", "../../service-host/src/host/checkout.rs"),
        (Reads, "/v1/documents", "join/documents.rs"),
        // Drafts of the library belong to a person and to no session.
        (Else, "/v1/drafts/library", "join/library/mod.rs"),
        (
            Adds,
            "/v1/drafts/library/session/change",
            "join/library/session.rs",
        ),
        (Else, "/v1/drafts/library/mutations", "join/library/mod.rs"),
        (Else, "/v1/drafts/library/purge", "join/library/mod.rs"),
        (Else, "/v1/drafts/library/{id}", "join/library/mod.rs"),
        (
            Else,
            "/v1/drafts/library/{id}/history/index",
            "join/library/mod.rs",
        ),
        (
            Else,
            "/v1/drafts/library/{id}/history/{rev}",
            "join/library/mod.rs",
        ),
        (Adds, "/v1/drafts/move", "join/draft_move.rs"),
        (Adds, "/v1/drafts/order", "join/draft_order.rs"),
        (Adds, "/v1/drafts/time", "join/timers.rs"),
        (
            Else,
            "/v1/extension-management",
            "../../service-host/src/host/extension.rs",
        ),
        (
            Else,
            "/v1/extension-management/{machine}/{plugin}/history",
            "../../service-host/src/host/extension.rs",
        ),
        (
            Else,
            "/v1/extension-management/{machine}/{plugin}/{action}",
            "../../service-host/src/host/extension.rs",
        ),
        (
            Reads,
            "/v1/extensions",
            "../../service-host/src/host/checkout.rs",
        ),
        (Reads, "/v1/file", "../../service-host/src/host/checkout.rs"),
        (Reads, "/v1/files", "../../service-host/src/host/files.rs"),
        (Adds, "/v1/folders", "join/folders.rs"),
        (Adds, "/v1/handoff", "join/handoff.rs"),
        (Reads, "/v1/delegated", "join/control/delegated.rs"),
        (Reads, "/v1/linked", "join/linked.rs"),
        (Reads, "/v1/cache", "join/renewal/view.rs"),
        (Stays, "/v1/cache/choice", "join/renewal/view.rs"),
        (Else, "/v1/settings/cache", "join/renewal/view.rs"),
        // The browser of an account, which no session holds.
        (
            Else,
            "/v1/machine-browser/index",
            "../../service-host/src/host/browser.rs",
        ),
        (
            Else,
            "/v1/machine-browser/left",
            "../../service-host/src/host/browser.rs",
        ),
        (
            Else,
            "/v1/machine-browser/left/reset",
            "../../service-host/src/host/browser.rs",
        ),
        (
            Else,
            "/v1/machine-browser/{account}",
            "../../service-host/src/host/browser.rs",
        ),
        (
            Else,
            "/v1/machine-browser/{account}/stream",
            "../../service-host/src/host/browser.rs",
        ),
        (
            Else,
            "/v1/machine-browser/{account}/{action}",
            "../../service-host/src/host/browser.rs",
        ),
        (Adds, "/v1/pins", "join/pins.rs"),
        (Reads, "/v1/pins/list", "join/pins.rs"),
        (Reads, "/v1/pins/read", "join/pins.rs"),
        (Adds, "/v1/pins/unpin", "join/pins.rs"),
        (Adds, "/v1/pins/repin", "join/pins.rs"),
        (Stays, "/v1/pins/remove", "join/pins.rs"),
        (
            Else,
            "/v1/projects",
            "../../service-host/src/host/storage.rs",
        ),
        (
            Reads,
            "/v1/pulls",
            "../../service-host/src/host/checkout.rs",
        ),
        (Else, "/v1/push", "../../service-host/src/host/push.rs"),
        (
            Else,
            "/v1/push/presence",
            "../../service-host/src/host/push.rs",
        ),
        (Adds, "/v1/queue/lease", "join/queue_lease.rs"),
        (
            Reads,
            "/v1/repository/commit",
            "../../service-host/src/host/checkout.rs",
        ),
        (Reads, "/v1/repository/explain", "join/explain.rs"),
        (
            Reads,
            "/v1/repository/file-blob",
            "../../service-host/src/host/checkout.rs",
        ),
        (
            Reads,
            "/v1/repository/log",
            "../../service-host/src/host/checkout.rs",
        ),
        (
            Reads,
            "/v1/repository/patch",
            "../../service-host/src/host/checkout.rs",
        ),
        // An agent call of the session, which `calls` refuses at rest.
        (
            Stays,
            "/v1/reviews",
            "../../service-host/src/host/reviews.rs",
        ),
        (
            Reads,
            "/v1/reviews/read",
            "../../service-host/src/host/reviews.rs",
        ),
        (Adds, "/v1/session-tools", "join/session_tools.rs"),
        (
            Else,
            "/v1/settings/about",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/agent-defaults",
            "../../service-host/src/host/storage/agents.rs",
        ),
        (
            Else,
            "/v1/settings/agents",
            "../../service-host/src/host/storage/agents.rs",
        ),
        (
            Else,
            "/v1/settings/agent-use",
            "../../service-host/src/host/storage/agent_use.rs",
        ),
        (
            Else,
            "/v1/settings/capacity",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/evals",
            "../../service-host/src/host/storage/fleet.rs",
        ),
        (
            Else,
            "/v1/settings/experiments",
            "../../service-host/src/host/storage/fleet.rs",
        ),
        (
            Else,
            "/v1/settings/experiments/{*command}",
            "../../service-host/src/host/storage/fleet.rs",
        ),
        (
            Else,
            "/v1/settings/layout",
            "../../service-host/src/host/storage/layout.rs",
        ),
        (
            Else,
            "/v1/settings/machines",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/maintenance",
            "../../service-host/src/host/storage/fleet.rs",
        ),
        (
            Else,
            "/v1/settings/metrics",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/observability",
            "../../service-host/src/host/storage/fleet.rs",
        ),
        (
            Else,
            "/v1/settings/ui-history",
            "../../service-host/src/host/storage/ui_history.rs",
        ),
        (
            Else,
            "/v1/settings/providers",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/skills",
            "../../service-host/src/host/skills.rs",
        ),
        (
            Else,
            "/v1/settings/translation",
            "../../service-host/src/host/translation.rs",
        ),
        (
            Else,
            "/v1/settings/upgrades",
            "../../service-host/src/host/storage/fleet.rs",
        ),
        (
            Else,
            "/v1/settings/limits/{label}",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/resets",
            "../../service-host/src/host/storage/resets.rs",
        ),
        (
            Else,
            "/v1/settings/resets/{label}",
            "../../service-host/src/host/storage/resets.rs",
        ),
        (
            Else,
            "/v1/settings/usage",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (
            Else,
            "/v1/settings/usage/{label}",
            "../../service-host/src/host/storage/dashboard.rs",
        ),
        (Adds, "/v1/side", "join/side.rs"),
        (
            Stays,
            "/v1/side/control",
            "../../service-host/src/host/side.rs",
        ),
        (Reads, "/v1/images/{name}", "join/widgets/artifacts.rs"),
        // A confirmed choice submits a prompt through Joined::execute.
        (
            Adds,
            "/v1/widgets/{session}/{id}/interactions",
            "join/mod.rs",
        ),
        (
            Reads,
            "/v1/side/read",
            "../../service-host/src/host/side.rs",
        ),
        (Reads, "/v1/transcript", "join/reads.rs"),
        (Reads, "/v1/transcript/follow", "join/reads.rs"),
        (Reads, "/v1/transcript/search", "join/reads.rs"),
        // Copies of a text for reading. They belong to a person, not a session.
        (
            Else,
            "/v1/translation/documents",
            "../../service-host/src/host/translation.rs",
        ),
        (
            Else,
            "/v1/translation/documents/{id}",
            "../../service-host/src/host/translation.rs",
        ),
        (
            Else,
            "/v1/translation/documents/{id}/events",
            "../../service-host/src/host/translation.rs",
        ),
        (
            Else,
            "/v1/translation/documents/{id}/focus",
            "../../service-host/src/host/translation.rs",
        ),
        (
            Else,
            "/v1/translation/documents/{id}/retranslate",
            "../../service-host/src/host/translation.rs",
        ),
        (
            Else,
            "/v1/translation/usage",
            "../../service-host/src/host/translation.rs",
        ),
        // Restore and the deletion itself.
        (Stays, "/v1/trash", "../../service-host/src/host/trash.rs"),
        (
            Reads,
            "/v1/trash/checkouts",
            "../../service-host/src/host/trash.rs",
        ),
        (
            Reads,
            "/v1/trash/clocks",
            "../../service-host/src/host/trash.rs",
        ),
        (Reads, "/v1/tree", "../../service-host/src/host/checkout.rs"),
        (Adds, "/v1/uploads/{digest}", "join/transfer.rs"),
        (Reads, "/v1/watch", "join/reads.rs"),
    ];
    /// Parts of a path that a comparison uses, one of a test, and what the
    /// translator is asked, which is no route here.
    const PARTS: [&str; 13] = [
        "/v1/",
        "/v1/../health",
        "/v1/account/",
        "/v1/account/{scope}",
        "/v1/settings/security",
        "/v1/{}",
        "/v1/uploads/",
        "/v1/uploads/a",
        "/v1/uploads/{}",
        "/v1/documents?library=",
        "/v1/documents?library={library}",
        "/v1/translations",
        "/v1/usage",
    ];

    fn paths(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                paths(&path, found)?;
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("service-core/src/join/shelved.rs")
                && !path.ends_with("timings/src/tests.rs")
                && !path.ends_with("signin/src/tests.rs")
            {
                let text = std::fs::read_to_string(&path)?;
                found.extend(
                    text.split("\"/v1/")
                        .skip(1)
                        .filter_map(|rest| rest.split('"').next())
                        .map(|rest| format!("/v1/{rest}")),
                );
            }
        }
        Ok(())
    }

    #[test]
    fn every_route_says_what_it_does_in_the_trash() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = std::collections::BTreeSet::new();
        for src in super::super::return_check::sources()? {
            paths(&src, &mut found)?;
        }
        for (does, route, file) in ROUTES {
            assert!(found.remove(*route), "{route} is gone");
            let guards = std::fs::read_to_string(root.join(file))?.contains("shelved::open(");
            assert!(*does != Adds || guards, "{route} writes without the guard");
        }
        for part in PARTS {
            found.remove(part);
        }
        assert!(
            found.is_empty(),
            "say what these do in the Trash: {found:?}"
        );
        Ok(())
    }

    /// One page's request for this session.
    async fn send(shelf: &Shelf, path: &str, body: String, s: &str) -> Result<(u16, String)> {
        let service = shelf.service();
        let routes = service
            .timer_routes(true)
            .merge(service.transfer_routes(true))
            .merge(service.draft_order_routes(true))
            .merge(service.lease_routes(true))
            .merge(service.delivery_policy_routes(true))
            .merge(service.pin_routes(true))
            .merge(service.visibility_routes(true))
            .merge(service.handoff_routes(true))
            .merge(service.upload_routes());
        let upload = path.starts_with("/v1/uploads/");
        let request = axum::http::Request::builder()
            .method(if upload { "PUT" } else { "POST" })
            .uri(path)
            .header(
                "content-type",
                if upload {
                    "image/png"
                } else {
                    "application/json"
                },
            )
            .header("matrix-session", s)
            .extension(person())
            .body(axum::body::Body::from(body))?;
        let answer = routes.oneshot(request).await?;
        let status = answer.status().as_u16();
        let bytes = axum::body::to_bytes(answer.into_body(), 65536).await?;
        Ok((status, String::from_utf8(bytes.to_vec())?))
    }

    #[tokio::test]
    async fn dp_only_the_session_that_already_has_the_upload_can_repeat_in_trash() -> Result<()> {
        let shelf = shelf()?;
        let path = format!("/v1/uploads/{:x}", Sha256::digest("picture"));
        let first = send(&shelf, &path, "picture".into(), "n-b").await?;
        assert_eq!(first.0, 200);
        shelf.run("INSERT INTO service_trash VALUES('n-b',1)")?;
        let before = holds(&shelf, "n-b")?;
        assert_eq!(send(&shelf, &path, "picture".into(), "n-b").await?, first);
        assert_eq!(holds(&shelf, "n-b")?, before);
        assert_eq!(send(&shelf, &path, "picture".into(), "n-a").await?.0, 409);
        Ok(())
    }

    #[tokio::test]
    async fn without_room_a_file_that_is_here_gets_its_receipt() -> Result<()> {
        let shelf = shelf()?;
        let path = |data: &str| format!("/v1/uploads/{:x}", Sha256::digest(data));
        let first = send(&shelf, &path("picture"), "picture".into(), "n-b").await?;
        assert_eq!(first.0, 200);
        let shelf = shelf.with(|service| Ok(service.with_storage(|| true)))?;
        let again = send(&shelf, &path("picture"), "picture".into(), "n-b").await?;
        assert_eq!(again, first);
        let new = send(&shelf, &path("other"), "other".into(), "n-b").await?;
        assert_eq!(new, (507, FULL.into()));
        Ok(())
    }

    async fn move_draft(shelf: &Shelf, q: Value, subject: &str) -> Result<(u16, Value)> {
        let request = axum::http::Request::post("/v1/drafts/library/session/change")
            .header("content-type", "application/json")
            .header(
                "matrix-library",
                format!("{:x}", Sha256::digest(format!("matrix.gui.off:{subject}"))),
            )
            .extension(Caller::Person {
                subject: subject.into(),
            })
            .body(axum::body::Body::from(q.to_string()))?;
        let reply = shelf
            .service()
            .library_routes(true)
            .oneshot(request)
            .await?;
        let status = reply.status().as_u16();
        let bytes = axum::body::to_bytes(reply.into_body(), 65536).await?;
        Ok((
            status,
            serde_json::from_slice::<Value>(&bytes).unwrap_or_default(),
        ))
    }

    #[tokio::test]
    async fn undo_keeps_the_mark_of_a_send_that_may_have_run() -> Result<()> {
        let shelf = shelf()?;
        shelf
            .run("UPDATE service_drafts SET id='recovery-c1' WHERE session='n-b' AND id='kept'")?;
        let trash = json!({"action":"trash","session":"n-b","id":"recovery-c1","operation_id":"archive","expected_text":"kept","expected_content":[],"expected_schedule":null,"title":"Kept","attachments":[]});
        let (code, said) = move_draft(&shelf, trash, "owner").await?;
        assert_eq!(code, 200, "{said}");
        let doc = &said["draft"];
        let undo = json!({"action":"restore","operation_id":"undo","id":doc["id"],"session_id":"n-b","expected_revision":doc["revision"],"expected_trashed_at_ms":doc["trashed_at_ms"]});
        let first = move_draft(&shelf, undo.clone(), "owner").await?;
        assert_eq!(first.0, 200, "{first:?}");
        assert_eq!(move_draft(&shelf, undo, "owner").await?, first);
        let rows = shelf.texts("SELECT id FROM service_drafts WHERE session='n-b' AND body IS NOT NULL AND id<>'other'")?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starts_with("recovery-"), "{rows:?}");
        assert_eq!(first.1["restored_draft_id"], json!(rows[0]));
        Ok(())
    }

    #[tokio::test]
    async fn a_draft_in_trash_keeps_its_file_but_not_the_upload_of_a_deleted_session() -> Result<()>
    {
        let shelf = shelf()?;
        let hash = format!("{:x}", Sha256::digest("abc"));
        let more = json!({"text":"kept","content":[{"type":"file","digest":hash,"name":"a.txt"}]});
        shelf.run(&format!(
            "INSERT INTO service_uploads(digest,media,data) VALUES('{hash}','text/plain',CAST('abc' AS BLOB));
             INSERT INTO service_link_uploads VALUES('owner','n-b','{hash}',3);
             UPDATE service_drafts SET body=CAST('{more}' AS BLOB) WHERE session='n-b' AND id='kept'"
        ))?;
        let block = json!({"type":"resource","resource":{"uri":"attachment:///a.txt","mimeType":"text/plain","blob":"YWJj"}});
        let trash = json!({"action":"trash","session":"n-b","id":"kept","operation_id":"archive","expected_text":"kept","expected_content":[block],"expected_schedule":null,"title":"Kept","attachments":[{"id":"att-1","block":block}]});
        let (code, said) = move_draft(&shelf, trash, "owner").await?;
        assert_eq!(code, 200, "{said}");
        shelf.db().write_with(|tx| {
            tx.execute("INSERT INTO service_trash VALUES('n-b',1)", [])?;
            super::super::purge::moved(tx, "n-b", 1, "n-b")
        })?;
        shelf.erase(&["n-b"])?;
        // The draft has the file itself. Nothing would ever remove the upload.
        assert!(
            shelf
                .texts("SELECT digest FROM service_uploads")?
                .is_empty()
        );
        let docs = shelf.texts("SELECT CAST(document AS TEXT) FROM library_documents")?;
        assert_eq!(docs.len(), 1);
        assert!(docs[0].contains("YWJj"));
        Ok(())
    }

    #[tokio::test]
    async fn session_draft_trash_and_undo_are_conditional_and_replay_once() -> Result<()> {
        let shelf = shelf()?;
        let send_as = async |q, subject: &str| move_draft(&shelf, q, subject).await;
        let post = async |q| send_as(q, "owner").await;
        let mut q = json!({"action":"trash","session":"n-b","id":"kept","operation_id":"archive","expected_text":"old","expected_content":[],"expected_schedule":null,"title":"Kept","attachments":[]});
        assert_eq!(post(q.clone()).await?.0, 409);
        q["expected_text"] = json!("kept");
        q["session"] = json!("n-a");
        assert_eq!(post(q.clone()).await?.0, 409);
        q["session"] = json!("n-b");
        assert_eq!(send_as(q.clone(), "another").await?.0, 403);
        let hash = format!("{:x}", Sha256::digest("abc"));
        let more = json!({"text":"kept","content":[{"type":"file","digest":hash,"name":"a!.txt"}]});
        shelf.db().write_with(|tx| {
            tx.execute(
                "INSERT INTO service_uploads(digest,media,data) VALUES(?,'text/plain',?)",
                (&hash, b"abc".as_slice()),
            )?;
            tx.execute(
                "UPDATE service_drafts SET body=? WHERE session='n-b' AND id='kept'",
                [serde_json::to_vec(&more)?],
            )?;
            Ok(())
        })?;
        assert_eq!(post(q.clone()).await?.0, 409);
        let block = json!({"type":"resource","resource":{"uri":"attachment:///a!.txt","mimeType":"text/plain","blob":"YWJj"}});
        q["expected_content"] = json!([block]);
        q["attachments"] = json!([{"id":"att-1","block":{}}]);
        assert_eq!(post(q.clone()).await?.0, 409);
        q["attachments"][0]["block"] = block;
        let archived = post(q.clone()).await?;
        q["attachments"][0]["id"] = json!("att-2");
        assert_eq!(archived.0, 200, "{archived:?}");
        assert_eq!(post(q.clone()).await?, archived);
        let doc = &archived.1["draft"];
        let mut undo = json!({"action":"restore","operation_id":"undo","id":doc["id"],"session_id":"n-b","expected_revision":doc["revision"],"expected_trashed_at_ms":0});
        assert_eq!(post(undo.clone()).await?.0, 409);
        undo["expected_trashed_at_ms"] = doc["trashed_at_ms"].clone();
        assert_eq!(send_as(undo.clone(), "another").await?.0, 403);
        shelf.run("DELETE FROM service_uploads")?;
        let restored = post(undo.clone()).await?;
        assert_eq!(restored.0, 200, "{restored:?}");
        assert_eq!(post(undo).await?, restored);
        assert_eq!(post(q).await?.0, 410);
        shelf.db().read_with(|tx| {
            assert_eq!(uploads::read(tx, &hash)?.1, b"abc");
            let bytes: Vec<u8> = tx.query_row(
                "SELECT body FROM service_drafts WHERE session='n-b' AND id GLOB 'restore-*'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(serde_json::from_slice::<Value>(&bytes)?, more);
            assert_eq!(
                tx.query_row(
                    "SELECT count(*) FROM service_drafts WHERE session='n-b' AND body IS NOT NULL",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                2
            );
            assert_eq!(
                tx.query_row("SELECT count(*) FROM library_documents", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            Ok(())
        })
    }

    #[tokio::test]
    async fn without_room_a_saved_draft_gets_its_receipt() -> Result<()> {
        let binding = format!("{:x}", Sha256::digest("matrix.gui.off:owner"));
        let save = async |shelf: &Shelf, op: &str, rev: i64, change: Value| {
            let request = axum::http::Request::post("/v1/drafts/library/mutations")
                .header("content-type", "application/json")
                .header("matrix-library", &binding)
                .extension(person())
                .body(axum::body::Body::from(
                    json!({"document_id":"doc","operation_id":op,"expected_revision":rev,"change":change})
                        .to_string(),
                ))?;
            let answer = shelf
                .service()
                .library_routes(true)
                .oneshot(request)
                .await?;
            let status = answer.status().as_u16();
            let bytes = axum::body::to_bytes(answer.into_body(), 65536).await?;
            anyhow::Ok((status, serde_json::from_slice::<Value>(&bytes)?))
        };
        let text = |body: &str| json!({"type":"create","kind":"document","title":"t","parent_id":null,"body":body,"attachments":[]});
        let shelf = shelf()?;
        let first = save(&shelf, "one", 0, text("a")).await?;
        assert_eq!(first.0, 200, "{first:?}");
        let shelf = shelf.with(|service| Ok(service.with_storage(|| true)))?;
        assert_eq!(save(&shelf, "one", 0, text("a")).await?, first);
        let new = save(&shelf, "two", 1, json!({"type":"rename","title":"u"})).await?;
        assert_eq!(new.0, 507);
        assert!(new.1["error"].as_str().unwrap().contains("almost full"));
        assert_eq!(
            save(&shelf, "three", 1, json!({"type":"trash"})).await?.0,
            200
        );
        Ok(())
    }

    #[tokio::test]
    async fn no_route_adds_to_a_session_in_the_trash() -> Result<()> {
        let mark: Value = serde_json::from_str(MARK)?;
        let picture = format!("/v1/uploads/{:x}", Sha256::digest("picture"));
        let ways = [
            ("/v1/drafts/time", json!({"operation":"o","draft":mark})),
            (
                "/v1/drafts/move",
                json!({"operation":"o","draft":mark,"to_session":"n-c"}),
            ),
            (
                "/v1/drafts/order",
                json!({"expected":0,"order":["other","kept"]}),
            ),
            (
                "/v1/queue/lease",
                json!({"editing":{"id":"p","token":"t"},"owner":"page","action":"acquire"}),
            ),
            (
                "/v1/delivery-policy",
                json!({"policy":{"mode":"next_turn","revision":0}}),
            ),
            ("/v1/pins", json!({"first":1,"last":1})),
            (
                "/v1/calls/dismiss",
                json!({"operation":"o","call_ids":["c"],"dismissed":true}),
            ),
            (
                "/v1/handoff",
                json!({"action":"stage","revision":0,"sources":[]}),
            ),
            (picture.as_str(), Value::Null),
        ];
        let seed = shelf()?;
        seed.add("n-c", &json!([]), &json!([]))?;
        seed.lift("n-c")?;
        let seed = seed.close();
        for (path, body) in ways {
            for s in ["n-a", "n-b"] {
                let shelf = configured(Shelf::copy_from(&seed)?)?;
                let mut body = body.clone();
                let text = if body.is_null() {
                    "picture".to_owned()
                } else {
                    body["session"] = s.into();
                    body.to_string()
                };
                let before = (holds(&shelf, "n-a")?, holds(&shelf, "n-c")?);
                assert!(before.0.is_some() && before.1.is_some());
                let (status, said) = send(&shelf, path, text, s).await?;
                if s == "n-a" {
                    assert!(status == 409 || status == 503, "{path} {status}");
                    assert_eq!(said, RESTORE, "{path}");
                    assert_eq!(
                        (holds(&shelf, "n-a")?, holds(&shelf, "n-c")?),
                        before,
                        "{path}"
                    );
                } else {
                    assert_ne!(said, RESTORE, "{path}");
                }
            }
        }
        // To the Trash as well, and into a folder.
        let shelf = shelf()?;
        let before = holds(&shelf, "n-a")?;
        let body = json!({"operation":"o","session":"n-b","to_session":"n-a","draft":mark});
        let (_, said) = send(&shelf, "/v1/drafts/move", body.to_string(), "n-b").await?;
        assert_eq!(said, RESTORE);
        let ask = json!({"operation":"o","change":{"tag":"file","sessions":["n-a"]}});
        let filed = shelf
            .service()
            .arrange(&person(), &serde_json::from_value(ask)?);
        assert_eq!(filed.err().map(|e| e.to_string()).as_deref(), Some(RESTORE));
        assert_eq!(holds(&shelf, "n-a")?, before);
        Ok(())
    }
}
