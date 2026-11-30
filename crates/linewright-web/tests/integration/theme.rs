//! The themes (`docs/specs/design_system.md`, Colour), as
//! `styles/linewright.css` sets them, from which `scripts/fix css` builds
//! the stylesheet that the web UI serves.

use linewright_core::testing::repository;

/// The file at `path` from the root of the repository.
///
/// # Panics
///
/// If it can't be read, naming the path.
fn repo_file(path: &str) -> String {
    let path = repository().join(path);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

const STYLES: &str = "styles/linewright.css";

/// `docs/specs/design_system.md`, Colour, The colours drawn: the web UI draws
/// in no colour but daisyUI's, so the stylesheet sets no colour but in its
/// themes.
#[test_log::test]
fn the_stylesheet_sets_no_colour_but_in_its_themes() {
    let stylesheet = repo_file(STYLES);
    let mut parts = stylesheet.split("@plugin \"./daisyui-theme.mjs\" {");
    let outside_the_themes: String = parts
        .next()
        .into_iter()
        .chain(parts.map(|theme| theme.split_once('}').map_or("", |(_, after)| after)))
        .collect();

    assert!(
        !outside_the_themes.contains("--color-"),
        "{outside_the_themes}"
    );
}

/// `docs/specs/design_system.md`, Colour, The colours drawn: a fill is drawn
/// only behind its content colour, so the stylesheet colours no text, outline,
/// border or ring in one.
#[test_log::test]
fn the_stylesheet_colours_nothing_in_a_fill_but_its_background() {
    const FILLS: [&str; 8] = [
        "primary",
        "secondary",
        "accent",
        "neutral",
        "info",
        "success",
        "warning",
        "error",
    ];
    let stylesheet = repo_file(STYLES);
    let coloured: Vec<&str> = stylesheet
        .split_whitespace()
        .map(|class| class.trim_end_matches(';'))
        .filter(|class| {
            let utility = class.rsplit(':').next().unwrap_or(class);
            [
                "text-",
                "outline-",
                "border-",
                "ring-",
                "decoration-",
                "fill-",
                "stroke-",
            ]
            .iter()
            .filter_map(|prefix| utility.strip_prefix(prefix))
            .any(|colour| {
                FILLS
                    .iter()
                    .any(|fill| colour.split('/').next() == Some(*fill))
            })
        })
        .collect();

    assert!(coloured.is_empty(), "{coloured:?}");
}

/// `docs/specs/components.md`, Inline code: `font-mono` at
/// `text-[0.9em]`, on `bg-base-content/10`, with `rounded-sm` corners and a
/// padding of `px-1`.
#[test_log::test]
fn inline_code_is_drawn_as_the_spec_gives_it() {
    let stylesheet = repo_file(STYLES);
    let rule = stylesheet
        .split("  code {")
        .nth(1)
        .and_then(|rest| rest.split('}').next())
        .expect("a rule for code");
    let mut classes: Vec<&str> = rule
        .trim()
        .strip_prefix("@apply")
        .expect("the rule applies classes")
        .trim_end_matches(';')
        .split_whitespace()
        .collect();
    classes.sort_unstable();

    assert_eq!(
        classes,
        [
            "bg-base-content/10",
            "font-mono",
            "px-1",
            "rounded-sm",
            "text-[0.9em]"
        ]
    );
}
