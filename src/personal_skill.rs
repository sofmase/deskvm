//! Small offline installer for the personal app skill. Never overwrite a user-edited skill.
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};

const BODY: &str = include_str!("../skills/deskvm/SKILL.md");
const USAGE: &str = "deskvm skill show | install --dir SKILLS_DIRECTORY";
pub(crate) fn run(args: &[String]) -> Result<String, String> {
    match args {
        [] => Ok(USAGE.into()),
        [verb] if verb == "show" => Ok(BODY.trim_end().into()),
        [verb, flag, root] if verb == "install" && flag == "--dir" && !root.is_empty() => {
            let dir = Path::new(root).join("deskvm");
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            if dir.is_symlink() {
                return Err("Select a skills directory without a linked deskvm folder.".into());
            }
            let dest = dir.join("SKILL.md");
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o644)
                .open(&dest)
            {
                Ok(mut f) => {
                    f.write_all(BODY.as_bytes())
                        .and_then(|_| f.sync_all())
                        .map_err(|e| e.to_string())?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if dest.is_symlink()
                        || !dest.is_file()
                        || fs::read_to_string(&dest).ok().as_deref() != Some(BODY)
                    {
                        return Err("The skill already exists with different contents. Review it before replacing it.".into());
                    }
                }
                Err(e) => return Err(e.to_string()),
            }
            Ok(dest.display().to_string())
        }
        _ => Err(USAGE.into()),
    }
}
