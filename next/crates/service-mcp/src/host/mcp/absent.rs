//! What the old Matrix had and this one has not, and why. An answer that
//! refuses such a name says the reason, so nobody tries it again.

/// The owner left these out (1 January 2027), with component updates.
const LEFT_OUT: &str = "The owner left this out of the new Matrix.";
const DEPLOYED: &str = "This is part of the deployed configuration here; a release changes it.";
const COMPONENTS: &str =
    "The release brings every component here; the owner left out updates of single ones.";
const PLUGINS: &str = "This belongs to updates of single components, which the owner left out. plugins.installations shows what a Machine has.";
const RESETS: &str = "The new Matrix holds no right to spend a reset of an account.";
const KEEPALIVE: &str = "No cache is kept warm by extra requests here, so there is nothing to report. sessions.cache_metrics has what the turns read from it.";
const ADMISSION: &str = "Nothing here reads such a document. The profiles were never switched on in the old Matrix, and the environment of a project belongs to sessions whose agent and files are on different Machines (brain and hands), which are not here yet.";
const TOOLS: &str = "Tools are set for a session here, not in shared profiles.";
const SIGNALS: &str = "The daily digest keeps no state of a finding here. Read diagnostics.signal_digest again after a fix.";
const REVERT: &str = "sessions.config_revert shows the values before a change; set each of them back with sessions.configure. The access mode is for a person.";
const LINEAGE: &str =
    "Read the earlier session of sessions.lineage itself; there is no clamped copy of it here.";

/// What the help says once, so that nobody looks for it.
pub(super) const NAMES: &str = "code, superagent, experiments, workflows and swarm are not part of the new Matrix (owner's decision). Any other old name that is missing says why.";

/// A name, or a whole namespace that ends with a point.
#[rustfmt::skip]
const ABSENT: &[(&str, &str)] = &[
    ("code.", LEFT_OUT),
    ("superagent.", LEFT_OUT),
    ("experiments.", LEFT_OUT),
    ("workflows.", LEFT_OUT),
    ("swarm.", LEFT_OUT),
    ("plugins.install", COMPONENTS),
    ("plugins.uninstall", COMPONENTS),
    ("plugins.uninstall_plan", COMPONENTS),
    ("plugins.call", "No component here answers calls of a page. Use usage.activity for what it was used for."),
    ("plugins.operations", PLUGINS),
    ("plugins.install_operations", PLUGINS),
    ("plugins.history", PLUGINS),
    ("plugins.machine_receipt", PLUGINS),
    ("plugins.recovery_assessment", PLUGINS),
    ("commands.", "As in the old Matrix they are only for a session whose agent and files are on different Machines. They come with that placement (brain and hands), which is not here yet. Use the native shell tool of your agent."),
    ("tools.capabilities_set", "commands waits for sessions whose agent and files are on different Machines; the other switches (swarm, code, post_edit) belong to parts that the owner left out. tools.capabilities shows what a session has."),
    ("machines.maintenance_set", "No Machine has switches of its own here. The update of idle sessions is one switch for all of them, plugins.auto_update_idle_sessions of configuration.service_set. Memory comes back when idle sessions hibernate, after a time that a person sets (sessions.hibernate_after)."),
    ("projects.policy_set", DEPLOYED),
    ("usage.executor_set", "No Machine is pinned for this. The Service asks for the limits of an account where most of its sessions live."),
    ("usage.reset", RESETS),
    ("usage.reset_schedule", RESETS),
    ("usage.reset_cancel", RESETS),
    ("usage.account_reset", RESETS),
    ("usage.account_reset_schedule", RESETS),
    ("usage.account_reset_cancel", RESETS),
    ("cache.", KEEPALIVE),
    ("sessions.cache_protection", KEEPALIVE),
    ("admission.", ADMISSION),
    ("tools.resource_revision", TOOLS),
    ("tools.profile_adopt", TOOLS),
    ("tools.profile_narrow", TOOLS),
    ("diagnostics.signal_triage", SIGNALS),
    ("sessions.config_revert_restore", REVERT),
    ("sessions.lineage_history", LINEAGE),
    ("sessions.lineage_question_pages", LINEAGE),
    ("sessions.lineage_question_page", LINEAGE),
    ("sessions.review_fetch", "The review of the new page fetches no remote branch."),
    ("sessions.review_open", "The new page has no shared review tabs. Use docs.present to show a file."),
    ("sync.", "This was the state of the old page. Here sessions.rename, folders and queue operations change it."),
];

pub(super) fn reason(name: &str) -> Option<&'static str> {
    // A topic such as swarm is its whole namespace.
    let space = format!("{name}.");
    ABSENT
        .iter()
        .find(|(absent, _)| {
            *absent == name
                || *absent == space
                || (absent.ends_with('.') && name.starts_with(absent))
        })
        .map(|(_, reason)| *reason)
}

#[cfg(test)]
mod tests {
    use super::super::{FAMILIES, control, help};
    use super::*;

    /// Every name of the old Matrix either works here or says why not, and
    /// never both.
    #[test]
    fn every_old_operation_is_here_or_has_a_reason() {
        let control = include_str!("old_control.txt").lines().collect::<Vec<_>>();
        assert_eq!(control.len(), 164);
        let mut table = String::new();
        let mut row = |name: &str| {
            let state = reason(name).map_or("works".into(), |why| format!("absent: {why}"));
            table += &format!("{name}\t{state}\n");
        };
        let refused = ["queue.release_hold", "accounts.browser_reset"];
        for name in control {
            let here = control::offers(name) || refused.contains(&name);
            assert!(here != reason(name).is_some(), "{name}");
            row(name);
        }
        let literal = ["api.help", "skills.load", "receipts.get", "skills.prompt"];
        for name in help::old_operations() {
            let here =
                literal.contains(&name) || FAMILIES.iter().any(|f| f.operations.contains(&name));
            assert!(here != reason(name).is_some(), "{name}");
            row(name);
        }
        // For a report: every old name with its state.
        if let Some(path) = std::env::var_os("PARITY_TABLE") {
            std::fs::write(path, table).unwrap();
        }
        // What the skill texts name is here or in the list beside them.
        let texts = crate::join::skills::directory();
        let mut gone = std::collections::BTreeSet::new();
        for text in texts.iter().map(|skill| &skill.skill_md) {
            for word in text.split(|c: char| !(c.is_ascii_lowercase() || ".:_".contains(c))) {
                let word = word.trim_matches(['.', ':']);
                if word.contains('.') && reason(word).is_some() {
                    gone.insert(word.to_owned());
                }
            }
        }
        assert_eq!(Vec::from_iter(gone), crate::join::skills::GONE);
        for topic in ["code", "swarm", "superagent"] {
            assert_eq!(reason(topic), Some(LEFT_OUT));
        }
        assert_eq!(reason("sessions.trash"), None);
    }
}
