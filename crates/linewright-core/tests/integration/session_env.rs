use std::ffi::OsString;

use linewright_core::session_env::{OperatorEnv, PassEnv, SetEnv, held};
use linewright_core::testing::programs;
use rstest::rstest;

#[rstest]
#[case::the_gh_token("GH_TOKEN", "sessions are never given Linewright's own credentials")]
#[case::the_github_token(
    "GITHUB_TOKEN",
    "sessions are never given Linewright's own credentials"
)]
#[case::a_linewright_variable("LINEWRIGHT_FOO", "`LINEWRIGHT_*` variables are Linewright's own")]
#[case::a_linewright_pattern("LINEWRIGHT_*", "`LINEWRIGHT_*` variables are Linewright's own")]
#[test_log::test]
fn session_pass_env_refuses_a_github_token_and_a_name_or_pattern_of_linewrights(
    #[case] name: &str,
    #[case] why: &str,
) {
    let refused = PassEnv::new(["CARGO_HOME".to_string(), name.to_string()]).unwrap_err();

    assert_eq!(
        refused,
        format!("the setting `session-pass-env` names `{name}`: {why}")
    );
}

#[test_log::test]
fn session_pass_env_takes_a_pattern_that_also_matches_variables_of_linewrights() {
    let names = ["LINE*", "GH_*", "GH_TOKEN*", "*"].map(String::from);

    assert_eq!(
        PassEnv::new(names.clone())
            .unwrap()
            .names()
            .collect::<Vec<_>>(),
        names
    );
}

#[rstest]
#[case::any_linewright_variable("LINEWRIGHT_FOO")]
#[case::the_mark("LINEWRIGHT_CONTAIN_MARK")]
#[case::the_control_socket("LINEWRIGHT_CONTAIN_CONTROL")]
#[test_log::test]
fn session_env_refuses_a_linewright_variable_saying_it_is_linewrights_own(#[case] name: &str) {
    let refused = format!(
        "the setting `session-env` sets `{name}`: `LINEWRIGHT_*` variables are Linewright's own"
    );
    let entries = || [(name.to_string(), "x".to_string())];

    assert_eq!(held(entries()).unwrap_err(), refused);
    assert_eq!(SetEnv::new(entries(), &programs()).unwrap_err(), refused);
}

#[rstest]
#[case::a_prefix("LINE*")]
#[case::everything("*")]
#[test_log::test]
fn a_pattern_passes_no_github_token_or_linewright_variable(#[case] pattern: &str) {
    let operator = OperatorEnv::new(
        PassEnv::new([pattern.to_string()]).unwrap(),
        SetEnv::default(),
    );
    let host = [
        "LINEWRIGHT_SETUP_COMMAND",
        "LINEWRIGHT_CONTAIN_MARK",
        "LINEWRIGHT_WEBHOOK_SECRET",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "LINEAR_API_KEY",
    ]
    .map(|name| (OsString::from(name), OsString::from("host")));

    let split = operator.split(host, &[]);

    let given: Vec<&OsString> = split.given.iter().map(|(name, _)| name).collect();
    assert_eq!(given, ["LINEAR_API_KEY"]);
}
