//! Stream a single file at a time. A completed file is reusable on retry.
//! Unverified bytes stay in a private temporary file beside the final path.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use skyhand_core::store::Store;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Checking,
    Connecting,
    Downloading,
    Verifying,
    Installed,
}

/// `index` is one-based. Both byte counts refer to this file, not the set.
/// A missing Content-Length stays unknown. The safety cap is not its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub file: &'static str,
    pub index: usize,
    pub count: usize,
    pub bytes: u64,
    pub total: Option<u64>,
    pub phase: Phase,
}

pub(crate) struct Asset<'a> {
    pub label: &'static str,
    pub name: &'a str,
    pub url: &'a str,
    pub digest: &'a str,
    pub limit: u64,
}

#[cfg(any(unix, test))]
pub(super) fn verify(src: impl Read, dst: impl Write, expected: &str, limit: u64) -> Result<()> {
    let (_, digest) = copy(src, dst, limit, |_| Ok(()))?;
    ensure!(digest == expected, "SHA-256 mismatch");
    Ok(())
}

fn copy(
    mut src: impl Read,
    mut dst: impl Write,
    limit: u64,
    mut tick: impl FnMut(u64) -> Result<()>,
) -> Result<(u64, String)> {
    let mut digest = Sha256::new();
    let mut block = [0u8; 65536];
    let mut bytes = 0u64;
    loop {
        let n = src.read(&mut block)?;
        if n == 0 {
            return Ok((bytes, format!("{:x}", digest.finalize())));
        }
        bytes += n as u64;
        ensure!(bytes <= limit, "Download exceeded size limit");
        digest.update(&block[..n]);
        dst.write_all(&block[..n])?;
        tick(bytes)?;
    }
}

pub(crate) fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "Download cancelled");
    Ok(())
}

pub(crate) fn fetch(
    db: &Store,
    dir: &Path,
    assets: &[Asset],
    cancel: &AtomicBool,
    progress: impl FnMut(Progress),
) -> Result<()> {
    let agent = ureq::AgentBuilder::new()
        .https_only(true)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .timeout_write(Duration::from_secs(15))
        .build();
    install(
        dir,
        assets,
        cancel,
        progress,
        || {
            ensure!(
                !db.settings()?.local_only,
                "Local-only mode blocks downloads"
            );
            Ok(())
        },
        |asset| {
            let response = agent
                .get(asset.url)
                .call()
                .map_err(|_| anyhow::anyhow!("Could not download {}", asset.label))?;
            let size = response
                .header("Content-Length")
                .map(str::parse::<u64>)
                .transpose()
                .context("Invalid download length")?;
            Ok((response.into_reader(), size))
        },
    )
}

fn install<R: Read>(
    dir: &Path,
    assets: &[Asset],
    cancel: &AtomicBool,
    mut progress: impl FnMut(Progress),
    allowed: impl Fn() -> Result<()>,
    mut open: impl FnMut(&Asset) -> Result<(R, Option<u64>)>,
) -> Result<()> {
    for (i, asset) in assets.iter().enumerate() {
        check(cancel)?;
        allowed()?;
        let target = dir.join(asset.name);
        let mut update = Progress {
            file: asset.label,
            index: i + 1,
            count: assets.len(),
            phase: Phase::Checking,
            bytes: 0,
            total: None,
        };
        if let Ok(file) = File::open(&target) {
            update.total = file.metadata().ok().map(|m| m.len());
            progress(update);
            check(cancel)?;
            let result = copy(file, std::io::sink(), asset.limit, |_| check(cancel));
            check(cancel)?;
            if let Ok((bytes, digest)) = result
                && digest == asset.digest
            {
                progress(Progress {
                    phase: Phase::Installed,
                    bytes,
                    total: Some(bytes),
                    ..update
                });
                continue;
            }
        }

        update.phase = Phase::Connecting;
        update.total = None;
        progress(update);
        check(cancel)?;
        allowed()?;
        let started = Instant::now();
        let (stream, total) = open(asset)?;
        check(cancel)?;
        ensure!(
            total.is_none_or(|size| size <= asset.limit),
            "Download exceeded size limit"
        );
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        update.total = total;
        update.phase = Phase::Downloading;
        progress(update);
        check(cancel)?;
        let mut last = Instant::now();
        let mut policy = Instant::now();
        let (bytes, digest) = copy(stream, &mut tmp, asset.limit, |bytes| {
            check(cancel)?;
            ensure!(
                started.elapsed() < Duration::from_secs(1200),
                "Download timed out"
            );
            if policy.elapsed() >= Duration::from_millis(500) {
                allowed()?;
                policy = Instant::now();
            }
            // Limit UI traffic without delaying cancellation or the last byte.
            if update.bytes == 0
                || last.elapsed() >= Duration::from_millis(80)
                || total == Some(bytes)
            {
                update.bytes = bytes;
                progress(update);
                last = Instant::now();
            }
            check(cancel)
        })?;
        check(cancel)?;
        update.bytes = bytes;
        update.phase = Phase::Verifying;
        progress(update);
        check(cancel)?;
        ensure!(
            total.is_none_or(|size| size == bytes),
            "Incomplete {}",
            asset.label
        );
        ensure!(
            digest == asset.digest,
            "SHA-256 mismatch for {}",
            asset.label
        );
        tmp.as_file().sync_all()?;
        allowed()?;
        check(cancel)?;
        tmp.persist(target)?;
        progress(Progress {
            phase: Phase::Installed,
            total: Some(bytes),
            ..update
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, fs};

    const FIRST: Asset<'static> = Asset {
        label: "First",
        name: "one",
        url: "",
        digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", // abc
        limit: 4,
    };

    #[test]
    fn progress_tracks_each_file_and_can_reuse_verified_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cancel = AtomicBool::new(false);
        let data = vec![5; 100_000];
        let second = Asset {
            label: "Second",
            name: "two",
            digest: &format!("{:x}", Sha256::digest(&data)),
            limit: 120_000,
            ..FIRST
        };
        let assets = [FIRST, second];
        let mut reports = vec![];
        install(
            dir.path(),
            &assets,
            &cancel,
            |p| reports.push(p),
            || Ok(()),
            |a| match a.name {
                "one" => Ok((&b"abc"[..], Some(3))),
                _ => Ok((&data[..], None)),
            },
        )?;
        let (first, second) = reports.split_at(reports.partition_point(|p| p.index == 1));
        assert!(first.iter().all(|p| p.file == "First" && p.count == 2));
        assert!(
            first
                .iter()
                .any(|p| p.phase == Phase::Downloading && p.bytes == 3 && p.total == Some(3))
        );
        assert!(second.iter().all(|p| p.index == 2 && p.file == "Second"));
        assert!(second.iter().any(|p| p.phase == Phase::Downloading
            && (1..100_000).contains(&p.bytes)
            && p.total.is_none()));
        for file in [first, second] {
            assert_eq!(file[0].phase, Phase::Connecting);
            assert!(file.windows(2).all(|w| w[0].bytes <= w[1].bytes));
            assert_eq!(file[file.len() - 2].phase, Phase::Verifying);
            assert_eq!(file.last().unwrap().phase, Phase::Installed);
        }
        assert_eq!(second.last().unwrap().bytes, 100_000);
        let mut phases = vec![];
        install::<&[u8]>(
            dir.path(),
            &assets,
            &cancel,
            |p| phases.push(p.phase),
            || Ok(()),
            |_| panic!("a verified file should never be requested again"),
        )?;
        assert_eq!(phases, [Phase::Checking, Phase::Installed].repeat(2));
        Ok(())
    }

    #[test]
    fn cancellation_never_replaces_a_file_or_leaves_partial_data() -> Result<()> {
        use Phase::*;
        let dir = tempfile::tempdir()?;
        let target = dir.path().join(FIRST.name);
        fs::write(&target, b"old")?;
        for phase in [Checking, Connecting, Downloading, Verifying] {
            let cancel = AtomicBool::new(false);
            let result = install(
                dir.path(),
                &[FIRST],
                &cancel,
                |p| {
                    assert_ne!(p.phase, Installed);
                    if p.phase == phase && (phase != Downloading || p.bytes > 0) {
                        cancel.store(true, Ordering::Release);
                    }
                },
                || Ok(()),
                |_| {
                    assert!(matches!(phase, Downloading | Verifying));
                    Ok((&b"abc"[..], None))
                },
            );
            assert_eq!(result.unwrap_err().to_string(), "Download cancelled");
            assert_eq!(fs::read(&target)?, b"old");
            assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        }
        Ok(())
    }

    #[test]
    fn changing_to_local_only_stops_the_download_before_install() -> Result<()> {
        for stop in [Phase::Connecting, Phase::Downloading] {
            let dir = tempfile::tempdir()?;
            let blocked = Cell::new(false);
            let result = install(
                dir.path(),
                &[FIRST],
                &AtomicBool::new(false),
                |p| blocked.set(blocked.get() || p.phase == stop),
                || {
                    ensure!(!blocked.get(), "local only");
                    Ok(())
                },
                |_| {
                    assert!(!blocked.get());
                    Ok((&b"abc"[..], None))
                },
            );
            assert_eq!(result.unwrap_err().to_string(), "local only");
            assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn rejects_excess_length_truncated_content_and_invalid_hashes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (data, total) in [
            ("abc", Some(5)),
            ("abcde", None),
            ("abc", Some(4)),
            ("bad", Some(3)),
        ] {
            let result = install(
                dir.path(),
                &[FIRST],
                &AtomicBool::new(false),
                |p| assert_ne!(p.phase, Phase::Installed),
                || Ok(()),
                |_| Ok((data.as_bytes(), total)),
            );
            assert!(result.is_err());
            assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        }
        Ok(())
    }
}
