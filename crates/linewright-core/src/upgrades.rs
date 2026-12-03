//! What a release makes once, as it starts, of what earlier releases did not
//! keep, where making it needs the store as well as the database.

pub mod filed;

use anyhow::Result;
use tracing::warn;

use crate::database::made::{self, Made};
use crate::runs::{Recorded, Runs};
use crate::store::Store;
use filed::{EarlierResult, Kept};

/// Makes the record of the issues that the runs an earlier release kept
/// filed, where the database lacks it, from their sessions' results and
/// the issues that Linewright's account opened in `store`. Where it made
/// it, it logs each run it left unmade, with why, oldest first.
///
/// # Errors
///
/// When the database or the store cannot be read, or
/// the database cannot be written, having made nothing.
pub async fn make_once(runs: &Runs, store: &dyn Store) -> Result<()> {
    if !made::lacks(runs.database(), Made::Filed).await? {
        return Ok(());
    }
    let mut earlier: Vec<Recorded> = runs
        .read()
        .await?
        .into_iter()
        .filter(|run| run.started_by.is_none())
        .collect();
    earlier.sort_by_key(|run| run.id);
    let opened = match earlier.iter().map(filed::opened_from).min() {
        Some(since) => store.issues_opened(since).await?,
        None => vec![],
    };
    let kept: Vec<(Recorded, Kept)> = earlier
        .into_iter()
        .map(|run| {
            let sessions = sessions_kept(&run);
            (run, sessions)
        })
        .collect();
    let filed = filed::filed(&kept, &opened);
    if runs.make_filed(&filed.made).await? {
        for unmade in &filed.unmade {
            warn!(
                run = %unmade.run,
                item = unmade.item.map(|item| item.0),
                reason = %unmade.why,
                "the issues that an earlier run filed are not recorded"
            );
        }
    }
    Ok(())
}

/// What the record of `run`'s sessions holds. A run with no session had
/// no result to file from.
fn sessions_kept(run: &Recorded) -> Kept {
    if run.sessions.is_empty() {
        return Kept::Asked(vec![]);
    }
    if run.sessions.iter().any(|session| !session.dir.is_dir()) {
        return Kept::Gone;
    }
    let results: Vec<EarlierResult> = run
        .sessions
        .iter()
        .filter_map(|session| EarlierResult::read(&session.dir))
        .collect();
    if results.is_empty() {
        Kept::NoResult
    } else {
        Kept::Asked(results)
    }
}
