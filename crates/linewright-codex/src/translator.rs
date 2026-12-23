//! The lines `codex app-server` sends, turned into transcript records:
//! <https://developers.openai.com/codex/app-server#events>. Of the items a
//! thread completes, it records the prompts and the agent's messages; of
//! the threads, only the one the first turn started in, as sub-agents' work
//! is not yet told.

use linewright_core::domain::Timestamp;
use linewright_core::transcript::{self, Record, Thread};
use serde_json::Value;

use crate::protocol::{Item, ItemCompleted, TurnStartedNotification, method};

/// The translator of a session's lines.
#[derive(Default)]
pub struct Translator {
    /// The thread the first turn started in, once one has.
    main: Option<String>,
}

impl transcript::Translator for Translator {
    fn line(&mut self, native: &str) -> Vec<Record> {
        let Ok(message) = serde_json::from_str::<Value>(native) else {
            return vec![];
        };
        if message["method"] == method::TURN_STARTED {
            if self.main.is_none()
                && let Ok(started) =
                    serde_json::from_value::<TurnStartedNotification>(message["params"].clone())
            {
                self.main = Some(started.thread_id);
            }
            return vec![];
        }
        if message["method"] != method::ITEM_COMPLETED {
            return vec![];
        }
        let Ok(completed) = serde_json::from_value::<ItemCompleted>(message["params"].clone())
        else {
            return vec![];
        };
        if self
            .main
            .as_ref()
            .is_some_and(|main| *main != completed.thread_id)
        {
            return vec![];
        }
        let at = completed
            .completed_at_ms
            .and_then(Timestamp::from_timestamp_millis);
        match Item::of(&completed.item) {
            Item::AgentMessage(said) => vec![Record::Message {
                at,
                thread: Thread::Main,
                text: said.text,
            }],
            Item::UserMessage(told) => vec![Record::Context {
                at,
                thread: Thread::Main,
                text: told.text(),
            }],
            Item::Other => vec![],
        }
    }
}
