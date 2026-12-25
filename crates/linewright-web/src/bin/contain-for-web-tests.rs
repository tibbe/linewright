//! `contain-for-web-tests contain …`: Linewright's wrapper, as `lw contain …`
//! runs it, for the tests of the web UI over a world.

fn main() -> std::process::ExitCode {
    linewright_shell::testing::contain_for_tests()
}
