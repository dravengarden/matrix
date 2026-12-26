//! Terminal reply for a Machine from before the runner was retired.
use super::{ConnectionToken, MachineControl};
use crate::machine_protocol::workflow::{Command, RpcResponse};
use crate::machine_protocol::{MachineCommand, WORKFLOWS_PROTOCOL_VERSION};

impl MachineControl {
    pub fn send_workflow_rpc_reply(
        &self,
        token: &ConnectionToken,
        workflow_id: String,
        run_incarnation: String,
        rpc_id: String,
    ) -> bool {
        let live = self.live.read();
        let Some(conn) = live.connections.get(token.machine_id()) else {
            return false;
        };
        if !live.is_current(token) || conn.protocol < WORKFLOWS_PROTOCOL_VERSION {
            return false;
        }
        let request_id = format!("wf-reply-{}", uuid::Uuid::new_v4());
        conn.tx
            .send(MachineCommand::Workflow {
                request_id,
                request: Box::new(Command::RpcReply {
                    workflow_id,
                    run_incarnation,
                    rpc_id,
                    response: Box::new(RpcResponse::Error {
                        code: "workflow_removed".into(),
                        message: "RunWorkflow was removed. Do not retry.".into(),
                        denied: true,
                    }),
                }),
            })
            .is_ok()
    }
}
