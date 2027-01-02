//! What a session may do with an account of its owner: close an Antigravity
//! account at once, and use the Machine browser of an account. Everything that
//! gives an account more than it had needs a person, as in the old Matrix.
use super::{
    Operation, Part, Write,
    edits::id,
    errors::{Error, argument, only_keys},
    page::{self, Ask},
    sessions,
    wide::everywhere,
};
use serde_json::{Value, json};

const fn write(name: &'static str, input: &'static str) -> Operation {
    Operation {
        name,
        write: true,
        input,
    }
}

pub(super) const PART: Part = Part {
    open: |door| door.root.acts_on_sessions(),
    operations: &[
        write(
            "accounts.browser_open",
            "{account:string,body:{width:number,height:number,scale:1|2,machine_id?:string,expected_browser?:string}}; open the account's Machine browser on its Machine; machine_id other than that Machine is browser_not_placed; the owner streams the display from the Matrix UI",
        ),
        write(
            "accounts.browser_navigate",
            "{account:string,body:{machine_id:string,instance:{account_id:string,instance_id:string,incarnation:number},url:string,attachment_id?:string,expected_browser?:string}}; https only; machine_id and instance as read from accounts.browser; attachment_id binds to that current viewer; browser_instance_changed when that Machine no longer runs exactly that instance",
        ),
        write(
            "accounts.browser_snapshot",
            "{account:string,body:{machine_id:string,instance:{account_id:string,instance_id:string,incarnation:number}}}; frozen profile snapshot while running; machine_id and instance as read from accounts.browser",
        ),
        write(
            "accounts.browser_hibernate",
            "{account:string,body:{machine_id:string,instance:{account_id:string,instance_id:string,incarnation:number}}}; graceful stop with a snapshot; machine_id and instance as read from accounts.browser",
        ),
        write(
            "accounts.control",
            "{account:string,body:{action:'unadmit'|'block'|'stop_units',expected_revision?:number,confirm?:boolean}}; Antigravity accounts. block with confirm:true durably blocks before it ends every worker of the account. stop_units retries existing stops only. unadmit is not available: admission stands in the deployed configuration. admit, clear, unblock and logout require a person.",
        ),
    ],
    answer: |write| {
        Box::pin(async move {
            let done = if write.name == "accounts.control" {
                control(&write).await
            } else {
                browser(&write).await
            };
            done.unwrap_or_else(|refusal| refusal)
        })
    },
};

fn no(code: &str) -> Value {
    json!({"status":"rejected","error":code})
}

/// The account, with nothing but it and a `body`.
fn account(write: &Write) -> Result<(String, &Value), Error> {
    only_keys(&write.input, &["account", "body"])?;
    let account = id(&write.input, "account")?;
    let body = &write.input["body"];
    if !body.is_object() {
        return Err(argument("body must be an object"));
    }
    Ok((account, body))
}

async fn browser(write: &Write) -> Result<Value, Value> {
    everywhere(write)?;
    let (account, body) = account(write).map_err(|error| sessions::wrong(write, error))?;
    let action = write.name.trim_start_matches("accounts.browser_");
    let asked = Ask {
        path: format!("/v1/machine-browser/{account}/{action}"),
        body: Some(body.clone()),
        reads: "",
        headers: Vec::new(),
    };
    Ok(page::change(write, asked).await)
}

async fn control(write: &Write) -> Result<Value, Value> {
    let wrong = |error| write.refused(error);
    let (account, body) = account(write).map_err(wrong)?;
    only_keys(body, &["action", "expected_revision", "confirm"]).map_err(wrong)?;
    let action = body["action"].as_str().unwrap_or_default();
    match action {
        "unadmit" | "block" | "stop_units" => {}
        "admit" | "clear" | "unblock" | "logout" => {
            return Err(write.refused("owner_only_preference".into()));
        }
        _ => {
            return Err(write.refused(argument(
                "action must be 'unadmit', 'block' or 'stop_units'",
            )));
        }
    }
    let fits = |key: &str, fits: fn(&Value) -> bool| body.get(key).is_none_or(fits);
    if !fits("confirm", Value::is_boolean)
        || !fits("expected_revision", |n| n.is_null() || n.is_i64())
    {
        return Err(write.refused(argument(
            "confirm must be a boolean and expected_revision a number",
        )));
    }
    everywhere(write)?;
    page::owner(&write.door).map_err(wrong)?;
    let gone = || write.refused("unavailable".into());
    let peers = write.door.peers.upgrade().ok_or_else(gone)?;
    let look = {
        let (peers, account) = (peers.clone(), account.clone());
        move || peers.account_blocked(&account)
    };
    let blocked = aside(look).await.map_err(|_| gone())?;
    let Some(blocked) = blocked else {
        return Ok(write.rejected(no("account_unavailable")));
    };
    match (action, blocked) {
        ("unadmit", _) => {
            return Ok(write.rejected(json!({"status":"rejected","error":"deployed_configuration",
                "message":"Admission stands in the deployed configuration. Block the account to close it now."})));
        }
        // The service itself goes on until every worker has ended.
        ("stop_units", false) => return Ok(write.rejected(no("no_unconfirmed_fences"))),
        ("block", _) if body["confirm"] != true => {
            return Ok(write.rejected(no("confirmation_required")));
        }
        _ => {}
    }
    let mut order = write.order(json!({}));
    order.plain = true;
    let root = &write.door.root;
    if let Err(error) = root.begin(&order) {
        return Ok(write.settled(Some(error)));
    }
    let stored = if action == "block" && !blocked {
        let account = account.clone();
        aside(move || peers.block_account(&account)).await.is_ok()
    } else {
        true
    };
    order.receipt = if stored {
        json!({"status":"accepted","completion":"observe domain state","result":{"status":"committed",
            "account":{"account_id":account,"state":"blocked"}},"domain_operation":write.domain})
    } else {
        // The account is closed also if that could not be stored.
        json!({"status":"unknown","outcome":"unknown","domain_operation":write.domain})
    };
    Ok(write.settled(root.conclude(&order).err()))
}

/// Away from the network thread: the accounts stand in the ledger.
pub(super) async fn aside<T: Send + 'static>(
    look: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(look).await?
}
