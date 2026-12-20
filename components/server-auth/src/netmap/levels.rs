#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionLevel {
    Normal,
    CardeaApproved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackOrigin {
    FirstParty,
    ThirdParty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackKind {
    TypeScriptActor,
    Other,
}

/// A local policy input, constructed from the actual operation. For Packs,
/// derive the complete held set from the artifact identified by the digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action<'a> {
    EverydayTurn,
    WorkspaceRead,
    WorkspaceEdit,
    DevelopmentBuild,
    PackDeployment {
        origin: PackOrigin,
        kind: PackKind,
        artifact_digest: &'a [u8; 32],
        held_capabilities: &'a [&'a str],
    },
    ForwardHostChange,
    ForwardNixosChange,
    ForwardKernelChange,
    ForwardWatchdogChange,
    ForwardDomainAChange,
    WorkerDeployment,
    DeviceEnrollment,
    DeviceReplacement,
    /// Only the host activator after checking the release and reader floor.
    RollbackToLastAcceptedRelease,
}

/// Classification alone grants no authority. Require consumed approval
/// matching the exact action, including Pack digest and held set, before
/// any Cardea-approved effect.
#[must_use]
pub fn classify_action(action: Action<'_>) -> PermissionLevel {
    use PermissionLevel::{CardeaApproved, Normal};

    match action {
        // Only explicitly known unprivileged capabilities are eligible.
        Action::PackDeployment {
            origin: PackOrigin::FirstParty,
            kind: PackKind::TypeScriptActor,
            held_capabilities,
            ..
        } if held_capabilities
            .iter()
            .all(|capability| *capability == "read") =>
        {
            Normal
        }
        Action::PackDeployment { .. }
        | Action::ForwardHostChange
        | Action::ForwardNixosChange
        | Action::ForwardKernelChange
        | Action::ForwardWatchdogChange
        | Action::ForwardDomainAChange
        | Action::WorkerDeployment
        | Action::DeviceEnrollment
        | Action::DeviceReplacement => CardeaApproved,
        Action::EverydayTurn
        | Action::WorkspaceRead
        | Action::WorkspaceEdit
        | Action::DevelopmentBuild
        | Action::RollbackToLastAcceptedRelease => Normal,
    }
}
