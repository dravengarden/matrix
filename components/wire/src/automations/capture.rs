//! Root-anchored safe directory capture and canonical bundle builder for
//! Automation context bundles (`docs/automations.md` §2.2).
//!
//! Uses `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_XDEV)` on
//! Linux with `O_NONBLOCK`, `S_ISREG`, and `nlink == 1` checks, enumerating
//! directly from each opened directory FD without reopening mutable pathnames.

use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::io::Read as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::spec::{AutomationSpecV1, ValidationPolicy, parse_jsonc};
use super::{
    MAX_AUTOMATION_JSONC_BYTES, MAX_CONTEXT_BUNDLE_BYTES, MAX_CONTEXT_FILES, MAX_PROMPT_FILE_BYTES,
    reject_nul_bytes, sha256_prefixed,
};

pub const MAX_WALK_DEPTH: usize = 16;
pub const MAX_WALK_ENTRIES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedContextBundle {
    pub spec: AutomationSpecV1,
    pub canonical_config_json: String,
    pub prompt_text: String,
    /// Relative path -> UTF-8 regular file content for every file in the
    /// non-`state/` context tree (`<= 512 KiB` combined).
    pub files: BTreeMap<String, String>,
    /// Relative path -> `sha256:<hex>` digest.
    pub pinned_files: BTreeMap<String, String>,
    /// Canonical bundle definition digest (`canonical_config_json` + derived `prompt_text`).
    pub definition_digest: String,
    pub context_tree_digest: String,
    pub bundle_bytes: usize,
}

/// Validate a relative path inside an automation context bundle.
pub fn valid_bundle_relative_path(rel: &str) -> bool {
    if rel.is_empty()
        || rel.len() > 256
        || rel.starts_with('/')
        || rel.ends_with('/')
        || rel.contains('\0')
        || rel.contains('\\')
    {
        return false;
    }
    let mut depth = 0usize;
    for (idx, seg) in rel.split('/').enumerate() {
        depth += 1;
        if depth > MAX_WALK_DEPTH
            || seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.starts_with('.')
        {
            return false;
        }
        if idx == 0 && seg == "state" {
            return false;
        }
    }
    true
}

/// Canonical bundle builder shared identically by local directory capture, CLI
/// `check`/`diff`, HTTP `stage`, and MCP `stage` (`docs/automations.md` §2.2).
///
/// Always derives `prompt_text` directly from `files[spec.prompt.file]` so no
/// caller can supply an unapproved divergent prompt.
pub fn build_canonical_bundle(
    files: BTreeMap<String, String>,
    policy: ValidationPolicy,
) -> Result<CapturedContextBundle> {
    ensure!(
        files.len() <= MAX_CONTEXT_FILES,
        "automation context tree exceeds maximum {MAX_CONTEXT_FILES} files"
    );
    let mut bundle_bytes = 0usize;
    for (rel, content) in &files {
        ensure!(
            valid_bundle_relative_path(rel),
            "invalid automation bundle file path `{rel}`"
        );
        reject_nul_bytes(rel, content)?;
        bundle_bytes = bundle_bytes.saturating_add(content.len());
        ensure!(
            bundle_bytes <= MAX_CONTEXT_BUNDLE_BYTES,
            "automation context bundle exceeds maximum {MAX_CONTEXT_BUNDLE_BYTES} bytes"
        );
    }

    let raw_jsonc = files
        .get("automation.jsonc")
        .context("automation bundle is missing required `automation.jsonc`")?;
    ensure!(
        raw_jsonc.len() <= MAX_AUTOMATION_JSONC_BYTES,
        "automation.jsonc exceeds {MAX_AUTOMATION_JSONC_BYTES} bytes"
    );
    let spec = parse_jsonc(raw_jsonc)?;
    let diags = spec.validate(policy);
    if !diags.is_empty() {
        let summary = diags
            .iter()
            .map(|d| format!("{}: {} ({})", d.key, d.message, d.code))
            .collect::<Vec<_>>()
            .join("; ");
        bail!("automation.jsonc validation failed: {summary}");
    }
    let prompt_text = files
        .get(&spec.prompt.file)
        .with_context(|| format!("missing declared prompt file `{}`", spec.prompt.file))?
        .clone();
    ensure!(
        prompt_text.len() <= MAX_PROMPT_FILE_BYTES,
        "prompt file `{}` exceeds {MAX_PROMPT_FILE_BYTES} bytes",
        spec.prompt.file
    );
    if let Some(pf) = &spec.preflight
        && pf.enabled
    {
        ensure!(
            files.contains_key(&pf.script),
            "missing declared preflight script `{}` inside context directory",
            pf.script
        );
    }

    let canonical_config_json = serde_json::to_string(&spec)?;
    let mut def_hasher = Sha256::new();
    def_hasher.update(b"cowboy.automation.def.v1\0");
    def_hasher.update(canonical_config_json.as_bytes());
    def_hasher.update(b"\0");
    def_hasher.update(prompt_text.as_bytes());
    let definition_digest = format_sha256(&def_hasher.finalize());

    let mut pinned_files = BTreeMap::new();
    let mut tree_hasher = Sha256::new();
    tree_hasher.update(b"cowboy.automation.tree.v1\0");
    for (rel, content) in &files {
        let digest = sha256_prefixed(content.as_bytes());
        tree_hasher.update(rel.as_bytes());
        tree_hasher.update(b"\0");
        tree_hasher.update(digest.as_bytes());
        tree_hasher.update(b"\n");
        pinned_files.insert(rel.clone(), digest);
    }
    let context_tree_digest = format_sha256(&tree_hasher.finalize());

    Ok(CapturedContextBundle {
        spec,
        canonical_config_json,
        prompt_text,
        files,
        pinned_files,
        definition_digest,
        context_tree_digest,
        bundle_bytes,
    })
}

/// Capture and validate an automation context directory anchored strictly
/// beneath an authorized enrolled root directory FD.
pub fn capture_context_dir_under(
    enrolled_root: &Path,
    rel_subdir: &Path,
    policy: ValidationPolicy,
) -> Result<CapturedContextBundle> {
    let files = read_regular_tree_under(enrolled_root, rel_subdir)?;
    build_canonical_bundle(files, policy)
}

/// Capture and validate a local automation context directory without following
/// any symlinks or reopening pathnames during traversal.
pub fn capture_context_dir(dir: &Path, policy: ValidationPolicy) -> Result<CapturedContextBundle> {
    let files = read_regular_tree_confined(dir)?;
    build_canonical_bundle(files, policy)
}

fn format_sha256(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(7 + bytes.len() * 2);
    out.push_str("sha256:");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(target_os = "linux")]
fn open_dir_no_symlinks(path: &Path) -> Result<rustix::fd::OwnedFd> {
    use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, fstat, open, openat2};

    let fd = if path.is_absolute() {
        let rel = path.strip_prefix("/").unwrap_or(path);
        let slash = open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("opening filesystem root")?;
        if rel.as_os_str().is_empty() {
            slash
        } else {
            openat2(
                &slash,
                rel,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
            )
            .with_context(|| {
                format!(
                    "confined open of automation directory {} failed (symlinked ancestor or escape rejected)",
                    path.display()
                )
            })?
        }
    } else {
        openat2(
            CWD,
            path,
            OFlags::RDONLY
                | OFlags::DIRECTORY
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .with_context(|| {
            format!(
                "confined open of automation directory {} failed (symlinked ancestor rejected)",
                path.display()
            )
        })?
    };
    let meta = fstat(&fd).context("fstat automation root")?;
    ensure!(
        (meta.st_mode & libc::S_IFMT) == libc::S_IFDIR,
        "automation root is not a directory"
    );
    Ok(fd)
}

#[cfg(target_os = "linux")]
pub fn read_regular_tree_under(
    enrolled_root: &Path,
    rel_subdir: &Path,
) -> Result<BTreeMap<String, String>> {
    use rustix::fs::{Mode, OFlags, ResolveFlags, fstat, openat2};

    let anchor_fd = open_dir_no_symlinks(enrolled_root)?;
    let root_fd = if rel_subdir.as_os_str().is_empty() || rel_subdir == Path::new(".") {
        anchor_fd
    } else {
        ensure!(
            !rel_subdir.is_absolute(),
            "relative automation subdir must not be absolute"
        );
        let fd = openat2(
            &anchor_fd,
            rel_subdir,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        )
        .with_context(|| {
            format!(
                "confined open of `{}` beneath `{}` failed (symlink, mount crossing, or escape rejected)",
                rel_subdir.display(),
                enrolled_root.display()
            )
        })?;
        let meta = fstat(&fd).context("fstat automation subdir")?;
        ensure!(
            (meta.st_mode & libc::S_IFMT) == libc::S_IFDIR,
            "automation target is not a directory"
        );
        fd
    };
    walk_directory_fd(root_fd)
}

#[cfg(target_os = "linux")]
fn read_regular_tree_confined(root: &Path) -> Result<BTreeMap<String, String>> {
    let root_fd = open_dir_no_symlinks(root)?;
    walk_directory_fd(root_fd)
}

#[cfg(target_os = "linux")]
fn walk_directory_fd(root_fd: rustix::fd::OwnedFd) -> Result<BTreeMap<String, String>> {
    use rustix::fs::{Dir, Mode, OFlags, ResolveFlags, fstat, openat2};

    let mut out = BTreeMap::new();
    let mut total_bytes = 0usize;
    let mut walked_entries = 0usize;
    let mut stack: Vec<(String, usize, rustix::fd::OwnedFd)> = vec![(String::new(), 0, root_fd)];

    while let Some((prefix, depth, cur_fd)) = stack.pop() {
        ensure!(
            depth <= MAX_WALK_DEPTH,
            "automation context directory nesting exceeds maximum depth {MAX_WALK_DEPTH}"
        );
        let mut names: Vec<String> = Vec::new();
        {
            let mut dir = Dir::read_from(&cur_fd)
                .with_context(|| format!("reading directory FD for `{prefix}`"))?;
            for entry in &mut dir {
                let entry = entry.with_context(|| format!("iterating directory `{prefix}`"))?;
                let bytes = entry.file_name().to_bytes();
                if bytes == b"." || bytes == b".." {
                    continue;
                }
                walked_entries = walked_entries.saturating_add(1);
                ensure!(
                    walked_entries <= MAX_WALK_ENTRIES,
                    "automation directory traversal exceeds maximum {MAX_WALK_ENTRIES} entries"
                );
                let name = std::str::from_utf8(bytes)
                    .map_err(|_| anyhow::anyhow!("non-UTF-8 file name in automation directory"))?
                    .to_owned();
                if prefix.is_empty() && name == "state" {
                    // Mutable state directory is excluded from approval capture.
                    continue;
                }
                if name.starts_with('.') {
                    continue;
                }
                names.push(name);
            }
        }
        names.sort();
        for name in names {
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let fd = openat2(
                &cur_fd,
                name.as_str(),
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
                ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
            )
            .with_context(|| {
                format!(
                    "confined open of `{rel}` failed (symlink, mount crossing, or escape rejected)"
                )
            })?;
            let meta = fstat(&fd).with_context(|| format!("fstat `{rel}`"))?;
            let kind = meta.st_mode & libc::S_IFMT;
            if kind == libc::S_IFDIR {
                ensure!(
                    depth < MAX_WALK_DEPTH,
                    "automation context directory nesting exceeds maximum depth {MAX_WALK_DEPTH}"
                );
                stack.push((rel, depth + 1, fd));
                continue;
            }
            ensure!(
                kind == libc::S_IFREG,
                "non-regular file `{rel}` rejected in automation context directory"
            );
            ensure!(
                meta.st_nlink == 1,
                "hard-linked file `{rel}` (nlink={}) rejected in automation context directory",
                meta.st_nlink
            );
            ensure!(
                out.len() < MAX_CONTEXT_FILES,
                "automation context tree exceeds maximum {MAX_CONTEXT_FILES} files"
            );
            let remaining = MAX_CONTEXT_BUNDLE_BYTES.saturating_sub(total_bytes);
            let mut file = std::fs::File::from(fd);
            let mut buf = Vec::new();
            let read_cap = u64::try_from(remaining.saturating_add(1)).unwrap_or(u64::MAX);
            file.by_ref()
                .take(read_cap)
                .read_to_end(&mut buf)
                .with_context(|| format!("reading `{rel}`"))?;
            ensure!(
                buf.len() <= remaining,
                "automation context bundle exceeds maximum {MAX_CONTEXT_BUNDLE_BYTES} bytes"
            );
            ensure!(
                !buf.contains(&0),
                "file `{rel}` contains forbidden NUL byte"
            );
            let text = String::from_utf8(buf)
                .with_context(|| format!("file `{rel}` must be valid UTF-8"))?;
            total_bytes = total_bytes.saturating_add(text.len());
            out.insert(rel, text);
        }
    }
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
pub fn read_regular_tree_under(
    _enrolled_root: &Path,
    _rel_subdir: &Path,
) -> Result<BTreeMap<String, String>> {
    bail!("confined openat2 automation capture requires Linux (docs/automations.md §2.2)")
}

#[cfg(not(target_os = "linux"))]
fn read_regular_tree_confined(_root: &Path) -> Result<BTreeMap<String, String>> {
    bail!("confined openat2 automation capture requires Linux (docs/automations.md §2.2)")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::automations::spec::starter_template;

    #[test]
    fn capture_bundles_valid_dir_excludes_state_and_rejects_symlinks_and_hardlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (rel, content) in starter_template("repo-audit", "weekly-audit", "hawk").unwrap() {
            std::fs::write(dir.path().join(rel), content).unwrap();
        }
        std::fs::create_dir(dir.path().join("state")).unwrap();
        std::fs::write(dir.path().join("state/seen.json"), r#"{"a":1}"#).unwrap();

        let bundle = capture_context_dir(dir.path(), ValidationPolicy::default()).expect("capture");
        assert!(bundle.files.contains_key("automation.jsonc"));
        assert!(bundle.files.contains_key("PROMPT.md"));
        assert!(!bundle.files.contains_key("state/seen.json"));
        assert!(bundle.definition_digest.starts_with("sha256:"));
        assert!(bundle.context_tree_digest.starts_with("sha256:"));

        // Canonical builder matches capture byte-for-byte.
        let rebuilt =
            build_canonical_bundle(bundle.files.clone(), ValidationPolicy::default()).unwrap();
        assert_eq!(rebuilt.definition_digest, bundle.definition_digest);
        assert_eq!(rebuilt.context_tree_digest, bundle.context_tree_digest);

        // Symlink inside context dir must fail closed.
        std::os::unix::fs::symlink("/etc/hostname", dir.path().join("leak.txt")).unwrap();
        assert!(capture_context_dir(dir.path(), ValidationPolicy::default()).is_err());
        std::fs::remove_file(dir.path().join("leak.txt")).unwrap();

        // Hard-linked regular file (nlink > 1) must fail closed.
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::hard_link(outside.path(), dir.path().join("hardlink.txt")).unwrap();
        assert!(capture_context_dir(dir.path(), ValidationPolicy::default()).is_err());
    }

    #[test]
    fn capture_rejects_symlinked_ancestor_and_under_root_escape() {
        let base = tempfile::tempdir().expect("tempdir");
        let real_auto = base.path().join("real");
        std::fs::create_dir(&real_auto).unwrap();
        for (rel, content) in starter_template("daily-briefing", "daily", "hawk").unwrap() {
            std::fs::write(real_auto.join(rel), content).unwrap();
        }
        let link = base.path().join("link-auto");
        std::os::unix::fs::symlink(&real_auto, &link).unwrap();

        // Direct symlinked path rejected.
        assert!(capture_context_dir(&link, ValidationPolicy::default()).is_err());
        // Anchored under root with symlinked subdir rejected.
        assert!(
            capture_context_dir_under(
                base.path(),
                Path::new("link-auto"),
                ValidationPolicy::default()
            )
            .is_err()
        );
        // Anchored under root with parent traversal rejected.
        assert!(
            capture_context_dir_under(
                &real_auto,
                Path::new("../real"),
                ValidationPolicy::default()
            )
            .is_err()
        );
        // Valid relative subdir under enrolled root succeeds.
        assert!(
            capture_context_dir_under(base.path(), Path::new("real"), ValidationPolicy::default())
                .is_ok()
        );
    }

    #[test]
    fn build_canonical_bundle_rejects_oversized_jsonc_and_nul_bytes() {
        let mut files = BTreeMap::new();
        files.insert(
            "automation.jsonc".to_owned(),
            " ".repeat(MAX_AUTOMATION_JSONC_BYTES + 1),
        );
        files.insert("PROMPT.md".to_owned(), "hello".to_owned());
        assert!(build_canonical_bundle(files, ValidationPolicy::default()).is_err());

        let mut nul_files = BTreeMap::new();
        for (rel, content) in starter_template("daily-briefing", "daily", "hawk").unwrap() {
            nul_files.insert(rel.to_owned(), content);
        }
        nul_files.insert("PROMPT.md".to_owned(), "hello\0world".to_owned());
        assert!(build_canonical_bundle(nul_files, ValidationPolicy::default()).is_err());
    }
}
