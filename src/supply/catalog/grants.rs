//! Relace Fast Apply & Embed specialized tool grant enforcement (req-v2p906).
//! Preserves paid API agent_initiated = false default while authorizing one
//! revocable, capped, owner-confirmed specialized invocation class only.
use crate::{
    store::{
        Store,
        supply::{
            BillingMode, Card, ChargeKind, CostProvenance, Facet, PassiveSpendRecord, Pin,
            ToolGrantHold, ToolGrantHoldRequest, ToolGrantSettlement, ToolGrantTask,
        },
    },
    supply::{
        SupplyV1,
        descriptor::{ToolTask, Verified},
        destination,
    },
};
use anyhow::{Context, Result, bail, ensure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationClass {
    SpecializedTool(ToolGrantTask),
    Compact,
    ChildSessionSpawn,
    GeneralAgenticModel,
}

pub struct SpecializedToolDispatch<'a> {
    pub owner: &'a str,
    pub grant_id: &'a str,
    pub operation_id: &'a str,
    pub invocation_class: InvocationClass,
    pub agent: &'a Pin,
    pub tool_id: &'a str,
    pub tool_revision: i64,
    pub offering: &'a Pin,
    pub account_id: &'a str,
    pub credential_generation: i64,
    pub entitlement_id: &'a str,
    pub descriptor: &'a Verified,
    pub worst_case_usd_micros: Option<i64>,
    pub narrower_cap_usd_micros: Option<i64>,
    pub explicit_block: bool,
    pub now_ms: i64,
}

/// Authorize a specialized tool call and atomically reserve worst-case cost
/// before dispatch. Never authorizes compact, child sessions, general model
/// calls, or sibling tools; never mutates account `agent_initiated_use`.
pub async fn authorize_and_hold_tool_call(
    db: &Store,
    req: &SpecializedToolDispatch<'_>,
    resolver: &impl destination::Resolver,
) -> Result<ToolGrantHold> {
    let InvocationClass::SpecializedTool(task) = req.invocation_class else {
        bail!("specialized_grant_denies_non_specialized_invocation");
    };
    let row = db
        .account_metadata(req.owner, req.account_id)
        .await?
        .context("missing account metadata")?;
    ensure!(
        row.vendor == req.descriptor.key()
            && row.credential_schema == req.descriptor.schema()
            && row.kind == "api_key"
            && row.credential_lifecycle == "ready",
        "invalid specialized tool account"
    );
    let supply_v1 = SupplyV1 {
        runtime: "pi".into(),
        provider_key: req.descriptor.key().into(),
        credential_schema: req.descriptor.schema().into(),
    };
    supply_v1.floor(Some(req.descriptor))?.admit(None)?;
    let tool_task = match task {
        ToolGrantTask::Apply => ToolTask::Apply,
        ToolGrantTask::Embed => ToolTask::Embed,
    };
    let (url, tool_ep) = req.descriptor.tool_endpoint(tool_task, None)?;
    destination::pin(&url, resolver)?;
    let Card::Offering {
        remote_id,
        protocol,
        task: offering_task,
        ..
    } = db
        .supply_revision(req.owner, Facet::Offering, req.offering)
        .await?
    else {
        bail!("missing specialized offering");
    };
    ensure!(
        offering_task == task.offering_task()
            && protocol == task.required_protocol()
            && tool_ep.models.iter().any(|m| m == &remote_id),
        "specialized offering mismatch"
    );
    db.hold_tool_grant_cost(
        req.owner,
        &ToolGrantHoldRequest {
            operation_id: req.operation_id.into(),
            grant_id: req.grant_id.into(),
            agent: req.agent.clone(),
            tool_id: req.tool_id.into(),
            tool_revision: req.tool_revision,
            task,
            offering: req.offering.clone(),
            account_id: req.account_id.into(),
            credential_generation: req.credential_generation,
            entitlement_id: req.entitlement_id.into(),
            worst_case_usd_micros: req.worst_case_usd_micros,
            narrower_cap_usd_micros: req.narrower_cap_usd_micros,
            explicit_block: req.explicit_block,
            now_ms: req.now_ms,
        },
    )
    .await
}

pub struct ToolReceiptAttribution<'a> {
    pub owner: &'a str,
    pub operation_id: &'a str,
    pub receipt_id: &'a str,
    pub account_id: &'a str,
    pub entitlement_id: &'a str,
    pub provider_key: &'a str,
    pub offering: &'a Pin,
    pub model_id: &'a str,
    pub agent_id: &'a str,
    pub pricing_revision: i64,
    pub actual_usd_micros: i64,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub now_ms: i64,
}

/// Settle a specialized tool hold once by receipt and attribute the charge
/// separately from turn counts in `passive_spend_ledger`.
pub async fn settle_tool_call(
    db: &Store,
    attr: &ToolReceiptAttribution<'_>,
) -> Result<ToolGrantHold> {
    let settled = db
        .finalize_tool_grant_cost(
            attr.owner,
            attr.operation_id,
            ToolGrantSettlement::Settled {
                receipt_id: attr.receipt_id.into(),
                actual_usd_micros: attr.actual_usd_micros,
            },
            attr.now_ms,
        )
        .await?;
    db.append_passive_spend(
        attr.owner,
        &PassiveSpendRecord {
            receipt_id: attr.receipt_id.into(),
            contribution_key: format!("tool:{}", attr.operation_id),
            account_id: attr.account_id.into(),
            entitlement_id: Some(attr.entitlement_id.into()),
            provider_key: Some(attr.provider_key.into()),
            offering_id: Some(attr.offering.id.clone()),
            offering_revision: Some(attr.offering.revision),
            model_id: Some(attr.model_id.into()),
            runtime: Some("pi".into()),
            agent_id: Some(attr.agent_id.into()),
            pricing_revision: Some(attr.pricing_revision),
            downstream_host: None,
            cost_provenance: CostProvenance::Estimated,
            cost_usd_micros: Some(attr.actual_usd_micros),
            billing_mode: BillingMode::ApiUsd,
            charge_kind: ChargeKind::Tool,
            input_tokens: attr.input_tokens,
            output_tokens: attr.output_tokens,
            recorded_at_ms: attr.now_ms,
        },
    )
    .await?;
    Ok(settled)
}
