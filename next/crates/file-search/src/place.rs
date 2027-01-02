//! Which names of a checkout may be shown, and how one of them is opened.
//! The rules are those of the search: ignored and hidden files stay out and
//! links are not followed. The content of a file named like a secret stays
//! closed also when the project keeps it.
use clock::Instant;
use std::{
    collections::BTreeSet,
    fs::File,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context as _, Result, ensure};
use ignore::WalkBuilder;
use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
use std::os::unix::fs::MetadataExt as _;

use crate::search::{NAME_BYTES, WALK};

pub const ABSENT: &str = "no such file here";
pub const CLOSED: &str = "a file named like a secret stays closed";
pub const SLOW: &str = "too much to read";

/// A path as the search writes it.
pub fn plain(path: &str) -> bool {
    path.len() <= NAME_BYTES
        && !path.chars().any(char::is_control)
        && !path.contains("//")
        && !path.ends_with('/')
        && !path.starts_with("./")
        && !path.contains("/./")
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The files and directories among `wanted` which the search could show, or
/// all direct children of a wanted directory too. One walk along their paths.
pub fn shown(
    root: &Path,
    wanted: &BTreeSet<PathBuf>,
    children: bool,
) -> Result<Vec<(PathBuf, bool)>> {
    let mut along: BTreeSet<PathBuf> = BTreeSet::new();
    for path in wanted {
        along.extend(path.ancestors().map(|part| root.join(part)));
    }
    let deep = wanted.iter().map(|path| path.components().count()).max();
    let parents: Option<BTreeSet<PathBuf>> =
        children.then(|| wanted.iter().map(|path| root.join(path)).collect());
    let until = Instant::now() + WALK;
    let mut found = Vec::new();
    for entry in WalkBuilder::new(root)
        .parents(true)
        .max_depth(Some(deep.unwrap_or(0) + usize::from(children)))
        .filter_entry(move |entry| {
            along.contains(entry.path())
                || (parents.as_ref())
                    .zip(entry.path().parent())
                    .is_some_and(|(parents, parent)| parents.contains(parent))
        })
        .build()
    {
        ensure!(Instant::now() < until, SLOW);
        let Ok(entry) = entry else { continue };
        let Some(kind) = entry.file_type().filter(|k| k.is_file() || k.is_dir()) else {
            continue;
        };
        let path = entry.path().strip_prefix(root)?.to_owned();
        let within = children && path.parent().is_some_and(|up| wanted.contains(up));
        if (within || wanted.contains(&path)) && path.to_str().is_some_and(plain) {
            found.push((path, kind.is_dir()));
        }
    }
    Ok(found)
}

/// Words that name a secret when no program text carries them.
pub fn secret(path: &str) -> bool {
    path.split('/').any(|name| {
        let name = name.to_ascii_lowercase();
        let (stem, kind) = name.rsplit_once('.').unwrap_or((&name, ""));
        let private = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
            .iter()
            .any(|key| name.starts_with(key));
        (private && kind != "pub")
            || matches!(
                kind,
                "pem"
                    | "key"
                    | "p8"
                    | "p12"
                    | "pfx"
                    | "ppk"
                    | "jks"
                    | "keystore"
                    | "kdbx"
                    | "gpg"
                    | "age"
                    | "env"
                    | "tfstate"
                    | "tfvars"
            )
            || (matches!(
                kind,
                "" | "json"
                    | "yaml"
                    | "yml"
                    | "toml"
                    | "ini"
                    | "txt"
                    | "conf"
                    | "cfg"
                    | "properties"
                    | "xml"
                    | "csv"
            ) && [
                "credential",
                "secret",
                "password",
                "passwd",
                "service-account",
                "service_account",
                "private-key",
                "private_key",
                "api-key",
                "api_key",
                "htpasswd",
                "netrc",
            ]
            .iter()
            .any(|word| stem.contains(word)))
    })
}

/// A regular file with one name, reached without any link.
pub fn open(root: &Path, path: &str) -> Result<File> {
    ensure!(!path.is_empty() && plain(path), ABSENT);
    ensure!(!secret(path), CLOSED);
    let wanted = BTreeSet::from([PathBuf::from(path)]);
    let shown = shown(root, &wanted, false)?;
    ensure!(shown.iter().any(|(_, directory)| !directory), ABSENT);
    let top = File::open(root).context(ABSENT)?;
    let file: File = openat2(
        &top,
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS,
    )
    .map_err(|_| anyhow::anyhow!(ABSENT))?
    .into();
    let data = file.metadata().map_err(|_| anyhow::anyhow!(ABSENT))?;
    ensure!(data.is_file() && data.nlink() == 1, ABSENT);
    Ok(file)
}
