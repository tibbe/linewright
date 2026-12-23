//! Enforces the workspace crate dependency graph and external-crate placement
//! rules.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Every workspace crate and the workspace crates it (and its tests) may depend on.
const ALLOWED: &[(&str, &[&str])] = &[
    ("linewright-core", &[]),
    ("linewright-db", &["linewright-core"]),
    ("linewright-shell", &["linewright-core", "linewright-db"]),
    (
        "linewright-web",
        &["linewright-core", "linewright-db", "linewright-shell"],
    ),
    ("linewright-github", &["linewright-core"]),
    ("linewright-claude", &["linewright-core"]),
    ("linewright-antigravity", &["linewright-core"]),
    ("linewright-codex", &["linewright-core"]),
    (
        "linewright",
        &[
            "linewright-core",
            "linewright-db",
            "linewright-shell",
            "linewright-web",
            "linewright-github",
            "linewright-claude",
            "linewright-antigravity",
            "linewright-codex",
        ],
    ),
];

fn workspace_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn parse_deps(manifest: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(manifest).unwrap();
    let table: toml::Table = toml::from_str(&text).unwrap();
    let mut deps = BTreeSet::new();
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(sub) = table.get(section).and_then(toml::Value::as_table) {
            deps.extend(sub.keys().cloned());
        }
    }
    deps
}

#[test_log::test]
fn workspace_crates_respect_dependency_boundaries() {
    let root = workspace_root();
    let allowed: BTreeMap<&str, BTreeSet<&str>> = ALLOWED
        .iter()
        .map(|(k, vs)| (*k, vs.iter().copied().collect()))
        .collect();
    let mut found_crates = BTreeSet::new();

    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let manifest = entry.path().join("Cargo.toml");
        if !manifest.exists() {
            continue;
        }
        assert!(
            allowed.contains_key(name.as_str()),
            "unexpected workspace crate `{name}`"
        );
        found_crates.insert(name.clone());
        let deps = parse_deps(&manifest);

        for dep in &deps {
            if dep.starts_with("linewright") && dep != &name {
                assert!(
                    allowed[name.as_str()].contains(dep.as_str()),
                    "`{name}` must not depend on workspace crate `{dep}`"
                );
            }
        }

        if name != "linewright-db" {
            assert!(
                !deps.contains("sqlx"),
                "`sqlx` is allowed only in `linewright-db`, found in `{name}`"
            );
        }
        if name != "linewright" {
            assert!(
                !deps.contains("clap"),
                "`clap` is allowed only in `linewright`, found in `{name}`"
            );
        }
        if matches!(name.as_str(), "linewright-core" | "linewright-db") {
            assert!(!deps.contains("axum"), "`axum` must not appear in `{name}`");
            assert!(
                !deps.contains("hyper"),
                "`hyper` must not appear in `{name}`"
            );
            assert!(
                !deps.contains("tracing-subscriber"),
                "`tracing-subscriber` must not appear in `{name}`"
            );
        }
    }

    assert!(
        found_crates.contains("linewright-db"),
        "missing crate `linewright-db`"
    );
    assert!(
        found_crates.contains("linewright-shell"),
        "missing crate `linewright-shell`"
    );
}
