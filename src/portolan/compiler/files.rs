use super::{Error, Result};
use rustix::fs::{Mode, OFlags, openat};
use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
use std::{collections::BTreeMap, fs::File, io::Read, path::Path};
pub type Files = BTreeMap<String, Vec<u8>>;
pub const MAX: usize = 2 * 1024 * 1024;
pub fn layout(kind: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match kind {
        "skills" => ("skill.json", Some("SKILL.md")),
        "automations" => ("automation.json", Some("intent.md")),
        "overlays" => ("overlay.json", Some("instructions.md")),
        "resources" => ("resource.json", None),
        "agents" => ("agent.json", None),
        "routes" => ("route.json", None),
        "preferences" => ("preference.json", None),
        "notifications" => ("notification.json", None),
        "defaults" => ("default.json", None),
        "placement-profiles" => ("placement-profile.json", None),
        "call-policies" => ("call-policy.json", None),
        "environment-profiles" => ("environment-profile.json", None),
        "project-environments" => ("project-environment.json", None),
        _ => return None,
    })
}
pub fn slug(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}
pub fn limit(name: &str) -> usize {
    match name {
        "SKILL.md" => 65536,
        "instructions.md" | "intent.md" => 16384,
        _ => MAX,
    }
}
fn names(dir: &File) -> Result<Vec<String>> {
    let entries = std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))
        .map_err(Error(1).redacted())?;
    entries
        .map(|e| {
            e.map_err(Error(1).redacted())?
                .file_name()
                .into_string()
                .map_err(Error(1).redacted())
        })
        .collect()
}
fn open(dir: &File, name: &str, is_dir: bool) -> Result<File> {
    let mut flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::RDONLY;
    if is_dir {
        flags |= OFlags::DIRECTORY;
    }
    let file = File::from(openat(dir, name, flags, Mode::empty()).map_err(Error(1).redacted())?);
    let meta = file.metadata().map_err(Error(1).redacted())?;
    if !is_dir && (!meta.is_file() || meta.nlink() != 1) {
        return Err(Error(1));
    }
    Ok(file)
}
/// The service supplies an already pinned candidate directory.
pub fn read(root: &File) -> Result<Files> {
    let mut files = Files::new();
    let mut left = MAX;
    for kind in names(root)? {
        let (json, md) = layout(&kind).ok_or(Error(1))?;
        let dir = open(root, &kind, true)?;
        for id in names(&dir)? {
            if !slug(&id) {
                return Err(Error(1));
            }
            let child = open(&dir, &id, true)?;
            let entries = names(&child)?;
            if entries.len() != 1 + usize::from(md.is_some()) {
                return Err(Error(1));
            }
            for name in entries {
                if name != json && Some(name.as_str()) != md {
                    return Err(Error(1));
                }
                let mut data = Vec::new();
                let max = left.min(limit(&name));
                open(&child, &name, false)?
                    .take(max as u64 + 1)
                    .read_to_end(&mut data)
                    .map_err(Error(2).redacted())?;
                if data.len() > max {
                    return Err(Error(2));
                }
                left -= data.len();
                files.insert(format!("{kind}/{id}/{name}"), data);
            }
        }
    }
    Ok(files)
}
pub fn split(path: &str) -> Result<(&str, &str, &str)> {
    let mut parts = path.split('/');
    let (Some(kind), Some(id), Some(name), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Error(1));
    };
    if !slug(id) || Path::new(path).is_absolute() {
        return Err(Error(1));
    }
    Ok((kind, id, name))
}
