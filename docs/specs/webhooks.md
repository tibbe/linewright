# Webhooks

Polling alone leaves repository changes waiting until the next poll. With
GitHub webhooks enabled, GitHub notifies Linewright as soon as an issue or pull
request changes, and Linewright re-reads it immediately so work starts within
seconds. Webhooks are optional; Linewright works on polling alone when webhooks
are disabled.

For example, when a maintainer comments on one of Linewright's pull requests,
rework starts within seconds instead of waiting for the next poll.

## User Stories

1. As an operator, I want Linewright to react to repository changes within
   seconds, so that work does not wait for the next poll.
2. As an operator, I want faster reactions without extra GitHub API calls, so
   that Linewright stays within GitHub's API limits.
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

- **Handling a delivery.** Linewright re-reads the affected issue or pull
  request from GitHub and processes it as a poll would, without polling the
  entire repository. A push to the default branch targets every open pull
  request. On a workflow-run delivery, Linewright reads all of the repository's
  workflow runs at once, just as a poll does ([Events](store.md#events)). On a
  check-suite or commit-status delivery, Linewright reads the check suites and
  statuses of the referenced commit, even if regular polls do not read that
  commit ([Polling](store.md#polling)). Linewright always acts on what it reads
  from GitHub rather than on the delivery's own account of the change, so a
  late, duplicate or out-of-order delivery never changes anything a poll would
  not change.
- **Linewright's own writes.** Whenever Linewright handles a delivery, it also
  re-reads and processes every item it has written to since last reading that
  item.
- **Webhook events.** The webhook sends only the event types that polling
  reads: issues, pull requests, their comments and reviews, CI, workflow runs
  and pushes. Linewright accepts and ignores any other webhook event.
- **Content types.** Linewright reads deliveries in either content type GitHub
  supports, `application/json` or `application/x-www-form-urlencoded`,
  according to the `Content-Type` header.
- **Refused deliveries.** Linewright refuses and logs a signed delivery that
  specifies no event, or a signed delivery for a handled event whose target
  Linewright cannot determine from the payload. The HTTP response to each such
  delivery states the reason so that it appears under Recent Deliveries on
  GitHub.
- **Duplicate deliveries.** Linewright does not refuse duplicate deliveries; a
  repeat simply costs another read of its target, while signature verification
  blocks unauthenticated senders.
