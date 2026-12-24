//! Placement uses the same Controller folder truth as the sidebar. Folder
//! write-behind clears pins before persisting a removal, with the Store's
//! owner-scoped update (including already-trashed pins).

use super::*;
use crate::session_folders::SessionFolder;

fn folder_owned(folder: &SessionFolder, owner: &str, local: bool) -> bool {
    folder.owner_user_id.as_deref() == Some(owner) || (local && folder.owner_user_id.is_none())
}

/// Share placement ordering with the durable folder replacement. Patch
/// takes the Hub folder order first and waits for writer barriers BEFORE this
/// guard, so folder-only Trash can still wait for the persistence FIFO.
pub(super) async fn order_placements() -> MutexGuard<'static, ()> {
    static ORDER: Mutex<()> = Mutex::const_new(());
    ORDER.lock().await
}

pub(super) async fn validate_destination(state: &AppState, owner: &str, id: &str) -> Result<()> {
    if id.is_empty() {
        return Ok(());
    }
    let folders = state.hub.sync_value("folders");
    let allowed = folders["folders"].as_array().is_some_and(|folders| {
        folders.iter().any(|folder| {
            folder["id"] == id
                && folder["trashed_at_ms"].is_null()
                && (folder["owner"] == owner
                    || (!state.product_auth_enabled && folder["owner"].is_null()))
        })
    });
    if !allowed {
        return Err(Failure::invalid(
            "Sidebar folder must be a live folder of the document owner",
        ));
    }
    // A live Hub folder may have just been created, or a replacement may
    // have already removed it. Never persist a reference before the target.
    if !store(state)?
        .load_session_folders()
        .await?
        .iter()
        .any(|folder| {
            folder.id == id
                && folder.trashed_at_ms.is_none()
                && folder_owned(folder, owner, !state.product_auth_enabled)
        })
    {
        return Err(Failure::conflict("Sidebar folder is not durably available"));
    }
    Ok(())
}

/// Called in the ordinary ordered StoreWrite lane for both legacy remove
/// and permanent Trash purges, including delayed retention/retry purges.
pub(in crate::server) async fn replace(
    store: &Store,
    owner: Option<&str>,
    folders: &[SessionFolder],
) -> anyhow::Result<()> {
    let _order = order_placements().await;
    let doc_owner = owner.unwrap_or("local");
    for previous in store.load_session_folders().await? {
        if folder_owned(&previous, doc_owner, owner.is_none())
            && !folders.iter().any(|folder| folder.id == previous.id)
        {
            store
                .clear_sidebar_folder_for_pinned_docs(doc_owner, &previous.id, now_ms())
                .await?;
        }
    }
    store.replace_session_folders(owner, folders).await
}

/// Take the pins out of folders that the library is removing, each with the
/// owner of its pins. The lock keeps a placement from writing one meanwhile: it
/// has written before, or it finds the folder held.
pub(in crate::server) async fn clear_removed_folders(
    store: &Store,
    folders: &[(String, String)],
) -> anyhow::Result<()> {
    let _order = order_placements().await;
    for (owner, folder) in folders {
        store
            .clear_sidebar_folder_for_pinned_docs(owner, folder, now_ms())
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_folder_owner_is_not_a_foreign_user() {
        let folder = SessionFolder {
            id: "f-123456".into(),
            owner_user_id: None,
            name: "Local".into(),
            parent: None,
            position: 0,
            project: None,
            defaults: Default::default(),
            trashed_at_ms: None,
        };
        assert!(!folder_owned(&folder, "other", false));
        assert!(folder_owned(&folder, "local", true));
    }
}
