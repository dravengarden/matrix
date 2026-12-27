//! A pending send owns the right to the stream, not the connection lock.
//! A disconnect can therefore revoke it even when no byte is moving.
use super::{Connection, Inner, Link, Phase};
use crate::{Action, Error, Gate, Ledger, Request, unknown, valid, wire};
use account_authority::{Kind, Lease, Sent, Stream};
use actor_contract::{Attempt, Outcome};
use std::{
    io,
    task::{Context, Poll},
    time::Duration,
};

struct Write<L: Ledger> {
    guard: L::Guard,
    lease: Lease<L::Time>,
    timeout: Duration,
    frame: String,
    conn: Connection,
}

struct Writer<'a, L: Ledger> {
    link: &'a Link<L>,
    conn: Connection,
    finished: bool,
}

impl<L: Ledger> Stream for Writer<'_, L> {
    fn poll_write(&mut self, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        // The authority has just taken its last look. Never wait for a lock
        // here, particularly if a refusal is being recorded on another task.
        let Ok(mut i) = self.link.0.try_lock() else {
            return Poll::Ready(Err(io::ErrorKind::Interrupted.into()));
        };
        if self.conn != i.connection || !i.pending || i.changed || i.phase != Phase::Online {
            return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
        }
        i.socket
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .poll_write(cx, bytes)
    }
}

impl<L: Ledger> Drop for Writer<'_, L> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.link.disconnect(self.conn);
        }
    }
}

impl<L: Ledger> Link<L> {
    pub(crate) async fn deliver(&self, attempt: &Attempt, action: Action) -> Outcome {
        if !valid(attempt) {
            return unknown();
        }
        let req = Request {
            attempt: attempt.clone(),
            action,
        };
        let pending = self.with(|i| i.prepare(&req));
        let Write {
            guard,
            lease,
            timeout,
            frame,
            conn,
        } = match pending {
            Ok(Ok(write)) => *write,
            Ok(Err(done)) => return done,
            Err(_) => return unknown(),
        };
        let mut writer = Writer {
            link: self,
            conn,
            finished: false,
        };
        let sent = tokio::time::timeout(
            timeout,
            lease.send(&mut writer, frame.as_bytes(), || {
                guard.valid().then_some(())
            }),
        )
        .await;
        drop(guard);
        let result = self.with(|i| {
            if i.connection != conn || !i.pending {
                return Err(Error::Closed);
            }
            i.pending = false;
            match sent {
                Ok(Sent::Written) => Ok(unknown()),
                Ok(Sent::NotWritten(why)) => i.refused(&attempt.attempt_id, &why),
                Ok(Sent::Unknown(_)) | Err(_) => {
                    i.close()?;
                    Ok(unknown())
                }
            }
        });
        writer.finished = result.is_ok();
        result.unwrap_or_else(|_| unknown())
    }
}

impl<L: Ledger> Inner<L> {
    fn refused(&mut self, id: &str, why: &account_authority::Refusal) -> Result<Outcome, Error> {
        let mut state = self.ledger.load()?;
        state.unsent(id, &serde_json::to_string(why).map_err(|_| Error::Account)?)?;
        state.save(&mut self.ledger, None)?;
        Ok(state.outcome(id))
    }

    pub(crate) fn control(&mut self, req: &Request) -> Result<Outcome, Error> {
        if matches!(req.action, Action::Prompt(_) | Action::Start) {
            return Err(Error::Protocol);
        }
        match self.prepare(req)? {
            Err(done) => Ok(done),
            Ok(_) => Err(Error::Protocol),
        }
    }

    fn prepare(&mut self, req: &Request) -> Result<Result<Box<Write<L>>, Outcome>, Error> {
        let mut state = self.ledger.load()?;
        let id = &req.attempt.attempt_id;
        if let Some(prior) = state.request(id) {
            return Ok(Err(if prior == req {
                state.outcome(id)
            } else {
                unknown()
            }));
        }
        let session = &req.attempt.session;
        let stream = state.stream(session)?;
        let account = stream.binding.account.clone();
        let kind = match req.action {
            Action::Start => Some(Kind::Start),
            Action::Prompt(_) => Some(Kind::Turn),
            Action::Cancel
            | Action::Permission { .. }
            | Action::Hibernate
            | Action::StopSession => None,
        };
        let mut grant = None;
        if let Some(kind) = kind {
            let info = self.ledger.admission(req)?;
            if info.place.machine != self.machine
                || info.account != account
                || info.provider != stream.binding.launch.provider
                || info.provider_account_id != stream.binding.launch.provider_account_id
                || info.write_ms == 0
                || stream
                    .binding
                    .launch
                    .provider_auth_generation
                    .is_some_and(|generation| generation != info.login)
            {
                return Err(Error::Account);
            }
            let attempt = account_authority::Attempt {
                id: id.clone(),
                session: session.clone(),
                number: req.attempt.number,
                kind,
                worker: stream.ready,
                by: info.by,
                place: info.place,
                login: info.login,
                groups: info.groups,
                confirms: false,
            };
            grant = Some((attempt, info.write_ms));
        }
        let ready = kind != Some(Kind::Turn) || stream.ready.is_some();
        let frame = if self.phase == Phase::Online && !self.pending && ready {
            wire::command(req, stream, self.workers.get(session)).ok()
        } else {
            None
        };
        let possible = state.reserve(req, frame.is_some())?;

        let guard = match state.save(&mut self.ledger, Some(req)) {
            Ok(guard) => guard,
            Err(error) => {
                self.close()?;
                return Err(error);
            }
        };
        let Some(frame) = frame.filter(|_| possible) else {
            return Ok(Err(unknown()));
        };
        let Some((attempt, write_ms)) = grant else {
            // These controls cannot start work or add to a turn.
            if guard.valid() {
                self.write(&frame)?;
            }
            return Ok(Err(unknown()));
        };
        let lease = match self.ledger.authority().admit(&account, &attempt) {
            Ok(lease) => lease,
            Err(why) => {
                drop(guard);
                return self.refused(id, &why).map(Err);
            }
        };
        self.pending = true;
        self.changed = false;
        Ok(Ok(Box::new(Write {
            guard,
            lease,
            timeout: Duration::from_millis(write_ms),
            frame,
            conn: self.connection,
        })))
    }
}
