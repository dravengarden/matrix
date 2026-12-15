//! Owner-only Card projection. Endpoints and credential material are never facts.
use super::{admission::Inputs, eval::Snapshot, *};
use crate::store::supply::{Card, Facet, Protocol};
pub(super) async fn pin(h: &Reader<'_>, name: &str, inputs: &mut Inputs) -> Result<usize> {
    let legacy = if name == "model" {
        adapters::models()?.len()
    } else {
        0
    };
    let profile = h.profile().await;
    let is_owner = profile.is_some_and(|p| p.allows("provider"));
    let db = h.state.store.as_ref().ok_or("source_unavailable")?;
    if !is_owner {
        if name == "offering" && profile.is_some_and(|p| p.allows("offering")) {
            return pin_grantee_offerings(db, h.owner, inputs).await;
        }
        return Ok(legacy);
    }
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

/// For a non-owner grantee holding active non-revoked, non-expired Account
/// Grants, load ONLY the Offerings explicitly named in `allowed_offerings`
/// from each grant's owner, without exposing owner secrets, credentials,
/// provider internals, or unauthorized offerings (`req-v2a106`).
async fn pin_grantee_offerings(
    db: &crate::store::Store,
    grantee: &str,
    inputs: &mut Inputs,
) -> Result<usize> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let bindings = db
        .p10_list_grantee_active_grant_bindings(grantee, now_ms)
        .await
        .map_err(refusal("source_unavailable"))?;
    let mut by_owner: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut views = Vec::with_capacity(bindings.len());
    for (grant_owner, view) in bindings {
        by_owner
            .entry(grant_owner)
            .or_default()
            .extend(view.allowed_offerings.iter().cloned());
        views.push(view);
    }
    inputs.p10_is_owner = false;
    inputs.p10_grantee_grants = views;

    let mut count = 0;
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
    for (grant_owner, allowed_ids) in by_owner {
        if allowed_ids.is_empty() {
            continue;
        }
        let mut after = String::new();
        loop {
            let rows = db
                .supply_cards(&grant_owner, Facet::Offering, &after, 100)
                .await
                .map_err(refusal("source_unavailable"))?;
            let done = rows.len() < 100;
            if let Some((pin, _)) = rows.last() {
                after.clone_from(&pin.id);
            }
            for (pin, card) in rows {
                if allowed_ids.contains(&pin.id) && seen_ids.insert(pin.id.clone()) {
                    count += 1;
                    if count > 4096 {
                        return Err(EXPENSIVE);
                    }
                    inputs.supply.push((pin, card));
                }
            }
            if done {
                break;
            }
        }
    }
    Ok(count)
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
                if p.inputs.p10_is_owner {
                    links.extend([
                        format!("provider:{}", provider.id),
                        format!("model:{}", model.id),
                    ]);
                } else {
                    links.clear();
                }
                if matches!(
                    protocol,
                    Protocol::OpenaiChat | Protocol::OpenaiResponses | Protocol::AnthropicMessages
                ) {
                    links.push("runtime:pi".into());
                }
                let supply_facet = if p.inputs.p10_is_owner {
                    json!({"pricing_revision":pricing_revision,"provider_revision":provider.revision,"model_revision":model.revision})
                } else {
                    json!({"pricing_revision":pricing_revision})
                };
                (
                    "offering",
                    offering_label(remote_id),
                    json!({"revision":revision,"task":task,"context_window":context_window}),
                    supply_facet,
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
