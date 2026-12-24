//! The change that takes out of the operator's settings that runs kept
//! each entry this release refuses there: a `session-env` that sets a
//! `LINEWRIGHT_*` variable, and a `session-pass-env` name or pattern that
//! starts with `LINEWRIGHT_`, which earlier releases accepted. No session of
//! this release is given any of those variables, so each run goes on as it
//! would with the settings it kept, which this release could not read.

use std::collections::BTreeMap;

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use sqlx::SqliteConnection;

use super::Migration;
use linewright_core::session_env::{OperatorEnv, PassEnv, held};

/// The change of the operator's settings that runs kept.
pub(super) const WITHOUT_RESERVED: Migration = Migration::Rows(without_reserved);

/// The operator's settings as a run kept them, read whatever their names.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    pass: Vec<String>,
    set: BTreeMap<String, String>,
}

fn without_reserved(conn: &mut SqliteConnection) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(async move {
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, env FROM operator_envs ORDER BY id")
                .fetch_all(&mut *conn)
                .await?;
        for (id, text) in rows {
            let kept: Kept = serde_json::from_str(&text)
                .with_context(|| format!("reading the operator's settings {id}"))?;
            let (pass_count, set_count) = (kept.pass.len(), kept.set.len());
            let pass: Vec<String> = kept
                .pass
                .into_iter()
                .filter(|name| PassEnv::new([name.clone()]).is_ok())
                .collect();
            let set: BTreeMap<String, String> = kept
                .set
                .into_iter()
                .filter(|(name, value)| held([(name.clone(), value.clone())]).is_ok())
                .collect();
            if (pass.len(), set.len()) == (pass_count, set_count) {
                continue;
            }
            let env: OperatorEnv = serde_json::from_value(json!({"pass": pass, "set": set}))
                .with_context(|| format!("reading the operator's settings {id} without"))?;
            replace(&mut *conn, id, &env)
                .await
                .with_context(|| format!("keeping the operator's settings {id} without"))?;
        }
        Ok(())
    })
}

/// Keeps `env` in place of the operator's settings `id`, under its SHA-256:
/// where other settings are kept as `env` already, the runs of `id` refer to
/// those, and `id` goes.
async fn replace(conn: &mut SqliteConnection, id: i64, env: &OperatorEnv) -> anyhow::Result<()> {
    let text = serde_json::to_string(env).context("writing the operator's settings")?;
    let hash = hex::encode(Sha256::digest(text.as_bytes()));
    let same: Option<i64> = sqlx::query_scalar("SELECT id FROM operator_envs WHERE hash = ?")
        .bind(&hash)
        .fetch_optional(&mut *conn)
        .await?;
    match same {
        Some(same) => {
            sqlx::query("UPDATE runs SET operator_env = ? WHERE operator_env = ?")
                .bind(same)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            sqlx::query("DELETE FROM operator_envs WHERE id = ?")
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
        None => {
            sqlx::query("UPDATE operator_envs SET hash = ?, env = ? WHERE id = ?")
                .bind(&hash)
                .bind(&text)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}
