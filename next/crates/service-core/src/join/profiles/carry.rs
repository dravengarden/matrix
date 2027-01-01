//! The named agents, folder defaults and usage bar order of the old Matrix, once.
//! `install/carry.py` writes the plan. The service must be stopped: this opens its
//! ledger as the only writer. Each item has a receipt, so a second run makes nothing
//! again, and the way back takes only what is still as it was made.
use super::{super::folder_defaults, *};
use sha2::{Digest as _, Sha256};

const MOST: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    agents: Vec<Agent>,
    folders: Vec<Place>,
    /// A provider, or `provider::group` for one of its usage groups.
    usage_order: Vec<String>,
    usage_top_bar_hidden: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Agent {
    name: String,
    provider: String,
    model: Option<String>,
    effort: Option<String>,
    allow_session_override: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Place {
    name: String,
    /// The name of its default agent.
    agent: Option<String>,
    defaults: FolderSettings,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    Check,
    Apply,
    Back,
}

/// One line for each item. `Check` changes nothing and tells what `Apply` would do.
pub fn run(tx: &Transaction<'_>, owner: &str, plan: &Plan, step: Step) -> Result<Vec<String>> {
    ensure!(
        plan.agents.len() <= MOST
            && plan.folders.len() <= MOST
            && plan.usage_order.len() <= MOST
            && plan.usage_top_bar_hidden.len() <= MOST,
        "the plan is too long"
    );
    let mut said = vec![];
    if step == Step::Back {
        // A folder names its agent, so it goes first.
        layout_back(tx, owner, &mut said)?;
        for place in &plan.folders {
            folder_back(tx, place, &mut said)?;
        }
        for agent in &plan.agents {
            agent_back(tx, owner, agent, &mut said)?;
        }
    } else {
        let make = step == Step::Apply;
        for agent in &plan.agents {
            said.push(agent_made(tx, owner, agent, make)?);
        }
        for place in &plan.folders {
            said.push(folder_made(tx, owner, place, make)?);
        }
        said.push(layout_made(tx, owner, plan, make)?);
    }
    Ok(said)
}

fn there(tx: &Transaction<'_>, sql: &str, args: impl rusqlite::Params) -> Result<bool> {
    Ok(tx.query_row(&format!("SELECT EXISTS({sql})"), args, |r| r.get(0))?)
}

/// The account of the agent that bears the name of its provider. Every account
/// of the new system got such an agent when it came, the first one this name.
fn account(tx: &Transaction<'_>, owner: &str, provider: &str) -> Result<Option<String>> {
    Ok(list(tx, owner)?
        .into_iter()
        .find(|p| p.slug == provider && p.draft.runtime == provider)
        .map(|p| p.draft.account_id))
}

fn agent_op(agent: &Agent) -> String {
    format!("carry-{}", slug(&agent.name))
}

fn agent_made(tx: &Transaction<'_>, owner: &str, a: &Agent, make: bool) -> Result<String> {
    let (operation, label) = (agent_op(a), slug(&a.name));
    if there(
        tx,
        "SELECT 1 FROM service_agent_receipts WHERE owner=? AND operation=?",
        (owner, &operation),
    )? {
        return Ok(format!("done: agent {label}"));
    }
    if there(
        tx,
        "SELECT 1 FROM service_agents WHERE owner=? AND slug=?",
        (owner, &label),
    )? {
        return Ok(format!("kept: agent {label} was there already"));
    }
    let Some(account_id) = account(tx, owner, &a.provider)? else {
        return Ok(format!(
            "left out: agent {label}, no account of {}",
            a.provider
        ));
    };
    let draft = Draft {
        name: a.name.clone(),
        runtime: a.provider.clone(),
        backend: a.provider.clone(),
        account_id: account_id.clone(),
        model: a.model.clone(),
        effort: a.effort.clone(),
        allow_session_override: a.allow_session_override,
    };
    ensure!(
        valid(
            &draft,
            &Accounts::from([(a.provider.clone(), account_id)]),
            true
        ),
        "invalid agent {label}"
    );
    if make {
        let made = new(tx, owner, draft)?;
        save(tx, owner, &made)?;
        let body = serde_json::to_vec(&made)?;
        tx.execute(
            "INSERT INTO service_agent_receipts VALUES(?,?,?,?)",
            (owner, operation, Sha256::digest(&body).to_vec(), body),
        )?;
    }
    Ok(format!("new: agent {label}"))
}

fn agent_back(tx: &Transaction<'_>, owner: &str, a: &Agent, said: &mut Vec<String>) -> Result<()> {
    let (operation, label) = (agent_op(a), slug(&a.name));
    let Some(body) = tx
        .query_row(
            "SELECT answer FROM service_agent_receipts WHERE owner=? AND operation=?",
            (owner, &operation),
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
    else {
        return Ok(());
    };
    let id = serde_json::from_slice::<Profile>(&body)?.id;
    let used = there(
        tx,
        "SELECT 1 FROM service_agent_bindings WHERE json_extract(CAST(body AS TEXT),'$.id')=?",
        [&id],
    )? || there(
        tx,
        "SELECT 1 FROM service_folder_defaults WHERE instr(settings,?)",
        [&id],
    )?;
    if used
        || !there(
            tx,
            "SELECT 1 FROM service_agents WHERE owner=? AND id=? AND body=?",
            (owner, &id, &body),
        )?
    {
        said.push(format!("kept: agent {label} is used or was changed"));
        return Ok(());
    }
    tx.execute(
        "DELETE FROM service_agents WHERE owner=? AND id=?",
        (owner, &id),
    )?;
    tx.execute(
        "DELETE FROM service_agent_receipts WHERE owner=? AND operation=?",
        (owner, &operation),
    )?;
    said.push(format!("taken back: agent {label}"));
    Ok(())
}

/// What this step made of a folder: itself or only its defaults.
#[derive(Deserialize, Serialize)]
struct Made {
    folder: String,
    created: bool,
    settings: FolderSettings,
}

fn folder_op(place: &Place) -> String {
    format!("carry/{}", place.name)
}

fn folder_made(tx: &Transaction<'_>, owner: &str, p: &Place, make: bool) -> Result<String> {
    let (operation, name) = (folder_op(p), &p.name);
    if there(
        tx,
        "SELECT 1 FROM service_folder_ops WHERE operation=?",
        [&operation],
    )? {
        return Ok(format!("done: folder {name}"));
    }
    let old: Option<String> = tx
        .query_row(
            "SELECT id FROM service_folders WHERE name=? AND parent IS NULL
             AND id NOT IN (SELECT folder FROM service_folder_trash) ORDER BY position,id LIMIT 1",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = &old
        && folder_defaults::read(tx, id)?.is_some_and(|s| !s.is_empty())
    {
        return Ok(format!("kept: folder {name} has defaults already"));
    }
    let mut settings = p.defaults.clone();
    if let Some(agent) = &p.agent {
        let found = find(tx, owner, &slug(agent))?;
        match found {
            Some(found) => settings.push(serde_json::from_value(
                serde_json::json!({"field":"default_agent_id","value":found.id}),
            )?),
            // Only a real run has made the agent before.
            None if !make => {}
            None => return Ok(format!("left out: folder {name}, no agent {agent}")),
        }
    }
    if make {
        let created = old.is_none();
        let folder = match old {
            Some(id) => id,
            None => {
                let mut random = [0u8; 8];
                getrandom::fill(&mut random).map_err(|_| anyhow::anyhow!("no random source"))?;
                let id = random
                    .iter()
                    .fold("f-".to_owned(), |id, b| id + &format!("{b:02x}"));
                tx.execute(
                    "INSERT INTO service_folders(id,name,parent,position,project)
                     SELECT ?,?,NULL,coalesce(max(position),-1)+1,NULL FROM service_folders WHERE parent IS NULL",
                    (&id, name),
                )?;
                id
            }
        };
        folder_defaults::update(tx, &folder, &settings, &[], true)?;
        let made = Made {
            settings: folder_defaults::read(tx, &folder)?.unwrap_or_default(),
            folder,
            created,
        };
        tx.execute(
            "INSERT INTO service_folder_ops(operation,intent) VALUES(?,?)",
            (operation, serde_json::to_string(&made)?),
        )?;
    }
    Ok(format!("new: defaults of folder {name}"))
}

fn folder_back(tx: &Transaction<'_>, p: &Place, said: &mut Vec<String>) -> Result<()> {
    let (operation, name) = (folder_op(p), &p.name);
    let Some(made) = tx
        .query_row(
            "SELECT intent FROM service_folder_ops WHERE operation=?",
            [&operation],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(());
    };
    let made: Made = serde_json::from_str(&made)?;
    let now = folder_defaults::read(tx, &made.folder)?;
    if serde_json::to_value(&now)? != serde_json::to_value(Some(&made.settings))? {
        said.push(format!("kept: the defaults of folder {name} were changed"));
        return Ok(());
    }
    tx.execute(
        "DELETE FROM service_folder_defaults WHERE folder=?",
        [&made.folder],
    )?;
    let id = &made.folder;
    let mut what = "the defaults of folder";
    if made.created
        && !there(
            tx,
            "SELECT 1 FROM service_places WHERE folder=?1 UNION ALL SELECT 1 FROM service_folders
             WHERE parent=?1 OR (id=?1 AND (name<>?2 OR project IS NOT NULL))
             UNION ALL SELECT 1 FROM service_folder_trash WHERE folder=?1",
            (id, name),
        )?
        && !there(
            tx,
            "SELECT 1 FROM service_drafts WHERE instr(CAST(body AS TEXT),?)",
            [id],
        )?
    {
        tx.execute("DELETE FROM service_folders WHERE id=?", [id])?;
        what = "folder";
    }
    // The revision of the list only grows, so every open page reads it again.
    tx.execute(
        "UPDATE service_folder_ops SET operation=operation||'/undone/'||revision WHERE operation=?",
        [&operation],
    )?;
    tx.execute(
        "INSERT INTO service_folder_ops(operation,intent) VALUES('carry-back/'||hex(randomblob(16)),'')",
        [],
    )?;
    said.push(format!("taken back: {what} {name}"));
    Ok(())
}

fn usage(tx: &Transaction<'_>, owner: &str, ids: &[String]) -> Result<Vec<String>> {
    let mut list = vec![];
    for id in ids {
        let (provider, group) = id.split_once("::").unwrap_or((id, ""));
        if let Some(scope) = account(tx, owner, provider)? {
            list.push(if group.is_empty() {
                format!("bound-{scope}")
            } else {
                format!("bound-{scope}::{group}")
            });
        }
    }
    Ok(list)
}

const LAYOUT: &str = "carry-layout";

fn layout_made(tx: &Transaction<'_>, owner: &str, plan: &Plan, make: bool) -> Result<String> {
    if let Some(request) = tx
        .query_row(
            "SELECT request FROM service_about_layout WHERE owner=?",
            [owner],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        let ours = serde_json::from_str::<Value>(&request)?["operation"] == LAYOUT;
        return Ok(if ours { "done" } else { "kept" }.to_owned() + ": usage bar order");
    }
    let changes = serde_json::json!({
        "usage_order": usage(tx, owner, &plan.usage_order)?,
        "usage_top_bar_hidden": usage(tx, owner, &plan.usage_top_bar_hidden)?,
    });
    if make {
        let request =
            serde_json::json!({"operation":LAYOUT,"expected_revision":0,"changes":changes});
        tx.execute(
            "INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,1,?,?)",
            (owner, request.to_string(), changes.to_string()),
        )?;
    }
    Ok("new: usage bar order".into())
}

fn layout_back(tx: &Transaction<'_>, owner: &str, said: &mut Vec<String>) -> Result<()> {
    if tx.execute(
        "DELETE FROM service_about_layout WHERE owner=? AND revision=1
         AND json_extract(request,'$.operation')=?",
        (owner, LAYOUT),
    )? == 1
    {
        said.push("taken back: usage bar order".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
