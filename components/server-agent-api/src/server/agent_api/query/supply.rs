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
fn bound_links(links: &mut Vec<String>) {
    let mut counts = std::collections::BTreeMap::new();
    links.retain(|link| {
        let Some((kind, _)) = link.split_once(':') else {
            return false;
        };
        let count = counts.entry(kind.to_owned()).or_insert(0);
        *count += 1;
        *count <= 8
    });
}

fn offering_label(remote: &str) -> &str {
    match remote {
        "@cf/deepseek-ai/deepseek-r1-distill-qwen-32b" => "DeepSeek R1 Distill Qwen 32B",
        name if adapters::safe(name) => name,
        _ => "Model offering",
    }
}

pub(super) fn project(p: &Plan, s: &mut Snapshot) {
    let visible = adapters::p10_facets::filter_authorized_supply(
        p.inputs.supply.clone(),
        p.inputs.p10_is_owner,
        &p.inputs.p10_grantee_grants,
    );
    for (pin, data) in &visible {
        let mut links = p
            .inputs
            .supply_links
            .get(&pin.id)
            .cloned()
            .unwrap_or_default();
        bound_links(&mut links);
        let revision = pin.revision;
        let (kind, name, facts, facet): (&str, &str, Value, Value) = match data {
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
                    offering_label(remote_id),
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

#[test]
fn provider_link_limits_and_cloudflare_display() {
    let mut links: Vec<_> = ["account", "offering"]
        .iter()
        .flat_map(|k| (0..10).map(move |i| format!("{k}:{i}")))
        .collect();
    bound_links(&mut links);
    assert_eq!(links.len(), 16);
    assert_eq!(links[8], "offering:0");
    let remote = "@cf/deepseek-ai/deepseek-r1-distill-qwen-32b";
    let card = adapters::card(
        "offering",
        "fixture",
        offering_label(remote),
        "ok",
        json!({}),
        vec![],
    );
    assert_eq!(card["name"], "DeepSeek R1 Distill Qwen 32B");
    assert!(!card.to_string().contains(remote));
}
