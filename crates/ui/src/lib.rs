//! Shared visual tokens, bespoke Apple-HIG SVG icon assets, reusable interactive primitives,
//! and virtualized source inspection views for the Checkpoint desktop workspace.

pub mod assets;
pub mod primitives;
pub mod source_inspector;
pub mod tokens;

pub use assets::{
    APP_ICON_PATH, CheckpointAssets, CheckpointIcon, CheckpointIllustration, illustration,
};
pub use primitives::{ActionRow, CitationChip, EmptyStateView, RoundedTier};
pub use source_inspector::{SourceInspectorEvent, SourceInspectorTarget, SourceInspectorView};
pub use tokens::{
    CANVAS_MAX_W_REM, CheckpointThemeTokens, DIALOG_MD_REM, DIALOG_SM_REM, DRAWER_MAX_REM,
    DRAWER_MIN_REM, SIDEBAR_MAX_REM, SIDEBAR_MIN_REM, apply_checkpoint_theme,
    apply_checkpoint_theme_preference, resolve_theme_mode, theme_mode_from_preference,
};

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::{IconName as LucideIcon, IconNamed as _};
    use gpui_kit::component::ThemeMode;
    use gpui_kit::{AssetSource as _, WindowAppearance};

    #[test]
    fn all_embedded_checkpoint_svg_assets_load_and_are_valid() {
        let assets = CheckpointAssets;

        // Verify app icon
        let app_icon = assets
            .load(APP_ICON_PATH)
            .expect("app icon load should succeed")
            .expect("app icon bytes must exist");
        assert!(!app_icon.is_empty());
        let app_icon_str = std::str::from_utf8(&app_icon).expect("valid utf8 svg");
        assert!(app_icon_str.contains("<svg"));
        assert!(app_icon_str.contains("viewBox=\"0 0 1024 1024\""));

        // Verify all UI icons load non-empty bytes and strictly use currentColor (no hex colors)
        for &icon in CheckpointIcon::ALL {
            let path = icon.path();
            let bytes = assets
                .load(&path)
                .unwrap_or_else(|e| panic!("failed to load {path}: {e}"))
                .unwrap_or_else(|| panic!("missing icon asset {path}"));
            assert!(!bytes.is_empty(), "icon {path} is empty");
            let svg = std::str::from_utf8(&bytes).expect("icon svg must be utf8");
            assert!(svg.contains("<svg"), "{path} missing <svg");
            assert!(svg.contains("currentColor"), "{path} must use currentColor");
            assert!(
                !svg.contains('#'),
                "{path} must not contain hardcoded hex colors"
            );
        }

        // Verify all empty-state illustrations load and use currentColor only
        for &illus in CheckpointIllustration::ALL {
            let path = illus.path();
            let bytes = assets
                .load(&path)
                .unwrap_or_else(|e| panic!("failed to load {path}: {e}"))
                .unwrap_or_else(|| panic!("missing illustration asset {path}"));
            assert!(!bytes.is_empty(), "illustration {path} is empty");
            let svg = std::str::from_utf8(&bytes).expect("illustration svg must be utf8");
            assert!(svg.contains("<svg"), "{path} missing <svg");
            assert!(svg.contains("currentColor"), "{path} must use currentColor");
            assert!(
                !svg.contains('#'),
                "{path} must not contain hardcoded hex colors"
            );
        }
    }

    #[test]
    fn checkpoint_assets_delegates_fallback_load_and_list_to_lucide_all_assets() {
        let assets = CheckpointAssets;

        let lucide_path = LucideIcon::Search.path();
        let bytes = assets
            .load(&lucide_path)
            .expect("lucide fallback load should succeed")
            .expect("lucide Search icon must be available");
        assert!(!bytes.is_empty());

        let checkpoint_list = assets
            .list("checkpoint/")
            .expect("list checkpoint/ should succeed");
        assert_eq!(
            checkpoint_list.len(),
            1 + CheckpointIcon::ALL.len() + CheckpointIllustration::ALL.len()
        );

        let lucide_list = assets.list("icons/").expect("list icons/ should succeed");
        assert!(
            lucide_list.iter().any(|p| p == &lucide_path),
            "delegated list(\"icons/\") should include Lucide icons"
        );
    }

    #[test]
    fn resolves_system_and_explicit_theme_modes_cleanly() {
        assert_eq!(
            resolve_theme_mode(None, WindowAppearance::Dark),
            ThemeMode::Dark
        );
        assert_eq!(
            resolve_theme_mode(None, WindowAppearance::VibrantDark),
            ThemeMode::Dark
        );
        assert_eq!(
            resolve_theme_mode(None, WindowAppearance::Light),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(None, WindowAppearance::VibrantLight),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(Some(ThemeMode::Light), WindowAppearance::Dark),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(Some(ThemeMode::Dark), WindowAppearance::Light),
            ThemeMode::Dark
        );

        let light = CheckpointThemeTokens::for_mode(ThemeMode::Light);
        let dark = CheckpointThemeTokens::for_mode(ThemeMode::Dark);
        assert_ne!(light.cobalt_text, dark.cobalt_text);
        assert_ne!(light.subtle_surface, dark.subtle_surface);
    }
}
