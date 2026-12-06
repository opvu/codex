//! Shared TUI colors and semantic styles, including the picker and transcript accent.
//! Informative accents meet minimum contrast on known backgrounds and supported palettes.

mod contrast;

use crate::color::blend;
use crate::color::is_light;
use crate::color::perceptual_distance;
use crate::terminal_palette::StdoutColorLevel;
use crate::terminal_palette::best_color;
use crate::terminal_palette::default_bg;
use crate::terminal_palette::default_bg_or_fallback;
use crate::terminal_palette::default_fg;
use crate::terminal_palette::effective_stdout_color_level;
// 只有旧回退函数用到这个导入，因此导入和函数一样只在测试构建里启用。
#[cfg(test)]
use crate::terminal_palette::indexed_color;
use crate::terminal_palette::rgb_color;
use crate::terminal_palette::stdout_color_level;
use ratatui::style::Color;
use ratatui::style::Modifier;
use ratatui::style::Style;

const LIGHT_BG_ACCENT_RGB: (u8, u8, u8) = (28, 100, 200);

/// ChatGPT Blue 100 (#A4CDFB), used for selection fills on light backgrounds.
pub(crate) const CHATGPT_BLUE_100: (u8, u8, u8) = (164, 205, 251);

/// ChatGPT Blue 200 (#63A8F8).
pub(crate) const CHATGPT_BLUE_200: (u8, u8, u8) = (99, 168, 248);

/// Shared accent for picker selection backgrounds and transcript foreground emphasis.
pub(crate) const UI_ACCENT: (u8, u8, u8) = CHATGPT_BLUE_200;

/// The result marker inherits the row fill, including the reverse-video selection fallback.
pub(crate) fn task_marker(unread: bool, row: Style) -> ratatui::text::Span<'static> {
    let (symbol, rgb, ansi) = if unread {
        ("●", (0x3b, 0x82, 0xf6), Color::Blue)
    } else {
        ("○", (128, 128, 128), Color::DarkGray)
    };
    let color = match effective_stdout_color_level() {
        StdoutColorLevel::Ansi16 => ansi,
        StdoutColorLevel::Ansi256 => best_color(rgb),
        StdoutColorLevel::TrueColor | StdoutColorLevel::Unknown => rgb_color(rgb),
    };
    // In reverse video the terminal paints glyphs with the background color.
    let style = if row.add_modifier.contains(Modifier::REVERSED) {
        row.bg(color)
    } else {
        row.fg(color)
    };
    ratatui::text::Span::styled(symbol, style)
}

#[derive(Clone, Copy)]
pub(crate) enum StatusTone {
    Success,
    Attention,
    Failure,
}

/// Semantic status colors that preserve the terminal's configured palette.
pub(crate) fn status_style(tone: StatusTone) -> Style {
    status_style_for(tone, default_bg(), effective_stdout_color_level())
}

fn status_style_for(
    tone: StatusTone,
    terminal_bg: Option<(u8, u8, u8)>,
    color_level: StdoutColorLevel,
) -> Style {
    let light = terminal_bg.is_some_and(is_light);
    let color = match (tone, color_level) {
        (_, StdoutColorLevel::Unknown) => Color::Reset,
        (StatusTone::Success, _) => Color::Green,
        (StatusTone::Failure, _) => Color::Red,
        // Yellow can disappear on light themes; use it only with a known dark background.
        (StatusTone::Attention, _) if light || terminal_bg.is_none() => Color::Reset,
        (StatusTone::Attention, _) => Color::Yellow,
    };
    Style::default().fg(color).bold()
}
// Decorative table rules should remain visible without competing with cell content.
const TABLE_SEPARATOR_FG_ALPHA: f32 = 0.20;

pub fn user_message_style() -> Style {
    // Composer 从这里取 Ratatui 的 Style。default_bg_or_fallback() 一定给出 RGB；
    // Some(rgb) 只是把元组包装成 user_message_style_for() 接收的 Option，不是在做第二次回退。
    // 这个样式函数从底色算出填充色，只设置背景，不改变输入框原有的混色比例。
    user_message_style_for(Some(default_bg_or_fallback()))
}

/// Blend the floating HUD slightly away from the terminal background in either theme.
const SHORTCUT_HUD_TINT: f32 = 0.052;

pub(crate) fn shortcut_hud_style() -> Style {
    default_bg().map_or_else(Style::default, |bg| {
        let shade = if is_light(bg) { 0 } else { 255 };
        Style::default().bg(best_color(blend(
            (shade, shade, shade),
            bg,
            SHORTCUT_HUD_TINT,
        )))
    })
}

/// Submitted prompts use a lighter fill than the editable composer in either theme.
pub(crate) fn history_prompt_style() -> Style {
    // 历史消息和输入框共用终端底色，但保留各自的混色比例。
    // 探测失败时只替换混色用的底色，不再为历史消息单独写死一对前景色和背景色。
    let background = default_bg_or_fallback();
    // is_light() 判断 RGB 的加权亮度是否大于 128。浅底混入 2% 黑色，深底混入 16% 白色。
    // 这里的 foreground 是混入的颜色，不是消息文字的前景色；alpha 是混入的比例。
    let (foreground, alpha) = if is_light(background) {
        ((0, 0, 0), 0.02)
    } else {
        ((255, 255, 255), 0.16)
    };
    // blend() 对 RGB 每个分量做「混入色 * alpha + 底色 * (1 - alpha)」，并截断为 u8。
    // best_color() 再把目标 RGB 转为终端能使用的颜色。Style::default() 不预设颜色，
    // .bg() 只给背景赋值，不给消息文字指定前景色。
    Style::default().bg(best_color(blend(foreground, background, alpha)))
}

// These grays are exact entries in the xterm extended palette and have 8.4:1 contrast.
// On terminals with only theme-defined colors, use the terminal's own foreground and background.
// 保留上游的旧实现供原对比度测试使用。测试构建以外不编译它，运行时也不会走这个分支。
// 真彩色和 ANSI 256 分别用 RGB 和固定调色板索引表示同一对颜色；其余色深不指定样式。
#[cfg(test)]
fn history_prompt_fallback(level: StdoutColorLevel) -> Style {
    // level 表示终端的色深。rgb_color() 把元组包装成 RGB 色；indexed_color() 把色号包装成索引色。
    // 本函数直接用 .fg() 和 .bg() 指定文字 #eeeeee、底色 #444444，不混色也不调用 best_color()。
    match level {
        StdoutColorLevel::TrueColor => Style::default()
            .fg(rgb_color((238, 238, 238)))
            .bg(rgb_color((68, 68, 68))),
        StdoutColorLevel::Ansi256 => Style::default()
            .fg(indexed_color(/*index*/ 255))
            .bg(indexed_color(/*index*/ 238)),
        StdoutColorLevel::Ansi16 | StdoutColorLevel::Unknown => Style::default(),
    }
}

pub fn proposed_plan_style() -> Style {
    proposed_plan_style_for(default_bg())
}

/// Returns a low-contrast rule style for separators within markdown tables.
pub(crate) fn table_separator_style() -> Style {
    table_separator_style_for(default_fg(), default_bg(), stdout_color_level())
}

/// Returns the shared accent style for active or selected TUI controls.
pub(crate) fn accent_style() -> Style {
    if matches!(
        effective_stdout_color_level(),
        StdoutColorLevel::TrueColor | StdoutColorLevel::Ansi256
    ) && let Some(mut style) =
        crate::render::highlight::foreground_style_for_scopes(&["codex.accent"])
    {
        if let Some(Color::Rgb(r, g, b)) = style.fg {
            style = style.fg(best_color((r, g, b)));
        }
        return style.bold();
    }
    accent_style_for(default_bg())
}

/// Returns the foreground accent without imposing bold or dim text modifiers.
pub(crate) fn accent_color() -> Color {
    accent_color_for(default_bg())
}

/// Resolve emphasis against the fill actually painted behind it.
pub(crate) fn accent_color_on(background: Option<Color>) -> Color {
    accent_color_for(background_rgb(background))
}

/// Use the terminal foreground when the control is already close to the hover accent.
pub(crate) fn hover_foreground(foreground: Color, background: Color) -> Option<Color> {
    let background = Some(background);
    let accent = accent_color_on(background);
    if accent == Color::Reset {
        return None;
    }
    let near_accent = explicit_rgb(foreground)
        .zip(explicit_rgb(accent))
        .is_some_and(|(foreground, accent)| perceptual_distance(foreground, accent) < 20.0);
    Some(if foreground == accent || near_accent {
        readable_color_on(Color::Reset, background)
    } else {
        accent
    })
}

pub(crate) fn background_rgb(background: Option<Color>) -> Option<(u8, u8, u8)> {
    match background {
        None | Some(Color::Reset) => default_bg(),
        Some(color) => explicit_rgb(color),
    }
}

pub(crate) fn explicit_rgb(color: Color) -> Option<(u8, u8, u8)> {
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(index) if index >= 16 => {
            Some(crate::terminal_palette::XTERM_COLORS[usize::from(index)])
        }
        _ => None,
    }
}

/// Keep theme-derived text readable on its painted surface, preserving terminal-owned ANSI colors.
pub(crate) fn readable_color_on(preferred: Color, background: Option<Color>) -> Color {
    let preferred = match preferred {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(index) if index >= 16 => {
            Some(crate::terminal_palette::XTERM_COLORS[usize::from(index)])
        }
        Color::Reset => default_fg(),
        _ => return preferred,
    };
    preferred.map_or(Color::Reset, |preferred| {
        contrast::foreground(
            preferred,
            background_rgb(background),
            effective_stdout_color_level(),
        )
    })
}

/// Secondary text uses a measured foreground instead of terminal-dependent dimming.
pub(crate) fn secondary_text_style() -> Style {
    let preferred = default_fg()
        .zip(default_bg())
        .map_or(Color::Reset, |(fg, bg)| {
            rgb_color(blend(fg, bg, /*alpha*/ 0.6))
        });
    Style::default()
        .fg(readable_color_on(preferred, /*background*/ None))
        .not_dim()
        .not_bold()
}

/// Bring a focusable surface closer to the terminal background while keeping its text readable.
pub(crate) fn quiet_workspace_style() -> Style {
    let base = Style::default().not_bold().not_reversed().not_underlined();
    let Some(bg) = default_bg() else {
        return base.fg(Color::Reset).bg(Color::Reset).dim();
    };
    let fill = best_color(blend(user_message_bg_rgb(bg), bg, /*alpha*/ 0.40));
    let foreground = default_fg().map_or(Color::Reset, |fg| {
        best_color(blend(fg, bg, /*alpha*/ 0.66))
    });
    base.bg(fill).fg(readable_color_on(foreground, Some(fill)))
}

pub(crate) fn selection_style() -> Style {
    contrast::selection_style(default_bg(), effective_stdout_color_level())
}

/// Strengthen a control's fill using the terminal's surface tint and readable foreground.
pub(crate) fn hover_style(style: Style) -> Style {
    let (Some(terminal_bg), Some(surface)) = (default_bg(), background_rgb(style.bg)) else {
        return style.underlined();
    };
    let fill = best_color(shade_rgb(shade_rgb(surface, terminal_bg), terminal_bg));
    if fill == Color::Reset || Some(fill) == style.bg {
        return style.underlined();
    }
    style.bg(fill).fg(readable_color_on(
        style.fg.unwrap_or(Color::Reset),
        Some(fill),
    ))
}

/// Resolve emphasis on the shaded prompt surface, including its quantized background.
#[allow(dead_code, reason = "Used by later layers of the TUI refresh stack.")]
pub(crate) fn user_message_accent_color() -> Color {
    user_message_accent_color_for(default_bg(), effective_stdout_color_level())
}

#[allow(dead_code, reason = "Used by later layers of the TUI refresh stack.")]
fn user_message_accent_color_for(
    background: Option<(u8, u8, u8)>,
    level: StdoutColorLevel,
) -> Color {
    let preferred = if background.is_some_and(is_light) {
        LIGHT_BG_ACCENT_RGB
    } else {
        UI_ACCENT
    };
    let surface = background.and_then(|background| {
        match crate::terminal_palette::best_color_for_level(user_message_bg_rgb(background), level)
        {
            Color::Rgb(r, g, b) => Some((r, g, b)),
            Color::Indexed(index) => {
                Some(crate::terminal_palette::XTERM_COLORS[usize::from(index)])
            }
            _ => None,
        }
    });
    contrast::foreground(preferred, surface, level)
}

/// Muted amber keeps the passive warning count visible without looking like an error.
pub(crate) fn warning_notice_style() -> Style {
    warning_notice_style_for(default_bg(), effective_stdout_color_level())
}

fn warning_notice_style_for(background: Option<(u8, u8, u8)>, level: StdoutColorLevel) -> Style {
    let preferred = if background.is_some_and(is_light) {
        (139, 98, 20)
    } else {
        (196, 167, 103)
    };
    Style::default()
        .fg(contrast::foreground(preferred, background, level))
        .remove_modifier(ratatui::style::Modifier::DIM)
}

pub(crate) fn footer_hint_label_style() -> Style {
    secondary_text_style()
}

/// Returns the style for a user-authored message using the provided terminal background.
/// `Some(bg)` 会把终端底色交给 `user_message_bg()` 计算填充色；`None` 则不设置背景样式。
/// 输入框现在总是传入 `Some`，但这里仍保留接收 `None` 的原有接口。
pub fn user_message_style_for(terminal_bg: Option<(u8, u8, u8)>) -> Style {
    match terminal_bg {
        Some(bg) => Style::default().bg(user_message_bg(bg)),
        None => Style::default(),
    }
}

pub fn proposed_plan_style_for(terminal_bg: Option<(u8, u8, u8)>) -> Style {
    match terminal_bg {
        Some(bg) => Style::default().bg(proposed_plan_bg(bg)),
        None => Style::default(),
    }
}

/// Returns the shared accent style for the provided terminal background.
pub(crate) fn accent_style_for(terminal_bg: Option<(u8, u8, u8)>) -> Style {
    Style::default().fg(accent_color_for(terminal_bg)).bold()
}

fn accent_color_for(terminal_bg: Option<(u8, u8, u8)>) -> Color {
    let preferred = if terminal_bg.is_some_and(is_light) {
        LIGHT_BG_ACCENT_RGB
    } else {
        UI_ACCENT
    };
    contrast::foreground(preferred, terminal_bg, effective_stdout_color_level())
}

fn table_separator_style_for(
    terminal_fg: Option<(u8, u8, u8)>,
    terminal_bg: Option<(u8, u8, u8)>,
    color_level: StdoutColorLevel,
) -> Style {
    let (Some(fg), Some(bg)) = (terminal_fg, terminal_bg) else {
        return Style::default().dim();
    };
    let separator_rgb = blend(fg, bg, TABLE_SEPARATOR_FG_ALPHA);
    match color_level {
        StdoutColorLevel::TrueColor => Style::default().fg(rgb_color(separator_rgb)),
        StdoutColorLevel::Ansi256 => Style::default().fg(best_color(separator_rgb)),
        StdoutColorLevel::Ansi16 | StdoutColorLevel::Unknown => Style::default().dim(),
    }
}

#[allow(clippy::disallowed_methods)]
pub fn user_message_bg(terminal_bg: (u8, u8, u8)) -> Color {
    // user_message_bg_rgb() 只计算目标 RGB；best_color() 再按当前色深转换为可渲染的 Color。
    best_color(user_message_bg_rgb(terminal_bg))
}

pub(crate) fn user_message_bg_rgb(terminal_bg: (u8, u8, u8)) -> (u8, u8, u8) {
    // 输入框直接在终端底色上混色，因此待调整的底色和用于判断亮度的颜色是同一个值。
    shade_rgb(terminal_bg, terminal_bg)
}

fn shade_rgb(surface: (u8, u8, u8), terminal_bg: (u8, u8, u8)) -> (u8, u8, u8) {
    // surface 是要调整的颜色，terminal_bg 只用来决定往亮处还是暗处调。
    // 浅色终端混入 4% 黑色，深色终端混入 12% 白色；blend() 返回混合后的三个 RGB 分量。
    let (top, alpha) = if is_light(terminal_bg) {
        ((0, 0, 0), 0.04)
    } else {
        ((255, 255, 255), 0.12)
    };
    blend(top, surface, alpha)
}

#[allow(clippy::disallowed_methods)]
pub fn proposed_plan_bg(terminal_bg: (u8, u8, u8)) -> Color {
    user_message_bg(terminal_bg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn prompt_styles_use_fixed_background_when_probe_fails() {
        // with_test_palette() 在当前测试线程内覆盖调色板，执行 || { ... } 闭包后恢复原值。
        // None 模拟终端未返回调色板；这项覆盖也让 best_color() 使用真彩色，无需依赖真实终端。
        // #181818 走深色分支，输入框和历史消息分别混成 #333333 和 #3c3c3c。
        // assert_eq! 比较完整的 Style，所以也能发现不小心给文字设置前景色的回归。
        crate::terminal_palette::with_test_palette(None, || {
            assert_eq!(
                user_message_style(),
                Style::default().bg(rgb_color((51, 51, 51)))
            );
            assert_eq!(
                history_prompt_style(),
                Style::default().bg(rgb_color((60, 60, 60)))
            );
        });
    }

    #[test]
    fn prompt_styles_preserve_detected_background() {
        // 每组依次是模拟探测到的终端底色、预期的输入框填充色、预期的历史消息填充色。
        // Some(DefaultColors { fg: None, bg }) 表示有底色、无前景色；用纯黑和纯白覆盖深浅分支。
        for (background, composer, history) in [
            ((0, 0, 0), (30, 30, 30), (40, 40, 40)),
            ((255, 255, 255), (244, 244, 244), (249, 249, 249)),
        ] {
            crate::terminal_palette::with_test_palette(
                Some(crate::terminal_palette::DefaultColors {
                    fg: None,
                    bg: background,
                }),
                || {
                    assert_eq!(
                        user_message_style(),
                        Style::default().bg(rgb_color(composer))
                    );
                    assert_eq!(
                        history_prompt_style(),
                        Style::default().bg(rgb_color(history))
                    );
                },
            );
        }
    }

    #[test]
    fn status_colors_preserve_light_terminal_themes() {
        for level in [StdoutColorLevel::TrueColor, StdoutColorLevel::Ansi256] {
            for bg in [(255, 255, 255), (130, 130, 130), (220, 210, 180)] {
                for (tone, color) in [
                    (StatusTone::Success, Color::Green),
                    (StatusTone::Attention, Color::Reset),
                    (StatusTone::Failure, Color::Red),
                ] {
                    assert_eq!(
                        status_style_for(tone, Some(bg), level),
                        Style::default().fg(color).bold(),
                    );
                }
            }
            for bg in [(0, 0, 0), (0, 218, 0)] {
                assert_eq!(
                    status_style_for(StatusTone::Attention, Some(bg), level),
                    Style::default().fg(Color::Yellow).bold(),
                );
            }
            assert_eq!(
                status_style_for(StatusTone::Attention, /*terminal_bg*/ None, level),
                Style::default().fg(Color::Reset).bold(),
            );
        }
    }

    #[test]
    fn status_colors_preserve_ansi16_and_no_color_fallbacks() {
        for (tone, light, dark) in [
            (StatusTone::Success, Color::Green, Color::Green),
            (StatusTone::Attention, Color::Reset, Color::Yellow),
            (StatusTone::Failure, Color::Red, Color::Red),
        ] {
            for (bg, expected) in [((255, 255, 255), light), ((0, 0, 0), dark)] {
                assert_eq!(
                    status_style_for(tone, Some(bg), StdoutColorLevel::Ansi16),
                    Style::default().fg(expected).bold()
                );
                assert_eq!(
                    status_style_for(tone, Some(bg), StdoutColorLevel::Unknown),
                    Style::default().fg(Color::Reset).bold()
                );
            }
        }
    }

    #[test]
    fn theme_accents_respect_terminal_color_depth() {
        const CHILD: &str = "CODEX_ACCENT_COLOR_TEST_CHILD";
        let Ok(level) = std::env::var(CHILD) else {
            for level in ["0", "1", "2", "3"] {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "style::tests::theme_accents_respect_terminal_color_depth",
                    ])
                    .env(CHILD, level)
                    .env("FORCE_COLOR", level)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "level {level}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            return;
        };
        let theme =
            crate::render::highlight::resolve_theme_by_name("ada", /*codex_home*/ None).unwrap();
        crate::render::highlight::set_syntax_theme(theme);
        let (expected_level, expected_foreground) = match level.as_str() {
            "3" => (StdoutColorLevel::TrueColor, rgb_color((95, 175, 255))),
            "2" => (
                StdoutColorLevel::Ansi256,
                crate::terminal_palette::indexed_color(/*index*/ 75),
            ),
            "1" => (StdoutColorLevel::Ansi16, Color::Reset),
            "0" => (StdoutColorLevel::Unknown, Color::Reset),
            _ => unreachable!(),
        };
        assert_eq!(effective_stdout_color_level(), expected_level);
        crate::terminal_palette::set_default_colors_from_startup_probe(/*colors*/ None);
        // Preserve configured theme accents when the terminal can represent their palette.
        assert_eq!(
            accent_style(),
            Style::default().fg(expected_foreground).bold()
        );
        assert_eq!(
            readable_color_on(rgb_color((95, 175, 255)), /*background*/ None),
            expected_foreground,
        );
        // An explicit surface exercises the real child-process depth without the truecolor
        // override used by widget palette fixtures.
        assert_eq!(
            readable_color_on(rgb_color((95, 175, 255)), Some(rgb_color((24, 24, 24)))),
            expected_foreground,
        );
    }

    #[test]
    fn table_separator_blends_toward_dark_background() {
        let style = table_separator_style_for(
            Some((255, 255, 255)),
            Some((0, 0, 0)),
            StdoutColorLevel::TrueColor,
        );

        assert_eq!(style.fg, Some(rgb_color((51, 51, 51))));
    }

    #[test]
    fn table_separator_blends_toward_light_background() {
        let style = table_separator_style_for(
            Some((0, 0, 0)),
            Some((255, 255, 255)),
            StdoutColorLevel::TrueColor,
        );

        assert_eq!(style.fg, Some(rgb_color((204, 204, 204))));
    }

    #[test]
    fn table_separator_dims_when_palette_aware_color_is_unavailable() {
        let expected = Style::default().dim();

        assert_eq!(
            table_separator_style_for(
                Some((255, 255, 255)),
                Some((0, 0, 0)),
                StdoutColorLevel::Ansi16,
            ),
            expected
        );
        assert_eq!(
            table_separator_style_for(
                /*terminal_fg*/ None,
                Some((0, 0, 0)),
                StdoutColorLevel::TrueColor,
            ),
            expected
        );
    }
}
