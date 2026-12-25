//! `in-own-session-for-lw-tests PID_FILE COMMAND [ARG…]`: runs `COMMAND` in a session of its
//! own, as [`linewright_shell::testing::in_own_session`] says.

fn main() -> std::process::ExitCode {
    linewright_shell::testing::in_own_session()
}
