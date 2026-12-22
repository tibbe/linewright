//! Antigravity's variables that Linewright's settings answer to, by the
//! names Antigravity CLI reads:
//! <https://antigravity.google/docs/install#antigravity-cli>.

use linewright_antigravity::PROGRAM;
use linewright_core::harness::Programs;
use linewright_core::secrets::Secrets;
use linewright_core::session_env::SetEnv;
use linewright_core::variable_names::VariableNames;

/// Antigravity CLI's program, as every harness's.
fn antigravity() -> Programs {
    Programs::new(|_| PROGRAM)
}

#[test_log::test]
fn every_credential_of_antigravitys_is_a_secret_without_being_named() {
    for name in PROGRAM.variables.credentials {
        let secrets = Secrets::of(
            &VariableNames::default(),
            [((*name).into(), "harness-s3cr3t".into())],
            &antigravity(),
        )
        .unwrap();

        assert_eq!(
            secrets.redaction().apply("key: harness-s3cr3t"),
            "key: [redacted]",
            "{name}"
        );
        assert_eq!(secrets.held_in(b"harness-s3cr3t"), Some(*name));
    }
    assert_eq!(PROGRAM.variables.credentials, ["GEMINI_API_KEY"]);
}

#[test_log::test]
fn session_env_setting_a_setting_of_antigravitys_that_linewright_sets_is_an_error() {
    let error = SetEnv::new(
        [(
            "AGY_CLI_DISABLE_AUTO_UPDATE".to_string(),
            "false".to_string(),
        )],
        &antigravity(),
    )
    .unwrap_err();

    assert!(error.contains("`AGY_CLI_DISABLE_AUTO_UPDATE`"), "{error}");
    assert!(error.contains("Linewright sets"), "{error}");
}
