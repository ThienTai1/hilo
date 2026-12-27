use super::*;
use hilo_core::config::{Theme, ThemeColorKey};
use hilo_core::session::{Session, SessionMeta};
use std::path::PathBuf;

fn state() -> TuiState {
    TuiState::from_session(&Session::new(SessionMeta::new(
        PathBuf::from("/repo"),
        "local",
        "qwen",
    )))
}

fn press(state: &mut TuiState, code: KeyCode) -> Action {
    state.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn index_of(predicate: impl Fn(&SettingRow) -> bool) -> usize {
    let state = state();
    state
        .settings
        .rows()
        .iter()
        .position(predicate)
        .expect("setting row")
}

#[test]
fn theme_cycles_through_custom_and_custom_base_cycles_presets() {
    assert_eq!(Theme::Dark.next(), Theme::Light);
    assert_eq!(Theme::Light.next(), Theme::HighContrast);
    assert_eq!(Theme::HighContrast.next(), Theme::Custom);
    assert_eq!(Theme::Custom.next(), Theme::Dark);
    assert_eq!(Theme::Custom.previous(), Theme::HighContrast);

    let mut state = state();
    state.input = "/settings".into();
    press(&mut state, KeyCode::Enter);
    let theme = index_of(|row| row.label == "theme");
    state.settings.selected = theme;
    for _ in 0..3 {
        press(&mut state, KeyCode::Enter);
    }
    assert_eq!(state.settings.values.theme, Theme::Custom);

    let base = index_of(|row| row.label == "base preset");
    state.settings.selected = base;
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.values.custom_theme.base, Theme::Light);
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.values.custom_theme.base, Theme::HighContrast);
    press(&mut state, KeyCode::Left);
    assert_eq!(state.settings.values.custom_theme.base, Theme::Light);
}

#[test]
fn custom_theme_color_rows_validate_commit_and_clear() {
    let mut state = state();
    state.input = "/settings".into();
    press(&mut state, KeyCode::Enter);
    let accent = index_of(|row| row.label == "accent");
    state.settings.selected = accent;
    assert_eq!(state.settings.rows()[accent].value, "(base)");
    assert_eq!(state.settings.rows()[accent].kind, SettingKind::Text);

    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.editing.as_deref(), Some(""));
    for character in "#ff8700".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state
            .settings
            .values
            .custom_theme
            .get(ThemeColorKey::Accent),
        Some("#ff8700")
    );
    assert_eq!(state.settings.rows()[accent].value, "#ff8700");

    // Invalid colors keep editing active and report an error.
    press(&mut state, KeyCode::Enter);
    assert_eq!(state.settings.editing.as_deref(), Some("#ff8700"));
    state.settings.editing = Some("not-a-color".into());
    press(&mut state, KeyCode::Enter);
    assert!(state.settings.editing.is_some());
    assert!(
        state
            .settings
            .status
            .as_deref()
            .is_some_and(|status| status.contains("invalid color"))
    );

    state.settings.editing = Some("cyan".into());
    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state
            .settings
            .values
            .custom_theme
            .get(ThemeColorKey::Accent),
        Some("cyan")
    );

    // Clearing the field removes the override and restores inheritance.
    press(&mut state, KeyCode::Enter);
    state.settings.editing = Some(String::new());
    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state
            .settings
            .values
            .custom_theme
            .get(ThemeColorKey::Accent),
        None
    );
    assert_eq!(state.settings.rows()[accent].value, "(base)");
    assert!(state.settings.status.is_none());
}

#[test]
fn escape_discards_custom_theme_edits_with_the_rest_of_settings() {
    let mut state = state();
    state.settings.open = true;
    let accent = index_of(|row| row.label == "accent");
    state.settings.selected = accent;
    press(&mut state, KeyCode::Enter);
    for character in "magenta".chars() {
        press(&mut state, KeyCode::Char(character));
    }
    press(&mut state, KeyCode::Enter);
    assert_eq!(
        state
            .settings
            .values
            .custom_theme
            .get(ThemeColorKey::Accent),
        Some("magenta")
    );
    press(&mut state, KeyCode::Esc);
    assert!(!state.settings.open);
    assert_eq!(
        state
            .settings
            .values
            .custom_theme
            .get(ThemeColorKey::Accent),
        None
    );
}
