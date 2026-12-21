//! Styles that suit the terminal's background. Dimmed text is faint on a light background, so
//! secondary text there is a mid grey instead, and finished lines fade towards the background.

use std::sync::OnceLock;

use console::Style;
use terminal_colorsaurus::{QueryOptions, ThemeMode, theme_mode};

/// The 256-colour grey of secondary text on a light background: about 5:1 contrast on white.
const GREY_ON_LIGHT: u8 = 242;

/// Whether the terminal's background is light: asked once, when something is styled for a
/// terminal; dark when it does not answer.
pub(crate) fn light() -> bool {
    static LIGHT: OnceLock<bool> = OnceLock::new();
    *LIGHT.get_or_init(|| {
        let styled = console::colors_enabled() || console::colors_enabled_stderr();
        !cfg!(test) && styled && matches!(theme_mode(QueryOptions::default()), Ok(ThemeMode::Light))
    })
}

/// Whether the terminal shows the 256-colour greys.
pub(crate) fn greys() -> bool {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    matches!(var("COLORTERM").as_str(), "truecolor" | "24bit") || var("TERM").contains("256")
}

/// Secondary text: dimmed, or on a light background a mid grey (plain without 256 colours).
pub(crate) fn muted() -> Style {
    match (light(), greys()) {
        (false, _) => Style::new().dim(),
        (true, true) => Style::new().color256(GREY_ON_LIGHT),
        (true, false) => Style::new(),
    }
}

/// The 256-colour grey of a line `fade` (0 to 1) of the way from secondary text to the background.
pub(crate) fn fading_grey(fade: f64) -> u8 {
    ramp(light(), fade)
}

/// From a grey readable on the background (light grey on dark, mid grey on light) to one close to
/// the background (dark grey, white).
fn ramp(light: bool, fade: f64) -> u8 {
    let step = |span: f64| (fade.clamp(0.0, 1.0) * span).round() as u8;
    if light {
        GREY_ON_LIGHT + step(13.0)
    } else {
        252 - step(16.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fading_line_moves_towards_the_background() {
        assert_eq!((ramp(false, 0.0), ramp(false, 0.5), ramp(false, 1.0)), (252, 244, 236), "dark");
        assert_eq!((ramp(true, 0.0), ramp(true, 1.0)), (GREY_ON_LIGHT, 255), "light: to white");
        assert_eq!(ramp(true, 2.0), 255, "clamped");
    }
}
