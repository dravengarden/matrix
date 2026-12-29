//! Only folder metadata goes here. Session and draft removal must already
//! have succeeded in the very same transaction, by their own confirmed plans.
use super::*;
use rusqlite::Transaction;
use std::collections::BTreeSet;

const CHANGED: &str = "not accepted: a folder or its contents changed. Nothing was deleted";

pub(super) fn erase(
    tx: &Transaction<'_>,
    offers: &manage::Offers,
    operation: &str,
    plan: &FolderPlan,
) -> Result<()> {
    ensure!(
        offers.empty_trash || offers.delete_permanently,
        "not accepted: folders cannot be deleted permanently here"
    );
    folder_trash::check(tx, offers, plan.revision)?;
    let ids: BTreeSet<_> = plan.items.iter().map(|f| f.id.as_str()).collect();
    ensure!(!ids.is_empty() && ids.len() == plan.items.len(), CHANGED);
    for f in &plan.items {
        ensure!(
            tx.prepare(
                "SELECT 1 FROM service_folder_trash t JOIN service_folders f ON f.id=t.folder
                        WHERE folder=? AND batch=? AND since=?"
            )?
            .exists((&f.id, &f.batch, f.trashed_ms))?,
            CHANGED
        );
    }
    // The page names every descendant. A newly filed document, a kept
    // session or an unlisted subtree vetoes the entire commit.
    let named = serde_json::to_string(&ids)?;
    ensure!(
        !tx.prepare(
            "WITH named(id) AS (SELECT value FROM json_each(?))
             SELECT 1 FROM service_folders WHERE parent IN named AND id NOT IN named
             UNION ALL SELECT 1 FROM service_places WHERE folder IN named
             UNION ALL SELECT 1 FROM service_folder_trash_items WHERE folder IN named AND lifted=0
             UNION ALL SELECT 1 FROM library_documents
               WHERE json_extract(CAST(metadata AS TEXT),'$.parent_id') IN named"
        )?
        .exists([&named])?,
        CHANGED
    );
    for f in &plan.items {
        tx.execute(
            "DELETE FROM service_folder_trash_items WHERE folder=? AND lifted=1",
            [&f.id],
        )?;
        tx.execute(
            "DELETE FROM service_folder_defaults WHERE folder=?",
            [&f.id],
        )?;
        tx.execute("DELETE FROM service_folder_trash WHERE folder=?", [&f.id])?;
        tx.execute("DELETE FROM service_folders WHERE id=?", [&f.id])?;
        tx.execute(
            "DELETE FROM service_folder_lifts WHERE batch=?1 AND NOT EXISTS
                    (SELECT 1 FROM service_folder_trash WHERE batch=?1)",
            [&f.batch],
        )?;
    }
    tx.execute(
        "INSERT INTO service_folder_ops(operation,intent) VALUES(?,'')",
        [format!("erase/{operation}")],
    )?;
    Ok(())
}
