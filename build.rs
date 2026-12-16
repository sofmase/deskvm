// Packs games/craterline into a tar.gz that deskvm embeds and installs in its VMs.
use std::process::Command;

fn main() {
    // games/craterline (Craterline) and guest/deskvm-coherence (Apps mode, built in the guest).
    pack("games", "craterline", "craterline.tar.gz", "CRATERLINE_VERSION");
    let coherence = pack("guest", "deskvm-coherence", "deskvm-coherence.tar.gz", "COHERENCE_VERSION");
    debian_agent(&coherence);
}

/// The Apps mode agent built on Debian 13 arm64 from these sources (tools/build-debian-agent.sh),
/// gzipped for DeskVM to install in Debian VMs; an empty file when DESKVM_DEBIAN_AGENT is unset.
fn debian_agent(version: &str) {
    println!("cargo:rerun-if-env-changed=DESKVM_DEBIAN_AGENT");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("deskvm-coherence-debian.gz");
    let dir = std::env::var("DESKVM_DEBIAN_AGENT").unwrap_or_default();
    if dir.is_empty() {
        std::fs::write(&out, b"").unwrap();
        return;
    }
    let dir = std::path::Path::new(&dir);
    let (bin, ver) = (dir.join("deskvm-coherence"), dir.join("deskvm-coherence.version"));
    println!("cargo:rerun-if-changed={}", bin.display());
    println!("cargo:rerun-if-changed={}", ver.display());
    let built = std::fs::read_to_string(&ver).unwrap_or_default();
    assert_eq!(
        built.trim(),
        version,
        "DESKVM_DEBIAN_AGENT ({}) holds an agent built from other sources than guest/deskvm-coherence; run tools/build-debian-agent.sh again",
        dir.display()
    );
    let gz = Command::new("gzip").args(["-9nc"]).arg(&bin).output().expect("gzip");
    assert!(gz.status.success() && !gz.stdout.is_empty(), "gzip {} failed", bin.display());
    std::fs::write(&out, gz.stdout).unwrap();
}

fn pack(parent: &str, name: &str, file: &str, env: &str) -> String {
    let dir = format!("{parent}/{name}");
    println!("cargo:rerun-if-changed={dir}");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(file);
    let status = Command::new("tar")
        .args(["--exclude", "__pycache__", "--exclude", "*.pyc", "--exclude", "target", "--exclude", ".*", "-czf"])
        .arg(&out)
        .args(["-C", parent, name])
        .env("COPYFILE_DISABLE", "1") // no macOS ._ files
        .status()
        .expect("tar");
    assert!(status.success(), "tar failed");
    // A version for the guest's marker file: FNV-1a over the archive's file contents.
    let mut h: u64 = 0xcbf29ce484222325;
    let mut files: Vec<_> = walk(std::path::Path::new(&dir));
    files.sort();
    for f in files {
        for b in f.to_string_lossy().bytes().chain(std::fs::read(&f).unwrap()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    println!("cargo:rustc-env={env}={h:016x}");
    format!("{h:016x}")
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name == "__pycache__" || name == "target" || name.ends_with(".pyc") || name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            v.extend(walk(&p));
        } else {
            println!("cargo:rerun-if-changed={}", p.display());
            v.push(p);
        }
    }
    v
}
