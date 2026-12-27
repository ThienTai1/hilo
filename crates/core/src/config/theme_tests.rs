use super::*;

#[test]
fn parses_color_names_hex_and_indexed_values() {
    assert_eq!(
        parse_theme_color("light_blue"),
        Some(ThemeColorValue::Named("light_blue".into()))
    );
    assert_eq!(
        parse_theme_color("LightCyan"),
        Some(ThemeColorValue::Named("light_cyan".into()))
    );
    assert_eq!(
        parse_theme_color("grey"),
        Some(ThemeColorValue::Named("gray".into()))
    );
    assert_eq!(
        parse_theme_color("#ff8700"),
        Some(ThemeColorValue::Rgb(255, 135, 0))
    );
    assert_eq!(
        parse_theme_color("#0f8"),
        Some(ThemeColorValue::Rgb(0, 255, 136))
    );
    assert_eq!(
        parse_theme_color("indexed:202"),
        Some(ThemeColorValue::Indexed(202))
    );
    for invalid in ["", "purple", "#12", "#gggggg", "indexed:256", "indexed:-1"] {
        assert_eq!(parse_theme_color(invalid), None, "{invalid}");
    }
}

#[test]
fn custom_theme_parses_validates_and_roundtrips_through_editable_settings() {
    let raw = r##"
default_endpoint = "local"

[settings]
theme = "custom"
show_reasoning = true

[settings.custom_theme]
base = "light"
accent = "#ff8700"
body = "black"
user_background = "#d6e8ff"
tool_done_background = "indexed:22"

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"##;
    let mut config: Config = toml::from_str(raw).unwrap();
    config.ensure_defaults();
    config.validate().unwrap();
    assert_eq!(config.settings.theme, Theme::Custom);
    assert_eq!(config.settings.custom_theme.base, Theme::Light);
    assert_eq!(
        config.settings.custom_theme.get(ThemeColorKey::Accent),
        Some("#ff8700")
    );
    assert_eq!(
        config
            .settings
            .custom_theme
            .get(ThemeColorKey::ToolDoneBackground),
        Some("indexed:22")
    );
    assert_eq!(config.settings.custom_theme.get(ThemeColorKey::Error), None);

    let mut editable = EditableSettings::from_config(&config, "local");
    editable.theme = Theme::Custom;
    editable.custom_theme.base = Theme::HighContrast;
    editable
        .custom_theme
        .set(ThemeColorKey::Error, Some("light_red".into()));
    editable.apply(&mut config, "local").unwrap();
    let encoded = toml::to_string_pretty(&config).unwrap();
    let decoded: Config = toml::from_str(&encoded).unwrap();
    assert_eq!(decoded.settings.theme, Theme::Custom);
    assert_eq!(decoded.settings.custom_theme.base, Theme::HighContrast);
    assert_eq!(
        decoded.settings.custom_theme.get(ThemeColorKey::Accent),
        Some("#ff8700")
    );
    assert_eq!(
        decoded.settings.custom_theme.get(ThemeColorKey::Error),
        Some("light_red")
    );
}

#[test]
fn invalid_custom_theme_colors_or_base_are_rejected() {
    let base = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
    let invalid_color = format!(
        "{base}\n[settings]\ntheme = \"custom\"\n[settings.custom_theme]\naccent = \"nope\"\n"
    );
    let mut config: Config = toml::from_str(&invalid_color).unwrap();
    config.ensure_defaults();
    let error = config.validate().unwrap_err().to_string();
    assert!(error.contains("invalid theme color"), "{error}");
    assert!(error.contains("accent"), "{error}");

    let invalid_base = format!(
        "{base}\n[settings]\ntheme = \"custom\"\n[settings.custom_theme]\nbase = \"custom\"\n"
    );
    let mut config: Config = toml::from_str(&invalid_base).unwrap();
    config.ensure_defaults();
    let error = config.validate().unwrap_err().to_string();
    assert!(error.contains("custom_theme.base"), "{error}");
}
#[test]
fn endpoint_pricing_uses_explicit_rates_or_hosted_model_fallbacks() {
    let raw = r#"
default_endpoint = "cloud"

[[endpoints]]
name = "cloud"
provider = "openai"
model = "gpt-4o-mini"

[[endpoints]]
name = "custom"
provider = "openai"
model = "my-hosted-model"
input_cost_per_million = 1.5
output_cost_per_million = 6.0

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
    let mut config: Config = toml::from_str(raw).unwrap();
    config.ensure_defaults();
    config.validate().unwrap();
    let fallback = config.endpoints[0].pricing().unwrap();
    assert_eq!(fallback.input_per_million, 0.15);
    assert_eq!(fallback.output_per_million, 0.60);
    assert!((fallback.estimate(1_000_000, 1_000_000) - 0.75).abs() < 1e-9);

    let custom = config.endpoints[1].pricing().unwrap();
    assert_eq!(custom.input_per_million, 1.5);
    assert_eq!(custom.output_per_million, 6.0);
    assert!((custom.estimate(2_000_000, 500_000) - 6.0).abs() < 1e-9);

    assert_eq!(config.endpoints[2].pricing(), None);

    config.endpoints[1].input_cost_per_million = Some(-1.0);
    let error = config.validate().unwrap_err().to_string();
    assert!(error.contains("input_cost_per_million"), "{error}");
}

#[test]
fn keybindings_parse_roundtrip_and_reject_duplicates() {
    assert_eq!(
        KeyChord::parse("Ctrl+Shift+F").unwrap().to_string(),
        "ctrl+shift+f"
    );
    assert_eq!(KeyChord::parse("F2").unwrap().to_string(), "f2");
    for invalid in ["f", "ctrl+", "ctrl+ctrl+f", "meta+f", "ctrl+?"] {
        assert_eq!(KeyChord::parse(invalid), None, "{invalid}");
    }

    let raw = r#"
[settings.keybindings]
search = "alt+s"
copy_code_block = "alt+g"
"#;
    let config: Config = toml::from_str(raw).unwrap();
    assert_eq!(config.settings.keybindings.search.to_string(), "alt+s");
    assert_eq!(
        config.settings.keybindings.copy_code_block.to_string(),
        "alt+g"
    );
    assert_eq!(
        config.settings.keybindings.copy_latest.to_string(),
        "ctrl+y"
    );
    config.settings.keybindings.validate().unwrap();

    let duplicate: Config = toml::from_str(
        r#"
[settings.keybindings]
search = "ctrl+l"
refresh = "ctrl+l"
"#,
    )
    .unwrap();
    let error = duplicate.settings.keybindings.validate().unwrap_err();
    assert!(error.to_string().contains("both use 'ctrl+l'"));
}

#[test]
fn editable_keybindings_roundtrip_and_validate_on_apply() {
    let raw = r#"
[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
    let mut config: Config = toml::from_str(raw).unwrap();
    config.ensure_defaults();
    let mut editable = EditableSettings::from_config(&config, "local");
    editable.keybindings.search = KeyChord::parse("alt+s").unwrap();
    editable.keybindings.copy_code_block = KeyChord::parse("alt+g").unwrap();
    editable.apply(&mut config, "local").unwrap();

    let encoded = toml::to_string_pretty(&config).unwrap();
    let decoded: Config = toml::from_str(&encoded).unwrap();
    assert_eq!(decoded.settings.keybindings.search.to_string(), "alt+s");
    assert_eq!(
        decoded.settings.keybindings.copy_code_block.to_string(),
        "alt+g"
    );

    editable.keybindings.copy_code_block = editable.keybindings.search.clone();
    assert!(editable.apply(&mut config, "local").is_err());
}

#[test]
fn permission_rules_roundtrip_through_toml() {
    let raw = r#"
permissions

[permissions]
auto_approve_shell = false

[[permissions.rules]]
tool = "bash"
risk = "shell"

[[permissions.rules]]
tool = "write"
risk = "repository_write"
"#;
    // TOML does not allow a bare key before a table; keep a valid header.
    let raw = raw.replace("permissions\n\n", "");
    let config: Config = toml::from_str(&raw).unwrap();
    assert_eq!(config.permissions.rules.len(), 2);
    assert_eq!(config.permissions.rules[0].tool, "bash");
    assert_eq!(config.permissions.rules[0].risk, crate::tools::Risk::Shell);
    assert_eq!(
        config.permissions.rules[1].risk,
        crate::tools::Risk::RepositoryWrite
    );
    let rendered = toml::to_string_pretty(&config).unwrap();
    let reparsed: Config = toml::from_str(&rendered).unwrap();
    assert_eq!(reparsed.permissions.rules, config.permissions.rules);
}
