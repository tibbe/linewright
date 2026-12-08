use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

/// A FIFO that a fake program or a command waits at until the test lets it
/// through: each turn lets one wait through, whether the wait begins before
/// or after it.
pub struct Turnstile {
    path: PathBuf,
    held: std::fs::File,
}

impl Turnstile {
    /// A turnstile at `path`, letting nothing through yet.
    pub fn new(path: impl Into<PathBuf>) -> Turnstile {
        let path = path.into();
        let held = fifo(&path);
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

/// A FIFO made at `path`, held open for reading and writing, so that what is
/// written to it outlives its writer until it is read, and an open of it
/// does not block (<https://man7.org/linux/man-pages/man7/fifo.7.html>).
fn fifo(path: &Path) -> std::fs::File {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap_or_else(|e| panic!("running mkfifo {}: {e}", path.display()));
    assert!(made.success(), "mkfifo {} failed, {made}", path.display());
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed())
        .open(path)
        .unwrap_or_else(|e| panic!("opening {}: {e}", path.display()))
}

/// A FIFO that a command or a fake program rings, which the test waits on:
/// each wait takes one ring, whether the ring comes before or after it.
pub struct Bell {
    path: PathBuf,
    rings: tokio::net::unix::pipe::Receiver,
}

impl Bell {
    /// A bell at `path`, not rung yet.
    ///
    /// # Panics
    ///
    /// Outside a runtime.
    pub fn new(path: impl Into<PathBuf>) -> Bell {
        let path = path.into();
        let rings = tokio::net::unix::pipe::Receiver::from_file(fifo(&path))
            .unwrap_or_else(|e| panic!("listening at {}: {e}", path.display()));
        Bell { path, rings }
    }

    /// Its path, for a fake program to ring.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A shell command that rings it.
    pub fn shell_ring(&self) -> String {
        format!("echo > '{}'", self.path.display())
    }

    /// Returns once it has been rung.
    pub async fn rung(&mut self) {
        let mut ring = [0; 1];
        tokio::io::AsyncReadExt::read_exact(&mut self.rings, &mut ring)
            .await
            .unwrap_or_else(|e| panic!("listening at {}: {e}", self.path.display()));
    }
}

/// Waits at the [`Turnstile`] at `path` until it lets the wait through.
pub fn wait_at_turnstile(path: &Path) -> std::io::Result<()> {
    let mut turn = [0; 1];
    std::io::Read::read_exact(&mut std::fs::File::open(path)?, &mut turn)
}
