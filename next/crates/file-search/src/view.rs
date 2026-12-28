//! One directory, and the content of one file in pieces.
use std::{
    collections::BTreeSet,
    fs::File,
    io::Read as _,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::place::{ABSENT, open, plain, shown};

const ENTRIES: usize = 500;
const PIECE: usize = 256 * 1024;
const TEXT_BYTES: usize = 2 * 1024 * 1024;
const IMAGE_BYTES: usize = 4 * 1024 * 1024;
pub const CHANGED: &str = "the file has changed";
const LARGE: &str = "the file is too large";

pub fn tree(root: &Path, path: &str) -> Result<Value> {
    ensure!(plain(path), ABSENT);
    let wanted = BTreeSet::from([PathBuf::from(path)]);
    let mut found = shown(root, &wanted, true)?;
    let itself = found.iter().position(|(name, _)| wanted.contains(name));
    let (_, directory) = found.remove(itself.ok_or_else(|| anyhow::anyhow!(ABSENT))?);
    ensure!(directory, ABSENT);
    found.sort_by(|(a, first), (b, second)| second.cmp(first).then_with(|| a.cmp(b)));
    let truncated = found.len() > ENTRIES;
    found.truncate(ENTRIES);
    let entries: Vec<Value> = (found.iter())
        .filter_map(|(path, directory)| {
            Some(json!({"name": path.file_name()?.to_str()?, "directory": directory}))
        })
        .collect();
    Ok(json!({"entries": entries, "truncated": truncated}))
}

/// Raster formats only: these run nothing wherever they are shown.
fn image(head: &[u8]) -> Option<&'static str> {
    match head {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
}

pub fn file(root: &Path, path: &str, offset: usize, revision: Option<&str>) -> Result<Value> {
    let file = open(root, path)?;
    let now = mark(&file)?;
    ensure!(revision.is_none_or(|known| known == now), CHANGED);
    let size = file.metadata()?.len();
    let mut data = Vec::new();
    (&file)
        .take(IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(mark(&file)? == now, CHANGED);
    let mut answer = json!({"size": size, "revision": now});
    if let Some(media) = image(&data) {
        ensure!(data.len() <= IMAGE_BYTES, LARGE);
        ensure!(offset <= data.len(), CHANGED);
        let end = data.len().min(offset + PIECE);
        answer["media"] = media.into();
        answer["text"] = STANDARD.encode(&data[offset..end]).into();
        if end < data.len() {
            answer["next"] = end.into();
        }
        return Ok(answer);
    }
    let limited = data.len() > TEXT_BYTES;
    data.truncate(TEXT_BYTES);
    let text = match std::str::from_utf8(&data) {
        Ok(text) => text,
        // The limit may cut one character.
        Err(error) if limited && error.error_len().is_none() => {
            std::str::from_utf8(&data[..error.valid_up_to()])?
        }
        Err(_) => "\0",
    };
    if text.contains('\0') {
        answer["binary"] = true.into();
        answer["text"] = "".into();
        return Ok(answer);
    }
    ensure!(text.is_char_boundary(offset), CHANGED);
    let end = text.floor_char_boundary(offset + PIECE);
    let end = match text[offset..end].rfind('\n') {
        Some(line) if end < text.len() => offset + line + 1,
        _ => end,
    };
    answer["text"] = text[offset..end].into();
    if end < text.len() {
        answer["next"] = end.into();
    } else if limited {
        answer["limited"] = true.into();
    }
    Ok(answer)
}

/// Another content has another mark, also when the size is the same.
pub fn mark(file: &File) -> Result<String> {
    let data = file.metadata()?;
    Ok(format!(
        "{:x}-{:x}-{:x}-{:x}",
        data.ino(),
        data.len(),
        data.mtime_nsec() + data.mtime() * 1_000_000_000,
        data.ctime_nsec() + data.ctime() * 1_000_000_000,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::{CLOSED, secret};
    use std::{fs, os::unix::fs::symlink};

    fn checkout() -> (tempfile::TempDir, PathBuf) {
        let place = tempfile::tempdir().unwrap();
        let top = place.path().canonicalize().unwrap();
        let root = top.join("checkout");
        for directory in [
            "checkout/.git",
            "checkout/src/deep",
            "checkout/built",
            "outside",
        ] {
            fs::create_dir_all(top.join(directory)).unwrap();
        }
        for name in [
            "README.md",
            "src/main.rs",
            "src/deep/a.rs",
            "built/out.rs",
            ".env",
            "local.key",
            "two\nlines.rs",
            "../outside/private.rs",
            "server.pem",
            ".git/config",
        ] {
            fs::write(root.join(name), "private").unwrap();
        }
        fs::write(root.join(".gitignore"), "built/\n*.key\n").unwrap();
        symlink(top.join("outside"), root.join("away")).unwrap();
        symlink(top.join("outside/private.rs"), root.join("link.rs")).unwrap();
        fs::hard_link(top.join("outside/private.rs"), root.join("hard.rs")).unwrap();
        (place, root)
    }

    fn names(root: &Path, path: &str) -> Vec<String> {
        let tree = tree(root, path).unwrap();
        let entries = tree["entries"].as_array().unwrap();
        (entries.iter())
            .map(|entry| entry["name"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn lists_one_directory_by_the_rules_of_the_search() {
        let (_place, root) = checkout();
        assert_eq!(
            names(&root, ""),
            ["src", "README.md", "hard.rs", "server.pem"]
        );
        assert_eq!(names(&root, "src"), ["deep", "main.rs"]);
        assert_eq!(names(&root, "src/deep"), ["a.rs"]);
        for path in [
            "built",
            ".git",
            "away",
            "../outside",
            "src/..",
            "/",
            "src/",
            "absent",
            "README.md",
            "./src",
            "src/./deep",
            "src//deep",
            ".",
        ] {
            assert_eq!(tree(&root, path).unwrap_err().to_string(), ABSENT, "{path}");
        }
        for number in 0..=ENTRIES {
            fs::write(root.join(format!("src/deep/{number}")), "").unwrap();
        }
        let full = tree(&root, "src/deep").unwrap();
        assert_eq!(full["entries"].as_array().unwrap().len(), ENTRIES);
        assert_eq!(full["truncated"], true);
    }

    #[test]
    fn opens_only_files_of_the_checkout() {
        let (_place, root) = checkout();
        assert_eq!(
            file(&root, "src/main.rs", 0, None).unwrap()["text"],
            "private"
        );
        rustix::fs::mknodat(
            rustix::fs::CWD,
            root.join("pipe"),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RUSR,
            0,
        )
        .unwrap();
        for path in [
            "",
            "src",
            "built/out.rs",
            ".env",
            ".git/config",
            "local.key",
            "away/private.rs",
            "link.rs",
            "hard.rs",
            "pipe",
            "../outside/private.rs",
            "src/../src/main.rs",
            "two\nlines.rs",
            "src/main.rs/",
            "absent",
        ] {
            let error = file(&root, path, 0, None).unwrap_err().to_string();
            let expected = if path.ends_with(".key") {
                CLOSED
            } else {
                ABSENT
            };
            assert!(
                error == expected || (path == ".env" && error == CLOSED),
                "{path} {error}"
            );
        }
        let error = file(&root, "server.pem", 0, None).unwrap_err();
        assert_eq!(error.to_string(), CLOSED);
        for name in [
            "id_ed25519",
            "deploy/ID_RSA.old",
            "prod.env",
            "credentials",
            "a/secrets/x.rs",
            "client_secret_1.json",
            "app.tfstate",
        ] {
            assert!(secret(name), "{name}");
        }
        for name in [
            "id_rsa.pub",
            "credentials.rs",
            "src/tokens.css",
            "keys.md",
            "secret.ts",
        ] {
            assert!(!secret(name), "{name}");
        }
    }

    #[test]
    fn reads_text_and_images_in_pieces_of_one_revision() {
        let (_place, root) = checkout();
        let line = "\u{e4}\u{1f642} line\n";
        let text = line.repeat(3 * PIECE / 2 / line.len());
        fs::write(root.join("long.txt"), &text).unwrap();
        let first = file(&root, "long.txt", 0, None).unwrap();
        let known = first["revision"].as_str().unwrap().to_owned();
        let next = first["next"].as_u64().unwrap() as usize;
        assert!(first["text"].as_str().unwrap().ends_with('\n'));
        let second = file(&root, "long.txt", next, Some(&known)).unwrap();
        assert!(second["next"].is_null());
        let all = [&first, &second].map(|part| part["text"].as_str().unwrap());
        assert_eq!(all.concat(), text);
        assert!(file(&root, "long.txt", 1, Some(&known)).is_err());
        assert!(file(&root, "long.txt", usize::MAX / 2, Some(&known)).is_err());
        fs::write(root.join("long.txt"), text.replace("line", "LINE")).unwrap();
        let error = file(&root, "long.txt", next, Some(&known)).unwrap_err();
        assert_eq!(error.to_string(), CHANGED);

        fs::write(root.join("huge.txt"), "\u{e4}".repeat(TEXT_BYTES)).unwrap();
        let (mut offset, mut read) = (0, 0);
        loop {
            let part = file(&root, "huge.txt", offset, None).unwrap();
            read += part["text"].as_str().unwrap().len();
            match part["next"].as_u64() {
                Some(next) => offset = next as usize,
                None => break assert_eq!(part["limited"], true),
            }
        }
        assert_eq!(read, TEXT_BYTES);

        let mut picture = b"\x89PNG\r\n\x1a\n".to_vec();
        picture.resize(PIECE + 9, 7);
        fs::write(root.join("a.txt"), &picture).unwrap();
        let first = file(&root, "a.txt", 0, None).unwrap();
        assert_eq!(first["media"], "image/png");
        let second = file(
            &root,
            "a.txt",
            first["next"].as_u64().unwrap() as usize,
            None,
        )
        .unwrap();
        let mut whole = STANDARD.decode(first["text"].as_str().unwrap()).unwrap();
        whole.extend(STANDARD.decode(second["text"].as_str().unwrap()).unwrap());
        assert_eq!(whole, picture);
        picture.resize(IMAGE_BYTES + 1, 7);
        fs::write(root.join("a.png"), &picture).unwrap();
        assert_eq!(
            file(&root, "a.png", 0, None).unwrap_err().to_string(),
            LARGE
        );

        // A page or a drawing is text, whatever its name says.
        fs::write(root.join("page.png"), "<svg onload=1>").unwrap();
        let page = file(&root, "page.png", 0, None).unwrap();
        assert!(page["media"].is_null() && page["binary"].is_null());
        for bytes in [&b"a\0b"[..], b"\xff\xfe"] {
            fs::write(root.join("raw"), bytes).unwrap();
            let raw = file(&root, "raw", 0, None).unwrap();
            assert_eq!((&raw["binary"], &raw["text"]), (&json!(true), &json!("")));
        }
    }
}
