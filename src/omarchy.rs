//! Prepare the pinned Omarchy ARM64 factory for unattended first boot in VZ.

use crate::{ops, run, template_disk, vms_root};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub(crate) const DISK_GIB: u64 = 20;
const DISK_BYTES: u64 = DISK_GIB << 30;
const FACTORY: &str =
    "https://github.com/omacom/try-omarchy/releases/download/v1.5.0/omarchy-aarch64-edge.img.zst";
const RAW_SHA: &str = "cccd3e825efc13a99daa34c0e9be44e3f0c7cd3ef124ae30bd049fb290c532f2";
const PARTS: &[(u64, &str)] = &[
    (
        1073741824,
        "dbef57daac034219f11f57bd547306a9fee98ab6ffb2c1abe30a270a8226da60",
    ),
    (
        1073741824,
        "deba383567484923778cb2999e2f7d7f9e25121950936ba4d606781d2f105e55",
    ),
    (
        1073741824,
        "a7f4811849772e3ea300fe4d4699b07be6860e3f82dd3b0414618259770a9933",
    ),
    (
        115983725,
        "4e8fec788961857283b3a0bfa79d767aed61f8d64233c20cb1a05ff5a141665e",
    ),
];
const DELTA: &[u8] = include_bytes!("../guest/omarchy/try-omarchy-v1.5.0-deskvm-v1.delta.gz");

pub(crate) fn create(disk: &Path, size_gib: u64, progress: impl Fn(&str)) -> Result<(), String> {
    let cache = vms_root().join(".cache/omarchy-v1.5.0-deskvm-v1");
    progress("checking the Omarchy template");
    let _lock = template_disk::lock_cache(&cache).map_err(|e| format!("Omarchy cache: {e}"))?;
    let base = cache.join("factory.raw");
    if cached_size(&base) != DISK_BYTES {
        let part = cache.join("factory.partial");
        let result = prepare(&cache, &part, &progress).and_then(|()| {
            fs::rename(&part, &base).map_err(|e| format!("Save the Omarchy template: {e}"))
        });
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result?;
        // The verified raw base is all that subsequent VM creations need.
        for index in 1..=PARTS.len() {
            let _ = fs::remove_file(cache.join(format!("factory.zst.{index:03}")));
        }
    }
    progress("cloning the Omarchy disk");
    ops::clone_file(&base, disk)?;
    if size_gib > DISK_GIB {
        OpenOptions::new()
            .write(true)
            .open(disk)
            .and_then(|out| out.set_len(size_gib << 30))
            .map_err(|e| format!("Set the Omarchy disk size: {e}"))?;
    }
    Ok(())
}

pub(crate) fn setup_status(cfg: &crate::Config) -> Option<&'static str> {
    if ops::guest_info(&cfg.name).is_some_and(|info| info.updated.is_some()) {
        return None;
    }
    let console = (|| -> io::Result<String> {
        let mut file = File::open(cfg.dir.join("console.log"))?;
        let tail = file.metadata()?.len().min(8192);
        file.seek(SeekFrom::End(-(tail as i64)))?;
        let mut text = Vec::new();
        file.take(tail).read_to_end(&mut text)?;
        Ok(String::from_utf8_lossy(&text).into_owned())
    })()
    .unwrap_or_default();
    if console.contains("DeskVM: automatic Omarchy account setup complete") {
        None
    } else if console.contains("DeskVM: automatic Omarchy setup failed") {
        Some("Setup failed · See Logs")
    } else {
        Some("Setting up Omarchy…")
    }
}

fn cached_size(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map_or(0, |m| m.len())
}

fn prepare(cache: &Path, output: &Path, progress: &impl Fn(&str)) -> Result<(), String> {
    let paths: Vec<_> = (1..=PARTS.len())
        .map(|n| cache.join(format!("factory.zst.{n:03}")))
        .collect();
    let total: u64 = PARTS.iter().map(|(bytes, _)| bytes).sum();
    let mut downloaded = 0;
    for (index, (path, &(bytes, sha))) in paths.iter().zip(PARTS).enumerate() {
        if cached_size(path) > bytes {
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
        if cached_size(path) != bytes {
            download(path, index + 1, |size| {
                let percent = ((downloaded + size.min(bytes)) * 100 / total).min(99);
                progress(&format!("downloading Omarchy: {percent}% of 3.3 GB"));
            })?;
        }
        progress(&format!(
            "verifying Omarchy download {} of {}",
            index + 1,
            PARTS.len()
        ));
        let actual = run(Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .arg(path))?;
        if cached_size(path) != bytes || actual.split_whitespace().next() != Some(sha) {
            fs::remove_file(path).map_err(|e| e.to_string())?;
            return Err(format!(
                "Omarchy download part {} failed verification. Create the VM again to redownload it.",
                index + 1
            ));
        }
        downloaded += bytes;
    }

    let files = paths
        .iter()
        .map(File::open)
        .collect::<io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    let mut files = files.into_iter();
    let first = files.next().ok_or("No Omarchy image parts")?;
    let mut input: Box<dyn Read> = Box::new(first);
    for file in files {
        input = Box::new(input.chain(file));
    }
    let mut decoder =
        zstd::stream::read::Decoder::new(input).map_err(|e| format!("Open Omarchy image: {e}"))?;
    let mut raw = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(output)
        .map_err(|e| format!("Create the Omarchy disk: {e}"))?;
    extract(&mut decoder, &mut raw, progress).map_err(|e| format!("Unpack Omarchy: {e}"))?;

    progress("preparing automatic Omarchy setup");
    apply_delta(&mut raw).map_err(|e| format!("Prepare Omarchy setup: {e}"))?;
    raw.sync_all()
        .map_err(|e| format!("Save the prepared Omarchy disk: {e}"))?;
    Ok(())
}

fn extract(input: &mut impl Read, raw: &mut File, progress: &impl Fn(&str)) -> io::Result<()> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    let mut previous = None;
    for offset in (0..DISK_BYTES).step_by(buffer.len()) {
        input.read_exact(&mut buffer)?;
        hash.update(&buffer);
        for block in buffer.chunks_exact(64 * 1024) {
            if block.iter().all(|&byte| byte == 0) {
                raw.seek_relative(block.len() as i64)?;
            } else {
                raw.write_all(block)?;
            }
        }
        let percent = offset * 100 / DISK_BYTES;
        if previous != Some(percent) {
            progress(&format!("unpacking and verifying Omarchy: {percent}%"));
            previous = Some(percent);
        }
    }
    let digest: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if input.read(&mut [0])? != 0 || digest != RAW_SHA {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "factory disk does not match the pinned image",
        ));
    }
    raw.set_len(DISK_BYTES)
}

fn apply_delta(raw: &mut File) -> io::Result<()> {
    let mut patch = GzDecoder::new(DELTA);
    let mut header = [0; 8];
    patch.read_exact(&mut header)?;
    if &header != b"DVMA0001" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unknown Omarchy provisioning patch",
        ));
    }
    let mut offset = [0; 8];
    let mut block = [0; 4096];
    while patch.read(&mut offset[..1])? != 0 {
        patch.read_exact(&mut offset[1..])?;
        let position = u64::from_be_bytes(offset);
        if position % block.len() as u64 != 0 || position > DISK_BYTES - block.len() as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Omarchy provisioning offset",
            ));
        }
        patch.read_exact(&mut block)?;
        raw.seek(SeekFrom::Start(position))?;
        raw.write_all(&block)?;
    }
    Ok(())
}

fn download(part: &Path, index: usize, progress: impl Fn(u64)) -> Result<(), String> {
    let mut curl = Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--retry",
            "2",
            "--connect-timeout",
            "20",
            "--speed-time",
            "45",
            "--speed-limit",
            "1",
            "-C",
            "-",
            "-o",
        ])
        .arg(part)
        .arg(format!("{FACTORY}.{index:03}"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Download Omarchy: {e}"))?;
    while curl.try_wait().map_err(|e| e.to_string())?.is_none() {
        progress(cached_size(part));
        std::thread::sleep(Duration::from_millis(700));
    }
    let result = curl.wait_with_output().map_err(|e| e.to_string())?;
    if result.status.success() {
        return Ok(());
    }
    if matches!(result.status.code(), Some(33 | 36)) {
        let _ = fs::remove_file(part);
    }
    Err(format!(
        "Omarchy download part {index} failed: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    ))
}
