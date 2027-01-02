//! What a session may do with the extensions of a Machine: the same as in the
//! old Matrix, asked again in the transaction that claims the operation.
use super::*;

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
    pub(crate) fn begin(&self, claim: impl FnOnce(&Transaction<'_>) -> Result<bool>) -> Result<()> {
        let now = (self.lane.now)();
        ensure!(now < self.until_ms, "approval expired");
        self.lane.db.write_with(|tx| {
            let (sender, worker) = asks(tx, &self.lane, &self.order)?;
            ensure!(sender == self.sender && worker == self.worker, CHANGED);
            ensure!(claim(tx)?, "operation conflict");
            let mut order = self.order.clone();
            order.receipt["status"] = json!(OPEN);
            order.receipt["outcome"] = json!("unknown");
            order.receipt(tx, now)
        })
    }
}

impl Joined {
    /// Writes the confirmed result into the open receipt.
    pub(crate) fn plugin_done(&self, order: &Order) -> Result<()> {
        self.db.write_with(|tx| {
            let n = tx.execute(
                "UPDATE agent_operations SET receipt=? WHERE caller=? AND operation=? AND digest=?
                 AND json_extract(receipt,'$.status')=?",
                (
                    order.receipt.to_string(),
                    &order.caller,
                    &order.operation,
                    &order.digest,
                    OPEN,
                ),
            )?;
            ensure!(n == 1, "receipt not open");
            Ok(())
        })
    }
}
