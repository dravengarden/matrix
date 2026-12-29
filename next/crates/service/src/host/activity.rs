use super::{Config, machine::Machines};
use crate::{
    generated::{WorkRead, WorkStop},
    http::Caller,
    join::Joined,
};
use axum::{
    Extension, Json, Router,
    http::{HeaderMap, StatusCode as Code},
    routing::post,
};
use std::sync::Arc;

pub(super) fn routes(cfg: &Config, root: Joined, machines: Arc<Machines>) -> Router {
    if !cfg.activity && !cfg.worker_subagents {
        return Router::new();
    }
    let reader = root.clone();
    let peers = machines.clone();
    let activity = cfg.activity;
    let routes = if activity {
        Router::new().route(
            "/v1/activity",
            post(
                move |Extension(who): Extension<Caller>,
                      headers: HeaderMap,
                      Json(q): Json<WorkRead>| async move {
                    // Background polls can run before launch or between snapshots.
                    // Older readers expect a conflict and Stop never opts in.
                    let absent = if headers
                        .get(crate::http::READS)
                        .is_some_and(|v| v == "activity_absent")
                    {
                        Code::NO_CONTENT
                    } else {
                        Code::CONFLICT
                    };
                    tokio::task::spawn_blocking(move || {
                        let machine = read_machine(&reader, who, &q.session)?;
                        let worker = peers
                            .active_link(&machine)
                            .ok_or(Code::CONFLICT)?
                            .activity_worker(&q.session)
                            .map_err(|e| match e {
                                machine_link::Error::Stale => absent,
                                _ => Code::CONFLICT,
                            })?;
                        reader
                            .work_list(&worker)
                            .map_err(|_| Code::SERVICE_UNAVAILABLE)?
                            .map(Json)
                            .ok_or(absent)
                    })
                    .await
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                },
            ),
        )
    } else {
        Router::new()
    };
    routes.route(
        "/v1/activity/stop",
        post(
            move |Extension(who): Extension<Caller>, Json(q): Json<WorkStop>| async move {
                tokio::task::spawn_blocking(move || {
                    let machine = root
                        .worker_machine(who, &q.session)
                        .map_err(|_| Code::FORBIDDEN)?;
                    if let Some(matches) = root
                        .stop_receipt(&q)
                        .map_err(|_| Code::SERVICE_UNAVAILABLE)?
                    {
                        return if matches {
                            Ok(Code::ACCEPTED)
                        } else {
                            Err(Code::CONFLICT)
                        };
                    }
                    let link = machines.active_link(&machine).ok_or(Code::CONFLICT)?;
                    let worker = link
                        .activity_worker(&q.session)
                        .map_err(|_| Code::CONFLICT)?;
                    let (task, terminal) = root
                        .claim_stop(&worker, &q, activity)
                        .map_err(|_| Code::CONFLICT)?;
                    link.stop_reported(
                        &q.session,
                        &worker,
                        format!("work:{}", q.operation),
                        task,
                        terminal,
                    )
                    .map(|()| Code::ACCEPTED)
                    .map_err(|_| Code::BAD_GATEWAY)
                })
                .await
                .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
            },
        ),
    )
}

fn read_machine(reader: &Joined, who: Caller, session: &str) -> Result<String, Code> {
    reader
        .activity_machine(who, session)
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?
        .ok_or(Code::FORBIDDEN)
}

#[test]
fn activity_storage_failure_is_retryable_but_foreign_session_is_final() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let db = ledger::Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    let reader = Joined::new(db.clone(), Arc::default(), "fixture".into());
    let user = |subject: &str| Caller::Person {
        subject: subject.into(),
    };
    assert_eq!(
        read_machine(&reader, user("reader"), "n-a"),
        Err(Code::SERVICE_UNAVAILABLE)
    );
    db.write_with(|tx| {
        tx.execute_batch("CREATE TABLE service_sessions(session TEXT PRIMARY KEY,registration BLOB NOT NULL) STRICT;")?;
        let reg = serde_json::json!({"owner":{"Person":"reader"},"provider":"fixture","digest":"digest","creation":"one"});
        tx.execute("INSERT INTO service_sessions VALUES(?,?)",("n-a",serde_json::to_vec(&reg)?))?;
        Ok(())
    })?;
    assert_eq!(
        read_machine(&reader, user("other"), "n-a"),
        Err(Code::FORBIDDEN)
    );
    assert_eq!(
        read_machine(&reader, user("reader"), "n-a"),
        Err(Code::SERVICE_UNAVAILABLE)
    );
    Joined::install_events(&db)?;
    assert_eq!(
        read_machine(&reader, user("reader"), "n-a"),
        Err(Code::FORBIDDEN)
    );
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_projects(session,machine,root) VALUES('n-a','work','test')",
            [],
        )?;
        Ok(())
    })?;
    assert_eq!(
        read_machine(&reader, user("reader"), "n-a"),
        Ok("work".into())
    );
    Ok(())
}
