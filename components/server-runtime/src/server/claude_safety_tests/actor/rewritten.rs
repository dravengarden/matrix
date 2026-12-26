//! The answer to a prompt is lost with the connection. The broker began anew meanwhile, so
//! its refusal of the second write says nothing about the first one. Nor does that of the
//! Controller itself, which no longer knows the login of the session.
use super::{
    evidence::{listen, look, nothing_in_the_hub, until},
    lost_workers::{asleep_unheard, kept},
    *,
};
use crate::matrix_session_rules::session::Kind;

#[tokio::test]
async fn a_prompt_that_is_refused_after_a_repeat_becomes_a_draft_of_its_actor() {
    for (claude, by_machine) in [(true, true), (true, false), (false, true)] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        machine.listen(directory.path().join("broker.sock"));
        let (mut actors, told, mut evidence) =
            asleep_unheard(directory.path(), &machine, claude).await;
        listen(&mut actors, told);
        machine.set_silent(true);
        give(&actors.host, "s", "work", &submit("a")).await;
        until("the prompt arrives", || machine.delivered().len() == 1).await;
        machine.set_silent(false);
        let store = actors.hub.store();
        let belongs_to = |machine: &str| {
            format!("UPDATE provider_native_generations SET machine_id = '{machine}'")
        };
        if by_machine {
            machine.refuse_prompts(Some("unhanded: machine floor refused"));
        } else {
            store.execute_for_test(&belongs_to("away")).await.unwrap();
        }
        machine.drop_connection();

        let draft = [(Kind::Recovery, Some("a".to_owned()))];
        for _ in 0..200 {
            look(&actors, &mut evidence).await;
            if kept(&actors) == draft {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        machine.refuse_prompts(None);
        store.execute_for_test(&belongs_to(MACHINE)).await.unwrap();
        for n in 0..3 {
            give(&actors.host, "s", &format!("drain/{n}"), &drain()).await;
            machine.settled().await;
        }
        let case = format!(
            "claude {claude}, {by_machine}: {}",
            actors.hub.explain().await
        );
        assert_eq!(kept(&actors), draft, "{case}");
        assert!(state(&actors.host, "s").queue.is_empty(), "{case}");
        assert_eq!(machine.delivered().len(), 1, "{case}");
        assert_eq!(machine.refusals(), usize::from(by_machine), "{case}");
        nothing_in_the_hub(&actors).await;
        actors.end(End::Release).await;
    }
}
