//! Private typed protobuf extension, separate from upstream read operations.
//! A transport error is not proof that an admitted native mutation did nothing.
use super::*;

#[allow(
    dead_code,
    clippy::struct_excessive_bools,
    reason = "generated complete private wire codec, shared with the native server"
)]
pub(super) mod wire {
    include!(concat!(env!("OUT_DIR"), "/zed.messages.rs"));
}

use wire::cowboy_buffer_sync::Action;
use wire::cowboy_buffer_sync_envelope::Payload;
use wire::cowboy_buffer_sync_response::{Phase, Refusal};

type ResponseSender = oneshot::Sender<Option<Payload>>;
type Pending = Arc<std::sync::Mutex<HashMap<u32, ResponseSender>>>;

pub(super) async fn support(zed: Option<&Zed>) -> Result<Response> {
    let zed = zed.context("native runtime is unavailable")?;
    let instance = zed.sync.probe(zed).await?;
    Ok(Response::NativeSyncSupport {
        api_version: ADAPTER_VERSION,
        protocol: 1,
        instance: format!("{:032x}", u128::from_be_bytes(instance)),
    })
}

#[cfg(test)]
mod connected;
#[cfg(test)]
mod tests;

fn valid_version(version: &[wire::CowboyBufferSyncVersion]) -> bool {
    version.len() <= 256
        && version
            .iter()
            .all(|entry| u16::try_from(entry.replica_id).is_ok() && entry.timestamp > 0)
        && version
            .windows(2)
            .all(|pair| pair[0].replica_id < pair[1].replica_id)
}

fn no_content(request: &wire::CowboyBufferSync) -> bool {
    request.buffer_id == 0
        && request.version.is_empty()
        && request.content_sha256.is_empty()
        && request.content_bytes == 0
}

fn validate_request(request: &wire::CowboyBufferSync) -> Result<Action> {
    anyhow::ensure!(
        request.project_id == proto::REMOTE_SERVER_PROJECT_ID
            && request.protocol == 1
            && request.encoded_len() <= 8 * 1024,
        "invalid private native request"
    );
    let action = Action::from_i32(request.action).context("invalid native sync action")?;
    let valid = match action {
        Action::Probe => {
            request.instance.is_empty() && request.operation_id == 0 && no_content(request)
        }
        Action::Prepare => {
            request.instance.len() == 16
                && request.operation_id == 0
                && request.buffer_id > 0
                && valid_version(&request.version)
                && request.content_sha256.len() == 32
                && request.content_bytes <= 4 * 1024 * 1024
        }
        Action::Apply | Action::Query | Action::Retire => {
            request.instance.len() == 16 && request.operation_id > 0 && no_content(request)
        }
        Action::Unspecified => false,
    };
    anyhow::ensure!(valid, "invalid private native request shape");
    Ok(action)
}

fn validate_response(
    request: &wire::CowboyBufferSync,
    response: &wire::CowboyBufferSyncResponse,
) -> Result<()> {
    let action = validate_request(request)?;
    anyhow::ensure!(
        response.protocol == 1
            && response.instance.len() == 16
            && valid_version(&response.version)
            && response.content_bytes <= 4 * 1024 * 1024,
        "invalid private native response"
    );
    let phase = Phase::from_i32(response.phase).context("invalid native sync phase")?;
    let correlated = match action {
        Action::Probe => phase == Phase::Supported && response.operation_id == 0,
        Action::Prepare => {
            phase == Phase::Prepared
                && response.operation_id > 0
                && response.instance == request.instance
        }
        Action::Apply | Action::Query | Action::Retire => {
            response.instance == request.instance
                && response.operation_id == request.operation_id
                && match action {
                    Action::Apply => matches!(
                        phase,
                        Phase::Pending | Phase::Applied | Phase::Refused | Phase::Retired
                    ),
                    Action::Retire => matches!(phase, Phase::Pending | Phase::Retired),
                    _ => matches!(
                        phase,
                        Phase::Prepared
                            | Phase::Pending
                            | Phase::Applied
                            | Phase::Refused
                            | Phase::Retired
                    ),
                }
        }
        Action::Unspecified => false,
    };
    let content_valid = if phase == Phase::Applied {
        response.content_sha256.len() == 32
    } else {
        response.content_sha256.is_empty()
            && response.content_bytes == 0
            && response.version.is_empty()
    };
    let refusal_valid = if phase == Phase::Refused {
        matches!(
            Refusal::from_i32(response.refusal),
            Some(Refusal::Changed | Refusal::Source | Refusal::Shared | Refusal::Budget)
        )
    } else {
        response.refusal == Refusal::None as i32
    };
    anyhow::ensure!(
        correlated && content_valid && refusal_valid,
        "native sync response does not match the original request"
    );
    Ok(())
}

pub(super) struct Transport {
    outbound: mpsc::Sender<wire::CowboyBufferSyncEnvelope>,
    pending: Pending,
    navigation_sequence: AtomicU64,
    #[cfg(test)]
    pub(crate) worktree_fault: super::worktree_recovery::fault::Fault,
    #[cfg(test)]
    close_fault: std::sync::atomic::AtomicU8,
    #[cfg(test)]
    navigation_fault: std::sync::atomic::AtomicU8,
}

struct PendingGuard<'a> {
    transport: &'a Transport,
    id: u32,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.transport
            .pending
            .lock()
            .expect("native sync pending poisoned")
            .remove(&self.id);
    }
}

impl Transport {
    pub fn new() -> (Arc<Self>, mpsc::Receiver<wire::CowboyBufferSyncEnvelope>) {
        let (outbound, receiver) = mpsc::channel(32);
        (
            Arc::new(Self {
                outbound,
                pending: Arc::default(),
                navigation_sequence: AtomicU64::new(1),
                #[cfg(test)]
                worktree_fault: super::worktree_recovery::fault::Fault::default(),
                #[cfg(test)]
                close_fault: std::sync::atomic::AtomicU8::new(0),
                #[cfg(test)]
                navigation_fault: std::sync::atomic::AtomicU8::new(0),
            }),
            receiver,
        )
    }

    pub fn stopped(&self) {
        self.pending
            .lock()
            .expect("native sync pending poisoned")
            .clear();
    }

    pub fn response(&self, id: u32, encoded: &[u8]) -> bool {
        let Some(sender) = self
            .pending
            .lock()
            .expect("native sync pending poisoned")
            .remove(&id)
        else {
            return false;
        };
        let response = wire::CowboyBufferSyncEnvelope::decode(encoded)
            .ok()
            .and_then(|value| {
                if value.responding_to != Some(id) {
                    return None;
                }
                match value.payload? {
                    response @ (Payload::Response(_)
                    | Payload::NavigationResponse(_)
                    | Payload::CloseResponse(_)
                    | Payload::AnalysisResponse(_)
                    | Payload::OpenAttemptResponse(_)
                    | Payload::OpenTargetResponse(_)
                    | Payload::WorktreeAttemptResponse(_)) => Some(response),
                    Payload::Request(_)
                    | Payload::NavigationRequest(_)
                    | Payload::CloseRequest(_)
                    | Payload::AnalysisRequest(_)
                    | Payload::OpenAttemptRequest(_)
                    | Payload::OpenTargetRequest(_)
                    | Payload::WorktreeAttemptRequest(_) => None,
                }
            });
        // Test-only loss of an actual native acknowledgement, never a synthetic
        // success or a production timeout override. Dropping the sender loses
        // observation, not the already completed original native effect.
        #[cfg(test)]
        if matches!(response.as_ref(), Some(Payload::CloseResponse(value))
            if value.outcome == wire::cowboy_close_buffers_response::Outcome::Closed as i32)
            && self
                .close_fault
                .compare_exchange(1, 2, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            return true;
        }
        #[cfg(test)]
        if matches!(response.as_ref(), Some(Payload::NavigationResponse(value))
            if value.protocol == 2 && value.outcome == wire::cowboy_navigation_response::Outcome::Complete as i32)
            && self
                .navigation_fault
                .compare_exchange(1, 2, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            return true;
        }
        let _ = sender.send(response);
        true
    }

    #[cfg(test)]
    pub(crate) fn discard_next_close_response(&self) {
        assert_eq!(self.close_fault.swap(1, Ordering::Relaxed), 0);
    }

    #[cfg(test)]
    pub(crate) fn discarded_close_response(&self) -> bool {
        self.close_fault.load(Ordering::Relaxed) == 2
    }

    #[cfg(test)]
    pub(crate) fn discard_next_navigation_response(&self) {
        assert_eq!(self.navigation_fault.swap(1, Ordering::Relaxed), 0);
    }

    pub async fn request(
        &self,
        zed: &ZedRuntime,
        request: wire::CowboyBufferSync,
    ) -> Result<wire::CowboyBufferSyncResponse> {
        validate_request(&request)?;
        let Payload::Response(response) = self
            .exchange(zed, Payload::Request(request.clone()))
            .await?
        else {
            anyhow::bail!("unexpected private native response kind");
        };
        validate_response(&request, &response)?;
        Ok(response)
    }

    pub(super) async fn exchange(&self, zed: &ZedRuntime, payload: Payload) -> Result<Payload> {
        let id = Self::message_id(zed)?;
        let (sender, receiver) = oneshot::channel();
        {
            let mut pending = self.pending.lock().expect("native sync pending poisoned");
            anyhow::ensure!(
                pending.len() < 32 && !pending.contains_key(&id),
                "private native transport capacity reached"
            );
            pending.insert(id, sender);
        }
        let _guard = PendingGuard {
            transport: self,
            id,
        };
        let response = tokio::time::timeout(Duration::from_secs(30), async {
            self.outbound
                .send(wire::CowboyBufferSyncEnvelope {
                    id,
                    responding_to: None,
                    payload: Some(payload),
                })
                .await
                .context("native sync writer ended")?;
            receiver
                .await
                .context("native sync reader ended")?
                .context("native sync response unavailable")
        })
        .await
        .context("native sync observation timed out")??;
        Ok(response)
    }

    fn message_id(zed: &ZedRuntime) -> Result<u32> {
        zed.next_message_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                (id > 0 && id < 1_000_000_000).then_some(id + 1)
            })
            .map_err(|_| anyhow::anyhow!("native request IDs exhausted"))
    }

    pub(super) fn navigation_id(&self) -> Result<u64> {
        self.navigation_sequence
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| anyhow::anyhow!("navigation operation IDs exhausted"))
    }

    pub(super) fn forget_navigation(
        &self,
        zed: &ZedRuntime,
        mut request: wire::CowboyNavigation,
    ) -> Result<()> {
        request.action = wire::cowboy_navigation::Action::Forget as i32;
        self.outbound
            .try_send(wire::CowboyBufferSyncEnvelope {
                id: Self::message_id(zed)?,
                responding_to: None,
                payload: Some(Payload::NavigationRequest(request)),
            })
            .context("native navigation retirement queue unavailable")
    }

    /// Receipt GC only, after a matching Closed observation. This cannot
    /// remove native buffers and allocates no reply waiter. A full queue
    /// leaves the retirement with its caller for a later attempt.
    pub(super) fn forget_close(
        &self,
        zed: &ZedRuntime,
        mut request: wire::CowboyCloseBuffers,
    ) -> Result<()> {
        request.action = wire::cowboy_close_buffers::Action::Forget as i32;
        self.outbound
            .try_send(wire::CowboyBufferSyncEnvelope {
                id: Self::message_id(zed)?,
                responding_to: None,
                payload: Some(Payload::CloseRequest(request)),
            })
            .context("native close retirement queue unavailable")
    }

    pub async fn probe(&self, zed: &ZedRuntime) -> Result<[u8; 16]> {
        let reply = self
            .request(
                zed,
                wire::CowboyBufferSync {
                    protocol: 1,
                    action: Action::Probe as i32,
                    ..Default::default()
                },
            )
            .await?;
        reply
            .instance
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid native process instance"))
    }
}
