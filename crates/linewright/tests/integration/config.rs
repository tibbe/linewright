use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use clap::{CommandFactory, Parser};
use linewright::cli::args::Cli;
use linewright_core::harness::HarnessKind;
use linewright_core::layer::{Layer, Sourced};
use linewright_core::pipeline::{WorkerSettings, check_pipeline};
use linewright_core::session_env::{OperatorEnv, PassEnv, SessionEnv, SetEnv};
use linewright_core::testing::{VARIABLES, model, programs};
use linewright_core::variable_names::VariableNames;
use linewright_core::work_settings::{
    Effort, Environments, Maintenance, Partial, RepoSettings, Resolved, SessionSettings,
    SessionWork, Setting, SetupCommand, SetupSettings, TimeoutSetting,
};
use linewright_shell::access::providers::Providers;
use linewright_shell::config::{Config, LogFormat, ResolveError};

fn resolve(args: &[&str], env: &[(&str, &str)], file: Option<&str>) -> Result<Config, String> {
    resolve_blaming(args, env, file).map_err(|e| e.to_string())
}

fn resolve_blaming(
    args: &[&str],
    env: &[(&str, &str)],
    file: Option<&str>,
) -> Result<Config, ResolveError> {
    let dir = tempfile::tempdir().unwrap();
    let mut argv = vec!["lw"];
    argv.extend(args);
    argv.push("status");
    let mut cli = Cli::try_parse_from(argv).unwrap();
    if let Some(file) = file {
        let path = dir.path().join("linewright.yaml");
        std::fs::write(&path, file).unwrap();
        cli.settings.config = Some(path);
    }
    let env: HashMap<String, String> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Config::resolve(
        &cli.settings.into(),
        dir.path(),
        &|key| env.get(key).cloned(),
        false,
        &programs(),
    )
}

/// The operator's settings for sessions under `config`, its file's model
/// `opus` where its layers set none.
fn sessions(config: &Config) -> SessionWork {
    let mut work = config.work.clone();
    if work.flags_and_env.model.is_none() {
        work.file.model.get_or_insert_with(|| model("claude/opus"));
    }
    work.for_sessions()
        .expect("the operator's layers set a model")
}

/// What sessions run with under `config`.
fn session(config: &Config) -> SessionSettings {
    sessions(config).for_session(&RepoSettings::default(), &Environments::default())
}

#[test_log::test]
fn a_configuration_replaces_what_it_sets_and_leaves_the_rest() {
    let config = resolve(
        &["--model", "claude/sonnet", "--effort", "high"],
        &[],
        Some("model: claude/haiku\nsession-timeout: 5m\n"),
    )
    .unwrap();
    let by = Partial {
        model: Some(model("claude/opus")),
        effort: None,
        session_timeout: Some(Duration::from_hours(2)),
    };

    let overridden = session(&config).overridden(&by);

    assert_eq!(
        overridden.model,
        Sourced::new(model("claude/opus"), Layer::Configuration)
    );
    assert_eq!(
        overridden.effort,
        Sourced::new(Effort::High, Layer::Operator)
    );
    assert_eq!(
        overridden.session_timeout,
        Sourced::new(Duration::from_hours(2), Layer::Configuration)
    );
    assert_eq!(
        overridden.timeout_setting.to_string(),
        "`session-timeout` in the configuration"
    );
    assert_eq!(overridden.sources()[&Setting::MODEL], Layer::Configuration);
}

#[test_log::test]
fn a_configuration_that_sets_nothing_changes_nothing() {
    let config = resolve(&[], &[], Some("model: claude/haiku\nsession-timeout: 5m\n")).unwrap();

    let overridden = session(&config).overridden(&Partial::default());

    assert_eq!(
        overridden.model,
        Sourced::new(model("claude/haiku"), Layer::Operator)
    );
    assert_eq!(
        overridden.effort,
        Sourced::new(Effort::Medium, Layer::Linewright)
    );
    assert_eq!(
        overridden.session_timeout,
        Sourced::new(Duration::from_mins(5), Layer::Operator)
    );
    assert_eq!(overridden.timeout_setting, TimeoutSetting::Pipeline);
}

/// The config `args` give in a working directory of their own, holding
/// `linewright.yaml` with `in_cwd` if given, and the directory.
fn resolve_in_cwd(args: &[&str], in_cwd: Option<&str>) -> (Config, tempfile::TempDir) {
    let cwd = tempfile::tempdir().unwrap();
    if let Some(text) = in_cwd {
        std::fs::write(cwd.path().join("linewright.yaml"), text).unwrap();
    }
    let mut argv = vec!["lw"];
    argv.extend(args);
    argv.push("status");
    let cli = Cli::try_parse_from(argv).unwrap();
    let config = Config::resolve(
        &cli.settings.into(),
        cwd.path(),
        &|_| None,
        false,
        &programs(),
    )
    .map_err(|e| e.to_string())
    .unwrap();
    (config, cwd)
}

const MISSING_MODEL: &str = "`model` is required to start a session: set it with `--model`, \
                             `LINEWRIGHT_MODEL` or `model` in the operator's config file";

#[test_log::test]
fn a_missing_required_setting_with_no_config_file_read_says_none_was_read_in_the_working_directory()
{
    let (config, cwd) = resolve_in_cwd(&[], None);
    let none_read = format!(
        ". No config file was read: there is no `linewright.yaml` in {}.",
        cwd.path().display()
    );

    assert_eq!(
        config.required_repo().unwrap_err().to_string(),
        format!("set `repo` (owner/name){none_read}")
    );
    assert_eq!(
        config.session_work().unwrap_err().to_string(),
        format!("{MISSING_MODEL}{none_read}")
    );
}

#[test_log::test]
fn a_missing_required_setting_in_a_config_file_that_was_read_says_nothing_of_the_file() {
    let elsewhere = tempfile::tempdir().unwrap();
    let named = elsewhere.path().join("operator.yaml");
    std::fs::write(&named, "effort: high\n").unwrap();

    for (config, _cwd) in [
        resolve_in_cwd(&[], Some("effort: high\n")),
        resolve_in_cwd(&["--config", named.to_str().unwrap()], None),
    ] {
        assert_eq!(
            config.required_repo().unwrap_err().to_string(),
            "set `repo` (owner/name)"
        );
        assert_eq!(
            config.session_work().unwrap_err().to_string(),
            MISSING_MODEL
        );
    }
}

#[test_log::test]
fn the_operators_model_is_a_flag_a_variable_or_a_key() {
    let model_of = |args: &[&str], env: &[(&str, &str)], file| {
        session(&resolve(args, env, file).unwrap()).model
    };
    let file = Some("model: claude/haiku\n");

    assert_eq!(
        model_of(&[], &[], file),
        Sourced::new(model("claude/haiku"), Layer::Operator)
    );
    assert_eq!(
        model_of(&[], &[("LINEWRIGHT_MODEL", "claude/sonnet")], file).value,
        model("claude/sonnet")
    );
    assert_eq!(
        model_of(
            &["--model", "claude/opus"],
            &[("LINEWRIGHT_MODEL", "claude/sonnet")],
            file
        )
        .value,
        model("claude/opus")
    );
}

#[test_log::test]
fn an_empty_model_is_an_error_naming_the_setting_and_where_it_was_given() {
    let in_file = resolve(&[], &[], Some("model: \"\"\n")).unwrap_err();
    let in_repo = RepoSettings::parse("model: \"\"\n").unwrap_err().join("; ");

    assert!(in_file.contains("linewright.yaml"), "{in_file}");
    for error in [
        resolve(&["--model", ""], &[], None).unwrap_err(),
        resolve(&[], &[("LINEWRIGHT_MODEL", "")], None).unwrap_err(),
        resolve(&[], &[("LINEWRIGHT_MODEL", " ")], None).unwrap_err(),
        in_file,
        in_repo,
    ] {
        assert!(
            error.contains("the setting `model` is empty: specify `HARNESS/MODEL`"),
            "{error}"
        );
    }
}

#[test_log::test]
fn a_model_names_a_harness_and_its_model_split_at_the_first_slash() {
    let given = resolve(&["--model", "claude/us.anthropic/opus"], &[], None).unwrap();
    let model = session(&given).model.value;

    assert_eq!(model.harness(), HarnessKind::Claude);
    assert_eq!(model.name().as_str(), "us.anthropic/opus");
    assert_eq!(model.to_string(), "claude/us.anthropic/opus");
}

#[test_log::test]
fn a_model_without_a_harness_and_a_model_name_is_an_error_saying_how_to_give_one() {
    for (text, expected) in [
        (
            "opus",
            r#"the setting `model` is "opus": specify `HARNESS/MODEL`, such as `claude/opus`"#,
        ),
        (
            "claude/",
            r#"the setting `model` is "claude/": specify `HARNESS/MODEL`, such as `claude/opus`"#,
        ),
        (
            "/opus",
            r#"the setting `model` is "/opus": specify `HARNESS/MODEL`, such as `claude/opus`"#,
        ),
    ] {
        let in_file = resolve(&[], &[], Some(&format!("model: \"{text}\"\n"))).unwrap_err();
        let in_repo = RepoSettings::parse(&format!("model: \"{text}\"\n"))
            .unwrap_err()
            .join("; ");

        assert!(in_file.contains("linewright.yaml"), "{in_file}");
        for error in [
            resolve(&["--model", text], &[], None).unwrap_err(),
            resolve(&[], &[("LINEWRIGHT_MODEL", text)], None).unwrap_err(),
            in_file,
            in_repo,
        ] {
            assert!(error.contains(expected), "{error}");
        }
    }
}

#[test_log::test]
fn an_antigravity_model_names_its_harness_and_its_model_wherever_it_is_set() {
    let flagged = session(&resolve(&["--model", "antigravity/gemini-4-neon"], &[], None).unwrap())
        .model
        .value;
    let in_repo = RepoSettings::parse("model: antigravity/gemini-pro-orchestrator\n");

    assert_eq!(flagged.harness(), HarnessKind::Antigravity);
    assert_eq!(flagged.name().as_str(), "gemini-4-neon");
    assert_eq!(flagged.to_string(), "antigravity/gemini-4-neon");
    assert!(in_repo.is_ok(), "{in_repo:?}");
}

#[test_log::test]
fn a_codex_model_names_its_harness_and_its_model_wherever_it_is_set() {
    let flagged = session(&resolve(&["--model", "codex/gpt-5.5"], &[], None).unwrap())
        .model
        .value;
    let variable = session(&resolve(&[], &[("LINEWRIGHT_MODEL", "codex/gpt-5.5")], None).unwrap())
        .model
        .value;
    let in_repo = RepoSettings::parse("model: codex/gpt-6-sol\n");

    for model in [flagged, variable] {
        assert_eq!(model.harness(), HarnessKind::Codex);
        assert_eq!(model.name().as_str(), "gpt-5.5");
        assert_eq!(model.to_string(), "codex/gpt-5.5");
    }
    assert!(in_repo.is_ok(), "{in_repo:?}");
}

#[test_log::test]
fn a_model_of_an_unknown_harness_is_an_error_listing_the_harnesses() {
    let expected = "the setting `model` specifies the harness `cursor`, which is not a harness: \
                    the harnesses are `antigravity`, `claude` and `codex`";
    let in_repo = RepoSettings::parse("model: cursor/composer\n")
        .unwrap_err()
        .join("; ");

    for error in [
        resolve(&["--model", "cursor/composer"], &[], None).unwrap_err(),
        resolve(&[], &[], Some("model: cursor/composer\n")).unwrap_err(),
        in_repo,
    ] {
        assert!(error.contains(expected), "{error}");
    }
}

#[test_log::test]
fn effort_is_a_flag_a_variable_or_a_key_and_unset_is_linewrights_medium() {
    let effort = |args: &[&str], env: &[(&str, &str)], file| {
        let args: Vec<&str> = ["--model", "claude/opus"]
            .iter()
            .chain(args)
            .copied()
            .collect();
        session(&resolve(&args, env, file).unwrap()).effort
    };
    let file = Some("effort: low\n");

    assert_eq!(
        effort(&[], &[], None),
        Sourced::new(Effort::Medium, Layer::Linewright)
    );
    assert_eq!(
        effort(&[], &[], file),
        Sourced::new(Effort::Low, Layer::Operator)
    );
    assert_eq!(
        effort(&[], &[("LINEWRIGHT_EFFORT", "xhigh")], file).value,
        Effort::Xhigh
    );
    assert_eq!(
        effort(
            &["--effort", "high"],
            &[("LINEWRIGHT_EFFORT", "xhigh")],
            file
        )
        .value,
        Effort::High
    );
}

#[test_log::test]
fn an_effort_outside_its_levels_is_an_error_naming_the_setting_and_the_file_that_gave_it() {
    let in_file = resolve(&[], &[], Some("effort: huge\n")).unwrap_err();

    assert!(in_file.contains("linewright.yaml"), "{in_file}");
    for error in [
        resolve(&["--effort", "huge"], &[], None).unwrap_err(),
        resolve(&[], &[("LINEWRIGHT_EFFORT", "huge")], None).unwrap_err(),
        in_file,
    ] {
        assert!(error.contains("`effort`"), "{error}");
        assert!(
            error.contains("`low`, `medium`, `high`, `xhigh` or `max`"),
            "{error}"
        );
    }
}

/// What sessions run with under `config` and the repository's file `repo`.
fn repo_session(config: &Config, repo: &str) -> SessionSettings {
    sessions(config).for_session(
        &RepoSettings::parse(repo).unwrap(),
        &Environments::default(),
    )
}

#[test_log::test]
fn the_repositorys_file_ranks_below_the_operators_flags_and_variables_and_above_the_operators_file()
{
    let repo = "model: claude/sonnet\n\
                effort: high\n\
                session-timeout: 20m\n";
    let config = resolve(
        &["--model", "claude/opus"],
        &[],
        Some("effort: max\nsession-timeout: 10m\n"),
    )
    .unwrap();

    let triage = repo_session(&config, repo);
    assert_eq!(
        triage.model,
        Sourced::new(model("claude/opus"), Layer::Operator)
    );
    assert_eq!(triage.effort, Sourced::new(Effort::High, Layer::Repository));
    assert_eq!(
        triage.session_timeout,
        Sourced::new(Duration::from_mins(20), Layer::Repository)
    );
    assert_eq!(triage.timeout_setting, TimeoutSetting::Pipeline);
}

#[test_log::test]
fn a_key_of_the_operators_in_the_repositorys_file_is_an_error_saying_it_is_the_operators() {
    for (file, key) in [("max-runs: 9\n", "max-runs"), ("secrets: KEY\n", "secrets")] {
        let error = RepoSettings::parse(file).unwrap_err().join("; ");

        assert!(error.contains(&format!("`{key}`")), "{file}: {error}");
        assert!(error.contains("operator's"), "{file}: {error}");
    }
}

#[test_log::test]
fn a_mistake_in_the_repositorys_file_is_an_error_naming_the_key() {
    for (file, named) in [
        ("colour: blue\n", "`colour`"),
        ("stages:\n  design:\n    model: claude/opus\n", "`stages`"),
        ("effort: huge\n", "`effort`"),
        ("session-timeout: long\n", "`session-timeout`"),
        ("model: [opus]\n", "`model`"),
        ("model: \"opus\n", "does not parse"),
    ] {
        let error = RepoSettings::parse(file).unwrap_err().join("; ");

        assert!(error.contains(named), "{file}: {error}");
        assert!(!error.contains("operator's"), "{file}: {error}");
    }
}

#[test_log::test]
fn the_earlier_names_of_the_benchmarking_commands_and_flags_are_unknown() {
    for (args, unknown) in [
        (&["replay", "task", "--out", "out"][..], "'replay'"),
        (&["judge", "task", "out"], "'judge'"),
        (&["suites"], "'suites'"),
        (&["suite", "show", "board"], "'suite'"),
        (&["experiment", "show", "1"], "'experiment'"),
        (
            &["benchmark", "remove-case", "board", "lanes"],
            "'remove-case'",
        ),
        (
            &[
                "capture",
                "43",
                "--name",
                "lanes",
                "--suite",
                "1",
                "--criteria",
                "c.md",
            ],
            "'--suite'",
        ),
        (&["--max-replays", "2", "status"], "'--max-replays'"),
    ] {
        let error = Cli::try_parse_from(["lw"].iter().chain(args)).unwrap_err();

        assert!(error.to_string().contains(unknown), "{args:?}: {error}");
    }
}

#[test_log::test]
fn a_runs_settings_name_the_operator_for_a_flag_or_the_operators_file_and_linewright_for_a_default()
{
    let from_flag = resolve(
        &["--model", "claude/opus"],
        &[],
        Some("session-timeout: 10m\n"),
    )
    .unwrap();
    let from_variable = resolve(
        &["--model", "claude/opus"],
        &[("LINEWRIGHT_SESSION_PASS_ENV", "CARGO_HOME")],
        None,
    )
    .unwrap();
    let set_in_file = resolve(
        &["--model", "claude/opus"],
        &[],
        Some("session-env: {CI: \"true\"}\n"),
    )
    .unwrap();
    let defaults = resolve(&["--model", "claude/opus"], &[], None).unwrap();

    let flagged = session(&from_flag);
    assert_eq!(
        flagged.model,
        Sourced::new(model("claude/opus"), Layer::Operator)
    );
    assert_eq!(
        flagged.session_timeout,
        Sourced::new(Duration::from_mins(10), Layer::Operator)
    );
    let sources = |config| session(config).sources();
    assert_eq!(
        (
            sources(&from_flag)[&Setting::SESSION_PASS_ENV],
            sources(&from_flag)[&Setting::SESSION_ENV]
        ),
        (Layer::Linewright, Layer::Linewright)
    );
    assert_eq!(
        (
            sources(&from_variable)[&Setting::SESSION_PASS_ENV],
            sources(&from_variable)[&Setting::SESSION_ENV]
        ),
        (Layer::Operator, Layer::Linewright)
    );
    assert_eq!(
        (
            sources(&set_in_file)[&Setting::SESSION_PASS_ENV],
            sources(&set_in_file)[&Setting::SESSION_ENV]
        ),
        (Layer::Linewright, Layer::Operator)
    );
    let defaulted = session(&defaults);
    assert_eq!(
        defaulted.effort,
        Sourced::new(Effort::Medium, Layer::Linewright)
    );
    assert_eq!(
        defaulted.session_timeout,
        Sourced::new(Duration::from_hours(6), Layer::Linewright)
    );
}

#[test_log::test]
fn a_flag_beats_the_environment_which_beats_the_file_which_beats_the_default() {
    let file = "repo: acme/file\nmax-runs: 2\npoll-interval: 5m\n";
    let env = [
        ("LINEWRIGHT_REPO", "acme/env"),
        ("LINEWRIGHT_MAX_RUNS", "3"),
    ];

    let config = resolve(&["--repo", "acme/flag"], &env, Some(file)).unwrap();

    assert_eq!(config.repo.as_deref(), Some("acme/flag"));
    assert_eq!(config.max_runs, 3);
    assert_eq!(config.poll_interval, Duration::from_mins(5));
    assert_eq!(
        session(&config).session_timeout,
        Sourced::new(Duration::from_hours(6), Layer::Linewright)
    );
}

#[test_log::test]
fn max_trials_is_read_from_the_file() {
    let config = resolve(&["--repo", "acme/widgets"], &[], Some("max-trials: 3\n")).unwrap();

    assert_eq!(config.max_trials, 3);
}

#[test_log::test]
fn max_trials_is_read_from_its_flag_and_defaults_to_1() {
    let flagged = resolve(&["--repo", "acme/widgets", "--max-trials", "2"], &[], None).unwrap();
    let unset = resolve(&["--repo", "acme/widgets"], &[], None).unwrap();

    assert_eq!(flagged.max_trials, 2);
    assert_eq!(unset.max_trials, 1);
}

#[test_log::test]
fn max_daily_cost_is_read_in_dollars_from_its_flag_or_the_file_and_defaults_to_no_limit() {
    let flagged = resolve(&["--max-daily-cost", "50"], &[], None).unwrap();
    let in_file = resolve(&[], &[], Some("max-daily-cost: 12.50\n")).unwrap();
    let unset = resolve(&[], &[], None).unwrap();

    let shown = |config: &Config| {
        config
            .max_daily_cost
            .map(|limit| limit.amount().to_string())
    };
    assert_eq!(shown(&flagged).as_deref(), Some("$50.00"));
    assert_eq!(shown(&in_file).as_deref(), Some("$12.50"));
    assert_eq!(shown(&unset), None);
}

#[test_log::test]
fn max_daily_cost_below_a_micro_dollar_is_a_micro_dollar() {
    let config = resolve(&["--max-daily-cost", "0.0000001"], &[], None).unwrap();

    assert_eq!(
        config.max_daily_cost.map(|limit| f64::from(limit.amount())),
        Some(0.000_001)
    );
}

#[test_log::test]
fn max_daily_cost_refuses_0_and_what_is_no_number_of_dollars() {
    for refused in [
        "0",
        "0.00",
        "-5",
        "-0.0000001",
        "fifty",
        "$50",
        "inf",
        "NaN",
        "",
    ] {
        let flag = format!("--max-daily-cost={refused}");
        let error = resolve(&[&flag], &[], None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "the setting `max-daily-cost` is {refused:?}: it is a number of US dollars \
                 above 0, such as `50` or `12.50`"
            )
        );
    }
}

#[test_log::test]
fn the_done_window_is_read_from_the_file() {
    let file = "repo: acme/widgets\ndone-window: 30d\n";

    let config = resolve(&[], &[], Some(file)).unwrap();

    assert_eq!(config.done_window, chrono::TimeDelta::days(30));
}

/// `spec-glob`, `spec-lookback`, `ci-timeout`, `ci-attempts`, `auto-merge`,
/// `briefs` and `stages` are no settings: each is unknown in the file, and
/// no flag.
#[test_log::test]
fn the_settings_of_the_fixed_stages_are_unknown() {
    for key in [
        "spec-glob",
        "spec-lookback",
        "ci-timeout",
        "ci-attempts",
        "auto-merge",
        "briefs",
        "stages",
    ] {
        let error = resolve(&[], &[], Some(&format!("{key}: x\n"))).unwrap_err();
        assert!(
            error.contains(&format!("an unknown setting `{key}`")),
            "{key}: {error}"
        );
        let flag = format!("--{key}");
        assert!(
            Cli::try_parse_from(["lw", flag.as_str(), "x", "status"]).is_err(),
            "{flag}"
        );
    }
}

#[test_log::test]
fn defaults_follow_the_spec() {
    let config = resolve(&["--repo", "acme/widgets"], &[], None).unwrap();

    assert_eq!(config.poll_interval, Duration::from_mins(1));
    assert_eq!(config.done_window, chrono::TimeDelta::days(7));
    assert_eq!(config.max_runs, 4);
    assert_eq!(config.max_trials, 1);
    assert!(
        config.work.clone().for_sessions().is_err(),
        "model has none"
    );
    let with_model = resolve(
        &["--repo", "acme/widgets", "--model", "claude/opus"],
        &[],
        None,
    )
    .unwrap();
    assert_eq!(
        session(&with_model).session_timeout,
        Sourced::new(Duration::from_hours(6), Layer::Linewright)
    );
    assert_eq!(session(&with_model).effort.value, Effort::Medium);
    assert_eq!(config.result_retries, 2);
    assert_eq!(config.log_format, LogFormat::Json, "not a terminal");
    assert!(config.work_dir.ends_with("linewright"));
    assert_eq!(config.operator_env, OperatorEnv::default());
    assert_eq!(config.secrets, VariableNames::default());
}

#[test_log::test]
fn a_bad_value_or_an_unknown_key_is_an_error_naming_the_setting() {
    assert!(
        resolve(&["--max-runs", "many"], &[], None)
            .unwrap_err()
            .contains("max-runs")
    );
    assert!(
        resolve(&[], &[("LINEWRIGHT_LOG_FORMAT", "xml")], None)
            .unwrap_err()
            .contains("log-format")
    );
    assert!(
        resolve(&[], &[], Some("max-wokers: 2\n"))
            .unwrap_err()
            .contains("max-wokers")
    );
}

fn blames_the_command_line(args: &[&str], env: &[(&str, &str)], file: Option<&str>) -> bool {
    match resolve_blaming(args, env, file) {
        Err(ResolveError::CommandLine(_)) => true,
        Err(ResolveError::Elsewhere(_)) => false,
        Ok(_) => panic!("{args:?}, {env:?} and {file:?} resolve"),
    }
}

#[test_log::test]
fn a_wrong_value_is_blamed_on_the_command_line_only_when_a_flag_gave_it() {
    let bad_env = [("LINEWRIGHT_LOG_FORMAT", "xml")];

    assert!(blames_the_command_line(&["--max-runs", "many"], &[], None));
    assert!(blames_the_command_line(
        &["--poll-interval", "soon"],
        &[],
        None
    ));
    assert!(!blames_the_command_line(&[], &bad_env, None));
    assert!(!blames_the_command_line(&[], &[], Some("max-runs: many\n")));
    assert!(!blames_the_command_line(
        &["--max-runs", "2"],
        &bad_env,
        None
    ));
    assert!(
        !blames_the_command_line(&["--webhook-address", "127.0.0.1:9000"], &[], None),
        "the secret is missing from the environment"
    );
}

/// The operator's file is `linewright.yaml` in the working directory, and a
/// `linewright.toml` there is not read.
#[test_log::test]
fn the_operators_file_is_linewright_yaml_in_the_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("linewright.yaml"), "model: claude/haiku\n").unwrap();
    std::fs::write(dir.path().join("linewright.toml"), "model = \"opus\"\n").unwrap();
    let cli = Cli::try_parse_from(["lw", "status"]).unwrap();

    let config = Config::resolve(
        &cli.settings.into(),
        dir.path(),
        &|_| None,
        false,
        &programs(),
    )
    .unwrap();

    assert_eq!(session(&config).model.value, model("claude/haiku"));
}

#[test_log::test]
fn a_file_that_does_not_parse_is_an_error_naming_it_with_the_line_and_column() {
    for file in ["model: claude/opus\nsecrets: [A\n"] {
        let operators = resolve(&[], &[], Some(file)).unwrap_err();
        let repositorys = RepoSettings::parse(file).unwrap_err().join("; ");

        assert!(operators.contains("linewright.yaml"), "{operators}");
        for error in [operators, repositorys] {
            assert!(error.contains("line 2, column"), "{file}: {error}");
        }
    }
}

#[test_log::test]
fn a_config_file_the_command_line_names_that_cannot_be_read_is_blamed_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.yaml");
    let cli = Cli::try_parse_from(["lw", "--config", missing.to_str().unwrap(), "status"]).unwrap();

    let resolved = Config::resolve(
        &cli.settings.into(),
        dir.path(),
        &|_| None,
        false,
        &programs(),
    );

    assert!(matches!(resolved, Err(ResolveError::CommandLine(_))));
}

#[test_log::test]
fn every_issue_is_in_scope_unless_a_label_is_required() {
    let unset = resolve(&[], &[], None).unwrap();
    let flag = resolve(&["--require-label", "linewright"], &[], None).unwrap();
    let env = resolve(
        &[],
        &[("LINEWRIGHT_REQUIRE_LABEL", "from-env")],
        Some("require-label: from-file\n"),
    )
    .unwrap();
    let file = resolve(&[], &[], Some("require-label: from-file\n")).unwrap();

    assert_eq!(unset.require_label, None);
    assert_eq!(flag.require_label.as_deref(), Some("linewright"));
    assert_eq!(env.require_label.as_deref(), Some("from-env"));
    assert_eq!(file.require_label.as_deref(), Some("from-file"));
}

#[test_log::test]
fn webhooks_are_off_without_the_secret() {
    let config = resolve(&[], &[], None).unwrap();

    assert!(config.webhooks.is_none());
}

#[test_log::test]
fn the_secret_turns_webhooks_on_at_the_default_address() {
    let config = resolve(&[], &[("LINEWRIGHT_WEBHOOK_SECRET", "s3cret")], None).unwrap();

    let webhooks = config.webhooks.unwrap();
    assert_eq!(webhooks.address.to_string(), "0.0.0.0:8080");
}

#[test_log::test]
fn the_webhook_address_is_a_flag_the_environment_or_the_file() {
    let secret = ("LINEWRIGHT_WEBHOOK_SECRET", "s3cret");
    let address = |args: &[&str], env: &[(&str, &str)], file| {
        let mut env = env.to_vec();
        env.push(secret);
        resolve(args, &env, file)
            .unwrap()
            .webhooks
            .unwrap()
            .address
            .to_string()
    };
    let file = Some("webhook-address: \"127.0.0.1:9000\"\n");

    assert_eq!(address(&[], &[], file), "127.0.0.1:9000");
    assert_eq!(
        address(
            &[],
            &[("LINEWRIGHT_WEBHOOK_ADDRESS", "localhost:9001")],
            file
        ),
        "localhost:9001"
    );
    assert_eq!(
        address(
            &["--webhook-address", "[::1]:9002"],
            &[("LINEWRIGHT_WEBHOOK_ADDRESS", "localhost:9001")],
            file
        ),
        "[::1]:9002"
    );
}

#[test_log::test]
fn a_webhook_address_that_is_not_a_host_and_port_is_an_error_naming_the_setting() {
    let secret = [("LINEWRIGHT_WEBHOOK_SECRET", "s3cret")];
    for bad in [
        "8080",
        "localhost",
        ":8080",
        "localhost:http",
        "localhost:99999",
    ] {
        let error = resolve(&["--webhook-address", bad], &secret, None).unwrap_err();

        assert!(error.contains("webhook-address"), "{bad}: {error}");
    }
}

#[test_log::test]
fn a_webhook_address_without_the_secret_is_an_error_naming_the_secret() {
    let flag = resolve(&["--webhook-address", "127.0.0.1:9000"], &[], None).unwrap_err();
    let env = resolve(
        &[],
        &[("LINEWRIGHT_WEBHOOK_ADDRESS", "127.0.0.1:9000")],
        None,
    )
    .unwrap_err();
    let file = resolve(&[], &[], Some("webhook-address: \"127.0.0.1:9000\"\n")).unwrap_err();
    let the_default = resolve(&["--webhook-address", "0.0.0.0:8080"], &[], None).unwrap_err();

    for error in [flag, env, file, the_default] {
        assert!(error.contains("LINEWRIGHT_WEBHOOK_SECRET"), "{error}");
    }
}

#[test_log::test]
fn the_webhook_secret_is_not_a_flag_or_a_file_key() {
    let flag = Cli::try_parse_from(["lw", "--webhook-secret", "s3cret", "status"]);
    let file = resolve(&[], &[], Some("webhook-secret: s3cret\n")).unwrap_err();

    assert!(flag.is_err());
    assert!(file.contains("webhook-secret"), "{file}");
}

#[test_log::test]
fn the_webhook_secret_is_not_shown_in_the_config() {
    let config = resolve(&[], &[("LINEWRIGHT_WEBHOOK_SECRET", "s3cret")], None).unwrap();

    let shown = format!("{config:?}");
    assert!(!shown.contains("s3cret"), "{shown}");
}

/// `lw --help` and the lines that start at `flag`'s.
fn help_for(flag: &str) -> (String, String) {
    let help = Cli::command().render_long_help().to_string();
    let lines = help
        .lines()
        .skip_while(|line| !line.contains(flag))
        .take(4)
        .collect::<Vec<_>>()
        .join("\n");
    (help, lines)
}

#[test_log::test]
fn help_lists_the_webhook_address_with_its_default() {
    let (help, line) = help_for("--webhook-address");
    assert!(
        line.contains("[default: 0.0.0.0:8080 with `LINEWRIGHT_WEBHOOK_SECRET` set"),
        "{help}"
    );
}

#[test_log::test]
fn help_lists_the_session_timeout_with_its_default() {
    let (help, line) = help_for("--session-timeout");
    assert!(line.contains("[default: 6h]"), "{help}");
}

fn pass_env(names: &[&str]) -> PassEnv {
    PassEnv::new(names.iter().map(ToString::to_string)).unwrap()
}

fn set_env(values: &[(&str, &str)]) -> SetEnv {
    SetEnv::new(
        values
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string())),
        &programs(),
    )
    .unwrap()
}

fn operator_env_of(names: &[&str], values: &[(&str, &str)]) -> OperatorEnv {
    OperatorEnv::new(pass_env(names), set_env(values))
}

#[test_log::test]
fn session_pass_env_joins_the_names_of_the_flag_the_environment_and_the_file() {
    let file = Some("session-pass-env: [CARGO_HOME, RUSTUP_HOME]\n");
    let env = [("LINEWRIGHT_SESSION_PASS_ENV", "CARGO_*,SCCACHE_DIR")];

    let from_file = resolve(&[], &[], file).unwrap();
    let joined = resolve(&["--session-pass-env", "RUSTC_WRAPPER"], &env, file).unwrap();

    assert_eq!(
        from_file.operator_env,
        operator_env_of(&["CARGO_HOME", "RUSTUP_HOME"], &[])
    );
    let given = joined.operator_env.split(
        [
            "RUSTC_WRAPPER",
            "CARGO_TARGET_DIR",
            "SCCACHE_DIR",
            "RUSTUP_HOME",
            "OTHER",
        ]
        .map(|name| (name.into(), "v".into())),
        &[],
    );
    assert_eq!(given.withheld, ["OTHER"]);
}

#[test_log::test]
fn session_env_sets_each_name_from_the_flag_over_the_file() {
    let config = resolve(
        &["--session-env", "A=1"],
        &[],
        Some("session-env: {B: \"2\", A: \"3\"}\n"),
    )
    .unwrap();

    assert_eq!(
        config.operator_env,
        operator_env_of(&[], &[("A", "1"), ("B", "2")])
    );
}

#[test_log::test]
fn session_env_takes_its_values_as_written() {
    let config = resolve(
        &["--session-env", "URL=a=b,c", "--session-env", "EMPTY="],
        &[],
        Some("session-env: {HOME_TOO: $HOME, LINES: \"one\\ntwo\"}\n"),
    )
    .unwrap();

    assert_eq!(
        config.operator_env,
        operator_env_of(
            &[],
            &[
                ("URL", "a=b,c"),
                ("EMPTY", ""),
                ("HOME_TOO", "$HOME"),
                ("LINES", "one\ntwo"),
            ]
        )
    );
}

#[test_log::test]
fn session_env_takes_a_number_or_a_boolean_as_its_text() {
    let config = resolve(&[], &[], Some("session-env: {DEBUG: 1, CI: true}\n")).unwrap();

    assert_eq!(
        config.operator_env,
        operator_env_of(&[], &[("CI", "true"), ("DEBUG", "1")])
    );
}

#[test_log::test]
fn session_env_has_no_environment_variable() {
    let config = resolve(&[], &[("LINEWRIGHT_SESSION_ENV", "A=1")], None).unwrap();

    assert_eq!(config.operator_env, OperatorEnv::default());
}

#[test_log::test]
fn a_mistake_in_session_envs_flag_is_a_command_line_error_naming_the_setting() {
    for (entries, says) in [
        (&["CARGO_HOME"][..], "`session-pass-env`"),
        (&["A=1", "A=2"][..], "`A` twice"),
        (&["=1"][..], "empty name"),
        (&["A=x\0y"][..], "NUL"),
        (&["TMPDIR=/tmp"][..], "`TMPDIR`"),
    ] {
        let args: Vec<&str> = entries
            .iter()
            .flat_map(|entry| ["--session-env", entry])
            .collect();

        let error = resolve(&args, &[], None).unwrap_err();

        assert!(error.contains("`session-env`"), "{entries:?}: {error}");
        assert!(error.contains(says), "{entries:?}: {error}");
        assert!(blames_the_command_line(&args, &[], None), "{entries:?}");
    }
}

#[test_log::test]
fn a_mistake_in_session_env_in_the_file_is_an_error_naming_the_file_and_the_setting() {
    for (file, says) in [
        ("session-env: [CARGO_HOME]\n", "`session-pass-env`"),
        ("session-env: {\"\": \"1\"}\n", "empty name"),
        ("session-env: {\"A=B\": \"1\"}\n", "`=`"),
        ("session-env: {A: \"x\\u0000y\"}\n", "NUL"),
        ("session-env: {\"A\\u0000\": \"y\"}\n", "NUL"),
        ("session-env: {A: [\"1\"]}\n", "string"),
        ("session-env: \"A=1\"\n", "`session-env`"),
    ] {
        let error = resolve(&[], &[], Some(file)).unwrap_err();

        assert!(error.contains("linewright.yaml"), "{file}: {error}");
        assert!(error.contains("`session-env`"), "{file}: {error}");
        assert!(error.contains(says), "{file}: {error}");
        assert!(!blames_the_command_line(&[], &[], Some(file)), "{file}");
    }
}

#[test_log::test]
fn session_env_setting_a_variable_linewright_may_set_itself_is_an_error() {
    for name in [
        "TMPDIR",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "CLAUDE_SCRIPTED_SHELL",
    ] {
        let error = resolve(&[], &[], Some(&format!("session-env:\n  {name}: x\n"))).unwrap_err();

        assert!(error.contains(&format!("`{name}`")), "{error}");
        assert!(error.contains("Linewright sets"), "{error}");
    }
}

#[test_log::test]
fn session_env_setting_a_linewright_variable_is_an_error_saying_they_are_linewrights_own() {
    let error = resolve(&[], &[], Some("session-env:\n  LINEWRIGHT_FOO: x\n")).unwrap_err();

    assert!(error.contains("`LINEWRIGHT_FOO`"), "{error}");
    assert!(
        error.contains("`LINEWRIGHT_*` variables are Linewright's own"),
        "{error}"
    );
}

#[test_log::test]
fn session_pass_env_naming_a_github_token_or_a_linewright_variable_is_an_error_saying_why() {
    for (name, says) in [
        ("GH_TOKEN", "never given"),
        ("LINEWRIGHT_WEBHOOK_SECRET", "Linewright's own"),
    ] {
        let error = resolve(
            &["--session-pass-env", &format!("CARGO_HOME,{name}")],
            &[],
            None,
        )
        .unwrap_err();

        assert!(error.contains("session-pass-env"), "{error}");
        assert!(error.contains(&format!("`{name}`")), "{error}");
        assert!(error.contains(says), "{error}");
    }
}

#[test_log::test]
fn a_wrong_name_in_session_pass_env_is_blamed_on_the_layer_that_gave_it() {
    let flag = ["--session-pass-env", "CARGO_HOME"];
    let bad_env = [("LINEWRIGHT_SESSION_PASS_ENV", "GH_TOKEN")];
    let bad_file = Some("session-pass-env: [RUSTUP_HOME, GH_TOKEN]\n");

    assert!(blames_the_command_line(
        &["--session-pass-env", "GH_TOKEN"],
        &[],
        bad_file
    ));
    assert!(!blames_the_command_line(&flag, &bad_env, None));
    assert!(!blames_the_command_line(&flag, &[], bad_file));
    let error = resolve(&flag, &[], bad_file).unwrap_err();
    assert!(error.contains("linewright.yaml"), "{error}");
    assert!(error.contains("`GH_TOKEN`"), "{error}");
}

#[test_log::test]
fn a_session_pass_env_pattern_matching_a_variable_of_linewrights_is_no_error() {
    let config = resolve(&["--session-pass-env", "LINE*,GH_*"], &[], None);

    assert!(config.is_ok(), "{config:?}");
}

#[test_log::test]
fn session_pass_env_with_a_star_but_at_a_names_end_is_an_error_saying_why() {
    for name in ["CARGO_*_HOME", "*CARGO"] {
        let error = resolve(
            &["--session-pass-env", &format!("RUSTUP_HOME,{name}")],
            &[],
            None,
        )
        .unwrap_err();

        assert!(
            error.contains(&format!(
                "the setting `session-pass-env` names `{name}`: a `*` can only end a name"
            )),
            "{error}"
        );
    }
}

#[test_log::test]
fn help_lists_session_env_and_session_pass_env_with_their_forms() {
    for (flag, form) in [
        ("--session-env", "--session-env <NAME=VALUE>"),
        ("--session-pass-env", "--session-pass-env <NAMES>"),
    ] {
        let (help, line) = help_for(flag);
        assert!(line.contains(form), "{help}");
        assert!(line.contains("[default: none]"), "{help}");
    }
}

fn secrets(names: &[&str]) -> VariableNames {
    VariableNames::new("secrets", names.iter().map(ToString::to_string)).unwrap()
}

#[test_log::test]
fn secrets_joins_the_names_of_the_flag_the_environment_and_the_file() {
    let file = Some("secrets: [AWS_SECRET_ACCESS_KEY, NPM_*]\n");
    let env = [("LINEWRIGHT_SECRETS", "SENTRY_*,DATABASE_URL")];

    let from_file = resolve(&[], &[], file).unwrap();
    let from_env = resolve(&[], &env, None).unwrap();
    let joined = resolve(&["--secrets", "SIGNING_KEY"], &env, file).unwrap();

    assert_eq!(
        from_file.secrets,
        secrets(&["AWS_SECRET_ACCESS_KEY", "NPM_*"])
    );
    assert_eq!(from_env.secrets, secrets(&["SENTRY_*", "DATABASE_URL"]));
    assert_eq!(
        joined.secrets,
        secrets(&[
            "SIGNING_KEY",
            "SENTRY_*",
            "DATABASE_URL",
            "AWS_SECRET_ACCESS_KEY",
            "NPM_*"
        ])
    );
}

#[test_log::test]
fn a_secret_named_at_two_layers_counts_once() {
    let joined = resolve(
        &["--secrets", "A,B"],
        &[("LINEWRIGHT_SECRETS", "B")],
        Some("secrets: [A, C]\n"),
    )
    .unwrap();

    assert_eq!(joined.secrets, secrets(&["A", "B", "C"]));
}

#[test_log::test]
fn a_secret_that_is_not_a_name_is_an_error_naming_the_layer_that_gave_it() {
    let file = Some("secrets: [\"*TOKEN\"]\n");

    let error = resolve(&["--secrets", "A"], &[], file).unwrap_err();

    assert!(error.contains("linewright.yaml"), "{error}");
}

#[test_log::test]
fn secrets_naming_a_variable_that_is_unset_is_no_error_resolving_the_config() {
    let config = resolve(&["--secrets", "AWS_SECRET_ACCESS_KEY"], &[], None);

    assert!(config.is_ok());
}

#[test_log::test]
fn secrets_with_a_star_but_at_a_names_end_is_an_error_saying_why() {
    for name in ["NPM_*_TOKEN", "*TOKEN"] {
        let error = resolve(&["--secrets", &format!("NPM_TOKEN,{name}")], &[], None).unwrap_err();

        assert!(
            error.contains(&format!(
                "the setting `secrets` names `{name}`: a `*` can only end a name"
            )),
            "{error}"
        );
    }
}

#[test_log::test]
fn help_lists_secrets_with_its_default() {
    let (help, line) = help_for("--secrets");
    assert!(line.contains("[default: none]"), "{help}");
}

#[test_log::test]
fn only_the_list_settings_are_lists_in_the_file() {
    let error = resolve(&[], &[], Some("repo: [acme/widgets]\n")).unwrap_err();

    assert!(error.contains("`repo`"), "{error}");
}

/// The variables of a web UI at `https://lw.example.com`, and of its
/// providers' client IDs and secrets.
const PUBLIC_URL: (&str, &str) = ("LINEWRIGHT_PUBLIC_URL", "https://lw.example.com");
const GOOGLE_ID: (&str, &str) = ("LINEWRIGHT_GOOGLE_CLIENT_ID", "google-id");
const GOOGLE_SECRET: (&str, &str) = ("LINEWRIGHT_GOOGLE_CLIENT_SECRET", "google-s3cret");
const GITHUB_ID: (&str, &str) = ("LINEWRIGHT_GITHUB_CLIENT_ID", "github-id");
const GITHUB_SECRET: (&str, &str) = ("LINEWRIGHT_GITHUB_CLIENT_SECRET", "github-s3cret");

/// The variables of a web UI signing people in with Google.
const GOOGLE_UI: [(&str, &str); 3] = [PUBLIC_URL, GOOGLE_ID, GOOGLE_SECRET];

/// GitHub's client ID and secret, as variables.
const GITHUB: [(&str, &str); 2] = [GITHUB_ID, GITHUB_SECRET];

/// `GOOGLE_UI` with `more` after it.
fn google_ui_and<'a>(more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    GOOGLE_UI.iter().chain(more).copied().collect()
}

#[test_log::test]
fn without_public_url_serve_serves_no_web_ui() {
    let config = resolve(&[], &[], None).unwrap();
    let at_its_default = resolve(&["--ui-address", "127.0.0.1:8081"], &[], None).unwrap();

    assert!(config.ui.is_none());
    assert!(at_its_default.ui.is_none());
}

#[test_log::test]
fn the_web_ui_is_served_on_127_0_0_1_8081_at_public_url_by_default() {
    let config = resolve(&[], &GOOGLE_UI, None).unwrap();

    let ui = config.ui.unwrap();
    assert_eq!(ui.address.to_string(), "127.0.0.1:8081");
    assert_eq!(ui.public_url.to_string(), "https://lw.example.com/");
    let google = ui.providers.google().unwrap();
    assert_eq!(google.client_id.as_str(), "google-id");
    assert_eq!(google.secret.expose(), "google-s3cret");
    assert!(ui.providers.github().is_none());
    assert!(ui.manager.is_none());
}

#[test_log::test]
fn the_ui_settings_are_keys_in_the_file_or_flags_that_add_to_its_lists() {
    let file = "public-url: \"https://lw.example.com\"\n\
                google-client-id: google-id\n\
                google-signup-domains: [example.com, Example.ORG.]\n\
                github-client-id: github-id\n\
                github-signup-orgs: [acme, Widgets/Core-Team]\n\
                manager: \"github:Octo-Cat\"\n";
    let secrets = [GOOGLE_SECRET, GITHUB_SECRET];

    let from_file = resolve(&[], &secrets, Some(file)).unwrap();
    let from_flags = resolve(
        &[
            "--public-url",
            "https://127.0.0.1:9000",
            "--google-client-id",
            "flag-id",
            "--google-signup-domains",
            "flag.example",
        ],
        &secrets,
        Some(file),
    )
    .unwrap();

    let in_file = from_file.ui.unwrap();
    let Providers::Both(google, github) = &in_file.providers else {
        panic!("{:?}", in_file.providers);
    };
    assert_eq!(google.client_id.as_str(), "google-id");
    assert_eq!(google.signup.domains(), ["example.com", "example.org"]);
    assert_eq!(github.client_id.as_str(), "github-id");
    assert_eq!(github.secret.expose(), "github-s3cret");
    let memberships: Vec<(&str, Option<&str>)> = github
        .signup
        .memberships()
        .iter()
        .map(|membership| (membership.organization(), membership.team()))
        .collect();
    assert_eq!(
        memberships,
        [("acme", None), ("widgets", Some("core-team"))]
    );
    assert_eq!(in_file.manager.unwrap().to_string(), "github:octo-cat");
    let by_flags = from_flags.ui.unwrap();
    assert_eq!(by_flags.public_url.to_string(), "https://127.0.0.1:9000/");
    let flagged = by_flags.providers.google().unwrap();
    assert_eq!(flagged.client_id.as_str(), "flag-id");
    assert_eq!(
        flagged.signup.domains(),
        ["flag.example", "example.com", "example.org"]
    );
}

#[test_log::test]
fn public_url_is_https() {
    for (given, url) in [
        ("https://lw.example.com", "https://lw.example.com/"),
        (
            "HTTPS://LW.Example.com:8443/",
            "https://lw.example.com:8443/",
        ),
        ("https://192.0.2.7", "https://192.0.2.7/"),
        ("https://127.0.0.1:8081", "https://127.0.0.1:8081/"),
        ("https://[::1]:8081", "https://[::1]:8081/"),
    ] {
        let env = [("LINEWRIGHT_PUBLIC_URL", given), GOOGLE_ID, GOOGLE_SECRET];

        let ui = resolve(&[], &env, None).unwrap().ui.unwrap();

        assert_eq!(ui.public_url.to_string(), url, "{given}");
    }
}

#[test_log::test]
fn a_public_url_that_is_not_https_is_an_error_naming_it() {
    for bad in [
        "http://lw.example.com",
        "http://localhost:8081",
        "http://[::1]:8081",
        "http://192.0.2.7",
        "ftp://lw.example.com",
        "lw.example.com",
        "https://lw.example.com/linewright",
        "https://lw.example.com/?a=b",
        "https://lw.example.com/#top",
        "https://someone@lw.example.com",
        "https://.",
        "https://lw_example.com",
    ] {
        let error = resolve(&["--public-url", bad], &[GOOGLE_ID, GOOGLE_SECRET], None).unwrap_err();

        assert!(
            error.starts_with("the setting `public-url` is "),
            "{bad}: {error}"
        );
        assert!(error.contains(bad), "{bad}: {error}");
    }
}

#[test_log::test]
fn a_public_url_over_http_is_an_error_saying_it_is_https() {
    let error = resolve(
        &["--public-url", "http://127.0.0.1:8081"],
        &[GOOGLE_ID, GOOGLE_SECRET],
        None,
    )
    .unwrap_err();

    assert_eq!(
        error,
        "the setting `public-url` is \"http://127.0.0.1:8081\": it is HTTPS, such as \
         `https://linewright.example.com`"
    );
}

#[test_log::test]
fn ui_address_away_from_its_default_without_public_url_is_an_error_naming_both() {
    for ui_address in ["0.0.0.0:9000", ""] {
        let error = resolve(&["--ui-address", ui_address], &[], None).unwrap_err();

        assert_eq!(
            error,
            "the setting `ui-address` is set, but `public-url` is not: \
             set `public-url` to serve the web UI, or unset `ui-address`",
            "{ui_address:?}"
        );
    }
}

#[test_log::test]
fn a_ui_setting_without_public_url_is_an_error_naming_it() {
    for (setting, variable, value) in [
        (
            "google-client-id",
            "LINEWRIGHT_GOOGLE_CLIENT_ID",
            "google-id",
        ),
        (
            "google-signup-domains",
            "LINEWRIGHT_GOOGLE_SIGNUP_DOMAINS",
            "example.com",
        ),
        (
            "github-client-id",
            "LINEWRIGHT_GITHUB_CLIENT_ID",
            "github-id",
        ),
        (
            "github-signup-orgs",
            "LINEWRIGHT_GITHUB_SIGNUP_ORGS",
            "acme",
        ),
        ("manager", "LINEWRIGHT_MANAGER", "google:alice@example.com"),
    ] {
        let error = resolve(&[], &[(variable, value)], None).unwrap_err();

        assert_eq!(
            error,
            format!(
                "the setting `{setting}` is set, but `public-url` is not: \
                 set `public-url` to serve the web UI, or unset `{setting}`"
            )
        );
    }
}

#[test_log::test]
fn a_sign_up_rule_without_its_providers_client_id_is_an_error_naming_both() {
    let google = resolve(
        &[],
        &[
            PUBLIC_URL,
            GITHUB_ID,
            GITHUB_SECRET,
            ("LINEWRIGHT_GOOGLE_SIGNUP_DOMAINS", "example.com"),
        ],
        None,
    )
    .unwrap_err();
    let github = resolve(
        &[],
        &google_ui_and(&[("LINEWRIGHT_GITHUB_SIGNUP_ORGS", "acme")]),
        None,
    )
    .unwrap_err();

    assert_eq!(
        google,
        "the setting `google-signup-domains` is set, but `google-client-id` is not: \
         set `google-client-id` to sign people in with Google, or unset `google-signup-domains`"
    );
    assert_eq!(
        github,
        "the setting `github-signup-orgs` is set, but `github-client-id` is not: \
         set `github-client-id` to sign people in with GitHub, or unset `github-signup-orgs`"
    );
}

#[test_log::test]
fn a_client_secret_without_its_providers_client_id_is_an_error_naming_both() {
    let google = resolve(
        &[],
        &[PUBLIC_URL, GITHUB_ID, GITHUB_SECRET, GOOGLE_SECRET],
        None,
    )
    .unwrap_err();
    let github = resolve(&[], &google_ui_and(&[GITHUB_SECRET]), None).unwrap_err();
    let without_public_url = resolve(&[], &[GITHUB_SECRET], None).unwrap_err();

    assert_eq!(
        google,
        "`LINEWRIGHT_GOOGLE_CLIENT_SECRET` is set, but the setting `google-client-id` is not: \
         set `google-client-id` to sign people in with Google, or unset \
         `LINEWRIGHT_GOOGLE_CLIENT_SECRET`"
    );
    for error in [github, without_public_url] {
        assert_eq!(
            error,
            "`LINEWRIGHT_GITHUB_CLIENT_SECRET` is set, but the setting `github-client-id` is \
             not: set `github-client-id` to sign people in with GitHub, or unset \
             `LINEWRIGHT_GITHUB_CLIENT_SECRET`"
        );
    }
}

#[test_log::test]
fn manager_naming_a_provider_without_a_client_id_is_an_error_naming_both() {
    let github = resolve(&["--manager", "github:octocat"], &GOOGLE_UI, None).unwrap_err();
    let google = resolve(
        &["--manager", "google:alice@example.com"],
        &[PUBLIC_URL, GITHUB_ID, GITHUB_SECRET],
        None,
    )
    .unwrap_err();

    assert_eq!(
        github,
        "the setting `manager` names a GitHub identity, but `github-client-id` is not set: \
         set `github-client-id` to sign people in with GitHub, or name a Google identity"
    );
    assert_eq!(
        google,
        "the setting `manager` names a Google identity, but `google-client-id` is not set: \
         set `google-client-id` to sign people in with Google, or name a GitHub identity"
    );
}

#[test_log::test]
fn manager_names_a_google_email_or_a_github_login_ignoring_case() {
    let env = google_ui_and(&GITHUB);
    let manager = |name: &str| {
        resolve(&["--manager", name], &env, None)
            .unwrap()
            .ui
            .unwrap()
            .manager
            .unwrap()
            .to_string()
    };

    assert_eq!(
        manager("google:Alice@Example.com"),
        "google:alice@example.com"
    );
    assert_eq!(manager("GitHub:Octo-Cat"), "github:octo-cat");
    assert_eq!(manager("github:Mona_Acme"), "github:mona_acme");
}

#[test_log::test]
fn a_manager_that_names_no_identity_is_an_error_naming_it() {
    let env = google_ui_and(&GITHUB);
    for bad in [
        "alice@example.com",
        "google:alice",
        "google:@example.com",
        "google:alice@",
        "github:",
        "github:octo cat",
        "github:octo@cat",
        "github:-octocat",
        "github:octo--cat",
        "github:a123456789a123456789a123456789a123456789",
        "google:alice@bob@example.com",
        "gitlab:octocat",
    ] {
        let error = resolve(&["--manager", bad], &env, None).unwrap_err();

        assert!(
            error.starts_with(&format!("the setting `manager` is {bad:?}: ")),
            "{bad}: {error}"
        );
    }
}

#[test_log::test]
fn a_sign_up_rule_entry_that_names_no_domain_or_organization_is_an_error_naming_it() {
    let env = google_ui_and(&GITHUB);
    for (flag, bad) in [
        ("--google-signup-domains", "@example.com"),
        ("--google-signup-domains", "example.com/x"),
        ("--google-signup-domains", "*.example.com"),
        ("--google-signup-domains", "example.com:443"),
        ("--github-signup-orgs", "acme/core/x"),
        ("--github-signup-orgs", "/core"),
        ("--github-signup-orgs", "acme/"),
        ("--github-signup-orgs", "ac me"),
        ("--google-signup-domains", "example-.com"),
    ] {
        let error = resolve(&[flag, bad], &env, None).unwrap_err();

        assert!(
            error.contains(&format!("the setting `{}` names {bad:?}", &flag[2..])),
            "{bad}: {error}"
        );
    }
}

#[test_log::test]
fn public_url_with_an_empty_ui_address_is_an_error_naming_both() {
    let error = resolve(&["--ui-address", ""], &GOOGLE_UI, None).unwrap_err();

    assert_eq!(
        error,
        "the setting `public-url` is set, but `ui-address` is empty: \
         set `ui-address` to serve the web UI on it, or unset `public-url`"
    );
}

#[test_log::test]
fn public_url_without_a_client_id_is_an_error_naming_the_providers() {
    let error = resolve(&[], &[PUBLIC_URL], None).unwrap_err();

    assert_eq!(
        error,
        "the setting `public-url` is set, but no identity provider is: \
         set `google-client-id`, `github-client-id` or both"
    );
}

#[test_log::test]
fn a_client_id_without_its_secret_is_an_error_naming_both() {
    let google = resolve(&[], &[PUBLIC_URL, GOOGLE_ID], None).unwrap_err();
    let github = resolve(&[], &google_ui_and(&[GITHUB_ID]), None).unwrap_err();

    assert_eq!(
        google,
        "the setting `google-client-id` is set, but `LINEWRIGHT_GOOGLE_CLIENT_SECRET` is not: \
         set it to the client secret Google gave"
    );
    assert_eq!(
        github,
        "the setting `github-client-id` is set, but `LINEWRIGHT_GITHUB_CLIENT_SECRET` is not: \
         set it to the client secret GitHub gave"
    );
}

#[test_log::test]
fn an_empty_client_secret_is_no_client_secret() {
    let env = [
        PUBLIC_URL,
        GOOGLE_ID,
        ("LINEWRIGHT_GOOGLE_CLIENT_SECRET", ""),
    ];

    let error = resolve(&[], &env, None).unwrap_err();

    assert!(
        error.contains("`LINEWRIGHT_GOOGLE_CLIENT_SECRET` is not"),
        "{error}"
    );
}

#[test_log::test]
fn a_ui_setting_is_blamed_on_the_command_line_only_when_a_flag_is_at_fault() {
    assert!(blames_the_command_line(
        &["--manager", "github:octocat"],
        &GOOGLE_UI,
        None
    ));
    assert!(!blames_the_command_line(
        &[],
        &google_ui_and(&[("LINEWRIGHT_MANAGER", "github:octocat")]),
        None
    ));
    assert!(blames_the_command_line(
        &["--ui-address", ""],
        &GOOGLE_UI,
        None
    ));
    assert!(blames_the_command_line(
        &["--google-client-id", "google-id"],
        &[],
        None
    ));
    assert!(!blames_the_command_line(
        &[],
        &[PUBLIC_URL, GOOGLE_ID],
        None
    ));
}

#[test_log::test]
fn the_ui_address_is_a_flag_the_environment_or_the_file() {
    let address = |args: &[&str], env: &[(&str, &str)], file| {
        resolve(args, &[&GOOGLE_UI[..], env].concat(), file)
            .unwrap()
            .ui
            .unwrap()
            .address
            .to_string()
    };
    let file = Some("ui-address: \"0.0.0.0:9000\"\n");
    let env = [("LINEWRIGHT_UI_ADDRESS", "localhost:9001")];

    assert_eq!(address(&[], &[], file), "0.0.0.0:9000");
    assert_eq!(address(&[], &env, file), "localhost:9001");
    assert_eq!(
        address(&["--ui-address", "[::1]:9002"], &env, file),
        "[::1]:9002"
    );
}

#[test_log::test]
fn a_ui_address_that_is_not_a_host_and_port_is_an_error_naming_the_setting() {
    for bad in [
        "8081",
        "localhost",
        ":8081",
        "localhost:http",
        "localhost:99999",
    ] {
        let error = resolve(&["--ui-address", bad], &GOOGLE_UI, None).unwrap_err();

        assert!(error.contains("ui-address"), "{bad}: {error}");
    }
}

#[test_log::test]
fn a_webhook_address_with_webhooks_off_is_an_error_naming_it() {
    let webhook_address = resolve(&["--webhook-address", "8080"], &[], None).unwrap_err();

    assert!(webhook_address.contains("\"8080\""), "{webhook_address}");
}

#[test_log::test]
fn help_lists_the_ui_address_with_its_default() {
    let (help, line) = help_for("--ui-address");
    assert!(line.contains("127.0.0.1:8081"), "{help}");
}

#[test_log::test]
fn maintenance_is_a_flag_a_variable_or_a_key_and_unset_runs_nothing() {
    let maintenance = |args: &[&str], env: &[(&str, &str)], file| {
        session(&resolve(args, env, file).unwrap()).maintenance
    };
    let file = Some("maintenance: make deps\n");
    let command = |text: &str| Maintenance::from(text.to_string());

    assert_eq!(
        maintenance(&[], &[], None),
        Sourced::new(Maintenance::Empty, Layer::Linewright)
    );
    assert_eq!(
        maintenance(&[], &[], file),
        Sourced::new(command("make deps"), Layer::Operator)
    );
    assert_eq!(
        maintenance(&[], &[("LINEWRIGHT_MAINTENANCE", "npm ci")], file).value,
        command("npm ci")
    );
    assert_eq!(
        maintenance(
            &["--maintenance", "cargo fetch"],
            &[("LINEWRIGHT_MAINTENANCE", "npm ci")],
            file
        )
        .value,
        command("cargo fetch")
    );
    assert_eq!(
        maintenance(&["--maintenance", ""], &[], file).value,
        Maintenance::Empty
    );
    assert_eq!(
        session(&resolve(&[], &[], file).unwrap()).sources()[&Setting::Maintenance],
        Layer::Operator
    );
}

#[test_log::test]
fn the_repositorys_maintenance_ranks_below_the_operators_flag_and_variable_and_above_the_operators_file()
 {
    let repo = "maintenance: npm ci\n";
    let maintenance = |args: &[&str], env: &[(&str, &str)]| {
        let config = resolve(args, env, Some("maintenance: make deps\n")).unwrap();
        repo_session(&config, repo).maintenance
    };

    assert_eq!(
        maintenance(&[], &[]),
        Sourced::new(Maintenance::from("npm ci".to_string()), Layer::Repository)
    );
    assert_eq!(
        maintenance(&[], &[("LINEWRIGHT_MAINTENANCE", "cargo fetch")]),
        Sourced::new(
            Maintenance::from("cargo fetch".to_string()),
            Layer::Operator
        )
    );
    assert_eq!(
        maintenance(&["--maintenance", ""], &[]),
        Sourced::new(Maintenance::Empty, Layer::Operator)
    );
}

#[test_log::test]
fn setup_as_a_flag_or_variable_is_an_error_naming_setup_command_and_maintenance() {
    let flag = resolve_blaming(&["--setup", "npm ci"], &[], None).unwrap_err();
    let variable = resolve(&[], &[("LINEWRIGHT_SETUP", "npm ci")], None).unwrap_err();

    assert!(matches!(flag, ResolveError::CommandLine(_)), "{flag}");
    for (error, named) in [
        (
            flag.to_string(),
            ["`--setup`", "`--setup-command`", "`--maintenance`"],
        ),
        (
            variable,
            [
                "`LINEWRIGHT_SETUP`",
                "`LINEWRIGHT_SETUP_COMMAND`",
                "`LINEWRIGHT_MAINTENANCE`",
            ],
        ),
    ] {
        for name in named {
            assert!(error.contains(name), "{error}");
        }
    }
}

#[test_log::test]
fn setup_as_a_plain_value_is_an_error_saying_it_is_a_mapping_holding_command() {
    let operators_file = resolve(&[], &[], Some("setup: npm ci\n")).unwrap_err();
    let repositorys = RepoSettings::parse("setup: npm ci\n")
        .unwrap_err()
        .join("; ");

    for error in [operators_file, repositorys] {
        assert!(
            error.contains("`setup` is a mapping accepting `command`"),
            "{error}"
        );
        assert!(error.contains("`maintenance`"), "{error}");
    }
}

fn setup_of(config: &Config, repo: &str) -> Option<SetupSettings> {
    config.work.setup(&RepoSettings::parse(repo).unwrap())
}

fn setup(command: &str, max_age: Duration, timeout: Duration) -> SetupSettings {
    SetupSettings {
        command: SetupCommand::new(command.to_string()).unwrap(),
        max_age,
        timeout,
    }
}

#[test_log::test]
fn the_setup_mapping_is_nested_in_the_file_and_flags_and_variables_named_with_a_dash() {
    let file = Some("setup:\n  command: make deps\n  max-age: 12h\n");
    let setup_with = |args: &[&str], env: &[(&str, &str)], given| {
        setup_of(&resolve(args, env, given).unwrap(), "")
    };

    assert_eq!(setup_with(&[], &[], None), None);
    assert_eq!(
        setup_with(&[], &[], file),
        Some(setup(
            "make deps",
            Duration::from_hours(12),
            Duration::from_mins(60)
        ))
    );
    assert_eq!(
        setup_with(
            &["--setup-command", "npm ci", "--setup-max-age", "2h"],
            &[("LINEWRIGHT_SETUP_TIMEOUT", "10m")],
            file
        ),
        Some(setup(
            "npm ci",
            Duration::from_hours(2),
            Duration::from_mins(10)
        ))
    );
    assert_eq!(
        setup_with(&[], &[("LINEWRIGHT_SETUP_COMMAND", "cargo fetch")], None),
        Some(setup(
            "cargo fetch",
            Duration::from_hours(24),
            Duration::from_mins(60)
        ))
    );
}

#[test_log::test]
fn the_repositorys_setup_mapping_ranks_below_the_operators_flags_and_variables_and_above_the_operators_file()
 {
    let file = Some("setup:\n  command: make deps\n  timeout: 5m\n");
    let repo = "setup:\n  command: npm ci\n  max-age: 1h\n";

    assert_eq!(
        setup_of(&resolve(&[], &[], file).unwrap(), repo),
        Some(setup(
            "npm ci",
            Duration::from_hours(1),
            Duration::from_mins(5)
        ))
    );
    assert_eq!(
        setup_of(
            &resolve(&[], &[("LINEWRIGHT_SETUP_COMMAND", "cargo fetch")], file).unwrap(),
            repo
        ),
        Some(setup(
            "cargo fetch",
            Duration::from_hours(1),
            Duration::from_mins(5)
        ))
    );
    assert_eq!(
        setup_of(
            &resolve(&[], &[], file).unwrap(),
            "setup:\n  command: \"\"\n"
        ),
        None
    );
}

#[test_log::test]
fn an_unknown_key_in_the_setup_mapping_is_refused_with_the_keys_it_holds() {
    let operators = resolve(&[], &[], Some("setup:\n  script: make\n")).unwrap_err();
    let repositorys = RepoSettings::parse("setup:\n  script: make\n")
        .unwrap_err()
        .join("; ");

    for error in [operators, repositorys] {
        assert!(error.contains("`script`"), "{error}");
        assert!(
            error.contains("`command`, `max-age` and `timeout`"),
            "{error}"
        );
    }
}

#[test_log::test]
fn a_setup_duration_that_does_not_parse_is_an_error_naming_it() {
    let operators = resolve(&[], &[], Some("setup:\n  max-age: soon\n")).unwrap_err();
    let repositorys = RepoSettings::parse("setup:\n  timeout: later\n")
        .unwrap_err()
        .join("; ");

    assert!(operators.contains("`setup.max-age`"), "{operators}");
    assert!(repositorys.contains("`setup.timeout`"), "{repositorys}");
}

/// The settings of a pipeline's worker whose mapping is `mapping`, such as
/// `"{model: claude/haiku}"`.
fn worker(mapping: &str) -> WorkerSettings {
    let pipeline = format!(
        "workers:\n  w: {mapping}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: \
         r.json\n    next: {{}}\n"
    );
    check_pipeline(Some(&pipeline))
        .unwrap()
        .workers()
        .iter()
        .next()
        .unwrap()
        .1
        .clone()
}

/// The operator's `session-env` and `session-pass-env` of `config`.
fn operator_env(config: &Config) -> OperatorEnv {
    config.operator_env.clone()
}

/// `name` and `value` as [`given`] gives them.
fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// What a scorer's session runs with under `config`, beside a repository
/// that sets nothing.
fn scorer_session(config: &Config) -> Resolved {
    sessions(config).for_scorer(
        &config.scorer,
        &RepoSettings::default(),
        &operator_env(config),
    )
}

/// The names of the variables of `environment` that `env` gives a
/// session, with their values.
fn given(env: &SessionEnv, environment: &[(&str, &str)]) -> Vec<(String, String)> {
    let split = env.split(
        environment
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into())),
        &[],
        &VARIABLES,
    );
    split
        .given
        .iter()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

#[test_log::test]
fn a_session_is_given_its_harnesss_own_variables_and_a_build_none_of_any_harnesss() {
    let environment = [
        ("PATH", "/bin"),
        ("CLAUDE_SCRIPTED_MODE", "fast"),
        ("ANTHROPIC_API_KEY", "sk-1"),
        ("CLAUDE_CONFIG_DIR", "/claude"),
    ];
    let linewrights = || {
        environment
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
    };

    let session = given(&SessionEnv::default(), &environment);
    let build = OperatorEnv::default().split(linewrights(), &[]);

    assert_eq!(
        session,
        [
            ("PATH".to_string(), "/bin".to_string()),
            ("CLAUDE_SCRIPTED_MODE".to_string(), "fast".to_string()),
        ]
    );
    let built: Vec<String> = build
        .given
        .iter()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    assert_eq!(built, ["PATH"]);
    assert_eq!(
        build.withheld,
        [
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_SCRIPTED_MODE"
        ]
    );
}

#[test_log::test]
fn a_worker_without_values_of_its_own_takes_what_the_layers_give() {
    let config = resolve(
        &["--effort", "high"],
        &[],
        Some("model: claude/sonnet\nsession-timeout: 5m\nmaintenance: make\n"),
    )
    .unwrap();
    let repo = RepoSettings::parse("session-timeout: 30m\n").unwrap();

    let resolved = sessions(&config)
        .for_worker(&worker("{}"), &repo, &operator_env(&config), None)
        .unwrap();

    assert_eq!(
        resolved.model,
        Sourced::new(model("claude/sonnet"), Layer::Operator)
    );
    assert_eq!(resolved.effort, Sourced::new(Effort::High, Layer::Operator));
    assert_eq!(
        resolved.session_timeout,
        Sourced::new(Duration::from_mins(30), Layer::Repository)
    );
    assert_eq!(
        resolved.sources(),
        BTreeMap::from([
            (Setting::MODEL, Layer::Operator),
            (Setting::EFFORT, Layer::Operator),
            (Setting::SESSION_TIMEOUT, Layer::Repository),
            (Setting::Maintenance, Layer::Operator),
            (Setting::SESSION_ENV, Layer::Linewright),
            (Setting::SESSION_PASS_ENV, Layer::Linewright),
        ])
    );
}

#[test_log::test]
fn a_workers_own_values_take_the_place_of_the_layers_and_a_configurations_of_both() {
    let config = resolve(
        &["--effort", "high", "--model", "claude/sonnet"],
        &[],
        Some("session-timeout: 5m\n"),
    )
    .unwrap();
    let repo = RepoSettings::parse("model: claude/opus\neffort: low\n").unwrap();
    let own = worker("{model: claude/haiku, effort: max, session-timeout: 1h}");
    let configuration = Partial {
        effort: Some(Effort::Xhigh),
        ..Partial::default()
    };

    let by_worker = sessions(&config)
        .for_worker(&own, &repo, &operator_env(&config), None)
        .unwrap();
    let by_configuration = sessions(&config)
        .for_worker(&own, &repo, &operator_env(&config), Some(&configuration))
        .unwrap();

    assert_eq!(
        by_worker.model,
        Sourced::new(model("claude/haiku"), Layer::Worker)
    );
    assert_eq!(by_worker.effort, Sourced::new(Effort::Max, Layer::Worker));
    assert_eq!(
        by_worker.session_timeout,
        Sourced::new(Duration::from_hours(1), Layer::Worker)
    );
    assert_eq!(
        by_configuration.effort,
        Sourced::new(Effort::Xhigh, Layer::Configuration)
    );
    assert_eq!(by_configuration.model, by_worker.model);
    assert_eq!(
        by_configuration.sources()[&Setting::EFFORT],
        Layer::Configuration
    );
    assert_eq!(by_configuration.sources()[&Setting::MODEL], Layer::Worker);
}

#[test_log::test]
fn the_repositorys_variables_are_a_setting_apart_from_the_operators() {
    let config = resolve(
        &[],
        &[],
        Some("session-pass-env: [CARGO_*, NPM_TOKEN]\nsession-env:\n  RUST_LOG: info\n"),
    )
    .unwrap();
    let repo =
        RepoSettings::parse("session-pass-env: [CARGO_HOME]\nsession-env:\n  MODE: ci\n").unwrap();
    let environment = [
        ("CARGO_HOME", "/cargo"),
        ("CARGO_TARGET_DIR", "/target"),
        ("NPM_TOKEN", "secret"),
    ];

    let from_repo = sessions(&config)
        .for_worker(&worker("{}"), &repo, &operator_env(&config), None)
        .unwrap();
    let from_worker = sessions(&config)
        .for_worker(
            &worker("{session-env: {MODE: dev}}"),
            &repo,
            &operator_env(&config),
            None,
        )
        .unwrap();
    let from_none = sessions(&config)
        .for_worker(
            &worker("{}"),
            &RepoSettings::default(),
            &operator_env(&config),
            None,
        )
        .unwrap();

    assert_eq!(
        given(&from_repo.session_env, &environment),
        [
            pair("CARGO_HOME", "/cargo"),
            pair("MODE", "ci"),
            pair("RUST_LOG", "info")
        ]
    );
    assert_eq!(
        from_repo.sources()[&Setting::SESSION_ENV],
        Layer::Repository
    );
    assert_eq!(
        from_repo.sources()[&Setting::SESSION_PASS_ENV],
        Layer::Repository
    );
    assert_eq!(
        given(&from_worker.session_env, &environment),
        [
            pair("CARGO_HOME", "/cargo"),
            pair("MODE", "dev"),
            pair("RUST_LOG", "info")
        ]
    );
    assert_eq!(from_worker.sources()[&Setting::SESSION_ENV], Layer::Worker);
    assert_eq!(
        given(&from_none.session_env, &environment),
        [pair("RUST_LOG", "info")]
    );
    assert_eq!(from_none.sources()[&Setting::SESSION_ENV], Layer::Operator);
    assert_eq!(
        from_none.sources()[&Setting::SESSION_PASS_ENV],
        Layer::Linewright
    );
}

#[test_log::test]
fn a_repositorys_variable_that_the_operators_sets_or_does_not_cover_is_a_wrong_value() {
    let config = resolve(
        &[],
        &[],
        Some("session-pass-env: [CARGO_*]\nsession-env:\n  RUST_LOG: info\n"),
    )
    .unwrap();

    for (repo, mapping, problem) in [
        (
            "session-env:\n  RUST_LOG: debug\n",
            "{}",
            "the setting `session-env` sets `RUST_LOG`, which the operator's `session-env` sets",
        ),
        (
            "",
            "{session-pass-env: [NPM_TOKEN]}",
            "the setting `session-pass-env` lists `NPM_TOKEN`, which the operator's \
             `session-pass-env` does not cover",
        ),
    ] {
        let repo = RepoSettings::parse(repo).unwrap();

        let resolved =
            sessions(&config).for_worker(&worker(mapping), &repo, &operator_env(&config), None);

        assert_eq!(resolved.unwrap_err().to_string(), problem);
    }
}

#[test_log::test]
fn a_scorer_that_is_no_mapping_of_session_settings_is_a_wrong_value() {
    for (file, problem) in [
        (
            "scorer: haiku\n",
            "`scorer` is \"haiku\", not a mapping of session settings",
        ),
        (
            "scorer:\n  colour: blue\n",
            "`scorer` has an unknown setting `colour`: it accepts `model`, `effort`, \
             `session-timeout`, `session-env`, `session-pass-env`",
        ),
        (
            "scorer:\n  effort: huge\n",
            "the setting `effort` is \"huge\": it is `low`, `medium`, `high`, `xhigh` or `max`",
        ),
    ] {
        let error = resolve(&[], &[], Some(file)).unwrap_err();

        assert!(error.ends_with(problem), "{file}: {error}");
        assert!(error.contains("linewright.yaml"), "{file}: {error}");
    }
}

#[test_log::test]
fn a_scorers_session_takes_its_mapping_then_the_whole_pipelines_settings() {
    let config = resolve(
        &["--effort", "high"],
        &[],
        Some(
            "model: claude/sonnet\nsession-pass-env: [CARGO_*]\nscorer:\n  model: claude/haiku\n  \
             session-pass-env: [NPM_TOKEN]\n  session-env:\n    MODE: score\n",
        ),
    )
    .unwrap();
    let repo = RepoSettings::parse(
        "session-timeout: 30m\nsession-pass-env: [CARGO_HOME]\nsession-env:\n  MODE: ci\n",
    )
    .unwrap();

    let resolved = sessions(&config).for_scorer(&config.scorer, &repo, &operator_env(&config));

    assert_eq!(
        resolved.model,
        Sourced::new(model("claude/haiku"), Layer::Operator)
    );
    assert_eq!(resolved.effort, Sourced::new(Effort::High, Layer::Operator));
    assert_eq!(
        resolved.session_timeout,
        Sourced::new(Duration::from_mins(30), Layer::Repository)
    );
    assert_eq!(
        given(
            &resolved.session_env,
            &[
                ("CARGO_HOME", "/cargo"),
                ("CARGO_TARGET_DIR", "/target"),
                ("NPM_TOKEN", "t"),
                ("OTHER", "o")
            ]
        ),
        [pair("NPM_TOKEN", "t"), pair("MODE", "score")]
    );
    assert_eq!(resolved.sources()[&Setting::SESSION_ENV], Layer::Operator);
    assert_eq!(
        resolved.sources()[&Setting::SESSION_PASS_ENV],
        Layer::Operator
    );
}

#[test_log::test]
fn a_scorers_session_without_its_own_pass_env_is_given_only_the_tables_variables() {
    let config = resolve(
        &[],
        &[],
        Some("session-pass-env: [A, B]\nscorer:\n  model: claude/haiku\n"),
    )
    .unwrap();

    let resolved = scorer_session(&config);

    assert_eq!(
        given(
            &resolved.session_env,
            &[("A", "a"), ("B", "b"), ("PATH", "/bin")]
        ),
        [pair("PATH", "/bin")]
    );
    assert_eq!(
        resolved.sources()[&Setting::SESSION_PASS_ENV],
        Layer::Linewright
    );
}

#[test_log::test]
fn a_scorers_session_has_the_mappings_value_over_the_operators() {
    let config = resolve(
        &[],
        &[],
        Some(
            "session-env:\n  X: operator\n  Y: operator\nscorer:\n  session-env:\n    X: scorer\n",
        ),
    )
    .unwrap();

    let resolved = scorer_session(&config);

    assert_eq!(
        given(&resolved.session_env, &[]),
        [pair("X", "scorer"), pair("Y", "operator")]
    );
    assert_eq!(resolved.sources()[&Setting::SESSION_ENV], Layer::Operator);
}

#[test_log::test(tokio::test)]
async fn an_upgrade_by_serve_gives_a_run_kept_without_the_operators_settings_those_of_its_config() {
    let work_dir = tempfile::tempdir().unwrap();
    linewright_db::database::seed_before_operator_env_column(work_dir.path())
        .await
        .unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let file = config_dir.path().join("linewright.yaml");
    std::fs::write(
        &file,
        "session-pass-env: [CARGO_*]\nsession-env: {MODE: configured}\n",
    )
    .unwrap();
    let mut cli = Cli::try_parse_from(["lw", "serve"]).unwrap();
    cli.settings.config = Some(file);
    let config = Config::resolve(
        &cli.settings.into(),
        config_dir.path(),
        &|_| None,
        false,
        &programs(),
    )
    .unwrap();
    let upgrade =
        linewright_db::database::UpgradeSettings::new(config.operator_env.clone(), || {
            Box::new(linewright_core::transcript::Records)
        })
        .with_remover(linewright_shell::tree::remove);

    let runs = linewright_db::runs::Runs::new(
        linewright_db::database::Database::upgrade(work_dir.path(), &upgrade)
            .await
            .unwrap(),
    );

    let goes_on = runs
        .as_it_goes_on(linewright_core::runs::RunId::new(4).unwrap())
        .await
        .unwrap()
        .unwrap();
    let expected = OperatorEnv::new(
        PassEnv::new(["CARGO_*".to_owned()]).unwrap(),
        SetEnv::new([("MODE".to_owned(), "configured".to_owned())], &programs()).unwrap(),
    );
    assert_eq!(goes_on.operator_env, expected);
}
