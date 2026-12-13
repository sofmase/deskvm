//! Persistent app bases. Only the cold worker boots the builder. The Mac
//! library always creates the real user's seed *after* the verified fork.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{Seek, SeekFrom};

const INSTALLER: &str = include_str!("../../../guest/debian-desktop/prepare-firefox.sh");
const SYSTEMD: &str = include_str!("../../../guest/sandbox/prepared-system.conf");
const PACK: &str = "workspace-browser-v2.tar";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Base {
    Desktop,
    Firefox,
}

impl Base {
    fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Firefox => "firefox",
        }
    }

    fn cache(self) -> PathBuf {
        vms_root().join(format!(".cache/prepared-app-{}-v1", self.name()))
    }

    fn key(self, source: &File) -> Result<String, String> {
        let mut hash = Sha256::new();
        hash.update(b"deskvm-clean-app-v1\0");
        hash.update(self.name());
        hash.update(debian::desktop_image_sha256());
        // A replaced or modified input must be verified before it can be
        // used again. A warm launch never scans the original 850 MiB file.
        hash.update(serde_json::to_vec(&identity(source)?).map_err(|e| e.to_string())?);
        if self == Self::Firefox {
            hash.update(browser::CURRENT_SHA256);
            hash.update(INSTALLER);
            hash.update(SYSTEMD);
            hash.update(include_bytes!("desktop.rs"));
        }
        Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }
}

pub(crate) fn fork(
    image: &Path,
    disk: &Path,
    minimum: u64,
    browser: bool,
    progress: impl Fn(&str),
) -> Result<(bool,String), String> {
    let layer = if browser && cli::resource(PACK).is_some() {
        Base::Firefox
    } else {
        Base::Desktop
    };
    let key = layer.key(&open_regular(image, DISK_BYTES)?)?;
    let current = layer.cache().join(&key);
    if !current.try_exists().map_err(|e| e.to_string())? {
        progress(if layer == Base::Firefox {
            "preparing Firefox for first use"
        } else {
            "preparing Linux for first use"
        });
        // VZ needs its own main run loop. In particular, never pump the
        // AppKit loop from the Library's background provisioning queue.
        let worker = Command::new(cli::executable().map_err(|e| e.to_string())?)
            .args(["__prepare-app-base", layer.name()])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        if !worker.status.success() {
            return Err(format!(
                "Could not prepare the {} base. {}",
                layer.name(),
                String::from_utf8_lossy(&worker.stderr).trim()
            ));
        }
    }
    if layer.key(&open_regular(image, DISK_BYTES)?)? != key {
        return Err("Debian image changed during preparation. Try again.".into());
    }
    progress("cloning a clean disk");
    clone_verified(&current, &key, disk)?;
    if minimum > DISK_BYTES {
        OpenOptions::new()
            .write(true)
            .open(disk)
            .and_then(|f| f.set_len(minimum))
            .map_err(|e| e.to_string())?;
    }
    Ok((layer == Base::Firefox, key))
}

// No caller-selected paths, scripts, user accounts, browser profiles or network.
pub(crate) fn worker(name: &str) -> Result<(), String> {
    let layer = match name {
        "desktop" => Base::Desktop,
        "firefox" => Base::Firefox,
        _ => return Err("Unknown app base.".into()),
    };
    let mut image = open_regular(&debian::image()?, DISK_BYTES)?;
    let clean_key = Base::Desktop.key(&image)?;
    let key = layer.key(&image)?;
    // Install once into a fork of the pristine desktop. Never derive an app
    // from a personal or agent VM, even if that VM has never been opened.
    with_cache(
        &Base::Desktop.cache(),
        &clean_key,
        |stage| {
            if template_disk::sha256(&mut image)? != debian::desktop_image_sha256() {
                return Err("The cached Debian image failed its SHA-256 check.".into());
            }
            private_dir(stage)?;
            image.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            crate::qcow2::convert_open_image(&mut image, &stage.join("disk"), DISK_BYTES)?;
            if Base::Desktop.key(&image)? != clean_key {
                return Err("Debian image changed during unpacking.".into());
            }
            publish_receipt(stage, &clean_key)
        },
        |_| Ok(()),
    )?;
    if layer == Base::Desktop {
        return Ok(());
    }
    with_cache(
        &layer.cache(),
        &key,
        |stage| {
            private_dir(stage)?;
            clone_verified(
                &Base::Desktop.cache().join(&clean_key),
                &clean_key,
                &stage.join("disk"),
            )?;
            boot_and_seal(stage, &key, &WorkspacePolicy::default(), |mac, nonce| {
                seed(stage, mac, &key, nonce)
            })
        },
        |_| Ok(()),
    )
}

fn seed(dir: &Path, mac: &str, recipe: &str, nonce: &str) -> Result<(), String> {
    let folder = dir.join("seed");
    private_dir(&folder)?;
    let pack = cli::resource(PACK).ok_or("Missing bundled Firefox packages.")?;
    if browser::checked_copy(&pack, &folder.join("browser.tar"))? != browser::CURRENT_SHA256 {
        return Err("Firefox package verification failed.".into());
    }
    let data = format!(
        r#"#cloud-config
users: []
disable_root: true
ssh_pwauth: false
ssh_genkeytypes: []
write_files:
  - path: /etc/systemd/system.conf.d/50-deskvm-prepared.conf
    content: |
{}  - path: /usr/local/sbin/deskvm-prepare-firefox
    permissions: '0700'
    content: |
{}  - path: /etc/systemd/system/deskvm-prepared-seal.service
    content: |
      [Unit]
      Description=Prepare offline Firefox base
      After=cloud-final.service
      [Service]
      Type=oneshot
      ExecStart=/usr/local/sbin/deskvm-prepare-firefox {recipe} {nonce}
      TimeoutStartSec=65
runcmd:
  - [systemctl, daemon-reload]
  - [systemctl, --no-block, start, deskvm-prepared-seal.service]
"#,
        crate::indent(SYSTEMD),
        crate::indent(INSTALLER)
    );
    for (file, body) in [
        ("user-data", data),
        (
            "meta-data",
            format!("instance-id: prepare-{nonce}\nlocal-hostname: debian\n"),
        ),
        (
            "network-config",
            format!(
                "version: 2\nethernets:\n  offline0:\n    match:\n      macaddress: '{mac}'\n    set-name: offline0\n    renderer: networkd\n    dhcp4: false\n    dhcp6: false\n    link-local: []\n    addresses: [192.0.2.1/32]\n"
            ),
        ),
    ] {
        fs::write(folder.join(file), body).map_err(|e| e.to_string())?;
    }
    iso(dir)
}
