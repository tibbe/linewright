use std::path::{Path, PathBuf};

use super::in_own_session::InOwnSession;
use super::world::World;

const CONFIG: &str = ".linewright/config.yaml";

/// The repository's file with `command` as its setup command.
pub fn setup_config(command: &str) -> String {
    format!("setup:\n  command: {}\n", serde_json::Value::from(command))
}

/// Ignores `node_modules` and sets `command` as the setup command.
pub async fn set_up_with(world: &World, command: &str) {
    let config = setup_config(command);
    let files = [(".gitignore", "node_modules/\n"), (CONFIG, config.as_str())];
    if let Err(e) = world
        .store
        .commit("maintainer", "main", &files, "Change")
        .await
    {
        panic!("setting up failed: {e:#}");
    }
}

/// A directory outside every clone, where setup commands leave marks.
pub struct Marks(tempfile::TempDir);

impl Default for Marks {
    fn default() -> Marks {
        Marks::new()
    }
}

impl Marks {
    pub fn new() -> Marks {
        Marks(tempfile::tempdir().unwrap())
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// A setup command that notes each build, then installs `node_modules/x`
    /// holding `version`.
    pub fn installing(&self, version: &str) -> String {
        format!(
            "echo built >> '{}'; mkdir -p node_modules && echo {version} > node_modules/x",
            self.path("builds").display()
        )
    }

    /// A shell command that leaves `sleep 1000` running in a session of
    /// its own, through `in_own_session`, its streams on `/dev/null` and
    /// its parent exited, and notes its ID as `name`. Once the process has
    /// started, the command notes whether it is running, for
    /// [`Marks::was_running`]. The command fails, the helper saying why on
    /// its error stream, if the process could not be left or was not
    /// running.
    pub fn leaving_a_process(&self, name: &str, in_own_session: InOwnSession) -> String {
        let pid = self.path(name);
        format!(
            "({} sh -c 'exec sleep 1000 > /dev/null 2>&1 < /dev/null' && \
             if kill -0 \"$(cat '{pid}')\"; then echo yes > '{was}'; else echo no > '{was}'; false; fi)",
            in_own_session.command(&pid),
            pid = pid.display(),
            was = self.was_running_path(name).display(),
        )
    }

    /// Whether the command [`Marks::leaving_a_process`] gave saw the
    /// process it noted as `name` running once it had started.
    pub fn was_running(&self, name: &str) -> bool {
        std::fs::read_to_string(self.was_running_path(name)).is_ok_and(|was| was.trim() == "yes")
    }

    fn was_running_path(&self, name: &str) -> PathBuf {
        self.path(&format!("{name}.was-running"))
    }

    /// Whether the process that [`Marks::leaving_a_process`] noted as
    /// `name` is running, as [`is_running`] says.
    pub fn is_running(&self, name: &str) -> bool {
        is_running(&self.path(name))
    }

    /// How many builds have run [`Marks::installing`]'s commands, or
    /// written a line to `builds` as they do.
    pub fn builds(&self) -> usize {
        std::fs::read_to_string(self.path("builds"))
            .unwrap_or_default()
            .lines()
            .count()
    }
}

/// Whether the process whose ID the file `noted` holds is running.
///
/// # Panics
///
/// When `noted` holds no process ID.
pub fn is_running(noted: &Path) -> bool {
    let held = std::fs::read_to_string(noted)
        .unwrap_or_else(|e| panic!("reading {}: {e}", noted.display()));
    let pid = held
        .trim()
        .parse()
        .ok()
        .and_then(rustix::process::Pid::from_raw)
        .unwrap_or_else(|| panic!("{} holds no process ID: {held:?}", noted.display()));
    rustix::process::test_kill_process(pid).is_ok()
}
