//! Local dry sinks and sealed P10-B enforcement gate adapters.
//!
//! There is deliberately no process, file or transport handle here. At use
//! require a fresh signed observation for the same exact scope. Raw permitless
//! sinks remain strictly private inside the `enforcer` submodule and are
//! reachable only by consuming a matching linear [`EffectPermit<Op>`] by value.
use super::*;
use std::marker::PhantomData;

#[must_use]
pub struct EffectPermit<Op> {
    scope: EffectScope,
    floor: SafetyFloor,
    transit: BTreeSet<String>,
    route: String,
    policy: u64,
    digest: String,
    challenge: String,
    expires: u64,
    boundary: Boundary,
    issuer: std::sync::Arc<()>,
    marker: PhantomData<Op>,
}
impl Verifier {
    fn issue<Op>(
        &mut self,
        operation: Operation,
        raw: SignedEvidence<'_>,
        now: u64,
    ) -> Result<EffectPermit<Op>, Denial> {
        let proof = self.verify(raw, now)?;
        if proof.scope.operation != operation {
            return Err(Denial::Scope);
        }
        if !self.issued.insert(proof.scope.effect_id.clone()) {
            return Err(Denial::Replay);
        }
        self.sequence = proof.sequence;
        Ok(EffectPermit {
            scope: proof.scope,
            floor: proof.floor,
            transit: proof.transit,
            route: proof.route,
            policy: proof.policy,
            digest: proof.digest,
            challenge: proof.challenge,
            expires: proof.expires,
            boundary: proof.boundary,
            issuer: self.issuer.clone(),
            marker: PhantomData,
        })
    }
    fn consume<Op>(
        &mut self,
        permit: EffectPermit<Op>,
        raw: SignedEvidence<'_>,
        now: u64,
    ) -> Result<(), Denial> {
        let proof = self.verify(raw, now)?;
        if now >= permit.expires {
            return Err(Denial::Expired);
        }
        if !std::sync::Arc::ptr_eq(&self.issuer, &permit.issuer)
            || permit.scope != proof.scope
            || permit.boundary != proof.boundary
            || permit.route != proof.route
            || permit.policy != proof.policy
            || permit.digest != proof.digest
            || permit.challenge != proof.challenge
            || !self.issued.contains(&permit.scope.effect_id)
        {
            return Err(Denial::Scope);
        }
        if !proof.floor.preserves(&permit.floor) {
            return Err(Denial::Confinement);
        }
        if !proof.transit.is_subset(&permit.transit) {
            return Err(Denial::Destination);
        }
        self.sequence = proof.sequence;
        Ok(())
    }
}
macro_rules! sink {
    ($op:ident,$issue:ident,$consume:ident) => {
        #[derive(Debug, PartialEq, Eq)]
        pub enum $op {}
        impl Verifier {
            pub fn $issue(
                &mut self,
                raw: SignedEvidence<'_>,
                now: u64,
            ) -> Result<EffectPermit<$op>, Denial> {
                self.issue(Operation::$op, raw, now)
            }
            pub fn $consume(
                &mut self,
                permit: EffectPermit<$op>,
                raw: SignedEvidence<'_>,
                now: u64,
            ) -> Result<(), Denial> {
                self.consume(permit, raw, now)
            }
        }
    };
}
sink!(Launch, permit_launch, launch);
sink!(Apply, permit_apply, apply);
sink!(Project, permit_project, project);
sink!(Browse, permit_browse, browse);
sink!(Connect, permit_connect, connect);

mod enforcer {
    use super::*;

    /// Persisted capability gate controlling live P10-B enforcement cutover.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum EnforcementMode {
        #[default]
        DefaultOff,
        Active,
    }

    /// Controller dual-guard status requiring BOTH legacy Guard A and canonical Guard B.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct DualGuardGate {
        pub guard_a: Condition,
        pub guard_b: Condition,
        pub frozen: bool,
        pub mode: EnforcementMode,
    }

    impl DualGuardGate {
        /// Default-off controller gate (no live disruption prior to explicit activation).
        pub fn default_off() -> Self {
            Self {
                guard_a: Condition::Unknown,
                guard_b: Condition::Unknown,
                frozen: false,
                mode: EnforcementMode::DefaultOff,
            }
        }
    }

    /// Independent Machine-side local enforcement inputs.
    ///
    /// `controller_claimed_allow` is deliberately ignored by the local floor check
    /// so a forged positive Controller decision can never bypass `/etc/matrix/machine-floor.toml`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct MachineLocalStatus {
        pub mode: EnforcementMode,
        pub lease_fenced: bool,
        pub controller_claimed_allow: bool,
    }

    impl MachineLocalStatus {
        /// Default-off machine gate (no live disruption prior to explicit activation).
        pub fn default_off() -> Self {
            Self {
                mode: EnforcementMode::DefaultOff,
                lease_fenced: false,
                controller_claimed_allow: false,
            }
        }
    }

    /// Execution-context classification enforcing the `Option 2A` interactive
    /// colocated Google worker boundary (`req-v2a102`, `req-v2a105`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Option2AContext {
        pub is_child_session: bool,
        pub is_browser: bool,
        pub is_automation: bool,
        pub is_fork: bool,
        pub is_managed_child: bool,
        pub is_managed_read_only: bool,
        pub is_read_only_subagent: bool,
        pub is_swarm_or_workflow: bool,
    }

    impl Option2AContext {
        /// Root single-user interactive colocated worker context eligible for Option 2A.
        pub fn interactive_root_worker() -> Self {
            Self {
                is_child_session: false,
                is_browser: false,
                is_automation: false,
                is_fork: false,
                is_managed_child: false,
                is_managed_read_only: false,
                is_read_only_subagent: false,
                is_swarm_or_workflow: false,
            }
        }

        /// Strict non-interactive / isolated context where Option 2A is forbidden.
        pub fn strict_isolated() -> Self {
            Self {
                is_child_session: true,
                is_browser: false,
                is_automation: false,
                is_fork: false,
                is_managed_child: false,
                is_managed_read_only: false,
                is_read_only_subagent: false,
                is_swarm_or_workflow: false,
            }
        }

        /// Validate that Option 2A (`local_root_residual == true`) never transfers
        /// to child sessions, browsers, Automations, forks, managed children,
        /// `managed-read-only`, read-only subagents, or swarm/workflow agents.
        pub fn validate_for_floor(
            &self,
            floor: &SafetyFloor,
            scope: &EffectScope,
        ) -> Result<(), EnforcementDenial> {
            if !floor.local_root_residual() {
                return Ok(());
            }
            let google_worker = matches!(
                floor.provider(),
                Provider::Antigravity | Provider::PiGoogleAiUltra
            );
            let root_interactive_launch = google_worker
                && scope.role == Role::Runtime
                && scope.operation == Operation::Launch
                && scope.initiation == Initiation::Interactive
                && !self.is_child_session
                && !self.is_browser
                && !self.is_automation
                && !self.is_fork
                && !self.is_managed_child
                && !self.is_managed_read_only
                && !self.is_read_only_subagent
                && !self.is_swarm_or_workflow;
            if !root_interactive_launch {
                return Err(EnforcementDenial::Option2ABoundary);
            }
            Ok(())
        }
    }

    /// Refusal returned by Controller or Machine sealed enforcement gates.
    #[derive(Debug, PartialEq, Eq)]
    pub enum EnforcementDenial {
        DisabledDefaultOff,
        Frozen,
        GuardA,
        GuardB,
        WrongBoundary,
        LeaseFenced,
        Option2ABoundary,
        Floor(Denial),
    }

    /// Sealed enforcement receipt proving a linear [`EffectPermit<Op>`] was
    /// verified and consumed at the executing boundary. Non-Clone, non-Copy,
    /// non-Serialize, non-Deserialize, with private fields.
    #[must_use]
    #[derive(Debug, PartialEq, Eq)]
    pub struct EnforcedEffect<Op> {
        boundary: Boundary,
        effect_id: String,
        operation_id: String,
        enrollment: String,
        generation: String,
        epoch: u64,
        floor_digest: String,
        local_root_residual: bool,
        marker: PhantomData<Op>,
    }

    impl<Op> EnforcedEffect<Op> {
        pub fn boundary(&self) -> Boundary {
            self.boundary
        }
        pub fn effect_id(&self) -> &str {
            &self.effect_id
        }
        pub fn operation_id(&self) -> &str {
            &self.operation_id
        }
        pub fn enrollment(&self) -> &str {
            &self.enrollment
        }
        pub fn generation(&self) -> &str {
            &self.generation
        }
        pub fn epoch(&self) -> u64 {
            self.epoch
        }
        pub fn floor_digest(&self) -> &str {
            &self.floor_digest
        }
        pub fn local_root_residual(&self) -> bool {
            self.local_root_residual
        }
    }

    struct RawSinkPayload {
        boundary: Boundary,
        effect_id: String,
        operation_id: String,
        enrollment: String,
        generation: String,
        epoch: u64,
        floor_digest: String,
        local_root_residual: bool,
    }

    impl RawSinkPayload {
        fn from_permit<Op>(permit: &EffectPermit<Op>) -> Self {
            Self {
                boundary: permit.boundary,
                effect_id: permit.scope.effect_id.clone(),
                operation_id: permit.scope.operation_id.clone(),
                enrollment: permit.scope.enrollment.clone(),
                generation: permit.scope.generation.clone(),
                epoch: permit.scope.epoch,
                floor_digest: permit.digest.clone(),
                local_root_residual: permit.floor.local_root_residual(),
            }
        }

        fn seal<Op>(self) -> EnforcedEffect<Op> {
            EnforcedEffect {
                boundary: self.boundary,
                effect_id: self.effect_id,
                operation_id: self.operation_id,
                enrollment: self.enrollment,
                generation: self.generation,
                epoch: self.epoch,
                floor_digest: self.floor_digest,
                local_root_residual: self.local_root_residual,
                marker: PhantomData,
            }
        }
    }

    // Strictly private raw sinks: never exposed outside `enforcer`, reachable
    // only after consuming a matching linear `EffectPermit<Op>` by value.
    fn raw_launch_sink(payload: RawSinkPayload) -> EnforcedEffect<Launch> {
        payload.seal()
    }
    fn raw_apply_sink(payload: RawSinkPayload) -> EnforcedEffect<Apply> {
        payload.seal()
    }
    fn raw_project_sink(payload: RawSinkPayload) -> EnforcedEffect<Project> {
        payload.seal()
    }
    fn raw_browse_sink(payload: RawSinkPayload) -> EnforcedEffect<Browse> {
        payload.seal()
    }
    fn raw_connect_sink(payload: RawSinkPayload) -> EnforcedEffect<Connect> {
        payload.seal()
    }

    /// Sealed Controller-side enforcement gate requiring Guard A + Guard B,
    /// persisted capability activation, unfrozen scope, Option 2A validation,
    /// and by-value [`EffectPermit<Op>`] consumption.
    pub struct ControllerGate {
        mode: EnforcementMode,
    }

    impl ControllerGate {
        pub fn default_off() -> Self {
            Self {
                mode: EnforcementMode::DefaultOff,
            }
        }

        pub fn new(mode: EnforcementMode) -> Self {
            Self { mode }
        }

        pub fn mode(&self) -> EnforcementMode {
            self.mode
        }

        fn enforce_inner<Op>(
            &self,
            verifier: &mut Verifier,
            permit: EffectPermit<Op>,
            raw: SignedEvidence<'_>,
            now: u64,
            guards: &DualGuardGate,
            option_2a: &Option2AContext,
        ) -> Result<RawSinkPayload, EnforcementDenial> {
            if self.mode != EnforcementMode::Active || guards.mode != EnforcementMode::Active {
                return Err(EnforcementDenial::DisabledDefaultOff);
            }
            if guards.frozen {
                return Err(EnforcementDenial::Frozen);
            }
            if verifier.roots.boundary != Boundary::Controller
                || permit.boundary != Boundary::Controller
            {
                return Err(EnforcementDenial::WrongBoundary);
            }
            if guards.guard_a != Condition::Verified {
                return Err(EnforcementDenial::GuardA);
            }
            if guards.guard_b != Condition::Verified {
                return Err(EnforcementDenial::GuardB);
            }
            option_2a.validate_for_floor(&permit.floor, &permit.scope)?;
            let payload = RawSinkPayload::from_permit(&permit);
            verifier
                .consume(permit, raw, now)
                .map_err(EnforcementDenial::Floor)?;
            Ok(payload)
        }
    }

    /// Sealed Machine-side enforcement gate independently validating local root
    /// `machine-floor.toml`, custody, lease fence status, and Option 2A boundary,
    /// ignoring any forged positive Controller decision.
    pub struct MachineGate {
        mode: EnforcementMode,
    }

    impl MachineGate {
        pub fn default_off() -> Self {
            Self {
                mode: EnforcementMode::DefaultOff,
            }
        }

        pub fn new(mode: EnforcementMode) -> Self {
            Self { mode }
        }

        pub fn mode(&self) -> EnforcementMode {
            self.mode
        }

        /// Independently evaluate signed Machine evidence against the Machine's own
        /// local root [`Verifier`]. `controller_claimed_allow` is intentionally ignored.
        pub fn verify_independent_floor(
            &self,
            verifier: &Verifier,
            raw: SignedEvidence<'_>,
            now: u64,
            local: &MachineLocalStatus,
            option_2a: &Option2AContext,
        ) -> Result<Verified, EnforcementDenial> {
            let _ignored_controller_claim = local.controller_claimed_allow;
            if self.mode != EnforcementMode::Active || local.mode != EnforcementMode::Active {
                return Err(EnforcementDenial::DisabledDefaultOff);
            }
            if local.lease_fenced {
                return Err(EnforcementDenial::LeaseFenced);
            }
            if verifier.roots.boundary != Boundary::Machine {
                return Err(EnforcementDenial::WrongBoundary);
            }
            let verified = verifier
                .verify(raw, now)
                .map_err(EnforcementDenial::Floor)?;
            option_2a.validate_for_floor(verified.floor(), verified.scope())?;
            Ok(verified)
        }

        fn enforce_inner<Op>(
            &self,
            verifier: &mut Verifier,
            permit: EffectPermit<Op>,
            raw: SignedEvidence<'_>,
            now: u64,
            local: &MachineLocalStatus,
            option_2a: &Option2AContext,
        ) -> Result<RawSinkPayload, EnforcementDenial> {
            let _ignored_controller_claim = local.controller_claimed_allow;
            if self.mode != EnforcementMode::Active || local.mode != EnforcementMode::Active {
                return Err(EnforcementDenial::DisabledDefaultOff);
            }
            if local.lease_fenced {
                return Err(EnforcementDenial::LeaseFenced);
            }
            if verifier.roots.boundary != Boundary::Machine || permit.boundary != Boundary::Machine
            {
                return Err(EnforcementDenial::WrongBoundary);
            }
            option_2a.validate_for_floor(&permit.floor, &permit.scope)?;
            let payload = RawSinkPayload::from_permit(&permit);
            verifier
                .consume(permit, raw, now)
                .map_err(EnforcementDenial::Floor)?;
            Ok(payload)
        }
    }

    macro_rules! gated_sink {
        ($op:ident, $method:ident, $raw:ident) => {
            impl ControllerGate {
                pub fn $method(
                    &self,
                    verifier: &mut Verifier,
                    permit: EffectPermit<$op>,
                    raw: SignedEvidence<'_>,
                    now: u64,
                    guards: &DualGuardGate,
                    option_2a: &Option2AContext,
                ) -> Result<EnforcedEffect<$op>, EnforcementDenial> {
                    self.enforce_inner(verifier, permit, raw, now, guards, option_2a)
                        .map($raw)
                }
            }
            impl MachineGate {
                pub fn $method(
                    &self,
                    verifier: &mut Verifier,
                    permit: EffectPermit<$op>,
                    raw: SignedEvidence<'_>,
                    now: u64,
                    local: &MachineLocalStatus,
                    option_2a: &Option2AContext,
                ) -> Result<EnforcedEffect<$op>, EnforcementDenial> {
                    self.enforce_inner(verifier, permit, raw, now, local, option_2a)
                        .map($raw)
                }
            }
        };
    }

    gated_sink!(Launch, enforce_launch, raw_launch_sink);
    gated_sink!(Apply, enforce_apply, raw_apply_sink);
    gated_sink!(Project, enforce_project, raw_project_sink);
    gated_sink!(Browse, enforce_browse, raw_browse_sink);
    gated_sink!(Connect, enforce_connect, raw_connect_sink);
}

pub use enforcer::*;
