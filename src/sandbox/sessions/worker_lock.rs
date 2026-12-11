//! Stable worker exclusion outside any live disk, checkpoint or restore attempt.
use super::*;
use std::os::fd::FromRawFd;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::os::unix::process::CommandExt;

const ENV: &str = "DESKVM_WORKER_LOCK_FD";
const MANAGED: &[u8] = b"deskvm-worker-v1\n";

fn path(root: &Path, id: &str) -> Result<PathBuf> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid workspace reference.".into());
    }
    let directory = root.join("worker-locks");
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    if !fs::symlink_metadata(&directory)
        .map_err(|e| e.to_string())?
        .is_dir()
    {
        return Err("Invalid worker-lock directory.".into());
    }
    Ok(directory.join(format!("{id}.lock")))
}

pub(super) struct Guard(File);
impl Guard {
    pub fn helper_inheritance(&self, enabled: bool) -> Result<()> {
        let flags = if enabled { 0 } else { libc::FD_CLOEXEC };
        if unsafe { libc::fcntl(self.0.as_raw_fd(),libc::F_SETFD,flags) } == -1 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(())
    }
    pub fn is_managed(&self) -> Result<bool> {
        let length = self.0.metadata().map_err(|e| e.to_string())?.len();
        if length == 0 {
            return Ok(false);
        }
        if length != MANAGED.len() as u64 {
            return Err("Unknown workspace worker exclusion format.".into());
        }
        let mut bytes = [0; MANAGED.len()];
        self.0
            .read_exact_at(&mut bytes, 0)
            .map_err(|e| e.to_string())?;
        if bytes != MANAGED {
            return Err("Unknown workspace worker exclusion format.".into());
        }
        Ok(true)
    }

    // Only call before the first launch in a newly created workspace directory.
    // Empty locks created for legacy cleanup must never gain this marker.
    pub fn mark_managed(&self) -> Result<()> {
        if !self.is_managed()? {
            self.0
                .write_all_at(MANAGED, 0)
                .and_then(|_| self.0.sync_all())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn acquire(root: &Path, id: &str) -> Result<Option<Self>> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(path(root, id)?)
            .map_err(|e| e.to_string())?;
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("Invalid worker-lock file.".into());
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(Self(file)));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(error.to_string())
        }
    }

    pub fn attach(&self, command: &mut Command) {
        let fd = self.0.as_raw_fd();
        command.env(ENV, fd.to_string());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    pub fn inherited(root: &Path, id: &str) -> Result<Self> {
        Self::inherited_mode(root, id, true)
    }

    // The owner has already cloned a legacy source under the all-slots idle
    // guard. Recovery keeps its stable exclusion without upgrading that marker.
    pub fn inherited_recovery(root: &Path, id: &str) -> Result<Self> {
        Self::inherited_mode(root, id, false)
    }

    fn inherited_mode(root: &Path, id: &str, managed: bool) -> Result<Self> {
        let fd = std::env::var(ENV)
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|fd| *fd >= 3)
            .ok_or("Missing workspace worker exclusion.")?;
        Self::adopt(root, id, fd, managed)
    }

    #[cfg(test)]
    fn from_fd(root: &Path, id: &str, fd: i32) -> Result<Self> {
        Self::adopt(root, id, fd, true)
    }

    fn adopt(root: &Path, id: &str, fd: i32, managed: bool) -> Result<Self> {
        // Restore close-on-exec before the worker can launch any helper process.
        let file = unsafe { File::from_raw_fd(fd) };
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error().to_string());
        }
        let actual = file.metadata().map_err(|e| e.to_string())?;
        let expected = fs::symlink_metadata(path(root, id)?).map_err(|e| e.to_string())?;
        if !actual.is_file()
            || !expected.is_file()
            || actual.dev() != expected.dev()
            || actual.ino() != expected.ino()
        {
            return Err("Workspace worker exclusion changed.".into());
        }
        // A genuinely inherited descriptor already owns this open-description
        // lock. This also rejects a separately opened descriptor while it is busy.
        if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("Workspace already has a live worker.".into());
        }
        let guard = Self(file);
        if !guard.is_managed()? && managed {
            return Err("Missing workspace worker exclusion marker.".into());
        }
        Ok(guard)
    }
}

// Drop only closes this reference. Never LOCK_UN or unlink: a child may still
// hold the same open-description lock after its parent broker has exited.

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("deskvm-worker-lock-{}", unique().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn acquire(&self, id: &str) -> Guard {
            let until = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(guard) = Guard::acquire(&self.0, id).unwrap() {
                    return guard;
                }
                assert!(Instant::now() < until, "closed worker lock stayed busy");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct TestChild(Child);
    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn child_holds_stable_exclusion_after_parent_reference_and_live_disk_are_gone() {
        let fixture = Fixture::new();
        let id = "a".repeat(32);
        let live = fixture.0.join(&id);
        fs::create_dir(&live).unwrap();
        let parent = fixture.acquire(&id);
        parent.mark_managed().unwrap();
        let inode = fs::metadata(path(&fixture.0, &id).unwrap()).unwrap().ino();
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-c", "import os,fcntl,sys; fcntl.flock(int(os.environ['DESKVM_WORKER_LOCK_FD']),fcntl.LOCK_EX|fcntl.LOCK_NB); print('ready',flush=True); sys.stdin.read()"])
            .stdin(Stdio::piped()).stdout(Stdio::piped());
        parent.attach(&mut command);
        let mut child = TestChild(command.spawn().unwrap());
        let mut ready = String::new();
        BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready, "ready\n");
        drop(parent);
        fs::remove_dir_all(&live).unwrap();
        fs::create_dir(&live).unwrap();
        assert!(Guard::acquire(&fixture.0, &id).unwrap().is_none());
        child.0.stdin.take();
        assert!(child.0.wait().unwrap().success());
        let _guard = fixture.acquire(&id);
        assert_eq!(
            fs::metadata(path(&fixture.0, &id).unwrap()).unwrap().ino(),
            inode
        );
    }

    #[test]
    fn inherited_descriptor_is_checked_and_cannot_leak_through_exec() {
        let fixture = Fixture::new();
        let id = "b".repeat(32);
        let parent = fixture.acquire(&id);
        parent.mark_managed().unwrap();
        let descriptor = unsafe { libc::dup(parent.0.as_raw_fd()) };
        assert!(descriptor >= 3);
        let child = Guard::from_fd(&fixture.0, &id, descriptor).unwrap();
        assert_eq!(
            unsafe { libc::fcntl(descriptor, libc::F_GETFD) } & libc::FD_CLOEXEC,
            libc::FD_CLOEXEC
        );
        drop(parent);
        assert!(Guard::acquire(&fixture.0, &id).unwrap().is_none());
        let other = "c".repeat(32);
        let _other_guard = fixture.acquire(&other);
        let wrong = unsafe { libc::dup(child.0.as_raw_fd()) };
        assert!(Guard::from_fd(&fixture.0, &other, wrong).is_err());
        drop(child);
        let _guard = fixture.acquire(&id);
    }

    #[test]
    fn links_and_invalid_references_do_not_replace_exclusion_files() {
        let fixture = Fixture::new();
        assert!(Guard::acquire(&fixture.0, "../escape").is_err());
        let id = "d".repeat(32);
        let lock = path(&fixture.0, &id).unwrap();
        let target = fixture.0.join("target");
        fs::write(&target, "untouched").unwrap();
        symlink(&target, &lock).unwrap();
        assert!(Guard::acquire(&fixture.0, &id).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");
    }

    #[test]
    fn legacy_and_partial_markers_never_prove_worker_retirement() {
        let fixture = Fixture::new();
        let id = "e".repeat(32);
        let guard = fixture.acquire(&id);
        assert!(!guard.is_managed().unwrap());
        let descriptor = unsafe { libc::dup(guard.0.as_raw_fd()) };
        assert!(Guard::from_fd(&fixture.0, &id, descriptor).is_err());
        guard.0.write_all_at(b"partial", 0).unwrap();
        assert!(guard.is_managed().is_err());
        assert!(guard.mark_managed().is_err());
    }
}
