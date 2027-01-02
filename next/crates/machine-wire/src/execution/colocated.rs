//! Protocol 81, isolated worktrees only. No in-place or fork selection.
use super::{
    BindingV1, WorkspaceLocation,
    environment::{valid_id, valid_path},
};
use crate::{ProviderAccountId, StartSession};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LaunchBinding {
    Split(BindingV1),
    Colocated(ColocatedBindingV1),
    Image(ImageChild),
}

impl StartSession {
    pub fn split_binding(&self) -> Option<&BindingV1> {
        match self.execution_binding.as_deref()? {
            LaunchBinding::Split(binding) => Some(binding),
            LaunchBinding::Colocated(_) | LaunchBinding::Image(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColocatedPendingV1 {
    pub schema: u16,
    pub phase: String,
    pub preparation_id: String,
    pub session_id: String,
    pub machine_id: String,
    pub workspace_id: String,
    pub source_path: String,
    pub account_id: ProviderAccountId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColocatedBindingV1 {
    pub schema: u16,
    pub phase: String,
    pub pending: ColocatedPendingV1,
    pub workspace: WorkspaceLocation,
    pub worktree_incarnation: String,
}

impl ColocatedPendingV1 {
    pub fn valid(&self) -> bool {
        self.schema == 1
            && self.phase == "colocated_pending_v1"
            && self.machine_id != "local"
            && [
                &self.machine_id,
                &self.preparation_id,
                &self.workspace_id,
                &self.session_id,
            ]
            .into_iter()
            .all(|s| valid_id(s))
            && self.session_id.len() <= 128
            && self
                .session_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !self.account_id.is_default()
            && normalized(&self.source_path)
    }
}

fn normalized(path: &str) -> bool {
    valid_path(path) && !path.ends_with('/') && !path.contains("//")
}

impl ColocatedBindingV1 {
    pub fn matches(&self, expected: &ColocatedPendingV1, cwd: &str) -> bool {
        let w = &self.workspace;
        self.schema == 1
            && self.phase == "colocated_v1"
            && self.pending == *expected
            && expected.valid()
            && valid_id(&self.worktree_incarnation)
            && w.id == expected.workspace_id
            && w.worktree_id == expected.session_id
            && w.source_path == expected.source_path
            && w.cwd == cwd
            && normalized(cwd)
            && cwd.rsplit('/').next() == Some(&expected.session_id)
            && !std::path::Path::new(cwd).starts_with(&w.source_path)
            && !std::path::Path::new(&w.source_path).starts_with(cwd)
    }
}

/// The existing Machine's target-local image child. It cannot be decoded
/// as either a project checkout or a split execution environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageChild {
    pub schema: u16,
    pub phase: String,
    pub session_id: String,
    pub parent_session_id: String,
    pub machine_id: String,
    pub workspace_id: String,
    pub cwd: String,
    pub profile: ImageProfile,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImageProfile {
    #[serde(rename = "image_v1")]
    ImageV1,
    /// Only read here: a later release starts such a child, and after a return
    /// the report of its Machine still names it.
    #[serde(rename = "read_only_v1")]
    ReadOnlyV1,
}
impl ImageChild {
    pub fn accepts(&self, session: &str, machine: &str, cwd: &str) -> bool {
        self.schema == 1
            && self.phase == "managed_child"
            && self.machine_id != "local"
            && self.parent_session_id != session
            && self.session_id == session
            && self.machine_id == machine
            && self.cwd == cwd
            && valid_path(cwd)
            && [
                session,
                machine,
                &self.parent_session_id,
                &self.workspace_id,
            ]
            .into_iter()
            .all(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colocated_requires_the_exact_isolated_checkout() {
        let mut b: ColocatedBindingV1 = serde_json::from_value(serde_json::json!({
            "schema":1, "phase":"colocated_v1", "worktree_incarnation":"one",
            "pending":{
                "phase":"colocated_pending_v1", "schema":1, "machine_id":"worker",
                "workspace_id":"root", "session_id":"n-test", "source_path":"/source",
                "preparation_id":"prep", "account_id":"00000000-0000-4000-8000-000000000001"
            },
            "workspace":{
                "id":"root", "worktree_id":"n-test", "source_path":"/source", "cwd":"/trees/n-test"
            }
        }))
        .unwrap();
        let expected = b.pending.clone();
        assert!(b.matches(&expected, "/trees/n-test"));
        assert!(!b.matches(&expected, "/other/n-test"));
        for k in [
            "machine_id",
            "workspace_id",
            "session_id",
            "source_path",
            "preparation_id",
            "phase",
            "account_id",
        ] {
            let mut v = serde_json::to_value(&b).unwrap();
            v["pending"][k] = if k == "account_id" {
                "00000000-0000-4000-8000-000000000002"
            } else {
                "other"
            }
            .into();
            assert!(
                !serde_json::from_value::<ColocatedBindingV1>(v)
                    .unwrap()
                    .matches(&expected, "/trees/n-test")
            );
        }
        b.workspace.cwd = "/source/n-test".into();
        assert!(!b.matches(&expected, &b.workspace.cwd));
    }
}
