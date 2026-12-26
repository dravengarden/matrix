//! New work once the actors have the work of the sessions. Its sessions grant a lease
//! before anything is recorded, and keep it before anything starts. The one who asks
//! the sessions and the actors is in the server.
use super::start::Said;
use crate::{
    managed_calls::{Request, lifecycle::Record},
    store::{
        agent_api_operations::peer_watches::{PeerWatch, PeerWatchAdmission},
        background_commands::{AdmitBackgroundCommand, AdmitBackgroundCommandOutcome},
        workflows::{steps::Reply, types::AdmitWorkflow},
    },
};

/// Of a new call.
pub struct NewCall<'a> {
    pub record: &'a Record,
    pub request: &'a Request,
    pub owner_turn: Option<i64>,
    /// Who gets a push about its end.
    pub owner: Option<String>,
    /// The approval that allows it, if a person was asked. It has to stand still.
    pub approval: Option<&'a str>,
}

/// An error means that nobody knows whether it was recorded. Nothing has started then.
pub trait NewWork: Send + Sync {
    /// `refused`: the account may not start one now. An earlier request with the same
    /// operation gets its answer anyway.
    fn command(
        &self,
        new: AdmitBackgroundCommand,
        refused: Option<(&'static str, String)>,
    ) -> Said<'_, AdmitBackgroundCommandOutcome>;
    /// `None`: the session cannot have new work now. After [`Reply::Workflow`] with
    /// `first`, the caller asks the Machine, once.
    fn workflow(&self, new: AdmitWorkflow) -> Said<'_, Option<Reply>>;
    /// The first call of this request.
    fn call<'a>(&'a self, new: NewCall<'a>) -> Said<'a, String>;
    /// Before a call starts. False: its session has given it up, so it never starts.
    fn call_may_start<'a>(&'a self, call: &'a Record) -> Said<'a, bool>;
    fn watch<'a>(&'a self, new: &'a PeerWatch) -> Said<'a, PeerWatchAdmission>;
}
