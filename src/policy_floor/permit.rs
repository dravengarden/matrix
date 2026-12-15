//! Local dry sinks. There is deliberately no process, file or transport handle
//! here. At use require a fresh signed observation for the same exact scope.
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
