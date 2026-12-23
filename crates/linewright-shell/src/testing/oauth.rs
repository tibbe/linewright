//! An MCP client's authorization, as the authorization server gives it.

use form_urlencoded::Serializer;

use super::http::ui;
use crate::api::Sources;

/// The redirect URI the client of these tests registers.
pub const REDIRECT_URI: &str = "http://127.0.0.1:5000/cb";

/// RFC 7636's example: its verifier and its challenge.
/// <https://www.rfc-editor.org/rfc/rfc7636#appendix-B>
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
pub const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

/// The MCP server's URI under the tests' public URL.
pub const RESOURCE: &str = "https://127.0.0.1:8081/mcp";

/// The path that sends a person to authorize `client`, as a client sends it.
pub fn authorize_path(client: &str, redirect_uri: &str, state: &str) -> String {
    let mut query = Serializer::new(String::new());
    query.extend_pairs([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect_uri),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("resource", RESOURCE),
    ]);
    format!("/oauth/authorize?{}", query.finish())
}

/// The tokens a token request was issued.
pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

/// Authorizes a new client named `name` for the person whose browser
/// `cookie` signs in to `sources`, by the back door: the client's ID and
/// its tokens.
pub async fn authorized_by_back_door(
    sources: &Sources,
    cookie: &str,
    name: &str,
) -> (String, Tokens) {
    use crate::access::oauth::clients::{Clients, Found};
    use crate::access::oauth::store::{AuthorizationRequests, Tokens as Issuing};
    use crate::access::oauth::{
        AuthorizeRequest, RedirectUri, Server, TokenForm, TokenRequest, check_authorize,
    };
    use crate::access::sessions::{Resolved, SESSION_COOKIE, SessionCookie, Sessions};
    let database = sources.runs.database().clone();
    let now = sources.clock.now();
    let session = SessionCookie::of(
        cookie
            .strip_prefix(&format!("{SESSION_COOKIE}="))
            .unwrap_or_else(|| panic!("a session cookie"))
            .to_string(),
    );
    let Ok(Resolved::Caller(person)) = Sessions::new(database.clone()).resolve(&session, now).await
    else {
        panic!("no one signed in");
    };
    let server = Server::new(ui().public_url);
    let client = Clients::new(database.clone())
        .register(
            Some(name.to_string()).filter(|name| !name.is_empty()),
            vec![RedirectUri::parse(REDIRECT_URI).unwrap()],
            now,
        )
        .await
        .unwrap_or_else(|e| panic!("registering {name}: {e:#}"));
    let path = authorize_path(client.id.as_str(), REDIRECT_URI, "s");
    let request = AuthorizeRequest::from_query(path.split_once('?').unwrap().1);
    let checked = check_authorize(&request, &Found::Client(client.clone()), &server)
        .unwrap_or_else(|e| panic!("authorizing: {e:?}"));
    let requests = AuthorizationRequests::new(database.clone());
    let handle = requests.begin(&checked, now).await.unwrap();
    let (_, allowed) = requests
        .allow(&handle, now)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("not allowed"));
    let Some(signed_in) = requests
        .sign_in(&allowed.handle, person.person().id, &server, now)
        .await
        .unwrap()
    else {
        panic!("not signed in");
    };
    let code = signed_in.code;
    let form: TokenForm = serde_urlencoded::from_str(
        &serde_urlencoded::to_string([
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", VERIFIER),
            ("client_id", client.id.as_str()),
        ])
        .unwrap(),
    )
    .unwrap();
    let issued = Issuing::new(database)
        .answer(&TokenRequest::parse(form).unwrap(), &server, now)
        .await
        .unwrap()
        .unwrap_or_else(|e| panic!("issuing tokens: {e}"));
    let tokens = Tokens {
        access: issued.access_token,
        refresh: issued.refresh_token,
    };
    (client.id.as_str().to_string(), tokens)
}

/// Keeps the client named `name`, whose metadata document at `id` gives
/// `redirect_uri`, as though Linewright had just fetched it into `sources`.
pub async fn metadata_document_client(sources: &Sources, id: &str, name: &str, redirect_uri: &str) {
    use linewright_core::access::oauth::{Client, ClientId, RedirectUri};
    use linewright_db::access::oauth::clients::{Registration, keep};
    let now = sources.clock.now();
    let client = Client {
        id: ClientId::of(id.to_string()),
        name: Some(name.to_string()),
        redirect_uris: vec![RedirectUri::parse(redirect_uri).unwrap()],
    };
    keep(
        sources.runs.database(),
        &client,
        Registration::MetadataDocument,
        now,
        Some(now + chrono::TimeDelta::days(1)),
    )
    .await
    .unwrap_or_else(|e| panic!("keeping the client {id}: {e}"));
}
