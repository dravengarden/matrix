//! The one intended difference: a turn ends and the agent never showed its prompt. The
//! Hub goes on at once. The actor keeps the text and sends nothing until somebody has
//! looked for the prompt.
use super::*;

impl Pair {
    fn submits(&mut self) -> (String, Option<String>) {
        let (_, text, new) = self.new_text();
        (self.hub).submit(
            S,
            text.clone(),
            vec![],
            new.cmid.clone(),
            &RequestCaller::Person,
        );
        let command = Command::Submit {
            new,
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        };
        let sent = self.actor(command, Some(&text));
        (text, sent)
    }

    fn becomes(&mut self, status: Status) -> Option<String> {
        self.hub.set_status(S, status, None);
        self.heard(Command::StatusChanged {
            to: rule_status(status),
            reason: stop::Reason::Other,
            by_restart: false,
        })
    }

    fn recovered(&self) -> Vec<String> {
        let drafts = self.state.drafts.iter();
        drafts
            .inspect(|item| assert_eq!(item.kind, actor::Kind::Recovery))
            .map(|item| self.texts[&item.id].clone())
            .collect()
    }

    /// The first prompt arrived, its turn is over and nobody saw it. Another one waits.
    /// `early`: somebody saw it before it arrived, and did not say so again.
    fn unshown(provider: &str, early: bool) -> (Self, String, String) {
        let mut pair = Self::new(provider);
        let (first, sent) = pair.submits();
        assert_eq!(sent.as_ref(), Some(&first));
        pair.check(sent, "the first leaves");
        let (second, sent) = pair.submits();
        pair.check(sent, "the second waits");
        if early {
            let cmid = pair.state.sent.as_ref().unwrap().item.cmid.clone().unwrap();
            let shown = Command::Shown { cmid, origin: None };
            assert_eq!(pair.actor(shown, None), None);
        }
        let req = pair.leaving.take().unwrap();
        let sent = pair.arrives(req, false);
        pair.check(sent, "the first arrived");
        let sent = pair.becomes(Status::Busy);
        pair.check(sent, "its turn runs");

        let sent = pair.becomes(Status::Running);
        assert_eq!(sent, None, "the actor waits");
        let again = Command::Drain {
            by: queue::Drain::Automatic,
            row: None,
            revive: true,
        };
        assert_eq!(pair.actor(again, None), None, "however often it is asked");
        let held = pair.state.sent.as_ref().expect("its text is kept");
        assert_eq!(pair.texts[&held.item.id], first);
        assert_eq!(pair.state.queue.len(), 1);
        assert!(pair.state.drafts.is_empty(), "nobody has looked");
        // The Hub has sent the second one, and `check` takes it.
        assert!(pair.hub.inner.sessions.lock()[S].queue.is_empty());
        (pair, first, second)
    }
}

#[test]
fn only_the_actor_waits_for_a_prompt_that_nobody_showed() {
    for provider in ["codex", "claude-code"] {
        // Once it hears of the echo, nothing differs any more.
        let (mut pair, _, second) = Pair::unshown(provider, false);
        let item = &pair.state.sent.as_ref().unwrap().item;
        let (cmid, origin) = (item.cmid.clone().unwrap(), None);
        let sent = pair.actor(Command::Shown { cmid, origin }, None);
        assert_eq!(sent.as_ref(), Some(&second));
        pair.check(sent, "the second leaves once");

        // Without an echo the first one is a draft, and only a person sends it. An echo
        // that comes after all takes it away, unless somebody has changed it.
        for edited in [false, true] {
            let (mut pair, first, second) = Pair::unshown(provider, false);
            let held = pair.state.sent.as_ref().unwrap();
            let (epoch, cmid) = (held.epoch, held.item.cmid.clone().unwrap());
            let own = vec![cmid.clone()];
            let absent = own.clone();
            let sent = pair.actor(Command::NoTrace { epoch, absent, own }, None);
            assert_eq!(sent, Some(second));
            assert_eq!(pair.recovered(), [first.as_str()]);
            assert!(pair.state.queue.is_empty());

            let id = pair.state.drafts[0].id.clone();
            if edited {
                let (text, by) = (Text::Given, Origin::Owner);
                let sent = pair.actor(Command::EditDraft { id, text, by }, Some("changed"));
                assert_eq!(sent, None);
            }
            let shown = Command::Shown { cmid, origin: None };
            assert_eq!(pair.actor(shown, None), None, "it is not sent again");
            let left: &[&str] = if edited { &["changed"] } else { &[] };
            assert_eq!(pair.recovered(), left, "{provider}, edited {edited}");
            assert!(pair.state.queue.is_empty());
        }
    }
}

/// The word that comes after the arrival is lost. Whoever looks for the prompt then
/// finds it, and the next one leaves later, but once.
#[test]
fn a_prompt_shown_only_before_it_arrived_waits_for_the_search() {
    for provider in ["codex", "claude-code"] {
        let (mut pair, _, second) = Pair::unshown(provider, true);
        let sent = pair.state.sent.as_ref().unwrap();
        let (epoch, item) = (sent.epoch, sent.item.id.clone());
        // As `settle_actor_prompt` says it.
        let found = [
            Command::Delivered {
                epoch,
                from_seq: None,
            },
            Command::Over { epoch: Some(epoch) },
            Command::Shown {
                cmid: item,
                origin: None,
            },
            Command::Drain {
                by: queue::Drain::Automatic,
                row: None,
                revive: false,
            },
        ];
        let mut left: Vec<_> = (found.into_iter())
            .filter_map(|command| pair.actor(command, None))
            .collect();
        assert_eq!(left, [second]);
        assert!(pair.state.drafts.is_empty());
        pair.check(left.pop(), "nothing differs any more");
    }
}
