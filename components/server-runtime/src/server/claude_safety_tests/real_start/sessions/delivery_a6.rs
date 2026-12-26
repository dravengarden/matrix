//! Existing paused sessions outside the trial. A trial return must instead
//! refuse nonempty queues, so these are storage cuts only.
use super::*;

fn intact(controller: &HubController, actor: bool) {
    let hub = controller.hub();
    assert_eq!(hub.is_actor_session(MOVED), actor);
    assert!(!hub.is_left_out(MOVED));
    assert_eq!(items(controller), waiting());
    let (queue, drafts) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
    assert_eq!(queue[0].text, "waits");
    assert_eq!(drafts[0].text, "a draft");
}

fn cut(to: &str, point: &str, actor: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    if to == "main" {
        process(async {
            let controller = runs(dir, &machine).await;
            shifts(&controller, dir, "home").await;
            controller.end(End::Release).await;
        });
    }
    gone(dir);
    killed(dir, to, point);
    for restart in 0..2 {
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let target = to == "home";
            intact(&controller, if restart == 0 { actor } else { target });
            if restart == 0 {
                // Retry the original direction even if the reply alone was lost.
                let operation = moves(&controller, dir);
                let result = run(&operation, json!({"to": to,"sessions":[MOVED]})).await;
                operation.shutdown().await;
                if target != actor {
                    assert_eq!(result["moved"], json!([MOVED]), "{point} {result}");
                }
                intact(&controller, target);
            }
            nothing_leaves(&machine, 0).await;
            controller.end(End::Crash).await;
        });
    }
    gone(dir);
    let (_, _, mark) = stored(dir);
    assert_eq!(
        mark.is_some_and(|m| m.contains("moved")),
        to == "home",
        "{point}"
    );
}

#[test]
fn delivery_a6_move_keeps_full_bodies_after_losing_the_reply() {
    in_pairs(
        [
            ("after the session mark", false),
            ("after the session commit", true),
        ],
        |(point, actor)| cut("home", point, actor),
    );
}

#[test]
fn delivery_a6_return_keeps_full_bodies_after_losing_the_reply() {
    in_pairs(
        [
            ("after the session export", true),
            ("after the return mark", true),
            ("after the return commit", false),
        ],
        |(point, actor)| cut("main", point, actor),
    );
}
