//! The Cost by stage chart: what its card draws of a window's figures, its
//! legend, its scales and ticks, its stacked bands and each bucket's
//! popover.
//!
//! Each place in the plot is a percentage of its frame, across from its
//! left edge and down from its top, so that the plot takes the card's
//! width.

use std::cmp::Reverse;

use chrono::{Datelike as _, NaiveDate};

use linewright_core::cost::Money;
use linewright_core::dashboard::{Bucket, CostByStage, SeriesName};

/// What the card draws of a window's figures.
pub(super) enum CostChart {
    /// Nothing in the window has a cost.
    Empty,
    Drawn(Drawn),
}

/// A chart with cost to draw.
pub(super) struct Drawn {
    /// In stack order, bottom first.
    pub(super) legend: Vec<LegendEntry>,
    /// The grid lines, `$0` first, the last at the scale's ceiling.
    pub(super) grid: Vec<DollarTick>,
    /// The labelled dates, oldest first.
    pub(super) dates: Vec<DateTick>,
    /// In stack order, bottom first.
    pub(super) bands: Vec<Band>,
    /// Oldest first.
    pub(super) buckets: Vec<BucketShown>,
}

/// A series in the legend, named as its band is.
pub(super) struct LegendEntry {
    pub(super) name: String,
    pub(super) color: SeriesColor,
}

/// A grid line across the plot, `y` percent down it, and its dollar label.
pub(super) struct DollarTick {
    pub(super) y: f64,
    pub(super) label: String,
}

/// A date along the bottom axis, `x` percent across, at the widths its
/// labels have room at.
pub(super) struct DateTick {
    pub(super) x: f64,
    pub(super) label: String,
    pub(super) shown: TickShown,
}

/// The widths of the plot a date tick shows at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TickShown {
    Always,
    /// Below Tailwind's `lg`.
    Compact,
    /// From Tailwind's `lg`.
    Expanded,
}

impl TickShown {
    /// Its classes, which hide it where it does not show.
    pub(super) fn class(self) -> &'static str {
        match self {
            TickShown::Always => "",
            TickShown::Compact => "lg:hidden",
            TickShown::Expanded => "hidden lg:inline",
        }
    }
}

/// A series's band, named as its legend entry is: its area, from the top of
/// the bands under it to its own top, and its top edge, each an SVG path in
/// a 100 by 100 box.
pub(super) struct Band {
    pub(super) name: String,
    pub(super) color: SeriesColor,
    pub(super) area: String,
    pub(super) edge: String,
}

/// A bucket of the plot: the span of it, `left` percent across and `width`
/// percent wide, that picks it, its crosshair `x` percent across, and its
/// popover on the side of the crosshair with more room.
pub(super) struct BucketShown {
    pub(super) index: usize,
    pub(super) left: f64,
    pub(super) width: f64,
    pub(super) x: f64,
    pub(super) side: Side,
    pub(super) popover: Popover,
}

/// The side of its crosshair a popover lies on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

impl Side {
    /// Where the box the popover is laid out in starts, in pixels across
    /// from its crosshair.
    pub(super) fn box_x(self) -> i64 {
        match self {
            Side::Left => -i64::from(POPOVER_WIDTH + POPOVER_GAP),
            Side::Right => i64::from(POPOVER_GAP),
        }
    }

    /// The class that puts the popover against the crosshair's side of its
    /// box.
    pub(super) fn justify(self) -> &'static str {
        match self {
            Side::Left => "justify-end",
            Side::Right => "justify-start",
        }
    }
}

/// A bucket's popover: its dates, its total and each series with cost in
/// it, the highest cost first.
pub(super) struct Popover {
    pub(super) date: String,
    pub(super) total: String,
    pub(super) rows: Vec<PopoverRow>,
}

pub(super) struct PopoverRow {
    pub(super) name: String,
    pub(super) color: SeriesColor,
    /// Such as `"$3.20"`.
    pub(super) cost: String,
    /// Of the bucket's total, to the nearest whole percent, such as `"42%"`.
    pub(super) share: String,
}

/// A series's colour: the palette's by its place in stack order, and
/// Other's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SeriesColor {
    Primary,
    Secondary,
    Amber,
    Rose,
    Sky,
    Violet,
    Emerald,
    Other,
}

impl SeriesColor {
    const PALETTE: [SeriesColor; 7] = [
        SeriesColor::Primary,
        SeriesColor::Secondary,
        SeriesColor::Amber,
        SeriesColor::Rose,
        SeriesColor::Sky,
        SeriesColor::Violet,
        SeriesColor::Emerald,
    ];

    /// The colour of the named series at `position` in stack order, from 0
    /// at the bottom.
    ///
    /// # Panics
    ///
    /// For a `position` past the seventh, which no named series has.
    pub(super) fn of(position: usize) -> SeriesColor {
        SeriesColor::PALETTE[position]
    }

    /// The class that makes it the current colour, which an SVG draws in.
    pub(super) fn text(self) -> &'static str {
        match self {
            SeriesColor::Primary => "text-primary",
            SeriesColor::Secondary => "text-secondary",
            SeriesColor::Amber => "text-amber-500",
            SeriesColor::Rose => "text-rose-500",
            SeriesColor::Sky => "text-sky-500",
            SeriesColor::Violet => "text-violet-500",
            SeriesColor::Emerald => "text-emerald-500",
            SeriesColor::Other => "text-base-content/40",
        }
    }

    /// The class that makes it the background, which a `status` dot shows.
    pub(super) fn background(self) -> &'static str {
        match self {
            SeriesColor::Primary => "bg-primary",
            SeriesColor::Secondary => "bg-secondary",
            SeriesColor::Amber => "bg-amber-500",
            SeriesColor::Rose => "bg-rose-500",
            SeriesColor::Sky => "bg-sky-500",
            SeriesColor::Violet => "bg-violet-500",
            SeriesColor::Emerald => "bg-emerald-500",
            SeriesColor::Other => "bg-base-content/40",
        }
    }
}

/// The width, in pixels, of the box a bucket's popover is laid out in, as
/// wide as the popover can be.
pub(super) const POPOVER_WIDTH: u32 = 280;

/// The height, in pixels, of the box a bucket's popover is laid out in, as
/// tall as the popover can be.
pub(super) const POPOVER_HEIGHT: u32 = 320;

/// How far, in pixels, a popover lies from its crosshair.
const POPOVER_GAP: u32 = 8;

/// The least width, in pixels, that the plot is drawn at below Tailwind's
/// `lg`, which date ticks are thinned for there.
const COMPACT_WIDTH: f64 = 220.0;

/// The least width, in pixels, that the plot is drawn at from Tailwind's
/// `lg`, which date ticks are thinned for there.
const EXPANDED_WIDTH: f64 = 560.0;

/// How wide a character of a date tick is at most, in pixels, in `text-xs`
/// with `tabular-nums`.
const CHARACTER_WIDTH: f64 = 7.0;

/// The least room, in pixels, between two date ticks' labels.
const LABEL_GAP: f64 = 10.0;

/// About how many grid intervals the dollar scale aims for.
const INTERVALS: f64 = 4.0;

/// The chart of `figures`, drawn on `today`, the current UTC day, whose
/// year a date of the same year leaves out.
pub(super) fn chart(figures: &CostByStage, today: NaiveDate) -> CostChart {
    if figures.series().is_empty() {
        return CostChart::Empty;
    }
    let colors: Vec<SeriesColor> = figures
        .series()
        .iter()
        .enumerate()
        .map(|(position, series)| match series.name() {
            SeriesName::Other => SeriesColor::Other,
            SeriesName::Stage(_) | SeriesName::Benchmarks => SeriesColor::of(position),
        })
        .collect();
    let count = figures.buckets().len();
    let totals: Vec<Money> = (0..count)
        .map(|bucket| {
            figures
                .series()
                .iter()
                .map(|series| series.costs()[bucket])
                .sum()
        })
        .collect();
    let largest_total = totals.iter().copied().max().unwrap_or(Money::ZERO);
    let (step, ceiling) = scale(f64::from(largest_total));
    #[expect(
        clippy::cast_precision_loss,
        reason = "the ceiling is a round number an f64 holds closely enough to draw"
    )]
    let ceiling_drawn = ceiling as f64;
    let y = |dollars: f64| 100.0 - dollars / ceiling_drawn * 100.0;
    let x = |bucket: usize| across(bucket, count);
    let grid = (0..=ceiling / step)
        .map(|interval| {
            let dollars = interval * step;
            #[expect(
                clippy::cast_precision_loss,
                reason = "a grid line's dollars are a round number an f64 holds closely enough to draw"
            )]
            let dollars_drawn = dollars as f64;
            DollarTick {
                y: y(dollars_drawn),
                label: dollar_label(dollars),
            }
        })
        .collect();
    let legend = figures
        .series()
        .iter()
        .zip(&colors)
        .map(|(series, &color)| LegendEntry {
            name: series.name().to_string(),
            color,
        })
        .collect();
    let mut under = vec![0.0_f64; count];
    let bands = figures
        .series()
        .iter()
        .zip(&colors)
        .map(|(series, &color)| {
            let top: Vec<f64> = under
                .iter()
                .zip(series.costs())
                .map(|(height, &cost)| height + f64::from(cost))
                .collect();
            let points = |heights: &[f64]| -> Vec<String> {
                heights
                    .iter()
                    .enumerate()
                    .map(|(bucket, &height)| format!("{:.2},{:.2}", x(bucket), y(height)))
                    .collect()
            };
            let edge = format!("M{}", points(&top).join("L"));
            let mut bottom = points(&under);
            bottom.reverse();
            let area = format!("{edge}L{}Z", bottom.join("L"));
            under = top;
            Band {
                name: series.name().to_string(),
                color,
                area,
                edge,
            }
        })
        .collect();
    let buckets = figures
        .buckets()
        .iter()
        .zip(&totals)
        .enumerate()
        .map(|(bucket, (&dates, &total))| {
            let left = if bucket == 0 {
                0.0
            } else {
                f64::midpoint(x(bucket - 1), x(bucket))
            };
            let right = if bucket + 1 == count {
                100.0
            } else {
                f64::midpoint(x(bucket), x(bucket + 1))
            };
            let rows = figures
                .series()
                .iter()
                .zip(&colors)
                .map(|(series, &color)| (series.costs()[bucket], series.name().to_string(), color));
            BucketShown {
                index: bucket,
                left,
                width: right - left,
                x: x(bucket),
                side: if x(bucket) > 50.0 {
                    Side::Left
                } else {
                    Side::Right
                },
                popover: popover(range_label(dates, today), total, rows),
            }
        })
        .collect();
    CostChart::Drawn(Drawn {
        legend,
        grid,
        dates: date_ticks(figures.buckets()),
        bands,
        buckets,
    })
}

/// How far across the plot bucket `bucket` of `count` lies, in percent: the
/// first at the left edge and the last at the right.
#[expect(
    clippy::cast_precision_loss,
    reason = "a window has at most 90 buckets"
)]
fn across(bucket: usize, count: usize) -> f64 {
    if count < 2 {
        50.0
    } else {
        bucket as f64 / (count - 1) as f64 * 100.0
    }
}

/// The dollar scale's step and its ceiling, in whole dollars, for a largest
/// bucket total of `largest` dollars: the step 1, 2 or 5 times a power of
/// 10 that gives about [`INTERVALS`] intervals, and the ceiling the least
/// multiple of it at or above `largest`, at least one step.
fn scale(largest: f64) -> (u64, u64) {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a step is a round number of dollars, which an f64 holds closely enough to compare"
    )]
    let enough = |step: u64| step == u64::MAX || step as f64 * INTERVALS >= largest;
    let mut power = 1_u64;
    let step = loop {
        if let Some(step) = [1, 2, 5]
            .into_iter()
            .map(|factor: u64| factor.saturating_mul(power))
            .find(|&step| enough(step))
        {
            break step;
        }
        power = power.saturating_mul(10);
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "`largest` is not negative, and a count of steps past `u64` saturates"
    )]
    let steps = (largest / step as f64).ceil().max(1.0) as u64;
    (step, step.saturating_mul(steps))
}

/// Whole dollars, grouped by thousands, such as `"$1,000"`.
fn dollar_label(dollars: u64) -> String {
    let digits = dollars.to_string();
    let mut grouped = String::new();
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("${grouped}")
}

/// The popover of a bucket of the dates `date`, whose series cost `total`,
/// of `series`, each series's cost in the bucket, name and colour.
fn popover(
    date: String,
    total: Money,
    series: impl Iterator<Item = (Money, String, SeriesColor)>,
) -> Popover {
    let mut rows: Vec<(Money, String, SeriesColor)> =
        series.filter(|(cost, _, _)| *cost > Money::ZERO).collect();
    rows.sort_by_cached_key(|(cost, name, _)| (Reverse(*cost), name.to_lowercase(), name.clone()));
    Popover {
        date,
        total: total.to_string(),
        rows: rows
            .into_iter()
            .map(|(cost, name, color)| PopoverRow {
                name,
                color,
                cost: cost.to_string(),
                share: format!(
                    "{:.0}%",
                    (f64::from(cost) / f64::from(total) * 100.0).round()
                ),
            })
            .collect(),
    }
}

/// `date` as `"Oct 9"`, or `"Oct 9, 2025"` where `with_year`.
fn day_label(date: NaiveDate, with_year: bool) -> String {
    let day = date.format("%b %-d");
    if with_year {
        format!("{day}, {}", date.year())
    } else {
        day.to_string()
    }
}

/// The dates of `bucket`: its day, or its range within a month, such as
/// `"Oct 9–15"`, or across months, such as `"Sep 29–Oct 5"`. A bucket with
/// a day of another year than `today`'s gives each of its days whole, with
/// its year, such as `"Dec 29, 2025–Jan 4, 2026"`.
fn range_label(bucket: Bucket, today: NaiveDate) -> String {
    let (first, last) = (bucket.first(), bucket.last());
    let with_year = first.year() != today.year() || last.year() != today.year();
    if first == last {
        day_label(first, with_year)
    } else if with_year {
        format!("{}–{}", day_label(first, true), day_label(last, true))
    } else if first.month() == last.month() {
        format!("{}–{}", day_label(first, false), last.day())
    } else {
        format!("{}–{}", day_label(first, false), day_label(last, false))
    }
}

/// The date ticks of `buckets`, each the first day of its bucket, thinned
/// at each width so that no two labels overlap, and so that today's bucket
/// always has its label.
fn date_ticks(buckets: &[Bucket]) -> Vec<DateTick> {
    let labels: Vec<String> = buckets
        .iter()
        .map(|bucket| day_label(bucket.first(), false))
        .collect();
    let widest = labels
        .iter()
        .map(|label| label.chars().count())
        .max()
        .unwrap_or(0);
    #[expect(
        clippy::cast_precision_loss,
        reason = "a label is a few characters long"
    )]
    let room = widest as f64 * CHARACTER_WIDTH + LABEL_GAP;
    let count = buckets.len();
    let every = |width: f64| -> usize {
        if count < 2 {
            return 1;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a window has at most 90 buckets"
        )]
        let spacing = width / (count - 1) as f64;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the ratio is positive and small"
        )]
        let labels_apart = (room / spacing).ceil() as usize;
        labels_apart.max(1)
    };
    let (compact, expanded) = (every(COMPACT_WIDTH), every(EXPANDED_WIDTH));
    labels
        .into_iter()
        .enumerate()
        .filter_map(|(bucket, label)| {
            let from_today = count - 1 - bucket;
            let shown = match (
                from_today.is_multiple_of(compact),
                from_today.is_multiple_of(expanded),
            ) {
                (true, true) => TickShown::Always,
                (true, false) => TickShown::Compact,
                (false, true) => TickShown::Expanded,
                (false, false) => return None,
            };
            Some(DateTick {
                x: across(bucket, count),
                label,
                shown,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
