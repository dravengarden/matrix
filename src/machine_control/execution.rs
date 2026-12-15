use super::{MachineControl, Reply, ReplyKind, RequestBinding};
use crate::machine_protocol::{
    MachineCommand,
    execution::{Action, Request, Response},
};

use std::sync::Arc;
use tokio::sync::{Notify, Semaphore, SemaphorePermit};

/// One lane per authenticated connection. Parent reservations outlive registry
/// replacement but never span a reconnect, even on the same Machine.
pub(super) struct GatewayInstalls {
    slots: Semaphore,
    parents: parking_lot::Mutex<std::collections::HashMap<String, Option<Arc<Notify>>>>,
}

impl Default for GatewayInstalls {
    fn default() -> Self {
        Self {
            slots: Semaphore::new(16),
            parents: parking_lot::Mutex::default(),
        }
    }
}

pub struct GatewayInstall {
    lane: Arc<GatewayInstalls>,
    parent: String,
}

impl GatewayInstall {
    pub async fn acquire(&self) -> SemaphorePermit<'_> {
        self.lane
            .slots
            .acquire()
            .await
            .expect("gateway lane stays open")
    }
}

impl Drop for GatewayInstall {
    fn drop(&mut self) {
        if let Some(Some(wake)) = self.lane.parents.lock().remove(&self.parent) {
            wake.notify_one();
        }
    }
}

impl MachineControl {
    /// If a previous grant still owns this parent, wake reconciliation on
    /// release. Register the wake and check occupancy under the same lock.
    pub fn reserve_gateway_install(
        &self,
        token: &super::ConnectionToken,
        parent: &str,
        wake: &Arc<Notify>,
    ) -> Option<GatewayInstall> {
        let lane = self
            .live
            .read()
            .connections
            .get(token.machine_id())
            .filter(|c| c.token.same(token))?
            .gateway_installs
            .clone();
        let mut parents = lane.parents.lock();
        if let Some(waiter) = parents.get_mut(parent) {
            *waiter = Some(wake.clone());
            return None;
        }
        parents.insert(parent.to_owned(), None);
        drop(parents);
        Some(GatewayInstall {
            lane,
            parent: parent.to_owned(),
        })
    }

    pub async fn execution_request(
        &self,
        machine_id: &str,
        request: Request,
    ) -> Result<Response, String> {
        // Creation requests have target-owned identities and observe an
        // existing preparation after reconnect. Keep that identity; never
        // retry an arbitrary execution effect or mint another session here.
        let recoverable = matches!(
            request.action,
            Action::Inventory | Action::PrepareRuntime { .. } | Action::Prepare { .. }
        );
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let connection = self.operation_connection(machine_id).ok();
            let result = self
                .execution_request_once(machine_id, request.clone())
                .await;
            if result.is_ok()
                || !recoverable
                || tokio::time::Instant::now() >= deadline
                || connection
                    .as_ref()
                    .is_some_and(|connection| self.is_current(connection))
            {
                return result;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    async fn execution_request_once(
        &self,
        machine_id: &str,
        request: Request,
    ) -> Result<Response, String> {
        let connection = self.operation_connection(machine_id)?;
        self.execution_request_on_connection(&connection, request)
            .await
    }

    /// Pin dispatch to the target connection and, when required by an
    /// experiment override, the admitted runtime connection in the same lock.
    pub async fn execution_request_bound(
        &self,
        target_connection: &super::ConnectionToken,
        runtime_connection: Option<&super::ConnectionToken>,
        request: Request,
    ) -> Result<Response, String> {
        let binding = runtime_connection
            .map_or(RequestBinding::Connection(target_connection), |runtime| {
                RequestBinding::ExecutionConnections(target_connection, runtime)
            });
        self.execution_request_with_binding(target_connection, binding, request)
            .await
    }

    pub(super) async fn execution_request_on_connection(
        &self,
        connection: &super::ConnectionToken,
        request: Request,
    ) -> Result<Response, String> {
        self.execution_request_with_binding(
            connection,
            RequestBinding::Connection(connection),
            request,
        )
        .await
    }

    async fn execution_request_with_binding(
        &self,
        connection: &super::ConnectionToken,
        binding: RequestBinding<'_>,
        request: Request,
    ) -> Result<Response, String> {
        let machine_id = connection.machine_id();
        let timeout = if matches!(
            request.action,
            Action::Prepare { .. } | Action::Recover { .. }
        ) {
            super::WORKSPACE_ADAPTER_TIMEOUT + std::time::Duration::from_secs(30)
        } else {
            std::time::Duration::from_secs(30)
        };
        let id = self.request_id("execution")?;
        let (response, _pending) = self.begin_request(
            machine_id,
            &id,
            MachineCommand::Execution {
                request_id: id.clone(),
                request: Box::new(request),
            },
            ReplyKind::Execution,
            Some(binding),
        )?;
        let response = tokio::time::timeout(timeout, response).await;
        if !self.is_current(connection) {
            return Err("Execution Machine connection changed; observe the original operation before proceeding".to_owned());
        }
        match response {
            Ok(Ok(Reply::Execution(response))) => Ok(*response),
            _ => Err(
                "Execution response unavailable; observe the original operation before proceeding"
                    .to_owned(),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::MachineEvent;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    fn request(service: &str, machine: &str) -> Request {
        Request {
            service_id: service.into(),
            machine_id: machine.into(),
            action: Action::Inventory,
        }
    }

    #[tokio::test]
    async fn execution_requires_exact_site_and_capable_peer_before_dispatch() {
        for (protocol, service, machine) in [
            (22, "service-test", "target"),
            (23, "foreign", "target"),
            (23, "service-test", "other"),
        ] {
            let control = MachineControl::default();
            let (tx, mut commands) = mpsc::unbounded_channel();
            control.install("target".into(), "epoch".into(), false, protocol, tx);
            assert!(
                control
                    .execution_request("target", request(service, machine))
                    .await
                    .is_err()
            );
            assert!(commands.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn execution_replies_are_typed_private_and_not_inventory_history() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut commands) = mpsc::unbounded_channel();
        let connection = control.install("target".into(), "epoch".into(), false, 23, tx);
        let caller = Arc::clone(&control);
        let pending = tokio::spawn(async move {
            caller
                .execution_request_once("target", request("service-test", "target"))
                .await
        });
        let MachineCommand::Execution { request_id, .. } = commands.recv().await.unwrap() else {
            panic!("execution command")
        };
        control.record_remote(
            &connection,
            MachineEvent::AdapterResponse {
                request_id: request_id.clone(),
                accepted: true,
                payload: Some(serde_json::json!({"private": "wrong-kind"})),
                detail: None,
                refusal: None,
            },
        );
        assert!(!pending.is_finished());
        let response = Response::Call {
            response: crate::execution_protocol::Response::Operation {
                outcome: crate::execution_protocol::Outcome::Completed {
                    reply: serde_json::json!({"result": "source-sentinel"}),
                },
            },
        };
        control.record_remote(
            &connection,
            MachineEvent::ExecutionResponse {
                request_id,
                response: Box::new(response.clone()),
            },
        );
        assert_eq!(pending.await.unwrap().unwrap(), response);
        assert!(control.live.read().events.is_empty());
        assert!(!format!("{response:?}").contains("source-sentinel"));
    }

    #[tokio::test]
    async fn execution_receipt_cannot_cross_machine_connection_replacement() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut commands) = mpsc::unbounded_channel();
        let old = control.install("target".into(), "epoch".into(), false, 23, tx);
        let caller = Arc::clone(&control);
        let pending = tokio::spawn(async move {
            caller
                .execution_request_once("target", request("service-test", "target"))
                .await
        });
        let MachineCommand::Execution { request_id, .. } = commands.recv().await.unwrap() else {
            panic!("execution command")
        };
        let (tx, mut new_commands) = mpsc::unbounded_channel();
        control.install("target".into(), "epoch".into(), false, 23, tx);
        control.record_remote(
            &old,
            MachineEvent::ExecutionResponse {
                request_id,
                response: Box::new(Response::Inventory { executor: None }),
            },
        );
        assert!(pending.await.unwrap().is_err());
        assert!(new_commands.try_recv().is_err());
    }

    #[tokio::test]
    async fn creation_recovers_the_same_preparation_after_connection_replacement() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut old_commands) = mpsc::unbounded_channel();
        control.install("target".into(), "old".into(), false, 23, tx);
        let caller = Arc::clone(&control);
        let original = Request {
            service_id: "service-test".into(),
            machine_id: "target".into(),
            action: Action::PrepareRuntime {
                session_id: "original-session".into(),
            },
        };
        let intended = original.clone();
        let pending =
            tokio::spawn(async move { caller.execution_request("target", original).await });
        let MachineCommand::Execution {
            request_id: old_id,
            request: first,
        } = old_commands.recv().await.unwrap()
        else {
            panic!("execution")
        };
        assert_eq!(*first, intended);
        let (tx, mut new_commands) = mpsc::unbounded_channel();
        let fresh = control.install("target".into(), "new".into(), false, 23, tx);
        let MachineCommand::Execution {
            request_id,
            request: second,
        } = tokio::time::timeout(std::time::Duration::from_secs(2), new_commands.recv())
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("execution")
        };
        assert_ne!(old_id, request_id);
        assert_eq!(*second, intended);
        let response = Response::RuntimePrepared {
            runtime: crate::execution_environment::RuntimeLocation {
                machine_id: "target".into(),
                cwd: "/original-entry".into(),
            },
        };
        control.record_remote(
            &fresh,
            MachineEvent::ExecutionResponse {
                request_id,
                response: Box::new(response.clone()),
            },
        );
        assert_eq!(pending.await.unwrap().unwrap(), response);
    }

    #[tokio::test]
    async fn execution_request_bound_refuses_dispatch_when_runtime_connection_changes() {
        let control = MachineControl::default();
        let (target_tx, mut target_commands) = mpsc::unbounded_channel();
        let target_conn = control.install("target".into(), "t1".into(), false, 62, target_tx);
        let (runtime_tx, _runtime_commands) = mpsc::unbounded_channel();
        let runtime_conn = control.install("runtime".into(), "r1".into(), false, 62, runtime_tx);

        // Downgrade/reconnect the separate runtime Machine BEFORE dispatch.
        let (runtime_tx2, _runtime_commands2) = mpsc::unbounded_channel();
        control.install("runtime".into(), "r2".into(), false, 61, runtime_tx2);

        let err = control
            .execution_request_bound(
                &target_conn,
                Some(&runtime_conn),
                request("service-test", "target"),
            )
            .await
            .unwrap_err();
        assert!(err.contains("Runtime Machine connection changed"));
        assert!(
            target_commands.try_recv().is_err(),
            "target Machine must never receive execution command after runtime token changed"
        );
    }
}
