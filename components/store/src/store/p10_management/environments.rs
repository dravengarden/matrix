//! Project environments: one document per project, behind a reader floor.

use super::types::{P10ProfileKind, PutP10ManagementProfile};
use crate::execution_target_environment::check_selection;
use crate::project_environment::{Refused, Selection};
use crate::store::Store;
use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;

/// Written by the component deployment once the release it would roll back to
/// reads this kind. From then on it refuses any release that does not.
#[derive(Deserialize)]
struct ReaderFloor {
    schema: u32,
    #[serde(rename = "readerSchema")]
    reader_schema: u32,
}

/// A project's stored environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectEnvironmentDocument {
    pub slug: String,
    pub revision: i64,
    pub selection: Selection,
}

/// Why a project environment cannot be written, in terms an agent can act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvironmentWriteRefusal {
    /// The release a rollback would select cannot read this kind yet.
    RollbackReleaseUnverified,
    Invalid(Refused),
    /// Another document already configures the project.
    AlreadyConfigured {
        slug: String,
    },
}

/// The selection in `fields`, or the field that is wrong. The reason names the
/// problem without repeating a value.
///
/// # Errors
/// Names the offending field.
pub fn read_selection(fields: &serde_json::Value) -> Result<Selection, Refused> {
    let object = fields
        .as_object()
        .ok_or_else(|| Refused::new("fields", "must be an object"))?;
    // One field at a time, so that a wrong type or name is reported by name.
    let mut probe = serde_json::json!({ "project": "probe" });
    for (name, value) in object {
        let nested = matches!(name.as_str(), "resources" | "env");
        if nested && !value.is_object() {
            return Err(Refused::new(name, "must be an object"));
        }
        let children = value.as_object().filter(|_| nested);
        let parts = children.map_or_else(
            || vec![(name.clone(), value.clone())],
            |children| {
                children
                    .iter()
                    .map(|(child, value)| {
                        (
                            format!("{name}.{child}"),
                            serde_json::json!({ child: value }),
                        )
                    })
                    .collect()
            },
        );
        for (field, part) in parts {
            probe[name] = part;
            if serde_json::from_value::<Selection>(probe.clone()).is_err() {
                return Err(Refused::new(
                    field,
                    "is unknown or has a value the schema does not allow",
                ));
            }
        }
    }
    let Ok(selection) = serde_json::from_value::<Selection>(fields.clone()) else {
        return Err(Refused::new("project", "is required"));
    };
    check_selection(&selection)?;
    Ok(selection)
}

/// The complete selection in a stored payload.
pub(super) fn selection(payload: &str) -> Result<Selection> {
    let selection: Selection =
        serde_json::from_str(payload).context("invalid project environment")?;
    check_selection(&selection)?;
    Ok(selection)
}

impl Store {
    /// Where the deployment records the oldest release it may roll back to.
    pub fn use_project_environment_floor(&self, path: PathBuf) {
        let _ = self.project_environment_floor.set(path);
    }

    /// The oldest reader among the releases a rollback may select: 1 reads
    /// project environments, 2 also `host-admin`, `access` and `write`. An
    /// older Controller refuses to start once one it cannot read is stored.
    #[must_use]
    pub fn environment_reader_floor(&self) -> u32 {
        self.project_environment_floor
            .get()
            .and_then(|path| std::fs::read(path).ok())
            .filter(|bytes| bytes.len() <= 8192)
            .and_then(|bytes| serde_json::from_slice::<ReaderFloor>(&bytes).ok())
            .filter(|floor| floor.schema == 1)
            .map_or(0, |floor| floor.reader_schema)
    }

    fn environment_readable_after_rollback(&self, fields: &serde_json::Value) -> bool {
        // The first reader refuses the names themselves, also when empty.
        let host_admin = fields["profile"] == "host-admin";
        let named = ["access", "write"]
            .iter()
            .any(|name| fields.get(name).is_some());
        self.environment_reader_floor() >= if host_admin || named { 2 } else { 1 }
    }

    /// Everything about a write that does not need its transaction.
    pub(super) fn check_environment_write(&self, req: &PutP10ManagementProfile) -> Result<()> {
        if req.kind != P10ProfileKind::ProjectEnvironment {
            return Ok(());
        }
        ensure!(
            self.environment_reader_floor() >= 1,
            "rollback_release_unverified"
        );
        ensure!(
            req.dependencies.is_empty(),
            "environment_has_no_dependencies"
        );
        selection(&req.payload_json)?;
        ensure!(
            self.environment_readable_after_rollback(&serde_json::from_str(&req.payload_json)?),
            "rollback_release_unverified"
        );
        Ok(())
    }

    /// What would stop this write, checked before planning it. The write
    /// itself checks again.
    ///
    /// # Errors
    /// When stored documents cannot be read.
    pub async fn p10_environment_write_refusal(
        &self,
        owner_user_id: &str,
        slug: &str,
        fields: &serde_json::Value,
    ) -> Result<Option<EnvironmentWriteRefusal>> {
        let selection = match read_selection(fields) {
            Ok(selection) => selection,
            Err(refused) => return Ok(Some(EnvironmentWriteRefusal::Invalid(refused))),
        };
        if !self.environment_readable_after_rollback(fields) {
            return Ok(Some(EnvironmentWriteRefusal::RollbackReleaseUnverified));
        }
        Ok(self
            .p10_project_environment(owner_user_id, &selection.project)
            .await?
            .filter(|document| document.slug != slug)
            .map(|document| EnvironmentWriteRefusal::AlreadyConfigured {
                slug: document.slug,
            }))
    }

    /// The document that configures `project`, if it has one.
    ///
    /// # Errors
    /// When a stored document cannot be read: the caller must not continue
    /// with defaults.
    pub async fn p10_project_environment(
        &self,
        owner_user_id: &str,
        project: &str,
    ) -> Result<Option<ProjectEnvironmentDocument>> {
        for head in self
            .p10_list_management_profile_heads(
                owner_user_id,
                Some(P10ProfileKind::ProjectEnvironment),
                false,
            )
            .await?
        {
            let selection = selection(&head.payload_json)?;
            if selection.project == project {
                return Ok(Some(ProjectEnvironmentDocument {
                    slug: head.slug,
                    revision: head.revision,
                    selection,
                }));
            }
        }
        Ok(None)
    }
}
