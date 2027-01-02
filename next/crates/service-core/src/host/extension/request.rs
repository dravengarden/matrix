//! An agent asks for an extension and a person decides on the page. The bytes
//! are here, hashed and checked before the person sees anything, and only a
//! press of that person in a browser that signed in just now sends them on.
pub use super::agent::Refusal;
use super::{End as Known, Step, catalog::Release, *};
use crate::account_contract::{InstallAnswer, InstallCard, InstallQuestions};
use crate::join::{
    Joined,
    control::{
        Order, domain_operation,
        installs::{Asked, Before, Card, End, Source, Stage, VOID, expired},
    },
};
use machine_wire::{CheckoutView, DesiredPlugin};
use std::{fs, io::Write, os::unix::fs::PermissionsExt, path::PathBuf};
use tokio::sync::{Semaphore, watch};

type Held<T> = std::result::Result<T, Refusal>;

/// An open question is looked at this often.
const LOOK: Duration = Duration::from_secs(10);
/// How long the first answer waits for the card, so that most refusals of a
/// file are in it.
const FIRST: Duration = Duration::from_secs(20);
/// A press needs this much of the recent sign-in, so that the command leaves
/// well within it.
const MARGIN: u64 = 30;
const KINDS: &str = "only two kinds can be installed this way today: a workspace extension (views, no program) of any publisher that signs it, and a Machine browser of a publisher in the catalog. MCP servers come later. Agent providers come with a release of Matrix";

/// The work on the questions of all sessions.
pub(in crate::host) struct Desk {
    manager: Arc<Manager>,
    root: Joined,
    machines: BTreeSet<String>,
    files: PathBuf,
    downloads: Semaphore,
    /// What a task of this process works on now. Anything else in such a
    /// stage was left by a process that ended.
    busy: Mutex<BTreeSet<(String, String)>>,
}

struct Busy(Arc<Desk>, (String, String));

impl Busy {
    fn enter(desk: &Arc<Desk>, session: &str, operation: &str) -> Option<Self> {
        let key = (session.to_owned(), operation.to_owned());
        let mut all = desk.busy.lock().ok()?;
        all.insert(key.clone()).then(|| Self(desk.clone(), key))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        if let Ok(mut all) = self.0.busy.lock() {
            all.remove(&self.1);
        }
    }
}

/// A person pressed Install in a browser that signed in just now. Only `by`
/// makes one, and the sign-in is asked again when the command leaves.
struct Pressed {
    approval: Approval,
    until_ms: u64,
}

impl Pressed {
    fn by(auth: &SignIn, caller: &Caller, headers: HeaderMap) -> Result<Self> {
        let person = person(caller.clone())?;
        let until = auth.recent_browser(&headers)?;
        if until <= now() / 1000 + MARGIN {
            return Err(Code::PRECONDITION_REQUIRED);
        }
        Ok(Self {
            approval: Approval::Browser(person, headers),
            until_ms: until.saturating_mul(1000),
        })
    }
}

fn no<T>(code: &'static str, why: impl Into<String>) -> Held<T> {
    Err((code, why.into()))
}

fn broken<E>(_: E) -> Refusal {
    ("unavailable", "the service cannot do this now".into())
}

/// Blocking work, such as the ledger, files and the check of a signature.
async fn off<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tasks::blocking(work).await?
}

pub(super) fn routes(
    cfg: &Config,
    manager: Arc<Manager>,
    root: Joined,
    stop: watch::Receiver<bool>,
) -> anyhow::Result<Router> {
    if cfg.extension_requests.is_empty() {
        return Ok(Router::new());
    }
    let mut files = cfg.witness.as_os_str().to_owned();
    files.push(".extensions");
    let files = PathBuf::from(files);
    fs::create_dir_all(&files)?;
    fs::set_permissions(&files, fs::Permissions::from_mode(0o700))?;
    // Only a process that ended while it wrote leaves one.
    for file in fs::read_dir(&files)? {
        let file = file?;
        if file.file_name().as_encoded_bytes().starts_with(b".tmp") {
            fs::remove_file(file.path())?;
        }
    }
    let desk = Arc::new(Desk {
        root,
        machines: cfg.extension_requests.clone(),
        files,
        downloads: Semaphore::new(2),
        busy: Mutex::default(),
        manager,
    });
    let _ = desk.manager.machines.installs.set(Arc::downgrade(&desk));
    tasks::spawn(desk.clone().run(stop));
    Ok(Router::new()
        .route("/v1/extension-requests", get(cards).post(decide))
        .with_state(desk))
}

/// What an agent wrote, as plain text that cannot pretend to be something else.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{ad}' | '\u{feff}' | '\u{061c}' | '\u{e0000}'..='\u{e007f}')
        })
        .collect()
}

/// The Machine names a file after a publisher, and has the same rule.
fn publisher(name: &str) -> bool {
    let bytes = name.as_bytes();
    let gap = |b: &u8| b" .".contains(b);
    name.len() <= 64
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b" .-_".contains(b))
        && !bytes.windows(2).any(|two| two.iter().all(gap))
}

/// A name without what a reader easily overlooks.
fn folded(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Nobody else may use these in a name, also where a Machine or the catalog
/// does not have the first publisher yet.
const OURS: [&str; 5] = [
    "cowboy",
    "matrix",
    "stormbird",
    "dravengarden",
    "firstparty",
];

/// What the Machine accepts as a version: three numbers and nothing else.
fn version(text: &str) -> bool {
    text.len() <= 64
        && semver::Version::parse(text).is_ok_and(|v| v.pre.is_empty() && v.build.is_empty())
}

impl Machines {
    /// Opens the question of a session. `Ok` means that the receipt of the
    /// order says what became of it.
    pub async fn request_extension(
        &self,
        order: Order,
        machine: &str,
        source: Source,
        reason: &str,
    ) -> Held<()> {
        let desk = self.installs.get().and_then(std::sync::Weak::upgrade);
        let Some(desk) = desk.filter(|d| !d.manager.db.needs_review()) else {
            return no(
                "capability_disabled",
                "only a person installs an extension here, in Settings under Manage extensions",
            );
        };
        desk.ask(order, machine, source, reason).await
    }

    /// The releases that a session may name in such an order.
    pub fn extensions_on_offer(&self) -> Vec<serde_json::Value> {
        let desk = self.installs.get().and_then(std::sync::Weak::upgrade);
        desk.map_or_else(Vec::new, |desk| {
            let releases = desk.manager.releases.iter();
            releases.map(|release| release.public.clone()).collect()
        })
    }
}

impl Desk {
    async fn ask(
        self: Arc<Self>,
        order: Order,
        machine: &str,
        mut source: Source,
        reason: &str,
    ) -> Held<()> {
        if !self.machines.contains(machine) {
            return no(
                "not_found",
                "extensions cannot be asked for on this Machine",
            );
        }
        if let Source::Url(url) = &mut source {
            // From here on only the form that is really asked: an ASCII host,
            // and everything unusual in the path as a percent code.
            let asked = fetch::address(url).map_err(|(code, why)| (code, why.to_owned()))?;
            *url = asked.into();
        }
        let reason = plain(reason);
        if reason.trim().is_empty() || reason.chars().count() > 500 {
            return no(
                "invalid_argument",
                "reason must be 1 to 500 characters for the person who decides",
            );
        }
        let (session, operation) = (order.caller.clone(), order.operation.clone());
        let Some(busy) = Busy::enter(&self, &session, &operation) else {
            return no("unavailable", "this operation is at work");
        };
        let (root, machine) = (self.root.clone(), machine.to_owned());
        let asked = off(move || root.ask_install(order, &machine, source, reason))
            .await
            .map_err(broken)?;
        if let Err(code) = asked {
            return no(
                code,
                match code {
                    "needs_full_access" => {
                        "only a session with Full access may name a url; give a file of your workspace or an extension of the catalog"
                    }
                    "one_at_a_time" => "an earlier question of this session is still open",
                    "too_many" => {
                        "a session may ask three times in an hour, and all sessions of a person six times"
                    }
                    "capacity" => "too many questions wait for the person",
                    _ => "this session may not change extensions",
                },
            );
        }
        let work = tasks::spawn(async move {
            let _busy = busy;
            self.prepare(&session, &operation).await;
        });
        // It goes on without this answer.
        let _ = clock::timeout(FIRST, work).await;
        Ok(())
    }

    fn file(&self, asked: &Asked) -> anyhow::Result<PathBuf> {
        let id = domain_operation(&asked.session, &asked.operation)?;
        Ok(self.files.join(id))
    }

    async fn prepare(self: Arc<Self>, session: &str, operation: &str) {
        let (root, s, o) = (self.root.clone(), session.to_owned(), operation.to_owned());
        // Without the ledger the next look closes it.
        let Ok(asked) = off(move || root.install_asked(&s, &o)).await else {
            return;
        };
        if let Err((code, why)) = self.clone().show(&asked).await {
            self.end(asked, End::Not(code, why)).await;
        }
    }

    async fn end(&self, asked: Asked, end: End) {
        let root = self.root.clone();
        let _ = off(move || root.end_install(&asked, &end)).await;
    }

    /// Everything up to the card. Nothing of the file is run or unpacked.
    async fn show(self: Arc<Self>, asked: &Asked) -> Held<()> {
        let (bytes, from) = self.bytes(asked).await?;
        let (desk, row) = (self.clone(), asked.clone());
        let (release, known, digest) = tasks::blocking(move || {
            let digest = hash(&bytes);
            let checked = desk.check(&bytes)?;
            desk.keep(&row, &bytes).map_err(broken)?;
            Ok((checked.0, checked.1, digest))
        })
        .await
        .map_err(broken)??;
        let card = self
            .card(&asked.install.machine, &release, known, digest, from)
            .await?;
        if card.target_has(&release) {
            return no(
                "already_installed",
                "exactly this is installed there already",
            );
        }
        let (root, row) = (self.root.clone(), asked.clone());
        match off(move || root.show_install(&row, card)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(code)) => no(code, "a person refused exactly this before"),
            Err(_) => no("session_changed", "the session changed meanwhile"),
        }
    }

    /// The file, and the last address if the first one sent us on.
    async fn bytes(&self, asked: &Asked) -> Held<(Vec<u8>, Option<String>)> {
        match &asked.install.source {
            Source::Catalog {
                plugin,
                version,
                digest,
            } => {
                let release = self.manager.releases.iter().map(|r| &r.desired).find(|d| {
                    let r = &d.release;
                    r.plugin_id == *plugin
                        && r.plugin_version == *version
                        && r.artifact_digest == *digest
                });
                let Some(release) = release else {
                    return no("not_found", "the catalog has no such extension");
                };
                Ok((serde_json::to_vec(release).map_err(broken)?, None))
            }
            Source::Url(url) => {
                let _place = self.downloads.acquire().await.map_err(broken)?;
                let (bytes, last) = fetch::file(&fetch::Web, url)
                    .await
                    .map_err(|(code, why)| (code, why.to_owned()))?;
                let last = String::from(last);
                Ok((bytes, (last != *url).then_some(last)))
            }
            Source::File(path) => Ok((self.workspace(&asked.session, path).await?, None)),
        }
    }

    /// By the reader that shows a file on the page. It stays in the checkout.
    async fn workspace(&self, session: &str, path: &str) -> Held<Vec<u8>> {
        let unread = || ("file_unreadable", "the file could not be read".to_owned());
        let (root, name) = (self.root.clone(), session.to_owned());
        let place = off(move || root.install_place(&name))
            .await
            .map_err(broken)?;
        let Some((machine, root)) = place else {
            return no(
                "file_unreadable",
                "the files of this session cannot be read",
            );
        };
        let (mut text, mut offset, mut revision) = (String::new(), 0, None::<String>);
        loop {
            let view = CheckoutView::File {
                root: root.clone(),
                path: path.to_owned(),
                offset,
                revision: revision.clone(),
            };
            let (machines, at) = (self.manager.machines.clone(), machine.clone());
            let part = machines
                .view(at, session.to_owned(), view)
                .await
                .map_err(|_| unread())?;
            let part: crate::generated::FilePart =
                serde_json::from_value(part).map_err(|_| unread())?;
            if part.binary == Some(true) {
                return no("invalid_extension", "an extension is one JSON file");
            }
            if part.size > fetch::MAX_BYTES as u64
                || text.len() + part.text.len() > fetch::MAX_BYTES
            {
                return no("too_large", "an extension has at most 2 MiB");
            }
            // Parts of two versions are never joined.
            if part.limited == Some(true) || revision.is_some_and(|r| r != part.revision) {
                return Err(unread());
            }
            text.push_str(&part.text);
            revision = Some(part.revision);
            match part.next {
                Some(next) if next > offset => offset = next,
                Some(_) => return Err(unread()),
                None => return Ok(text.into_bytes()),
            }
        }
    }

    /// The same checks as for the catalog, and whether the catalog names the
    /// publisher with this key. It runs when the file arrives and again at the click.
    fn check(&self, bytes: &[u8]) -> Held<(Release, bool)> {
        let Ok(desired) = serde_json::from_slice::<DesiredPlugin>(bytes) else {
            return no("invalid_extension", "the file is not a signed extension");
        };
        let release = &desired.release;
        if !release.plugin_kind.managed() {
            return no("kind_not_supported", KINDS);
        }
        let (pins, key) = (&self.manager.releases, &desired.publisher_public_key);
        if !publisher(&release.publisher)
            || !version(&release.plugin_version)
            || crate::id("plugin", &release.plugin_id).is_err()
            // The Machine keeps the keys of publishers in this folder.
            || release.plugin_id == "trust"
        {
            return no(
                "invalid_extension",
                "it has an invalid name, version or publisher",
            );
        }
        let known = pins
            .iter()
            .map(|p| &p.desired)
            .any(|p| p.publisher_public_key == *key && p.release.publisher == release.publisher);
        if !known {
            if release.plugin_kind != PluginKind::WorkspaceExtension {
                return no("kind_not_supported", KINDS);
            }
            let name = folded(&release.publisher);
            let mut pins = pins.iter().map(|p| &p.desired.release);
            if OURS.iter().any(|ours| name.contains(ours))
                || pins.clone().any(|p| folded(&p.publisher) == name)
            {
                return no(
                    "publisher_mismatch",
                    "it uses the name of a known publisher, whose key did not sign it",
                );
            }
            if pins.any(|p| p.plugin_id == release.plugin_id) {
                return no(
                    "publisher_mismatch",
                    "an extension of the catalog has this name, and its publisher did not sign this one",
                );
            }
        }
        match catalog::inspect(desired) {
            Ok(release) => Ok((release, known)),
            Err(_) => no(
                "invalid_extension",
                "its signature, digests or contract are not valid; an extension without a signature is not accepted",
            ),
        }
    }

    /// What is on the Machine now.
    async fn card(
        &self,
        machine: &str,
        release: &Release,
        known: bool,
        bytes: String,
        from: Option<String>,
    ) -> Held<Card> {
        let r = &release.desired.release;
        let away = || {
            let why = "the Machine is not connected or did not answer";
            ("unavailable", why.to_owned())
        };
        let (platform, all) = self
            .manager
            .machines
            .extension_inventory(machine)
            .ok_or_else(away)?;
        if !catalog::compatible(&release.public, &platform) {
            return no("not_compatible", "this Machine cannot run it");
        }
        if all
            .iter()
            .any(|p| p.plugin_id == r.plugin_id && p.plugin_kind != r.plugin_kind)
        {
            return no("conflict", "another kind of extension has this name there");
        }
        let (target, row) = self
            .manager
            .target(machine, &r.plugin_id)
            .await
            .map_err(|code| match code {
                STALE => (
                    "conflict",
                    "its state on the Machine is not clear".to_owned(),
                ),
                _ => away(),
            })?;
        let signer = (
            r.publisher.clone(),
            release.desired.publisher_public_key.clone(),
        );
        let before = match &row {
            Some(row) => Some(self.installed_by(&row.generation_digest).await?),
            None => None,
        };
        Ok(Card {
            from,
            before: match before {
                Some(Some(before)) if before == signer => Before::Same,
                Some(Some((name, _))) => Before::Other(name),
                Some(None) => Before::Unknown,
                None => Before::Nobody,
            },
            plugin: r.plugin_id.clone(),
            version: r.plugin_version.clone(),
            kind: r.plugin_kind.clone(),
            publisher: r.publisher.clone(),
            key: release.desired.publisher_public_key.clone(),
            known,
            artifact: r.artifact_digest.clone(),
            bytes,
            target,
            replaces: row.as_ref().map(|p| p.plugin_version.clone()),
            sessions: row.map_or(0, |p| p.active_session_leases as u32),
        })
    }

    /// Publisher and key of what is installed. The Machine does not say it, so
    /// only what came from the catalog or from such a question is known.
    async fn installed_by(&self, artifact: &str) -> Held<Option<(String, String)>> {
        let mut pins = self.manager.releases.iter().map(|p| &p.desired);
        if let Some(pin) = pins.find(|p| p.release.artifact_digest == artifact) {
            let key = pin.publisher_public_key.clone();
            return Ok(Some((pin.release.publisher.clone(), key)));
        }
        let (root, artifact) = (self.root.clone(), artifact.to_owned());
        off(move || root.installed_by(&artifact))
            .await
            .map_err(broken)
    }

    fn keep(&self, asked: &Asked, bytes: &[u8]) -> anyhow::Result<()> {
        // Made with the mode 0600 and never seen half written.
        let mut file = tempfile::NamedTempFile::new_in(&self.files)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(self.file(asked)?)?;
        Ok(())
    }

    /// The stored file, if it still is the one on the card.
    fn kept(&self, asked: &Asked, card: &Card) -> Held<(Release, bool)> {
        let bytes = self.file(asked).and_then(|at| Ok(fs::read(at)?));
        match bytes {
            Ok(bytes) if hash(&bytes) == card.bytes => self.check(&bytes),
            _ => no("file_lost", "the stored file is gone; ask again"),
        }
    }
}

impl Card {
    fn target_has(&self, release: &Release) -> bool {
        matches!(&self.target, InstallTarget::Installed { generation_digest, .. }
            if *generation_digest == release.desired.release.artifact_digest)
    }
}

type Answer = std::result::Result<Response, (Code, &'static str)>;

async fn cards(State(desk): State<Arc<Desk>>, Extension(caller): Extension<Caller>) -> Answer {
    let failed = (UNKNOWN, "The questions cannot be read now");
    person(caller.clone()).map_err(|code| (code, "person required"))?;
    let cards = tasks::blocking(move || -> anyhow::Result<_> {
        let mut cards = Vec::new();
        for asked in desk.root.installs_open()? {
            if asked.install.stage == Stage::Waiting
                && !asked.expired(now())
                && desk.root.owns_session(caller.clone(), &asked.session)
                && let Some(card) = &asked.install.card
            {
                cards.push(desk.drawn(&asked, card)?);
            }
        }
        Ok(InstallQuestions { cards })
    })
    .await
    .map_err(|_| failed)?
    .map_err(|_| failed)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(cards)).into_response())
}

impl Desk {
    fn drawn(&self, asked: &Asked, card: &Card) -> anyhow::Result<InstallCard> {
        let (source, address) = match &asked.install.source {
            Source::Catalog { .. } => ("catalog", String::new()),
            Source::Url(url) => ("url", url.clone()),
            Source::File(path) => ("file", plain(path)),
        };
        // The type of the contract has private rules, so it is made by them.
        let mut raw = json!({"session":asked.session,"operation":asked.operation,
            "binding":asked.binding()?,"machine":asked.install.machine,
            "title":plain(&self.root.install_title(&asked.session)?),"reason":asked.install.reason,
            "source":source,"address":address,"kind":card.kind,"plugin":card.plugin,
            "version":card.version,"publisher":card.publisher,"key":card.key,
            "known":card.known,"digest":card.artifact,"sessions":card.sessions,
            "asked_ms":asked.created,
            "until_ms":asked.created + crate::join::control::installs::LIFE_MS});
        if let Some(version) = &card.replaces {
            raw["replaces"] = json!(version);
        }
        if let Some(from) = &card.from {
            raw["fetched"] = json!(from);
        }
        match &card.before {
            Before::Nobody | Before::Same => {}
            Before::Other(name) => raw["replaces_publisher"] = json!(name),
            Before::Unknown => raw["replaces_unknown"] = json!(true),
        }
        Ok(serde_json::from_value(raw)?)
    }
}

const GONE: (Code, &str) = (STALE, "This question is closed. Nothing was installed.");
const REDRAWN: (Code, &str) = (
    STALE,
    "More sessions use the extension now. Look at the question again.",
);
const AWAY: (Code, &str) = (
    UNKNOWN,
    "The Machine is not connected. Nothing was installed. Try again later.",
);
const UNCLEAR: (Code, &str) = (
    STALE,
    "An earlier change of this extension has no known end yet. Nothing was installed. Choose Install again in a few minutes. Then it goes on, also if that end stays unknown.",
);
const OPEN_END: (Code, &str) = (
    Code::GATEWAY_TIMEOUT,
    "The Machine has not confirmed the installation. It is not sent again. See Manage extensions.",
);

async fn decide(
    State(desk): State<Arc<Desk>>,
    Extension(caller): Extension<Caller>,
    headers: HeaderMap,
    Json(answer): Json<InstallAnswer>,
) -> Response {
    // A page that leaves must not cut the command from its receipt.
    let done = tasks::spawn(desk.decided(caller, headers, answer)).await;
    match done.unwrap_or(Err(OPEN_END)) {
        Ok(()) => Code::NO_CONTENT.into_response(),
        Err((code, reason)) => (code, Json(json!({"reason":reason}))).into_response(),
    }
}

impl Desk {
    async fn decided(
        self: Arc<Self>,
        caller: Caller,
        headers: HeaderMap,
        answer: InstallAnswer,
    ) -> std::result::Result<(), (Code, &'static str)> {
        let refused = (Code::FORBIDDEN, "person required");
        person(caller.clone()).map_err(|_| refused)?;
        if self.manager.db.needs_review() {
            return Err(AWAY);
        }
        let Some(_busy) = Busy::enter(&self, &answer.session, &answer.operation) else {
            return Err((STALE, "This question is being answered."));
        };
        let (desk, ask, who) = (self.clone(), answer.clone(), caller.clone());
        let asked = off(move || {
            ensure!(desk.root.owns_session(who, &ask.session), "not the owner");
            let asked = desk.root.install_asked(&ask.session, &ask.operation)?;
            ensure!(
                asked.install.stage == Stage::Waiting && asked.binding()? == ask.binding,
                VOID
            );
            if !ask.install {
                desk.root.refuse_install(&asked, &ask.binding)?;
            }
            Ok(asked)
        })
        .await
        .map_err(|_| GONE)?;
        if !answer.install {
            return Ok(());
        }
        let auth = self.manager.auth.clone();
        let pressed = tasks::blocking(move || Pressed::by(&auth, &caller, headers))
            .await
            .map_err(|_| AWAY)?
            .map_err(|code| match code {
                Code::PRECONDITION_REQUIRED => (code, "Sign in again to install."),
                _ => refused,
            })?;
        self.install(pressed, asked, answer.binding.to_string())
            .await
    }

    async fn install(
        self: Arc<Self>,
        pressed: Pressed,
        asked: Asked,
        binding: String,
    ) -> std::result::Result<(), (Code, &'static str)> {
        let card = asked.install.card.clone().ok_or(GONE)?;
        let (desk, row, seen) = (self.clone(), asked.clone(), card.clone());
        let kept = tasks::blocking(move || desk.kept(&row, &seen))
            .await
            .map_err(|_| AWAY)?;
        let (release, known) = match kept {
            Ok(kept) => kept,
            Err((code, why)) => {
                self.end(asked, End::Not(code, why)).await;
                return Err(GONE);
            }
        };
        let machine = asked.install.machine.clone();
        let fresh = match self
            .card(
                &machine,
                &release,
                known,
                card.bytes.clone(),
                card.from.clone(),
            )
            .await
        {
            Ok(fresh) => fresh,
            Err(("unavailable", _)) => return Err(AWAY),
            Err((code, why)) => {
                self.end(asked, End::Not(code, why)).await;
                return Err(GONE);
            }
        };
        if fresh.sessions > card.sessions && fresh.target == card.target {
            let root = self.root.clone();
            let drawn = off(move || root.show_install(&asked, fresh)).await;
            return Err(if matches!(drawn, Ok(Ok(()))) {
                REDRAWN
            } else {
                GONE
            });
        }
        // Fewer sessions are no reason to ask again.
        let same = Card {
            sessions: card.sessions,
            ..fresh
        };
        if same != card {
            let why = "the extension or its publisher changed after the question; ask again";
            self.end(asked, End::Not("target_changed", why.into()))
                .await;
            return Err(GONE);
        }
        self.dispatch(pressed, asked, binding, release, card).await
    }

    /// The one place that sends an install an agent asked for.
    async fn dispatch(
        self: Arc<Self>,
        pressed: Pressed,
        asked: Asked,
        binding: String,
        release: Release,
        card: Card,
    ) -> std::result::Result<(), (Code, &'static str)> {
        let machine = asked.install.machine.clone();
        let browser = card.kind == PluginKind::MachineBrowser;
        let lease = if browser {
            BROWSER_INSTALL
        } else {
            Duration::from_secs(60)
        };
        let step = InstallStep {
            schema: 1,
            // The same question always has the same number.
            operation_id: domain_operation(&asked.session, &asked.operation).map_err(|_| AWAY)?,
            service_id: self.manager.service.clone(),
            machine_id: machine.clone(),
            plan_digest: binding.clone(),
            plugin_id: card.plugin.clone(),
            plugin_kind: card.kind.clone(),
            plugin_version: card.version.clone(),
            generation_digest: card.artifact.clone(),
            contract_fingerprint: release.desired.release.contract_fingerprint.clone(),
            envelope_digest: digest(&release.desired).map_err(|_| AWAY)?,
            expected: card.target,
            expires_at_ms: now()
                .saturating_add(lease.as_millis() as u64)
                .min(pressed.until_ms) as i64,
        };
        let request = nonce().map_err(|_| AWAY)?;
        let cmd = Cmd::InstallPluginStep {
            request_id: request.clone(),
            step: Box::new(step.clone()),
            plugin: Box::new(release.desired),
        };
        let (platform, before) = self
            .manager
            .machines
            .extension_inventory(&machine)
            .ok_or(AWAY)?;
        let (db, at) = (self.manager.db.clone(), step.clone());
        let blocked =
            off(move || db.read_with(|tx| history::held(tx, &at.machine_id, &at.plugin_id, true)));
        if blocked.await.map_err(|_| AWAY)? {
            return Err(UNCLEAR);
        }
        let (root, row, sent) = (self.root.clone(), asked.clone(), step.clone());
        let cmd = off(move || {
            root.claim_install(&binding, &row, sent, |tx| history::claim_in(tx, &cmd, None))?;
            Ok(cmd)
        })
        .await
        .map_err(|_| GONE)?;
        // From here on nothing sends it again, whatever happens.
        let manager = &self.manager;
        let guard = dispatch_guard(
            manager.auth.clone(),
            pressed.approval,
            manager.db.clone(),
            Some(platform),
        );
        let limit = if browser {
            BROWSER_INSTALL + REPLY
        } else {
            REPLY
        };
        let reply = manager
            .machines
            .extension_exchange(&machine, request, cmd, limit, guard)
            .await;
        let row = before.iter().find(|p| p.plugin_id == step.plugin_id);
        match self.settle(asked, &step, reply).await {
            Some(true) => {
                await_inventory(&manager.machines, &machine, &step.plugin_id, row).await;
                Ok(())
            }
            Some(false) => Err((
                Code::BAD_GATEWAY,
                "The Machine refused the extension. Nothing was installed.",
            )),
            None => Err(OPEN_END),
        }
    }

    /// What the Machine says of this exact step. `None` leaves it unclear.
    async fn settle(
        &self,
        mut asked: Asked,
        step: &InstallStep,
        reply: Result<Event>,
    ) -> Option<bool> {
        asked.install.stage = Stage::Sent;
        let end = self
            .manager
            .end_of(&Step::Install(Box::new(step.clone())), reply)
            .await?;
        let (told, applied) = match &end {
            Known::Applied(_) => (
                End::Installed(json!({"operation_id":step.operation_id,"phase":"installed",
                    "machine_id":step.machine_id,"plugin_id":step.plugin_id,
                    "plugin_version":step.plugin_version,
                    "generation_digest":step.generation_digest})),
                true,
            ),
            Known::Rejected(_) => {
                let why = "the Machine refused it and installed nothing";
                (End::Not("machine_refused", why.into()), false)
            }
            Known::Never => {
                let why = "it had no effect on the Machine and no longer can";
                (End::Not("no_effect", why.into()), false)
            }
        };
        // The history is looked after by itself, if it cannot be written now.
        let _ = self.manager.close(step.operation_id.clone(), end).await;
        self.end(asked, told).await;
        Some(applied)
    }

    async fn run(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        while !*stop.borrow() {
            if !self.manager.db.needs_review() {
                self.look().await;
            }
            tokio::select! {
                _ = stop.changed() => break,
                _ = clock::sleep(LOOK) => {}
            }
        }
    }

    /// Goes on with what a click, an answer or the last process left.
    async fn look(self: &Arc<Self>) {
        let desk = self.clone();
        let Ok(all) = off(move || {
            // The names first: a file that comes later has its row already.
            let files = fs::read_dir(&desk.files)?
                .take(256)
                .collect::<std::io::Result<Vec<_>>>()?;
            let all = desk.root.installs_open()?;
            let used = all
                .iter()
                .filter(|a| matches!(a.install.stage, Stage::Preparing | Stage::Waiting))
                .map(|a| desk.file(a))
                .collect::<anyhow::Result<BTreeSet<_>>>()?;
            for file in files {
                if !used.contains(&file.path())
                    && !file.file_name().as_encoded_bytes().starts_with(b".tmp")
                {
                    fs::remove_file(file.path())?;
                }
            }
            Ok(all)
        })
        .await
        else {
            return;
        };
        for asked in all {
            if let Some(_busy) = Busy::enter(self, &asked.session, &asked.operation) {
                self.look_at(asked).await;
            }
        }
    }

    async fn look_at(&self, asked: Asked) {
        // It may have moved on before this look had it alone.
        let (root, was) = (self.root.clone(), asked.clone());
        let Ok((asked, stands)) = off(move || {
            let now = root.install_asked(&was.session, &was.operation)?;
            let stands = root.install_stands(&now)?;
            Ok((now, stands))
        })
        .await
        else {
            return;
        };
        match asked.install.stage {
            Stage::Preparing => {
                let why = "the service was restarted before the question appeared; ask again";
                self.end(asked, End::Not("interrupted", why.into())).await;
            }
            Stage::Waiting if asked.expired(now()) => self.end(asked, expired()).await,
            Stage::Waiting if !stands => {
                let why = "the session was put in the Trash";
                self.end(asked, End::Not("session_changed", why.into()))
                    .await;
            }
            Stage::Waiting if !self.file(&asked).is_ok_and(|at| at.is_file()) => {
                let why = "the stored file is gone; ask again";
                self.end(asked, End::Not("file_lost", why.into())).await;
            }
            Stage::Sent => self.read_step(asked).await,
            Stage::Untold => {
                // A session that cannot take it now is told at a later look.
                let _ = self.root.tell_install(&asked).await;
            }
            Stage::Waiting | Stage::Told => {}
        }
    }

    /// Only reads what became of a step. Nothing is sent again.
    async fn read_step(&self, asked: Asked) {
        let Some(step) = asked.install.step.clone() else {
            return self.end(asked, End::Unclear).await;
        };
        let late = now().saturating_sub(step.expires_at_ms.max(0) as u64)
            > crate::join::control::installs::LIFE_MS;
        let Ok(request_id) = nonce() else { return };
        let cmd = Cmd::QueryPluginInstallStep {
            request_id: request_id.clone(),
            step: Box::new(step.clone()),
        };
        let reply = self
            .manager
            .machines
            .extension_exchange(&step.machine_id, request_id, cmd, REPLY, |_| Ok(None))
            .await;
        if self.settle(asked.clone(), &step, reply).await.is_none() && late {
            self.end(
                Asked {
                    install: asked.install.clone(),
                    ..asked
                },
                End::Unclear,
            )
            .await;
        }
    }
}

#[test]
fn a_publisher_has_one_plain_name_and_a_version_is_three_numbers() {
    for name in ["ours", "Some One", "a", "a.b-c_d", "cowboy-first-party"] {
        assert!(publisher(name), "{name}");
    }
    let long = "a".repeat(65);
    for name in [
        "",
        ".a",
        "a.",
        " a",
        "a  b",
        "a..b",
        "a. b",
        "/etc/x",
        "../up",
        "./ours",
        "a/b",
        "a\\b",
        "a\nb",
        "g\u{456}thub",
        &long,
    ] {
        assert!(!publisher(name), "{name}");
    }
    assert_eq!(folded("Cowboy First_Party"), folded("cowboy-first-party"));
    assert!(version("1.20.3"));
    for text in [
        "1",
        "1.0",
        "1.0.0-a",
        "1.0.0+a",
        "01.0.0",
        "1.0.0 on falcon? Checked",
    ] {
        assert!(!version(text), "{text}");
    }
}
