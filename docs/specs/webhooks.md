# Webhooks

Polling alone leaves repository changes waiting until the next poll. With
GitHub webhooks enabled, GitHub notifies Linewright as soon as an issue or pull
request changes, and Linewright re-reads it immediately so work starts within
seconds. For a check suite, commit status or workflow run, Linewright acts on
the delivery's payload instead. Webhooks are optional; Linewright works on
polling alone when webhooks are disabled.

For example, when a maintainer comments on one of Linewright's pull requests,
a run on the comment starts within seconds instead of waiting for the next
poll.

## User Stories

1. As an operator, I want Linewright to react to repository changes within
   seconds, so that work does not wait for the next poll.
2. As an operator, I want faster reactions without extra GitHub API calls, so
   that Linewright stays within GitHub's rate limit.
3. As an operator, I want webhooks to remain optional, so that Linewright still
   runs where GitHub cannot reach it.

## Enabling webhooks

Setting the webhook secret enables webhooks.

- **Webhook creation.** A maintainer creates the webhook by hand in the
  repository's GitHub settings. Because Linewright cannot inspect the webhook
  on GitHub, a misconfigured webhook surfaces either as deliveries that never
  arrive or as deliveries that Linewright refuses. Both the webhook's Recent
  Deliveries view on GitHub and Linewright's log show refused deliveries.
- **Shared secret.** The webhook and Linewright share a secret that GitHub uses
  to sign each delivery. Because the secret is a credential, Linewright reads
  it only from the `LINEWRIGHT_WEBHOOK_SECRET` environment variable and never
  accepts deliveries without one. Linewright refuses and logs any delivery
  whose signature is missing or invalid, without explaining why in the HTTP
  response.
- **Listener.** When webhooks are enabled, `serve` listens for deliveries on
  `webhook-address`, a host and port defaulting to `0.0.0.0:8080`.
- **Fallback polling.** With webhooks enabled, Linewright still polls at
  `poll-interval`. Because GitHub does not redeliver failed deliveries, polling
  catches any missed changes.

## Deliveries

Each delivery identifies what changed. Linewright acts only on the delivery's
targets and on items Linewright itself has written to.

- **Item deliveries.** On a delivery for an issue or pull request, or for a
  comment or review on one, Linewright re-reads that item from GitHub and
  processes it as a poll would, without polling the entire repository.
  Linewright acts on the item it reads rather than on the delivery's payload.
  A late, duplicate or out-of-order item delivery therefore never changes
  anything a poll would not change.
- **CI deliveries.** A CI delivery is a delivery for a check run, a check suite,
  a commit status or a workflow run. Linewright produces the event for a CI
  delivery from the delivery's payload, without reading from GitHub
  ([Events](store.md#events)). Some CI deliveries report a change that is not an
  event, such as a completed check run. Such a delivery produces no event from
  its payload. A CI delivery produces its event for any commit.
- **Push deliveries.** On a push delivery, Linewright produces the `push`
  event for that push and reads the files that the push changed. A push to the
  default branch also targets every open pull request.
- **Pull request checks.** When a CI delivery is for the head commit of an
  open pull request, Linewright immediately reads that commit's checks from
  GitHub and produces `pull_request_checks_completed` if they have settled
  ([Events](store.md#events)).
- **Linewright's own writes.** Whenever Linewright handles a delivery, it also
  re-reads and processes every item it has written to since last reading that
  item.
- **Requests per delivery.** To handle a delivery, Linewright sends only the
  GitHub requests that this section describes, plus the requests needed to
  start a run.
- **Deliveries before the first poll.** Linewright produces no event for a
  delivery that arrives before the first poll completes.
- **Late deliveries.** A CI or push delivery produces no event when its change
  happened more than 24 hours before the delivery arrived.
- **Out-of-order deliveries.** A CI delivery produces no event when Linewright
  has already seen a later change of the same kind: a later completion of the
  same check suite, or a later commit status with the same name on the same
  commit.
- **Webhook events.** The webhook sends only the event types that polling reads:
  issues, pull requests, their comments and reviews, check runs, check suites,
  commit statuses, workflow runs and pushes. Linewright accepts and ignores any
  other webhook event.
- **Content types.** Linewright reads deliveries in either content type GitHub
  supports, `application/json` or `application/x-www-form-urlencoded`,
  according to the `Content-Type` header.
- **Refused deliveries.** Linewright refuses and logs a signed delivery that
  specifies no event, or a signed delivery for a handled event whose target
  Linewright cannot determine from the payload. The HTTP response to each such
  delivery states the reason so that it appears under Recent Deliveries on
  GitHub.
- **Duplicate deliveries.** Linewright does not refuse duplicate deliveries. A
  duplicate item delivery costs another read of its target. Signature
  verification blocks unauthenticated senders.
