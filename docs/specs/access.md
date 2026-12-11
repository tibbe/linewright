# Access

Linewright exposes a team's work both in the browser and to their agents, and a
team needs control over who can reach it and what each person can change. Access
governs authentication and permissions across the web UI and the MCP server. A
person has the same permissions in both places, so an authorized agent can
perform any action on their behalf that they can perform in the browser.

For example, a maintainer asks their agent why #42 has not moved. The agent
connects to Linewright over MCP, and the maintainer signs in once to authorize
it. Acting as the maintainer, the agent reads #42 just as it appears in the
browser and answers that #42 is waiting for its checks to pass.

## User Stories

1. As a maintainer, I want to sign in with Google or GitHub, so that I do not
   need a separate Linewright password.
2. As a maintainer, I want to connect my agent to Linewright over MCP signed in
   as me, so that it can do everything I can do in the UI.
3. As a maintainer, I want to see the agents I have authorized and end any of
   those authorizations, so that an agent I no longer use loses access.
4. As an operator, I want members of my email domain or GitHub organization to
   sign up on their own, so that I do not have to add them one by one.
5. As a manager, I want to change people's roles and disable people, so that
   each person can do only what their role allows.
6. As an operator, I want to designate a manager in the `manager` setting, so
   that I can sign in to a fresh Linewright instance.
7. As an operator, I want to designate a different manager in the `manager`
   setting, so that I can regain access when no existing manager can sign in.
8. As an operator, I want the server log to record who performed each action, so
   that I can audit changes.

## Roles

Each person has one role, which grants an access level. Each access level
includes every access level listed above it in this table.

| Role        | Access level | Permissions                                                           |
| ----------- | ------------ | --------------------------------------------------------------------- |
| viewer      | read         | View everything in the UI, and end one's own authorizations           |
| contributor | act          | Act on work, such as capturing a run or launching a benchmark run     |
| manager     | manage       | Change people's roles, and disable or enable people                   |

- **Per-request check.** Linewright checks every request against the person's
  current role at the time of the request.

## Actions

Every operation available in the UI is an action with a required access level.
Both the UI and the MCP server expose every action at the same access level,
except signing in, signing out and authorizing a client, which exist only in the
UI.

| Action                              | Access level | In the UI                                                                | Over MCP               |
| ----------------------------------- | ------------ | ------------------------------------------------------------------------ | ---------------------- |
| see the board                       | read         | [Board](board.md#board-1)                                                | `get_board`            |
| see the dashboard                   | read         | [Dashboard](dashboard.md#dashboard-1)                                    | `get_dashboard`        |
| see an item                         | read         | [Item](board.md#item)                                                    | `get_item`             |
| see the runs                        | read         | [Runs](runs.md#runs-1)                                                   | `list_runs`            |
| see a run                           | read         | [Run](runs.md#run)                                                       | `get_run`              |
| see the benchmarks                  | read         | [Benchmarks](benchmarks.md#benchmarks-2)                                 | `list_benchmarks`      |
| see a benchmark                     | read         | [Benchmark](benchmarks.md#benchmark)                                     | `get_benchmark`        |
| see a task                          | read         | [Task](benchmarks.md#task)                                               | `get_task`             |
| see a benchmark run                 | read         | [Benchmark run](benchmarks.md#benchmark-run)                             | `get_benchmark_run`    |
| see a trial's transcripts           | read         | [Trial](benchmarks.md#trial)                                             | `get_trial`            |
| see Linewright itself               | read         | [Server](operation.md#server)                                            | `get_server`           |
| see the people                      | read         | [People](#people-1)                                                      | `list_people`          |
| see one's own authorizations        | read         | [Authorizations](#authorizations)                                        | `list_authorizations`  |
| end one of one's own authorizations | read         | [End authorization](#end-authorization)                                  | `end_authorization`    |
| capture a run as a task             | act          | [Add task](runs.md#add-task) on [Run](runs.md#run), and [New task](benchmarks.md#new-task) | `add_task`             |
| resume a failed run                 | act          | "Resume" on [Run](runs.md#run)                                           | `resume_run`           |
| discard a failed run                | act          | [Discard run](runs.md#discard-run)                                       | `discard_run`          |
| make a benchmark                    | act          | [New benchmark](benchmarks.md#new-benchmark)                             | `create_benchmark`     |
| change a benchmark                  | act          | [Edit benchmark](benchmarks.md#edit-benchmark)                           | `edit_benchmark`       |
| change a task                       | act          | [Edit task](benchmarks.md#edit-task)                                     | `edit_task`            |
| remove a task                       | act          | [Remove task](benchmarks.md#remove-task)                                 | `remove_task`          |
| launch a benchmark run              | act          | [New benchmark run](benchmarks.md#new-benchmark-run)                     | `run_benchmark`        |
| change a configuration              | act          | [Edit configuration](benchmarks.md#edit-configuration)                   | `edit_configuration`   |
| cancel a benchmark run              | act          | [Cancel benchmark run](benchmarks.md#cancel-benchmark-run)               | `cancel_benchmark_run` |
| change a person's role              | manage       | [Edit person](#edit-person)                                              | `edit_person`          |
| disable a person                    | manage       | [Disable person](#disable-person)                                        | `disable_person`       |
| enable a person                     | manage       | "Enable" on [People](#people-1)                                          | `enable_person`        |

- **Tool titles.** Each MCP tool's title is its action name from the first
  column above with the first letter capitalized, such as "Resume a failed run".
- **Hidden buttons.** A screen renders an action's button only when the reader's
  role allows that action.
- **Concurrent edits.** When two people change the same record concurrently,
  Linewright keeps whichever change it saves last.
- **Insufficient access.** Linewright refuses an unauthorized action with "This
  needs the LEVEL access level.", where LEVEL is the required access level.
- **Audit logging.** The server log ([Server log](operation.md#server-log))
  records every state-changing action, logging the person, the action, what it
  changed, and whether it ended as done, refused or failed (with the reason).
  When a command-line invocation performs the action, the log records `operator`
  in place of the person.

## People

Linewright keeps its own record of everyone permitted to use the UI and MCP
server.

- **Identity.** A person's identity is an identity provider paired with the
  subject identifier assigned by that provider. Each person has one identity,
  and an email address alone is never an identity.
- **Display.** Linewright displays a person by their name, avatar and identity
  ([Signing in](#signing-in)), updating the name and avatar from the identity
  provider on each sign-in. For a person without a name, Linewright displays
  their identity instead; for a person without an avatar, it displays the first
  letter of their displayed name.
- **Person ID.** Linewright assigns sequential integer IDs starting at 1 in the
  order people are added.
- **State.** Each person is either enabled or disabled.
- **Creation.** Linewright adds a person only when they sign in for the first
  time ([Signing in](#signing-in)).
- **Designated manager.** While the `manager` setting specifies an identity,
  that identity has the manager role, cannot lose that role and cannot be
  disabled. At startup, Linewright ensures that any existing person whose
  identity matched `manager` at their last sign-in is an enabled manager. If
  `manager` no longer specifies that person, they retain the manager role like
  any other manager.
- **Last manager.** While only one enabled person is a manager, that person
  cannot lose the role or be disabled.
- **Disabling a person.** When a manager disables a person, Linewright
  immediately signs them out of every browser and ends all of their
  authorizations ([Authorization server](#authorization-server)).

## Signing in

People sign in through an external identity provider, and Linewright checks
every sign-in against its people records. The web UI and the MCP server share
the same sign-in flow.

| Identity provider | Protocol                        | Subject        | Displayed identity     | Sign-up rule                                                                        |
| ----------------- | ------------------------------- | -------------- | ---------------------- | ----------------------------------------------------------------------------------- |
| Google            | OpenID Connect                  | Google's `sub` | Verified email address | The verified email's domain is listed in `google-signup-domains`                    |
| GitHub            | OAuth, followed by GitHub's API | GitHub user ID | GitHub login           | The person belongs to an organization or team listed in `github-signup-orgs`        |

- **Sign-up rule.** An identity must satisfy its provider's sign-up rule on
  every sign-in.
- **Team members.** Membership in a GitHub team includes membership in all of
  its child teams.
- **Provider settings.** Each identity provider has two settings—its client ID
  and its sign-up rule—while its client secret is read as a credential
  ([Configuration](operation.md#configuration)). Linewright offers only identity
  providers that have a client ID configured.
- **Callback URLs.** Identity provider callbacks live at `/auth/google/callback`
  and `/auth/github/callback` under `public-url`.
- **GitHub token handling.** Linewright uses the OAuth token issued by GitHub
  solely to read the person's profile and memberships, then immediately revokes
  it. Sign-in requests the `read:org` scope when `github-signup-orgs` is set,
  and no scope otherwise.
- **Matching `manager`.** The `manager` setting specifies an identity as
  `google:EMAIL` or `github:LOGIN` and compares it case-insensitively.
- **Browser sign-in duration.** After sign-in, a browser remains signed in for
  30 days or until the person signs out.
- **Unauthenticated screens.** Sign in, Consent and Authorization error require
  no sign-in.
- **Redirect to Sign in.** When an unauthenticated browser requests any other
  screen, Linewright redirects it to Sign in and returns it to the requested
  screen after sign-in completes.
- **Ended sign-in on an open screen.** A browser that is no longer signed in
  replaces each open screen requiring sign-in with Sign in, displaying the
  corresponding reason message ([Sign in](#sign-in)).
- **Logging.** The server log records every successful sign-in, every refused
  sign-in (with the refusal reason), and every sign-out, logging the identity in
  each case.

1. The person selects an identity provider on [Sign in](#sign-in).
2. The identity provider authenticates the person and redirects back to
   Linewright's callback.
3. Linewright looks up the person by their identity.
4. The browser is signed in as that person.

When more than one of 3a to 3e matches, only the first matching case applies:

- **2a. The identity provider refuses or fails.** Sign in reports that signing
  in with that identity provider failed.
- **3a. Google has not verified the email address.** Linewright refuses the
  sign-in.
- **3b. The identity matches `manager`.** Linewright signs the identity in as a
  manager regardless of the sign-up rule, adding it if new or making an existing
  record an enabled manager if it has another role or is disabled.
- **3c. The identity does not meet the sign-up rule.** Linewright refuses the
  sign-in, keeping any existing person record intact.
- **3d. The identity is new.** Linewright adds the identity as an enabled
  viewer.
- **3e. The person is disabled.** Linewright refuses the sign-in.

## MCP server

While serving the UI ([Serving the UI](operation.md#serving-the-ui)), `serve`
also serves the MCP server at `/mcp` over Streamable HTTP. The MCP server
implements versions 2025-06-18 and 2025-11-25 of the Model Context Protocol,
making the Linewright-specific choices below.

- **No MCP sessions or GET stream.** Linewright issues no session ID and offers
  no stream on `GET` requests.
- **Origin validation.** Linewright accepts requests without an `Origin` header,
  and among requests with an `Origin` header accepts only those matching the
  origin of `public-url`.
- **Tools.** The MCP server exposes one tool per action ([Actions](#actions)),
  listed in the order of the actions table and titled with the action. Tools
  that only read data are marked read-only.
- **Arguments.** Each tool accepts the ID of its target record (such as `run_id`
  or `person_id`), together with the filters from its screen and the fields from
  its dialog, using their screen names in `snake_case`. For a target without a
  single ID, the tool accepts its identifying fields; for a trial, these are
  `benchmark_run_id`, `configuration_id`, `task_id` and `repetition`.
- **Read results.** Read-only tools return the data displayed on their screen at
  the time of the call as structured content with an output schema. Any field
  that also appears in a command's `--json` output uses the same field name
  ([Output](operation.md#output)).
- **Write results.** State-changing tools return the record they created,
  updated, removed or ended.
- **List pagination.** List tools return the first 100 entries in their screen's
  order, or the first `limit` entries when specified. When entries are omitted,
  the result reports how many were omitted and supplies an `after` cursor to
  fetch the next page.
- **Transcript pagination.** Transcript tools combine transcripts into a single
  list of entries in screen order and return the latest 100 entries (or `limit`
  entries). With `verbose`, entries are returned in full. When earlier entries
  are omitted, the result reports how many were omitted and supplies a `before`
  cursor to fetch the preceding entries.
- **Missing trial.** Requesting a trial that does not exist in its benchmark run
  returns a tool error with "No such trial."
- **Listed tools.** When a client requests the tool list, Linewright returns
  only the tools allowed by the person's role.
- **Insufficient access.** Calling a tool that the person's role does not allow
  returns HTTP 403 with the refusal message from [Actions](#actions).
- **Invalid arguments.** Passing an argument outside the tool's input schema—or
  omitting a required argument—returns a tool error with "The argument NAME is
  not valid." When multiple arguments are invalid, the error lists them in
  alphabetical order, joined by ", " and " and " before the final name: "The
  arguments A and B are not valid."
- **Other refusals.** Any other refused call returns a tool error with the same
  refusal message shown in the UI.
- **Too many calls.** All clients authorized by a single person share a cap of
  120 tool calls per minute. Further calls within that minute receive HTTP 429
  with a `Retry-After` header and a JSON-RPC error stating "Too many tool calls.
  Try again in N seconds.", where N is the `Retry-After` value in seconds.

## Authorization server

Under the Model Context Protocol authorization specification, Linewright acts as
both the authorization server and the resource server, guarding the MCP server
as its sole resource. Linewright implements the MCP authorization rules, their
security best practices, the standards they cite and RFC 9207, making the
choices below where those specifications leave options open.

A client is an application acting as a person over MCP, such as their agent. An
authorization is a person's consent allowing one client to act as them.

- **Issuer.** `public-url` is the issuer.
- **Endpoints.** Under `public-url`: `/oauth/authorize` for authorization,
  `/oauth/token` for tokens and `/oauth/register` for client registration.
- **Public clients.** Every client is a public client, identified either by a
  client ID metadata document or through dynamic client registration. If a
  client requests a client secret during registration, Linewright registers it
  as a public client without a secret.
- **Fetching client metadata.** When the host configures an HTTPS proxy
  ([Environment variables](sessions.md#environment-variables)), Linewright
  fetches client ID metadata documents through that proxy and relies on the
  proxy rather than its own checks to block private or loopback addresses.
- **Loopback redirects.** Linewright treats `localhost` redirect URIs the same
  as loopback IP redirect URIs.
- **Grants.** Linewright supports the authorization code grant (with `S256` PKCE
  only) and the refresh token grant.
- **Scopes.** Linewright defines no scopes and ignores any scope a client
  requests.
- **Request expiration.** An authorization request ends at whichever comes
  first:
  - the person denies the client;
  - Linewright completes the person's sign-in for the request;
  - 10 minutes elapse after the client initiated the request.

  Returning in a browser to an ended authorization request renders
  [Authorization error](#authorization-error).
- **Authorization start.** An authorization begins when its sign-in completes.
- **Tokens.** Tokens are opaque strings.
- **Authorization code lifetime.** An authorization code is valid for 10
  minutes.
- **Access token lifetime.** An access token is valid for one hour.
- **Ended authorizations.** When an authorization ends, its authorization code
  and tokens immediately stop working.
- **Reused tokens.** A second use of an authorization code or refresh token
  immediately ends its authorization.
- **Authorization ID.** Linewright assigns sequential integer IDs starting at 1
  in the order authorizations begin.
- **Authorization lifetime.** An authorization lasts 30 days from its sign-in
  unless ended earlier. Signing out in the browser leaves authorizations active.
- **Logging.** The server log records every client registration, every consent
  granted or denied (with the client), and every completed authorization (with
  the person and client).

Each authorization request follows two steps:

1. The person approves the client on [Consent](#consent).
2. The person signs in through an identity provider ([Signing in](#signing-in)),
   regardless of any existing browser sign-in.

## Screens

| Screen              | Reached from                                                                           | Purpose                                                 |
| ------------------- | -------------------------------------------------------------------------------------- | ------------------------------------------------------- |
| Sign in             | Opening or viewing an authenticated screen while signed out, "Allow" on Consent, "Sign out" | Choose an identity provider to sign in with             |
| Consent             | A client's authorization request                                                       | Allow or deny the client                                |
| Authorization error | An authorization request that cannot be returned to its client or has already ended    | See why authorization stopped                           |
| People              | Primary navigation ([Shell](shell.md))                                                 | View people and, as a manager, manage roles and access  |
| Edit person         | "Edit" on a person row on People                                                       | Change a person's role                                  |
| Disable person      | "Disable" on a person row on People                                                    | Confirm disabling a person                              |
| Authorizations      | "Authorizations" in the account menu ([Shell](shell.md))                               | View and end one's own active authorizations            |
| End authorization   | "End" on an authorization row on Authorizations                                        | Confirm ending an authorization                         |

### Sign in

- **Address.** `/sign-in`.
- **Layout.** A [card page](components.md#card-page):
  - Heading: "Sign in to Linewright".
  - Body: the reason message when present, followed by the identity provider
    buttons.
- **Message.** Explains why the person is on Sign in, when a reason applies.
  Rendered as a daisyUI `alert` with `mb-6` below it, using `alert-error` for
  every message except "You signed out." and "Your sign-in ended.", which use
  the plain `alert`:

  | Reason                                           | Message                                      |
  | ------------------------------------------------ | -------------------------------------------- |
  | The person signed out                            | "You signed out."                            |
  | The 30-day browser sign-in expired               | "Your sign-in ended."                        |
  | Google has not verified the email address        | "Google has not verified EMAIL."             |
  | The identity does not satisfy the sign-up rule   | "IDENTITY has no access to this Linewright." |
  | The person is disabled                           | "IDENTITY is disabled."                      |
  | The identity provider refused or failed sign-in  | "Signing in with PROVIDER failed."           |

- **Identity providers.** One button per configured identity provider
  ([Signing in](#signing-in)), stacked vertically in
  `flex flex-col items-center gap-2`, with Google first.
- **Google button.** A medium daisyUI `btn`, `btn-md`, in
  `bg-white text-black border-[#e5e5e5]`:
  - Icon: Google's "G", [`google-g.svg`](assets/google-g.svg), at `size-4`.
  - Label: "Sign in with Google".
- **GitHub button.** A medium daisyUI `btn`, `btn-md`, in
  `bg-black text-white border-black`:
  - Icon: Octicons'
    [`mark-github`](https://primer.style/octicons/icon/mark-github-16) at
    `size-4`, in white.
  - Label: "Sign in with GitHub".

### Consent

- **Address.** `/oauth/authorize`.
- **Layout.** A [card page](components.md#card-page):
  - Heading: "Allow NAME to act as you?", where NAME is the client-supplied
    name, or "an unnamed client" when omitted.
  - Body: the client facts, followed by the loopback warning when applicable,
    followed by "Allow" and "Deny".
- **Facts.** A [facts](components.md#facts) list with `mb-6` below it:

  | Fact              | Value                                 | Shown                                           |
  | ----------------- | ------------------------------------- | ----------------------------------------------- |
  | Client            | the host of the client ID             | for a client with a client ID metadata document |
  | Sends you back to | the host of the client's redirect URI | always                                          |

- **Loopback warning.** Shown for a loopback redirect URI as a daisyUI `alert`
  with `alert-warning` and `mb-6` below it: "This client is an app on this
  computer. Linewright cannot check which app."
- **Action buttons.** Placed side by side in `grid grid-cols-2 gap-2`:
  - "Allow": a [button](components.md#button), `btn-primary`, with the icon
    `check`.
  - "Deny": a [button](components.md#button) with the icon `x-mark`.

### Authorization error

- **Address.** `/oauth/authorize`.
- **Layout.** A [card page](components.md#card-page):
  - Heading: "Linewright cannot authorize this client".
  - Body: the error message.
- **Message.** A daisyUI `alert` with `alert-error`:

  | Case                                                                | Message                                                              |
  | ------------------------------------------------------------------- | -------------------------------------------------------------------- |
  | Unknown client                                                      | "Linewright does not know this client."                              |
  | Client ID metadata document cannot be fetched or validated          | "Linewright cannot use this client's metadata document."             |
  | Redirect URI does not match any of the client's registered URIs     | "This is not a redirect URI of this client."                         |
  | Expired or completed authorization request                          | "This authorization request has ended. Start again from the client." |

### People

- **Address.** `/people`.
- **Layout.** The people table.
- **Table.** A [table](components.md#table):
  - Name: "People", hidden on screen.
  - Columns: the left-aligned columns below.
  - Rows: one row per person ([People](#people)), sorted by name using the
    Unicode Collation Algorithm.
  - Row buttons: "Edit" (opening [Edit person](#edit-person)), followed by
    "Disable" with icon `lock-closed` for an enabled person or "Enable" with
    icon `lock-open` for a disabled person.

  | Column    | Content                                |
  | --------- | -------------------------------------- |
  | Person    | the person's avatar, name and identity |
  | Role      | the person's role                      |
  | State     | "enabled" or "disabled"                |
  | Signed in | when the person last signed in         |

- **Person column.** Shows the person's [avatar](components.md#avatar), followed
  `gap-3` later by their name above a second line in `text-sm` and
  `secondary-text`. The second line places their identity provider's logo and
  their identity `gap-1` apart.
- **Provider logo.** Rendered at `size-[1em]`: Google's "G"
  ([`google-g.svg`](assets/google-g.svg)) for Google, and Octicons'
  [`mark-github`](https://primer.style/octicons/icon/mark-github-16) for GitHub.
- **Protected managers.** On rows for the designated `manager` or the last
  enabled manager, "Edit" and "Disable" are disabled and display the
  corresponding refusal message from [Edit person](#edit-person) on hover.
- **State badge.** A [status badge](components.md#status-badge) where "enabled"
  uses done and "disabled" uses cancelled ([Status](design_system.md#status)).

### Edit person

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit person".
  - Fields: "Role", a `select` listing the roles ([Roles](#roles)).
- **Refusals.** Displays the refusal message above the dialog buttons as below.
  MCP tools that attempt to edit or disable a protected manager return the same
  message:

  | Protected person        | Message                             |
  | ----------------------- | ----------------------------------- |
  | The designated manager  | "The `manager` setting names NAME." |
  | The last manager        | "NAME is the last manager."         |

### Disable person

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Disable NAME? This signs them out and ends their authorizations."
  - Dismiss button: "Cancel".
  - Confirm button: "Disable".

### Authorizations

- **Address.** `/authorizations`.
- **Layout.** The authorizations table, with no breadcrumbs.
- **Table.** A [table](components.md#table):
  - Icon: `key`.
  - Name: "Authorizations".
  - Columns: the left-aligned columns below.
  - Rows: one row per active authorization belonging to the signed-in reader,
    newest first.
  - Row buttons: "End" with icon `link-slash`, opening
    [End authorization](#end-authorization).

  | Column        | Content                                   |
  | ------------- | ----------------------------------------- |
  | Client        | the client's name, or "an unnamed client" |
  | Sends back to | the host of the client's redirect URI     |
  | Allowed       | when the authorization began              |
  | Ends          | when the authorization expires            |

### End authorization

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "End the authorization of NAME? NAME can no longer act as you."
  - Dismiss button: "Cancel".
  - Confirm button: "End".

## Out of scope

- Inviting people before their first sign-in.
- Linking multiple identities to one person.
- Deleting a person record; disabling a person takes the place of deletion.
- Naming the acting person in comments or activity Linewright posts to GitHub.
- Command-line commands for managing people or ending authorizations.
- Sign-in for command-line commands; anyone able to open the local socket can
  run them ([Monitoring commands](operation.md#monitoring-commands)).
- Viewing or ending another person's authorizations; disabling that person ends
  all of their authorizations.
- Identity providers other than Google and GitHub.
- Version 2026-07-28 of the MCP specification.
