use std::future::Future;
use std::sync::Arc;

use tracing_subscriber::fmt::TestWriter;
use tracing_subscriber::fmt::writer::MakeWriterExt;

#[derive(Clone)]
pub struct Log(Arc<tokio::sync::watch::Sender<Vec<u8>>>);

impl Default for Log {
    fn default() -> Self {
        Log(Arc::new(tokio::sync::watch::Sender::new(Vec::new())))
    }
}

impl Log {
    /// Captures what this thread logs until the guard is dropped, as well as
    /// writing it to the test's output. A `#[tokio::test]` runs every task on
    /// its one thread. It needs a global subscriber besides, such as each
    /// test's `test_log` attribute installs, for tracing to ask each thread's
    /// own whether a line is wanted
    /// (<https://docs.rs/tracing-core/latest/tracing_core/callsite/index.html#registering-callsites>).
    pub fn capture() -> (Log, tracing::subscriber::DefaultGuard) {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer((move || writer.clone()).and(TestWriter::with_stderr))
            .with_ansi(false)
            .finish();
        (log, tracing::subscriber::set_default(subscriber))
    }

    /// All that was logged.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }

    /// Returns once all that was logged is `done`.
    pub async fn until(&self, mut done: impl FnMut(&str) -> bool) {
        self.0
            .subscribe()
            .wait_for(|logged| done(&String::from_utf8_lossy(logged)))
            .await
            .expect("the log is kept");
    }

    /// The lines logged at `level`, such as `WARN`.
    pub fn lines(&self, level: &str) -> Vec<String> {
        String::from_utf8_lossy(&self.0.borrow())
            .lines()
            .filter(|line| line.split_whitespace().nth(1) == Some(level))
            .map(str::to_string)
            .collect()
    }
}

/// The messages logged at `level`, such as `WARN`, in `log`, a log written
/// with `--log-format json`.
pub fn json_messages(log: &str, level: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|line| line["level"] == level)
        .filter_map(|line| line["fields"]["message"].as_str().map(String::from))
        .collect()
}

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.send_modify(|logged| logged.extend_from_slice(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    pub fn usage_limit_warnings(&self) -> Vec<String> {
        self.lines("WARN")
            .into_iter()
            .filter(|line| line.contains("usage limit") && line.contains("2026-10-13 07:50:00"))
            .collect()
    }
}

/// Waits until `done` holds, failing the test if it doesn't within 10s.
pub async fn eventually(done: impl Fn() -> bool) {
    eventually_async(move || std::future::ready(done())).await;
}

/// [`eventually`], for a condition that is async.
#[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
pub async fn eventually_async<F: Future<Output = bool>>(done: impl Fn() -> F) {
    let waited = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !done().await {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(waited.is_ok(), "timed out waiting");
}

/// The keys `shown` and `answered`, both objects, have in common, each
/// checked to hold the same value in both.
pub fn shared(shown: &serde_json::Value, answered: &serde_json::Value) -> Vec<String> {
    let (shown, answered) = (shown.as_object().unwrap(), answered.as_object().unwrap());
    shown
        .iter()
        .filter_map(|(key, value)| {
            let other = answered.get(key)?;
            assert_eq!(value, other, "{key}: {shown:?} against {answered:?}");
            Some(key.clone())
        })
        .collect()
}
