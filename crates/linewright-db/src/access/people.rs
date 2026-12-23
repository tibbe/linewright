//! Linewright's record of people, in its database.

use anyhow::Context as _;
use url::Url;

use crate::database::{Database, parse_time, time_text};
pub use linewright_core::access::people::*;
use linewright_core::access::{Provider, Role};
use linewright_core::domain::Timestamp;

const READING: &str = "reading the people";

/// Linewright's record of people, in its database.
#[derive(Clone, Debug)]
pub struct People {
    db: Database,
}

/// A row of `people`, as [`People`] reads it.
type Row = (
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
);

/// The columns of `people` that a [`Row`] holds.
macro_rules! people_columns {
    () => {
        "people.id, people.provider, people.subject, people.shown_as, people.name, \
         people.avatar, people.role, people.state, people.signed_in_at"
    };
}

impl People {
    pub fn new(db: Database) -> People {
        People { db }
    }

    /// The person whose identity is `identity`, if there is one.
    pub async fn find_by_identity(&self, identity: &Identity) -> anyhow::Result<Option<Person>> {
        let row: Option<Row> = sqlx::query_as(concat!(
            "SELECT ",
            people_columns!(),
            " FROM people WHERE provider = ? AND subject = ?"
        ))
        .bind(identity.provider.to_string())
        .bind(&identity.subject)
        .fetch_optional(self.db.pool())
        .await
        .context(READING)?;
        row.map(person_of).transpose()
    }

    /// The person `id`, if there is one.
    pub async fn get(&self, id: PersonId) -> anyhow::Result<Option<Person>> {
        let row: Option<Row> = sqlx::query_as(concat!(
            "SELECT ",
            people_columns!(),
            " FROM people WHERE id = ?"
        ))
        .bind(id.row())
        .fetch_optional(self.db.pool())
        .await
        .context(READING)?;
        row.map(person_of).transpose()
    }

    /// Adds the enabled person of `claims` with `role`, signed in at `now`;
    /// or, where another sign-in of theirs has just added them, records
    /// this sign-in as [`People::record_sign_in`] does.
    pub async fn add(&self, claims: &Claims, role: Role, now: Timestamp) -> anyhow::Result<Person> {
        let row: Row = sqlx::query_as(concat!(
            "INSERT INTO people
                (provider, subject, shown_as, name, avatar, role, state, signed_in_at)
             VALUES (?, ?, ?, ?, ?, ?, 'enabled', ?)
             ON CONFLICT (provider, subject) DO UPDATE SET shown_as = excluded.shown_as,
                name = excluded.name, avatar = excluded.avatar,
                signed_in_at = excluded.signed_in_at
             RETURNING ",
            people_columns!(),
            ""
        ))
        .bind(claims.provider().to_string())
        .bind(&claims.subject)
        .bind(&claims.shown_as)
        .bind(&claims.name)
        .bind(claims.avatar.as_ref().map(Url::as_str))
        .bind(role.name())
        .bind(time_text(now))
        .fetch_one(self.db.pool())
        .await
        .with_context(|| format!("adding {}", claims.logged()))?;
        person_of(row)
    }

    /// Records the sign-in of the person `id` with `claims` at `now`: their
    /// name, avatar and identity shown as `claims` give them, and, where
    /// `make_manager` says so, the role of manager and enabled.
    pub async fn record_sign_in(
        &self,
        id: PersonId,
        claims: &Claims,
        make_manager: bool,
        now: Timestamp,
    ) -> anyhow::Result<Person> {
        let row: Row = sqlx::query_as(concat!(
            "UPDATE people SET shown_as = ?, name = ?, avatar = ?, signed_in_at = ?,
                role = CASE WHEN ? THEN 'manager' ELSE role END,
                state = CASE WHEN ? THEN 'enabled' ELSE state END
             WHERE id = ?
             RETURNING ",
            people_columns!(),
            ""
        ))
        .bind(&claims.shown_as)
        .bind(&claims.name)
        .bind(claims.avatar.as_ref().map(Url::as_str))
        .bind(time_text(now))
        .bind(make_manager)
        .bind(make_manager)
        .bind(id.row())
        .fetch_one(self.db.pool())
        .await
        .with_context(|| format!("recording the sign-in of {}", claims.logged()))?;
        person_of(row)
    }

    /// Everyone in the record, in the order of the names they are shown by,
    /// by the Unicode Collation Algorithm.
    pub async fn list(&self) -> anyhow::Result<Vec<Person>> {
        let mut people = everyone(self.db.pool()).await?;
        linewright_core::name::collated_by(&mut people, Person::shown_name);
        Ok(people)
    }

    /// Gives the person `id` the role `role`, unless that takes the role of
    /// manager from someone [`may_change`] protects under `manager`.
    pub async fn set_role(
        &self,
        id: PersonId,
        role: Role,
        manager: Option<&ManagerName>,
    ) -> Result<Person, ChangeRefusal> {
        self.change(id, Change::Role(role), manager).await
    }

    /// Disables the person `id` at `now`, signing them out of every browser
    /// and ending their authorizations at once, unless [`may_change`]
    /// protects them under `manager`.
    pub async fn disable(
        &self,
        id: PersonId,
        manager: Option<&ManagerName>,
        now: Timestamp,
    ) -> Result<Person, ChangeRefusal> {
        self.change(id, Change::Disable(now), manager).await
    }

    /// Enables the person `id`.
    pub async fn enable(&self, id: PersonId) -> Result<Person, ChangeRefusal> {
        self.change(id, Change::Enable, None).await
    }

    /// Makes `change` to the person `id`, unless it takes the role of
    /// manager from them or disables them while [`may_change`] protects them
    /// under `manager`; and gives them as it left them. Who is protected is
    /// read in the transaction that writes, so that two changes at once
    /// cannot leave no manager.
    async fn change(
        &self,
        id: PersonId,
        change: Change,
        manager: Option<&ManagerName>,
    ) -> Result<Person, ChangeRefusal> {
        let failed =
            |e: anyhow::Error| ChangeRefusal::Failed(e.context(format!("changing person {id}")));
        let written = async {
            let mut tx = self.db.pool().begin_with("BEGIN IMMEDIATE").await?;
            let people = everyone(&mut *tx).await?;
            let Some(person) = people.iter().find(|person| person.id == id) else {
                return Ok(Err(ChangeRefusal::NoSuchPerson(id)));
            };
            if change.guarded()
                && let Err(protected) = may_change(person, &people, manager)
            {
                return Ok(Err(protected.into()));
            }
            let (update, value) = match change {
                Change::Role(role) => ("UPDATE people SET role = ? WHERE id = ?", role.name()),
                Change::Disable(_) => ("UPDATE people SET state = ? WHERE id = ?", "disabled"),
                Change::Enable => ("UPDATE people SET state = ? WHERE id = ?", "enabled"),
            };
            sqlx::query(update)
                .bind(value)
                .bind(id.row())
                .execute(&mut *tx)
                .await?;
            if let Change::Disable(now) = change {
                super::sessions::end_all_of(&mut tx, id, now).await?;
                super::oauth::store::end_all_of(&mut tx, id, now).await?;
            }
            tx.commit().await?;
            anyhow::Ok(Ok(()))
        };
        written.await.map_err(failed)??;
        self.get(id)
            .await
            .map_err(failed)?
            .ok_or(ChangeRefusal::NoSuchPerson(id))
    }

    /// Makes each person whose identity matched `manager` at their last
    /// sign-in an enabled manager, and gives them.
    pub async fn at_startup(&self, manager: &ManagerName) -> anyhow::Result<Vec<Person>> {
        let rows: Vec<Row> = sqlx::query_as(concat!(
            "SELECT ",
            people_columns!(),
            " FROM people WHERE provider = ?"
        ))
        .bind(manager.provider().to_string())
        .fetch_all(self.db.pool())
        .await
        .context(READING)?;
        let mut made = vec![];
        for person in rows.into_iter().map(person_of) {
            let person = person?;
            let named = manager.names(person.identity.provider, &person.shown_as);
            if named && (person.role != Role::Manager || person.state != State::Enabled) {
                let row: Row = sqlx::query_as(concat!(
                    "UPDATE people SET role = 'manager', state = 'enabled' WHERE id = ? RETURNING ",
                    people_columns!(),
                    ""
                ))
                .bind(person.id.row())
                .fetch_one(self.db.pool())
                .await
                .with_context(|| format!("making {manager} a manager"))?;
                made.push(person_of(row)?);
            }
        }
        Ok(made)
    }
}

/// A change to a person.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Role(Role),
    /// Disabling, at the time it holds.
    Disable(Timestamp),
    Enable,
}

impl Change {
    /// Whether it takes the role of manager or disables, which
    /// [`may_change`] guards.
    fn guarded(self) -> bool {
        match self {
            Change::Role(role) => role != Role::Manager,
            Change::Disable(_) => true,
            Change::Enable => false,
        }
    }
}

/// Everyone in the record, read by `executor`.
async fn everyone<'e>(executor: impl sqlx::SqliteExecutor<'e>) -> anyhow::Result<Vec<Person>> {
    let rows: Vec<Row> = sqlx::query_as(concat!("SELECT ", people_columns!(), " FROM people"))
        .fetch_all(executor)
        .await
        .context(READING)?;
    rows.into_iter().map(person_of).collect()
}

/// The person a row of `people` holds.
fn person_of(row: Row) -> anyhow::Result<Person> {
    let (id, provider, subject, shown_as, name, avatar, role, state, signed_in_at) = row;
    let provider = Provider::named(&provider)
        .with_context(|| format!("person {id} has the unknown provider {provider:?}"))?;
    let role =
        Role::named(&role).with_context(|| format!("person {id} has the unknown role {role:?}"))?;
    let state = State::named(&state)
        .with_context(|| format!("person {id} has the unknown state {state:?}"))?;
    Ok(Person {
        id: PersonId(id),
        identity: Identity { provider, subject },
        shown_as,
        name,
        avatar: avatar.and_then(|avatar| Url::parse(&avatar).ok()),
        role,
        state,
        signed_in_at: parse_time(&signed_in_at)?,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::sessions::{Reason, Resolved, Sessions};
    use super::*;
    use linewright_core::access::{MemberOf, SignUpDomains, SignUpOrgs};

    /// Person `id`, of `role` and `state`, signed in with Google as
    /// `person{id}@example.com`.
    pub(crate) fn person(id: i64, role: Role, state: State) -> Person {
        Person {
            id: PersonId(id),
            identity: Identity {
                provider: Provider::Google,
                subject: format!("10{id}"),
            },
            shown_as: format!("person{id}@example.com"),
            name: None,
            avatar: None,
            role,
            state,
            signed_in_at: chrono::DateTime::UNIX_EPOCH,
        }
    }

    fn claims(email: &str, verified: bool) -> Claims {
        Claims {
            subject: "101".into(),
            shown_as: email.into(),
            name: Some("Ada Lovelace".into()),
            avatar: None,
            vouched: Vouched::Google {
                email_verified: verified,
            },
        }
    }

    fn domains(domain: &str) -> SignUpDomains {
        SignUpDomains::of(domain).unwrap()
    }

    fn orgs(names: &[&str]) -> SignUpOrgs {
        names
            .iter()
            .map(|name| SignUpOrgs::of(name).unwrap())
            .reduce(|acc, more| acc.and(&more))
            .unwrap_or_default()
    }

    fn manager(name: &str) -> ManagerName {
        ManagerName::parse(name, |p| p == Provider::Google).unwrap()
    }

    /// Person 1, `ada@example.com`, of `role` and `state`.
    fn ada(role: Role, state: State) -> Person {
        Person {
            shown_as: "ada@example.com".into(),
            ..person(1, role, state)
        }
    }

    /// 3a comes first: an unverified email is refused even for the
    /// identity `manager` names.
    #[test_log::test]
    fn an_email_google_has_not_verified_is_refused() {
        let rule = domains("example.com");
        let named = manager("google:ada@example.com");

        let decided = decide_sign_in(
            &claims("ada@example.com", false),
            &SignUpRule::Google(&rule),
            Some(&named),
            None,
        );

        assert_eq!(
            decided,
            SignInDecision::Refuse(Refusal::Unverified("ada@example.com".into()))
        );
        assert_eq!(
            Refusal::Unverified("ada@example.com".into()).to_string(),
            "Google has not verified ada@example.com."
        );
    }

    /// 3b: the identity `manager` names, ignoring case, is a manager
    /// whatever the sign-up rule says.
    #[test_log::test]
    fn the_identity_manager_names_signs_in_as_a_manager_whatever_the_rule() {
        let rule = SignUpDomains::default();
        let named = manager("google:Ada@Example.com");
        let decide = |person: Option<&Person>| {
            decide_sign_in(
                &claims("ADA@example.com", true),
                &SignUpRule::Google(&rule),
                Some(&named),
                person,
            )
        };

        assert_eq!(
            decide(None),
            SignInDecision::Add {
                role: Role::Manager
            }
        );
        for (role, state, make_manager) in [
            (Role::Manager, State::Enabled, false),
            (Role::Viewer, State::Enabled, true),
            (Role::Contributor, State::Enabled, true),
            (Role::Manager, State::Disabled, true),
            (Role::Viewer, State::Disabled, true),
        ] {
            assert_eq!(
                decide(Some(&ada(role, state))),
                SignInDecision::SignIn {
                    person: PersonId(1),
                    make_manager
                },
                "{role:?} {state:?}"
            );
        }
    }

    /// 3c comes before 3d and 3e: a person keeps their record.
    #[test_log::test]
    fn an_identity_outside_the_sign_up_rule_is_refused() {
        let rule = domains("example.com");
        let named = manager("google:grace@example.com");

        for person in [
            None,
            Some(ada(Role::Manager, State::Enabled)),
            Some(ada(Role::Viewer, State::Disabled)),
        ] {
            assert_eq!(
                decide_sign_in(
                    &claims("ada@elsewhere.example", true),
                    &SignUpRule::Google(&rule),
                    Some(&named),
                    person.as_ref(),
                ),
                SignInDecision::Refuse(Refusal::NoAccess("ada@elsewhere.example".into())),
            );
        }
        assert_eq!(
            Refusal::NoAccess("ada@elsewhere.example".into()).to_string(),
            "ada@elsewhere.example has no access to this Linewright."
        );
    }

    /// The rule is on the email's domain alone, ignoring case: not a
    /// subdomain of one it names.
    #[test_log::test]
    fn the_sign_up_rule_is_the_emails_domain() {
        let rule = domains("Example.com").and(&domains("acme.test"));
        let meets = |email| SignUpRule::Google(&rule).meets(&claims(email, true));

        assert!(meets("ada@EXAMPLE.com"));
        assert!(meets("ada@acme.test"));
        assert!(!meets("ada@mail.example.com"));
        assert!(!meets("ada@example.com.evil.test"));
        assert!(!meets("example.com"));
    }

    #[test_log::test]
    fn a_disabled_person_is_refused() {
        let rule = domains("example.com");
        let decide = |person: &Person| {
            decide_sign_in(
                &claims("ada@example.com", true),
                &SignUpRule::Google(&rule),
                None,
                Some(person),
            )
        };

        assert_eq!(
            decide(&ada(Role::Manager, State::Disabled)),
            SignInDecision::Refuse(Refusal::Disabled("ada@example.com".into()))
        );
        assert_eq!(
            decide(&ada(Role::Contributor, State::Enabled)),
            SignInDecision::SignIn {
                person: PersonId(1),
                make_manager: false
            }
        );
        assert_eq!(
            Refusal::Disabled("ada@example.com".into()).to_string(),
            "ada@example.com is disabled."
        );
    }

    /// The person of GitHub's user ID 583231, `login`, a member of
    /// `memberships`, each `org` or `org/team`.
    fn on_github(login: &str, memberships: &[&str]) -> Claims {
        Claims {
            subject: "583231".into(),
            shown_as: login.into(),
            name: Some("The Octocat".into()),
            avatar: None,
            vouched: Vouched::GitHub {
                memberships: memberships
                    .iter()
                    .map(|name| match name.split_once('/') {
                        None => MemberOf::organization(name),
                        Some((organization, team)) => MemberOf::team(organization, team),
                    })
                    .collect(),
            },
        }
    }

    /// GitHub's sign-up rule: an organization takes in its members, whatever
    /// their teams, and a team only its own, each ignoring case.
    #[test_log::test]
    fn githubs_sign_up_rule_takes_in_the_members_of_the_organizations_and_teams_it_names() {
        let meets = |rule: &[&str], memberships: &[&str]| {
            SignUpRule::GitHub(&orgs(rule)).meets(&on_github("octocat", memberships))
        };

        assert!(meets(&["acme"], &["acme"]));
        assert!(meets(&["Acme"], &["ACME", "acme/Core"]));
        assert!(meets(&["acme"], &["acme/core"]));
        assert!(meets(&["other", "acme/core"], &["acme", "acme/core"]));
        assert!(meets(&["acme/Core"], &["acme", "Acme/core"]));
        assert!(!meets(&["acme/core"], &["acme", "acme/web"]));
        assert!(!meets(&["acme/core"], &["acme", "other/core"]));
        assert!(!meets(&["acme"], &["acme-labs", "other/acme"]));
        assert!(!meets(&["acme"], &[]));
        assert!(!meets(&[], &["acme"]));
    }

    /// A rule is its own provider's: GitHub's never takes in Google's
    /// identities, nor Google's GitHub's.
    #[test_log::test]
    fn a_sign_up_rule_takes_in_no_identity_of_the_other_provider() {
        let domains = domains("example.com");
        let orgs = orgs(&["example"]);

        assert!(!SignUpRule::GitHub(&orgs).meets(&claims("ada@example.com", true)));
        assert!(!SignUpRule::Google(&domains).meets(&on_github("ada@example.com", &[])));
    }

    /// 3b to 3e for GitHub, whose identity is its login: there is no 3a,
    /// an email GitHub has not verified.
    #[test_log::test]
    fn a_github_identity_is_decided_by_its_login_and_memberships() {
        let rule = orgs(&["acme"]);
        let named = ManagerName::parse("github:OctoCat", |p| p == Provider::GitHub).unwrap();
        let decide = |claims: &Claims, manager: Option<&ManagerName>, person: Option<&Person>| {
            decide_sign_in(claims, &SignUpRule::GitHub(&rule), manager, person)
        };
        let octocat = Person {
            identity: Identity {
                provider: Provider::GitHub,
                subject: "583231".into(),
            },
            shown_as: "octocat".into(),
            ..person(1, Role::Viewer, State::Disabled)
        };

        assert_eq!(
            decide(&on_github("octocat", &[]), Some(&named), Some(&octocat)),
            SignInDecision::SignIn {
                person: PersonId(1),
                make_manager: true
            }
        );
        assert_eq!(
            decide(&on_github("monalisa", &[]), Some(&named), None),
            SignInDecision::Refuse(Refusal::NoAccess("monalisa".into()))
        );
        assert_eq!(
            decide(&on_github("monalisa", &["acme/core"]), Some(&named), None),
            SignInDecision::Add { role: Role::Viewer }
        );
        assert_eq!(
            decide(&on_github("octocat", &["acme"]), None, Some(&octocat)),
            SignInDecision::Refuse(Refusal::Disabled("octocat".into()))
        );
    }

    /// `manager` names a GitHub identity by its login, a managed user's of
    /// an enterprise too, such as `mona_acme`.
    #[test_log::test]
    fn the_manager_names_a_github_login() {
        let parse = |name: &str| {
            ManagerName::parse(name, |p| p == Provider::GitHub).map(|named| named.to_string())
        };

        assert_eq!(parse("github:OctoCat"), Ok("github:octocat".into()));
        assert_eq!(
            parse("github:Mona-Lisa_ACME"),
            Ok("github:mona-lisa_acme".into())
        );
        for malformed in [
            "github:-octocat",
            "github:octo--cat",
            "github:mona_",
            "github:_acme",
            "github:mona_lisa_acme",
            "github:octo cat",
        ] {
            assert!(
                matches!(parse(malformed), Err(NotAManager::Malformed(_))),
                "{malformed}"
            );
        }
    }

    /// `manager` names a GitHub identity by its login, never Google's of
    /// the same text.
    #[test_log::test]
    fn the_manager_a_github_login_names_is_not_a_google_identity() {
        let named = ManagerName::parse("github:ada", |_| true).unwrap();
        let google_ada = Claims {
            shown_as: "ada".into(),
            ..claims("ada", true)
        };

        assert_eq!(
            decide_sign_in(
                &google_ada,
                &SignUpRule::Google(&SignUpDomains::default()),
                Some(&named),
                None
            ),
            SignInDecision::Refuse(Refusal::NoAccess("ada".into()))
        );
    }

    #[test_log::test]
    fn a_person_is_shown_by_their_name_or_else_their_identity() {
        let named = Person {
            name: Some("ada Lovelace".into()),
            ..person(1, Role::Viewer, State::Enabled)
        };
        let unnamed = person(2, Role::Viewer, State::Enabled);

        assert_eq!(
            (named.shown_name(), named.letter().as_str()),
            ("ada Lovelace", "A")
        );
        assert_eq!(
            (unnamed.shown_name(), unnamed.letter().as_str()),
            ("person2@example.com", "P")
        );
    }

    #[test_log::test]
    fn the_named_manager_cannot_lose_the_role_or_be_disabled() {
        let named = manager("google:ADA@example.com");
        let ada = Person {
            name: Some("Ada Lovelace".into()),
            ..ada(Role::Manager, State::Enabled)
        };
        let grace = person(2, Role::Manager, State::Enabled);
        let everyone = [ada.clone(), grace.clone()];

        let refused = may_change(&ada, &everyone, Some(&named)).unwrap_err();

        assert_eq!(refused, Protected::NamedManager("Ada Lovelace".into()));
        assert_eq!(
            refused.to_string(),
            "The `manager` setting names Ada Lovelace."
        );
        assert_eq!(may_change(&grace, &everyone, Some(&named)), Ok(()));
        assert_eq!(may_change(&ada, &everyone, None), Ok(()));
    }

    /// Only enabled managers count.
    #[test_log::test]
    fn the_last_enabled_manager_cannot_lose_the_role_or_be_disabled() {
        let ada = ada(Role::Manager, State::Enabled);
        let disabled_manager = person(2, Role::Manager, State::Disabled);
        let contributor = person(3, Role::Contributor, State::Enabled);
        let everyone = [ada.clone(), disabled_manager.clone(), contributor.clone()];

        let refused = may_change(&ada, &everyone, None).unwrap_err();

        assert_eq!(refused, Protected::LastManager("ada@example.com".into()));
        assert_eq!(refused.to_string(), "ada@example.com is the last manager.");
        assert_eq!(may_change(&disabled_manager, &everyone, None), Ok(()));
        assert_eq!(may_change(&contributor, &everyone, None), Ok(()));
        let two = [ada.clone(), person(4, Role::Manager, State::Enabled)];
        assert_eq!(may_change(&ada, &two, None), Ok(()));
    }

    /// The people of a new database, each added by a sign-in with Google as
    /// its email, named its name, with its role.
    async fn people_of(added: &[(&str, Option<&str>, Role)]) -> (tempfile::TempDir, People) {
        let dir = tempfile::tempdir().unwrap();
        let people = People::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        for (n, (email, name, role)) in added.iter().enumerate() {
            let claims = Claims {
                subject: format!("{n}"),
                name: name.map(str::to_string),
                ..claims(email, true)
            };
            people
                .add(&claims, *role, chrono::DateTime::UNIX_EPOCH)
                .await
                .unwrap();
        }
        (dir, people)
    }

    /// In the order of their names by the Unicode Collation Algorithm, the
    /// identity standing in for a name.
    #[test_log::test(tokio::test)]
    async fn the_people_are_listed_in_the_order_of_their_names() {
        let (_dir, people) = people_of(&[
            ("zed@example.com", Some("Zed"), Role::Viewer),
            ("eve@example.com", Some("Émile"), Role::Viewer),
            ("bob@example.com", None, Role::Viewer),
            ("ann@example.com", Some("ann"), Role::Manager),
        ])
        .await;

        let listed = people.list().await.unwrap();

        let names: Vec<&str> = listed.iter().map(Person::shown_name).collect();
        assert_eq!(names, ["ann", "bob@example.com", "Émile", "Zed"]);
    }

    #[test_log::test(tokio::test)]
    async fn a_role_is_changed_unless_the_person_is_protected() {
        let (_dir, people) = people_of(&[
            ("ada@example.com", Some("Ada"), Role::Manager),
            ("bob@example.com", Some("Bob"), Role::Viewer),
        ])
        .await;
        let [ada, bob] = &people.list().await.unwrap()[..] else {
            panic!("Ada and Bob, as added")
        };

        let kept = people.set_role(ada.id, Role::Manager, None).await.unwrap();
        assert_eq!(kept.role, Role::Manager);
        let made = people.set_role(bob.id, Role::Manager, None).await.unwrap();
        assert_eq!(made.role, Role::Manager);
        let named = manager("google:bob@example.com");
        let refused = people.set_role(bob.id, Role::Viewer, Some(&named)).await;

        assert!(
            matches!(refused, Err(ChangeRefusal::Protected(Protected::NamedManager(ref name))) if name == "Bob"),
            "{refused:?}"
        );
        assert_eq!(
            people.get(bob.id).await.unwrap().unwrap().role,
            Role::Manager
        );
        assert!(matches!(
            people.set_role(PersonId(9), Role::Viewer, None).await,
            Err(ChangeRefusal::NoSuchPerson(PersonId(9)))
        ));
    }

    /// It signs them out of every browser.
    #[test_log::test(tokio::test)]
    async fn disabling_signs_a_person_out_of_every_browser_and_enabling_lets_them_back() {
        let (_dir, people) = people_of(&[
            ("ada@example.com", Some("Ada"), Role::Manager),
            ("bob@example.com", Some("Bob"), Role::Manager),
        ])
        .await;
        let [ada, bob] = &people.list().await.unwrap()[..] else {
            panic!("Ada and Bob, as added")
        };
        let sessions = Sessions::new(people.db.clone());
        let now = chrono::DateTime::UNIX_EPOCH;
        let browsers = [
            sessions.start(bob.id, now).await.unwrap(),
            sessions.start(bob.id, now).await.unwrap(),
        ];
        let ada_browser = sessions.start(ada.id, now).await.unwrap();

        let disabled = people.disable(bob.id, None, now).await.unwrap();

        assert_eq!(disabled.state, State::Disabled);
        for browser in &browsers {
            assert_eq!(
                sessions.resolve(browser, now).await.unwrap(),
                Resolved::Ended(Reason::Disabled("bob@example.com".into()))
            );
        }
        assert!(matches!(
            sessions.resolve(&ada_browser, now).await.unwrap(),
            Resolved::Caller(_)
        ));
        assert!(matches!(
            people.disable(ada.id, None, now).await,
            Err(ChangeRefusal::Protected(Protected::LastManager(_)))
        ));
        let raced = sessions.start(bob.id, now).await.unwrap();
        let enabled = people.enable(bob.id).await.unwrap();
        assert_eq!(
            sessions.resolve(&raced, now).await.unwrap(),
            Resolved::NoOne,
            "a sign-in that finished while they were disabled"
        );
        for browser in &browsers {
            assert_eq!(
                sessions.resolve(browser, now).await.unwrap(),
                Resolved::NoOne,
                "a sign-in that disabling ended"
            );
        }
        assert_eq!(
            (enabled.role, enabled.state),
            (Role::Manager, State::Enabled)
        );
        assert!(matches!(
            people.enable(PersonId(9)).await,
            Err(ChangeRefusal::NoSuchPerson(PersonId(9)))
        ));
    }

    #[test_log::test(tokio::test)]
    async fn at_startup_each_person_whose_identity_matches_manager_is_an_enabled_manager() {
        let dir = tempfile::tempdir().unwrap();
        let people = People::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        let now = chrono::DateTime::UNIX_EPOCH;
        let ada = people
            .add(&claims("Ada@example.com", true), Role::Viewer, now)
            .await
            .unwrap();
        let grace_claims = Claims {
            subject: "102".into(),
            ..claims("grace@example.com", true)
        };
        let grace = people.add(&grace_claims, Role::Viewer, now).await.unwrap();
        sqlx::query("UPDATE people SET state = 'disabled' WHERE id = ?")
            .bind(ada.id.row())
            .execute(people.db.pool())
            .await
            .unwrap();

        let made = people
            .at_startup(&manager("google:ada@EXAMPLE.com"))
            .await
            .unwrap();

        let ada = people.get(ada.id).await.unwrap().unwrap();
        assert_eq!(made, std::slice::from_ref(&ada));
        assert_eq!((ada.role, ada.state), (Role::Manager, State::Enabled));
        assert_eq!(people.get(grace.id).await.unwrap().unwrap(), grace);
    }
}
