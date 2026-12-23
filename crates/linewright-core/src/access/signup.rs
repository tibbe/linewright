//! Pure sign-up rules shared between identity providers and sign-in decisions.

use crate::host::domain_name;

/// The domains of Google's sign-up rule, `google-signup-domains`, lower-cased
/// and without a trailing dot, whose verified emails meet it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignUpDomains(Vec<String>);

impl SignUpDomains {
    /// The rule of the one domain `domain`, such as `example.com`, or what
    /// is wrong with it.
    pub fn of(domain: &str) -> Result<SignUpDomains, String> {
        domain_name(domain)
            .map(|domain| SignUpDomains(vec![domain]))
            .ok_or_else(|| format!("names {domain:?}: it is a domain, such as `example.com`"))
    }

    /// These domains and `more`'s, in order and once each.
    #[must_use]
    pub fn and(&self, more: &SignUpDomains) -> SignUpDomains {
        SignUpDomains(
            crate::layer::list([&self.0, &more.0], |domain| domain)
                .into_iter()
                .cloned()
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn domains(&self) -> &[String] {
        &self.0
    }
}

/// GitHub's sign-up rule, `github-signup-orgs`: the organizations and
/// teams whose members meet it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignUpOrgs(Vec<Membership>);

/// An organization, or a team of one, that GitHub's sign-up rule names,
/// lower-cased.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    organization: String,
    team: Option<String>,
}

/// An organization, or a team of one, that GitHub says a person is a
/// member of, lower-cased, as Linewright compares it ignoring case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberOf {
    organization: String,
    team: Option<String>,
}

impl MemberOf {
    /// The organization whose login is `login`.
    pub fn organization(login: &str) -> MemberOf {
        MemberOf {
            organization: login.to_ascii_lowercase(),
            team: None,
        }
    }

    /// The team whose slug is `slug`, of the organization whose login is
    /// `organization`.
    pub fn team(organization: &str, slug: &str) -> MemberOf {
        MemberOf {
            organization: organization.to_ascii_lowercase(),
            team: Some(slug.to_ascii_lowercase()),
        }
    }
}

impl Membership {
    /// Whether it takes in a member of `member`: an organization takes in
    /// the members of its teams too.
    pub fn takes_in(&self, member: &MemberOf) -> bool {
        self.organization == member.organization
            && (self.team.is_none() || self.team == member.team)
    }

    pub fn organization(&self) -> &str {
        &self.organization
    }

    /// The team's slug, `None` for the whole organization.
    pub fn team(&self) -> Option<&str> {
        self.team.as_deref()
    }

    /// The organization or the team `name` names, `org` or `org/team`.
    fn parse(name: &str) -> Option<Membership> {
        let (organization, team) = match name.split_once('/') {
            None => (name, None),
            Some((organization, team)) => {
                let slug = !team.is_empty()
                    && team
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
                (organization, Some(slug.then(|| team.to_ascii_lowercase())?))
            }
        };
        Some(Membership {
            organization: github_login(organization)?,
            team,
        })
    }
}

impl SignUpOrgs {
    /// The rule of the one organization or team `name`, `org` or
    /// `org/team`, or what is wrong with it.
    pub fn of(name: &str) -> Result<SignUpOrgs, String> {
        Membership::parse(name)
            .map(|membership| SignUpOrgs(vec![membership]))
            .ok_or_else(|| {
                format!(
                    "names {name:?}: it is an organization, such as `acme`, or a team of one, \
                     such as `acme/core`"
                )
            })
    }

    /// These organizations and teams and `more`'s, in order and once each.
    #[must_use]
    pub fn and(&self, more: &SignUpOrgs) -> SignUpOrgs {
        SignUpOrgs(
            crate::layer::list([&self.0, &more.0], |membership| membership)
                .into_iter()
                .cloned()
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn memberships(&self) -> &[Membership] {
        &self.0
    }
}

/// The longest login GitHub gives.
const LONGEST_LOGIN: usize = 39;

/// `login` lower-cased, when it is a GitHub login.
/// <https://docs.github.com/en/enterprise-cloud@latest/admin/managing-iam/iam-configuration-reference/username-considerations-for-external-authentication#about-usernames-for-managed-user-accounts>
pub fn github_login(login: &str) -> Option<String> {
    let part = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && !part.ends_with('-')
            && !part.contains("--")
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    };
    let parts = match login.split_once('_') {
        None => part(login),
        Some((handle, short_code)) => part(handle) && part(short_code),
    };
    (parts && login.len() <= LONGEST_LOGIN).then(|| login.to_ascii_lowercase())
}
