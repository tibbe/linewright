# Webhooks

Because Linewright supports webhooks, Linewright reacts to a change in the
repository within seconds of the change. GitHub tells Linewright which issue or
pull request changed, and Linewright looks at that issue or pull request
straight away. Webhooks are optional, and Linewright works without webhooks.

For example, when the maintainer comments on one of Linewright's pull
requests, the rework starts within seconds.

## User Stories

1. As an operator, I want Linewright to react to a change in the repository
   within seconds, so that work does not wait for the next poll.
2. As an operator, I want faster reactions without more calls to GitHub, so
   that Linewright stays within its rate limit.
3. As an operator, I want webhooks to be optional, so that Linewright still
   runs where GitHub cannot reach it.

## Turning webhooks on

Setting the webhook secret turns webhooks on.

- **The webhook.** The maintainer creates the repository's webhook by hand,
  in the repository's settings. Linewright cannot see the webhook. So a
  misconfigured webhook shows as deliveries that never arrive, or as deliveries
  that arrive and that Linewright refuses. The webhook's Recent Deliveries on
  GitHub and Linewright's log both show these deliveries.
- **The secret.** The webhook and Linewright share a secret, and GitHub signs
  each delivery with the secret. The secret is a credential, so the secret
  comes only from environment variables, as `LINEWRIGHT_WEBHOOK_SECRET`.
  Linewright does not accept deliveries without a secret. Linewright refuses
  and logs a delivery whose signature is missing or does not match, and the
  response to that delivery does not say why.
- **Listening.** `serve` then also listens for deliveries on the
  `webhook-address` setting, a host and a port (default `0.0.0.0:8080`).
- **Polling.** With webhooks on, Linewright continues to poll at
  `poll-interval`. GitHub does not redeliver a failed delivery, so the poll is
  what catches a missed delivery.

## Deliveries

A delivery names what changed. Linewright acts on what the delivery names and
on Linewright's own writes, and on nothing else.

- **Acting on a delivery.** Linewright reads the issue or pull request again
  from GitHub. Linewright then does what a poll would do with that issue or
  pull request, without a poll of everything. A push to the default branch
  names every open pull request. On a delivery about a workflow run, Linewright
  reads the repository's workflow runs at once, as a poll does
  ([Events](store.md#events)). A delivery about a check suite or a commit
  status names a commit. Linewright reads the check suites and the statuses of
  that commit, even a commit that no poll reads
  ([How Linewright sees the store](store.md#how-linewright-sees-the-store)).
  Linewright acts on what Linewright read, never on the delivery's own account
  of the change. So a delivery that arrives late, twice or out of order changes
  nothing that a poll would not change.
- **What Linewright wrote.** When Linewright acts on a delivery, Linewright
  also reads again the items that Linewright wrote to since Linewright last
  read those items. Linewright acts on those items as on what the delivery
  names.
- **Events.** The webhook sends the events about what a poll reads, and only
  those events: issues, pull requests, their comments and reviews, CI, workflow
  runs and pushes. Linewright accepts any other event and ignores that event.
- **Content types.** Linewright reads a delivery in either content type that
  GitHub offers, `application/json` or `application/x-www-form-urlencoded`,
  as the delivery's `Content-Type` header says.
- **Refused deliveries.** Linewright refuses and logs a signed delivery that
  names no event. Linewright also refuses and logs a signed delivery of an
  event that Linewright acts on, when Linewright cannot tell from the delivery
  what the delivery names. The response to each such delivery says why, so the
  webhook's Recent Deliveries on GitHub shows the reason.
- **Repeats.** Linewright does not refuse a delivery that Linewright saw
  before. A repeat costs a read of what the repeat names, and the signature is
  what keeps others out.
