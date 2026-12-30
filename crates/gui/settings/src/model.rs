//! Pure settings models: editable config fields, permission policy helpers,
//! and desktop observation snapshots.

use hilo_core::config::EditableSettings;
use hilo_core::tools::Risk;
use hilo_desktop::{
    DesktopBackend, Observation, ObserveOptions, Permissions, SystemDesktop, WindowInfo,
};

/// Field kind for the editable Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Choice,
    Text,
    Number,
}

/// Editable settings exposed by the GUI Settings panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingField {
    BaseUrl,
    Thinking,
    ToolMode,
    ShowReasoning,
    ShowContextUsage,
    AutoScroll,
    AllowRepoReads,
    AllowRepoWrites,
    AutoApproveShell,
    AutoApproveDestructive,
    MaxToolIterations,
    MaxTurnSecs,
    ToolTimeoutSecs,
    ApprovalTimeoutSecs,
    MaxToolOutputBytes,
    ReadLimitLines,
    ProgramTimeoutSecs,
    ProgramMaxToolCalls,
    ProgramMaxOutputBytes,
}

pub const SETTING_FIELDS: &[SettingField] = &[
    SettingField::BaseUrl,
    SettingField::Thinking,
    SettingField::ToolMode,
    SettingField::ShowReasoning,
    SettingField::ShowContextUsage,
    SettingField::AutoScroll,
    SettingField::AllowRepoReads,
    SettingField::AllowRepoWrites,
    SettingField::AutoApproveShell,
    SettingField::AutoApproveDestructive,
    SettingField::MaxToolIterations,
    SettingField::MaxTurnSecs,
    SettingField::ToolTimeoutSecs,
    SettingField::ApprovalTimeoutSecs,
    SettingField::MaxToolOutputBytes,
    SettingField::ReadLimitLines,
    SettingField::ProgramTimeoutSecs,
    SettingField::ProgramMaxToolCalls,
    SettingField::ProgramMaxOutputBytes,
];

impl SettingField {
    pub fn section(self) -> &'static str {
        match self {
            SettingField::BaseUrl | SettingField::Thinking => "Active endpoint",
            SettingField::ToolMode => "Tools",
            SettingField::ShowReasoning
            | SettingField::ShowContextUsage
            | SettingField::AutoScroll => "Display",
            SettingField::AllowRepoReads
            | SettingField::AllowRepoWrites
            | SettingField::AutoApproveShell
            | SettingField::AutoApproveDestructive => "Permissions",
            _ => "Runtime limits",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SettingField::BaseUrl => "base url",
            SettingField::Thinking => "thinking",
            SettingField::ToolMode => "tool mode",
            SettingField::ShowReasoning => "show reasoning",
            SettingField::ShowContextUsage => "show context usage",
            SettingField::AutoScroll => "auto scroll",
            SettingField::AllowRepoReads => "allow repository reads",
            SettingField::AllowRepoWrites => "allow repository writes",
            SettingField::AutoApproveShell => "auto-approve shell commands",
            SettingField::AutoApproveDestructive => "auto-approve destructive commands",
            SettingField::MaxToolIterations => "max tool iterations",
            SettingField::MaxTurnSecs => "max turn seconds",
            SettingField::ToolTimeoutSecs => "tool timeout seconds",
            SettingField::ApprovalTimeoutSecs => "approval timeout seconds",
            SettingField::MaxToolOutputBytes => "max tool output bytes",
            SettingField::ReadLimitLines => "read limit lines",
            SettingField::ProgramTimeoutSecs => "program timeout seconds",
            SettingField::ProgramMaxToolCalls => "program max tool calls",
            SettingField::ProgramMaxOutputBytes => "program max output bytes",
        }
    }

    pub fn kind(self) -> SettingKind {
        match self {
            SettingField::BaseUrl => SettingKind::Text,
            SettingField::Thinking
            | SettingField::ShowReasoning
            | SettingField::ShowContextUsage
            | SettingField::AutoScroll
            | SettingField::AllowRepoReads
            | SettingField::AllowRepoWrites
            | SettingField::AutoApproveShell
            | SettingField::AutoApproveDestructive => SettingKind::Bool,
            SettingField::ToolMode => SettingKind::Choice,
            _ => SettingKind::Number,
        }
    }

    pub fn value(self, settings: &EditableSettings) -> String {
        match self {
            SettingField::BaseUrl => settings.base_url.clone(),
            SettingField::Thinking => on_off(settings.thinking),
            SettingField::ToolMode => settings.tool_mode.as_str().to_string(),
            SettingField::ShowReasoning => on_off(settings.show_reasoning),
            SettingField::ShowContextUsage => on_off(settings.show_context_usage),
            SettingField::AutoScroll => on_off(settings.auto_scroll),
            SettingField::AllowRepoReads => on_off(settings.allow_repo_reads),
            SettingField::AllowRepoWrites => on_off(settings.allow_repo_writes),
            SettingField::AutoApproveShell => on_off(settings.auto_approve_shell),
            SettingField::AutoApproveDestructive => on_off(settings.auto_approve_destructive),
            SettingField::MaxToolIterations => settings.max_tool_iterations.to_string(),
            SettingField::MaxTurnSecs => settings.max_turn_secs.to_string(),
            SettingField::ToolTimeoutSecs => settings.tool_timeout_secs.to_string(),
            SettingField::ApprovalTimeoutSecs => settings.approval_timeout_secs.to_string(),
            SettingField::MaxToolOutputBytes => settings.max_tool_output_bytes.to_string(),
            SettingField::ReadLimitLines => settings.read_limit_lines.to_string(),
            SettingField::ProgramTimeoutSecs => settings.program_timeout_secs.to_string(),
            SettingField::ProgramMaxToolCalls => settings.program_max_tool_calls.to_string(),
            SettingField::ProgramMaxOutputBytes => settings.program_max_output_bytes.to_string(),
        }
    }

    /// Toggle booleans and cycle choices. Returns true when the value changed.
    pub fn toggle_or_cycle(self, settings: &mut EditableSettings) -> bool {
        match self {
            SettingField::Thinking => settings.thinking = !settings.thinking,
            SettingField::ToolMode => settings.tool_mode = settings.tool_mode.next(),
            SettingField::ShowReasoning => settings.show_reasoning = !settings.show_reasoning,
            SettingField::ShowContextUsage => {
                settings.show_context_usage = !settings.show_context_usage;
            }
            SettingField::AutoScroll => settings.auto_scroll = !settings.auto_scroll,
            SettingField::AllowRepoReads => settings.allow_repo_reads = !settings.allow_repo_reads,
            SettingField::AllowRepoWrites => {
                settings.allow_repo_writes = !settings.allow_repo_writes;
            }
            SettingField::AutoApproveShell => {
                settings.auto_approve_shell = !settings.auto_approve_shell;
            }
            SettingField::AutoApproveDestructive => {
                settings.auto_approve_destructive = !settings.auto_approve_destructive;
            }
            _ => return false,
        }
        true
    }

    /// Apply an edited text/number value. Returns a user-facing validation
    /// error when parsing fails, leaving the draft untouched.
    pub fn set_value(
        self,
        settings: &mut EditableSettings,
        raw: &str,
    ) -> std::result::Result<(), String> {
        let raw = raw.trim();
        match self {
            SettingField::BaseUrl => {
                if raw.is_empty() {
                    return Err("base url cannot be empty".into());
                }
                settings.base_url = raw.to_string();
            }
            SettingField::MaxToolIterations => {
                settings.max_tool_iterations = parse_number(raw, "max tool iterations")?;
            }
            SettingField::MaxTurnSecs => {
                settings.max_turn_secs = parse_number(raw, "max turn seconds")?;
            }
            SettingField::ToolTimeoutSecs => {
                settings.tool_timeout_secs = parse_number(raw, "tool timeout seconds")?;
            }
            SettingField::ApprovalTimeoutSecs => {
                settings.approval_timeout_secs = parse_number(raw, "approval timeout seconds")?;
            }
            SettingField::MaxToolOutputBytes => {
                settings.max_tool_output_bytes = parse_number(raw, "max tool output bytes")?;
            }
            SettingField::ReadLimitLines => {
                settings.read_limit_lines = parse_number(raw, "read limit lines")?;
            }
            SettingField::ProgramTimeoutSecs => {
                settings.program_timeout_secs = parse_number(raw, "program timeout seconds")?;
            }
            SettingField::ProgramMaxToolCalls => {
                settings.program_max_tool_calls = parse_number(raw, "program max tool calls")?;
            }
            SettingField::ProgramMaxOutputBytes => {
                settings.program_max_output_bytes = parse_number(raw, "program max output bytes")?;
            }
            _ => return Err("field is not editable as text".into()),
        }
        Ok(())
    }
}

fn on_off(value: bool) -> String {
    if value { "on" } else { "off" }.to_string()
}

fn parse_number<T>(raw: &str, label: &str) -> std::result::Result<T, String>
where
    T: std::str::FromStr,
{
    raw.parse::<T>()
        .map_err(|_| format!("{label} must be a whole number"))
}

pub fn policy_setting_label(index: usize) -> &'static str {
    match index {
        0 => "allow repository reads",
        1 => "allow repository writes",
        2 => "auto-approve shell commands",
        3 => "auto-approve destructive commands",
        _ => "policy",
    }
}

pub fn risk_label(risk: Risk) -> &'static str {
    match risk {
        Risk::ReadOnly => "read-only",
        Risk::RepositoryWrite => "repo write",
        Risk::Shell => "shell",
        Risk::Destructive => "destructive",
        Risk::External => "external",
    }
}

/// Read-only snapshot rendered by the Desktop panel.
#[derive(Debug, Clone, Default)]
pub struct DesktopSnapshot {
    pub permissions: Option<Permissions>,
    pub windows: Vec<WindowInfo>,
    pub observation: Option<Observation>,
    pub error: Option<String>,
    /// Informational message, such as the result of requesting permissions.
    pub notice: Option<String>,
    pub loading: bool,
}

impl DesktopSnapshot {
    pub fn permission_lines(&self) -> Vec<(&'static str, bool)> {
        match self.permissions {
            Some(permissions) => vec![
                ("Accessibility", permissions.accessibility),
                ("Screen Recording", permissions.screen_recording),
            ],
            None => Vec::new(),
        }
    }

    pub fn has_missing_permissions(&self) -> bool {
        match self.permissions {
            Some(permissions) => !permissions.accessibility || !permissions.screen_recording,
            None => false,
        }
    }
}

/// Load desktop permissions and on-screen windows, optionally observing one
/// window in the same pass. Never panics; errors are captured in the snapshot
/// so the panel can display them.
pub async fn load_snapshot(observe_window: Option<u64>) -> DesktopSnapshot {
    let backend = SystemDesktop::new();
    load_snapshot_with(&backend, observe_window).await
}

async fn load_snapshot_with<B: DesktopBackend + ?Sized>(
    backend: &B,
    observe_window: Option<u64>,
) -> DesktopSnapshot {
    let mut snapshot = DesktopSnapshot::default();
    snapshot.permissions = match backend.permissions().await {
        Ok(permissions) => Some(permissions),
        Err(error) => {
            snapshot.error = Some(error.to_string());
            None
        }
    };
    snapshot.windows = match backend.list_windows().await {
        Ok(windows) => windows,
        Err(error) => {
            if snapshot.error.is_none() {
                snapshot.error = Some(error.to_string());
            }
            Vec::new()
        }
    };
    if let Some(window_id) = observe_window {
        match backend.observe(window_id, ObserveOptions::default()).await {
            Ok(observation) => snapshot.observation = Some(observation),
            Err(error) => snapshot.error = Some(error.to_string()),
        }
    }
    snapshot
}

/// Request missing desktop permissions, then reload the snapshot so the panel
/// reflects the resulting permission state.
pub async fn request_permissions() -> DesktopSnapshot {
    let backend = SystemDesktop::new();
    match backend.request_permissions().await {
        Ok(request) => {
            let mut snapshot = load_snapshot_with(&backend, None).await;
            snapshot.permissions = Some(request.permissions);
            snapshot.notice = Some(format!(
                "requested permissions: Accessibility {} · Screen Recording {}",
                if request.accessibility_prompted {
                    "prompted"
                } else {
                    "not prompted"
                },
                if request.screen_recording_prompted {
                    "prompted"
                } else {
                    "not prompted"
                }
            ));
            snapshot
        }
        Err(error) => DesktopSnapshot {
            error: Some(error.to_string()),
            ..Default::default()
        },
    }
}

/// Observe a window using an existing snapshot, keeping its permission and
/// window list data while replacing the observation.
pub async fn observe_window(mut snapshot: DesktopSnapshot, window_id: u64) -> DesktopSnapshot {
    let backend = SystemDesktop::new();
    match backend.observe(window_id, ObserveOptions::default()).await {
        Ok(observation) => {
            snapshot.observation = Some(observation);
            snapshot.error = None;
        }
        Err(error) => snapshot.error = Some(error.to_string()),
    }
    snapshot.loading = false;
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;
    use hilo_core::config::{EditableSettings, ToolMode};

    #[test]
    fn settings_fields_toggle_cycle_and_validate_numbers() {
        let mut settings = EditableSettings::default();
        SettingField::ShowReasoning.toggle_or_cycle(&mut settings);
        assert!(settings.show_reasoning);
        let before = settings.tool_mode;
        SettingField::ToolMode.toggle_or_cycle(&mut settings);
        assert_ne!(settings.tool_mode, before);
        assert!(matches!(
            settings.tool_mode,
            ToolMode::Direct | ToolMode::Code
        ));
        assert!(
            SettingField::MaxTurnSecs
                .set_value(&mut settings, "30")
                .is_ok()
        );
        assert_eq!(settings.max_turn_secs, 30);
        assert!(
            SettingField::MaxTurnSecs
                .set_value(&mut settings, "nope")
                .is_err()
        );
        assert!(SettingField::BaseUrl.set_value(&mut settings, " ").is_err());
    }
}
