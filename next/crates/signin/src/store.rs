//! One small file per credential, holding a digest only. A file exists or it
//! does not, so a revocation is durable and holds for every process at once.
use crate::{Error, Refusal};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt::{self, Write as _},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Write as _},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use subtle::ConstantTimeEq;

/// Shown once to its holder and kept nowhere.
pub struct Secret(String);

impl Secret {
    pub(crate) fn random() -> io::Result<Self> {
        random().map(Self)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// 256 bits from the operating system as URL-safe text.
pub(crate) fn random() -> io::Result<String> {
    let mut bytes = [0; 32];
    ids::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Plain SHA-256 is enough: every token has 256 random bits.
pub(crate) fn digest(token: &str) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(token.as_bytes()) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Credentials of agents and the CLI, one per name. A name is a session, or a
/// host for its CLI; the host program keeps the two apart.
#[derive(Debug)]
pub struct Credentials(Dir);

impl Credentials {
    /// Also for an administration command beside the running service.
    pub fn open(state_dir: &Path) -> Result<Self, Error> {
        Dir::open(state_dir, "agents").map(Self)
    }

    /// Gives `session` a new credential. An earlier one stops working. Blocks
    /// until it is on disk.
    pub fn issue(&self, session: &str) -> Result<Secret, Error> {
        if !name(session) {
            return Err(Error::new(
                "session",
                "1..128 ASCII letters, digits or _ . : - starting with a letter or digit",
            ));
        }
        random()
            .map(|random| Secret(format!("{session}.{random}")))
            .and_then(|secret| {
                self.0.write(session, &digest(secret.expose()))?;
                Ok(secret)
            })
            .map_err(|e| Error::new("credential", e))
    }

    /// Whether there was one. After an error, call it again: only `Ok` says
    /// that the revocation survives a crash.
    pub fn revoke(&self, session: &str) -> Result<bool, Error> {
        if !name(session) {
            return Ok(false);
        }
        self.0
            .remove(session)
            .map_err(|e| Error::new("credential", e))
    }

    pub fn check(&self, token: &str) -> Result<String, Refusal> {
        let session = token
            .rsplit_once('.')
            .map(|(session, _)| session)
            .filter(|s| name(s))
            .ok_or(Refusal::BadCredential)?;
        let stored = self.0.read(session)?;
        if bool::from(stored.as_bytes().ct_eq(digest(token).as_bytes())) {
            Ok(session.to_owned())
        } else {
            Err(Refusal::BadCredential)
        }
    }
}

/// The contract's identifier rule. It also makes a safe file name.
fn name(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Person {
    pub issuer: String,
    pub subject: String,
    pub expires: u64,
}

/// Browser sessions, each named by the digest of its cookie.
pub(crate) struct Persons(Dir);

// Preserve primary session names. A second origin has its own namespace,
// even when the browser shares cookies between ports on the same host.
pub(crate) fn browser_key(scope: &str, token: &str) -> String {
    if scope.is_empty() {
        digest(token)
    } else {
        format!("{}-{}", digest(scope), digest(token))
    }
}

impl Persons {
    pub fn open(state_dir: &Path) -> Result<Self, Error> {
        Dir::open(state_dir, "persons").map(Self)
    }

    pub fn create(&self, scope: &str, person: &Person) -> io::Result<Secret> {
        let secret = Secret::random()?;
        self.0.write(
            &browser_key(scope, secret.expose()),
            &serde_json::to_string(person)?,
        )?;
        Ok(secret)
    }

    pub fn read_person(&self, key: &str) -> Result<Person, Refusal> {
        let text = self.0.read(key)?;
        serde_json::from_str(&text).map_err(|_| Refusal::Unavailable("session record"))
    }

    pub fn remove(&self, scope: &str, token: &str) -> io::Result<bool> {
        self.0.remove(&browser_key(scope, token))
    }

    /// Removes what has expired, so the directory stays small.
    pub fn sweep(&self, now: u64) -> io::Result<()> {
        for entry in fs::read_dir(&self.0.0)? {
            let path = entry?.path();
            let expired = fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<Person>(&text).ok())
                .is_some_and(|person| person.expires <= now);
            if expired {
                match fs::remove_file(path) {
                    // Another sign-in cleared it away first.
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    done => done?,
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Dir(PathBuf);

impl Dir {
    fn open(state_dir: &Path, name: &str) -> Result<Self, Error> {
        let path = state_dir.join(name);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)
            .map_err(|e| Error::new("state_dir", e))?;
        for dir in [state_dir, &path] {
            let mode = fs::metadata(dir)
                .map_err(|e| Error::new("state_dir", e))?
                .mode();
            if mode & 0o022 != 0 {
                return Err(Error::new("state_dir", "writable by its owner only"));
            }
        }
        Ok(Self(path))
    }

    fn read(&self, name: &str) -> Result<String, Refusal> {
        fs::read_to_string(self.0.join(name)).map_err(|e| match e.kind() {
            ErrorKind::NotFound => Refusal::BadCredential,
            _ => Refusal::Unavailable("credential store"),
        })
    }

    /// Whole or not at all, also after a crash.
    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        // A leading dot is never a credential's name.
        let temporary = self.0.join(format!(".{}", random()?));
        let written = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, self.0.join(name))
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written?;
        self.sync()
    }

    fn remove(&self, name: &str) -> io::Result<bool> {
        let existed = match fs::remove_file(self.0.join(name)) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        // Also when it was gone: an earlier removal may not be on disk yet.
        self.sync()?;
        Ok(existed)
    }

    fn sync(&self) -> io::Result<()> {
        File::open(&self.0)?.sync_all()
    }
}

pub(crate) struct Revocations {
    pub removed: u64,
    pub unresolved: u64,
}

impl Persons {
    pub fn exclusive(&self) -> io::Result<File> {
        let dir = File::open(&self.0.0)?;
        dir.lock()?;
        Ok(dir)
    }

    // The directory lock serializes changes to this owner-specific cutoff
    // with session creation. A hidden file is never a cookie grant.
    fn cutoff_name(issuer: &str, subject: &str) -> String {
        format!(".ended-{}-{}", digest(issuer), digest(subject))
    }

    pub fn cutoff(&self, issuer: &str, subject: &str) -> io::Result<Option<u64>> {
        match fs::read_to_string(self.0.0.join(Self::cutoff_name(issuer, subject))) {
            Ok(text) => text.parse().map(Some).map_err(io::Error::other),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    // Under the exclusive lock, fence old approvals durably before
    // removing grants. Leave unreadable entries alone: ownership is unknown.
    pub fn remove_others(
        &self,
        keep: &str,
        issuer: &str,
        subject: &str,
        now: u64,
    ) -> io::Result<Revocations> {
        let other = if let Some(origin) = issuer.strip_suffix("/oauth2/v4") {
            format!("{origin}/oidc/v1")
        } else if let Some(origin) = issuer.strip_suffix("/oidc/v1") {
            format!("{origin}/oauth2/v4")
        } else {
            return Err(io::Error::other("unknown Cardea issuer"));
        };
        let issuers = [issuer, other.as_str()];
        // Either protocol may have a callback in flight. Persist both fences
        // before touching any session, including those of the active issuer.
        for name in issuers {
            let through = now.max(self.cutoff(name, subject)?.unwrap_or_default());
            self.0
                .write(&Self::cutoff_name(name, subject), &through.to_string())?;
        }
        let (mut removed, mut unresolved) = (0, 0);
        for entry in fs::read_dir(&self.0.0)? {
            let result = entry.and_then(|entry| {
                let name = entry.file_name();
                if name == keep || name.as_encoded_bytes().starts_with(b".") {
                    return Ok(false);
                }
                if !entry.file_type()?.is_file() {
                    return Err(io::Error::other("not a session file"));
                }
                let person: Person = serde_json::from_str(&fs::read_to_string(entry.path())?)?;
                if !issuers.contains(&person.issuer.as_str()) || person.subject != subject {
                    return Ok(false);
                }
                fs::remove_file(entry.path())?;
                Ok(true)
            });
            match result {
                Ok(done) => removed += u64::from(done),
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(_) => unresolved += 1,
            }
        }
        self.0.sync()?;
        Ok(Revocations {
            removed,
            unresolved,
        })
    }
}

impl Persons {
    pub fn shared(&self) -> io::Result<File> {
        let dir = File::open(&self.0.0)?;
        dir.try_lock_shared()?;
        Ok(dir)
    }
}

impl Persons {
    /// Read only committed cookie grants for the currently configured origins.
    /// Neither a filename nor its underlying credential leaves the store.
    pub fn inventory(
        &self,
        current: &str,
        origins: &[String],
        config: &crate::Config,
        now: u64,
    ) -> io::Result<crate::generated::BrowserInventory> {
        use crate::generated::{BrowserGrant, BrowserInventory};
        let prefixes: Vec<_> = origins.iter().map(|s| digest(s)).collect();
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.0.0)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(key) = name.to_str() else { continue };
            let suffix = match key.split_once('-') {
                Some((prefix, tail)) if prefixes.iter().any(|p| p == prefix) => tail,
                Some(_) => continue,
                None => key,
            };
            if suffix.len() != 64 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            if !entry.file_type()?.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let text = match fs::read_to_string(entry.path()) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                result => result?,
            };
            let person: Person = serde_json::from_str(&text)?;
            if person.issuer != config.issuer
                || person.subject != config.owner
                || person.expires <= now
                || person.expires > now.saturating_add(config.session_seconds)
            {
                continue;
            }
            if sessions.len() == 4096 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            sessions.push(BrowserGrant {
                current: key == current,
                expires_ms: person
                    .expires
                    .checked_mul(1000)
                    .ok_or(io::ErrorKind::InvalidData)?,
            });
        }
        if !sessions.iter().any(|s| s.current) {
            return Err(io::ErrorKind::NotFound.into());
        }
        sessions.sort_by_key(|s| (!s.current, s.expires_ms));
        Ok(BrowserInventory { sessions })
    }
}

/// Browser sessions of a service that decides, on a host that only reads. The
/// names are digests of cookies, so neither side ever holds a cookie.
impl Persons {
    pub(crate) fn grants(&self) -> io::Result<Vec<(String, String)>> {
        let mut all = Vec::new();
        for entry in fs::read_dir(&self.0.0)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !grant(&name) {
                continue;
            }
            match fs::read_to_string(entry.path()) {
                // It ended meanwhile.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                text => all.push((name, text?)),
            }
        }
        Ok(all)
    }

    pub(crate) fn copy(&self, name: &str, text: Option<&str>) -> io::Result<()> {
        if !grant(name) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let _lock = self.exclusive()?;
        let left = Self::left_name(name);
        match text {
            // It ended here, and the service that decides does not know it yet.
            Some(_) if self.0.0.join(&left).try_exists()? => Ok(()),
            Some(text) => self.0.write(name, text),
            None => {
                self.0.remove(name)?;
                self.0.remove(&left).map(drop)
            }
        }
    }

    /// A hidden file is never a grant.
    fn left_name(name: &str) -> String {
        format!(".left-{name}")
    }

    /// Ends one session of the copy in one step, and keeps that it must still be
    /// told. False if it is not here. The name has the digest of its 256 random
    /// bits, so it can never mean another session.
    pub(crate) fn leave(&self, name: &str) -> io::Result<bool> {
        let _lock = self.exclusive()?;
        let left = self.0.0.join(Self::left_name(name));
        match fs::rename(self.0.0.join(name), &left) {
            Err(e) if e.kind() == ErrorKind::NotFound => return left.try_exists(),
            done => done?,
        }
        self.0.sync()?;
        Ok(true)
    }

    pub(crate) fn has_left(&self, name: &str) -> bool {
        self.0.0.join(Self::left_name(name)).exists()
    }

    /// What must still be told. One that is over by its time needs no word.
    pub(crate) fn left(&self, now: u64) -> io::Result<Vec<String>> {
        let mut all = Vec::new();
        for entry in fs::read_dir(&self.0.0)? {
            let entry = entry?;
            let file = entry.file_name();
            let Some(name) = file.to_str().and_then(|f| f.strip_prefix(".left-")) else {
                continue;
            };
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            match serde_json::from_str::<Person>(&text) {
                Ok(person) if person.expires <= now => drop(fs::remove_file(entry.path())),
                _ => all.push(name.to_owned()),
            }
        }
        Ok(all)
    }

    /// At the service that decides. Once or several times is the same.
    pub(crate) fn end(&self, names: &[String]) -> io::Result<()> {
        for name in names.iter().filter(|name| grant(name)) {
            self.0.remove(name)?;
        }
        Ok(())
    }
}

fn grant(name: &str) -> bool {
    !name.is_empty() && (name.bytes()).all(|b| b.is_ascii_hexdigit() || b == b'-')
}
