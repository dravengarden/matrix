//! The outer database identifies itself even to the previous restore,
//! which prints the name of the first unknown table before it writes.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

const FORMAT: &str = "Matrix zstd v1 (use a newer Matrix release to restore this backup)";
const CHUNK: usize = 1 << 20;

// Do not queue the entire image ahead of a live ledger commit on the
// shared write-limited device. Only advise on private, already synced files.
fn finish_block(file: &File) -> Result<()> {
    file.sync_data()?;
    #[cfg(test)]
    SYNCED.set(SYNCED.get() + 1);
    rustix::fs::fadvise(file, 0, None, rustix::fs::Advice::DontNeed)?;
    std::thread::sleep(std::time::Duration::from_millis(12));
    Ok(())
}

/// Level 1 with 1 MiB frames and SQLite overflow pages. Allow 2% for
/// expansion and page overhead plus fixed slack. Enforced before publication.
pub fn packed_bound(raw: u64) -> Option<u64> {
    raw.checked_add(raw / 50)?.checked_add(8 << 20)
}

fn open(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

pub(super) fn pack(
    source: &Path,
    directory: &Path,
    go_on: &mut dyn FnMut() -> bool,
) -> Result<(NamedTempFile, [u8; 32])> {
    let packed = NamedTempFile::new_in(directory)?;
    let mut input = File::open(source)?;
    let mut remaining = input.metadata()?.len();
    let limit = packed_bound(remaining).context("backup too large")?;
    let db = Connection::open(packed.path())?;
    db.execute_batch(&format!(
        include_str!("../backup-format.sql"),
        format = FORMAT
    ))?;
    let mut digest = Sha256::new();
    let mut block = vec![0; CHUNK];
    let mut encoder = zstd::bulk::Compressor::new(1)?;
    let mut insert = db.prepare(&format!("INSERT INTO \"{FORMAT}\" VALUES(?,?)"))?;
    let mut part = 0_i64;
    while remaining > 0 {
        ensure!(go_on(), "backup stopped");
        let n = remaining.min(CHUNK as u64) as usize;
        input.read_exact(&mut block[..n])?;
        digest.update(&block[..n]);
        part += 1;
        insert.execute((part, encoder.compress(&block[..n])?))?;
        // Flush SQLite's page cache as well as the kernel's dirty pages.
        db.cache_flush()?;
        finish_block(packed.as_file())?;
        remaining -= n as u64;
    }
    let expected: [u8; 32] = digest.finalize().into();
    insert.execute((0_i64, expected.as_slice()))?;
    drop(insert);
    db.execute_batch("COMMIT")?;
    db.close().map_err(|(_, e)| e)?;
    ensure!(
        packed.as_file().metadata()?.len() <= limit,
        "backup exceeded room estimate"
    );
    packed.as_file().sync_all()?;
    Ok((packed, expected))
}

pub(super) fn digest(path: &Path) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

fn decode(db: &Connection, out: &mut File, go_on: &mut dyn FnMut() -> bool) -> Result<[u8; 32]> {
    let check: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    ensure!(check == "ok", "damaged backup");
    let mut stmt = db.prepare(&format!(
        "SELECT part,length(data),data FROM \"{FORMAT}\" ORDER BY part"
    ))?;
    let mut rows = stmt.query([])?;
    let header = rows.next()?.context("missing backup header")?;
    ensure!(
        header.get::<_, i64>(0)? == 0 && header.get::<_, i64>(1)? == 32,
        "invalid backup header"
    );
    let expected: Vec<u8> = header.get(2)?;
    let mut digest = Sha256::new();
    let mut decoder = zstd::bulk::Decompressor::new()?;
    decoder.window_log_max(20)?;
    let mut part = 0_i64;
    while let Some(row) = rows.next()? {
        part += 1;
        ensure!(
            row.get::<_, i64>(0)? == part
                && row.get::<_, usize>(1)? <= zstd::zstd_safe::compress_bound(CHUNK),
            "invalid backup block"
        );
        let data = row.get_ref(2)?.as_blob()?;
        ensure!(
            zstd::zstd_safe::find_frame_compressed_size(data) == Ok(data.len()),
            "invalid zstd frame"
        );
        let bytes = decoder.decompress(data, CHUNK)?;
        ensure!(!bytes.is_empty(), "empty backup block");
        digest.update(&bytes);
        ensure!(go_on(), "backup stopped");
        out.write_all(&bytes)?;
        finish_block(out)?;
    }
    let actual: [u8; 32] = digest.finalize().into();
    ensure!(
        part > 0 && actual.as_slice() == expected,
        "ledger checksum mismatch"
    );
    Ok(actual)
}

// Called only with the ledger directory locked. Leave an ordinary blocked
// SQLite copy on the existing path, including on a retry after replacement.
pub(super) fn unpack(directory: &Path) -> Result<Option<NamedTempFile>> {
    let db = open(&directory.join("ledger.sqlite"))?;
    if !db.table_exists(Some("main"), FORMAT)? {
        return Ok(None);
    }
    let (file, _) = expand(&db, directory, &mut || true).context("damaged Matrix zstd backup")?;
    Ok(Some(file))
}

pub(super) fn read_back(
    path: &Path,
    directory: &Path,
    expected: [u8; 32],
    go_on: &mut dyn FnMut() -> bool,
) -> Result<NamedTempFile> {
    let (file, actual) = expand(&open(path)?, directory, go_on)?;
    ensure!(
        actual == expected,
        "backup read-back differs from the ledger"
    );
    Ok(file)
}

fn expand(
    db: &Connection,
    directory: &Path,
    go_on: &mut dyn FnMut() -> bool,
) -> Result<(NamedTempFile, [u8; 32])> {
    let extra: Option<String> = db.query_row(
        "SELECT min(name) FROM sqlite_schema WHERE name<>?1",
        [FORMAT],
        |r| r.get(0),
    )?;
    if let Some(name) = extra {
        anyhow::bail!("unexpected object in compressed backup: {name}");
    }
    let mut file = NamedTempFile::new_in(directory)?;
    let actual = decode(db, file.as_file_mut(), go_on)?;
    file.as_file().sync_all()?;
    ensure!(
        actual == digest(file.path())?,
        "restored ledger read-back failed"
    );
    Ok((file, actual))
}

#[cfg(test)]
thread_local! { pub(crate) static SYNCED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
