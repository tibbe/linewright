//! The excerpt of a job's log that tells why the job failed.

/// How many lines an excerpt has, where the log has as many.
const EXCERPT_LINES: usize = 100;

/// The 100 lines of the job's log `log` that end at its last error line, or
/// its last 100 lines where it has no error line: fewer where the log has
/// fewer. An error line is one that GitHub Actions marks with `##[error]`.
pub fn job_log_excerpt(log: &str) -> String {
    let log = log.strip_prefix('\u{feff}').unwrap_or(log);
    let lines: Vec<&str> = log.lines().collect();
    let end = lines
        .iter()
        .rposition(|line| line.contains("##[error]"))
        .map_or(lines.len(), |last| last + 1);
    lines[end.saturating_sub(EXCERPT_LINES)..end].join("\n")
}

#[cfg(test)]
mod tests;
