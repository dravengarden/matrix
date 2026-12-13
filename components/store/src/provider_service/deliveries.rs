//! Durable per-recipient delivery acknowledgements of one credential scope:
//! the newest generation of each Provider every Machine applied. Every
//! successful delivery records one; the Controller's reconciler resends a
//! generation to each connected Machine whose acknowledgement is missing and
//! recomputes the scope's distribution state from them, and the legacy card
//! retirement's startup gate reads them (`docs/legacy-card-retirement.md`).
use super::*;

const DELIVERIES: &str = "deliveries.json";

/// A credential recipient: an enrolled Machine and its enrollment identity
/// (re-enrolling a Machine id gives it a new one, so its acknowledgements
/// do not carry over).
pub type Recipient = (String, String);

/// Process-wide monotonic identity for in-memory delivery observations.
/// Kept out of `deliveries.json` so Controller rollback readers with
/// `#[serde(deny_unknown_fields)]` stay 100% compatible, while surviving
/// receipt deletion so forget -> reapply never reuses an earlier revision.
static NEXT_DELIVERY_REVISION: AtomicU64 = AtomicU64::new(1);

fn next_delivery_revision() -> u64 {
    NEXT_DELIVERY_REVISION.fetch_add(1, Ordering::Relaxed)
}

/// One Machine's durable acknowledgement: the generation it applied and the
/// enrollment that applied it. On-disk format is immutable for rollback safety.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub generation: u64,
    pub enrollment: String,
}

/// In-memory snapshot of one durable delivery acknowledgement paired with a
/// process-wide monotonic comparison revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedDelivery {
    pub delivery: Delivery,
    pub revision: u64,
}

type Acknowledgements = BTreeMap<String, BTreeMap<String, Delivery>>;
type ObservedAcknowledgements = BTreeMap<String, BTreeMap<String, ObservedDelivery>>;

pub(super) fn load_initial_cache(root: &Path) -> ObservedAcknowledgements {
    let stored: Acknowledgements = fs::read(root.join(DELIVERIES))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    stored
        .into_iter()
        .map(|(provider_id, machines)| {
            let observed = machines
                .into_iter()
                .map(|(machine_id, delivery)| {
                    (
                        machine_id,
                        ObservedDelivery {
                            delivery,
                            revision: next_delivery_revision(),
                        },
                    )
                })
                .collect();
            (provider_id, observed)
        })
        .collect()
}

impl ProviderAuthService {
    fn try_read_deliveries(&self) -> Result<Acknowledgements> {
        match fs::read(self.root.join(DELIVERIES)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn read_deliveries(&self) -> Acknowledgements {
        self.try_read_deliveries().unwrap_or_default()
    }

    fn write_deliveries(&self, deliveries: &Acknowledgements) -> Result<()> {
        atomic_write(
            &self.root.join(DELIVERIES),
            &serde_json::to_vec(deliveries)?,
            0o600,
        )
    }

    /// Each Machine's acknowledgement of `provider_id`.
    pub fn deliveries(&self, provider_id: &str) -> BTreeMap<String, Delivery> {
        let _serialized = self.providers.read();
        self.read_deliveries()
            .remove(provider_id)
            .unwrap_or_default()
    }

    /// Enumerate the durable recipients for a unit fence. Unlike the
    /// best-effort display view, a failed lookup must not certify absence.
    pub fn delivery_machines(&self, provider_id: &str) -> Result<Vec<String>> {
        let _serialized = self.providers.read();
        Ok(self
            .try_read_deliveries()?
            .remove(provider_id)
            .unwrap_or_default()
            .into_keys()
            .collect())
    }

    /// Non-blocking in-memory snapshot of every recorded delivery
    /// acknowledgement for `machine_id`, keyed by `provider_id`. Safe to call
    /// at WebSocket frame intake without touching disk or waiting on storage
    /// write locks.
    pub fn machine_deliveries_snapshot(
        &self,
        machine_id: &str,
    ) -> BTreeMap<String, ObservedDelivery> {
        self.deliveries_cache
            .read()
            .iter()
            .filter_map(|(provider_id, machines)| {
                machines
                    .get(machine_id)
                    .cloned()
                    .map(|observed| (provider_id.clone(), observed))
            })
            .collect()
    }

    /// `machine_id` (enrolled as `enrollment`) applied `generation` of
    /// `provider_id`. A same-enrollment acknowledgement is never lowered.
    pub fn record_delivery(
        &self,
        provider_id: &str,
        (machine_id, enrollment): (&str, &str),
        generation: u64,
    ) -> Result<()> {
        let _serialized = self.providers.write();
        let mut deliveries = self.read_deliveries();
        let entries = deliveries.entry(provider_id.to_owned()).or_default();
        if entries
            .get(machine_id)
            .is_some_and(|known| known.enrollment == enrollment && known.generation > generation)
        {
            return Ok(());
        }
        let delivery = Delivery {
            generation,
            enrollment: enrollment.to_owned(),
        };
        entries.insert(machine_id.to_owned(), delivery.clone());
        self.write_deliveries(&deliveries)?;
        self.deliveries_cache
            .write()
            .entry(provider_id.to_owned())
            .or_default()
            .insert(
                machine_id.to_owned(),
                ObservedDelivery {
                    delivery,
                    revision: next_delivery_revision(),
                },
            );
        Ok(())
    }

    /// Fresh evidence contradicts `machine_id`'s acknowledgement of
    /// `provider_id` (it reports the generation failed, or an older one):
    /// forget it, so the generation is delivered again.
    pub fn forget_delivery(&self, provider_id: &str, machine_id: &str) -> Result<()> {
        let _serialized = self.providers.write();
        let mut deliveries = self.read_deliveries();
        let Some(entries) = deliveries.get_mut(provider_id) else {
            return Ok(());
        };
        if entries.remove(machine_id).is_none() {
            return Ok(());
        }
        self.write_deliveries(&deliveries)?;
        if let Some(cached) = self.deliveries_cache.write().get_mut(provider_id) {
            cached.remove(machine_id);
        }
        Ok(())
    }

    /// Forget `machine_id`'s acknowledgement of `provider_id` only if the
    /// stored receipt still equals `expected` (exact generation, enrollment,
    /// and process-wide monotonic revision). Prevents a deferred inventory
    /// observation from erasing a newer receipt, even across forget + reapply.
    pub fn forget_delivery_if(
        &self,
        provider_id: &str,
        machine_id: &str,
        expected: &ObservedDelivery,
    ) -> Result<bool> {
        let _serialized = self.providers.write();
        let matches = self
            .deliveries_cache
            .read()
            .get(provider_id)
            .and_then(|machines| machines.get(machine_id))
            == Some(expected);
        if !matches {
            return Ok(false);
        }
        let mut deliveries = self.try_read_deliveries()?;
        let Some(entries) = deliveries.get_mut(provider_id) else {
            return Ok(false);
        };
        if entries.get(machine_id) != Some(&expected.delivery) {
            return Ok(false);
        }
        entries.remove(machine_id);
        self.write_deliveries(&deliveries)?;
        if let Some(cached) = self.deliveries_cache.write().get_mut(provider_id) {
            cached.remove(machine_id);
        }
        Ok(true)
    }

    /// The recipients that have not acknowledged the current generation of
    /// `provider_id` with their current enrollment.
    pub fn unacknowledged(&self, provider_id: &str, recipients: &[Recipient]) -> Vec<String> {
        let Some(generation) = self
            .replica_status(provider_id)
            .map(|status| status.auth_generation)
        else {
            return Vec::new();
        };
        let acknowledged = self.deliveries(provider_id);
        recipients
            .iter()
            .filter(|(machine, enrollment)| {
                acknowledged.get(machine).is_none_or(|known| {
                    &known.enrollment != enrollment || known.generation < generation
                })
            })
            .map(|(machine, _)| machine.clone())
            .collect()
    }

    /// Recompute the distribution state of `provider_id`'s current generation
    /// from the acknowledgements of `recipients` (the enrolled Machines);
    /// `failed` are recipients whose latest delivery failed. Written only on
    /// a change. Returns the status when it changed.
    pub fn reconcile_distribution(
        &self,
        provider_id: &str,
        recipients: &[Recipient],
        failed: &BTreeSet<String>,
    ) -> Result<Option<ProviderAuthenticationStatus>> {
        let Some(status) = self.replica_status(provider_id) else {
            return Ok(None);
        };
        let missing = self.unacknowledged(provider_id, recipients);
        let acknowledged = recipients.len() - missing.len();
        let state = if missing.is_empty() {
            ServiceDistributionState::Current
        } else if missing.iter().any(|machine| failed.contains(machine)) {
            if acknowledged == 0 {
                ServiceDistributionState::Failed
            } else {
                ServiceDistributionState::Partial
            }
        } else if acknowledged == 0 {
            ServiceDistributionState::Pending
        } else {
            ServiceDistributionState::Partial
        };
        if status.distribution_state == state {
            return Ok(None);
        }
        self.mark_distribution(provider_id, status.auth_generation, state)
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grok() -> ProviderPackage {
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../../plugins/grok/provider.json")).unwrap();
        cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
    }

    #[test]
    fn acknowledgements_drive_the_distribution_state() {
        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        let package = grok();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".into(),
            values: BTreeMap::from([(
                "auth_json".into(),
                base64::engine::general_purpose::STANDARD.encode(b"{}"),
            )]),
        };
        service.commit(&package, &bundle, None, Some(0)).unwrap();
        let wiped = service.logout("grok").unwrap();
        let recipients = [
            ("hawk".to_owned(), "k1".to_owned()),
            ("ovh".to_owned(), "k2".to_owned()),
        ];
        assert_eq!(service.unacknowledged("grok", &recipients), ["hawk", "ovh"]);
        // An older generation's acknowledgement is no acknowledgement.
        service.record_delivery("grok", ("hawk", "k1"), 1).unwrap();
        let failed = BTreeSet::from(["ovh".to_owned()]);
        assert_eq!(
            service
                .reconcile_distribution("grok", &recipients, &failed)
                .unwrap()
                .unwrap()
                .distribution_state,
            ServiceDistributionState::Failed
        );
        service
            .record_delivery("grok", ("hawk", "k1"), wiped.auth_generation)
            .unwrap();
        assert_eq!(
            service
                .reconcile_distribution("grok", &recipients, &failed)
                .unwrap()
                .unwrap()
                .distribution_state,
            ServiceDistributionState::Partial
        );
        service
            .record_delivery("grok", ("ovh", "k2"), wiped.auth_generation)
            .unwrap();
        // Never lowered.
        service.record_delivery("grok", ("ovh", "k2"), 1).unwrap();
        assert_eq!(
            service.deliveries("grok")["ovh"].generation,
            wiped.auth_generation
        );
        let current = service
            .reconcile_distribution("grok", &recipients, &BTreeSet::new())
            .unwrap()
            .unwrap();
        assert_eq!(
            current.distribution_state,
            ServiceDistributionState::Current
        );
        // Unchanged: nothing written.
        assert!(
            service
                .reconcile_distribution("grok", &recipients, &BTreeSet::new())
                .unwrap()
                .is_none()
        );
        // Durable across reopen.
        drop(service);
        let reopened = ProviderAuthService::open(root.path()).unwrap();
        assert!(reopened.unacknowledged("grok", &recipients).is_empty());
        // A re-enrolled Machine id starts unacknowledged.
        let reenrolled = [("ovh".to_owned(), "k3".to_owned())];
        assert_eq!(reopened.unacknowledged("grok", &reenrolled), ["ovh"]);
        // Contradicting evidence forgets an acknowledgement.
        reopened.forget_delivery("grok", "hawk").unwrap();
        assert_eq!(reopened.unacknowledged("grok", &recipients), ["hawk"]);
    }

    #[test]
    fn forget_delivery_if_preserves_newer_receipt_and_rollback_format() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyDelivery {
            generation: u64,
            enrollment: String,
        }

        let root = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(root.path()).unwrap();
        service
            .record_delivery("codex", ("ovh", "enr-1"), 1)
            .unwrap();
        // On-disk format must remain strictly two fields for rollback readers.
        let disk_bytes = fs::read(service.root.join(DELIVERIES)).unwrap();
        let parsed: BTreeMap<String, BTreeMap<String, LegacyDelivery>> =
            serde_json::from_slice(&disk_bytes).expect("rollback reader decodes deliveries.json");
        assert_eq!(parsed["codex"]["ovh"].generation, 1);
        assert_eq!(parsed["codex"]["ovh"].enrollment, "enr-1");

        // Two deferred observations capture the same initial receipt.
        let obs_a = service.machine_deliveries_snapshot("ovh")["codex"].clone();
        let obs_b = service.machine_deliveries_snapshot("ovh")["codex"].clone();
        assert_eq!(obs_a, obs_b);
        // First observation deletes it; Machine reapplies the same generation;
        // second stale observation must NOT delete the fresh receipt.
        assert!(service.forget_delivery_if("codex", "ovh", &obs_a).unwrap());
        assert!(!service.deliveries("codex").contains_key("ovh"));
        service
            .record_delivery("codex", ("ovh", "enr-1"), 1)
            .unwrap();
        assert!(
            !service.forget_delivery_if("codex", "ovh", &obs_b).unwrap(),
            "stale observation must not erase a receipt recreated after forget"
        );
        let after_reapply = service.machine_deliveries_snapshot("ovh")["codex"].clone();
        assert!(after_reapply.revision > obs_a.revision);

        // Re-applying the SAME generation without forget also advances revision.
        service
            .record_delivery("codex", ("ovh", "enr-1"), 1)
            .unwrap();
        assert!(
            !service
                .forget_delivery_if("codex", "ovh", &after_reapply)
                .unwrap(),
            "stale observation must not erase a same-generation re-apply"
        );
        let second = service.machine_deliveries_snapshot("ovh")["codex"].clone();
        assert!(second.revision > after_reapply.revision);

        // A newer generation stays protected against earlier snapshots.
        service
            .record_delivery("codex", ("ovh", "enr-1"), 2)
            .unwrap();
        assert!(
            !service.forget_delivery_if("codex", "ovh", &second).unwrap(),
            "stale expected delivery must not erase newer generation receipt"
        );
        let current = service.machine_deliveries_snapshot("ovh")["codex"].clone();
        assert_eq!(current.delivery.generation, 2);
        assert!(
            service
                .forget_delivery_if("codex", "ovh", &current)
                .unwrap(),
            "exact matching observed delivery must be forgotten"
        );
        assert!(!service.deliveries("codex").contains_key("ovh"));
        assert!(
            !service
                .machine_deliveries_snapshot("ovh")
                .contains_key("codex")
        );
    }

    #[test]
    fn forget_delivery_if_propagates_corrupt_receipt_file_error() {
        let dir = tempfile::tempdir().unwrap();
        let service = ProviderAuthService::open(dir.path()).unwrap();
        service
            .record_delivery("codex", ("ovh", "enr-1"), 3)
            .unwrap();
        let observed = service.machine_deliveries_snapshot("ovh")["codex"].clone();
        std::fs::write(service.root.join(DELIVERIES), b"{not valid json").unwrap();
        assert!(
            service
                .forget_delivery_if("codex", "ovh", &observed)
                .is_err(),
            "corrupt deliveries.json must return Err so callers queue retry"
        );
    }
}
