use anyhow::bail;

use crate::{
    managed_calls::lifecycle::Record as Call,
    server::workflow_actor,
    store::{
        agent_api_operations::peer_watches::{PeerWatch, PeerWatchAdmission},
        background_commands::{AdmitBackgroundCommand, AdmitBackgroundCommandOutcome},
        notices::{
            new_work::{NewCall, NewWork},
            start::Said,
        },
        workflows::AdmitWorkflow,
    },
};

/// Here the tests record new work themselves.
pub(super) struct NothingNew;

impl NewWork for NothingNew {
    fn command(
        &self,
        _: AdmitBackgroundCommand,
        _: Option<(&'static str, String)>,
    ) -> Said<'_, AdmitBackgroundCommandOutcome> {
        Box::pin(async { bail!("no new command") })
    }

    fn workflow(&self, _: AdmitWorkflow) -> Said<'_, Option<workflow_actor::Reply>> {
        Box::pin(async { bail!("no new workflow") })
    }

    fn call<'a>(&'a self, _: NewCall<'a>) -> Said<'a, String> {
        Box::pin(async { bail!("no new call") })
    }

    fn call_may_start<'a>(&'a self, _: &'a Call) -> Said<'a, bool> {
        Box::pin(async { bail!("no new call") })
    }

    fn watch<'a>(&'a self, _: &'a PeerWatch) -> Said<'a, PeerWatchAdmission> {
        Box::pin(async { bail!("no new watch") })
    }
}
