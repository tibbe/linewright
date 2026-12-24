//! Which variables of Linewright's environment an agent session is given,
//! and the values set for it.

use std::collections::BTreeMap;
use std::ffi::OsString;

use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};

use crate::harness::{Programs, Variables};
use crate::layer;
use crate::store::TOKEN_VARIABLES;
use crate::variable_names::{self, VariableNames, matches};

/// The session's own temporary directory.
pub const TEMPORARY_DIRECTORY: &str = "TMPDIR";
/// Where `gh` reads its configuration from: <https://cli.github.com/manual/gh_help_environment>.
pub const GH_CONFIG_DIR: &str = "GH_CONFIG_DIR";

/// The variables of Linewright's own that it sets for every session.
const SET_FOR_EVERY_SESSION: [&str; 4] = [
    TEMPORARY_DIRECTORY,
    TOKEN_VARIABLES[0],
    TOKEN_VARIABLES[1],
    crate::contain::MARK_VARIABLE,
];

/// Every variable Linewright may set for a session of any of the harnesses
/// whose programs are `programs` that `session-env` may not set: all but
/// `GH_CONFIG_DIR`, whose value in a trial replaces `session-env`'s.
fn not_set_by_operator(programs: &Programs) -> impl Iterator<Item = &'static str> {
    SET_FOR_EVERY_SESSION.into_iter().chain(
        programs
            .variables()
            .flat_map(|variables| variables.settings.iter().copied())
            .collect::<Vec<_>>(),
    )
}

/// The whole environment a build of the environment runs in, given
/// `given`, its temporary directory `scratch` and the GitHub token
/// `github_token`: `given`, then the variables Linewright sets for every
/// session over it, and no harness's.
pub fn for_build(
    given: &Given,
    scratch: &std::path::Path,
    github_token: &str,
) -> Vec<(OsString, OsString)> {
    let own: [(OsString, OsString); 3] = [
        (TEMPORARY_DIRECTORY.into(), scratch.into()),
        (TOKEN_VARIABLES[0].into(), github_token.into()),
        (TOKEN_VARIABLES[1].into(), github_token.into()),
    ];
    let mut environment: Vec<(OsString, OsString)> = given
        .iter()
        .filter(|(name, _)| own.iter().all(|(set, _)| set != *name))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    environment.extend(own);
    environment
}

/// The setting naming the variables passed.
const PASS_SETTING: &str = "session-pass-env";
/// The setting naming the values set.
const SET_SETTING: &str = "session-env";

/// The variables every session, and every build of the environment, is
/// given, beside `PROXY_VARIABLES`; a session is given its harness's own
/// too.
const TABLE: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "LC_*",
    "TZ",
    "TERM",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// The table's proxy variables that hold a URL, which may hold a password.
const PROXY_VARIABLES: [&str; 6] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

fn in_table(name: &str) -> bool {
    TABLE
        .iter()
        .chain(&PROXY_VARIABLES)
        .any(|pattern| matches(pattern, name))
}

/// The variables Linewright sets for a session of any of the harnesses
/// whose programs are `programs`, given whether its `gh` reaches GitHub
/// through a gate, as in a trial.
pub fn variables_set_for_sessions(programs: &Programs, gh_through_gate: bool) -> Vec<&'static str> {
    not_set_by_operator(programs)
        .chain(gh_through_gate.then_some(GH_CONFIG_DIR))
        .collect()
}

/// Whether a session of the harness whose variables are `harness` is given
/// the variable `name` whatever its settings: the table and the harness's
/// own pass it.
pub fn always_passed(name: &str, harness: &Variables) -> bool {
    in_table(name) || harness.passes(name)
}

/// A credential the table passes, and the variable it comes from.
#[derive(Debug, PartialEq, Eq)]
pub struct Credential {
    pub variable: String,
    pub value: String,
}

/// The credentials the table and the harnesses pass among `environment`,
/// each with the variable it comes from: the value of a variable any
/// harness reads a credential from, the password in a proxy variable's URL,
/// as written and, when it differs and is UTF-8, percent-decoded, and each
/// header's value in a variable any harness reads request headers from,
/// whole and, when it opens with a scheme, without it. The harnesses'
/// programs are `programs`.
pub fn credentials_passed(
    environment: &[(String, String)],
    programs: &Programs,
) -> Vec<Credential> {
    let reads = |name: &str, of: fn(&Variables) -> &'static [&'static str]| {
        programs
            .variables()
            .any(|variables| of(variables).contains(&name))
    };
    let credential = |variable: &str, value: String| Credential {
        variable: variable.to_string(),
        value,
    };
    let mut credentials = Vec::new();
    for (name, value) in environment {
        if reads(name, |variables| variables.credentials) {
            credentials.push(credential(name, value.clone()));
        } else if PROXY_VARIABLES.contains(&name.as_str())
            && let Some(password) = proxy_password(value)
        {
            credentials.push(credential(name, password.to_string()));
            if let Ok(decoded) = percent_decode_str(password).decode_utf8()
                && decoded != password
            {
                credentials.push(credential(name, decoded.into_owned()));
            }
        } else if reads(name, |variables| variables.headers) {
            for header_value in header_values(value) {
                credentials.push(credential(name, header_value.to_string()));
                if let Some(rest) = without_scheme(header_value) {
                    credentials.push(credential(name, rest.to_string()));
                }
            }
        }
    }
    credentials
}

/// The password in a proxy URL, as written. A URL without a scheme is
/// read as `http://`, as curl and reqwest read it, and the userinfo ends
/// at the authority's last `@`, as the WHATWG URL standard
/// (<https://url.spec.whatwg.org/#authority-state>), and so Claude Code,
/// reads it.
fn proxy_password(url: &str) -> Option<&str> {
    let rest = match url.split_once("://") {
        Some((scheme, rest))
            if scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
        {
            rest
        }
        _ => url,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (_, password) = userinfo.split_once(':')?;
    Some(password)
}

/// Each header's value in a variable the harness reads request headers
/// from, read as Claude Code reads it: a header per line, ending in `\n`
/// or `\r\n`, split at its first `:` and trimmed. Lines without a `:` or
/// a name are skipped.
fn header_values(headers: &str) -> impl Iterator<Item = &str> {
    headers.lines().filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        (!name.trim().is_empty()).then(|| value.trim())
    })
}

/// What a header value leaves without the scheme it opens with, if any: an
/// RFC 9110 token, then one or more spaces, then the rest
/// (<https://www.rfc-editor.org/rfc/rfc9110#section-11.4>).
fn without_scheme(value: &str) -> Option<&str> {
    let (scheme, rest) = value.split_once(' ')?;
    let rest = rest.trim();
    let token = !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c));
    (token && !rest.is_empty()).then_some(rest)
}

/// The prefix of the variables that are Linewright's own.
const OWN_PREFIX: &str = "LINEWRIGHT_";

/// Whether `name`, a variable's name or a pattern, starts with
/// [`OWN_PREFIX`]: `session-pass-env` never passes such a variable, and
/// neither setting may name one.
fn linewrights_own(name: &str) -> bool {
    name.starts_with(OWN_PREFIX)
}

/// Why neither setting may name a variable for which [`linewrights_own`]
/// holds.
const OWN_VARIABLES_REASON: &str = "`LINEWRIGHT_*` variables are Linewright's own";

/// Why `session-pass-env` may not name `name`, if it may not: a GitHub
/// token, or a variable or pattern of Linewright's own.
fn why_never_passed(name: &str) -> Option<&'static str> {
    if TOKEN_VARIABLES.contains(&name) {
        Some("sessions are never given Linewright's own credentials")
    } else if linewrights_own(name) {
        Some(OWN_VARIABLES_REASON)
    } else {
        None
    }
}

/// The `session-pass-env` setting: the variables of Linewright's
/// environment sessions are given beyond the table's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassEnv {
    names: VariableNames,
}

/// One layer's `session-env`, or the layers' together: the values sessions
/// are given, by name, taken as written. Its `Debug` gives the names alone,
/// as a value can be a secret.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SetEnv {
    values: BTreeMap<String, String>,
}

impl std::fmt::Debug for SetEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.values.keys()).finish()
    }
}

/// The operator's `session-pass-env` and `session-env`: the variables of
/// Linewright's environment that a session *may* be given, and the values
/// every session is set to. What a session is given is a [`SessionEnv`]:
/// [`OperatorEnv::for_repository`] makes a worker's, and
/// [`OperatorEnv::for_scorer`] a scorer's. A record of a run keeps it as
/// JSON: the names, in the order given, and the values set, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "KeptEnv", try_from = "KeptEnv")]
pub struct OperatorEnv {
    pass: PassEnv,
    set: SetEnv,
}

/// What a session is given beyond what Linewright sets itself: the
/// variables of Linewright's environment it is given, and the values set
/// in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionEnv {
    pass: PassEnv,
    set: SetEnv,
}

/// An [`OperatorEnv`] as a record keeps it: the names, in the order given,
/// and the values set, by name.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptEnv {
    pass: Vec<String>,
    set: BTreeMap<String, String>,
}

impl From<OperatorEnv> for KeptEnv {
    fn from(env: OperatorEnv) -> KeptEnv {
        KeptEnv {
            pass: env.pass.names().map(str::to_owned).collect(),
            set: env.set.values,
        }
    }
}

/// Refuses what [`PassEnv::new`] and [`held`] refuse: a record that this
/// release reads otherwise than the one that kept it.
impl TryFrom<KeptEnv> for OperatorEnv {
    type Error = String;

    fn try_from(kept: KeptEnv) -> Result<OperatorEnv, String> {
        Ok(OperatorEnv {
            pass: PassEnv::new(kept.pass)?,
            set: SetEnv {
                values: held(kept.set)?,
            },
        })
    }
}

/// The variables of Linewright's environment that sessions are given. Only
/// [`SessionEnv::split`] and [`OperatorEnv::split`] make one that holds any.
#[derive(Clone, Debug, Default)]
pub struct Given(Vec<(OsString, OsString)>);

impl Given {
    pub fn iter(&self) -> impl Iterator<Item = (&OsString, &OsString)> {
        self.0.iter().map(|(name, value)| (name, value))
    }

    /// Gives `set`'s values, each replacing a variable of the same name.
    fn set(&mut self, set: &SetEnv) {
        self.0.retain(|(name, _)| {
            name.to_str()
                .is_none_or(|name| !set.values.contains_key(name))
        });
        self.0.extend(
            set.values
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
        );
    }
}

/// Linewright's environment, split by what sessions are given.
#[derive(Debug, Default)]
pub struct Split {
    pub given: Given,
    /// The names of the rest, sorted, but for those Linewright sets for
    /// sessions itself.
    pub withheld: Vec<String>,
}

impl PassEnv {
    /// Refuses `GH_TOKEN`, `GITHUB_TOKEN`, any name or pattern that starts
    /// with `LINEWRIGHT_`, and a `*` anywhere but at a name's end.
    pub fn new(names: impl IntoIterator<Item = String>) -> Result<PassEnv, String> {
        let names: Vec<String> = names
            .into_iter()
            .map(|name| {
                if let Some(why) = why_never_passed(&name) {
                    return Err(format!(
                        "the setting `{PASS_SETTING}` names `{name}`: {why}"
                    ));
                }
                variable_names::check(PASS_SETTING, &name)?;
                Ok(name)
            })
            .collect::<Result<_, _>>()?;
        Ok(PassEnv {
            names: VariableNames::new(PASS_SETTING, names)?,
        })
    }

    /// These names and `more`'s.
    #[must_use]
    pub fn and(&self, more: &PassEnv) -> PassEnv {
        PassEnv {
            names: self.names.and(&more.names),
        }
    }

    /// The names, each a prefix where it ends in `*`, in the order given.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.patterns()
    }

    /// Whether a session of the harness whose variables are `harness`, or
    /// a build of the environment where it is `None`, is given `name`. A
    /// pattern never passes a variable `session-pass-env` may not name.
    fn passes(&self, name: &str, harness: Option<&Variables>) -> bool {
        in_table(name)
            || harness.is_some_and(|harness| harness.passes(name))
            || (why_never_passed(name).is_none() && self.names.matches(name))
    }
}

/// The setting as a flag or variable takes it: names separated by commas.
impl std::str::FromStr for PassEnv {
    type Err = String;

    fn from_str(names: &str) -> Result<PassEnv, String> {
        PassEnv::new(variable_names::comma_separated(names))
    }
}

/// `entries` as `session-env`'s values, by name, whatever the harness.
/// Refuses a name given twice, a name or value an environment can't hold,
/// a name of Linewright's own variables, and a name that Linewright sets
/// for every session itself.
pub fn held(
    entries: impl IntoIterator<Item = (String, String)>,
) -> Result<BTreeMap<String, String>, String> {
    let mut values = BTreeMap::new();
    for (name, value) in entries {
        let cannot_hold = |what: &str| {
            Err(format!(
                "the setting `{SET_SETTING}` sets {what}, which an environment can't hold"
            ))
        };
        if name.is_empty() {
            return cannot_hold("a variable with an empty name");
        }
        if name.contains('=') {
            return cannot_hold(&format!("`{name}`, a name with `=`"));
        }
        if name.contains('\0') {
            return cannot_hold(&format!("{name:?}, a name with a NUL byte"));
        }
        if value.contains('\0') {
            return cannot_hold(&format!("`{name}` to a value with a NUL byte"));
        }
        if values.contains_key(&name) {
            return Err(format!("the setting `{SET_SETTING}` sets `{name}` twice"));
        }
        if linewrights_own(&name) {
            return Err(format!(
                "the setting `{SET_SETTING}` sets `{name}`: {OWN_VARIABLES_REASON}"
            ));
        }
        if SET_FOR_EVERY_SESSION.contains(&name.as_str()) {
            return Err(format!(
                "the setting `{SET_SETTING}` sets `{name}`: Linewright sets `{name}` for \
                 sessions itself"
            ));
        }
        values.insert(name, value);
    }
    Ok(values)
}

impl SetEnv {
    /// One layer's values. Refuses a name given twice, a name or value an
    /// environment can't hold, and a name Linewright may set itself for
    /// sessions of any of the harnesses whose programs are `programs`.
    pub fn new(
        entries: impl IntoIterator<Item = (String, String)>,
        programs: &Programs,
    ) -> Result<SetEnv, String> {
        let values = held(entries)?;
        if let Some(name) = values
            .keys()
            .find(|name| not_set_by_operator(programs).any(|own| own == name.as_str()))
        {
            return Err(format!(
                "the setting `{SET_SETTING}` sets `{name}`: Linewright sets `{name}` for \
                 sessions itself"
            ));
        }
        Ok(SetEnv { values })
    }

    /// The layer the flag gives, once per entry, each `NAME=value` split at
    /// its first `=`, for sessions of the harnesses whose programs are
    /// `programs`.
    pub fn from_flags(entries: &[String], programs: &Programs) -> Result<SetEnv, String> {
        SetEnv::new(
            entries
                .iter()
                .map(|entry| match entry.split_once('=') {
                    Some((name, value)) => Ok((name.to_string(), value.to_string())),
                    None => Err(format!(
                        "the setting `{SET_SETTING}` is given {entry:?}, not `NAME=value`; \
                         `{PASS_SETTING}` lists variables to pass"
                    )),
                })
                .collect::<Result<Vec<_>, _>>()?,
            programs,
        )
    }

    /// Every name set here or in `lower`, with this value where both set
    /// one, as a table combines.
    #[must_use]
    pub fn over(&self, lower: &SetEnv) -> SetEnv {
        SetEnv {
            values: layer::table([self.values.clone(), lower.values.clone()]),
        }
    }

    /// The values set, by name.
    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    /// The names set, sorted.
    pub fn names(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }
}

impl OperatorEnv {
    pub fn new(pass: PassEnv, set: SetEnv) -> OperatorEnv {
        OperatorEnv { pass, set }
    }

    /// What a session of the repository's is given: the variables that the
    /// repository's `pass` names, and the values that the operator's and
    /// the repository's `set` set.
    ///
    /// # Errors
    ///
    /// The first wrong value of the repository's, as
    /// [`OperatorEnv::wrong_values`] gives them.
    pub fn for_repository(
        &self,
        set: Option<&BTreeMap<String, String>>,
        pass: Option<&PassEnv>,
    ) -> Result<SessionEnv, String> {
        if let Some(wrong) = self.wrong_values(set, pass).into_iter().next() {
            return Err(wrong);
        }
        Ok(SessionEnv {
            pass: pass.cloned().unwrap_or_default(),
            set: SetEnv {
                values: set.cloned().unwrap_or_default(),
            }
            .over(&self.set),
        })
    }

    /// The wrong values of the repository's `session-env`, `set`, and
    /// `session-pass-env`, `pass`: each name that `pass` gives that the
    /// operator's `session-pass-env` does not cover, then each name that
    /// `set` sets that the operator's `session-env` sets.
    pub fn wrong_values(
        &self,
        set: Option<&BTreeMap<String, String>>,
        pass: Option<&PassEnv>,
    ) -> Vec<String> {
        let uncovered = pass
            .into_iter()
            .flat_map(PassEnv::names)
            .filter(|name| !self.pass.names.covers(name));
        let set_twice = set
            .into_iter()
            .flat_map(BTreeMap::keys)
            .filter(|name| self.set.values.contains_key(name.as_str()));
        uncovered
            .map(|name| {
                format!(
                    "the setting `{PASS_SETTING}` lists `{name}`, which the operator's \
                     `{PASS_SETTING}` does not cover"
                )
            })
            .chain(set_twice.map(|name| {
                format!(
                    "the setting `{SET_SETTING}` sets `{name}`, which the operator's \
                     `{SET_SETTING}` sets"
                )
            }))
            .collect()
    }

    /// What a scorer's session is given, where the operator's `scorer`
    /// mapping gives `set` and `pass`, which take the place of the
    /// repository's: the variables that `pass` names, and none where the
    /// mapping gives none, and the values of the operator's `session-env`
    /// and of `set`, `set`'s where both set a name. The operator's
    /// `session-pass-env` need not cover `pass`.
    pub fn for_scorer(&self, set: Option<&SetEnv>, pass: Option<&PassEnv>) -> SessionEnv {
        SessionEnv {
            pass: pass.cloned().unwrap_or_default(),
            set: set.cloned().unwrap_or_default().over(&self.set),
        }
    }

    /// The names `session-env` sets, sorted.
    pub fn set_names(&self) -> Vec<String> {
        self.set.names()
    }

    /// `environment` split by what a build of the environment, given the
    /// whole pipeline's variables and no harness's, is given, as
    /// [`SessionEnv::split`] splits it.
    pub fn split(
        &self,
        environment: impl IntoIterator<Item = (OsString, OsString)>,
        set_by_linewright: &[&str],
    ) -> Split {
        split(&self.pass, &self.set, environment, set_by_linewright, None)
    }
}

impl SessionEnv {
    pub fn new(pass: PassEnv, set: SetEnv) -> SessionEnv {
        SessionEnv { pass, set }
    }

    /// `environment` split by what the session, of the harness whose
    /// variables are `harness`, is given, the values set replacing
    /// variables of the same name passed. `set_by_linewright` names the
    /// variables Linewright sets for sessions itself, which are not withheld
    /// whatever their values here.
    pub fn split(
        &self,
        environment: impl IntoIterator<Item = (OsString, OsString)>,
        set_by_linewright: &[&str],
        harness: &Variables,
    ) -> Split {
        split(
            &self.pass,
            &self.set,
            environment,
            set_by_linewright,
            Some(harness),
        )
    }
}

/// `environment` split by what a session of the harness whose variables are
/// `harness`, or a build where it is `None`, is given: the variables the
/// table, the harness and `pass` pass, then `set`'s values, each replacing
/// a variable of the same name.
/// `set_by_linewright` names the variables Linewright sets for sessions
/// itself, which are not withheld.
fn split(
    pass: &PassEnv,
    set: &SetEnv,
    environment: impl IntoIterator<Item = (OsString, OsString)>,
    set_by_linewright: &[&str],
    harness: Option<&Variables>,
) -> Split {
    let mut split = Split::default();
    for (name, value) in environment {
        match name.to_str() {
            Some(text) if pass.passes(text, harness) => split.given.0.push((name, value)),
            Some(text) if set_by_linewright.contains(&text) => {}
            _ => split.withheld.push(name.to_string_lossy().into_owned()),
        }
    }
    split.withheld.sort();
    split.given.set(set);
    split
}
