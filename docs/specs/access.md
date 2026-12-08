# Access

Linewright shows a team its work, in a browser and to the team's agents. The
team wants Linewright to reach only the team's own people, and each person only
as far as the team trusts that person. Access is how Linewright knows who asks
and what that person may do. A person has the same access in a browser and
through an agent. So the agent of a person can do for that person anything that
the person can do.

For example, a maintainer asks their coding agent why #42 has not moved. The
agent connects to Linewright. Then the maintainer signs in once to let the
agent act as the maintainer. The agent then reads #42 as the maintainer would
see #42 in the browser. The agent answers that #42 waits for its checks to
pass.

## User Stories

1. As a maintainer, I want to sign in with Google or GitHub, so that I need
   no password of Linewright's own.
2. As a maintainer, I want to connect my agent to Linewright over MCP, signed
   in as me, so that my agent can do what I can do in the UI.
3. As a maintainer, I want to see the agents that I allowed and to end one of
   those agents, so that an agent that I no longer use loses its access.
4. As an operator, I want the people of my domain or GitHub organization to
   sign up on their own, so that I do not add those people one by one.
5. As a manager, I want to change people's roles and disable people, so that
   each person can do only what the person should do.
6. As an operator, I want to name a manager in the `manager` setting, so
   that I can reach a new Linewright.
7. As an operator, I want to name another manager in the `manager` setting,
   so that I regain access when no manager can sign in.
8. As an operator, I want the log to say who did each action, so that I can
   find out who changed what.

## Roles

Each person has one role. A role gives one access level. Each access level
includes the access levels above that level in the table.

| Role        | Access level | What the level allows                                                     |
| ----------- | ------------ | ------------------------------------------------------------------------- |
| viewer      | read         | to see what the UI shows, and to end one's own authorizations             |
| contributor | act          | to act on the work, such as to capture a run or to launch a benchmark run |
| manager     | manage       | to change people's roles, and to disable and enable people                |

- **At each request.** Linewright checks each request against the role that
  the person has at the time of the request.

## Actions

Each thing that a person can do in the UI is one action. Each action needs one
access level. The UI and the MCP server both give every action, with the same
access level. The exceptions are what a person does to sign in, to sign out and
to allow a client. Only the UI gives those exceptions.

| Action                              | Access level | In the UI                                                                | Over MCP               |
| ----------------------------------- | ------------ | ------------------------------------------------------------------------ | ---------------------- |
| see the board                       | read         | [Board](board.md#board-1)                                                | `get_board`            |
| see an item                         | read         | [Item](board.md#item)                                                    | `get_item`             |
| see the runs                        | read         | [Runs](runs.md#runs-1)                                                   | `list_runs`            |
| see a run                           | read         | [Run](runs.md#run)                                                       | `get_run`              |
| see the benchmarks                  | read         | [Benchmarks](benchmarks.md#benchmarks-2)                                 | `list_benchmarks`      |
| see a benchmark                     | read         | [Benchmark](benchmarks.md#benchmark)                                     | `get_benchmark`        |
| see a task                          | read         | [Task](benchmarks.md#task)                                               | `get_task`             |
| see a benchmark run                 | read         | [Benchmark run](benchmarks.md#benchmark-run)                             | `get_benchmark_run`    |
| see a trial's transcripts           | read         | a trial's transcripts on [Benchmark run](benchmarks.md#benchmark-run)    | `get_trial`            |
| see Linewright itself               | read         | [Server](operation.md#server)                                            | `get_server`           |
| see the people                      | read         | [People](#people-1)                                                      | `list_people`          |
| see one's own authorizations        | read         | [Authorizations](#authorizations)                                        | `list_authorizations`  |
| end one of one's own authorizations | read         | [End authorization](#end-authorization)                                  | `end_authorization`    |
| capture a run as a task             | act          | "Add task" on [Run](runs.md#run), and [New task](benchmarks.md#new-task) | `add_task`             |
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

- **A tool's title.** The title of a tool is the name of the tool's action, as
  the first column gives the name. The first letter of the title is a capital,
  such as "Resume a failed run".
- **What the reader's role does not allow.** A screen shows a button only
  when the reader's role allows the action of the button.
- **At once.** When two people change the same thing, Linewright keeps the
  change that Linewright saves last.
- **An access level that is too low.** Linewright refuses the action with the
  message "This needs the LEVEL access level.". LEVEL is the access level that
  the action needs.
- **Logged.** Linewright's log ([The log](operation.md#the-log)) records each
  action that changes something. The log records the person, the action and
  what the action changed. The log also records how the action ended: done,
  refused or failed, with the reason. For an action that a command asks for,
  the log records `operator` in place of the person.

## People

Linewright keeps its own record of each person who may use the UI and the
MCP server.

- **Who a person is.** A person is the person's identity: an identity provider
  and the subject that the identity provider gives the person. An email
  address alone is never an identity. Each person has one identity.
- **How a person is shown.** Linewright shows a person by the person's name,
  avatar and identity ([Signing in](#signing-in)). The name and the avatar are
  as the identity provider gives them at each sign-in. For a person without a
  name, Linewright shows the person's identity in place of the name. For a
  person without an avatar, Linewright shows the first letter of the person's
  name in place of the avatar.
- **A person's ID.** A number that Linewright gives in the order that
  Linewright adds people, from 1.
- **State.** A person is enabled or disabled.
- **How Linewright adds people.** Linewright adds a person only when the
  person signs in for the first time ([Signing in](#signing-in)).
- **The named manager.** While the `manager` setting names an identity, that
  identity is a manager. While the setting names the identity, the identity
  cannot lose the role, and nobody can disable the identity. At startup,
  Linewright makes a person an enabled manager when the person's identity
  matched the setting at the person's last sign-in. When the setting stops
  naming a person, the person keeps the role, in the same way as any other
  manager has the role.
- **The last manager.** While only one enabled person is a manager, that
  person cannot lose the role, and nobody can disable that person.
- **What disabling a person does.** When a manager disables a person,
  Linewright signs the person out of every browser. Linewright also ends the
  person's authorizations at once
  ([The authorization server](#the-authorization-server)).

## Signing in

A person signs in through an identity provider. Linewright checks each
sign-in against its record of people. The UI and the MCP server use the same
sign-in.

| Identity provider | How Linewright signs a person in | Subject                 | Identity shown as          | Sign-up rule                                                                         |
| ----------------- | -------------------------------- | ----------------------- | -------------------------- | ------------------------------------------------------------------------------------ |
| Google            | OpenID Connect                   | Google's `sub`          | the verified email address | the domain of the verified email address is one of `google-signup-domains`          |
| GitHub            | OAuth, then GitHub's API         | the person's GitHub user ID | the login              | the person is a member of an organization or a team that `github-signup-orgs` names |

- **The sign-up rule.** The sign-up rule of an identity provider is the
  condition that an identity must meet at each sign-in.
- **A team's members.** The members of a GitHub team include the members of
  the team's child teams.
- **Settings.** Each identity provider has two settings: its client ID and its
  sign-up rule. The client secret of the identity provider is a credential
  ([Configuration](operation.md#configuration)). Linewright offers only the
  identity providers that have a client ID.
- **Callbacks.** The callback of an identity provider is
  `/auth/google/callback` or `/auth/github/callback` under the public URL
  (`public-url`).
- **GitHub's token.** Linewright uses the token that GitHub gives for a person
  only to read the person and the person's memberships. Then Linewright
  revokes the token. While `github-signup-orgs` is set, a sign-in asks the
  person for `read:org`. Otherwise, a sign-in asks the person for no scope.
- **How Linewright matches an identity.** The `manager` setting names an
  identity as `google:` and an email address, or as `github:` and a login.
  When Linewright compares an identity with the setting, Linewright ignores
  case.
- **Signed in.** After a sign-in, the browser stays signed in for 30 days,
  or until the person signs out.
- **Screens that need no sign-in.** Sign in, Consent and Authorization
  error.
- **Without a sign-in.** When a browser that is not signed in asks for any
  other screen, Linewright sends the browser to Sign in. After the sign-in,
  Linewright sends the browser back to the screen.
- **An open screen.** A browser that is no longer signed in shows Sign in in
  place of each open screen that needs a sign-in. Sign in then shows the
  message for the reason ([Sign in](#sign-in)).
- **Logged.** Linewright's log records each sign-in, each sign-in that
  Linewright refuses with the reason for the refusal, and each sign-out. For
  each of these events, the log records the identity.

1. The person chooses an identity provider on [Sign in](#sign-in).
2. The identity provider signs the person in and sends the person back to
   Linewright's callback.
3. Linewright finds the person by the person's identity.
4. The browser is signed in as that person.

Where more than one of 3a to 3e applies, only the first of those cases
applies.

- **2a. The identity provider refuses or fails.** Sign in says that the
  sign-in with that identity provider failed.
- **3a. An email address that Google has not verified.** Linewright refuses
  the sign-in.
- **3b. The identity that the `manager` setting names.** Linewright signs the
  identity in as a manager, whatever the sign-up rule says. If the identity is
  new, Linewright adds the identity. If the record of the identity holds
  another role or is disabled, Linewright makes the identity an enabled
  manager.
- **3c. An identity that does not meet the sign-up rule.** Linewright refuses
  the sign-in. If the identity is a person, Linewright keeps the record of
  that person.
- **3d. A new identity.** Linewright adds the identity as a viewer.
- **3e. A disabled person.** Linewright refuses the sign-in.

## The MCP server

The `serve` command serves the MCP server at `/mcp`, over Streamable HTTP,
while the command serves the UI ([Serving the UI](operation.md#serving-the-ui)).
The MCP server follows versions 2025-06-18 and 2025-11-25 of the Model Context
Protocol. This topic gives what the protocol leaves to Linewright.

- **No sessions and no stream.** Linewright gives no session ID. Linewright
  offers no stream to a GET request.
- **Origin.** Linewright accepts a request that has no `Origin` header. Of the
  requests that have an `Origin` header, Linewright accepts only the requests
  with the origin of the public URL.
- **Tools.** The MCP server has one tool for each action
  ([Actions](#actions)), with the action as the title of the tool. The tools
  are in the order of the table of actions. Linewright marks a tool read-only
  when the tool only shows something.
- **Arguments.** A tool takes the ID of the thing that the tool shows or acts
  on, such as `run_id` or `person_id`. The tool also takes the filters of the
  tool's screen and the fields of the tool's dialog. Each argument has the name
  that the argument has on the screen, in snake case. For a thing without an
  ID, a tool takes what names the thing. For a trial, the tool takes
  `benchmark_run_id`, `configuration_id`, `task_id` and `repetition`.
- **What a tool shows.** A tool that shows something returns what the tool's
  screen shows at the time of the call. The tool returns that content as
  structured content with an output schema. A fact that the `--json` of a
  command also gives has the name that the fact has in that `--json`
  ([Output](operation.md#output)).
- **What a tool changes.** A tool that changes something returns the thing
  that the tool made, changed, removed or ended.
- **Lists.** A tool that lists things returns the first 100 things, in the
  order of the tool's screen, or the first `limit` things. A result that
  leaves out some things says how many things the result leaves out. The
  result also gives the `after` value that returns the next things.
- **Transcripts.** A tool that shows transcripts takes the transcripts as one
  list of entries, in the order of the tool's screen. The tool returns the
  latest 100 entries, or the latest `limit` entries. With `verbose`, the tool
  gives the entries in full. A result that leaves out some entries says how
  many entries the result leaves out. The result also gives the `before`
  value that returns the entries before the returned entries.
- **A trial that does not exist.** A call for a trial that its benchmark run
  does not have returns a tool error with "No such trial."
- **Listed tools.** When a client asks for the list of tools, the list holds
  the tools that the person's role allows.
- **An access level that is too low.** A call to a tool that the person's
  role does not allow gets 403, with the message of the refusal
  ([Actions](#actions)).
- **A wrong argument.** A call with an argument that the tool's input
  schema does not allow returns a tool error with "The argument NAME is not
  valid." A required argument that the call leaves out is a wrong argument
  too. Where more than one argument is wrong, the tool error names each wrong
  argument, in alphabetical order: "The arguments A and B are not valid." ", "
  joins the names, and " and " comes before the last name.
- **A refused call.** A call that Linewright refuses for any other reason
  returns a tool error with the message that the UI shows for the refusal.
- **Too many calls.** The clients of a person can call tools 120 times in a
  minute. Each further call in that minute gets 429, with a `Retry-After`
  header. The answer is a JSON-RPC error for the call. The message of the
  error is "Too many tool calls. Try again in N seconds.". N is the number of
  seconds that the `Retry-After` header gives.

## The authorization server

In the authorization rules of the Model Context Protocol, Linewright is the
authorization server and the resource server. The MCP server is the one
resource that Linewright guards. Linewright follows those rules, the security
best practices of those rules and the standards that those rules name.
Linewright also follows RFC 9207. This topic gives what all of these documents
leave to Linewright.

A client is an app that acts as a person over MCP, such as the person's coding
agent. An authorization is the consent of a person for one client to act as
that person.

- **Issuer.** The public URL (`public-url`) is the issuer.
- **Endpoints.** Under the public URL: `/oauth/authorize` to authorize,
  `/oauth/token` for tokens and `/oauth/register` to register.
- **Clients.** Every client is a public client. A client has a client ID
  metadata document, or the client registers by dynamic client registration.
  Linewright registers a client that asks for a client secret as a public
  client, without a secret.
- **How Linewright fetches a client ID metadata document.** Where the host has a
  proxy for HTTPS ([Environment variables](sessions.md#environment-variables)),
  Linewright fetches the client ID metadata document of a client through the
  proxy. Then the proxy, and not Linewright, refuses a private address or a
  loopback address.
- **Loopback.** Linewright treats a redirect URI to `localhost` as a redirect
  URI to a loopback IP address.
- **Grants.** The grants are the authorization code grant, with only the
  `S256` method, and the refresh token grant.
- **Scopes.** Linewright has no scopes. Linewright ignores a scope that a
  client asks for.
- **When a request ends.** An authorization request ends at the first of these
  times:
  - when the person of the request denies the client;
  - when Linewright signs that person in;
  - 10 minutes after the client makes the request.

  When a browser comes back to an authorization request that has ended,
  Linewright shows [Authorization error](#authorization-error).
- **When an authorization begins.** An authorization begins at its sign-in.
- **Tokens.** A token is an opaque string.
- **A code.** A code works for 10 minutes.
- **An access token.** An access token works for one hour.
- **An ended authorization.** When an authorization ends, the code and the
  tokens of the authorization stop working.
- **A second use.** A second use of a code or of a refresh token ends the
  authorization of that code or that refresh token.
- **An authorization's ID.** A number that Linewright gives in the order that
  authorizations begin, from 1.
- **How long an authorization lasts.** An authorization lasts 30 days from its
  sign-in, unless the authorization ends earlier. When the person signs out in
  the browser, the authorization stays in place.
- **Logged.** Linewright's log records each client that registers. The log
  also records each consent that a person gives or denies, with the client.
  The log also records each authorization, with the person and the client.

For each authorization request:

1. The person allows the client on [Consent](#consent).
2. The person signs in through an identity provider
   ([Signing in](#signing-in)), whatever the browser is signed in to.

## Screens

| Screen              | Reached from                                                                                     | Purpose                                                 |
| ------------------- | ------------------------------------------------------------------------------------------------ | ------------------------------------------------------- |
| Sign in             | a screen opened or open without a sign-in, "Allow" on Consent, and "Sign out"                    | choose an identity provider to sign in with             |
| Consent             | a client's authorization request                                                                 | allow or deny the client                                |
| Authorization error | an authorization request that Linewright cannot send back to its client, or that has ended       | see why Linewright stopped                              |
| People              | the navigation ([Shell](shell.md))                                                               | see the people, and, as a manager, change those people  |
| Edit person         | "Edit" on a person, on People                                                                    | change the person's role                                |
| Disable person      | "Disable" on a person, on People                                                                 | confirm that the person is to be disabled               |
| Authorizations      | "Authorizations" in the account's menu ([Shell](shell.md))                                       | see one's own authorizations, and end one of them       |
| End authorization   | "End" on an authorization, on Authorizations                                                     | confirm that the authorization is to end                |

### Sign in

- **Address.** `/sign-in`.
- **Layout.** A [card page](components.md#card-page):
  - Heading: "Sign in to Linewright".
  - Body: the message, where there is one, then the identity providers.
- **The message.** The message says why the person is on the screen, where there
  is a reason. The message is a daisyUI `alert`, with `mb-6` under the message.
  The message is in the `alert-error` style, except for "You signed out." and
  "Your sign-in ended.". Those two messages get the plain `alert`.

  | Reason                                          | Message                                      |
  | ----------------------------------------------- | -------------------------------------------- |
  | the person signed out                           | "You signed out."                            |
  | the 30 days ended                               | "Your sign-in ended."                        |
  | an email address that Google has not verified   | "Google has not verified EMAIL."             |
  | an identity that does not meet the sign-up rule | "IDENTITY has no access to this Linewright." |
  | a disabled person                               | "IDENTITY is disabled."                      |
  | the identity provider refused or failed         | "Signing in with PROVIDER failed."           |

- **Identity providers.** A button for each identity provider that
  Linewright offers ([Signing in](#signing-in)), with Google's button first.
  The buttons are one under the other, in `flex flex-col items-center gap-2`.
- **Google's button** is a medium daisyUI `btn`, `btn-md`, in
  `bg-white text-black border-[#e5e5e5]`:
  - Icon: Google's "G", [`google-g.svg`](assets/google-g.svg), at `size-4`.
  - Label: "Sign in with Google".
- **GitHub's button** is a medium daisyUI `btn`, `btn-md`, in
  `bg-black text-white border-black`:
  - Icon: Octicons'
    [`mark-github`](https://primer.style/octicons/icon/mark-github-16) at
    `size-4`, in white.
  - Label: "Sign in with GitHub".

### Consent

- **Address.** `/oauth/authorize`.
- **Layout.** A [card page](components.md#card-page):
  - Heading: "Allow NAME to act as you?". NAME is the client's name as the
    client gives the name, or "an unnamed client" when the client gives no
    name.
  - Body: the facts, then the warning, where there is one, then "Allow" and
    "Deny".
- **Facts.** [Facts](components.md#facts), with `mb-6` under the facts.

  | Fact              | Holds                                 | Shown                                             |
  | ----------------- | ------------------------------------- | ------------------------------------------------- |
  | Client            | the host of the client ID             | for a client with a client ID metadata document   |
  | Sends you back to | the host of the client's redirect URI | always                                            |

- **The warning.** For a loopback redirect URI: "This client is an app on
  this computer. Linewright cannot check which app." The warning is a daisyUI
  `alert` in the `alert-warning` style, with `mb-6` under the warning.
- **"Allow" and "Deny"** are in `grid grid-cols-2 gap-2`:
  - "Allow": a [button](components.md#button), `btn-primary`, with the icon
    `check`.
  - "Deny": a [button](components.md#button), with the icon `x-mark`.

### Authorization error

- **Address.** `/oauth/authorize`.
- **Layout.** A [card page](components.md#card-page):
  - Heading: "Linewright cannot authorize this client".
  - Body: the message.
- **The message.** A daisyUI `alert` in the `alert-error` style.

  | Case                                                                    | Message                                                              |
  | ----------------------------------------------------------------------- | -------------------------------------------------------------------- |
  | an unknown client                                                       | "Linewright does not know this client."                              |
  | a client ID metadata document that Linewright cannot fetch or use       | "Linewright cannot use this client's metadata document."             |
  | a redirect URI that is not one of the client's redirect URIs            | "This is not a redirect URI of this client."                         |
  | an authorization request that has ended                                 | "This authorization request has ended. Start again from the client." |

### People

- **Address.** `/people`.
- **Layout.** The table of people.
- **The table.** A [table](components.md#table):
  - Name: "People", which the screen does not show.
  - Columns: the columns of the table below, each column aligned left.
  - Rows: a row for each person ([People](#people)), in the order of the
    names of the people by the Unicode Collation Algorithm.
  - A row's buttons: "Edit", which opens [Edit person](#edit-person). Then
    "Disable" on an enabled person, and "Enable" on a disabled person.
    "Disable" has the icon `lock-closed`, and "Enable" has the icon
    `lock-open`.

  | Column    | Holds                                       |
  | --------- | ------------------------------------------- |
  | Person    | the person's avatar, name and identity      |
  | Role      | the person's role                           |
  | State     | "enabled" or "disabled"                     |
  | Signed in | when the person last signed in              |

- **The Person column** holds the person's
  [avatar](components.md#avatar). Then, `gap-3` after the avatar, the column
  holds the person's name over a second line. The second line holds the logo
  of the person's identity provider, then the person's identity, `gap-1`
  apart. The second line is in `text-sm`, in `secondary-text`.
- **The logo** is `size-[1em]`: Google's "G",
  [`google-g.svg`](assets/google-g.svg), for Google, and Octicons'
  [`mark-github`](https://primer.style/octicons/icon/mark-github-16) for
  GitHub.
- **The named manager and the last manager.** On the rows of the named
  manager and of the last manager, "Edit" and "Disable" are disabled. On
  hover, each of these buttons shows the message that
  [Edit person](#edit-person) gives for that person.
- **State.** A [status badge](components.md#status-badge): "enabled" shows as
  done, and "disabled" shows as cancelled ([Status](design_system.md#status)).

### Edit person

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit person".
  - Fields: "Role", a choice of the roles ([Roles](#roles)), in a `select`.
- **Refusals.** The dialog shows the message of the refusal above the
  buttons, as in the table below. A tool that disables the named manager or
  the last manager gets the same message.

  | Refusal           | Message                             |
  | ----------------- | ----------------------------------- |
  | the named manager | "The `manager` setting names NAME." |
  | the last manager  | "NAME is the last manager."         |

### Disable person

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Disable NAME? This signs them out and ends their
    authorizations."
  - The button that turns it down: "Cancel".
  - The button that goes ahead: "Disable".

### Authorizations

- **Address.** `/authorizations`.
- **Layout.** The table of authorizations. The screen has no breadcrumbs.
- **The table.** A [table](components.md#table):
  - Icon: `key`.
  - Name: "Authorizations".
  - Columns: the columns of the table below, each column aligned left.
  - Rows: a row for each authorization of the reader, newest first.
  - A row's buttons: "End", with the icon `link-slash`. "End" opens
    [End authorization](#end-authorization).

  | Column        | Holds                                     |
  | ------------- | ----------------------------------------- |
  | Client        | the client's name, or "an unnamed client" |
  | Sends back to | the host of the client's redirect URI     |
  | Allowed       | when the authorization began              |
  | Ends          | when the authorization ends               |

### End authorization

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "End the authorization of NAME? NAME can no longer act as you."
  - The button that turns it down: "Cancel".
  - The button that goes ahead: "End".

## Out of scope

- Inviting people.
- Linking several identities to one person.
- Deleting a person. Disabling the person stands in for deletion.
- Naming who asked in what Linewright posts on GitHub.
- Commands that change people or end authorizations.
- Signing in for the commands. Whoever can open the socket can use the
  commands ([Monitoring commands](operation.md#monitoring-commands)).
- Seeing or ending another person's authorizations. Disabling the person ends
  all of the person's authorizations.
- Direction, not the first version: identity providers other than Google
  and GitHub.
- Direction, not the first version: version 2026-07-28 of the protocol.
