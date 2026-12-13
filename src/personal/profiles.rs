//! A personal profile is a reviewed recipe. Persist its identity without any VM or grant.
use super::*;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};

pub(crate) use crate::profile_guidance::Guidance;

fn root() -> PathBuf {
    crate::vms_root().join(".profiles")
}
fn checked_dir(dir: &Path, create: bool) -> Result<bool, String> {
    if create {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(err)?;
    }
    match fs::symlink_metadata(dir) {
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Ok(m) if m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0 => {
            Ok(true)
        }
        _ => Err("The profile catalog must be a private directory owned by you.".into()),
    }
}
fn path(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if id.len() != 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Choose the full profile SHA-256 from the local catalog.".into());
    }
    Ok(dir.join(format!("{id}.json")))
}
fn entry(dir: &Path, id: &str) -> Result<Template, String> {
    let path = path(dir, id)?;
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "Profile unavailable. Refresh the catalog.")?;
    let meta = f.metadata().map_err(err)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err("Expected a small regular profile file.".into());
    }
    let mut buf = String::new();
    f.take(LIMIT + 1).read_to_string(&mut buf).map_err(err)?;
    let t = Template::parse(&buf)?;
    if t.digest() != id || t.is_vault() {
        return Err("Profile changed. Review the original file again.".into());
    }
    Ok(t)
}
fn put(dir: &Path, t: &Template, pin: &str) -> Result<String, String> {
    if t.is_vault() {
        return Err("Vault workspaces are private.".into());
    }
    t.reviewed(pin)?;
    let dest = path(dir, pin)?;
    checked_dir(dir, true)?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "Cannot prepare a private profile.")?;
    let tmp = dir.join(format!(".new-{}", hex(&random)));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(err)?;
    let result = (|| {
        f.write_all(t.json().as_bytes()).map_err(err)?;
        f.sync_all().map_err(err)?;
        match fs::hard_link(&tmp, &dest) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                entry(dir, pin)?;
            }
            Err(e) => return Err(err(e)),
        }
        Ok(pin.to_owned())
    })();
    let _ = fs::remove_file(&tmp);
    result
}
pub fn add(t: &Template, pin: &str) -> Result<String, String> {
    let id=put(&root(), t, pin)?;
    crate::sandbox::templates::definitions::pin(pin,&crate::sandbox::templates::manifest::Manifest::app(t.clone()))?;
    Ok(id)
}
pub fn get_profile(pin: &str) -> Result<Template, String> {
    let d = root();
    checked_dir(&d, false)?;
    entry(&d, pin)
}
pub fn remove(pin: &str) -> Result<(), String> {
    let d = root();
    checked_dir(&d, false)?;
    fs::remove_file(path(&d, pin)?).map_err(err)
}
pub fn list() -> Result<Vec<Template>, String> {
    let d = root();
    if !checked_dir(&d, false)? {
        return Ok(vec![]);
    }
    let mut rows = vec![];
    for item in fs::read_dir(&d).map_err(err)? {
        let name = item.map_err(err)?.file_name();
        if let Some(pin) = name.to_str().and_then(|s| s.strip_suffix(".json")) {
            if path(&d, pin).is_ok() {
                rows.push(entry(&d, pin).map_err(|e| format!("Profile {pin}: {e}"))?)
            }
        }
    }
    rows.sort_by_cached_key(|t| {
        (
            t.label.to_lowercase(),
            std::cmp::Reverse(t.revision()),
            t.digest(),
        )
    });
    Ok(rows)
}

const HELP: &str = "Workspace profiles · personal apps on this Mac
  deskvm profile browser LABEL [HOST] | terminal LABEL | check LABEL SSH_ALIAS SHARE
  deskvm profile describe FILE PURPOSE USE_WHEN STOP_WHEN
  deskvm profile review FILE
  deskvm profile add FILE REVIEWED_SHA256
  deskvm profile list | show SHA256 | export SHA256
  deskvm profile create NAME SHA256 | remove SHA256
  deskvm personal manage
A profile shares setup only. Guidance is visible to recipients. Never include credentials.
For an agent project use deskvm workspace template and review a separate connection.";

pub fn cli(args: &[String]) -> Result<String, String> {
    let a: Vec<_> = args.iter().map(String::as_str).collect();
    let pretty = |t: &Template| serde_json::to_string_pretty(t).unwrap();
    match a.as_slice() {
        [] | ["help"] | ["--help"] => Ok(HELP.into()),
        ["browser" | "terminal" | "check", ..] => super::cli(
            &std::iter::once("template".to_string())
                .chain(args.iter().cloned())
                .collect::<Vec<_>>(),
        ),
        ["review", file] => {
            let t = read(Path::new(file))?;
            if t.is_vault() {
                return Err("Private vault.".into());
            }
            t.check_image()?;
            Ok(format!(
                "{}\n\nReviewed SHA-256  {}",
                t.summary(),
                t.digest()
            ))
        }
        ["describe", file, p, u, s] => {
            let mut t = read(Path::new(file))?;
            t.guidance = Some(Guidance::new(p, u, s)?);
            t.validate()?;
            Ok(pretty(&t))
        }
        ["add", file, pin] => add(&read(Path::new(file))?, pin),
        ["show", pin] => Ok(get_profile(pin)?.summary()),
        ["export", pin] => Ok(pretty(&get_profile(pin)?)),
        ["create", name, pin] => {
            let t = get_profile(pin)?;
            t.reviewed(pin)?;
            let (id,m)=crate::sandbox::templates::manifest::Manifest::checkout(pin,get_profile)?;
            if m.app_target()?.digest()!=*pin {
                return Err("This workspace changed. Review the latest manifest before creating an instance.".into());
            }
            Ok(deploy(name,&m,&id.id)?.display().to_string())
        }
        ["remove", pin] => {
            remove(pin)?;
            Ok(
                "Removed the profile. Existing workspaces and external grants are unchanged."
                    .into(),
            )
        }
        ["list"] => {
            let items: Vec<_> = list()?
                .into_iter()
                .map(|t| {
                    serde_json::json!({
                "label":t.label,"revision":t.revision(),"kind":t.kind(),"guidance":t.guidance,
                "current_image":t.current_image(),"sha256":t.digest()})
                })
                .collect();
            Ok(serde_json::to_string_pretty(&items).unwrap())
        }
        _ => Err(HELP.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prior_recipes_keep_identity_and_guidance_is_reviewed() {
        let a = Template::browser("Owner", None);
        assert!(!a.json().contains("guidance"));
        assert_eq!(a, Template::parse(&a.json()).unwrap());
        let mut b = a.next_revision().unwrap();
        b.guidance = Some(Guidance::new("Manage access", "Ticket assigned", "Sign out").unwrap());
        assert!(a.changes(&b).unwrap().contains("guidance"));
        let d = b.digest();
        b.guidance.as_mut().unwrap().stop_when = "Stop".into();
        assert!(b.reviewed(&d).is_err());
        assert_eq!(Template::parse(&b.json()).unwrap(), b);
        for invalid in ["", "  ", "A\nB", "A\u{2068}B", &"x".repeat(161)] {
            assert!(Guidance::new("p", "u", invalid).is_err())
        }
    }
    #[test]
    fn private_catalog_is_immutable() {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let d = std::env::temp_dir().join(format!("deskvm-profile-test-{}", hex(&random)));
        let t = Template::terminal("Test", None);
        let pin = t.digest();
        assert!(put(&d, &t, &"b".repeat(64)).is_err());
        assert!(!d.exists());
        for _ in 0..2 {
            assert_eq!(put(&d, &t, &pin).unwrap(), pin)
        }
        assert!(entry(&d, "../foo").is_err());
        let file = path(&d, &pin).unwrap();
        fs::write(&file, Template::browser("Other", None).json()).unwrap();
        assert!(entry(&d, &pin).is_err());
        assert!(put(&d, &t, &pin).is_err());
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("no-such-file", &file).unwrap();
        assert!(entry(&d, &pin).is_err());
        fs::remove_file(&file).unwrap();
        fs::remove_dir(d).unwrap()
    }
}
