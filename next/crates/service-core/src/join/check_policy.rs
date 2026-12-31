//! Read the folder owner's snapshot in the same transaction as the live
//! worker. The revision catches a switch off and back on between renewals.
use super::{DefaultField, folder_defaults};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn grant(
    tx: &Transaction<'_>,
    session: &str,
    project: Option<&str>,
) -> Result<Option<u64>> {
    let rev = tx.query_row(
        "SELECT coalesce(max(revision),0) FROM service_folder_ops",
        [],
        |r| r.get(0),
    )?;
    let mut current: Option<String> = tx.query_row(
        "SELECT nullif(coalesce(
        (SELECT folder FROM service_places WHERE session=?),
        (SELECT id FROM service_folders WHERE project=?)), '')",
        (session, project),
        |r| r.get(0),
    )?;
    for _ in 0..=256 {
        let Some(folder) = current else {
            return Ok(Some(rev));
        };
        current = tx
            .query_row(
                "SELECT parent FROM service_folders WHERE id=?",
                [&folder],
                |r| r.get(0),
            )
            .optional()?
            .context("missing folder")?;
        if let Some(settings) = folder_defaults::read(tx, &folder)? {
            let mut fields = settings
                .into_iter()
                .filter(|x| x.field == DefaultField::LanguageServers);
            if let Some(setting) = fields.next() {
                ensure!(fields.next().is_none(), "duplicate grant");
                return match setting.value.as_deref() {
                    None | Some("on") => Ok(Some(rev)),
                    Some("off") => Ok(None),
                    _ => anyhow::bail!("invalid grant"),
                };
            }
        }
    }
    anyhow::bail!("cyclic folder defaults")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inherited_off_top_override_and_revision() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        super::super::folders::install(&tx)?;
        let check = || grant(&tx, "n-a", Some("demo"));
        assert_eq!(check()?, Some(0));
        tx.execute_batch(r#"
        INSERT INTO service_folders VALUES('a','a',NULL,0,NULL),('b','b','a',0,'demo');
        INSERT INTO service_folder_defaults VALUES('a','[{"field":"language_servers","value":"off"}]');"#)?;
        assert_eq!(check()?, None);
        tx.execute_batch("INSERT INTO service_places VALUES('n-a','')")?;
        assert_eq!(check()?, Some(0));
        tx.execute_batch(
            r#"UPDATE service_places SET folder='b';
          INSERT INTO service_folder_defaults VALUES('b','[{"field":"language_servers"}]');
          INSERT INTO service_folder_ops(operation,intent) VALUES('change','');"#,
        )?;
        assert_eq!(check()?, Some(1));
        tx.execute_batch("UPDATE service_folder_defaults SET settings='bad' WHERE folder='b'")?;
        assert!(check().is_err());
        Ok(())
    }
}
