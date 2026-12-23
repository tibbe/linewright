//! What sessions and runs cost: their time, their tokens for each model and
//! the estimate of what those cost, the harness's or, where it gives none,
//! the pricing catalog's.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A count of each of the four kinds of tokens Linewright counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
}

impl Tokens {
    /// `None` past what a `u64` counts.
    fn checked_add(self, other: Tokens) -> Option<Tokens> {
        Some(Tokens {
            input: self.input.checked_add(other.input)?,
            output: self.output.checked_add(other.output)?,
            cache_write: self.cache_write.checked_add(other.cache_write)?,
            cache_read: self.cache_read.checked_add(other.cache_read)?,
        })
    }

    /// What `self` counts beyond `before`, none of a kind where it counts
    /// fewer.
    fn beyond(self, before: Tokens) -> Tokens {
        Tokens {
            input: self.input.saturating_sub(before.input),
            output: self.output.saturating_sub(before.output),
            cache_write: self.cache_write.saturating_sub(before.cache_write),
            cache_read: self.cache_read.saturating_sub(before.cache_read),
        }
    }
}

/// A finite, non-negative amount in US dollars.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(into = "f64", try_from = "f64")]
pub struct Usd(f64);

impl Usd {
    pub const ZERO: Usd = Usd(0.0);

    /// `None` unless `dollars` is finite and not negative.
    pub fn new(dollars: f64) -> Option<Usd> {
        (dollars.is_finite() && dollars >= 0.0).then_some(Usd(dollars))
    }

    pub fn dollars(self) -> f64 {
        self.0
    }

    fn checked_add(self, other: Usd) -> Option<Usd> {
        Usd::new(self.0 + other.0)
    }

    /// What `self` is beyond `before`, nothing where it is less.
    fn beyond(self, before: Usd) -> Usd {
        Usd((self.0 - before.0).max(0.0))
    }
}

impl From<Usd> for f64 {
    fn from(usd: Usd) -> f64 {
        usd.0
    }
}

impl TryFrom<f64> for Usd {
    type Error = String;

    fn try_from(dollars: f64) -> Result<Usd, String> {
        Usd::new(dollars).ok_or_else(|| format!("{dollars} is not an amount of dollars"))
    }
}

/// An amount in whole micro-dollars, so that sums of it are exact in any
/// order. It shows in dollars to the nearest cent, such as `"$42.18"`, and
/// serializes as, and parses from, a number of dollars.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(into = "f64", try_from = "f64")]
pub struct Money(u64);

impl Money {
    pub const ZERO: Money = Money(0);

    /// The least amount above zero.
    pub const MICRO: Money = Money(1);

    const MICROS_PER_DOLLAR: f64 = 1_000_000.0;

    const MICROS_PER_CENT: u64 = 10_000;

    /// The amount of `micros` micro-dollars.
    pub(crate) fn from_micros(micros: u64) -> Money {
        Money(micros)
    }

    /// The amount in micro-dollars.
    pub(crate) fn micros(self) -> u64 {
        self.0
    }
}

impl From<Usd> for Money {
    /// Rounds to the nearest micro-dollar.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a `Usd` is finite and not negative, and the cast saturates past `u64`"
    )]
    fn from(usd: Usd) -> Money {
        Money((usd.dollars() * Money::MICROS_PER_DOLLAR).round() as u64)
    }
}

impl From<Money> for f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "amounts below 2^53 micro-dollars, $9 billion, are exact"
    )]
    fn from(money: Money) -> f64 {
        money.0 as f64 / Money::MICROS_PER_DOLLAR
    }
}

impl TryFrom<f64> for Money {
    type Error = String;

    fn try_from(dollars: f64) -> Result<Money, String> {
        Usd::try_from(dollars).map(Money::from)
    }
}

impl std::ops::Add for Money {
    type Output = Money;

    /// Saturates at the most a `u64` of micro-dollars holds.
    fn add(self, other: Money) -> Money {
        Money(self.0.saturating_add(other.0))
    }
}

impl std::ops::AddAssign for Money {
    fn add_assign(&mut self, other: Money) {
        *self = *self + other;
    }
}

impl std::iter::Sum for Money {
    fn sum<I: Iterator<Item = Money>>(iter: I) -> Money {
        iter.fold(Money::ZERO, |sum, money| sum + money)
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cents = self.0.saturating_add(Money::MICROS_PER_CENT / 2) / Money::MICROS_PER_CENT;
        write!(f, "${}.{:02}", cents / 100, cents % 100)
    }
}

/// What one model used, or a sum of it. `None` where a figure is absent:
/// the harness left out a kind of tokens, neither the harness nor the
/// pricing catalog priced the model, or a part of the sum was absent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spend {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Tokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<Usd>,
}

impl Spend {
    /// No tokens, which cost nothing.
    pub const ZERO: Spend = Spend {
        tokens: Some(Tokens {
            input: 0,
            output: 0,
            cache_write: 0,
            cache_read: 0,
        }),
        usd: Some(Usd::ZERO),
    };

    /// Not known.
    pub const UNKNOWN: Spend = Spend {
        tokens: None,
        usd: None,
    };

    /// The sum of the two, each figure absent where either's is.
    #[must_use]
    pub fn plus(self, other: Spend) -> Spend {
        Spend {
            tokens: self
                .tokens
                .zip(other.tokens)
                .and_then(|(a, b)| a.checked_add(b)),
            usd: self.usd.zip(other.usd).and_then(|(a, b)| a.checked_add(b)),
        }
    }

    /// What `self` spent beyond `before`, each figure absent where either's
    /// is.
    fn beyond(self, before: Spend) -> Spend {
        Spend {
            tokens: self
                .tokens
                .zip(before.tokens)
                .map(|(after, before)| after.beyond(before)),
            usd: self
                .usd
                .zip(before.usd)
                .map(|(after, before)| after.beyond(before)),
        }
    }
}

/// What a session used, by the model's name as the harness gives it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Figures(pub BTreeMap<String, Spend>);

impl Figures {
    /// What all the models spent: absent where a model's figure is.
    pub fn all(&self) -> Spend {
        self.0
            .values()
            .fold(Spend::ZERO, |all, &spend| all.plus(spend))
    }

    /// The same figures, except that a model whose tokens are known and whose
    /// cost is absent costs [`crate::pricing::estimate`] of its tokens. A cost
    /// already there stays.
    #[must_use]
    pub fn priced(mut self) -> Figures {
        for (model, spend) in &mut self.0 {
            if let (Some(tokens), None) = (spend.tokens, spend.usd) {
                spend.usd = crate::pricing::estimate(model, tokens);
            }
        }
        self
    }

    /// The sum of the two, model by model.
    #[must_use]
    pub fn plus(mut self, other: &Figures) -> Figures {
        for (model, &spend) in &other.0 {
            let summed = match self.0.get(model) {
                Some(&had) => had.plus(spend),
                None => spend,
            };
            self.0.insert(model.clone(), summed);
        }
        self
    }

    /// What `self` spent beyond `before`, model by model, leaving out each
    /// model whose spend is as `before`'s.
    fn beyond(&self, before: &Figures) -> Figures {
        Figures(
            self.0
                .iter()
                .filter(|(model, spend)| before.0.get(*model) != Some(spend))
                .map(|(model, &spend)| {
                    let beyond = match before.0.get(model) {
                        Some(&had) => spend.beyond(had),
                        None => spend,
                    };
                    (model.clone(), beyond)
                })
                .collect(),
        )
    }
}

/// What the harness says of a turn's spend once the turn ends.
#[derive(Clone, Debug, PartialEq)]
pub enum TurnSpend {
    /// That turn's process alone.
    OfTurn(Figures),
    /// The session's so far, the turns before it included.
    OfSessionSoFar(Figures),
    /// The harness gave no figures.
    None,
}

impl TurnSpend {
    /// The same spend, its figures [`Figures::priced`].
    #[must_use]
    pub fn priced(self) -> TurnSpend {
        match self {
            TurnSpend::OfTurn(turn) => TurnSpend::OfTurn(turn.priced()),
            TurnSpend::OfSessionSoFar(so_far) => TurnSpend::OfSessionSoFar(so_far.priced()),
            TurnSpend::None => TurnSpend::None,
        }
    }
}

/// What the end of a turn gave of its dollar cost: the dollars of the
/// models that it gave a dollar cost for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnDollars {
    /// That turn's alone.
    OfTurn(Money),
    /// The session's so far, the turns before it included.
    OfSessionSoFar(Money),
}

impl TurnDollars {
    /// What `spend` gives of its turn's dollar cost; `None` where it gives
    /// no figures.
    pub fn of(spend: &TurnSpend) -> Option<TurnDollars> {
        let dollars = |figures: &Figures| {
            figures
                .0
                .values()
                .filter_map(|model| model.usd)
                .map(Money::from)
                .sum()
        };
        match spend {
            TurnSpend::OfTurn(turn) => Some(TurnDollars::OfTurn(dollars(turn))),
            TurnSpend::OfSessionSoFar(so_far) => Some(TurnDollars::OfSessionSoFar(dollars(so_far))),
            TurnSpend::None => None,
        }
    }

    /// The turn's own cost, where the session's turns before it are known
    /// to have cost `before`.
    pub fn cost(self, before: Money) -> Money {
        match self {
            TurnDollars::OfTurn(cost) => cost,
            TurnDollars::OfSessionSoFar(so_far) => Money(so_far.0.saturating_sub(before.0)),
        }
    }
}

/// A session's spend as its turns start and end.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionSpend {
    /// `None` once a turn gave no figures.
    so_far: Option<Figures>,
    in_flight: bool,
}

impl Default for SessionSpend {
    fn default() -> SessionSpend {
        SessionSpend::new()
    }
}

impl SessionSpend {
    /// No turn yet: no tokens.
    pub fn new() -> SessionSpend {
        SessionSpend {
            so_far: Some(Figures::default()),
            in_flight: false,
        }
    }

    /// A session that goes on from what its earlier turns spent, `so_far`,
    /// `None` where one of them gave no figures, [`Figures::priced`].
    pub fn resumed(so_far: Option<Figures>) -> SessionSpend {
        SessionSpend {
            so_far: so_far.map(Figures::priced),
            in_flight: false,
        }
    }

    pub fn turn_started(&mut self) {
        self.in_flight = true;
    }

    pub fn turn_ended(&mut self, spend: TurnSpend) {
        self.in_flight = false;
        self.so_far = match spend {
            TurnSpend::OfTurn(turn) => self.so_far.take().map(|so_far| so_far.plus(&turn)),
            TurnSpend::OfSessionSoFar(so_far) => self.so_far.take().map(|_| so_far),
            TurnSpend::None => None,
        };
    }

    /// `None` once a turn gave no figures, or while one is in flight.
    pub fn figures(&self) -> Option<&Figures> {
        if self.in_flight {
            None
        } else {
            self.so_far.as_ref()
        }
    }
}

/// What a stage's session had spent as the stage started.
#[derive(Clone, Copy, Debug)]
pub enum SessionBefore<'a> {
    /// A session that the stage starts, whether fresh or from a copy of
    /// another's: nothing, as the harness reports a session's own turns.
    New,
    /// A session that goes on from earlier stages, with its cost as its
    /// run's record keeps it.
    GoesOn(&'a SessionCost),
}

/// A stage's spend: what the turns of its session that worked on it spent,
/// as they start and end.
#[derive(Clone, Debug, PartialEq)]
pub struct StageSpend {
    /// What the session spent before the stage; `None` where that is not
    /// known.
    before: Option<Figures>,
    /// What the stage's turns spent before a restart, as its run's record
    /// keeps it.
    kept: Figures,
    /// What its turns spent since; `None` where that is not known.
    spent: Option<Figures>,
    in_flight: bool,
}

impl StageSpend {
    /// A stage of a session that had spent as `session` says, whose turns
    /// before a restart spent `kept`, if any, each [`Figures::priced`].
    pub fn new(session: SessionBefore<'_>, kept: Option<&Figures>) -> StageSpend {
        StageSpend {
            before: match session {
                SessionBefore::New => Some(Figures::default()),
                SessionBefore::GoesOn(cost) => cost.spend.clone().map(Figures::priced),
            },
            kept: kept.cloned().unwrap_or_default().priced(),
            spent: Some(Figures::default()),
            in_flight: false,
        }
    }

    pub fn turn_started(&mut self) {
        self.in_flight = true;
    }

    /// A turn's spend that the harness gives as the session's so far counts
    /// beyond what the session spent before the stage, whatever an earlier
    /// turn of the stage gave.
    pub fn turn_ended(&mut self, spend: TurnSpend) {
        self.in_flight = false;
        self.spent = match spend {
            TurnSpend::OfTurn(turn) => self.spent.take().map(|spent| spent.plus(&turn)),
            TurnSpend::OfSessionSoFar(so_far) => {
                self.before.as_ref().map(|before| so_far.beyond(before))
            }
            TurnSpend::None => None,
        };
    }

    /// `None` where a turn's figures are not known, or while one is in
    /// flight.
    pub fn figures(&self) -> Option<Figures> {
        if self.in_flight {
            None
        } else {
            self.spent
                .as_ref()
                .map(|spent| self.kept.clone().plus(spent))
        }
    }
}

/// A session's cost as its run's record keeps it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionCost {
    /// What the session timeout counted, once the session ended.
    #[serde(
        rename = "seconds",
        default,
        skip_serializing_if = "Option::is_none",
        with = "seconds"
    )]
    pub time: Option<Duration>,
    /// `None` when the harness gave no figures for it.
    #[serde(rename = "models", default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<Figures>,
}

impl SessionCost {
    /// What it cost in money: `None` when the harness gave no figures for
    /// it, or no money for one of its models.
    pub fn usd(&self) -> Option<Usd> {
        RunCost::of([self]).spend.and_then(|spend| spend.all.usd)
    }
}

/// A run's sums of tokens and money.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunSpend {
    pub models: Figures,
    /// All the models'.
    pub all: Spend,
}

/// The cost of a run: the sum of its sessions'.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunCost {
    /// `None` when a session's is.
    #[serde(
        rename = "seconds",
        default,
        skip_serializing_if = "Option::is_none",
        with = "seconds"
    )]
    pub time: Option<Duration>,
    /// `None` when a session gave no figures.
    #[serde(flatten)]
    pub spend: Option<RunSpend>,
}

impl RunCost {
    /// The sum of `sessions`. No sessions: no time and no tokens.
    pub fn of<'a>(sessions: impl IntoIterator<Item = &'a SessionCost>) -> RunCost {
        let mut cost = RunCost {
            time: Some(Duration::ZERO),
            spend: Some(RunSpend {
                models: Figures::default(),
                all: Spend::ZERO,
            }),
        };
        for session in sessions {
            cost.time = cost
                .time
                .zip(session.time)
                .and_then(|(a, b)| a.checked_add(b));
            cost.spend = cost
                .spend
                .zip(session.spend.as_ref())
                .map(|(run, figures)| RunSpend {
                    models: run.models.plus(figures),
                    all: run.all.plus(figures.all()),
                });
        }
        cost
    }
}

/// A [`Duration`] as a number of seconds.
mod seconds {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    #[expect(
        clippy::ref_option,
        reason = "serde's `with` passes the field by reference"
    )]
    pub(super) fn serialize<S: Serializer>(
        time: &Option<Duration>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match time {
            Some(time) => serializer.serialize_f64(time.as_secs_f64()),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Duration>, D::Error> {
        Option::<f64>::deserialize(deserializer)?
            .map(|seconds| Duration::try_from_secs_f64(seconds).map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn tokens(input: u64, output: u64, cache_write: u64, cache_read: u64) -> Tokens {
        Tokens {
            input,
            output,
            cache_write,
            cache_read,
        }
    }

    fn spent(tokens: Tokens, dollars: f64) -> Spend {
        Spend {
            tokens: Some(tokens),
            usd: Usd::new(dollars),
        }
    }

    fn figures(models: &[(&str, Spend)]) -> Figures {
        Figures(
            models
                .iter()
                .map(|(model, spend)| ((*model).to_string(), *spend))
                .collect(),
        )
    }

    fn session(seconds: Option<u64>, spend: Option<Figures>) -> SessionCost {
        SessionCost {
            time: seconds.map(Duration::from_secs),
            spend,
        }
    }

    #[test_log::test]
    fn tokens_without_a_cost_are_priced_from_the_catalog_and_a_reported_cost_stays() {
        let unpriced = Spend {
            tokens: Some(tokens(1_000_000, 0, 0, 0)),
            usd: None,
        };
        let reported = spent(tokens(1_000_000, 0, 0, 0), 0.5);

        let priced = figures(&[
            ("claude-opus-5-5", unpriced),
            ("claude-sonnet-5-5", reported),
        ])
        .priced();

        assert_eq!(
            priced,
            figures(&[
                ("claude-opus-5-5", spent(tokens(1_000_000, 0, 0, 0), 4.0)),
                ("claude-sonnet-5-5", reported),
            ])
        );
    }

    #[test_log::test]
    fn a_model_the_catalog_lacks_or_without_tokens_keeps_an_absent_cost_and_absent_sums() {
        let unknown = Spend {
            tokens: Some(tokens(10, 20, 0, 0)),
            usd: None,
        };
        let no_tokens = Spend::UNKNOWN;

        let priced = figures(&[
            ("claude-judge-1", unknown),
            ("claude-opus-5-5", no_tokens),
            ("claude-haiku-4-5", spent(tokens(1, 1, 0, 0), 0.25)),
        ])
        .priced();

        assert_eq!(priced.0["claude-judge-1"], unknown);
        assert_eq!(priced.0["claude-opus-5-5"], no_tokens);
        assert_eq!(priced.all().usd, None);
    }

    #[test_log::test]
    fn a_session_with_no_turn_used_no_tokens() {
        assert_eq!(SessionSpend::new().figures(), Some(&Figures::default()));
    }

    #[test_log::test]
    fn a_follow_up_that_gives_its_own_figures_adds_them_to_the_sessions() {
        let mut spend = SessionSpend::new();
        spend.turn_started();
        spend.turn_ended(TurnSpend::OfTurn(figures(&[(
            "opus",
            spent(tokens(10, 100, 1000, 5000), 1.5),
        )])));
        spend.turn_started();
        spend.turn_ended(TurnSpend::OfTurn(figures(&[
            ("opus", spent(tokens(1, 20, 0, 6000), 0.5)),
            ("haiku", spent(tokens(300, 30, 0, 0), 0.25)),
        ])));

        assert_eq!(
            spend.figures(),
            Some(&figures(&[
                ("haiku", spent(tokens(300, 30, 0, 0), 0.25)),
                ("opus", spent(tokens(11, 120, 1000, 11000), 2.0)),
            ]))
        );
    }

    #[test_log::test]
    fn a_follow_up_that_gives_the_sessions_figures_so_far_replaces_the_earlier_ones() {
        let mut spend = SessionSpend::new();
        spend.turn_started();
        spend.turn_ended(TurnSpend::OfSessionSoFar(figures(&[(
            "opus",
            spent(tokens(10, 100, 1000, 5000), 1.5),
        )])));
        spend.turn_started();
        spend.turn_ended(TurnSpend::OfSessionSoFar(figures(&[(
            "opus",
            spent(tokens(11, 120, 1000, 11000), 2.0),
        )])));

        assert_eq!(
            spend.figures(),
            Some(&figures(&[(
                "opus",
                spent(tokens(11, 120, 1000, 11000), 2.0)
            )]))
        );
    }

    #[test_log::test]
    fn a_session_has_no_figures_while_a_turn_is_in_flight() {
        let mut spend = SessionSpend::new();
        spend.turn_started();
        spend.turn_ended(TurnSpend::OfTurn(figures(&[(
            "opus",
            spent(tokens(1, 1, 1, 1), 1.0),
        )])));
        spend.turn_started();

        assert_eq!(spend.figures(), None);
    }

    #[test_log::test]
    fn a_session_with_a_turn_that_gave_no_figures_has_none_from_then_on() {
        let mut spend = SessionSpend::new();
        spend.turn_started();
        spend.turn_ended(TurnSpend::None);
        spend.turn_started();
        spend.turn_ended(TurnSpend::OfSessionSoFar(figures(&[(
            "opus",
            spent(tokens(1, 1, 1, 1), 1.0),
        )])));

        assert_eq!(spend.figures(), None);
    }

    #[test_log::test]
    fn a_turns_dollars_are_those_of_its_models_that_have_them() {
        let mixed = figures(&[
            ("opus", spent(tokens(1, 1, 0, 0), 0.25)),
            ("sonnet", spent(tokens(1, 1, 0, 0), 0.5)),
            (
                "local",
                Spend {
                    tokens: Some(tokens(5, 6, 7, 8)),
                    usd: None,
                },
            ),
        ]);

        assert_eq!(
            TurnDollars::of(&TurnSpend::OfTurn(mixed.clone())),
            Some(TurnDollars::OfTurn(Money::from(Usd::new(0.75).unwrap())))
        );
        assert_eq!(
            TurnDollars::of(&TurnSpend::OfSessionSoFar(mixed)),
            Some(TurnDollars::OfSessionSoFar(Money::from(
                Usd::new(0.75).unwrap()
            )))
        );
        assert_eq!(TurnDollars::of(&TurnSpend::None), None);
    }

    #[test_log::test]
    fn a_turns_cost_is_its_own_or_what_the_session_spent_beyond_its_earlier_turns() {
        let money = |dollars: f64| Money::from(Usd::new(dollars).unwrap());

        assert_eq!(TurnDollars::OfTurn(money(0.5)).cost(money(2.0)), money(0.5));
        assert_eq!(
            TurnDollars::OfSessionSoFar(money(2.5)).cost(money(2.0)),
            money(0.5)
        );
        assert_eq!(
            TurnDollars::OfSessionSoFar(money(1.0)).cost(money(2.0)),
            Money::ZERO
        );
    }

    #[test_log::test]
    fn a_model_without_a_cost_keeps_its_tokens_across_turns() {
        let mut spend = SessionSpend::new();
        for _ in 0..2 {
            spend.turn_started();
            spend.turn_ended(TurnSpend::OfTurn(figures(&[(
                "local",
                Spend {
                    tokens: Some(tokens(5, 6, 7, 8)),
                    usd: None,
                },
            )])));
        }

        assert_eq!(
            spend.figures(),
            Some(&figures(&[(
                "local",
                Spend {
                    tokens: Some(tokens(10, 12, 14, 16)),
                    usd: None,
                }
            )]))
        );
    }

    /// A session that goes on, having spent `before`.
    fn going_on(before: Figures) -> SessionCost {
        session(Some(60), Some(before))
    }

    #[test_log::test]
    fn a_stage_costs_the_turns_that_it_started_whatever_the_harness_reports() {
        let had = going_on(figures(&[("opus", spent(tokens(10, 100, 0, 0), 1.0))]));
        let mut by_turn = StageSpend::new(SessionBefore::GoesOn(&had), None);
        let mut so_far = StageSpend::new(SessionBefore::GoesOn(&had), None);
        for (turn, session) in [
            (
                spent(tokens(1, 10, 0, 0), 0.25),
                spent(tokens(11, 110, 0, 0), 1.25),
            ),
            (
                spent(tokens(2, 20, 0, 0), 0.5),
                spent(tokens(13, 130, 0, 0), 1.75),
            ),
        ] {
            by_turn.turn_started();
            by_turn.turn_ended(TurnSpend::OfTurn(figures(&[("opus", turn)])));
            so_far.turn_started();
            so_far.turn_ended(TurnSpend::OfSessionSoFar(figures(&[("opus", session)])));
        }

        let stage = figures(&[("opus", spent(tokens(3, 30, 0, 0), 0.75))]);
        assert_eq!(by_turn.figures(), Some(stage.clone()));
        assert_eq!(so_far.figures(), Some(stage));
    }

    #[test_log::test]
    fn a_stage_that_goes_on_after_a_restart_adds_its_new_turns_to_those_it_kept() {
        let had = going_on(figures(&[("opus", spent(tokens(10, 100, 0, 0), 1.0))]));
        let kept = figures(&[("opus", spent(tokens(4, 40, 0, 0), 0.5))]);
        let mut stage = StageSpend::new(SessionBefore::GoesOn(&had), Some(&kept));

        stage.turn_started();
        stage.turn_ended(TurnSpend::OfSessionSoFar(figures(&[(
            "opus",
            spent(tokens(11, 110, 0, 0), 1.25),
        )])));

        assert_eq!(
            stage.figures(),
            Some(figures(&[("opus", spent(tokens(5, 50, 0, 0), 0.75))]))
        );
    }

    #[test_log::test]
    fn a_stage_leaves_out_the_models_that_its_turns_did_not_use() {
        let had = going_on(figures(&[
            ("haiku", spent(tokens(5, 5, 0, 0), 0.5)),
            ("opus", spent(tokens(1, 1, 0, 0), 1.0)),
        ]));
        let mut stage = StageSpend::new(SessionBefore::GoesOn(&had), None);

        stage.turn_started();
        stage.turn_ended(TurnSpend::OfSessionSoFar(figures(&[
            ("haiku", spent(tokens(5, 5, 0, 0), 0.5)),
            ("opus", spent(tokens(2, 3, 0, 0), 1.5)),
        ])));

        assert_eq!(
            stage.figures(),
            Some(figures(&[("opus", spent(tokens(1, 2, 0, 0), 0.5))]))
        );
    }

    #[test_log::test]
    fn a_stage_and_its_session_going_on_from_tokens_kept_without_a_cost_are_priced_alike() {
        let unpriced = |input| Spend {
            tokens: Some(tokens(input, 0, 0, 0)),
            usd: None,
        };
        let kept = figures(&[("claude-opus-5-5", unpriced(1_000_000))]);
        let had = going_on(kept.clone());
        let mut stage = StageSpend::new(SessionBefore::GoesOn(&had), Some(&kept));
        let mut session = SessionSpend::resumed(had.spend);
        let so_far =
            TurnSpend::OfSessionSoFar(figures(&[("claude-opus-5-5", unpriced(3_000_000))]))
                .priced();

        stage.turn_started();
        stage.turn_ended(so_far.clone());
        session.turn_started();
        session.turn_ended(so_far);

        let dollars = |figures: Option<&Figures>| {
            figures.and_then(|figures| figures.0["claude-opus-5-5"].usd.map(Usd::dollars))
        };
        assert_eq!(
            dollars(stage.figures().as_ref()),
            Some(4.0 + 8.0),
            "its kept million input tokens and the two million since cost Claude Opus 5.5's $4 a million"
        );
        assert_eq!(dollars(session.figures()), Some(12.0));
    }

    #[test_log::test]
    fn a_stage_of_a_session_whose_spend_before_it_is_not_known_has_figures_only_by_turn() {
        let unknown = session(Some(60), None);
        let so_far =
            TurnSpend::OfSessionSoFar(figures(&[("opus", spent(tokens(1, 1, 1, 1), 1.0))]));
        let by_turn = TurnSpend::OfTurn(figures(&[("opus", spent(tokens(1, 1, 1, 1), 1.0))]));
        let ended = |before: SessionBefore, spend: &TurnSpend| {
            let mut stage = StageSpend::new(before, None);
            stage.turn_started();
            stage.turn_ended(spend.clone());
            stage.figures()
        };

        assert_eq!(ended(SessionBefore::GoesOn(&unknown), &so_far), None);
        assert_eq!(
            ended(SessionBefore::GoesOn(&unknown), &by_turn),
            Some(figures(&[("opus", spent(tokens(1, 1, 1, 1), 1.0))]))
        );
        assert_eq!(
            ended(SessionBefore::New, &so_far),
            Some(figures(&[("opus", spent(tokens(1, 1, 1, 1), 1.0))]))
        );
    }

    #[test_log::test]
    fn a_turn_that_gave_no_figures_leaves_none_until_a_turn_gives_the_sessions_so_far() {
        let mut by_turn = StageSpend::new(SessionBefore::New, None);
        by_turn.turn_started();
        by_turn.turn_ended(TurnSpend::None);
        by_turn.turn_started();
        by_turn.turn_ended(TurnSpend::OfTurn(figures(&[(
            "opus",
            spent(tokens(1, 1, 1, 1), 1.0),
        )])));
        let mut so_far = StageSpend::new(SessionBefore::New, None);
        so_far.turn_started();
        so_far.turn_ended(TurnSpend::None);
        so_far.turn_started();
        so_far.turn_ended(TurnSpend::OfSessionSoFar(figures(&[(
            "opus",
            spent(tokens(2, 2, 2, 2), 2.0),
        )])));
        let mut in_flight = StageSpend::new(SessionBefore::New, None);
        in_flight.turn_started();

        assert_eq!(by_turn.figures(), None);
        assert_eq!(
            so_far.figures(),
            Some(figures(&[("opus", spent(tokens(2, 2, 2, 2), 2.0))]))
        );
        assert_eq!(in_flight.figures(), None);
    }

    #[test_log::test]
    fn a_runs_cost_adds_up_its_sessions_for_each_model_and_for_all() {
        let first = session(
            Some(60),
            Some(figures(&[
                ("opus", spent(tokens(10, 100, 1000, 5000), 1.5)),
                ("haiku", spent(tokens(300, 30, 0, 0), 0.25)),
            ])),
        );
        let second = session(
            Some(30),
            Some(figures(&[("opus", spent(tokens(1, 20, 0, 6000), 0.5))])),
        );

        let cost = RunCost::of([&first, &second]);

        assert_eq!(
            cost,
            RunCost {
                time: Some(Duration::from_secs(90)),
                spend: Some(RunSpend {
                    models: Figures(BTreeMap::from([
                        ("haiku".into(), spent(tokens(300, 30, 0, 0), 0.25)),
                        ("opus".into(), spent(tokens(11, 120, 1000, 11000), 2.0)),
                    ])),
                    all: spent(tokens(311, 150, 1000, 11000), 2.25),
                }),
            }
        );
    }

    #[test_log::test]
    fn a_crashed_session_leaves_absent_every_sum_of_tokens_and_money_but_not_the_time() {
        let crashed = session(Some(10), None);
        let other = session(
            Some(20),
            Some(figures(&[("haiku", spent(tokens(5, 6, 7, 8), 0.5))])),
        );

        let cost = RunCost::of([&crashed, &other]);

        assert_eq!(
            cost,
            RunCost {
                time: Some(Duration::from_secs(30)),
                spend: None,
            }
        );
    }

    #[test_log::test]
    fn a_run_with_a_crashed_session_is_kept_with_its_time_alone() {
        let cost = RunCost::of([&session(Some(10), None)]);

        assert_eq!(
            serde_json::to_value(cost).unwrap(),
            json!({"seconds": 10.0})
        );
    }

    #[test_log::test]
    fn a_run_whose_sessions_gave_figures_is_kept_with_its_sums() {
        let cost = RunCost::of([&session(
            Some(10),
            Some(figures(&[(
                "local",
                Spend {
                    tokens: Some(tokens(1, 2, 3, 4)),
                    usd: None,
                },
            )])),
        )]);

        let local = json!({"tokens": {"input": 1, "output": 2, "cache_write": 3, "cache_read": 4}});
        assert_eq!(
            serde_json::to_value(cost).unwrap(),
            json!({"seconds": 10.0, "models": {"local": local}, "all": local})
        );
    }

    #[test_log::test]
    fn a_run_without_a_session_is_kept_with_no_models_and_nothing_spent() {
        assert_eq!(
            serde_json::to_value(RunCost::of([])).unwrap(),
            json!({
                "seconds": 0.0,
                "models": {},
                "all": {
                    "tokens": {"input": 0, "output": 0, "cache_write": 0, "cache_read": 0},
                    "usd": 0.0,
                },
            })
        );
    }

    #[test_log::test]
    fn a_model_the_harness_cannot_price_leaves_its_cost_and_all_the_models_absent() {
        let one = session(
            Some(10),
            Some(figures(&[
                (
                    "local",
                    Spend {
                        tokens: Some(tokens(1, 2, 3, 4)),
                        usd: None,
                    },
                ),
                ("opus", spent(tokens(10, 20, 30, 40), 1.0)),
            ])),
        );

        let cost = RunCost::of([&one]);

        assert_eq!(
            cost,
            RunCost {
                time: Some(Duration::from_secs(10)),
                spend: Some(RunSpend {
                    models: Figures(BTreeMap::from([
                        (
                            "local".into(),
                            Spend {
                                tokens: Some(tokens(1, 2, 3, 4)),
                                usd: None,
                            }
                        ),
                        ("opus".into(), spent(tokens(10, 20, 30, 40), 1.0)),
                    ])),
                    all: Spend {
                        tokens: Some(tokens(11, 22, 33, 44)),
                        usd: None,
                    },
                }),
            }
        );
    }

    #[test_log::test]
    fn a_session_without_a_time_leaves_the_runs_time_absent() {
        let ended = session(Some(10), Some(Figures::default()));
        let unended = session(None, Some(Figures::default()));

        assert_eq!(RunCost::of([&ended, &unended]).time, None);
    }

    #[test_log::test]
    fn a_cost_is_kept_with_its_absent_figures_left_out() {
        let kept = session(
            Some(90),
            Some(figures(&[
                ("opus", spent(tokens(1, 2, 3, 4), 1.5)),
                (
                    "local",
                    Spend {
                        tokens: Some(tokens(5, 6, 7, 8)),
                        usd: None,
                    },
                ),
            ])),
        );
        let crashed = session(None, None);

        let json = serde_json::to_value([&kept, &crashed]).unwrap();

        assert_eq!(
            json,
            json!([
                {
                    "seconds": 90.0,
                    "models": {
                        "local": {
                            "tokens": {"input": 5, "output": 6, "cache_write": 7, "cache_read": 8},
                        },
                        "opus": {
                            "tokens": {"input": 1, "output": 2, "cache_write": 3, "cache_read": 4},
                            "usd": 1.5,
                        },
                    },
                },
                {},
            ])
        );
        assert_eq!(
            serde_json::from_value::<Vec<SessionCost>>(json).unwrap(),
            [kept, crashed]
        );
    }

    #[test_log::test]
    fn an_amount_of_dollars_is_finite_and_not_negative() {
        assert_eq!(
            [-0.5, f64::NAN, f64::INFINITY, 0.0, 2.5].map(|d| Usd::new(d).map(Usd::dollars)),
            [None, None, None, Some(0.0), Some(2.5)]
        );
    }
}
