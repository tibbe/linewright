//! The helpers the tests of every crate share, in one module per topic and all
//! re-exported here, so a test brings them in with
//! `use linewright_core::testing::*` or names one as `testing::X`. A shared
//! helper's name is unique across the topics.
//!
//! The helpers that the tests of one area share between crates, the ones
//! that run `lw` being in `linewright`, are in a module of the area that is
//! not re-exported: `benchmark_runs`, `captures`, `exports`, `logs`, `oauth`,
//! `runs`, `scores`, `session_clones` and `trial_runs`.
//!
//! # `world`: worlds and servers
//!
//! - `LINEWRIGHT`: the login Linewright works as.
//! - `MODEL`: the model the operator's file sets; `model`: a model as `HARNESS/MODEL`.
//! - `COMMIT`: the commit a `World`'s Linewright says it is built from.
//! - `REQUIRED`: the label a factory requires when set to require one.
//! - `secrets_of`: the secrets of an environment holding some variables.
//! - `secrets_unnamed`: the secrets of an environment holding some variables,
//!   with no `secrets` setting.
//! - `redaction_of`: the redaction of an environment holding some variables.
//! - `World`: a factory over a local store, a scripted harness and a fake
//!   clock, and the `work_dir` its factory keeps its records in.
//!   - `new`, `with`, `with_repository`, `start`: start one, as configured.
//!   - `restart`: starts its factory again, reconfigured.
//!   - `poll`: one poll, with every build it started run to its end.
//!   - `issue`: an issue as the store holds it.
//!   - `persons_pull_closing`: a person's pull request that closes an issue.
//! - `Repository`: the repository settings a `World` starts with;
//!   `requiring_up_to_date`, `allowing` some merge methods.
//! - `local_store`: an empty local store of `REPO`, with a `Repository`'s
//!   settings, as a `World` starts with.
//! - `config`: the factory config a `World` starts with.
//! - `bash`: the `bash` on the path.
//! - `dollars`: an amount of dollars; `daily_limit`: a `max-daily-cost`.
//! - `labels`: an issue's labels, sorted.
//! - `last_comment`: the body of an issue's last comment.
//! - `check`: a check record with its name, state and log, for the store.
//! - `status_check`: a commit status's check with its name and state.
//! - `statuses_on`: the checks on a commit, each a commit status with a name
//!   and a state.
//! - `checks_on`: the checks on a commit, each run of a check given once, in
//!   order.
//! - `no_app_check`: a check run that names no app, with its name and state:
//!   a source apart from the commit statuses.
//! - `gate`: a `Gate` and the `Gatepost` a session's script `wait`s at; the
//!   `Gate` tells when one has `begun`, and `release`s it.
//! - `maintaining_with`: sets the maintenance command of every session.
//! - `edit_work`: changes the operator's layers of the settings for sessions.
//! - `store_holding`: a store whose default branch holds only the files
//!   given.
//! - `Serving`: a factory serving in the background.
//!   - `start`: starts serving.
//!   - `drain`, `stop`, `kill`: drains, stops or aborts it.
//!   - `has_ended`, `finished`: whether it has ended, and waits for it to
//!     end, however long that takes.
//!   - `failed_polls`: the polls failed since the last that succeeded.
//! - `view_served`: the view `serve` holds once its first poll ended.
//! - `before_the_recorded_transcript`: moves a world's clock to just before
//!   the recorded transcript's events.
//!
//! # `back_door`: Creation Methods
//!
//! - `World::run_recorded`: a triage, design or implement run, written
//!   through the back door as this release records it, ended done, with
//!   one session and the input it recorded, read from the store as it is.
//!
//! # `harness`: the scripted agent
//!
//! - `VARIABLES`: the variables of the scripted harness's program.
//! - `PROGRAM`: the scripted harness's program; `programs`: it as every
//!   harness's program.
//! - `every_harness`: a scripted harness as the harness of every kind.
//! - `Call`: what a script is called with: the session spec, session and follow-up.
//! - `Answer`: how a scripted turn ends: its last message, the result's JSON
//!   text where it is made from a value.
//! - `ScriptedTurn`: what a scripted turn was given: its purpose, the session
//!   it went on in and its prompt.
//! - `ScriptedHarness`: a harness whose turns run the script of their purpose.
//!   - `on_scorer`, `on_stage`: sets the scorer's script, or a stage's.
//!   - `reports_model`, `reports_spend`: what each turn reports.
//!   - `hold`: holds the next turn open, as a `HeldTurn`.
//!   - `waits_in_turn`: the next turn waits for the usage limit in its turn,
//!     until the `InTurnLimit` lifts.
//!   - `scorer_prompts`: the prompts its scorers' turns were given.
//!   - `turns`: what each turn was given.
//! - `HeldTurn`: the agent of a turn held open, producing output when told to
//!   (`writes`), telling once the turn has `written` it, and ending its turn
//!   when dropped.
//! - `fake_environment`: the environment a fake harness's session starts from.
//! - `usage_limit_resets_at`: when the usage limit the refusals hit resets.
//! - `refused_for_the_usage_limit`: a turn refused for the usage limit.
//! - `failed_session`: a session that ended unexpectedly, for a reason.
//! - `refused_until`: a turn refused for a usage limit that resets at a given time.
//! - `assert_in_a_process_group_of_its_own`: asserts a process group is not
//!   the tests' own.
//! - `LoggedTurn`: a turn of the fake `claude` as it logs it.
//! - `Scenario`, `Step`: what the fake `claude` does on `--version` and on a
//!   turn.
//!
//! # `turnstile`: turnstiles and bells
//!
//! - `Turnstile`: a FIFO a fake program or a command waits at until the test
//!   lets it through; `new`, `path`, `shell_wait`, `turn`.
//! - `wait_at_turnstile`: waits at the turnstile at a path until let through.
//! - `Bell`: a FIFO a command rings, which the test waits on; `new`,
//!   `shell_ring`, `rung`.
//!
//! # `clock`: clocks and times
//!
//! - `NOW`: the time the functional core is asked at.
//! - `at`: the `Timestamp` an RFC 3339 string names.
//! - `FakeClock`: a clock that moves only when advanced, recording its sleeps;
//!   `new`, `advance`, `next_sleep`, `next_wait`, `advanced`.
//!
//! # `items`: item and view builders
//!
//! - `linewright`: the login Linewright works as, as a `Login`.
//! - `logins`: the `Login`s of some names.
//! - `sub_issue`: a sub-issue, open or closed, by an author.
//! - `ticket`: an open issue, ready for an agent and designed.
//! - `labeled_by_linewright`, `relabeled`, `closed_by`: an issue labeled by
//!   Linewright, labeled twice, or that an open pull request closes.
//! - `assigning_linewright`, `linewright_labeling`, `linewright_letting_go`,
//!   `unassigning_linewright`: an issue's events.
//! - `limited_until`: memory of a usage limit that resets at a given time.
//! - `draining_since`: memory of a drain since a given time.
//! - `snapshot_of`: a snapshot holding some issues and nothing else.
//! - `view`: the view `serve` holds after a poll, with no hold in force.
//! - `read_closed`, `closed_item`: a closed issue as a store reads it, or
//!   as a snapshot holds it.
//! - `open_pull`, `merged_pull`: an open or a merged pull request.
//!
//! # `webhooks`: deliveries
//!
//! - `SECRET`: the webhook secret.
//! - `webhooks`: the webhooks config listening at an address.
//! - `signature`: the `X-Hub-Signature-256` of a body.
//! - `Request`: a delivery as it reaches the listener: `signed_json` or
//!   `signed_form`, and `send` to a listener.
//! - `Response`: the listener's answer to a delivery.
//! - `signed`: sends a signed JSON delivery of an event.
//! - `signed_form`: sends a signed form-encoded delivery of an event.
//!
//! # `http`: requests over a connection
//!
//! - `send_over`: sends a request over a stream, with a `Host` or none.
//! - `routed`: a router's answer, in-process, to a request with a `Host` or
//!   none.
//! - `status_and_body`: an answer's status and its whole body.
//! - `UI_HOST`: the host of `public_url`.
//! - `public_url`: the web UI's public URL in tests.
//! - `ui_on`: the web UI on an address, at `public_url`, signing people in
//!   with Google.
//!
//! # `files`: git and files
//!
//! - `repository`: the root of the checkout of Linewright the tests are built
//!   from.
//! - `commit_in`: writes files in a checkout and commits them.
//! - `git_in`: runs git in a directory, failing the test if git fails, and
//!   returns what it printed.
//! - `files_named`: the files with a name under a directory.
//!
//! # `cli`: what `lw` is run on
//!
//! - `REPO`: the repository `lw` is run on.
//! - `socket_dir_in`: the directory of `serve`'s socket under a runtime
//!   directory, as `lw` finds it there.
//! - `world_in_work_dir`: a world whose work dir is `REPO`'s in a temporary
//!   directory.
//! - `json_objects`: the objects of JSON lines, as `logs --json` prints them.
//! - `link_from_path`: puts a tool on the tests' path in a directory.
//!
//! # `assert`: assertions and waiting
//!
//! - `Log`: what a thread logs, from `capture`, as `text`, `lines` by level or
//!   `usage_limit_warnings`, and `until` it has logged what a test waits for.
//! - `run_ids`: the run ids in `lw runs` output.
//! - `shared`: the keys two JSON objects have in common, each checked to
//!   hold the same value in both.
//!
//! # `same_state`: comparing stores, databases and directories
//!
//! Each asserts a front door left the same state as a back door wrote,
//! naming the first field that differs.
//!
//! - `assert_same_state`: in two stores.
//! - `assert_same_rows`: in the rows a query gives in two work directories'
//!   databases.
//! - `assert_same_input`: in the input a run recorded in two worlds.
//! - `assert_same_tree`: in two directories, their files and repositories.
//!
//! # `environments`: setup commands
//!
//! - `setup_config`: the repository's file with a setup command.
//! - `set_up_with`: ignores `node_modules` and sets a setup command.
//! - `Marks`: a directory outside every clone, where setup commands leave
//!   marks; `installing`, a setup command that notes each build, and
//!   `builds`, how many it noted.
//!
//! # `transcripts`: a recorded transcript
//!
//! - `TURN_1`, `TURN_2`: its two turns, as Claude Code streamed them.
//! - `Turn1`, `turn_1`: its first turn, in the pieces a test writes it in.
//!
//! # `trials`: tasks and the outputs of trials
//!
//! - `triage_task`: a triage run recorded through the back door, captured
//!   as a task.
//! - `task`: a run of a world, captured as a task.
//! - `triage_output`: a triage task, and the output of a trial of it.

pub mod benchmark_runs;
pub mod captures;
pub mod exports;
pub mod logs;
pub mod oauth;
pub mod runs;
pub mod scores;
pub mod session_clones;
pub mod trial_runs;

mod assert;
mod back_door;
mod cli;
mod clock;
mod environments;
mod files;
mod harness;
mod http;
mod items;
mod records;
mod same_state;
mod transcripts;
mod trials;
mod turnstile;
mod webhooks;
mod world;

pub use assert::*;

pub use cli::*;
pub use clock::*;
pub use environments::*;
pub use files::*;
pub use harness::*;
pub use http::*;
pub use items::*;
pub use records::*;
pub use same_state::*;
pub use transcripts::*;
pub use trials::*;
pub use turnstile::*;
pub use webhooks::*;
pub use world::*;
