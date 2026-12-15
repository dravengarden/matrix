//! Owner-only Card projection. Endpoints and credential material are never facts.
use super::{admission::Inputs, eval::Snapshot, *};
use crate::store::supply::{Card, Facet, Protocol};
pub(super) async fn pin(h: &Reader<'_>, name: &str, inputs: &mut Inputs) -> Result<usize> {
    let legacy = if name == "model" {
        adapters::models()?.len()
    } else {
        0
    };
    if !h.profile().await.is_some_and(|p| p.allows("provider")) {
        return Ok(legacy);
    }
    let db = h.state.store.as_ref().ok_or("source_unavailable")?;
    let owner = h.owner;
    let facet = match name {
        "model" => Facet::Model,
        "provider" => Facet::Provider,
        "offering" => Facet::Offering,
        _ => return Err(INVALID),
    };
    let mut after = String::new();
    let mut count = 0;
    loop {
        let rows = db
            .supply_cards(owner, facet, &after, 100)
            .await
            .map_err(refusal("source_unavailable"))?;
        count += rows.len();
        if count > 4096 {
            return Err(EXPENSIVE);
        }
        let done = rows.len() < 100;
        if let Some((pin, _)) = rows.last() {
            after.clone_from(&pin.id)
        }
        inputs.supply.extend(rows);
        if done {
            break;
        }
    }
    if count > 0 {
        let links = db
            .supply_links(owner, facet)
            .await
            .map_err(refusal("source_unavailable"))?;
        if links.len() > 4096 {
            return Err(EXPENSIVE);
        }
        count += links.len();
        for (id, link) in links {
            inputs.supply_links.entry(id).or_default().push(link);
        }
    }
    Ok(count + legacy)
}
pub(super) fn project(p: &Plan, s: &mut Snapshot) {
    for (pin, data) in &p.inputs.supply {
        let mut links = p
            .inputs
            .supply_links
            .get(&pin.id)
            .cloned()
            .unwrap_or_default();
        links.truncate(8);
        let revision = pin.revision;
        let (kind, name, facts, facet) = match data {
            Card::Provider {
                provider_key,
                label,
                ..
            } => {
                links.push("runtime:pi".into());
                (
                    "provider",
                    label,
                    json!({"provider_key":provider_key,"revision":revision}),
                    json!({"provider_key":provider_key}),
                )
            }
            Card::Model {
                canonical_id,
                maker,
                lineage,
            } => (
                "model",
                canonical_id,
                json!({"maker":maker,"revision":revision}),
                json!({"lineage":lineage}),
            ),
            Card::Offering {
                provider,
                model,
                remote_id,
                task,
                protocol,
                pricing_revision,
                context_window,
                ..
            } => {
                links.extend([
                    format!("provider:{}", provider.id),
                    format!("model:{}", model.id),
                ]);
                if matches!(
                    protocol,
                    Protocol::OpenaiChat | Protocol::OpenaiResponses | Protocol::AnthropicMessages
                ) {
                    links.push("runtime:pi".into());
                }
                (
                    "offering",
                    remote_id,
                    json!({"revision":revision,"task":task,"context_window":context_window}),
                    json!({"pricing_revision":pricing_revision,"provider_revision":provider.revision,"model_revision":model.revision}),
                )
            }
        };
        let mut card = adapters::card(kind, &pin.id, name, "ok", facts, links);
        adapters::attach(s, &mut card, "supply", facet, None);
        s.insert(card);
    }
}
