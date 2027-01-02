//! Operations that a route of the page carries out. Its effect is not in the
//! transaction of the receipt. So the receipt says first that the outcome is
//! open, and then what the route answered. A stop in between leaves it open.
use super::*;
use crate::preferences::AgentPolicy;

pub const OPEN: &str = "pending";

impl Joined {
    /// From here on this number is used, whatever happens.
    pub fn begin(&self, order: &Order) -> Result<()> {
        let mut order = order.clone();
        order.receipt["status"] = json!(OPEN);
        order.receipt["outcome"] = json!("unknown");
        self.keep(&order)
    }

    pub fn conclude(&self, order: &Order) -> Result<()> {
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

    /// What the owner of this session chose for all sessions of an agent.
    pub fn shared_tools(&self, caller: &str) -> Result<Vec<AgentPolicy>> {
        let owner = self.person(caller)?;
        self.db.read_with(|tx| {
            ["codex", "antigravity"]
                .iter()
                .map(|provider| self.agent_defaults(tx, &owner, provider))
                .collect()
        })
    }

    /// The names of the accounts here, each with its provider.
    pub fn account_labels(&self) -> Vec<(String, String)> {
        let all = self.members.iter();
        all.map(|(label, (provider, _))| (label.clone(), provider.clone()))
            .collect()
    }
}
