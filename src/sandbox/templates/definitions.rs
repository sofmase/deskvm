//! One local document per workspace. A named workspace can advance without
//! changing an instance or an existing grant. Only public configuration lives here.
use super::{manifest::Manifest, *};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pin {
    pub id: String,
    pub revision: String,
}

fn db_error(_: rusqlite::Error) -> String {
    "Cannot read or update workspace definitions.".into()
}
fn check(s: &str) -> Result<()> {
    if !projects::valid_id(s) {
        return Err("Use a full workspace ID.".into());
    }
    Ok(())
}
fn open() -> Result<Connection> {
    let dir = vms_root().join(".workspace-definitions-v1");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let md = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
    if !md.is_dir()
        || md.uid() != unsafe { libc::geteuid() }
        || md.permissions().mode() & 0o077 != 0
    {
        return Err("Choose a private workspace directory.".into());
    }
    let path = dir.join("sources.sqlite");
    if !path.try_exists().map_err(|e| e.to_string())? {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    let md = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if !md.is_file()
        || md.uid() != unsafe { libc::geteuid() }
        || md.permissions().mode() & 0o077 != 0
    {
        return Err("Invalid workspace catalog.".into());
    }
    let db = Connection::open(path).map_err(db_error)?;
    db.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(db_error)?;
    if db
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .map_err(db_error)?
        == 0
    {
        db.execute_batch("BEGIN IMMEDIATE;
        CREATE TABLE IF NOT EXISTS versions(rev TEXT PRIMARY KEY,body TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS definitions(id TEXT PRIMARY KEY,rev TEXT NOT NULL,listed INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS links(alias TEXT PRIMARY KEY,workspace TEXT NOT NULL,rev TEXT NOT NULL); PRAGMA user_version=1; COMMIT;").map_err(db_error)?;
    }
    Ok(db)
}
fn head(db: &Connection, key: &str) -> Result<Option<Pin>> {
    check(key)?;
    db.query_row("SELECT id,rev FROM definitions WHERE id=coalesce((SELECT workspace FROM links WHERE alias=?1),?1)",[key],
       |r|Ok(Pin{id:r.get(0)?,revision:r.get(1)?})).optional().map_err(db_error)
}
fn read(db: &Connection, revision: &str) -> Result<Manifest> {
    let body: String = db
        .query_row("SELECT body FROM versions WHERE rev=?", [revision], |r| {
            r.get(0)
        })
        .map_err(db_error)?;
    if sessions::digest(body.as_bytes()) != revision {
        return Err("Workspace revision is damaged.".into());
    }
    Manifest::parse(body.as_bytes())
}
pub fn get(id: &str) -> Result<Option<(Pin, Manifest)>> {
    let db = open()?;
    head(&db, id)?
        .map(|p| Ok((p.clone(), read(&db, &p.revision)?)))
        .transpose()
}
pub fn by_revision(revision: &str) -> Result<Manifest> {
    check(revision)?;
    read(&open()?, revision)
}
pub fn frozen(pin: &Pin) -> Result<Manifest> {
    check(&pin.id)?;
    let db = open()?;
    read(&db, &pin.revision)
}
pub fn bound(alias: &str) -> Result<Option<Pin>> {
    check(alias)?;
    open()?
        .query_row(
            "SELECT workspace,rev FROM links WHERE alias=?",
            [alias],
            |r| {
                Ok(Pin {
                    id: r.get(0)?,
                    revision: r.get(1)?,
                })
            },
        )
        .optional()
        .map_err(db_error)
}
pub fn approval_current(alias: &str) -> Result<bool> {
    let Some(bound) = bound(alias)? else {
        return Ok(true);
    };
    Ok(get(alias)?.is_some_and(|(current, _)| current == bound))
}
pub fn listed() -> Result<Vec<(Pin, Manifest)>> {
    let db = open()?;
    let mut stmt = db
        .prepare("SELECT id,rev FROM definitions WHERE listed=1 ORDER BY rowid")
        .map_err(db_error)?;
    let ids = stmt
        .query_map([], |r| {
            Ok(Pin {
                id: r.get(0)?,
                revision: r.get(1)?,
            })
        })
        .map_err(db_error)?;
    ids.map(|id| {
        let pin = id.map_err(db_error)?;
        Ok((pin.clone(), read(&db, &pin.revision)?))
    })
    .collect()
}
pub fn fresh_id() -> Result<String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| "Could not allocate a workspace ID.")?;
    Ok(sessions::digest(&raw))
}
pub fn revision(m: &Manifest) -> Result<String> {
    Ok(sessions::digest(encode(m)?.as_bytes()))
}
fn encode(m: &Manifest) -> Result<String> {
    let body = serde_json::to_string(m).map_err(|e| e.to_string())?;
    if body.len() > LIMIT as usize {
        return Err("Manifest is too large to store.".into());
    }
    Ok(body)
}
// Import is idempotent. A caller holding an older reviewed source can pin
// that exact revision, but cannot use import to replace an edited head.
pub fn pin(id: &str, m: &Manifest) -> Result<Pin> {
    write(id, m, None, false, None)
}
pub fn link(alias: &str, id: &str, m: &Manifest) -> Result<Pin> {
    check(alias)?;
    write(id, m, None, false, Some(alias))
}
pub fn save(id: &str, m: &Manifest, expected: &str) -> Result<Pin> {
    m.plan()?;
    write(id, m, Some(expected), true, None)
}
fn write(
    id: &str,
    m: &Manifest,
    expected: Option<&str>,
    listed: bool,
    alias: Option<&str>,
) -> Result<Pin> {
    check(id)?;
    let body = encode(m)?;
    let revision = sessions::digest(body.as_bytes());
    let mut db = open()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let prior = head(&tx, id)?;
    let key = prior.as_ref().map_or(id, |p| p.id.as_str());
    if let Some(token) = expected {
        if prior.as_ref().map_or("-", |p| p.revision.as_str()) != token {
            return Err("The workspace changed. Reopen the latest revision before saving.".into());
        }
        if let Some(ref p) = prior {
            let old = read(&tx, &p.revision)?;
            if old.kind() != m.kind() {
                return Err("Create a new workspace to switch its kind.".into());
            }
        }
    }
    tx.execute(
        "INSERT OR IGNORE INTO versions VALUES(?1,?2)",
        params![revision, body],
    )
    .map_err(db_error)?;
    read(&tx, &revision)?;
    tx.execute(
        "INSERT OR IGNORE INTO definitions VALUES(?1,?2,?3)",
        params![key, revision, listed],
    )
    .map_err(db_error)?;
    if expected.is_some() {
        tx.execute(
            "UPDATE definitions SET rev=?2, listed=1 WHERE id=?1",
            params![key, revision],
        )
        .map_err(db_error)?;
    }
    if let Some(a) = alias {
        tx.execute(
            "INSERT OR IGNORE INTO links VALUES(?1,?2,?3)",
            params![a, key, revision],
        )
        .map_err(db_error)?;
        let ok: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM links WHERE alias=?1 AND workspace=?2 AND rev=?3)",
                params![a, key, revision],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        if !ok {
            return Err("A workspace reference cannot be rebound.".into());
        }
    }
    let pin = Pin {
        id: key.into(),
        revision,
    };
    tx.commit().map_err(db_error)?;
    Ok(pin)
}
