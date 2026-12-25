//! A session whose creation ends early. Whatever its Controller had done, one start
//! later it is with its actor, or it was never there.
use super::*;
use crate::core::Hub;
use crate::model::QueuedMessage;
use crate::server::claude_safety_tests::hub::registration;
use crate::store::session_marks::births::Plan;

const BORN: &str = "born";
const FIRST: &str = "initial:born";

fn plan() -> Plan {
    let row = |id: &str, text: &str| -> QueuedMessage {
        let row = json!({"id": format!("row-{id}"), "text": text, "cmid": id});
        serde_json::from_value(row).unwrap()
    };
    Plan {
        title: "A new session".to_owned(),
        preferences: json!({"model": "small"}),
        paused: false,
        prompt: Some(row(FIRST, "the first prompt")),
        drafts: vec![row("copied", "a copied draft")],
    }
}

/// The steps of the creation before the ledger hears of it.
async fn planned(dir: &Path, machine: &Machine, registered: bool) {
    let controller = runs(dir, machine).await;
    let store = controller.store();
    store.plan_birth(BORN, CODEX, &plan()).await.unwrap();
    let again = store.plan_birth(BORN, CODEX, &plan()).await;
    assert!(again.is_err(), "one ID is one session");
    if registered {
        let mut meta = Hub::prepare_session(registration(CODEX, BORN));
        meta.provider_account_id = ACCOUNT.to_owned().try_into().unwrap();
        meta.provider_auth_generation = Some(1);
        store.insert_session(&meta).await.unwrap();
        assert!(!store.drop_birth(BORN).await.unwrap(), "it is registered");
    }
    controller.end(End::Crash).await;
}

/// The mark, whether there is a plan, and the rows that only an owner in the main
/// Store would write.
fn in_main_store(dir: &Path) -> (Option<String>, i64, Vec<String>) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let one = |query: &str| db.query_row(query, [BORN], |row| row.get(0));
    let mark = "SELECT (SELECT value FROM settings WHERE key='session_ledger:session:' || ?)";
    let plans = "SELECT count(*) FROM session_births WHERE session_id=?";
    let rows = "SELECT queue || drafts || title FROM sessions WHERE id=?";
    let mut rows = db.prepare(rows).unwrap();
    let rows = rows.query_map([BORN], |row| row.get(0)).unwrap();
    let rows = rows.collect::<Result<_, _>>().unwrap();
    let plans = db.query_row(plans, [BORN], |row| row.get(0)).unwrap();
    (one(mark).unwrap(), plans, rows)
}

fn is_held(dir: &Path) -> bool {
    let (mark, plans, _) = in_main_store(dir);
    mark.is_some_and(|mark| mark.contains("being created")) && plans == 1
}

/// Its actor has it, with everything of the plan, and the first prompt waits for a
/// person.
async fn is_with_its_actor(controller: &HubController, dir: &Path, case: &str) {
    let hub = controller.hub();
    assert!(hub.is_actor_session(BORN), "{case}");
    assert_eq!(hub.left_out_reason(BORN), None, "{case}");
    let drafts = [FIRST, "copied"].map(str::to_owned).to_vec();
    assert_eq!(items_of(controller, BORN), [Vec::new(), drafts], "{case}");
    let view = hub.actor_view(BORN).unwrap();
    assert!(!view.paused, "{case}");
    assert_eq!(hub.session_info(BORN).unwrap().meta.title, "A new session");
    assert_eq!(hub.config_preferences(BORN), Some(plan().preferences));
    assert!(hub.output_is_in_ledger(BORN), "{case}");
    let (mark, plans, _) = in_main_store(dir);
    assert!(mark.unwrap().contains("moved"), "{case}");
    assert_eq!(plans, 0, "{case}");
}

#[test]
#[ignore = "the child process of the test below"]
fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let machine = Machine::default();
    process(async {
        let _controller = runs(&dir, &machine).await;
        unreachable!("the kill comes first");
    });
}

fn start_killed(dir: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

#[test]
fn an_interrupted_creation_ends_at_the_actor_and_sends_nothing() {
    let kills = [
        None,
        Some("before the birth commit"),
        Some("after the birth commit"),
        Some("after the birth mark"),
    ];
    for kill in kills {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        gone(dir);
        process(planned(dir, &machine, true));
        gone(dir);
        assert!(is_held(dir));
        let rows = in_main_store(dir).2;
        if let Some(point) = kill {
            start_killed(dir, point);
            gone(dir);
        }
        for start in 0..2 {
            process(async {
                let controller = runs(dir, &machine).await;
                let case = format!("{kill:?}, start {start}");
                is_with_its_actor(&controller, dir, &case).await;
                nothing_leaves(&machine, 0).await;
                controller.end(End::Crash).await;
            });
            gone(dir);
        }
        assert_eq!(
            in_main_store(dir).2,
            rows,
            "no row of the Hub's was written"
        );
    }
}

#[test]
fn a_session_that_was_never_registered_leaves_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    process(planned(dir, &machine, false));
    gone(dir);
    assert!(is_held(dir));
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(!controller.hub().is_left_out(BORN));
        assert!(controller.hub().session_info(BORN).is_none());
        assert_eq!(in_main_store(dir), (None, 0, Vec::new()));
        // The ID is free again.
        let store = controller.store();
        store.plan_birth(BORN, CODEX, &plan()).await.unwrap();
        assert!(store.drop_birth(BORN).await.unwrap());
        assert_eq!(in_main_store(dir), (None, 0, Vec::new()));
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// Nobody but a person decides about it, and the others work.
#[test]
fn a_creation_that_cannot_be_finished_stays_held_and_visible() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    process(planned(dir, &machine, true));
    gone(dir);
    let write = |plan: &str| {
        let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
        db.execute("UPDATE session_births SET plan=?", [plan])
            .unwrap();
    };
    write("{");
    for _ in 0..2 {
        process(async {
            let controller = runs(dir, &machine).await;
            let hub = controller.hub();
            let reason = hub.left_out_reason(BORN).unwrap();
            assert!(reason.contains("not finished"), "{reason}");
            let shown = hub.session_list_for_client(|_| true).into_iter();
            let why = (shown.filter(|meta| meta.id == BORN)).map(|meta| meta.history_unavailable);
            assert_eq!(why.collect::<Vec<_>>(), [Some(reason)]);
            assert!(!hub.is_left_out(MOVED));
            assert!(is_held(dir));
            nothing_leaves(&machine, 0).await;
            controller.end(End::Crash).await;
        });
        gone(dir);
    }
    write(&serde_json::to_string(&plan()).unwrap());
    process(async {
        let controller = runs(dir, &machine).await;
        is_with_its_actor(&controller, dir, "readable again").await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// A release that does not finish it changes nothing, also when the ledger has
/// decided already.
#[test]
fn a_release_without_actors_leaves_an_open_creation_alone() {
    for kill in ["before the birth commit", "after the birth commit"] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        gone(dir);
        process(planned(dir, &machine, true));
        gone(dir);
        start_killed(dir, kill);
        gone(dir);
        let before = in_main_store(dir);
        process(async {
            let controller = serve(dir, &machine, true).await;
            let hub = controller.hub();
            assert!(hub.session_info(BORN).is_none() && hub.is_left_out(BORN));
            assert!(!hub.is_left_out(MOVED));
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(dir);
        assert_eq!(in_main_store(dir), before, "{kill}");
        process(async {
            let controller = runs(dir, &machine).await;
            is_with_its_actor(&controller, dir, kill).await;
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

#[test]
fn a_session_that_began_at_its_actor_goes_to_the_hub_and_can_be_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    process(planned(dir, &machine, true));
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let hub = controller.hub();
        let before = items_of(&controller, BORN);
        let moves = moves(&controller, dir);
        hub.set_status(BORN, crate::agent_model::Status::Exited, None);
        // The actor may hear of the status in the middle of a run, which then ends.
        until("it went to the Hub", async || {
            let done = run(&moves, json!({"to": "main", "sessions": [BORN]})).await;
            done["moved"] == json!([BORN])
        })
        .await;
        moves.shutdown().await;
        assert!(!hub.is_actor_session(BORN));
        assert_eq!(items_of(&controller, BORN), before);
        assert_eq!(hub.session_info(BORN).unwrap().meta.title, "A new session");
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(!controller.hub().is_actor_session(BORN));
        assert_eq!(in_main_store(dir).0, None);
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// Claude is refused where the plan is written, whoever asks.
#[test]
fn only_codex_begins_at_an_actor() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        for provider in ["claude-code", "antigravity", "pi", ""] {
            let store = controller.store();
            let refused = store.plan_birth(BORN, provider, &plan()).await;
            assert!(refused.is_err(), "{provider}");
            assert_eq!(in_main_store(dir), (None, 0, Vec::new()));
        }
        controller.end(End::Release).await;
    });
    gone(dir);
}
