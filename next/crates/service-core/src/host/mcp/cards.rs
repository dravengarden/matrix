//! Named sources for query cards. Only the service opens a transaction.
use super::{Door, sessions};
use crate::join::{agent_use, profiles, skills};
type Result<T> = std::result::Result<T, &'static str>;
pub const UNAVAILABLE: &str = "source_unavailable";
pub struct Reader<'a> {
    pub door: &'a Door,
    owner: String,
}

#[derive(Clone)]
pub struct Automation {
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub state: String,
}

impl Reader<'_> {
    pub fn session(&self) -> &str {
        &self.door.binding.launch.session_id
    }
    fn read<T>(
        &self,
        read: impl FnOnce(&rusqlite::Transaction<'_>) -> anyhow::Result<T>,
    ) -> Result<T> {
        self.door
            .root
            .journal()
            .read_with(read)
            .map_err(|_| UNAVAILABLE)
    }
    pub fn sessions<T>(
        &self,
        read: impl FnOnce(&sessions::Reader<'_>) -> anyhow::Result<T>,
    ) -> Result<T> {
        let owner = self.owner.clone();
        self.read(|tx| read(&sessions::Reader { tx, owner }))
    }
    /// The calls of this session, with the Provider of the child.
    pub fn calls(&self) -> Result<Vec<(String, String)>> {
        self.read(|tx| {
            let mut found = tx.prepare(
                "SELECT c.call,json_extract(CAST(s.registration AS TEXT),'$.provider')
                 FROM agent_calls c JOIN service_sessions s ON s.session=c.child
                 WHERE c.caller=? ORDER BY c.rowid LIMIT 4097",
            )?;
            Ok(found
                .query_map([self.session()], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn automations(&self) -> Result<Vec<Automation>> {
        self.read(|tx| {
            let mut found = tx.prepare(
                "SELECT id,title,revision,state FROM automations WHERE owner=? ORDER BY id LIMIT 301",
            )?;
            Ok(found
                .query_map([&self.owner], |r| {
                    Ok(Automation {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        revision: r.get(2)?,
                        state: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}

impl<'a> Reader<'a> {
    pub fn new(door: &'a Door) -> Option<Self> {
        let owner = door
            .root
            .journal()
            .read_with(|tx| sessions::caller(tx, &door.binding))
            .ok()??;
        Some(Self { door, owner })
    }
    pub fn account_names(&self) -> Result<crate::host::account_names::Names> {
        self.read(crate::host::account_names::Names::read)
    }
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn profiles(&self) -> Result<Vec<profiles::Profile>> {
        self.read(|tx| profiles::list(tx, &self.owner))
    }
    pub fn agent_use(&self) -> Result<agent_use::Choices> {
        self.read(|tx| agent_use::read(tx, &self.owner))
    }
    pub fn skill_revision(&self) -> Result<u64> {
        self.read(|tx| Ok(skills::read(tx, &self.owner)?.0))
    }
    pub fn routes(&self) -> Result<Vec<(String, String)>> {
        self.read(|tx|{
            if !tx.table_exists(None,"service_agent_routes")? {return Ok(vec![]);}
            let mut stmt=tx.prepare("SELECT id,agent_ids FROM service_agent_routes WHERE owner=? AND schema_version=1 ORDER BY id LIMIT 301")?;
            Ok(stmt.query_map([&self.owner],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
}
