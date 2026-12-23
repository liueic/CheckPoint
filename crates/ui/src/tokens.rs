use checkpoint_core::ThemePreference;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::{Anchor, App, Global, Hsla, Window, WindowAppearance, px, rgb};

// Layout sizing constants (in rem) shared across the Checkpoint shell and views.
pub const SIDEBAR_MIN_REM: f32 = 13.0;
pub const SIDEBAR_MAX_REM: f32 = 24.0;
pub const DRAWER_MIN_REM: f32 = 18.75;
pub const DRAWER_MAX_REM: f32 = 35.0;
pub const CANVAS_MAX_W_REM: f32 = 52.0;
pub const DIALOG_SM_REM: f32 = 28.0;
pub const DIALOG_MD_REM: f32 = 38.0;

#[inline]
fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Semantic color roles derived from Checkpoint's Apple Cobalt light/dark palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CheckpointThemeTokens {
    pub citation_bg: Hsla,
    pub citation_border: Hsla,
    pub citation_highlight_bg: Hsla,
    pub citation_highlight_border: Hsla,
    pub selected_option_bg: Hsla,
    pub drop_zone_bg: Hsla,
    pub drop_zone_border: Hsla,
    pub subtle_surface: Hsla,
    pub cobalt_text: Hsla,
}

impl Global for CheckpointThemeTokens {}

impl CheckpointThemeTokens {
    /// Computes semantic tokens for the specified light or dark theme mode.
    pub fn for_mode(mode: ThemeMode) -> Self {
        if mode.is_dark() {
            let cobalt = hex(0x4C6EF5);
            let cobalt_bright = hex(0x748FFC);
            Self {
                citation_bg: cobalt.alpha(0.16),
                citation_border: cobalt_bright.alpha(0.32),
                citation_highlight_bg: cobalt.alpha(0.18),
                citation_highlight_border: cobalt_bright,
                selected_option_bg: cobalt.alpha(0.18),
                drop_zone_bg: cobalt.alpha(0.14),
                drop_zone_border: cobalt_bright.alpha(0.75),
                subtle_surface: hex(0x161920),
                cobalt_text: cobalt_bright,
            }
        } else {
            let cobalt = hex(0x3B5BDB);
            Self {
                citation_bg: cobalt.alpha(0.08),
                citation_border: cobalt.alpha(0.24),
                citation_highlight_bg: cobalt.alpha(0.10),
                citation_highlight_border: cobalt,
                selected_option_bg: cobalt.alpha(0.09),
                drop_zone_bg: cobalt.alpha(0.07),
                drop_zone_border: cobalt.alpha(0.65),
                subtle_surface: hex(0xF7F8FA),
                cobalt_text: cobalt,
            }
        }
    }

    /// Reads the active tokens from GPUI globals, falling back cleanly if uninitialized.
    pub fn global(cx: &App) -> Self {
        cx.try_global::<Self>()
            .copied()
            .unwrap_or_else(|| Self::for_mode(cx.theme().mode))
    }
}

/// Converts a persisted [`ThemePreference`] into an optional explicit [`ThemeMode`].
pub fn theme_mode_from_preference(pref: ThemePreference) -> Option<ThemeMode> {
    match pref {
        ThemePreference::System => None,
        ThemePreference::Light => Some(ThemeMode::Light),
        ThemePreference::Dark => Some(ThemeMode::Dark),
    }
}

/// Resolves an optional explicit `ThemeMode` against the current OS window appearance.
pub fn resolve_theme_mode(mode: Option<ThemeMode>, appearance: WindowAppearance) -> ThemeMode {
    match mode {
        Some(explicit) => explicit,
        None => match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
        },
    }
}

/// Convenience wrapper applying Checkpoint's theme directly from a [`ThemePreference`].
pub fn apply_checkpoint_theme_preference(
    pref: ThemePreference,
    font_size: f32,
    window: &mut Window,
    cx: &mut App,
) {
    apply_checkpoint_theme(theme_mode_from_preference(pref), font_size, window, cx);
}

/// Applies Checkpoint's Apple Cobalt theme, font scale, notification anchor, and semantic tokens.
///
/// When `mode` is `None`, follows `window.appearance()`. Only invokes `Theme::change` when the
/// resolved `ThemeMode` actually differs from the active theme mode to avoid unnecessary flashes.
pub fn apply_checkpoint_theme(
    mode: Option<ThemeMode>,
    font_size: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let target_mode = resolve_theme_mode(mode, window.appearance());
    if cx.theme().mode != target_mode {
        Theme::change(target_mode, Some(window), cx);
    }

    let clamped_font_size = font_size.clamp(12.0, 26.0);
    let tokens = CheckpointThemeTokens::for_mode(target_mode);

    Theme::update(cx, |theme| {
        if target_mode.is_dark() {
            // Dark mode: Apple Cobalt #4C6EF5 primary with #FFFFFF text (4.63:1 WCAG AA),
            // #748FFC for legible cobalt links/badges on #111318 charcoal (~6.7:1).
            let primary = hex(0x4C6EF5);
            let primary_hover = hex(0x5C7CFA);
            let primary_active = hex(0x3B5BDB);
            let primary_fg = hex(0xFFFFFF);
            let cobalt_text = hex(0x748FFC);
            let bg = hex(0x111318);
            let sidebar = hex(0x161920);
            let hairline = hex(0x2A2F3A);

            theme.background = bg;
            theme.title_bar = bg;
            theme.title_bar_border = hairline;
            theme.sidebar = sidebar;
            theme.sidebar_border = hairline;
            theme.status_bar = sidebar;
            theme.status_bar_border = hairline;
            theme.border = hairline;
            theme.input = hairline;

            theme.primary = primary;
            theme.primary_hover = primary_hover;
            theme.primary_active = primary_active;
            theme.primary_foreground = primary_fg;

            theme.button_primary = primary;
            theme.button_primary_hover = primary_hover;
            theme.button_primary_active = primary_active;
            theme.button_primary_foreground = primary_fg;

            theme.sidebar_primary = primary;
            theme.sidebar_primary_foreground = primary_fg;

            theme.link = cobalt_text;
            theme.link_hover = hex(0x91A7FF);
            theme.link_active = primary_hover;
            theme.ring = cobalt_text;
            theme.progress_bar = primary;
            theme.list_active_border = cobalt_text;
            theme.drag_border = cobalt_text;
            theme.drop_target = tokens.drop_zone_bg;
        } else {
            // Light mode: Apple Cobalt #3B5BDB primary with #FFFFFF text (~6.2:1 WCAG AA),
            // crisp white #FFFFFF canvas, whisper-light #F7F8FA sidebar, #E5E7EB hairlines.
            let primary = hex(0x3B5BDB);
            let primary_hover = hex(0x364FC7);
            let primary_active = hex(0x2B43B8);
            let primary_fg = hex(0xFFFFFF);
            let bg = hex(0xFFFFFF);
            let sidebar = hex(0xF7F8FA);
            let hairline = hex(0xE5E7EB);

            theme.background = bg;
            theme.title_bar = bg;
            theme.title_bar_border = hairline;
            theme.sidebar = sidebar;
            theme.sidebar_border = hairline;
            theme.status_bar = sidebar;
            theme.status_bar_border = hairline;
            theme.border = hairline;
            theme.input = hairline;

            theme.primary = primary;
            theme.primary_hover = primary_hover;
            theme.primary_active = primary_active;
            theme.primary_foreground = primary_fg;

            theme.button_primary = primary;
            theme.button_primary_hover = primary_hover;
            theme.button_primary_active = primary_active;
            theme.button_primary_foreground = primary_fg;

            theme.sidebar_primary = primary;
            theme.sidebar_primary_foreground = primary_fg;

            theme.link = primary;
            theme.link_hover = primary_hover;
            theme.link_active = primary_active;
            theme.ring = primary;
            theme.progress_bar = primary;
            theme.list_active_border = primary;
            theme.drag_border = primary;
            theme.drop_target = tokens.drop_zone_bg;
        }

        theme.font_size = px(clamped_font_size);
        theme.notification.placement = Anchor::BottomRight;
    });

    cx.set_global(tokens);
}
