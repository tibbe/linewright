//! SQLite rows for OAuth clients.

use anyhow::Context as _;

use super::store::stored_redirect_uri;
use crate::database::{Database, parse_time, time_text};
use linewright_core::access::oauth::{Client, ClientId, RedirectUri};
use linewright_core::domain::Timestamp;

/// How Linewright came to know a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    Dynamic,
    MetadataDocument,
}

impl Registration {
    pub fn name(self) -> &'static str {
        match self {
            Registration::Dynamic => "dynamic",
            Registration::MetadataDocument => "metadata-document",
        }
    }

    /// The registration whose name is `name`, if one's is.
    pub fn named(name: &str) -> Option<Registration> {
        [Registration::Dynamic, Registration::MetadataDocument]
            .into_iter()
            .find(|registration| registration.name() == name)
    }
}

/// A client row loaded from the database.
#[derive(Clone, Debug)]
pub struct StoredClient {
    pub client: Client,
    pub fresh_until: Option<Timestamp>,
}

/// Reads the stored client row for `id`, if any.
pub async fn find(db: &Database, id: &str) -> anyhow::Result<Option<StoredClient>> {
    let row: Option<(Option<String>, String, Option<String>)> =
        sqlx::query_as("SELECT name, redirect_uris, fresh_until FROM clients WHERE id = ?")
            .bind(id)
            .fetch_optional(db.pool())
            .await
            .context("reading a client")?;
    let Some((name, uris, fresh_until)) = row else {
        return Ok(None);
    };
    let fresh_until = fresh_until.as_deref().map(parse_time).transpose()?;
    Ok(Some(StoredClient {
        client: Client {
            id: ClientId::of(id.to_string()),
            name,
            redirect_uris: uris_of(&uris)?,
        },
        fresh_until,
    }))
}

/// Keeps `client`, known by `registration` at `now`, and fresh until
/// `fresh_until` where it has a metadata document, in place of what was kept.
pub async fn keep(
    db: &Database,
    client: &Client,
    registration: Registration,
    now: Timestamp,
    fresh_until: Option<Timestamp>,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO clients (id, registration, name, redirect_uris, registered_at, fresh_until)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (id) DO UPDATE SET
            name = excluded.name,
            redirect_uris = excluded.redirect_uris,
            fresh_until = excluded.fresh_until",
    )
    .bind(client.id.as_str())
    .bind(registration.name())
    .bind(&client.name)
    .bind(uris_text(&client.redirect_uris))
    .bind(time_text(now))
    .bind(fresh_until.map(time_text))
    .execute(db.pool())
    .await?;
    Ok(())
}

/// `uris` as the database keeps them: a JSON array.
fn uris_text(uris: &[RedirectUri]) -> String {
    serde_json::Value::from(uris.iter().map(RedirectUri::as_str).collect::<Vec<_>>()).to_string()
}

/// The redirect URIs `text`, as [`uris_text`] gives them, holds.
fn uris_of(text: &str) -> anyhow::Result<Vec<RedirectUri>> {
    let uris: Vec<String> = serde_json::from_str(text).context("reading redirect URIs")?;
    uris.iter().map(|uri| stored_redirect_uri(uri)).collect()
}
