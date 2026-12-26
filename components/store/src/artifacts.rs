//! Content-addressed storage for large image payloads in durable events.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
pub use sqlite_observe::ArtifactCaller;
use sqlite_observe::{ArtifactPhase, ArtifactTimings};

mod timing;

static ARTIFACT_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Orders a new reference against collection (docs/widgets.md §6.3): a pin
/// refreshes the artifact's age under this lock, and the collector re-reads
/// the age under it immediately before unlinking. A sweep that inspected an
/// old modification time therefore sees the refreshed one and keeps the file.
static PIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Serializes publishing an object (create, rename, directory fsync, and the
/// unlink when that fsync fails) with reusing, pinning or withdrawing one, so
/// nothing can adopt an object another writer is about to withdraw: an
/// object is visible to a pin or a reuse only once its installation is
/// durable. Taken after [`PIN_LOCK`] when both are held.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Registration and the collector's final check are ordered by PIN_LOCK.
// Release only needs this short accounting lock, never a filesystem lock.
// Conservatively protect identical content in any store in this process.
static EVENT_PINS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, usize>>> =
    std::sync::LazyLock::new(std::sync::Mutex::default);

/// Keeps artifacts from the collector until the row that names them is stored.
#[derive(Default)]
pub struct EventPins(HashSet<String>);

impl EventPins {
    /// Call with [`PIN_LOCK`] held.
    fn new(names: HashSet<String>) -> Self {
        let mut pins = EVENT_PINS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for name in &names {
            *pins.entry(name.clone()).or_default() += 1;
        }
        Self(names)
    }
}

/// The images whose rows are not stored yet.
pub(crate) fn pinned() -> HashSet<String> {
    let pins = EVENT_PINS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    pins.keys().cloned().collect()
}

impl Drop for EventPins {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let mut pins = EVENT_PINS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for name in &self.0 {
            if let Some(count) = pins.get_mut(name) {
                *count -= 1;
                if *count == 0 {
                    pins.remove(name);
                }
            }
        }
    }
}

// The worker-side half (prompt-echo image references) lives in `echo.rs`, the
// only part of this module hashed into the worker generation.
mod echo;
use echo::INLINE_IMAGE_LIMIT_BYTES;
pub use echo::{ECHO_ARTIFACT_FIELD, large_image_digest, reference_echoed_image};

#[derive(Clone)]
pub struct ArtifactStore {
    pub(crate) root: PathBuf,
    timings: Option<Arc<ArtifactTimings>>,
}

impl ArtifactStore {
    pub fn new(root: PathBuf) -> Result<Self> {
        create_durable_dir(&root)
            .with_context(|| format!("creating artifact directory {}", root.display()))?;
        Ok(Self::unopened(root))
    }

    /// A store over `root` that never creates it, for a read-only `Store`
    /// that only inspects rows and never writes an artifact.
    pub(crate) fn unopened(root: PathBuf) -> Self {
        Self {
            root,
            timings: None,
        }
    }

    pub(crate) fn with_timings(mut self, timings: Option<Arc<ArtifactTimings>>) -> Self {
        self.timings = timings;
        self
    }

    fn pin_guard(&self, caller: ArtifactCaller) -> timing::TimedLock<'_> {
        timing::lock(
            &PIN_LOCK,
            self.timings.as_deref(),
            ArtifactPhase::PinWait,
            caller,
        )
    }

    fn write_guard(&self, caller: ArtifactCaller) -> timing::TimedLock<'_> {
        timing::lock(
            &WRITE_LOCK,
            self.timings.as_deref(),
            ArtifactPhase::WriteWait,
            caller,
        )
    }

    fn sync_install_directory(&self, caller: ArtifactCaller) -> Result<()> {
        sync_directory_io(&self.root, self.timings.as_deref(), caller)
            .with_context(|| format!("syncing artifact directory {}", self.root.display()))
    }

    /// Cheap preflight for moving image work off the event pump. Include
    /// echoed references, nested source blocks and generated image results.
    pub fn contains_image(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => {
                map.get("type").is_some_and(|kind| kind == "image")
                    || map.values().any(Self::contains_image)
            }
            serde_json::Value::Array(items) => items.iter().any(Self::contains_image),
            _ => false,
        }
    }

    /// Keep both reused and newly installed objects alive until the caller
    /// finishes its transaction. On cancellation, rollback or partial failure
    /// leave durable objects to the ordinary reachability sweep. Unlinking
    /// directly could destroy an object already adopted by another writer.
    pub(crate) fn prepare_event_images(
        &self,
        values: &mut [serde_json::Value],
    ) -> Result<EventPins> {
        let _pin = self.pin_guard(ArtifactCaller::EventBatch);
        let mut names = HashSet::new();
        for value in values {
            self.externalize_images_for(value, ArtifactCaller::EventBatch)?;
            collect_references(value, &mut names);
        }
        Ok(EventPins::new(names))
    }

    /// Give `value`, a part of one event, its final images, and keep all images
    /// that it names until the pins are dropped. The result depends on the
    /// content alone, because a URL is the digest of the image.
    ///
    /// An image that cannot be stored is an error, and `value` is then
    /// unusable. Blocking.
    pub fn prepare_images(&self, value: &mut serde_json::Value) -> Result<EventPins> {
        let caller = ArtifactCaller::HubEvent;
        let _pin = self.pin_guard(caller);
        let force = crate::managed_calls::media::generated_update(value);
        self.externalize(value, force, Failure::Reported, caller)?;
        let mut names = HashSet::new();
        collect_references(value, &mut names);
        // An event can name an image that is older than itself. Until its row
        // is stored the pin keeps it; afterwards a sweep that read the rows too
        // early sees that it is new.
        for path in names.iter().filter_map(|name| self.path(name)) {
            refresh_age(&path)?;
        }
        Ok(EventPins::new(names))
    }

    /// Replace embedded ACP image data with a stable HTTP reference. Live ACP
    /// traffic remains inline; this runs only on the copy written to history.
    pub fn externalize_images(&self, value: &mut serde_json::Value) -> Result<()> {
        self.externalize_images_for(value, ArtifactCaller::Other)
    }

    pub fn externalize_images_for(
        &self,
        value: &mut serde_json::Value,
        caller: ArtifactCaller,
    ) -> Result<()> {
        self.externalize(
            value,
            crate::managed_calls::media::generated_update(value),
            Failure::Noted,
            caller,
        )
    }

    /// Store a prompt's large inline images before it is dispatched to a
    /// worker, so the worker may echo them by digest instead of returning the
    /// bytes over the Machine link. Returns whether any image was stored.
    pub fn store_prompt_images(&self, content: &[serde_json::Value]) -> Result<bool> {
        let mut stored = false;
        for block in content {
            if block.get("type").and_then(serde_json::Value::as_str) != Some("image") {
                continue;
            }
            let Some(data) = block.get("data").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let mime = block
                .get("mimeType")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("image/png");
            stored |= self.put(data, mime, ArtifactCaller::Prompt)?.is_some();
        }
        Ok(stored)
    }

    /// The URL [`Self::put_bytes`] stores `bytes` under, computed without
    /// storing anything: a widget write resolves its images to these URLs,
    /// validates the whole document and installs the bytes only inside its
    /// transaction once every predicate passed.
    #[must_use]
    pub fn url_for(bytes: &[u8], mime: &str) -> String {
        format!(
            "/api/artifacts/{:x}.{}",
            Sha256::digest(bytes),
            extension_for_mime(mime)
        )
    }

    /// Explicit binary deliveries also persist small images. Callers validate
    /// the format and limits before publishing a managed artifact.
    pub fn put_bytes(&self, bytes: &[u8], mime: &str) -> Result<String> {
        self.put_bytes_for(bytes, mime, ArtifactCaller::Delivery)
    }

    fn put_bytes_for(&self, bytes: &[u8], mime: &str, caller: ArtifactCaller) -> Result<String> {
        let hash = format!("{:x}", Sha256::digest(bytes));
        let extension = extension_for_mime(mime);
        let name = format!("{hash}.{extension}");
        self.write_object(&name, bytes, caller)?;
        Ok(format!("/api/artifacts/{name}"))
    }

    /// Store content-addressed bytes under `name`, or refresh the age of the
    /// object already there. Returns whether this call created the object.
    /// Either way the object's directory entry is durable (the directory is
    /// fsynced) before this returns, so a row committed afterwards never names
    /// an object a crash could lose. A failure removes what this call staged
    /// and, when the directory fsync after the rename fails, the object it
    /// published, so a failed call leaves nothing a later reuse could adopt.
    pub(crate) fn write_object(
        &self,
        name: &str,
        bytes: &[u8],
        caller: ArtifactCaller,
    ) -> Result<bool> {
        let _guard = self.write_guard(caller);
        self.write_object_locked(name, bytes, caller)
    }

    /// [`Self::write_object`] for a caller holding [`WRITE_LOCK`].
    fn write_object_locked(
        &self,
        name: &str,
        bytes: &[u8],
        caller: ArtifactCaller,
    ) -> Result<bool> {
        let path = self.root.join(name);
        if path.exists() {
            // Refresh the age of a content-addressed object when a new event
            // reuses it. The event row is committed after this method returns;
            // the GC grace period therefore also protects that in-flight
            // reference from a concurrent sweep. The entry may be one a
            // crashed process renamed but never made durable.
            refresh_age(&path)?;
            self.sync_install_directory(caller)?;
            return Ok(false);
        }
        let temp = self.stage(name, bytes, caller)?;
        let created = match std::fs::rename(&temp, &path) {
            Ok(()) => true,
            Err(error) if path.exists() => {
                let _ = std::fs::remove_file(&temp);
                tracing::debug!(%error, artifact = %name, "artifact won concurrent write");
                false
            }
            Err(error) => {
                let _ = std::fs::remove_file(&temp);
                return Err(error).context("publishing artifact");
            }
        };
        if let Err(error) = self.sync_install_directory(caller) {
            if created {
                let _ = std::fs::remove_file(&path);
            }
            return Err(error);
        }
        Ok(created)
    }

    /// Write `bytes` to a fresh staged file for `name` and fsync it; nothing
    /// is published. A failure removes the staged file.
    fn stage(&self, name: &str, bytes: &[u8], caller: ArtifactCaller) -> Result<PathBuf> {
        let temp = self.root.join(format!(
            ".{name}.{}.{}.tmp",
            std::process::id(),
            ARTIFACT_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let staged = (|| -> Result<()> {
            let mut file = std::fs::File::create_new(&temp)
                .with_context(|| format!("creating artifact {}", temp.display()))?;
            file.write_all(bytes).context("writing artifact")?;
            #[cfg(test)]
            if FAIL_STAGE.with(std::cell::Cell::get) {
                anyhow::bail!("injected staging failure");
            }
            #[cfg(test)]
            if FAIL_STAGE_AFTER.with(|left| match left.get() {
                Some(0) => true,
                Some(n) => {
                    left.set(Some(n - 1));
                    false
                }
                None => false,
            }) {
                anyhow::bail!("injected staging failure");
            }
            timing::sync(
                &file,
                self.timings.as_deref(),
                ArtifactPhase::FileSync,
                caller,
            )
            .context("syncing artifact")
        })();
        if let Err(error) = staged {
            let _ = std::fs::remove_file(&temp);
            return Err(error);
        }
        Ok(temp)
    }

    /// Keep an existing artifact for a reference about to be committed.
    /// Returns false when no such artifact exists. The pin waits for any
    /// installation in progress ([`WRITE_LOCK`]) and makes the object's
    /// directory entry durable before it answers, so it never adopts an
    /// object whose writer could still withdraw it, nor one a crashed
    /// process renamed without an fsync.
    pub fn pin(&self, name: &str) -> Result<bool> {
        let Some(path) = self.path(name) else {
            return Ok(false);
        };
        let caller = ArtifactCaller::Pin;
        let _pin = self.pin_guard(caller);
        let _write = self.write_guard(caller);
        if !path.is_file() {
            return Ok(false);
        }
        refresh_age(&path)?;
        self.sync_install_directory(caller)?;
        Ok(true)
    }

    /// `put_bytes` ordered against collection like [`Self::pin`].
    pub fn put_pinned(&self, bytes: &[u8], mime: &str) -> Result<String> {
        let caller = ArtifactCaller::Widget;
        let _guard = self.pin_guard(caller);
        self.put_bytes_for(bytes, mime, caller)
    }

    /// Store every `(bytes, mime)` of a batch, pinned against collection,
    /// or none. Every new object is staged (written and fsynced under a
    /// temporary name) before any is published, so a staging failure
    /// publishes nothing. The staged objects are then renamed into place and
    /// the directory synced once; when that fails, the objects this call
    /// published are unlinked and the directory synced again. A rollback that
    /// cannot be confirmed (an unlink or that sync fails, or the process
    /// dies) can leave only objects nothing references, since the write that
    /// would have named them did not commit: the collector's directory scan
    /// is their durable cleanup, after its grace period, and no reuse or pin
    /// can adopt one meanwhile without making it durable first. The batch
    /// holds [`WRITE_LOCK`] throughout.
    pub fn put_pinned_batch(&self, batch: &[(Vec<u8>, String)]) -> Result<()> {
        // A write without new images never takes the artifact locks or
        // touches the file system.
        if batch.is_empty() {
            return Ok(());
        }
        let caller = ArtifactCaller::Widget;
        let _pin = self.pin_guard(caller);
        let _write = self.write_guard(caller);
        let mut staged: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut existing = Vec::new();
        let withdraw_staged = |staged: &[(PathBuf, PathBuf)]| {
            for (temp, _) in staged {
                let _ = std::fs::remove_file(temp);
            }
        };
        for (bytes, mime) in batch {
            let name = format!("{:x}.{}", Sha256::digest(bytes), extension_for_mime(mime));
            let path = self.root.join(&name);
            if path.exists() {
                existing.push(path);
                continue;
            }
            if staged.iter().any(|(_, staged)| *staged == path) {
                continue;
            }
            match self.stage(&name, bytes, caller) {
                Ok(temp) => staged.push((temp, path)),
                Err(error) => {
                    withdraw_staged(&staged);
                    return Err(error);
                }
            }
        }
        let mut published = Vec::new();
        let result = (|| -> Result<()> {
            for (temp, path) in &staged {
                std::fs::rename(temp, path).context("publishing artifact")?;
                published.push(path.clone());
            }
            for path in &existing {
                refresh_age(path)?;
            }
            #[cfg(test)]
            if FAIL_BATCH_PUBLISH.with(std::cell::Cell::get) {
                anyhow::bail!("injected publish failure");
            }
            self.sync_install_directory(caller)
        })();
        if let Err(error) = result {
            withdraw_staged(&staged);
            // Every unlink is attempted, then the directory is synced
            // whatever they did; what could not be confirmed is reported.
            let lingering = published
                .iter()
                .filter(|path| unlink_published(path).is_err())
                .count();
            let synced = self.sync_install_directory(caller).is_ok();
            if lingering > 0 || !synced {
                tracing::warn!(
                    objects = published.len(),
                    lingering,
                    synced,
                    "artifact batch rollback unconfirmed; the collector removes the unreferenced objects"
                );
                return Err(error.context(format!(
                    "artifact batch rollback unconfirmed ({lingering} of {} objects not unlinked, directory synced: {synced})",
                    published.len()
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        valid_artifact_name(name)
            .then(|| self.root.join(name))
            .filter(|path| path.is_file())
    }

    /// Delete content-addressed artifacts that no retained event references.
    /// A grace period prevents racing a file written just before its event row
    /// commits. Shared artifacts survive until their final reference is gone.
    pub fn prune_unreferenced(
        &self,
        referenced: &HashSet<String>,
        minimum_age: Duration,
    ) -> Result<u64> {
        let now = SystemTime::now();
        let mut removed = 0_u64;
        for entry in std::fs::read_dir(&self.root)
            .with_context(|| format!("reading artifact directory {}", self.root.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if staged_name(&name) {
                // A write that failed or crashed between staging and rename.
                // Nothing names a staged file; one older than the grace is
                // no longer being written.
                let stale = entry.metadata().is_ok_and(|metadata| {
                    metadata.is_file()
                        && now
                            .duration_since(metadata.modified().unwrap_or(now))
                            .unwrap_or_default()
                            >= minimum_age
                });
                if stale {
                    let _guard = self.write_guard(ArtifactCaller::Collect);
                    match std::fs::remove_file(entry.path()) {
                        Ok(()) => removed = removed.saturating_add(1),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(error)
                                .with_context(|| format!("removing staged artifact {name}"));
                        }
                    }
                }
                continue;
            }
            if !valid_artifact_name(&name) || referenced.contains(&name) {
                continue;
            }
            let metadata = entry.metadata()?;
            if !metadata.is_file()
                || now
                    .duration_since(metadata.modified().unwrap_or(now))
                    .unwrap_or_default()
                    < minimum_age
            {
                continue;
            }
            // Re-read the age under the pin lock: a reference pinned since
            // the scan refreshed it, and must survive this sweep.
            let _guard = self.pin_guard(ArtifactCaller::Collect);
            let fresh = std::fs::metadata(entry.path())
                .and_then(|metadata| metadata.modified())
                .map_or(true, |modified| {
                    now.duration_since(modified).unwrap_or_default() < minimum_age
                });
            if fresh
                || EVENT_PINS
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains_key(&name)
            {
                continue;
            }
            std::fs::remove_file(entry.path())
                .with_context(|| format!("removing unreferenced artifact {name}"))?;
            removed = removed.saturating_add(1);
        }
        Ok(removed)
    }
}

/// `.<artifact name>.<pid>.<sequence>.tmp`: a file `write_object` staged.
fn staged_name(name: &str) -> bool {
    let Some(inner) = name
        .strip_prefix('.')
        .and_then(|name| name.strip_suffix(".tmp"))
    else {
        return false;
    };
    let mut parts = inner.rsplitn(3, '.');
    let (Some(sequence), Some(pid), Some(artifact)) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [sequence, pid]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        && valid_artifact_name(artifact)
}

pub fn collect_references(value: &serde_json::Value, output: &mut HashSet<String>) {
    match value {
        serde_json::Value::Array(values) => {
            for value in values {
                collect_references(value, output);
            }
        }
        serde_json::Value::Object(values) => {
            for value in values.values() {
                collect_references(value, output);
            }
        }
        serde_json::Value::String(value) => {
            if let Some(name) = value.strip_prefix("/api/artifacts/")
                && valid_artifact_name(name)
            {
                output.insert(name.to_owned());
            }
        }
        _ => {}
    }
}

#[cfg(test)]
static DIRECTORY_SYNCS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static FAIL_DIRECTORY_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_STAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Fail staging after this many more objects staged on this thread.
    static FAIL_STAGE_AFTER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// Fail a batch after it renamed its objects into place.
    static FAIL_BATCH_PUBLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Fail the fsync of this directory with this error kind.
    static FAIL_SYNC_OF: std::cell::RefCell<Option<(PathBuf, std::io::ErrorKind)>> =
        const { std::cell::RefCell::new(None) };
    /// Fail a batch rollback's unlink of this object.
    static FAIL_UNLINK_OF: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Unlink an object a failed batch published.
fn unlink_published(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_UNLINK_OF.with(|fail| fail.borrow().as_deref() == Some(path)) {
        return Err(std::io::Error::other("injected unlink failure"));
    }
    std::fs::remove_file(path)
}

/// Create `directory` and any missing ancestors, fsyncing each newly created
/// directory's parent, so the directory every object is renamed into cannot
/// itself vanish in a crash after an object was made durable in it. When a
/// parent fsync fails, the directories this call created are removed again,
/// so a retry creates and syncs them instead of finding an entry that never
/// became durable. An existing directory may still be one an earlier init
/// created (at any height) whose process died before the fsync, so every
/// open syncs the whole ancestor chain through a verified durable boundary,
/// the root of the directory's own file system (its mount point, whose
/// entry lives on another file system and exists before any init), and
/// requires every one of those syncs to succeed: an ancestor that cannot be
/// opened or synced fails the init rather than being taken for a boundary.
fn create_durable_dir(directory: &std::path::Path) -> Result<()> {
    let mut missing = Vec::new();
    let mut cursor = Some(directory);
    while let Some(path) = cursor {
        if path.is_dir() {
            break;
        }
        missing.push(path);
        cursor = path.parent();
    }
    let mut created = Vec::new();
    let made = (|| -> Result<()> {
        for path in missing.into_iter().rev() {
            match std::fs::create_dir(path) {
                Ok(()) => created.push(path),
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("creating {}", path.display()));
                }
            }
            if let Some(parent) = nonempty_parent(path) {
                sync_directory(parent)?;
            }
        }
        sync_ancestors(directory)
    })();
    if let Err(error) = made {
        for path in created.iter().rev() {
            let _ = std::fs::remove_dir(path);
        }
        return Err(error);
    }
    Ok(())
}

/// Sync every ancestor of `directory` on its file system, through that
/// file system's root ([`create_durable_dir`]); any failure is an error.
fn sync_ancestors(directory: &std::path::Path) -> Result<()> {
    let directory = std::fs::canonicalize(directory)
        .with_context(|| format!("resolving artifact directory {}", directory.display()))?;
    let device = file_system_of(&directory)?;
    for ancestor in std::iter::successors(nonempty_parent(&directory), |path| nonempty_parent(path))
    {
        // Past the file system's root: its entry is not this file system's.
        if file_system_of(ancestor)? != device {
            break;
        }
        sync_directory(ancestor)?;
    }
    Ok(())
}

/// The file system `path` lives on.
fn file_system_of(path: &std::path::Path) -> Result<u64> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("reading artifact directory ancestor {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(metadata.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        Ok(0)
    }
}

fn nonempty_parent(path: &std::path::Path) -> Option<&std::path::Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
}

/// Make a rename into `directory` durable.
fn sync_directory(directory: &std::path::Path) -> Result<()> {
    sync_directory_io(directory, None, ArtifactCaller::Other)
        .with_context(|| format!("syncing artifact directory {}", directory.display()))
}

fn sync_directory_io(
    directory: &std::path::Path,
    timings: Option<&ArtifactTimings>,
    caller: ArtifactCaller,
) -> std::io::Result<()> {
    #[cfg(test)]
    if FAIL_DIRECTORY_SYNC.with(std::cell::Cell::get) {
        return Err(std::io::Error::other("injected directory fsync failure"));
    }
    #[cfg(test)]
    if let Some(kind) = FAIL_SYNC_OF.with(|fail| {
        fail.borrow()
            .as_ref()
            .filter(|(path, _)| path == directory)
            .map(|(_, kind)| *kind)
    }) {
        return Err(kind.into());
    }
    timing::sync(
        &std::fs::File::open(directory)?,
        timings,
        ArtifactPhase::DirectorySync,
        caller,
    )?;
    #[cfg(test)]
    DIRECTORY_SYNCS.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

pub fn valid_artifact_name(name: &str) -> bool {
    let Some((hash, extension)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        && matches!(extension, "png" | "jpg" | "webp" | "gif" | "avif")
}

/// What happens when a generated image cannot be stored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The event says so in place of the image, and is lost for good.
    Noted,
    Reported,
}

// Both destinations use the same ACP walk, thresholds and rejection rules.
pub(crate) trait ImageSink: Sized {
    fn put_bytes_for(&self, bytes: &[u8], mime: &str, caller: ArtifactCaller) -> Result<String>;
    fn echo(&self, name: &str) -> Result<bool>;

    fn externalize(
        &self,
        value: &mut serde_json::Value,
        force: bool,
        failure: Failure,
        caller: ArtifactCaller,
    ) -> Result<()> {
        let force = force || crate::managed_calls::media::generated_update(value);
        match value {
            serde_json::Value::Array(values) => {
                for value in values {
                    self.externalize(value, force, failure, caller)?;
                }
            }
            serde_json::Value::Object(object) => {
                if object.get("type").and_then(serde_json::Value::as_str) == Some("image") {
                    let mime = object
                        .get("mimeType")
                        .or_else(|| object.get("media_type"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("image/png")
                        .to_owned();
                    externalize_object(self, object, &mime, force, failure, caller)?;
                    if let Some(serde_json::Value::Object(source)) = object.get_mut("source") {
                        let source_mime = source
                            .get("media_type")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or(&mime)
                            .to_owned();
                        externalize_object(self, source, &source_mime, force, failure, caller)?;
                    }
                }
                for child in object.values_mut() {
                    self.externalize(child, force, failure, caller)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn put(&self, encoded: &str, mime: &str, caller: ArtifactCaller) -> Result<Option<String>> {
        // Small icons cost more as separate HTTP requests; externalize only
        // payloads large enough to materially affect JSONB/WS history.
        if encoded.len() < INLINE_IMAGE_LIMIT_BYTES {
            return Ok(None);
        }
        let bytes = match base64::engine::general_purpose::STANDARD.decode(encoded) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(%error, "leaving malformed image data inline");
                return Ok(None);
            }
        };
        self.put_bytes_for(&bytes, mime, caller).map(Some)
    }
}

impl ImageSink for ArtifactStore {
    fn put_bytes_for(&self, bytes: &[u8], mime: &str, caller: ArtifactCaller) -> Result<String> {
        ArtifactStore::put_bytes_for(self, bytes, mime, caller)
    }

    fn echo(&self, name: &str) -> Result<bool> {
        let Some(path) = self.path(name) else {
            return Ok(false);
        };
        refresh_age(&path)?;
        Ok(true)
    }
}

fn externalize_object(
    store: &impl ImageSink,
    object: &mut serde_json::Map<String, serde_json::Value>,
    mime: &str,
    force: bool,
    failure: Failure,
    caller: ArtifactCaller,
) -> Result<()> {
    let Some(data) = object.get("data").and_then(serde_json::Value::as_str) else {
        return resolve_echo_reference(store, object, mime);
    };
    let url = if force {
        match store_generated_image(store, data, mime, caller) {
            Ok(url) => Some(url),
            // The one code that says nothing about the image itself.
            Err("artifact_storage_failed") if failure == Failure::Reported => {
                anyhow::bail!("a generated image cannot be stored")
            }
            Err(code) => {
                // One rejected image must never poison the shared event batch.
                // Keep a valid, bounded ACP text block and a closed failure code.
                object.clear();
                object.insert("type".into(), serde_json::json!("text"));
                object.insert(
                    "text".into(),
                    serde_json::json!(format!("Generated image rejected: {code}")),
                );
                object.insert(
                    crate::managed_calls::media::ARTIFACT_REJECTION_MARKER.into(),
                    serde_json::json!(code),
                );
                return Ok(());
            }
        }
    } else {
        store.put(data, mime, caller)?
    };
    if let Some(url) = url {
        object.remove("data");
        object.insert("url".to_owned(), serde_json::Value::String(url));
    }
    Ok(())
}

fn store_generated_image(
    store: &impl ImageSink,
    data: &str,
    mime: &str,
    caller: ArtifactCaller,
) -> std::result::Result<String, &'static str> {
    use crate::managed_calls::media::MAX_IMAGE_BYTES;
    if data.len() > MAX_IMAGE_BYTES.div_ceil(3) * 4 {
        return Err("artifact_too_large");
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| "artifact_invalid")?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("artifact_too_large");
    }
    store
        .put_bytes_for(&bytes, mime, caller)
        .map_err(|_| "artifact_storage_failed")
}

fn resolve_echo_reference(
    store: &impl ImageSink,
    object: &mut serde_json::Map<String, serde_json::Value>,
    mime: &str,
) -> Result<()> {
    let Some(digest) = object
        .get(ECHO_ARTIFACT_FIELD)
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(());
    };
    let name = format!("{digest}.{}", extension_for_mime(mime));
    if !store.echo(&name)? {
        tracing::warn!(artifact = %name, "echoed image reference has no stored artifact");
        return Ok(());
    }
    object.remove(ECHO_ARTIFACT_FIELD);
    object.insert(
        "url".to_owned(),
        serde_json::Value::String(format!("/api/artifacts/{name}")),
    );
    Ok(())
}

fn refresh_age(path: &std::path::Path) -> Result<()> {
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()))
        .with_context(|| format!("refreshing artifact {}", path.display()))
}

fn extension_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/avif" => "avif",
        _ => "png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_timing_counts_existing_locks_and_syncs_without_dynamic_labels() {
        let dir = tempfile::tempdir().unwrap();
        let timings = Arc::new(ArtifactTimings::default());
        let store = ArtifactStore::new(dir.path().to_owned())
            .unwrap()
            .with_timings(Some(timings.clone()));
        let url = store.put_pinned(b"widget", "image/png").unwrap();
        assert!(store.pin(url.rsplit('/').next().unwrap()).unwrap());
        let observed = timings.drain();
        assert_eq!(observed.0[ArtifactPhase::PinWait as usize].0, 2);
        assert_eq!(observed.0[ArtifactPhase::WriteWait as usize].0, 2);
        assert_eq!(observed.0[ArtifactPhase::LockHeld as usize].0, 4);
        assert_eq!(observed.0[ArtifactPhase::FileSync as usize].0, 1);
        assert_eq!(
            observed.0[ArtifactPhase::FileSync as usize].2,
            ArtifactCaller::Widget as u8
        );
        assert_eq!(observed.0[ArtifactPhase::DirectorySync as usize].0, 2);
    }

    #[test]
    fn artifact_event_pins_survive_reuse_and_partial_staging_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = ArtifactStore::new(dir.path().to_owned())?;
        let image = |byte| {
            serde_json::json!({
                "type": "image",
                "data": base64::engine::general_purpose::STANDARD.encode(vec![byte; 40_000]),
            })
        };
        let first = store.prepare_event_images(&mut [image(1)])?;
        let second = store.prepare_event_images(&mut [image(1)])?;
        drop(first);
        FAIL_STAGE_AFTER.with(|count| count.set(Some(1)));
        let failed = store.prepare_event_images(&mut [image(2), image(3)]);
        FAIL_STAGE_AFTER.with(|count| count.set(None));
        assert!(failed.is_err());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        let empty = HashSet::new();
        assert_eq!(store.prune_unreferenced(&empty, Duration::ZERO)?, 1);
        drop(second);
        assert_eq!(store.prune_unreferenced(&empty, Duration::ZERO)?, 1);
        Ok(())
    }

    #[test]
    fn externalizes_large_images_but_keeps_small_ones_inline() {
        let root = std::env::temp_dir().join(format!("cowboy-artifacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = ArtifactStore::new(root.clone()).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(vec![7_u8; 40_000]);
        let mut value = serde_json::json!({"type":"image","data":data,"mimeType":"image/jpeg"});
        store.externalize_images(&mut value).unwrap();
        assert!(value.get("data").is_none());
        let url = value["url"].as_str().unwrap();
        assert_eq!(std::path::Path::new(url).extension().unwrap(), "jpg");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prompt_echo_reference_resolves_to_the_inline_artifact_url() {
        let root =
            std::env::temp_dir().join(format!("cowboy-artifact-echo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = ArtifactStore::new(root.clone()).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(vec![9_u8; 40_000]);
        let image = serde_json::json!({"type":"image","data":data,"mimeType":"image/jpeg"});
        let small = serde_json::json!({"type":"image","data":"c2hvdA==","mimeType":"image/png"});
        assert!(
            !store
                .store_prompt_images(std::slice::from_ref(&small))
                .unwrap()
        );
        assert!(store.store_prompt_images(&[image.clone(), small]).unwrap());

        let mut inline = image.clone();
        store.externalize_images(&mut inline).unwrap();
        let digest = large_image_digest(&data).unwrap();
        let mut echo = serde_json::json!({"sessionUpdate":"user_message_chunk","content":image});
        reference_echoed_image(&mut echo, std::slice::from_ref(&digest));
        assert!(echo["content"].get("data").is_none());
        store.externalize_images(&mut echo).unwrap();
        assert_eq!(echo["content"], inline);

        let unknown = "b".repeat(64);
        let mut missing = serde_json::json!({
            "type":"image","mimeType":"image/jpeg",ECHO_ARTIFACT_FIELD:unknown,
        });
        store.externalize_images(&mut missing).unwrap();
        assert!(
            missing.get("url").is_none(),
            "an unknown digest is never resolved"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prepared_images_have_one_result_or_none() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(vec![9_u8; 40_000]);
        let image = serde_json::json!({"type": "image", "data": data, "mimeType": "image/png"});
        let chunk = serde_json::json!({"sessionUpdate": "agent_message_chunk", "content": image});
        let mut generated = serde_json::json!({"sessionUpdate": "tool_call_update",
            "toolCallId": "t", "status": "completed", "content": [image]});
        generated[crate::managed_calls::media::ARTIFACT_MARKER] = true.into();
        for value in [chunk, generated] {
            FAIL_STAGE.with(|fail| fail.set(true));
            let failed = store.prepare_images(&mut value.clone());
            FAIL_STAGE.with(|fail| fail.set(false));
            assert!(failed.is_err(), "no note that the image is lost");
            let (mut first, mut again) = (value.clone(), value);
            let pins = store.prepare_images(&mut first).unwrap();
            drop(store.prepare_images(&mut again).unwrap());
            assert_eq!(first, again);
            let text = first.to_string();
            assert!(text.contains("/api/artifacts/") && !text.contains(&data));
            let sweep = || store.prune_unreferenced(&HashSet::new(), Duration::ZERO);
            assert_eq!(sweep().unwrap(), 0, "kept until the row is stored");
            drop(pins);
            assert_eq!(sweep().unwrap(), 1);
        }
    }

    #[test]
    fn a_pin_refreshes_an_old_artifact_past_the_grace_period() {
        let root = std::env::temp_dir().join(format!("cowboy-artifact-pin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = ArtifactStore::new(root.clone()).unwrap();
        let name = format!("{}.png", "c".repeat(64));
        let old = SystemTime::now() - Duration::from_hours(48);
        for pinned in [true, false] {
            std::fs::write(root.join(&name), b"image").unwrap();
            std::fs::File::options()
                .write(true)
                .open(root.join(&name))
                .unwrap()
                .set_modified(old)
                .unwrap();
            if pinned {
                assert!(store.pin(&name).unwrap());
            }
            let removed = store
                .prune_unreferenced(&HashSet::new(), Duration::from_hours(24))
                .unwrap();
            assert_eq!(removed, u64::from(!pinned), "pinned={pinned}");
        }
        assert!(
            !store.pin(&name).unwrap(),
            "a missing artifact cannot be pinned"
        );
        assert!(!store.pin("../etc/passwd").unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The artifact directory and every ancestor it creates are made
    /// durable once, when the store is opened.
    #[test]
    fn a_new_artifact_directory_is_made_durable_at_init() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("a").join("b").join("artifacts");
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        ArtifactStore::new(root.clone()).unwrap();
        assert!(root.is_dir());
        assert!(DIRECTORY_SYNCS.load(Ordering::Relaxed) >= syncs + 3);
        // Reopening an existing directory syncs its entry again: it may be
        // one an earlier init created and never made durable.
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        ArtifactStore::new(root).unwrap();
        assert!(DIRECTORY_SYNCS.load(Ordering::Relaxed) > syncs);
    }

    /// A parent fsync that fails at init removes the directories that init
    /// created, so the retry creates and syncs them rather than taking an
    /// entry that never became durable for a durable one.
    #[test]
    fn a_failed_init_leaves_no_directory_a_retry_would_trust() {
        let parent = tempfile::tempdir().unwrap();
        let first = parent.path().join("a");
        let root = first.join("b").join("artifacts");
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(true));
        assert!(ArtifactStore::new(root.clone()).is_err());
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(false));
        assert!(!first.exists(), "the failed init left {first:?}");
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        ArtifactStore::new(root.clone()).unwrap();
        assert!(root.is_dir());
        assert!(DIRECTORY_SYNCS.load(Ordering::Relaxed) >= syncs + 3);
    }

    /// A pin waits for an installation in progress and makes the entry
    /// durable before it answers: it never adopts an object whose writer
    /// may still withdraw it, and fails when the entry cannot be synced.
    #[test]
    fn pins_wait_for_installations_and_require_durability() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let bytes = b"png-pinned".as_slice();
        let name = format!("{:x}.png", Sha256::digest(bytes));
        assert!(
            store
                .write_object(&name, bytes, ArtifactCaller::Other)
                .unwrap()
        );
        let installing = store.write_guard(ArtifactCaller::Other);
        let (tx, rx) = std::sync::mpsc::channel();
        let pinning = std::thread::spawn({
            let store = store.clone();
            let name = name.clone();
            move || tx.send(store.pin(&name).unwrap()).unwrap()
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "a pin went ahead of an installation in progress"
        );
        drop(installing);
        assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
        pinning.join().unwrap();
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(true));
        assert!(store.pin(&name).is_err());
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(false));
    }

    /// A batch installs all of its objects or none: when a later one fails,
    /// the ones this batch created are withdrawn, while an object that
    /// existed before stays.
    #[test]
    fn a_failed_batch_withdraws_what_it_created() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let name = |bytes: &[u8]| format!("{:x}.png", Sha256::digest(bytes));
        let existing = b"png-existing".to_vec();
        assert!(
            store
                .write_object(&name(&existing), &existing, ArtifactCaller::Other)
                .unwrap()
        );
        let (first, second) = (b"png-first".to_vec(), b"png-second".to_vec());
        let batch = vec![
            (existing.clone(), "image/png".to_owned()),
            (first.clone(), "image/png".to_owned()),
            (second.clone(), "image/png".to_owned()),
        ];
        FAIL_STAGE_AFTER.with(|fail| fail.set(Some(1)));
        assert!(store.put_pinned_batch(&batch).is_err());
        FAIL_STAGE_AFTER.with(|fail| fail.set(None));
        assert_eq!(entries(root.path()), vec![name(&existing)]);
        store.put_pinned_batch(&batch).unwrap();
        let mut all = vec![name(&existing), name(&first), name(&second)];
        all.sort();
        assert_eq!(entries(root.path()), all);
    }

    /// A batch whose directory sync fails after its objects were renamed
    /// into place withdraws every object it published; an object that
    /// existed before stays.
    #[test]
    fn a_batch_that_cannot_be_made_durable_withdraws_what_it_published() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let name = |bytes: &[u8]| format!("{:x}.png", Sha256::digest(bytes));
        let existing = b"png-kept".to_vec();
        assert!(
            store
                .write_object(&name(&existing), &existing, ArtifactCaller::Other)
                .unwrap()
        );
        let batch = vec![
            (existing.clone(), "image/png".to_owned()),
            (b"png-one".to_vec(), "image/png".to_owned()),
            (b"png-two".to_vec(), "image/png".to_owned()),
            (b"png-two".to_vec(), "image/png".to_owned()),
        ];
        FAIL_BATCH_PUBLISH.with(|fail| fail.set(true));
        assert!(store.put_pinned_batch(&batch).is_err());
        FAIL_BATCH_PUBLISH.with(|fail| fail.set(false));
        assert_eq!(entries(root.path()), vec![name(&existing)]);
        store.put_pinned_batch(&batch).unwrap();
        assert_eq!(entries(root.path()).len(), 3);
    }

    /// An ancestor an earlier init created and never synced (its process
    /// died) is synced again at every open, through the root of its file
    /// system: a failed sync of any of them fails the init, whatever the
    /// error, permission denied included (an unreadable ancestor is no proof
    /// of a durable entry).
    #[test]
    fn init_requires_every_ancestor_sync_through_the_file_system_root() {
        let parent = tempfile::tempdir().unwrap();
        let higher = parent.path().join("a");
        std::fs::create_dir(&higher).unwrap();
        let root = higher.join("b").join("artifacts");
        let canonical = std::fs::canonicalize(parent.path()).unwrap();
        let fail = |kind: Option<std::io::ErrorKind>| {
            FAIL_SYNC_OF.with(|fail| {
                *fail.borrow_mut() = kind.map(|kind| (canonical.clone(), kind));
            });
        };
        for kind in [
            std::io::ErrorKind::Other,
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::ReadOnlyFilesystem,
        ] {
            fail(Some(kind));
            assert!(ArtifactStore::new(root.clone()).is_err(), "{kind:?}");
            assert!(
                !higher.join("b").exists(),
                "the failed init left its directories"
            );
        }
        fail(None);
        ArtifactStore::new(root.clone()).unwrap();
        // Reopening checks the chain again.
        fail(Some(std::io::ErrorKind::PermissionDenied));
        assert!(ArtifactStore::new(root.clone()).is_err());
        fail(None);
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        ArtifactStore::new(root).unwrap();
        assert!(
            DIRECTORY_SYNCS.load(Ordering::Relaxed) >= syncs + 3,
            "every ancestor up to the file system root is synced"
        );
    }

    /// A write without new images never takes the artifact locks or
    /// touches the file system.
    #[test]
    fn an_empty_batch_touches_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        // Any file system access would fail: the directory is gone and every
        // directory sync is refused.
        std::fs::remove_dir_all(root.path()).unwrap();
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(true));
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        let result = store.put_pinned_batch(&[]);
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(false));
        result.unwrap();
        assert_eq!(DIRECTORY_SYNCS.load(Ordering::Relaxed), syncs);
    }

    /// A rollback attempts every unlink and the directory sync even when an
    /// unlink fails, and reports what it could not confirm.
    #[test]
    fn a_rollback_attempts_every_unlink_and_reports_what_lingers() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let name = |bytes: &[u8]| format!("{:x}.png", Sha256::digest(bytes));
        let (first, second) = (b"png-linger".to_vec(), b"png-gone".to_vec());
        let batch = vec![
            (first.clone(), "image/png".to_owned()),
            (second.clone(), "image/png".to_owned()),
        ];
        FAIL_UNLINK_OF.with(|fail| *fail.borrow_mut() = Some(root.path().join(name(&first))));
        FAIL_BATCH_PUBLISH.with(|fail| fail.set(true));
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        let error = store.put_pinned_batch(&batch).unwrap_err();
        FAIL_BATCH_PUBLISH.with(|fail| fail.set(false));
        FAIL_UNLINK_OF.with(|fail| *fail.borrow_mut() = None);
        assert!(
            format!("{error:#}").contains("rollback unconfirmed (1 of 2 objects not unlinked"),
            "{error:#}"
        );
        assert_eq!(
            entries(root.path()),
            vec![name(&first)],
            "the unlink after the failed one still ran"
        );
        assert!(
            DIRECTORY_SYNCS.load(Ordering::Relaxed) > syncs,
            "the rollback synced the directory"
        );
    }

    fn entries(root: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// A directory fsync that fails after the rename withdraws the object,
    /// leaves no staged file, and a later reuse of an existing object is
    /// refused unless its directory entry can be made durable.
    #[test]
    fn failed_writes_leave_nothing_behind_and_reuse_requires_durability() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let name = |bytes: &[u8]| format!("{:x}.png", Sha256::digest(bytes));
        let (a, b) = (b"png-a".as_slice(), b"png-b".as_slice());
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(true));
        assert!(
            store
                .write_object(&name(a), a, ArtifactCaller::Other)
                .is_err()
        );
        assert!(
            entries(root.path()).is_empty(),
            "{:?}",
            entries(root.path())
        );
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(false));
        assert!(
            store
                .write_object(&name(a), a, ArtifactCaller::Other)
                .unwrap()
        );
        // Reuse fsyncs the directory too, and fails when it cannot.
        let syncs = DIRECTORY_SYNCS.load(Ordering::Relaxed);
        assert!(
            !store
                .write_object(&name(a), a, ArtifactCaller::Other)
                .unwrap()
        );
        assert!(DIRECTORY_SYNCS.load(Ordering::Relaxed) > syncs);
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(true));
        assert!(store.put_pinned(a, "image/png").is_err());
        FAIL_DIRECTORY_SYNC.with(|fail| fail.set(false));
        // A failure before the rename removes the staged file.
        FAIL_STAGE.with(|fail| fail.set(true));
        assert!(
            store
                .write_object(&name(b), b, ArtifactCaller::Other)
                .is_err()
        );
        FAIL_STAGE.with(|fail| fail.set(false));
        assert_eq!(entries(root.path()), vec![name(a)]);
    }

    #[test]
    fn the_collector_reaps_stale_staged_files_only() {
        let root = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(root.path().to_owned()).unwrap();
        let sha = "d".repeat(64);
        let stale = format!(".{sha}.png.42.7.tmp");
        let fresh = format!(".{sha}.png.42.8.tmp");
        let foreign = ".something.else.tmp".to_owned();
        for name in [&stale, &fresh, &foreign] {
            std::fs::write(root.path().join(name), b"partial").unwrap();
        }
        std::fs::File::options()
            .write(true)
            .open(root.path().join(&stale))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_hours(48))
            .unwrap();
        assert_eq!(
            store
                .prune_unreferenced(&HashSet::new(), Duration::from_hours(24))
                .unwrap(),
            1
        );
        assert_eq!(entries(root.path()), vec![fresh, foreign]);
    }

    #[test]
    fn garbage_collection_preserves_shared_references() {
        let root = std::env::temp_dir().join(format!("cowboy-artifact-gc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = ArtifactStore::new(root.clone()).unwrap();
        let name = format!("{}.png", "a".repeat(64));
        std::fs::write(root.join(&name), b"image").unwrap();
        let mut referenced = HashSet::new();
        referenced.insert(name.clone());
        assert_eq!(
            store
                .prune_unreferenced(&referenced, Duration::ZERO)
                .unwrap(),
            0
        );
        referenced.clear();
        assert_eq!(
            store
                .prune_unreferenced(&referenced, Duration::ZERO)
                .unwrap(),
            1
        );
        assert!(!root.join(name).exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
