//! What a session may do with the extensions of a Machine: the same as in the
//! old Matrix, asked again in the transaction that claims the operation.
use super::*;
use crate::host::extension::reconcile::End;
use machine_wire::removal::UninstallStep;

/// The state of a receipt whose effect nobody has confirmed yet.
const OPEN: &str = "pending";

/// A session of a person, as it was when it asked.
pub struct Right {
    lane: Joined,
    order: Order,
    sender: Registration,
    worker: Option<String>,
    pub(crate) until_ms: u64,
}

impl Joined {
    pub(crate) fn plugin_right(&self, order: Order, until_ms: u64) -> Result<Right> {
        let lane = self.lane(&order.caller)?;
        let (sender, worker) = lane.db.read_with(|tx| asks(tx, &lane, &order))?;
        Ok(Right {
            lane,
            order,
            sender,
            worker,
            until_ms,
        })
    }
}

/// The session and its worker, if it may change extensions now.
fn asks(
    tx: &Transaction<'_>,
    lane: &Joined,
    order: &Order,
) -> Result<(Registration, Option<String>)> {
    let sender = order.sender(tx, lane)?;
    ensure!(
        placed(tx, &order.caller)?.is_some_and(|own| lane.offers.reach.contains(&own)),
        ELSEWHERE
    );
    let worker = machine::view(tx, &order.caller)?.and_then(|view| view.binding.worker);
    Ok((sender, worker))
}

impl Right {
    /// The subject of the person whose session it is.
    pub(crate) fn person(&self) -> Option<String> {
        match &self.sender.owner {
            Principal::Person(subject) => Some(subject.clone()),
            _ => None,
        }
    }

    /// Opens the receipt together with the claim of the operation. Nothing is
    /// stored if the session, its worker or its person changed since it asked.
    pub(crate) fn begin(
        &self,
        claim: impl FnOnce(&Transaction<'_>, (&str, &str)) -> Result<bool>,
    ) -> Result<()> {
        let now = (self.lane.now)();
        ensure!(now < self.until_ms, "approval expired");
        self.lane.db.write_with(|tx| {
            let (sender, worker) = asks(tx, &self.lane, &self.order)?;
            ensure!(sender == self.sender && worker == self.worker, CHANGED);
            let asked = (self.order.caller.as_str(), self.order.operation.as_str());
            ensure!(claim(tx, asked)?, "operation conflict");
            let mut order = self.order.clone();
            order.receipt["status"] = json!(OPEN);
            order.receipt["outcome"] = json!("unknown");
            order.receipt(tx, now)
        })
    }
}

/// A person went on without the end of this removal, so nobody will learn it.
pub(crate) fn lost(tx: &Transaction<'_>, session: &str, operation: &str) -> Result<()> {
    let what = json!({"status":"unknown",
        "message":"the Machine never said what became of it, and a person changed the extension since. Read plugins.list"});
    tx.execute(
        "UPDATE agent_operations SET receipt=json_patch(receipt,?)
            WHERE caller=? AND operation=? AND json_extract(receipt,'$.status')=?",
        (what.to_string(), session, operation, OPEN),
    )?;
    Ok(())
}

/// Writes the end of a removal into the receipt that waits for it, in the
/// transaction that closes the change.
pub(crate) fn close(
    tx: &Transaction<'_>,
    session: &str,
    operation: &str,
    step: &UninstallStep,
    end: &End,
) -> Result<()> {
    let (status, mut what) = match end {
        End::Applied(receipt) => (
            "accepted",
            json!({"http_status":200,"result":{"operation_id":step.operation_id,
                "phase":"completed","provider_id":step.plugin_id,"machine_id":step.machine_id,
                "deleted_session_ids":[],"purge_after_ms":0,"machine_receipt":receipt}}),
        ),
        End::Rejected(receipt) => (
            "rejected",
            json!({"error":"machine_refused","machine_receipt":receipt,
                "message":"the Machine refused it and removed nothing"}),
        ),
        End::Never => (
            "rejected",
            json!({"error":"no_effect",
                "message":"it had no effect on the Machine and no longer can; ask for a new plan"}),
        ),
    };
    what["status"] = json!(status);
    tx.execute(
        "UPDATE agent_operations SET receipt=json_patch(json_remove(receipt,'$.outcome'),?)
            WHERE caller=? AND operation=? AND json_extract(receipt,'$.status')=?",
        (what.to_string(), session, operation, OPEN),
    )?;
    Ok(())
}
