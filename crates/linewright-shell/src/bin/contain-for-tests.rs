//! `contain-for-tests contain …`: Linewright's wrapper, as `lw contain …`
//! runs it, for the tests of the processes `serve` starts.

fn main() -> std::process::ExitCode {
    linewright_shell::testing::contain_for_tests()
}
