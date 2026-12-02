use linewright_core::store::missing_permission;

#[test_log::test]
fn a_push_refused_for_a_missing_permission_gives_githubs_reason() {
    const TOKEN_WITHOUT_WORKFLOW: &str = "refusing to allow a Personal Access Token to create \
         or update workflow `.github/workflows/ci.yml` without `workflow` scope";
    const APP_WITHOUT_WORKFLOWS: &str = "refusing to allow a GitHub App to create or update \
         workflow `.github/workflows/ci.yml` without `workflows` permission";
    for (output, reason) in [
        (rejected(TOKEN_WITHOUT_WORKFLOW), TOKEN_WITHOUT_WORKFLOW),
        (rejected(APP_WITHOUT_WORKFLOWS), APP_WITHOUT_WORKFLOWS),
        (
            "remote: Permission to acme/widgets.git denied to linewright-bot.\n\
             fatal: unable to access 'https://github.com/acme/widgets.git/': The requested \
             URL returned error: 403"
                .to_string(),
            "Permission to acme/widgets.git denied to linewright-bot.",
        ),
    ] {
        assert_eq!(
            missing_permission(&output).as_deref(),
            Some(reason),
            "{output}"
        );
    }
}

#[test_log::test]
fn a_push_refused_for_another_reason_names_no_missing_permission() {
    for output in [
        rejected("pre-receive hook declined"),
        "To https://github.com/acme/widgets.git\n ! [rejected] HEAD -> branch (stale info)\n\
         error: failed to push some refs to 'https://github.com/acme/widgets.git'"
            .to_string(),
        "fatal: unable to access 'https://github.com/acme/widgets.git/': Could not resolve \
         host: github.com"
            .to_string(),
    ] {
        assert_eq!(missing_permission(&output), None, "{output}");
    }
}

/// git's output for a push the remote rejected for `reason`.
fn rejected(reason: &str) -> String {
    format!(
        "To https://github.com/acme/widgets.git\n ! [remote rejected] HEAD -> branch ({reason})\n\
         error: failed to push some refs to 'https://github.com/acme/widgets.git'"
    )
}
