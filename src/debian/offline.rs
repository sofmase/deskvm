//! Install an owner-supplied release image using exactly the downloader's pins.
use super::{COMMAND_LINE, DESKTOP, Template};
use crate::template_disk::{lock_cache, sha256};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn describe(t: &Template) -> Value {
    json!({"file":t.file,"url":t.url,"sha256":t.sha256,"bytes":t.bytes})
}

pub(crate) fn image_command(args: &[String]) -> Result<Value, String> {
    match args {
        [a] if a == "list" => Ok(json!([describe(&COMMAND_LINE), describe(&DESKTOP)])),
        [a, path] if a == "import" => import_image(Path::new(path)),
        _ => Err("Use deskvm debian-image list or deskvm debian-image import FILE.".into()),
    }
}

fn open_file(path: &Path) -> Result<(File, u64), String> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("Cannot open the Debian image: {e}"))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Choose a regular Debian image file.".into());
    }
    Ok((f, meta.len()))
}

pub(crate) fn import_image(path: &Path) -> Result<Value, String> {
    let (f, size) = open_file(path)?;
    let t = [COMMAND_LINE, DESKTOP]
        .into_iter()
        .find(|t| t.bytes == size)
        .ok_or("Unexpected image size. Select a completed DeskVM Debian release download.")?;
    install(&crate::vms_root().join(".cache"), f, &t)?;
    Ok(describe(&t))
}

fn install(cache: &Path, input: File, t: &Template) -> Result<(), String> {
    let _lock = lock_cache(&cache.join("debian-template-download"))
        .map_err(|e| format!("Cannot lock the Debian cache: {e}"))?;
    let target = cache.join(t.file);
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
    let tmp = cache.join(format!(".debian-{:032x}", u128::from_be_bytes(nonce)));
    let mut out = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let n = io::copy(&mut input.take(t.bytes + 1), &mut out).map_err(|e| e.to_string())?;
        out.rewind().map_err(|e| e.to_string())?;
        if n != t.bytes || sha256(&mut out)? != t.sha256 {
            return Err("Image verification failed. Check the release and SHA-256.".into());
        }
        out.sync_all().map_err(|e| e.to_string())?;
        // Never silently overwrite a previous download or another owner's file.
        match fs::hard_link(&tmp, &target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let (mut cached, size) = open_file(&target)?;
                if size == t.bytes && sha256(&mut cached)? == t.sha256 {
                    Ok(())
                } else {
                    Err(
                        "A different file already exists in the cache. Inspect it before retrying."
                            .into(),
                    )
                }
            }
            Err(e) => Err(format!("Cannot install the verified image: {e}")),
        }
    })();
    fs::remove_file(&tmp).map_err(|e| format!("Could not remove the temporary image: {e}"))?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_requires_matching_bytes_and_never_replaces_an_existing_file() {
        let t = Template {
            file: "image",
            url: "unused",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).unwrap();
        let root =
            std::env::temp_dir().join(format!("dvm-test-{:032x}", u128::from_be_bytes(nonce)));
        fs::create_dir(&root).unwrap();
        let file = root.join("source");
        let target = root.join("image");
        let run = || install(&root, File::open(&file).unwrap(), &t);
        fs::write(&file, b"xyz").unwrap();
        assert!(run().is_err() && !target.exists());
        fs::write(&file, b"abc").unwrap();
        run().unwrap();
        run().unwrap();
        fs::write(&target, b"old").unwrap();
        assert!(run().is_err());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
        fs::remove_dir_all(root).unwrap();
    }
}
