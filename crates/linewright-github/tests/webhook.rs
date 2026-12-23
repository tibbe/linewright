//! Tests decoding recorded GitHub webhook payloads with `GitHubWebhooks`.

use hmac::{Hmac, KeyInit, Mac};
use linewright_core::domain::{Item, Number};
use linewright_core::webhook::{Ci, Delivered, Delivery, Headers, Receiver, Refusal, Secret};
use linewright_github::webhook::GitHubWebhooks;
use sha2::Sha256;

const SECRET: &str = "top-secret";

fn sign(body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

fn secret() -> Secret {
    Secret::new(SECRET.to_string()).unwrap()
}

#[test_log::test]
fn decodes_recorded_check_suite_completed_payload() {
    let body = include_bytes!("fixtures/webhooks/check-suite-completed.json");
    let sig = sign(body);
    let delivery = GitHubWebhooks
        .receive(
            &secret(),
            Headers {
                event: Some("check_suite"),
                content_type: Some("application/json"),
                signature: Some(&sig),
            },
            body,
        )
        .unwrap();
    assert!(matches!(
        delivery,
        Delivery::Accepted(delivered) if matches!(*delivered, Delivered::Ci(Ci::Suite(_)))
    ));
}

#[test_log::test]
fn decodes_recorded_status_payload() {
    let body = include_bytes!("fixtures/webhooks/status.json");
    let sig = sign(body);
    let delivery = GitHubWebhooks
        .receive(
            &secret(),
            Headers {
                event: Some("status"),
                content_type: Some("application/json"),
                signature: Some(&sig),
            },
            body,
        )
        .unwrap();
    assert!(matches!(
        delivery,
        Delivery::Accepted(delivered) if matches!(*delivered, Delivered::Ci(Ci::Status(_)))
    ));
}

#[test_log::test]
fn decodes_recorded_workflow_run_completed_payload() {
    let body = include_bytes!("fixtures/webhooks/workflow-run-completed.json");
    let sig = sign(body);
    let delivery = GitHubWebhooks
        .receive(
            &secret(),
            Headers {
                event: Some("workflow_run"),
                content_type: Some("application/json"),
                signature: Some(&sig),
            },
            body,
        )
        .unwrap();
    assert!(matches!(
        delivery,
        Delivery::Accepted(delivered) if matches!(*delivered, Delivered::Ci(Ci::Attempt(_)))
    ));
}

#[test_log::test]
fn decodes_recorded_push_new_branch_and_ignores_deleted_tag() {
    let push_body = include_bytes!("fixtures/webhooks/push-new-branch.json");
    let push_sig = sign(push_body);
    let pushed = GitHubWebhooks
        .receive(
            &secret(),
            Headers {
                event: Some("push"),
                content_type: Some("application/json"),
                signature: Some(&push_sig),
            },
            push_body,
        )
        .unwrap();
    assert!(matches!(
        pushed,
        Delivery::Accepted(delivered) if matches!(*delivered, Delivered::Push(_))
    ));

    let tag_body = include_bytes!("fixtures/webhooks/push-tag-deleted.json");
    let tag_sig = sign(tag_body);
    let ignored = GitHubWebhooks
        .receive(
            &secret(),
            Headers {
                event: Some("push"),
                content_type: Some("application/json"),
                signature: Some(&tag_sig),
            },
            tag_body,
        )
        .unwrap();
    assert!(matches!(ignored, Delivery::Ignored));
}

#[test_log::test]
fn rejects_missing_or_wrong_signature() {
    let body = br#"{"issue":{"number":7}}"#;
    assert!(matches!(
        GitHubWebhooks.receive(
            &secret(),
            Headers {
                event: Some("issues"),
                content_type: Some("application/json"),
                signature: None,
            },
            body,
        ),
        Err(Refusal::NoSignature)
    ));
    assert!(matches!(
        GitHubWebhooks.receive(
            &secret(),
            Headers {
                event: Some("issues"),
                content_type: Some("application/json"),
                signature: Some("sha256=deadbeef"),
            },
            body,
        ),
        Err(Refusal::WrongSignature)
    ));
    let sig = sign(body);
    let ok = GitHubWebhooks
        .receive(
            &secret(),
            Headers {
                event: Some("issues"),
                content_type: Some("application/json"),
                signature: Some(&sig),
            },
            body,
        )
        .unwrap();
    assert!(matches!(
        ok,
        Delivery::Accepted(delivered) if *delivered == Delivered::Item(Item::Issue(Number(7)))
    ));
}
