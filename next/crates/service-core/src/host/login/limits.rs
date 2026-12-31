//! The Google limits of one signed-in account, for one question of the timer
//! or of a person, see `storage/quotas.rs`. The Machine first proves the stored profile, then runs the usage reader of
//! the installed signed package. Nothing here asks twice.
use super::*;
use crate::account_contract::{Limit, Quota};
use machine_link::Gate as _;
use tokio::sync::oneshot;

pub(in crate::host) type Answer = std::result::Result<Quota, &'static str>;

pub(super) struct Reading {
    id: String,
    row: Option<Row>,
    replica: Option<u64>,
    // The time this question took.
    reserved: u64,
    // The first answer proves the profile, the second carries the figures.
    reader: bool,
    answer: oneshot::Sender<Answer>,
}

/// Only fixed codes of the Machine reach a person, never its own text.
fn reason(detail: Option<&str>) -> &'static str {
    match detail {
        Some("native_usage_authentication_required" | "portable_usage_authentication_required") => {
            "authentication_required"
        }
        Some("native_usage_throttled" | "portable_usage_throttled") => "throttled",
        Some("native_usage_location_unsupported") => "location_unsupported",
        Some("native_usage_profile_changed" | "native_usage_installation_changed") => {
            "sign_in_changed"
        }
        Some("native_usage_busy" | "portable_usage_busy" | "account_busy") => "busy",
        _ => "no_reading",
    }
}

/// The rows as the Machine orders and names them. A row that does not fit is
/// a reading nobody understood, not a row to leave out.
fn figures(payload: Option<&serde_json::Value>, at: u64) -> Option<Quota> {
    let payload = payload?;
    if payload["status"] != "available" {
        return None;
    }
    let mut limits = Vec::new();
    for (id, row) in payload["rate_limits"]["rateLimitsByLimitId"].as_object()? {
        let window = &row["primary"];
        let used = window["usedPercent"]
            .as_f64()
            .filter(|n| (0.0..=100.0).contains(n))?;
        let mut limit = serde_json::json!({
            "id": id,
            "name": row["limitName"],
            // Remaining is what the page shows, so remaining is rounded.
            "used": 100 - (100.0 - used).round() as u64,
        });
        for (field, value) in [
            ("reset", &window["resetsAt"]),
            ("minutes", &window["windowDurationMins"]),
        ] {
            if !value.is_null() {
                limit[field] = value.clone();
            }
        }
        limits.push(serde_json::from_value::<Limit>(limit).ok()?);
    }
    if limits.is_empty() {
        return None;
    }
    serde_json::from_value(serde_json::json!({"read_ms": at, "limits": limits})).ok()
}

impl Route {
    pub(super) fn journal_db(&self) -> &Journal {
        self.service.journal()
    }
    /// Whether anything holds the account. What cannot be read counts as held.
    fn held(&self) -> bool {
        self.authority
            .state(&self.scope)
            .map_or(true, |state| !state.holds.is_empty())
    }
    /// The last place before a login command leaves. The question for the
    /// limits goes on the line at once or never, and only while nothing holds
    /// the account: a hold cannot come between that look and the line.
    pub(in crate::host) fn send_login<L: machine_link::Ledger>(
        &self,
        link: &machine_link::Link<L>,
        conn: machine_link::Connection,
        command: Out,
    ) -> bool {
        match command {
            Out::CollectNativeUsage {
                request_id,
                profile,
            } => link
                .read_limits(conn, request_id, profile, |send| {
                    self.guard
                        .valid()
                        .then(|| self.authority.unheld(&self.scope, send).ok().flatten())
                        .flatten()
                })
                .is_ok(),
            Out::CollectPortableUsage {
                request_id,
                request,
            } => {
                let Some(login) = self.login() else {
                    return false;
                };
                let n = request.auth_generation;
                if login.usage_replica() != Some(n) || !google_ready(self) {
                    return false;
                }
                link.read_shared_limits(conn, request_id, request, |send| {
                    if !self.guard.valid() {
                        return None;
                    }
                    login
                        .while_current(n, || {
                            self.authority.unheld(&self.scope, send).ok().flatten()
                        })
                        .flatten()
                })
                .is_ok()
            }
            command => link.login(conn, command).is_ok(),
        }
    }
}

impl Login {
    /// Reserve once per account, after the native profile question or just
    /// before the single shared-account read. Never try another line after it.
    pub(in crate::host) fn read_limits(
        &self,
        reserved: u64,
        reserve: &dyn Fn(u64) -> Result<bool>,
        send: &SendFrame,
    ) -> Result<Option<oneshot::Receiver<Answer>>> {
        let mut limits = self.limits.lock().unwrap();
        if self.shared().is_some() {
            let generation = self.usage_replica().context("replica unavailable")?;
            let b = &self.binding;
            let id = nonce()?;
            let request = machine_wire::PortableUsageRequest {
                account_id: b.account_id.clone(),
                plugin_id: b.provider.clone(),
                plugin_version: b.provider_version.clone(),
                generation_digest: b.generation_digest.clone(),
                auth_generation: generation,
                payload: serde_json::json!({"operation":"collect","provider":"antigravity","activity":null,"token_refresh":false}),
            };
            if !reserve(reserved)? {
                return Ok(None);
            }
            let (answer, result) = oneshot::channel();
            if send(Out::CollectPortableUsage {
                request_id: id.clone(),
                request: Box::new(request),
            }) {
                *limits = Some(Reading {
                    id,
                    row: None,
                    replica: Some(generation),
                    reserved,
                    reader: true,
                    answer,
                });
            } else {
                let _ = answer.send(Err("no_reading"));
            }
            return Ok(Some(result));
        }
        ensure!(
            // A native profile left on the Machine cannot speak for a vault login.
            self.google() && self.shared().is_none() && self.live.lock().unwrap().installed,
            "unavailable"
        );
        ensure!(!self.records.uncertain()?, "sign-out unconfirmed");
        let row = self.records.read(None)?.context("not signed in")?;
        ensure!(
            row.state == "completed"
                && Some(row.generation) == self.current()
                && row.binding.machine == self.binding.machine
                && row.binding.provider == self.binding.provider
                && row.binding.account_id == self.binding.account_id,
            "sign-in changed"
        );
        let id = nonce()?;
        ensure!(
            send(Out::QueryNativeProfile {
                request_id: id.clone(),
                provider: row.binding.provider.clone(),
                account_id: row.binding.account_id.clone(),
                generation: row.generation,
                login_request_id: row.id.clone(),
            }),
            "Machine unavailable"
        );
        if !reserve(reserved)? {
            return Ok(None);
        }
        let (answer, result) = oneshot::channel();
        *limits = Some(Reading {
            id,
            row: Some(row),
            replica: None,
            reserved,
            reader: false,
            answer,
        });
        Ok(Some(result))
    }

    /// True when the event answered the reading of this account.
    /// The command for the reader goes out through `send`, whose sender looks
    /// at the holds once more, see [`Route::send_login`].
    pub(super) fn limits_event(&self, route: &Route, event: &Event, send: &SendFrame) -> bool {
        let mut slot = self.limits.lock().unwrap();
        let ours = |id: &String, reader| {
            slot.as_ref()
                .is_some_and(|r| r.reader == reader && &r.id == id)
        };
        match event {
            Event::NativeProfileObserved {
                request_id,
                profile,
            } if ours(request_id, false) => {
                let mut reading = slot.take().unwrap();
                // Nobody waits any more: Google is not asked for nobody.
                if reading.answer.is_closed() {
                    return true;
                }
                let next = profile
                    .as_deref()
                    .filter(|p| reading.row.as_ref().is_some_and(|row| self.proven(row, p)))
                    .ok_or("sign_in_changed")
                    .and_then(|p| if route.held() { Err("on_hold") } else { Ok(p) })
                    .and_then(|p| {
                        crate::join::quota::dispatch_limits(
                            route.journal_db(),
                            &route.scope,
                            reading.reserved,
                            now(),
                        )
                        .ok()
                        .filter(|kept| *kept)
                        .ok_or("no_reading")?;
                        let id = nonce().map_err(|_| "no_reading")?;
                        send(Out::CollectNativeUsage {
                            request_id: id.clone(),
                            profile: Box::new(p.clone()),
                        })
                        .then_some(id)
                        .ok_or(if route.held() {
                            "on_hold"
                        } else {
                            "no_reading"
                        })
                    });
                match next {
                    Ok(id) => {
                        reading.id = id;
                        reading.reader = true;
                        *slot = Some(reading);
                    }
                    Err(code) => {
                        let _ = reading.answer.send(Err(code));
                    }
                }
                true
            }
            Event::PluginHostResponse {
                request_id,
                accepted,
                payload,
                detail,
                ..
            } if ours(request_id, true) => {
                let reading = slot.take().unwrap();
                let _ = reading.answer.send(
                    if reading.replica.is_some() && self.usage_replica() != reading.replica {
                        Err("sign_in_changed")
                    } else if *accepted {
                        figures(payload.as_ref(), now()).ok_or("no_reading")
                    } else {
                        Err(reason(detail.as_deref()))
                    },
                );
                true
            }
            _ => false,
        }
    }

    // The receipt of the sign-in itself. A package update since then is for
    // the Machine to accept or refuse, as it is for the start of a worker.
    fn proven(&self, row: &Row, p: &machine_wire::NativeProfileReceipt) -> bool {
        let b = &row.binding;
        p.account_id == b.account_id
            && p.provider_id == b.provider
            && p.request_id == row.id
            && p.generation == row.generation
            && Some(p.generation) == self.current()
            && p.method == b.method
            && p.provider_version == b.provider_version
            && p.generation_digest == b.generation_digest
            && p.auth_contract_fingerprint == b.fingerprint
            && serde_json::to_vec(&p.identity).is_ok_and(|text| {
                self.records
                    .check_identity(&format!("{:x}", Sha256::digest(text)))
                    .is_ok()
            })
    }
}
