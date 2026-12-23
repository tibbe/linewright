//! The clients Linewright knows: those it registered, and those whose metadata
//! document it fetched, kept for as long as the document stays fresh.

use anyhow::Context as _;
use hyper_util::client::proxy::matcher::Matcher;
use tracing::{info, warn};

use super::metadata_document::{self, DocumentUrl};
pub use linewright_core::access::oauth::Found;
use linewright_core::access::oauth::{Client, ClientId, RedirectUri, client_name};
use linewright_core::access::tokens::random_token;
use linewright_core::domain::Timestamp;
use linewright_db::access::oauth::clients as rows;
use linewright_db::database::Database;

/// The clients, in the database.
#[derive(Clone, Debug)]
pub struct Clients {
    db: Database,
}

/// Whether a client whose metadata document is fresh until `fresh_until`,
/// or that has none, needs no fetch at `now`.
fn fresh(fresh_until: Option<Timestamp>, now: Timestamp) -> bool {
    fresh_until.is_none_or(|until| until > now)
}

impl Clients {
    pub fn new(db: Database) -> Clients {
        Clients { db }
    }

    /// Registers a public client named `name`, with `redirect_uris`, at
    /// `now`, giving it an ID of its own; and logs it.
    pub async fn register(
        &self,
        name: Option<String>,
        redirect_uris: Vec<RedirectUri>,
        now: Timestamp,
    ) -> anyhow::Result<Client> {
        let client = Client {
            id: ClientId::of(random_token()),
            name,
            redirect_uris,
        };
        rows::keep(&self.db, &client, rows::Registration::Dynamic, now, None)
            .await
            .context("registering a client")?;
        info!(
            client = %client.id,
            name = client_name(client.name.as_deref()),
            "registered a client"
        );
        Ok(client)
    }

    /// What `id` names at `now`: a client Linewright registered, or the one
    /// whose metadata document `id` is the URL of, fetched again once it is
    /// no longer fresh. A fetch that fails, or a document that describes no
    /// client, which it logs, is an unusable document.
    pub async fn find(&self, id: &str, now: Timestamp) -> anyhow::Result<Found> {
        let stored = rows::find(&self.db, id).await?;
        let known = stored.is_some();
        if let Some(stored) = stored
            && fresh(stored.fresh_until, now)
        {
            return Ok(Found::Client(stored.client));
        }
        let Some(url) = DocumentUrl::parse(id) else {
            return Ok(Found::Unknown);
        };
        let (client, fresh_for) = match metadata_document::fetch(&url, &Matcher::from_env()).await {
            Ok(fetched) => fetched,
            Err(e) => {
                warn!(
                    client = id,
                    error = format!("{e:#}"),
                    "fetching a client's metadata document failed"
                );
                return Ok(Found::UnusableDocument);
            }
        };
        rows::keep(
            &self.db,
            &client,
            rows::Registration::MetadataDocument,
            now,
            Some(now + fresh_for),
        )
        .await
        .context("keeping a client's metadata document")?;
        if !known {
            info!(
                client = %client.id,
                name = client_name(client.name.as_deref()),
                "registered a client by its metadata document"
            );
        }
        Ok(Found::Client(client))
    }
}
