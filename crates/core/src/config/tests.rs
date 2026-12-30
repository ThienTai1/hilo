use super::defaults::{
    default_max_tool_iterations, default_max_turn_secs, default_program_timeout_secs,
};
use super::*;

#[test]
fn parses_and_roundtrips_settings_section() {
    let raw = r#"
default_endpoint = "local"

[settings]
theme = "high_contrast"
show_reasoning = true
show_context_usage = false
auto_scroll = false

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
    let mut config: Config = toml::from_str(raw).unwrap();
    config.ensure_defaults();
    assert_eq!(config.settings.theme, Theme::HighContrast);
    assert!(config.settings.show_reasoning);
    assert!(!config.settings.show_context_usage);
    assert!(!config.settings.auto_scroll);

    let mut editable = EditableSettings::from_config(&config, "local");
    editable.base_url = "192.168.1.50".to_string();
    editable.theme = Theme::Light;
    editable.tool_mode = ToolMode::Code;
    editable.apply(&mut config, "local").unwrap();
    assert_eq!(
        config.endpoint("local").unwrap().base_url,
        "http://192.168.1.50:11434"
    );
    let encoded = toml::to_string_pretty(&config).unwrap();
    let decoded: Config = toml::from_str(&encoded).unwrap();
    assert_eq!(decoded.settings.theme, Theme::Light);
    assert_eq!(decoded.runtime.tool_mode, ToolMode::Code);
    assert_eq!(
        decoded.endpoint("local").unwrap().base_url,
        "http://192.168.1.50:11434"
    );
    assert!(decoded.settings.show_reasoning);
}

#[test]
fn editable_settings_normalize_ollama_ip_and_reject_invalid_urls() {
    let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
"#;
    let mut config: Config = toml::from_str(raw).unwrap();
    config.ensure_defaults();
    let mut settings = EditableSettings::from_config(&config, "local");
    for (input, normalized) in [
        ("192.168.1.50", "http://192.168.1.50:11434"),
        ("192.168.1.50:1234", "http://192.168.1.50:1234"),
        ("gpu.local", "http://gpu.local:11434"),
        ("[fd00::10]", "http://[fd00::10]:11434"),
        ("fd00::10", "http://[fd00::10]:11434"),
        ("", "http://localhost:11434"),
    ] {
        settings.base_url = input.to_string();
        settings.apply(&mut config, "local").unwrap();
        assert_eq!(config.endpoint("local").unwrap().base_url, normalized);
    }

    settings.base_url = "ftp://192.168.1.50:11434".to_string();
    assert!(settings.apply(&mut config, "local").is_err());
}

#[test]
fn parses_endpoints_from_toml() {
    let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
thinking = true

[[endpoints]]
name = "cloud"
provider = "openai"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
api_key_env = "OPENAI_API_KEY"
"#;
    let config: Config = toml::from_str(raw).unwrap();
    assert_eq!(config.endpoints.len(), 2);
    assert_eq!(
        config.endpoint("cloud").unwrap().provider,
        ProviderKind::OpenAi
    );
    assert_eq!(
        config.runtime.max_tool_iterations,
        default_max_tool_iterations()
    );
    assert_eq!(config.runtime.max_tool_iterations, 0);
    assert_eq!(config.runtime.max_turn_secs, default_max_turn_secs());
    assert_eq!(config.runtime.max_turn_secs, 0);
    assert!(config.endpoint("local").unwrap().thinking);
    assert!(!config.endpoint("cloud").unwrap().thinking);
}

#[test]
fn tool_mode_defaults_to_direct_and_parses_code() {
    let raw = r#"
default_endpoint = "local"

[[endpoints]]
name = "local"
provider = "ollama"
base_url = "http://localhost:11434"
model = "qwen2.5"
"#;
    let config: Config = toml::from_str(raw).unwrap();
    assert_eq!(config.runtime.tool_mode, ToolMode::Direct);

    let raw = format!("{raw}\n[runtime]\ntool_mode = \"code\"\nprogram_max_tool_calls = 8\n");
    let config: Config = toml::from_str(&raw).unwrap();
    assert_eq!(config.runtime.tool_mode, ToolMode::Code);
    assert_eq!(config.runtime.program_max_tool_calls, 8);
    assert_eq!(
        config.runtime.program_timeout_secs,
        default_program_timeout_secs()
    );
}

#[test]
fn parses_openrouter_and_fills_default_base_url() {
    let raw = r#"
default_endpoint = "router"

[[endpoints]]
name = "router"
provider = "openrouter"
model = "anthropic/claude-sonnet-4"
api_key_env = "OPENROUTER_API_KEY"
"#;
    let mut config: Config = toml::from_str(raw).unwrap();
    let endpoint = config.endpoint("router").unwrap();
    assert_eq!(endpoint.provider, ProviderKind::OpenRouter);
    assert_eq!(endpoint.provider.as_str(), "openrouter");
    assert_eq!(endpoint.base_url, "");

    config.ensure_defaults();
    config.validate().unwrap();
    assert_eq!(
        config.endpoint("router").unwrap().base_url,
        "https://openrouter.ai/api/v1"
    );
}

#[test]
fn empty_config_gets_an_ollama_default() {
    let mut config = Config::default();
    config.ensure_defaults();
    config.validate().unwrap();
    assert_eq!(config.default_endpoint().provider, ProviderKind::Ollama);
}

#[test]
fn normalizes_remote_ollama_urls_across_multiple_devices() {
    let raw = r#"
default_endpoint = "gpu"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "192.168.1.50:11434"
model = "qwen2.5"

[[endpoints]]
name = "studio"
provider = "ollama"
base_url = "http://studio.local:11434/"
model = "llama3.2"

[[endpoints]]
name = "ipv6"
provider = "ollama"
base_url = "[fd00::10]:11434"
model = "qwen2.5"

[[endpoints]]
name = "ip-only"
provider = "ollama"
base_url = "192.168.1.51"
model = "qwen2.5"
"#;
    let mut config: Config = toml::from_str(raw).unwrap();
    config.ensure_defaults();
    config.validate().unwrap();
    assert_eq!(config.endpoints.len(), 4);
    assert_eq!(
        config.endpoint("gpu").unwrap().base_url,
        "http://192.168.1.50:11434"
    );
    assert_eq!(
        config.endpoint("studio").unwrap().base_url,
        "http://studio.local:11434"
    );
    assert_eq!(
        config.endpoint("ipv6").unwrap().base_url,
        "http://[fd00::10]:11434"
    );
    assert_eq!(
        config.endpoint("ip-only").unwrap().base_url,
        "http://192.168.1.51:11434"
    );
    assert_eq!(config.default_endpoint().name, "gpu");
}

#[test]
fn desktop_config_is_opt_in_and_parses() {
    let default = Config::default();
    assert!(!default.desktop.enabled);

    let raw = r#"
default_endpoint = "local"

[desktop]
enabled = true

[[endpoints]]
name = "local"
provider = "ollama"
model = "qwen2.5"
"#;
    let config: Config = toml::from_str(raw).unwrap();
    assert!(config.desktop.enabled);
    let encoded = toml::to_string_pretty(&config).unwrap();
    let decoded: Config = toml::from_str(&encoded).unwrap();
    assert!(decoded.desktop.enabled);
}

#[test]
fn rejects_invalid_endpoint_urls_and_duplicate_names() {
    let mut config: Config = toml::from_str(
        r#"
default_endpoint = "gpu"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "ftp://192.168.1.50:11434"
model = "qwen2.5"
"#,
    )
    .unwrap();
    config.ensure_defaults();
    assert!(config.validate().is_err());

    let mut config: Config = toml::from_str(
        r#"
default_endpoint = "gpu"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "http://192.168.1.50:11434"
model = "qwen2.5"

[[endpoints]]
name = "gpu"
provider = "ollama"
base_url = "http://192.168.1.51:11434"
model = "qwen2.5"
"#,
    )
    .unwrap();
    config.ensure_defaults();
    assert!(config.validate().is_err());
}

#[test]
fn invalid_default_endpoint_is_rejected() {
    let config = Config {
        default_endpoint: Some("missing".to_string()),
        ..Config::default()
    };
    assert!(config.validate().is_err());
}

#[test]
fn deepseek_endpoint_defaults_and_auth_slot() {
    use crate::config::ProviderKind;
    assert_eq!(ProviderKind::DeepSeek.as_str(), "deepseek");
    assert_eq!(
        ProviderKind::DeepSeek.default_base_url(),
        "https://api.deepseek.com/v1"
    );
    assert_eq!(ProviderKind::DeepSeek.auth_provider_id(), Some("deepseek"));
}

#[test]
fn deepseek_is_an_api_key_auth_provider() {
    use crate::auth::{AuthMethodKind, canonical_provider, provider_methods, provider_spec};
    assert_eq!(canonical_provider("deepseek"), Some("deepseek"));
    let spec = provider_spec("deepseek").expect("deepseek spec");
    assert_eq!(spec.api_key_envs, &["DEEPSEEK_API_KEY"]);
    let methods = provider_methods("deepseek");
    assert_eq!(methods.len(), 1);
    assert_eq!(methods[0].kind, AuthMethodKind::ApiKey);
}

#[test]
fn deepseek_thinking_effort_normalizes_and_validates() {
    use crate::config::{Config, EndpointConfig, ProviderKind};
    let base = |effort: Option<&str>| EndpointConfig {
        name: "deepseek".into(),
        provider: ProviderKind::DeepSeek,
        base_url: "https://api.deepseek.com/v1".into(),
        model: "deepseek-chat".into(),
        api_key_env: None,
        timeout_secs: 120,
        max_tokens: 8192,
        thinking: true,
        thinking_effort: effort.map(str::to_string),
        context_window: None,
        input_cost_per_million: None,
        output_cost_per_million: None,
    };
    assert_eq!(base(None).thinking_effort().unwrap(), None);
    assert_eq!(base(Some("")).thinking_effort().unwrap(), None);
    assert_eq!(base(Some("low")).thinking_effort().unwrap(), Some("low"));
    assert_eq!(
        base(Some("medium")).thinking_effort().unwrap(),
        Some("high")
    );
    assert_eq!(base(Some("ultra")).thinking_effort().unwrap(), Some("max"));
    assert!(base(Some("turbo")).thinking_effort().is_err());
    let config = Config {
        default_endpoint: Some("deepseek".into()),
        endpoints: vec![base(Some("turbo"))],
        ..Default::default()
    };
    assert!(
        config.validate().is_err(),
        "invalid effort must be rejected"
    );
}
