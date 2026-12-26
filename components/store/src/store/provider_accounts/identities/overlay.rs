//! Only the person-facing HTTP handler can supply the authorization check.
use super::{BTreeMap, Group, Result};
use anyhow::{Context, ensure};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityChange {
    pub operation_id: String,
    pub member: String,
    pub primary: String,
    pub member_revision: i64,
    pub primary_revision: i64,
    pub registry_revision: i64,
    pub unlink: bool,
    pub confirmed: bool,
}

impl IdentityChange {
    pub(super) fn validate<'a>(
        &self,
        groups: &'a BTreeMap<String, Group>,
        edges: &[(String, String)],
    ) -> Result<&'a str> {
        let find = |id: &str| {
            groups
                .values()
                .find(|g| g.identity_id == id && g.linkable)
                .context("invalid identity")
        };
        let member = find(&self.member)?;
        let primary = find(&self.primary)?;
        ensure!(
            member.revision == self.member_revision && primary.revision == self.primary_revision,
            "stale identity"
        );
        ensure!(
            primary.vendor == member.vendor && self.member != self.primary,
            "invalid vendor or identity"
        );
        ensure!(
            member.primary_identity_id.as_ref() == self.unlink.then_some(&self.primary),
            "membership changed"
        );
        for (leaf, root) in edges {
            ensure!(
                root != &self.member && leaf != &self.primary,
                "detach leaves first"
            );
            if root == &self.primary {
                ensure!(find(leaf)?.vendor == primary.vendor, "incomplete group");
            }
        }
        Ok(&primary.vendor)
    }
}
