//! The people Linewright signs in, and how it decides each sign-in.

use std::fmt;

use url::Url;

use super::{MemberOf, Provider, Role, SignUpDomains, SignUpOrgs, github_login};
use crate::domain::Timestamp;
use crate::host::domain_name;

/// The identity the `manager` setting names, of a provider Linewright
/// offers: lower-cased, as Linewright compares it ignoring case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagerName {
    provider: Provider,
    /// The email for Google, the login for GitHub.
    identity: String,
}

/// Why a `manager` setting is no [`ManagerName`].
#[derive(Debug, PartialEq, Eq)]
pub enum NotAManager {
    /// It names no identity, with why.
    Malformed(&'static str),
    /// It names an identity of this provider, which Linewright does not
    /// offer.
    NotOffered(Provider),
}

impl ManagerName {
    /// The identity `name` names, `google:EMAIL` or `github:LOGIN`, the
    /// provider ignoring case, when `offered` accepts its provider.
    pub fn parse(
        name: &str,
        offered: impl Fn(Provider) -> bool,
    ) -> Result<ManagerName, NotAManager> {
        let (provider, identity) = written(name).map_err(NotAManager::Malformed)?;
        if offered(provider) {
            Ok(ManagerName { provider, identity })
        } else {
            Err(NotAManager::NotOffered(provider))
        }
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The email for Google, the login for GitHub, lower-cased.
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Whether it names the identity of `provider` shown as `shown_as`,
    /// ignoring case.
    pub fn names(&self, provider: Provider, shown_as: &str) -> bool {
        self.provider == provider && self.identity.eq_ignore_ascii_case(shown_as)
    }
}

/// The provider and the identity, lower-cased, that `name` writes, or why it
/// writes none.
fn written(name: &str) -> Result<(Provider, String), &'static str> {
    const FORM: &str = "it is `google:` and an email, or `github:` and a login";
    let (provider, identity) = name.split_once(':').ok_or(FORM)?;
    if provider.eq_ignore_ascii_case("google") {
        let email = identity
            .split_once('@')
            .filter(|(local, _)| !local.is_empty() && !local.contains(char::is_whitespace))
            .and_then(|(local, domain)| Some(format!("{local}@{}", domain_name(domain)?)))
            .ok_or("`google:` is followed by an email, such as `google:alice@example.com`")?;
        Ok((Provider::Google, email.to_ascii_lowercase()))
    } else if provider.eq_ignore_ascii_case("github") {
        let login = github_login(identity)
            .ok_or("`github:` is followed by a login, such as `github:octocat`")?;
        Ok((Provider::GitHub, login))
    } else {
        Err(FORM)
    }
}

impl fmt::Display for ManagerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.provider, self.identity)
    }
}

/// A person's ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PersonId(pub i64);

impl PersonId {
    pub fn row(self) -> i64 {
        self.0
    }

    pub fn of_row(row: i64) -> PersonId {
        PersonId(row)
    }
}

impl std::str::FromStr for PersonId {
    type Err = String;

    fn from_str(id: &str) -> Result<PersonId, String> {
        id.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| id.parse::<i64>().ok())
            .flatten()
            .filter(|id| *id > 0)
            .map(PersonId)
            .ok_or_else(|| format!("{id:?} is not a person's ID: it is a positive number"))
    }
}

impl fmt::Display for PersonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Who a person is: an identity provider and the subject it gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub provider: Provider,
    pub subject: String,
}

/// Whether a person may sign in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Enabled,
    Disabled,
}

impl State {
    /// The state named `name`, as the database keeps it.
    pub fn named(name: &str) -> Option<State> {
        match name {
            "enabled" => Some(State::Enabled),
            "disabled" => Some(State::Disabled),
            _ => None,
        }
    }
}

/// A person in Linewright's record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: PersonId,
    pub identity: Identity,
    /// Their identity as it is shown: the verified email for Google, the
    /// login for GitHub, as of their last sign-in.
    pub shown_as: String,
    pub name: Option<String>,
    pub avatar: Option<Url>,
    pub role: Role,
    pub state: State,
    pub signed_in_at: Timestamp,
}

impl Person {
    /// What they are shown by: their name, or else their identity.
    pub fn shown_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.shown_as)
    }

    /// What stands in for their avatar: the first letter of what they are
    /// shown by, upper-cased.
    pub fn letter(&self) -> String {
        self.shown_name()
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_default()
    }

    /// Their identity as the log gives it, as `manager` names one, such as
    /// `google:ada@example.com`.
    pub fn logged(&self) -> String {
        logged(self.identity.provider, &self.shown_as)
    }
}

/// The identity of `provider` shown as `shown_as`, as the log gives it.
fn logged(provider: Provider, shown_as: &str) -> String {
    format!("{provider}:{shown_as}")
}

/// What an identity provider says of the person it signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claims {
    /// The subject the provider gives them.
    pub subject: String,
    /// The email for Google, the login for GitHub.
    pub shown_as: String,
    pub name: Option<String>,
    pub avatar: Option<Url>,
    pub vouched: Vouched,
}

/// What only one provider says of the person, and which provider it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Vouched {
    Google {
        /// Whether Google verified the email it shows them as.
        email_verified: bool,
    },
    GitHub {
        /// The organizations they are a member of, and the teams that
        /// GitHub's sign-up rule names whose membership GitHub gives as
        /// active, counting the members of child teams: none while the rule
        /// names none.
        memberships: Vec<MemberOf>,
    },
}

impl Claims {
    pub fn provider(&self) -> Provider {
        match self.vouched {
            Vouched::Google { .. } => Provider::Google,
            Vouched::GitHub { .. } => Provider::GitHub,
        }
    }

    pub fn identity(&self) -> Identity {
        Identity {
            provider: self.provider(),
            subject: self.subject.clone(),
        }
    }

    /// The identity as the log gives it, as [`Person::logged`] does.
    pub fn logged(&self) -> String {
        logged(self.provider(), &self.shown_as)
    }
}

/// An identity provider's sign-up rule.
#[derive(Clone, Copy, Debug)]
pub enum SignUpRule<'a> {
    /// The verified email's domain is one of these.
    Google(&'a SignUpDomains),
    /// The person is a member of one of these organizations or teams.
    GitHub(&'a SignUpOrgs),
}

impl SignUpRule<'_> {
    /// Whether `claims` meet it: never those of another provider.
    pub fn meets(&self, claims: &Claims) -> bool {
        match (self, &claims.vouched) {
            (SignUpRule::Google(domains), Vouched::Google { .. }) => claims
                .shown_as
                .rsplit_once('@')
                .and_then(|(_, domain)| domain_name(domain))
                .is_some_and(|domain| domains.domains().contains(&domain)),
            (SignUpRule::GitHub(orgs), Vouched::GitHub { memberships }) => {
                orgs.memberships().iter().any(|named| {
                    memberships
                        .iter()
                        .any(|membership| named.takes_in(membership))
                })
            }
            (SignUpRule::Google(_), Vouched::GitHub { .. })
            | (SignUpRule::GitHub(_), Vouched::Google { .. }) => false,
        }
    }
}

/// What Linewright does with a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInDecision {
    Refuse(Refusal),
    /// Adds the identity as a person of `role`, and signs them in.
    Add {
        role: Role,
    },
    /// Signs in `person`, first making them an enabled manager where
    /// `make_manager` says so.
    SignIn {
        person: PersonId,
        make_manager: bool,
    },
}

/// Why Linewright refuses a sign-in, with what Sign in says of it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// 3a, with the email.
    #[error("Google has not verified {0}.")]
    Unverified(String),
    /// 3c, with the identity as it is shown.
    #[error("{0} has no access to this Linewright.")]
    NoAccess(String),
    /// 3e, with the identity as it is shown.
    #[error("{0} is disabled.")]
    Disabled(String),
}

/// What Linewright does with the sign-in of `claims`, under the provider's
/// sign-up rule `rule` and the `manager` setting `manager`, for the person
/// `person` with that identity, if there is one: the first of 3a to 3e that
/// applies.
pub fn decide_sign_in(
    claims: &Claims,
    rule: &SignUpRule,
    manager: Option<&ManagerName>,
    person: Option<&Person>,
) -> SignInDecision {
    if let Vouched::Google {
        email_verified: false,
    } = claims.vouched
    {
        return SignInDecision::Refuse(Refusal::Unverified(claims.shown_as.clone()));
    }
    if manager.is_some_and(|manager| manager.names(claims.provider(), &claims.shown_as)) {
        return match person {
            None => SignInDecision::Add {
                role: Role::Manager,
            },
            Some(person) => SignInDecision::SignIn {
                person: person.id,
                make_manager: person.role != Role::Manager || person.state != State::Enabled,
            },
        };
    }
    if !rule.meets(claims) {
        return SignInDecision::Refuse(Refusal::NoAccess(claims.shown_as.clone()));
    }
    match person {
        None => SignInDecision::Add { role: Role::Viewer },
        Some(person) if person.state == State::Disabled => {
            SignInDecision::Refuse(Refusal::Disabled(claims.shown_as.clone()))
        }
        Some(person) => SignInDecision::SignIn {
            person: person.id,
            make_manager: false,
        },
    }
}

/// Why a person cannot lose the role of manager or be disabled, with what
/// Edit person says of it, naming them as they are shown.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Protected {
    /// The identity the `manager` setting names.
    #[error("The `manager` setting names {0}.")]
    NamedManager(String),
    /// The only enabled manager.
    #[error("{0} is the last manager.")]
    LastManager(String),
}

/// Whether `person` may lose the role of manager or be disabled, among
/// `people`, everyone in Linewright's record, under the `manager` setting
/// `manager`: not while `manager` names them, nor while they are the only
/// enabled manager.
pub fn may_change(
    person: &Person,
    people: &[Person],
    manager: Option<&ManagerName>,
) -> Result<(), Protected> {
    let name = || person.shown_name().to_string();
    if manager.is_some_and(|manager| manager.names(person.identity.provider, &person.shown_as)) {
        return Err(Protected::NamedManager(name()));
    }
    let enabled_manager = |p: &Person| p.role == Role::Manager && p.state == State::Enabled;
    if enabled_manager(person)
        && !people
            .iter()
            .any(|other| other.id != person.id && enabled_manager(other))
    {
        return Err(Protected::LastManager(name()));
    }
    Ok(())
}

/// Why a change to a person was not made.
#[derive(Debug, thiserror::Error)]
pub enum ChangeRefusal {
    #[error("No such person {0}")]
    NoSuchPerson(PersonId),
    #[error(transparent)]
    Protected(#[from] Protected),
    #[error(transparent)]
    Failed(anyhow::Error),
}
