// Packs games/craterline into a tar.gz that deskvm embeds and installs in its VMs.
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=games/craterline");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("craterline.tar.gz");
    let status = Command::new("tar")
        .args(["--exclude", "__pycache__", "--exclude", "*.pyc", "-czf"])
        .arg(&out)
        .args(["-C", "games", "craterline"])
        .env("COPYFILE_DISABLE", "1") // no macOS ._ files
        .status()
        .expect("tar");
    assert!(status.success(), "tar failed");
    // A version for the guest's marker file: FNV-1a over the archive's file contents.
    let mut h: u64 = 0xcbf29ce484222325;
    let mut files: Vec<_> = walk(std::path::Path::new("games/craterline"));
    files.sort();
    for f in files {
        for b in f.to_string_lossy().bytes().chain(std::fs::read(&f).unwrap()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    println!("cargo:rustc-env=CRATERLINE_VERSION={h:016x}");
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name == "__pycache__" || name.ends_with(".pyc") || name.starts_with('.') {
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
