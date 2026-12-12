//! One reviewed baseline with a separate directory for each repository.
//! Paths are chosen by the owner. The chat only names the development source.
use super::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) fn preview(roots: &[PathBuf]) -> Result<(Vec<u8>, Value), String> {
    if !(1..=12).contains(&roots.len()) {
        return Err("Choose 1–12 Git roots.".into());
    }
    let mut folders = BTreeMap::new();
    for root in roots {
        let path = root
            .canonicalize()
            .map_err(|_| "Choose existing Git folders.")?;
        let alias = path
            .file_name()
            .and_then(|x| x.to_str())
            .ok_or("Choose folders with UTF-8 names.")?
            .to_string();
        if alias.len() > 96
            || alias.starts_with('.')
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_ .".contains(&b))
            || alias.trim() != alias
        {
            return Err("Use short repository names with letters, numbers, spaces, dots, hyphens or underscores.".into());
        }
        if folders
            .insert(alias.to_ascii_lowercase(), (alias, path))
            .is_some()
        {
            return Err("Each repository needs its own distinct folder name.".into());
        }
    }
    let mut sources = Vec::new();
    let mut files = Vec::new();
    let mut skipped = Vec::new();
    let mut total = 0;
    let mut summary = Vec::new();
    let mut raw = Vec::new();
    raw.extend_from_slice(b"DVMBASE1");
    for (_, (alias, path)) in folders {
        let top = git_output(&path, &["rev-parse", "--show-toplevel"])?;
        let here = path
            .to_str()
            .filter(|s| !s.chars().any(char::is_control))
            .ok_or("Unsupported repository path.")?;
        if top != format!("{here}\n").as_bytes() {
            return Err("Choose each Git root itself. A subfolder cannot share its parent.".into());
        }
        let (packed, meta) = capture(&path, "HEAD", &[])?;
        let commit = meta["commit"].as_str().ok_or("Missing commit.")?;
        summary.push(format!("{here:?} @ {commit} → /workspace/{alias}"));
        sources.push(json!({"folder":alias,"commit":commit,"baseline":meta["baseline"]}));
        for v in meta["skipped"]
            .as_array()
            .ok_or("Missing file exclusions.")?
        {
            skipped.push(format!(
                "{alias}/{}",
                v.as_str().ok_or("Invalid skipped path.")?
            ));
        }
        for (name, executable, bytes) in review::entries(&packed)? {
            let name = format!("{alias}/{name}");
            if !safe_path(&name) {
                return Err("Path too long after adding repository folder.".into());
            }
            check_size(files.len(), bytes.len(), &mut total)?;
            write_entry(&mut raw, &name, executable, bytes.len(), &mut &bytes[..])
                .map_err(|e| e.to_string())?;
            files.push(json!({"path":name,"executable":executable,"bytes":bytes.len()}));
        }
    }
    // Bind even a change of revision which retained byte-identical files.
    let pin = digest(&serde_json::to_vec(&sources).map_err(|e| e.to_string())?);
    let mut archive = flate2::GzBuilder::new()
        .comment(pin.as_bytes())
        .write(Vec::new(), Compression::fast());
    archive.write_all(&raw).map_err(|e| e.to_string())?;
    let packed = archive.finish().map_err(|e| e.to_string())?;
    let meta = json!({"repository":summary.join("\n"),"sources":sources,"files":files,
        "bytes":total,"skipped":skipped,"baseline":digest(&packed)});
    Ok((packed, meta))
}

pub(crate) fn prepare(roots: &[PathBuf], reviewed: Option<&str>) -> Result<Value, String> {
    let (packed, meta) = preview(roots)?;
    if let Some(id) = reviewed {
        if !valid_id(id) || meta["baseline"] != id {
            return Err("The repository set or a commit changed. Review all files again.".into());
        }
        publish(&packed, id)?;
    }
    Ok(meta)
}

pub(crate) fn choose(mtm: objc2::MainThreadMarker) -> Result<Vec<PathBuf>, String> {
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(true);
    panel.setMessage(Some(&crate::ns("Choose Git folders. Multiple folders share their latest commits in separate directories. Review every file before sharing.")));
    if panel.runModal() != NSModalResponseOK {
        return Err("Folder selection canceled. No files were shared.".into());
    }
    let urls = panel.URLs();
    if !(1..=12).contains(&urls.count()) {
        return Err("Select 1–12 Git roots.".into());
    }
    (0..urls.count())
        .map(|n| {
            urls.objectAtIndex(n)
                .path()
                .map(|p| PathBuf::from(p.to_string()))
                .ok_or_else(|| "Select local Git folders.".into())
        })
        .collect()
}

pub(super) fn cli(args: &[String]) -> Result<(), String> {
    let (paths, pin) = match args {
        [a, paths @ ..] if a == "bundle-preview" => (paths, None),
        [a, id, paths @ ..] if a == "bundle-save" => (paths, Some(id.as_str())),
        _ => return Err("Use project bundle-preview ROOT... or bundle-save DIGEST ROOT...".into()),
    };
    let roots = paths.iter().map(PathBuf::from).collect::<Vec<_>>();
    println!("{}", prepare(&roots, pin)?);
    Ok(())
}
