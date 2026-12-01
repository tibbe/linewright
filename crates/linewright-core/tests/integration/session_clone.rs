//! The clones Linewright leaves behind.

use linewright_core::testing::*;

/// The clones left in `world`'s work directory once every removal pending
/// has ended.
async fn clones_left(world: &World) -> Vec<std::ffi::OsString> {
    world.factory.winding_up().wait().await;
    let clones = world.dir.path().join("work").join("clones");
    match std::fs::read_dir(clones) {
        Ok(entries) => entries
            .map(|entry| {
                entry
                    .unwrap_or_else(|e| panic!("reading the clones: {e}"))
                    .file_name()
            })
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => panic!("reading the clones: {e}"),
    }
}

#[test_log::test(tokio::test)]
async fn a_factory_starting_removes_a_clone_left_behind() {
    let mut world = World::new().await;
    world.factory.winding_up().wait().await;
    let left = world
        .dir
        .path()
        .join("work")
        .join("clones")
        .join("issue-12-AbC123");
    std::fs::create_dir_all(left.join("repo")).unwrap();
    std::fs::File::create(left.with_extension("lock")).unwrap();

    world.restart(|_| {}).await;

    assert_eq!(clones_left(&world).await, Vec::<std::ffi::OsString>::new());
}
