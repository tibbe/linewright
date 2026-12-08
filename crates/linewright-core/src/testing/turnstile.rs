use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

/// A FIFO that a fake program or a command waits at until the test lets it
/// through: each turn lets one wait through, whether the wait begins before
/// or after it.
pub struct Turnstile {
    path: PathBuf,
    /// Held open for reading and writing, so that what a turn writes
    /// outlives it until a wait reads it, and a wait's open does not block
    /// on a writer (<https://man7.org/linux/man-pages/man7/fifo.7.html>).
    held: std::fs::File,
}

impl Turnstile {
    /// A turnstile at `path`, letting nothing through yet.
    pub fn new(path: impl Into<PathBuf>) -> Turnstile {
        let path = path.into();
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap_or_else(|e| panic!("running mkfifo {}: {e}", path.display()));
        assert!(made.success(), "mkfifo {} failed, {made}", path.display());
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
            .open(&path)
            .unwrap_or_else(|e| panic!("opening {}: {e}", path.display()));
        Turnstile { path, held }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A shell command that waits at it until let through.
    pub fn shell_wait(&self) -> String {
        format!(
            "dd if='{}' of=/dev/null bs=1 count=1 2> /dev/null",
            self.path.display()
        )
    }

    /// Lets one wait at it through.
    pub fn turn(&self) {
        (&self.held)
            .write_all(b"\n")
            .unwrap_or_else(|e| panic!("turning {}: {e}", self.path.display()));
    }
}

/// Waits at the [`Turnstile`] at `path` until it lets the wait through.
pub fn wait_at_turnstile(path: &Path) -> std::io::Result<()> {
    let mut turn = [0; 1];
    std::io::Read::read_exact(&mut std::fs::File::open(path)?, &mut turn)
}
