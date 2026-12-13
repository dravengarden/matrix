//! The ledger owns active.jsonl. Hand only settled generations to Clio.
use super::*;

pub(super) fn numbered_active(name: &str) -> Option<u64> {
    number(name.strip_prefix("active-")?.strip_suffix(".jsonl")?)
}

fn number(digits: &str) -> Option<u64> {
    (digits.len() == 20 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())?
}

fn generation(name: &str) -> Option<u64> {
    let stem = name
        .strip_prefix("seg-")
        .or_else(|| name.strip_prefix("active-"))?;
    for suffix in [".jsonl", ".jsonl.len", ".jsonl.zst", ".idx.json"] {
        if let Some(digits) = stem.strip_suffix(suffix) {
            return number(digits);
        }
    }
    None
}

fn inventory(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for (index, entry) in fs::read_dir(dir)?.enumerate() {
        anyhow::ensure!(index < READ_INVENTORY, "UI log inventory exceeds bounds");
        if let Ok(name) = entry?.file_name().into_string() {
            names.push(name);
        }
    }
    Ok(names)
}

// A numbered raw file and its compressed replacement have one eviction identity.
pub(super) fn retained_segment_names(dir: &Path) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for name in inventory(dir)? {
        if let Some(n) = numbered_active(&name) {
            names.insert(format!("seg-{n:020}.jsonl"));
        } else if name.starts_with("seg-") {
            let plain = name.strip_suffix(".zst").unwrap_or(&name);
            if plain.ends_with(".jsonl") {
                names.insert(plain.into());
            }
        }
    }
    Ok(names)
}

pub(super) fn seal_active(dir: &Path, policy: &UiLogPolicy) -> Result<()> {
    let active = dir.join("active.jsonl");
    let Some(meta) = metadata_if_present(&active)? else {
        return Ok(());
    };
    if meta.len() == 0
        || (meta.len() < policy.segment_bytes
            && file_age(&meta)? < Duration::from_secs(policy.rotate_seconds))
    {
        return Ok(());
    }
    // Clio 0.3 reads active.jsonl but will not maintain a directory containing
    // it. A numbered raw generation is readable even without the CLI or after
    // a crash between the atomic rename and compression.
    let next = inventory(dir)?
        .iter()
        .filter_map(|name| generation(name))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("UI log generation overflow"))?;
    fs::rename(active, dir.join(format!("active-{next:020}.jsonl")))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn maintain_store(dir: &Path, policy: &UiLogPolicy) -> bool {
    seal_active(dir, policy).is_ok() && maintain_sealed(dir, policy)
}

pub(super) fn maintain_sealed(dir: &Path, policy: &UiLogPolicy) -> bool {
    if dir.join("active.jsonl").exists() {
        return prune_numbered(dir, policy).is_ok();
    }
    let output = Command::new("clio")
        .arg("maintain")
        .arg("--force-rotate")
        .arg("--dir")
        .arg(dir)
        .arg("--retain")
        .arg(format!("{}s", policy.retain_seconds))
        .arg("--rotate")
        .arg(format!("{}s", policy.rotate_seconds))
        .arg("--segment-bytes")
        .arg(policy.segment_bytes.to_string())
        .arg("--max-bytes")
        .arg(policy.max_bytes.to_string())
        .output();
    output.is_ok_and(|out| out.status.success()) || prune_numbered(dir, policy).is_ok()
}

// Without Clio, retain numbered files in generation order. Never mutate the
// old active.prev.jsonl or unrecognized files in an existing directory.
pub(super) fn prune_numbered(dir: &Path, policy: &UiLogPolicy) -> Result<()> {
    let mut bytes = metadata_if_present(&dir.join("active.jsonl"))?.map_or(0, |m| m.len());
    let mut segments = Vec::new();
    for name in inventory(dir)? {
        let Some(n) = generation(&name) else { continue };
        if numbered_active(&name).is_none()
            && !(name.starts_with("seg-") && name.ends_with(".jsonl.zst"))
        {
            continue;
        }
        let path = dir.join(name);
        if let Some(meta) = metadata_if_present(&path)? {
            bytes = bytes.saturating_add(meta.len());
            segments.push((n, path, meta));
        }
    }
    segments.sort_by_key(|(n, _, _)| *n);
    for (n, path, meta) in segments {
        if bytes > policy.max_bytes
            || file_age(&meta)? >= Duration::from_secs(policy.retain_seconds)
        {
            let sidecar = if path.extension().is_some_and(|ext| ext == "zst") {
                dir.join(format!("seg-{n:020}.idx.json"))
            } else {
                dir.join(format!("active-{n:020}.jsonl.len"))
            };
            fs::remove_file(path)?;
            bytes = bytes.saturating_sub(meta.len());
            if metadata_if_present(&sidecar)?.is_some() {
                fs::remove_file(sidecar)?;
            }
        }
    }
    Ok(())
}

fn metadata_if_present(path: &Path) -> std::io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(meta)),
        Ok(_) => Err(std::io::Error::other("UI log path is not a regular file")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn file_age(meta: &fs::Metadata) -> std::io::Result<Duration> {
    Ok(meta.modified()?.elapsed().unwrap_or_default())
}
