use super::*;

/// The log of linewright's job `doc` 156619410146, as GitHub gave it: 241
/// lines, whose only error line, the 208th, ends the step that failed.
const DOC_FAILED: &str = include_str!("../fixtures/job-log-doc-failed.txt");

/// The log of linewright's job `css` 158142881298, which passed, as GitHub
/// gave it: 161 lines, none an error line.
const CSS_PASSED: &str = include_str!("../fixtures/job-log-css-passed.txt");

#[test_log::test]
fn a_failed_jobs_excerpt_is_the_hundred_lines_that_end_at_its_last_error_line() {
    let excerpt = job_log_excerpt(DOC_FAILED);

    let lines: Vec<&str> = excerpt.lines().collect();
    assert_eq!(lines.len(), 100);
    assert_eq!(
        lines[0],
        "2026-12-21T07:50:56.2971756Z [command]/usr/bin/git config --local --unset-all extensions.worktreeConfig"
    );
    assert_eq!(lines[98], "2026-12-21T07:51:10.2471522Z failed: doc");
    assert_eq!(
        lines[99],
        "2026-12-21T07:51:10.3547789Z ##[error]Process completed with exit code 1."
    );
}

#[test_log::test]
fn a_log_without_an_error_line_has_its_last_hundred_lines_as_its_excerpt() {
    let excerpt = job_log_excerpt(CSS_PASSED);

    let lines: Vec<&str> = excerpt.lines().collect();
    assert_eq!(lines.len(), 100);
    assert_eq!(lines[0], "2026-12-22T23:44:49.7761437Z ##[endgroup]");
    assert_eq!(
        lines[99],
        "2026-12-22T23:44:52.2475041Z Cleaning up orphan processes"
    );
}

#[test_log::test]
fn a_log_shorter_than_an_excerpt_is_its_own_excerpt_without_githubs_byte_order_mark() {
    let excerpt = job_log_excerpt(
        "\u{feff}2026-12-21T07:50:52Z Starting\n2026-12-21T07:50:53Z ##[error]Failed.\n2026-12-21T07:50:54Z Cleaning up\n",
    );

    assert_eq!(
        excerpt,
        "2026-12-21T07:50:52Z Starting\n2026-12-21T07:50:53Z ##[error]Failed."
    );
}
