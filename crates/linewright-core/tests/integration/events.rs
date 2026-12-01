use chrono::TimeDelta;
use linewright_core::domain::Item;
use linewright_core::store::filters::EventName;
use linewright_core::testing::*;
use linewright_core::webhook::Subject;

fn seen(world: &World) -> Vec<(EventName, Option<Item>)> {
    world
        .factory
        .events()
        .iter()
        .map(|event| (event.name(), event.item))
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_poll_keeps_what_changed_as_events_and_a_restart_goes_on_from_what_it_saw() {
    let mut world = World::new().await;
    let there = world
        .store
        .open_issue("alice", "There already", "", &["ready-for-agent"]);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let labeled = world
        .store
        .open_issue("alice", "Export fails", "", &["needs-triage"]);

    world.poll().await;

    assert_eq!(
        seen(&world),
        [(EventName::WorkitemLabeled, Some(Item::Issue(labeled)))]
    );

    world.clock.advance(TimeDelta::minutes(1));
    world.store.comment_as("bob", there, "Any news?").unwrap();
    world.restart(|_| {}).await;
    world.poll().await;

    assert_eq!(
        seen(&world),
        [(EventName::WorkitemCommented, Some(Item::Issue(there)))],
        "the comment made while Linewright was down, and nothing seen before it"
    );
}

#[test_log::test(tokio::test)]
async fn a_poll_reads_the_items_that_changed_and_not_the_open_items_of_the_repository() {
    let mut world = World::new().await;
    for n in 0..20 {
        world
            .store
            .open_issue("alice", &format!("Open {n}"), "", &["needs-triage"]);
    }
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    let before = world.store.items_read();
    world.clock.advance(TimeDelta::minutes(1));
    let changed = world.store.open_issue("alice", "Changed", "", &[]);

    world.poll().await;

    assert_eq!(world.store.items_read() - before, 1, "{changed} alone");
}

#[test_log::test(tokio::test)]
async fn a_delivery_has_the_item_it_names_read_at_once_and_no_other() {
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    let other = world.store.open_issue("alice", "Other", "", &[]);
    let named = world
        .store
        .open_issue("alice", "Named", "", &["needs-triage"]);
    let before = world.store.items_read();

    world
        .factory
        .refresh([Subject::Item(Item::Issue(named))].into())
        .await
        .unwrap();

    assert_eq!(
        seen(&world),
        [(EventName::WorkitemLabeled, Some(Item::Issue(named)))]
    );
    assert_eq!(world.store.items_read() - before, 1, "{named}, not {other}");
}
