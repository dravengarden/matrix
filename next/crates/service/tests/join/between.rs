//! What comes between two steps of one operation.
use super::*;

/// Text for a running turn that waits for its first byte. A report alone does
/// not refuse it. What was accepted in between does, with a report or without.
#[test]
#[ignore = "staged Pack"]
fn what_is_accepted_before_the_first_byte_of_a_steer_decides() -> Result<()> {
    let usage = || event(2, json!({"event":"context_usage","used":1,"size":2}));
    run(async {
        for frame in [true, false] {
            for (name, sent) in [
                ("nothing", true),
                ("stop", false),
                ("end", false),
                ("trash", false),
                ("review", false),
                ("turn over", false),
            ] {
                let scene = Scene::with(true).await?;
                let svc = &scene.lab.service;
                let steer = json!({"tag":"steer","session":SESSION,"operation":"edit","prompt":"one","text":"additional"});
                call(svc, steer).await?;
                let steer = svc.reserve(SESSION)?.expect("the steer");
                let id = steer.request().attempt.attempt_id.clone();
                let before = scene.peer.bytes();
                scene.peer.stall_after(before);
                let mut sending = std::pin::pin!(steer.send(&scene.link));
                std::future::poll_fn(|cx| {
                    assert!(sending.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
                let row = |sql: &'static str| {
                    scene.lab.db.write_with(|tx| {
                        tx.execute(sql, [SESSION])?;
                        Ok(())
                    })
                };
                match name {
                    "stop" => {
                        call(svc, stop()).await?;
                    }
                    "end" => {
                        let end = json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":scene.turn});
                        call(svc, end).await?;
                    }
                    "trash" => row("INSERT INTO service_trash VALUES(?,1)")?,
                    "review" => {
                        row("INSERT INTO service_unbound(session,worker,position) VALUES(?,'w',1)")?
                    }
                    "turn over" => scene.feed(&ended(2, &scene.turn)),
                    _ => {}
                }
                if frame && name != "turn over" {
                    scene.feed(&usage());
                }
                scene.peer.resume();
                let out = sending.await?;
                let said = format!("{name}, frame {frame}: {out:?}");
                let steers = (scene.peer.commands().iter())
                    .filter(|c| c["command"] == "steer")
                    .count();
                assert_eq!(steers, usize::from(sent), "{said}");
                if sent {
                    unknown(out);
                } else {
                    assert!(matches!(out, Outcome::NotWritten(_)), "{said}");
                    assert_eq!(scene.peer.bytes(), before, "{said}");
                    assert!(
                        matches!(scene.lab.receipt(&id), Some(Outcome::NotWritten(_))),
                        "{said}"
                    );
                }
            }
        }
        Ok(())
    })
}
