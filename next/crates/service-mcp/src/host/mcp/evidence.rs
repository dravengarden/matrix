//! The evidence for choosing a model, as the old Matrix served it in its help.
//! The files are copies; tools/check-isolation keeps them one text.
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const SUMMARY: &str = include_str!("evidence/summary.md");
const FACTS: &str = include_str!("evidence/models.json");
const USE: &str = "Explains preset trade-offs for managed calls; it never authorizes a model. An explicit user choice, session preference or Settings target wins. For Review/Design Review follow calls.capabilities().review_selection and declare risk. An absent tier means the evidence cannot decide: keep the current selection. Keep this revision and do not reread while you hold it.";
const CARDS: &[(&str, &str)] = &[
    ("reviewer", include_str!("evidence/agents/reviewer.json")),
    (
        "design-reviewer",
        include_str!("evidence/agents/design-reviewer.json"),
    ),
    ("analyst", include_str!("evidence/agents/analyst.json")),
    (
        "context-asker",
        include_str!("evidence/agents/context-asker.json"),
    ),
    (
        "implementer",
        include_str!("evidence/agents/implementer.json"),
    ),
    ("explorer", include_str!("evidence/agents/explorer.json")),
    (
        "ui-designer",
        include_str!("evidence/agents/ui-designer.json"),
    ),
];

/// What the topic `models` says beside its declarations.
pub(super) fn add(topic: &mut Value) {
    topic["catalog_revision"] = json!(&format!("{:x}", Sha256::digest(SUMMARY))[..16]);
    topic["use"] = json!(USE);
    topic["summary"] = json!(SUMMARY);
}

/// `models.facts.<id>` and `models.agents.<role>`.
pub(super) fn card(topic: &str) -> Option<Value> {
    if let Some(id) = topic.strip_prefix("models.facts.") {
        let facts: Value = serde_json::from_str(FACTS).ok()?;
        return facts["models"].get(id).cloned();
    }
    let role = topic.strip_prefix("models.agents.")?;
    let (_, card) = CARDS.iter().find(|(name, _)| *name == role)?;
    serde_json::from_str(card).ok()
}

#[test]
fn every_card_is_there() {
    for (role, _) in CARDS {
        assert_eq!(card(&format!("models.agents.{role}")).unwrap()["id"], *role);
    }
    assert_eq!(
        card("models.facts.gpt-6.2-sol").unwrap()["vendor"],
        "openai"
    );
    for unknown in ["models.unknown", "models.facts.no", "models.agents.no"] {
        assert!(card(unknown).is_none());
    }
}
