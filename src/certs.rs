//! Trusted certificates for every VM: CA certificates the owner picks (for example a corporate
//! TLS-inspection root) are installed in each guest's system CA store and in Firefox's policy, so
//! HTTPS works behind TLS inspection. They live in `<vms root>/certs/NAME.crt` (PEM, one
//! certificate per file). A file is used rather than the Mac keychain (reading it is blocked by
//! policy on the owner's Mac).
//!
//! Guests are brought in line by the SSH monitor (`ensure`), keyed by a hash of the set, so a
//! change reaches running VMs within seconds and stopped VMs when they next start.

use super::*;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Duration;

pub(crate) fn dir() -> PathBuf {
    vms_root().join("certs")
}

pub(crate) struct Cert {
    pub(crate) name: String,
    pub(crate) subject: String,
    pub(crate) expires: String,
}

fn openssl(args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut child = Command::new("/usr/bin/openssl")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let (Some(mut stdin), Some(data)) = (child.stdin.take(), input) {
        let _ = stdin.write_all(data);
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("openssl failed").to_string())
    }
}

/// The PEM blocks of a file (PEM bundle or a single DER certificate).
fn pem_blocks(data: &[u8]) -> Result<Vec<String>, String> {
    let text = String::from_utf8_lossy(data);
    let mut blocks = Vec::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line == "-----BEGIN CERTIFICATE-----" {
            cur = Some(format!("{line}\n"));
        } else if let Some(c) = cur.as_mut() {
            c.push_str(line);
            c.push('\n');
            if line == "-----END CERTIFICATE-----" {
                blocks.push(cur.take().unwrap());
            }
        }
    }
    if blocks.is_empty() {
        let pem = openssl(&["x509", "-inform", "der", "-outform", "pem"], Some(data))
            .map_err(|_| "not a certificate (expected PEM or DER, .crt/.pem/.cer)".to_string())?;
        blocks.push(String::from_utf8_lossy(&pem).into_owned());
    }
    for b in &blocks {
        openssl(&["x509", "-noout"], Some(b.as_bytes())).map_err(|e| format!("not a valid certificate: {e}"))?;
    }
    Ok(blocks)
}

fn clean_name(stem: &str) -> String {
    let s: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "certificate".into() } else { s }
}

/// Add the certificates in `path`; returns the names given to them.
pub(crate) fn add(path: &Path) -> Result<Vec<String>, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let blocks = pem_blocks(&data)?;
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    let stem = clean_name(&path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let mut names = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let base = if blocks.len() > 1 { format!("{stem}-{}", i + 1) } else { stem.clone() };
        let mut name = base.clone();
        let mut n = 2;
        while dir().join(format!("{name}.crt")).exists() {
            if std::fs::read_to_string(dir().join(format!("{name}.crt"))).ok().as_deref() == Some(b.as_str()) {
                break; // the same certificate again: keep one copy
            }
            name = format!("{base}-{n}");
            n += 1;
        }
        std::fs::write(dir().join(format!("{name}.crt")), b).map_err(|e| e.to_string())?;
        names.push(name);
    }
    Ok(names)
}

pub(crate) fn remove(name: &str) -> Result<(), String> {
    if !valid_cert_name(name) {
        return Err(format!("no certificate named {name}"));
    }
    std::fs::remove_file(dir().join(format!("{name}.crt"))).map_err(|e| format!("{name}: {e}"))
}

fn valid_cert_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// (name, PEM) of every certificate, sorted by name.
fn all_pem() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(dir())
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let name = p.file_stem()?.to_string_lossy().into_owned();
                    (p.extension()? == "crt" && valid_cert_name(&name)).then_some(())?;
                    Some((name, std::fs::read_to_string(&p).ok()?))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

pub(crate) fn list() -> Vec<Cert> {
    all_pem()
        .into_iter()
        .map(|(name, pem)| {
            let info = openssl(&["x509", "-noout", "-subject", "-enddate", "-nameopt", "oneline"], Some(pem.as_bytes()))
                .map(|o| String::from_utf8_lossy(&o).into_owned())
                .unwrap_or_default();
            let mut subject = String::new();
            let mut expires = String::new();
            for l in info.lines() {
                if let Some(s) = l.strip_prefix("subject=") {
                    // "C = US, O = Acme, CN = Acme Root" → prefer the CN.
                    let s = s.trim();
                    subject = s.split(", ").find_map(|p| p.strip_prefix("CN = ")).unwrap_or(s).trim().to_string();
                } else if let Some(e) = l.strip_prefix("notAfter=") {
                    expires = e.trim().to_string();
                }
            }
            Cert { name, subject, expires }
        })
        .collect()
}

/// A short fingerprint of the whole set (empty set included, so removing the last one syncs).
fn set_hash(certs: &[(String, String)]) -> String {
    let mut h = DefaultHasher::new();
    certs.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// The guest script that makes its trusted set exactly `certs`.
fn install_script(certs: &[(String, String)]) -> String {
    let hash = set_hash(certs);
    let mut s = String::from(
        r#"set -e
want=__HASH__
[ "$(cat /etc/deskvm/certs/.hash 2>/dev/null)" = "$want" ] && exit 0
sudo rm -rf /etc/deskvm/certs
sudo mkdir -p /etc/deskvm/certs
"#,
    )
    .replace("__HASH__", &hash);
    for (name, pem) in certs {
        s += &format!("sudo tee /etc/deskvm/certs/{name}.crt >/dev/null <<'DESKVM_CERT'\n{}DESKVM_CERT\n", pem);
    }
    s += r#"if command -v update-ca-certificates >/dev/null; then
  sudo rm -rf /usr/local/share/ca-certificates/deskvm
  sudo mkdir -p /usr/local/share/ca-certificates/deskvm
  for f in /etc/deskvm/certs/*.crt; do [ -f "$f" ] && sudo cp "$f" /usr/local/share/ca-certificates/deskvm/; done
  sudo update-ca-certificates --fresh >/dev/null 2>&1
elif command -v update-ca-trust >/dev/null; then
  sudo rm -f /etc/pki/ca-trust/source/anchors/deskvm-*.crt
  for f in /etc/deskvm/certs/*.crt; do [ -f "$f" ] && sudo cp "$f" "/etc/pki/ca-trust/source/anchors/deskvm-$(basename "$f")"; done
  sudo update-ca-trust
fi
# Firefox keeps its own store: install the same certificates through its enterprise policy.
sudo mkdir -p /etc/firefox/policies
sudo python3 - <<'DESKVM_PY'
import glob, json, os
p = "/etc/firefox/policies/policies.json"
try:
    doc = json.load(open(p))
except Exception:
    doc = {}
pol = doc.setdefault("policies", {})
certs = pol.setdefault("Certificates", {})
keep = [c for c in certs.get("Install", []) if not str(c).startswith("/etc/deskvm/certs/")]
ours = sorted(glob.glob("/etc/deskvm/certs/*.crt"))
certs["Install"] = keep + ours
if not certs["Install"]:
    del certs["Install"]
if not certs:
    del pol["Certificates"]
json.dump(doc, open(p + ".new", "w"), indent=2)
os.replace(p + ".new", p)
DESKVM_PY
echo "$want" | sudo tee /etc/deskvm/certs/.hash >/dev/null
echo synced
"#;
    s
}

static SYNCED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Bring one guest in line with the current set (cheap when nothing changed).
pub(crate) fn ensure(cfg: &Config) {
    let certs = all_pem();
    let hash = set_hash(&certs);
    if SYNCED.lock().unwrap().get(&cfg.name) == Some(&hash) {
        return;
    }
    match ops::ssh_run(cfg, &install_script(&certs), Duration::from_secs(60)) {
        Ok(out) => {
            if out.contains("synced") {
                vm_log(cfg, &format!("trusted certificates installed ({})", certs.len()));
            }
            SYNCED.lock().unwrap().insert(cfg.name.clone(), hash);
        }
        Err(e) => vm_log(cfg, &format!("trusted certificates: {e}")),
    }
}

/// Forget what was synced, so the monitor pushes the new set to every running guest.
pub(crate) fn changed() {
    SYNCED.lock().unwrap().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("Corp Root CA (2024)"), "Corp-Root-CA--2024");
        assert_eq!(clean_name("***"), "certificate");
        assert!(valid_cert_name("a-b_c1"));
        assert!(!valid_cert_name("../x"));
    }

    #[test]
    fn script_carries_every_cert_and_the_hash() {
        let certs = vec![("a".to_string(), "PEM-A\n".to_string()), ("b".to_string(), "PEM-B\n".to_string())];
        let s = install_script(&certs);
        assert!(s.contains("/etc/deskvm/certs/a.crt") && s.contains("PEM-B"));
        assert!(s.contains(&set_hash(&certs)));
        assert_ne!(set_hash(&certs), set_hash(&[]));
    }
}
