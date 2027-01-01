//! An open reservation travels with the encrypted generation. Older readers
//! reject the extra field. Successful settlement atomically removes it.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Preparing,
    Claimed,
    Uncertain,
    Releasing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Renewal {
    pub operation: String,
    pub machine: String,
    pub generation: u64,
    pub phase: Phase,
    pub since_ms: u64,
}

fn access(bundle: &Bundle) -> Option<(u64, Zeroizing<String>, Zeroizing<String>)> {
    let raw = Zeroizing::new(STANDARD.decode(bundle.values.get("auth_json")?).ok()?);
    let data: serde_json::Value = serde_json::from_slice(&raw).ok()?;
    let tokens = &data["tokens"];
    let token = tokens["access_token"].as_str()?;
    let refresh = tokens["refresh_token"].as_str()?;
    if refresh.is_empty() {
        return None;
    }
    let claims: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?).ok()?;
    Some((
        claims["exp"].as_u64()?.checked_mul(1000)?,
        Zeroizing::new(token.into()),
        Zeroizing::new(refresh.into()),
    ))
}

impl Account {
    pub(super) fn check_recovery(&self, row: &Stored, bundle: &Bundle) -> Result<()> {
        let Some(op) = &row.renewal else {
            return Ok(());
        };
        ensure!(
            matches!(op.phase, Phase::Uncertain | Phase::Claimed),
            "renewal pending"
        );
        let old = access(&bundle::decode(&self.decrypt(row)?)?).context("missing original")?;
        let new = access(bundle).context("missing new sign-in")?;
        ensure!(old.2 != new.2 && new.0 > now(), "need a fresh sign-in");
        Ok(())
    }
    pub fn expiry_ms(&self) -> Option<u64> {
        let providers = self.providers.read().unwrap();
        let row = providers.get("codex")?;
        if row.state != State::Ready {
            return None;
        }
        Some(access(&bundle::decode(&self.decrypt(row).ok()?).ok()?)?.0)
    }
    pub fn renewal(&self) -> Option<Renewal> {
        self.providers.read().unwrap().get("codex")?.renewal.clone()
    }
    pub fn reserve_idle(&self, machine: &str, generation: u64) -> Result<Renewal> {
        let mut providers = self.providers.write().unwrap();
        let mut row = providers.get("codex").context("no account")?.clone();
        ensure!(
            row.state == State::Ready && row.generation == generation && row.renewal.is_none(),
            "generation unavailable"
        );
        let op = Renewal {
            operation: format!(
                "{:016x}{:016x}",
                getrandom::u64().map_err(|_| anyhow!("randomness unavailable"))?,
                getrandom::u64().map_err(|_| anyhow!("randomness unavailable"))?
            ),
            machine: machine.into(),
            generation,
            phase: Phase::Preparing,
            since_ms: now(),
        };
        self.change(&mut providers, &mut row, Some(op.clone()))?;
        Ok(op)
    }
    /// Publish the same bytes under a newer delivery number. Even an
    /// offline Machine then drops its preparation fence on ordinary Apply.
    /// Advance made so both deliveries are owed. Preserve the sign-in identity.
    fn withdraw(&self, op: &Renewal) -> Result<()> {
        let mut providers = self.providers.write().unwrap();
        let mut row = providers.get("codex").context("no account")?.clone();
        ensure!(row.renewal.as_ref() == Some(op), "stale withdrawal");
        let plain = self.decrypt(&row)?;
        row.used = next(row.used)?;
        row.generation = row.used;
        row.made = row.used;
        row.renewal = None;
        self.encrypt(&mut row, &plain)?;
        self.replace(&mut providers, row)?;
        Ok(())
    }

    pub fn abort_preparation(&self, op: &Renewal) -> Result<()> {
        ensure!(
            matches!(op.phase, Phase::Preparing | Phase::Releasing),
            "launch possible"
        );
        self.withdraw(op)
    }

    /// Only after the chosen Machine atomically revoked an unspent launch.
    pub fn confirmed_unused(&self, op: &Renewal) -> Result<()> {
        ensure!(
            matches!(op.phase, Phase::Claimed | Phase::Uncertain),
            "not a launch"
        );
        self.withdraw(op)
    }
    pub fn transition(&self, expected: &Renewal, phase: Option<Phase>) -> Result<()> {
        use Phase::*;
        ensure!(
            matches!(
                (expected.phase, phase),
                (Preparing, Some(Claimed)) | (Claimed, Some(Uncertain))
            ),
            "invalid renewal transition"
        );
        let mut providers = self.providers.write().unwrap();
        let mut row = providers.get("codex").context("no account")?.clone();
        ensure!(row.renewal.as_ref() == Some(expected), "stale renewal");
        self.change(
            &mut providers,
            &mut row,
            phase.map(|phase| Renewal {
                phase,
                since_ms: now(),
                ..expected.clone()
            }),
        )
    }
    fn change(
        &self,
        providers: &mut BTreeMap<String, Stored>,
        row: &mut Stored,
        op: Option<Renewal>,
    ) -> Result<()> {
        let plain = self.decrypt(row)?;
        row.renewal = op;
        self.encrypt(row, &plain)?;
        self.replace(providers, row.clone())?;
        Ok(())
    }
    pub fn settle_idle(
        &self,
        contract: &Contract,
        bundle: &Bundle,
        op: &Renewal,
    ) -> Result<Status> {
        contract.check(bundle)?;
        let mut providers = self.providers.write().unwrap();
        let row = providers.get(&contract.provider).context("no account")?;
        ensure!(
            row.fits(contract)
                && row.renewal.as_ref() == Some(op)
                && matches!(op.phase, Phase::Claimed | Phase::Uncertain)
                && row.generation == op.generation,
            "no matching claim"
        );
        let old = access(&bundle::decode(&self.decrypt(row)?)?).context("missing original")?;
        let new = access(bundle).context("missing renewal")?;
        ensure!(
            new.0 > old.0 && new.0 > now() + 3 * 86_400_000 && new.1 != old.1 && new.2 != old.2,
            "rotation not proven"
        );
        let sign_in = row.sign_in;
        self.store(&mut providers, contract, bundle, 0, Some(sign_in))
    }
}
