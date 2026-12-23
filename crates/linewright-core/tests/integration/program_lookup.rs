//! Looking a program up on a search path.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use linewright_core::child::{Located, NotOnPath};

/// Writes a script `name` in `dir` with the permissions `mode`.
fn program(dir: &Path, name: &str, mode: u32) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn search(dirs: &[&Path]) -> OsString {
    std::env::join_paths(dirs).unwrap()
}

fn not_on_path(name: &str) -> NotOnPath {
    NotOnPath {
        program: name.into(),
    }
}

#[test_log::test]
fn the_first_executable_file_of_the_name_on_the_search_path_is_found() {
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    program(first.path(), "tool", 0o644);
    let found = program(second.path(), "tool", 0o755);

    let located = Located::on_search_path("tool", &search(&[first.path(), second.path()])).unwrap();

    assert_eq!(located.path(), found);
}

#[test_log::test]
fn a_symlink_to_an_executable_file_is_found_as_the_symlink() {
    let (bin, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let target = program(elsewhere.path(), "real", 0o755);
    std::os::unix::fs::symlink(&target, bin.path().join("tool")).unwrap();

    let located = Located::on_search_path("tool", &search(&[bin.path()])).unwrap();

    assert_eq!(located.path(), bin.path().join("tool"));
}

#[test_log::test]
fn a_dangling_symlink_a_directory_and_a_file_without_an_execute_bit_are_not_found() {
    let bin = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(bin.path().join("missing"), bin.path().join("dangling")).unwrap();
    std::fs::create_dir(bin.path().join("directory")).unwrap();
    program(bin.path(), "unexecutable", 0o644);

    for name in ["dangling", "directory", "unexecutable", "absent"] {
        assert_eq!(
            Located::on_search_path(name, &search(&[bin.path()])),
            Err(not_on_path(name)),
            "{name}"
        );
    }
}

#[test_log::test]
fn a_program_installed_after_a_lookup_failed_is_found_by_the_next_lookup() {
    let bin = tempfile::tempdir().unwrap();
    let path = search(&[bin.path()]);
    assert_eq!(
        Located::on_search_path("tool", &path),
        Err(not_on_path("tool"))
    );

    let installed = program(bin.path(), "tool", 0o755);

    assert_eq!(
        Located::on_search_path("tool", &path).unwrap().path(),
        installed
    );
}

#[test_log::test]
fn a_name_holding_a_slash_is_taken_as_a_path_and_not_searched_for() {
    let (bin, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let found = program(bin.path(), "tool", 0o755);
    program(other.path(), "tool", 0o755);
    let name = found.to_str().unwrap();

    let located = Located::on_search_path(name, &search(&[other.path()])).unwrap();

    assert_eq!(located.path(), found);
    let missing = bin.path().join("missing");
    let missing = missing.to_str().unwrap();
    assert_eq!(
        Located::on_search_path(missing, &search(&[bin.path()])),
        Err(not_on_path(missing))
    );
}
