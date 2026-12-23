//! Minimal tracing event collector for `linewright-db` tests without
//! depending on `tracing-subscriber`.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use tracing::Subscriber;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};

/// Captured log lines grouped with their level.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<(tracing::Level, String)>>>);

struct Formatter(String);

impl Visit for Formatter {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        let _ = write!(self.0, "{}={value:?}", field.name());
    }
}

struct Collector(Log);

impl Subscriber for Collector {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut visitor = Formatter(String::new());
        event.record(&mut visitor);
        self.0
            .0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), visitor.0));
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

impl Log {
    /// Captures tracing events on the current thread until the guard drops.
    pub fn capture() -> (Log, tracing::subscriber::DefaultGuard) {
        let log = Log::default();
        let guard = tracing::subscriber::set_default(Collector(log.clone()));
        (log, guard)
    }

    /// Lines recorded at `level` (e.g. `"WARN"`).
    pub fn lines(&self, level: &str) -> Vec<String> {
        let want: tracing::Level = level.parse().expect("valid tracing level");
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|(recorded, _)| *recorded == want)
            .map(|(_, line)| line.clone())
            .collect()
    }
}
