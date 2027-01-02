//! Git as a reader of one checkout. It runs under a private directory with an
//! empty configuration, so nothing a repository names can start a program: no
//! hook, filter, external diff, text conversion, monitor or transport.
use clock::Instant;
use std::{
    fs,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use tempfile::TempDir;

use crate::place::SLOW;

pub const NO_GIT: &str = "no repository here";
const SNAPSHOT_TEMP: &str = "tmp_obj_matrix_";
const RANDOM: usize = 16;
const BROKEN: &str = "the repository cannot be read";
const PATIENCE: Duration = Duration::from_secs(6);
const SETTINGS: [&str; 7] = [
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "core.hooksPath=/dev/null",
    "core.attributesFile=/dev/null",
    "core.excludesFile=/dev/null",
    "core.bigFileThreshold=2m",
    "diff.renameLimit=400",
];

pub struct Repository {
    root: PathBuf,
    top: PathBuf,
    /// The state of this checkout, and what all checkouts share.
    own: PathBuf,
    common: PathBuf,
    until: Instant,
    private: TempDir,
}

pub struct Output {
    pub data: Vec<u8>,
    pub cut: bool,
}

impl Repository {
    /// The repository a checkout belongs to. Its top is the checkout or a
    /// directory above it, still below a given one.
    pub fn of(root: &Path, roots: &[PathBuf]) -> Result<Self> {
        let given: Vec<_> = (roots.iter())
            .filter_map(|r| r.canonicalize().ok())
            .collect();
        let top = root
            .ancestors()
            .take_while(|at| (given.iter()).any(|g| at.starts_with(g) && *at != g.as_path()))
            .find(|at| at.join(".git").symlink_metadata().is_ok())
            .context(NO_GIT)?;
        let link = top.join(".git");
        let kind = link.symlink_metadata()?.file_type();
        let (own, common) = if kind.is_dir() {
            let own = link.canonicalize()?;
            ensure!(own.join("commondir").symlink_metadata().is_err(), NO_GIT);
            (own.clone(), own)
        } else {
            ensure!(kind.is_file(), NO_GIT);
            let own = named(&link, "gitdir: ").context(NO_GIT)?;
            let common = named(&own.join("commondir"), "").context(NO_GIT)?;
            // Only a checkout which its repository knows under this place.
            let back = named(&own.join("gitdir"), "").context(NO_GIT)?;
            let known = own.parent() == Some(&common.join("worktrees"));
            ensure!(known && back == link, NO_GIT);
            (own, common)
        };
        let private = tempfile::Builder::new()
            .prefix("matrix-files-")
            .tempdir()
            .context(BROKEN)?;
        let mut git = Self {
            root: root.to_owned(),
            top: top.to_owned(),
            own,
            common,
            until: Instant::now() + PATIENCE,
            private,
        };
        git.prepare().context(BROKEN)?;
        Ok(git)
    }

    fn prepare(&mut self) -> Result<()> {
        let at = self.private.path();
        fs::create_dir(at.join("refs"))?;
        fs::write(at.join("HEAD"), "ref: refs/heads/none\n")?;
        let format = self.real(&["rev-parse", "--show-object-format"])?;
        let extra = match format.as_str() {
            "sha1" => "",
            "sha256" => "[extensions]\n\tobjectformat = sha256\n",
            _ => anyhow::bail!(BROKEN),
        };
        let version = u8::from(!extra.is_empty());
        let text =
            format!("[core]\n\trepositoryformatversion = {version}\n\tbare = false\n{extra}");
        fs::write(at.join("config"), text)?;
        Ok(())
    }

    /// The last commit, or the empty tree before the first one.
    pub fn head(&self) -> Result<String> {
        match self.commit("HEAD") {
            Some(head) => Ok(head),
            None => {
                let empty = self.run(&["hash-object", "-t", "tree", "--stdin"], b"", 200)?;
                Ok(std::str::from_utf8(&empty.data)?.trim().to_owned())
            }
        }
    }

    /// Where the session of this checkout started. The Machine records it when
    /// it fetched the commit. For any other the log of the checkout names it.
    pub fn base(&self) -> Option<String> {
        let name = self.top.file_name()?.to_str()?;
        ["matrix", "cowboy"]
            .iter()
            .find_map(|space| self.commit(&format!("refs/{space}/session-bases/{name}")))
            .or_else(|| self.commit(&self.made()?))
    }

    /// The commit the checkout was made at: its first log line comes from none.
    fn made(&self) -> Option<String> {
        let log = self.own.join("logs/HEAD");
        if self.own == self.common || !log.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let mut line = String::new();
        (fs::File::open(log)
            .ok()?
            .take(200)
            .read_to_string(&mut line))
        .ok()?;
        let mut words = line.split(' ');
        let none = words.next()?.bytes().all(|b| b == b'0');
        let made = words.next()?;
        (none && made.bytes().all(|b| b.is_ascii_hexdigit())).then(|| made.to_owned())
    }

    pub fn branch(&self) -> Result<Option<String>> {
        let name = self.real(&["rev-parse", "--symbolic-full-name", "HEAD"])?;
        Ok(name.strip_prefix("refs/heads/").map(str::to_owned))
    }

    pub fn commit(&self, name: &str) -> Option<String> {
        let name = format!("{name}^{{commit}}");
        self.real(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &name,
        ])
        .ok()
        .filter(|id| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    /// Read metadata only. The caller limits the result to the person's
    /// registered checkouts, including a second check at the service.
    pub fn worktrees(&self) -> Result<String> {
        let mut command = plain();
        command
            .env("GIT_DIR", &self.own)
            .env("GIT_COMMON_DIR", &self.common)
            .current_dir(&self.root);
        for setting in SETTINGS {
            command.args(["-c", setting]);
        }
        command.args(["worktree", "list", "--porcelain", "-z"]);
        let output = finish(command, b"", 1024 * 1024, self.until, &[0])?;
        ensure!(!output.cut, BROKEN);
        Ok(String::from_utf8(output.data)?)
    }

    /// A name of the real repository. This uses only `rev-parse`, which
    /// starts no program and reads no file of the checkout.
    fn real(&self, arguments: &[&str]) -> Result<String> {
        let mut command = plain();
        command
            .env("GIT_DIR", &self.own)
            .env("GIT_COMMON_DIR", &self.common)
            .current_dir(&self.root)
            .args(arguments);
        let output = finish(command, b"", 1024, self.until, &[0])?;
        Ok(std::str::from_utf8(&output.data)?.trim_end().to_owned())
    }

    pub fn run(&self, arguments: &[&str], input: &[u8], limit: usize) -> Result<Output> {
        // 1 is "different" for two files, and "none" for ignored names.
        finish(self.reader(arguments), input, limit, self.until, &[0, 1])
    }

    fn reader(&self, arguments: &[&str]) -> Command {
        let mut command = plain();
        command
            .env("GIT_DIR", self.private.path())
            .env("GIT_OBJECT_DIRECTORY", self.common.join("objects"))
            .env("GIT_INDEX_FILE", self.own.join("index"))
            .env("GIT_WORK_TREE", &self.top)
            .current_dir(&self.root);
        for setting in SETTINGS {
            command.args(["-c", setting]);
        }
        // It takes names only as they are and refuses the general setting.
        if arguments.first() == Some(&"check-ignore") {
            command.env_remove("GIT_LITERAL_PATHSPECS");
        }
        command.args(arguments);
        command
    }
}

fn plain() -> Command {
    // The unit installs the same filtered Git as the workspace preparer.
    // A missing sibling disables reads instead of falling back to PATH.
    #[cfg(not(test))]
    let mut command = Command::new(
        std::env::current_exe()
            .map(|path| path.with_file_name("matrix-checkout-git"))
            .unwrap_or_default(),
    );
    #[cfg(test)]
    let mut command = Command::new("git");
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    for (name, value) in [
        ("LC_ALL", "C"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_ATTR_NOSYSTEM", "1"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_NO_LAZY_FETCH", "1"),
        ("GIT_NO_REPLACE_OBJECTS", "1"),
        ("GIT_ALLOW_PROTOCOL", ""),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_LITERAL_PATHSPECS", "1"),
    ] {
        command.env(name, value);
    }
    command.arg("--no-pager");
    command
}

/// The real path a small file of Git names.
fn named(file: &Path, before: &str) -> Option<PathBuf> {
    let data = file.symlink_metadata().ok()?;
    if !data.is_file() || data.len() > 8192 {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    let name = Path::new(text.strip_prefix(before)?.trim_end_matches('\n'));
    let path = file.parent()?.join(name);
    // Real, so that two names of one place compare equal.
    path.canonicalize().ok()
}

fn finish(
    mut command: Command,
    input: &[u8],
    limit: usize,
    until: Instant,
    fine: &[i32],
) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context(BROKEN)?;
    let (mut to, from) = (child.stdin.take(), child.stdout.take());
    let (input, from) = (input.to_owned(), from.context(BROKEN)?);
    std::thread::spawn(move || to.take().map(|mut to| to.write_all(&input)));
    // The pipe closes with the thread, which also ends a Git that writes on.
    let reader = std::thread::spawn(move || {
        let mut data = Vec::new();
        from.take(limit as u64 + 1)
            .read_to_end(&mut data)
            .map(|_| data)
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        clock::block(Duration::from_millis(3));
    };
    let status = status.context(SLOW)?;
    let mut data = reader.join().map_err(|_| anyhow::anyhow!(BROKEN))??;
    let cut = data.len() > limit;
    data.truncate(limit);
    ensure!(
        cut || status.code().is_some_and(|code| fine.contains(&code)),
        BROKEN
    );
    Ok(Output { data, cut })
}

// Create loose objects in a private directory first. The read-only alternate
// supplies existing trees. No operation uses the person's index or refs.
impl Repository {
    pub fn staging(&self, source: &Path) -> Result<()> {
        ensure!(
            self.top == self.root && self.own != self.common && self.common == source.join(".git"),
            BROKEN
        );
        let objects = self.common.join("objects");
        ensure!(
            objects.canonicalize()? == objects
                && !objects.as_os_str().as_encoded_bytes().contains(&b':'),
            BROKEN
        );
        fs::create_dir(self.private.path().join("objects"))?;
        Ok(())
    }

    pub fn stage(&self, args: &[&str], input: &[u8]) -> Result<String> {
        let mut cmd = self.reader(args);
        cmd.env("GIT_OBJECT_DIRECTORY", self.private.path().join("objects"))
            .env(
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                self.common.join("objects"),
            )
            .env("GIT_INDEX_FILE", self.private.path().join("index"))
            .env("GIT_AUTHOR_NAME", "Review")
            .env("GIT_COMMITTER_NAME", "Review")
            .env("GIT_AUTHOR_EMAIL", "review@example.invalid")
            .env("GIT_COMMITTER_EMAIL", "review@example.invalid")
            .env("GIT_AUTHOR_DATE", "@1000000000 +0000")
            .env("GIT_COMMITTER_DATE", "@1000000000 +0000");
        let output = finish(cmd, input, 128, self.until, &[0])?;
        ensure!(!output.cut, BROKEN);
        let id = std::str::from_utf8(&output.data)?.trim();
        ensure!(
            matches!(id.len(), 40 | 64) && id.bytes().all(|c| c.is_ascii_hexdigit()),
            BROKEN
        );
        Ok(id.to_owned())
    }

    pub fn publish(&self) -> Result<()> {
        use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
        use std::os::fd::AsRawFd as _;
        let objects = openat2(
            rustix::fs::CWD,
            self.common.join("objects"),
            OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?;
        // Publish from one directory on the object store's filesystem. A kill
        // releases this advisory lock, so a later snapshot can remove our
        // unfinished files without racing a live publisher or touching Git's.
        let objects = fs::File::from(objects);
        objects
            .try_lock()
            .context("another snapshot is being published")?;
        let staging = PathBuf::from(format!("/proc/self/fd/{}", objects.as_raw_fd()));
        for entry in fs::read_dir(&staging)? {
            ensure!(Instant::now() < self.until, SLOW);
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_prefix(SNAPSHOT_TEMP))
                .is_some_and(|suffix| {
                    suffix.len() == RANDOM && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
                })
                && entry.file_type()?.is_file()
            {
                fs::remove_file(entry.path())?;
            }
        }
        let mut bytes = 0;
        for dir in fs::read_dir(self.private.path().join("objects"))? {
            let dir = dir?;
            let name = dir.file_name();
            ensure!(name.len() == 2, BROKEN);
            let _ = rustix::fs::mkdirat(&objects, &name, Mode::from_raw_mode(0o755));
            let fan = openat2(
                &objects,
                &name,
                OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
            )?;
            let dst = PathBuf::from(format!("/proc/self/fd/{}", fan.as_raw_fd()));
            for entry in fs::read_dir(dir.path())? {
                ensure!(Instant::now() < self.until, SLOW);
                let entry = entry?;
                bytes += entry.metadata()?.len();
                ensure!(bytes <= 8 * 1024 * 1024, SLOW);
                let mut file = tempfile::Builder::new()
                    .prefix(SNAPSHOT_TEMP)
                    .rand_bytes(RANDOM)
                    .tempfile_in(&staging)?;
                std::io::copy(&mut fs::File::open(entry.path())?, &mut file)?;
                #[cfg(test)]
                if let Some(root) = std::env::var_os("SNAPSHOT_TEST_EXIT_AT")
                    && self.common.starts_with(root)
                {
                    // Exit without unwinding, while the partial file and lock exist.
                    std::process::exit(75);
                }
                if let Err(e) = file.persist_noclobber(dst.join(entry.file_name())) {
                    ensure!(e.error.kind() == std::io::ErrorKind::AlreadyExists, BROKEN);
                }
            }
        }
        Ok(())
    }
}
