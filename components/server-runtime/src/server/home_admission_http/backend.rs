//! Both ingress modes serialize authentication and commits with their writer.
use super::*;
use crate::home_admission::SessionAdmissionReceipt;
use crate::{actor_ledger::Receipt, actor_runtime::RuntimeDiagnostics};
use futures::future::BoxFuture;
use parking_lot::Mutex;

pub(super) type HomeAdmissionStatus = (NetmapFloorState, bool);

pub(super) trait HomeAdmissionBackend: Send + Sync {
    fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<HomeAdmissionStatus, AdmissionError>;
    fn diagnostics(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Option<RuntimeDiagnostics>, AdmissionError> {
        self.authenticated_status(origin, now)?;
        Ok(None)
    }

    fn run_turn<'a>(&'a self, _: &'a Turn<'a>) -> BoxFuture<'a, anyhow::Result<Receipt>> {
        Box::pin(async { Err(AdmissionError::NotSessionHome.into()) })
    }

    fn admit_session(
        &self,
        home_id: &str,
        origin: AdmissionOrigin<'_>,
        request: &SessionCreateRequest<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<SessionAdmissionReceipt, AdmissionError>;
    fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError>;
}

impl HomeAdmissionBackend for Mutex<HomeAdmissionService> {
    fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<HomeAdmissionStatus, AdmissionError> {
        let mut service = self.lock();
        let (floors, fresh) = service.netmap().authenticated_status(origin, now())?;
        Ok((floors.clone(), fresh))
    }

    fn admit_session(
        &self,
        _: &str,
        origin: AdmissionOrigin<'_>,
        request: &SessionCreateRequest<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<SessionAdmissionReceipt, AdmissionError> {
        self.lock().admit_session(request, origin, now())
    }

    fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError> {
        self.lock().netmap().apply_authenticated_typed(map, now())
    }
}

impl<B: PoolBackend, E: ActorPackExecutor> HomeAdmissionBackend for Arc<ActorRuntimeHost<B, E>> {
    fn authenticated_status(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<HomeAdmissionStatus, AdmissionError> {
        ActorRuntimeHost::authenticated_status(self, origin, now)
    }

    fn diagnostics(
        &self,
        origin: AdmissionOrigin<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Option<RuntimeDiagnostics>, AdmissionError> {
        self.authenticated_status(origin, now)?;
        ActorRuntimeHost::diagnostics(self)
            .map(Some)
            .map_err(AdmissionError::Ledger)
    }

    fn run_turn<'a>(&'a self, turn: &'a Turn<'a>) -> BoxFuture<'a, anyhow::Result<Receipt>> {
        Box::pin(self.turn(turn))
    }

    fn admit_session(
        &self,
        home_id: &str,
        origin: AdmissionOrigin<'_>,
        request: &SessionCreateRequest<'_>,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<SessionAdmissionReceipt, AdmissionError> {
        self.admit_session_at(home_id, request, origin, now)
    }

    fn apply_netmap_revocations(
        &self,
        map: Netmap,
        now: &(dyn Fn() -> i64 + Sync),
    ) -> Result<Vec<String>, NetmapApplyError> {
        ActorRuntimeHost::apply_netmap_revocations(self, map, now)
    }
}
