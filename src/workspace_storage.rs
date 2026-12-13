//! Local, owner-only creation history. It never grants access or selects a disk.
use super::{Config, list_vms, valid_name};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
};

const FILE: &str = ".disk-origin-v1.json";

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Origin {
    Firefox { recipe: String },
    Desktop { recipe: String },
    Clone { parent_id: String },
    Unknown,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    machine: String,
    origin: Origin,
}

fn machine(dir: &Path) -> Option<String> {
    let raw = fs::read(dir.join("machine-id")).ok()?;
    if raw.is_empty() {
        return None;
    }
    Some(
        Sha256::digest(raw)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}
fn pin(s: &str) -> bool {
    s.len() == 64
        && s.as_bytes()
            .iter()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
impl Origin {
    pub fn clean(firefox: bool, recipe: String) -> Self {
        if firefox {
            Self::Firefox { recipe }
        } else {
            Self::Desktop { recipe }
        }
    }
    pub fn parent(dir: &Path) -> Self {
        machine(dir).map_or(Self::Unknown, |parent_id| Self::Clone { parent_id })
    }
    pub fn save(self, dir: &Path) -> Result<(), String> {
        let machine = machine(dir).ok_or("Missing VM identity for creation history.")?;
        let bytes = serde_json::to_vec(&Record {
            machine,
            origin: self,
        })
        .map_err(|e| e.to_string())?;
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(dir.join(FILE))
            .and_then(|mut f| f.write_all(&bytes))
            .map_err(|e| format!("Cannot record disk origin: {e}"))
    }
    fn load(dir: &Path, id: &str) -> Option<Self> {
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join(FILE))
            .ok()?;
        let meta = f.metadata().ok()?;
        if !meta.is_file() || meta.len() > 2048 {
            return None;
        }
        let row: Record = serde_json::from_reader(f.take(2048)).ok()?;
        if row.machine != id || !pin(id) {
            return None;
        }
        let key = match &row.origin {
            Self::Desktop { recipe } | Self::Firefox { recipe } => recipe,
            Self::Clone { parent_id } if parent_id != id => parent_id,
            _ => return None,
        };
        pin(key).then_some(row.origin)
    }
    fn shares(&self, other: &Self) -> bool {
        matches!(self, Self::Firefox { .. } | Self::Desktop { .. }) && self == other
    }
    pub fn title(&self) -> String {
        match self {
            Self::Desktop { recipe } => format!("Debian · Desktop · {}", &recipe[..10]),
            Self::Firefox { recipe } => format!("Debian · Firefox · {}", &recipe[..10]),
            Self::Clone { parent_id } => format!("VM clone · {}", &parent_id[..10]),
            Self::Unknown => "Origin not recorded".into(),
        }
    }
}
#[derive(Debug, Serialize)]
pub(crate) struct Usage {
    pub capacity_bytes: u64,
    pub allocated_bytes: u64,
    pub private_bytes: Option<u64>,
}

// ATTR_CMNEXT_PRIVATESIZE is an off_t. Darwin places it directly after the
// four-byte size and 20-byte returned attribute set. No aligned u64 load.
fn private_size(file: &fs::File) -> Option<u64> {
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: libc::ATTR_CMNEXT_PRIVATESIZE,
    };
    let mut data = [0u32; 8];
    let status = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            std::ptr::addr_of_mut!(attrs).cast(),
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if status != 0 || data[0] != 32 || data[5] & libc::ATTR_CMNEXT_PRIVATESIZE == 0 {
        return None;
    }
    let n = data[6] as u64 | ((data[7] as u64) << 32);
    (n <= i64::MAX as u64).then_some(n)
}
fn size(n: u64) -> String {
    if n == 0 {
        "0 B".into()
    } else if n < 1024 {
        format!("{n} B")
    } else if n < 1 << 20 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else if n < 1 << 30 {
        format!("{:.1} MiB", n as f64 / 1048576.)
    } else {
        format!("{:.2} GiB", n as f64 / 1073741824.)
    }
}
pub fn usage(dir: &Path) -> Option<Usage> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("disk"))
        .ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file() {
        return None;
    }
    let allocated_bytes = m.blocks().saturating_mul(512);
    let private_bytes = private_size(&file).filter(|n| *n <= allocated_bytes);
    Some(Usage {
        capacity_bytes: m.len(),
        allocated_bytes,
        private_bytes,
    })
}
pub fn disk_label(dir: &Path) -> String {
    let Some(u) = usage(dir) else {
        return "Unavailable".into();
    };
    let alloc = size(u.allocated_bytes);
    match u.private_bytes {
        Some(p) => format!("{} private · {alloc} allocated incl. shared", size(p)),
        None => format!("{alloc} allocated incl. shared · private unknown"),
    }
}
#[derive(Serialize)]
pub(crate) struct Machine {
    pub vm: String,
    pub workspace: Option<String>,
    pub workspace_id: Option<String>,
    pub origin: Origin,
    pub parent_vm: Option<String>,
    pub direct_clones: Vec<String>,
    pub same_base: Vec<String>,
    pub same_definition: Vec<String>,
    pub disk: Option<Usage>,
    #[serde(skip)]
    id: String,
}
impl Machine {
    pub fn describe(&self, all: &[Machine]) -> String {
        let mut lines = vec![format!("VM   {}", self.vm)];
        if let Some(name) = &self.workspace {
            lines.push(format!("Workspace   {name}"))
        }
        lines.push(format!(
            "Created from   {}",
            self.parent_vm
                .as_deref()
                .map_or_else(|| self.origin.title(), |p| format!("VM {p}"))
        ));
        let others: Vec<_> = self
            .same_definition
            .iter()
            .filter(|name| !self.same_base.contains(name))
            .cloned()
            .collect();
        for (label, items) in [
            (
                "Same workspace setup, different or unknown disk origin",
                &others,
            ),
            ("Direct clones", &self.direct_clones),
            (
                "Other workspace VMs from the same clean base",
                &self.same_base,
            ),
        ] {
            if items.is_empty() {
                continue;
            }
            lines.push(format!("\n{label} ({})", items.len()));
            for name in items {
                let w = all
                    .iter()
                    .find(|r| &r.vm == name)
                    .and_then(|r| r.workspace.as_deref());
                lines.push(w.map_or_else(|| name.clone(), |label| format!("{label}  ·  {name}")));
            }
        }
        if self.direct_clones.is_empty()
            && self.same_base.is_empty()
            && others.is_empty()
            && self.parent_vm.is_none()
        {
            lines.push("\nNo related workspace VMs recorded.".into())
        }
        if !self.same_base.is_empty() {
            lines.push("\nA shared base gives each VM a clean starting point. Files and sign-ins live in each instance.".into());
        }
        if !self.direct_clones.is_empty() || matches!(self.origin, Origin::Clone { .. }) {
            lines.push("\nA direct clone can contain files and sign-ins from its source VM.".into())
        }
        lines.join("\n")
    }
}
fn relate(rows: &mut [Machine]) {
    for i in 0..rows.len() {
        let me = &rows[i];
        let unique = |id: &str| pin(id) && rows.iter().filter(|m| m.id == id).count() == 1;
        let parent = match &me.origin {
            Origin::Clone { parent_id } if unique(parent_id) => rows
                .iter()
                .find(|m| &m.id == parent_id)
                .map(|m| m.vm.clone()),
            _ => None,
        };
        let mut clones = vec![];
        let mut shared = vec![];
        let mut related = vec![];
        let known = unique(&me.id);
        for row in rows.iter().filter(|m| m.vm != me.vm) {
            if known && matches!(&row.origin,Origin::Clone{parent_id} if *parent_id==me.id) {
                clones.push(row.vm.clone());
            }
            if me.workspace_id.is_some() && row.workspace_id == me.workspace_id {
                related.push(row.vm.clone());
            }
            if row.workspace.is_some() && row.origin.shares(&me.origin) {
                shared.push(row.vm.clone());
            }
        }
        rows[i].parent_vm = parent;
        rows[i].same_base = shared;
        rows[i].same_definition = related;
        rows[i].direct_clones = clones;
    }
}
pub fn inventory() -> Vec<Machine> {
    let mut rows = vec![];
    for vm in list_vms().into_iter().filter(|vm| valid_name(vm)) {
        let Ok(cfg) = Config::load(&vm) else { continue };
        if cfg.personal.as_ref().is_some_and(|t| t.is_vault()) {
            continue;
        }
        let id = machine(&cfg.dir).unwrap_or_default();
        rows.push(Machine {
            origin: Origin::load(&cfg.dir, &id).unwrap_or(Origin::Unknown),
            workspace: cfg.personal.as_ref().map(|t| t.label.clone()),
            workspace_id: cfg.personal.as_ref().map(|t| crate::personal::binding(&vm).ok().flatten().map(|p|p.id).unwrap_or_else(||t.digest())),
            disk: usage(&cfg.dir),
            vm,
            id,
            parent_vm: None,
            direct_clones: vec![],
            same_base: vec![],
            same_definition: vec![],
        });
    }
    relate(&mut rows);
    rows
}
pub fn query(name: Option<&str>) -> Result<serde_json::Value, String> {
    let all = inventory();
    if let Some(n) = name {
        let item = all
            .iter()
            .find(|r| r.vm == n)
            .ok_or("Select a persistent VM or a workspace instance.")?;
        Ok(serde_json::json!(item))
    } else {
        Ok(serde_json::json!({"machines":all}))
    }
}
