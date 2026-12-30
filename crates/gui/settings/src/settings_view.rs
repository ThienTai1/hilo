//! Rendering for the Settings, Models, Permissions, and Desktop panels.
//!
//! Panels are generic over [`SettingsHost`] so this crate never depends on
//! the app/workspace view type; the host maps [`SettingsAction`] back to its
//! own state mutations.

use gpui::{
    App, ClickEvent, Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div, prelude::*, px, rgb,
};
use hilo_core::app::EndpointSummary;
use hilo_core::config::EditableSettings;
use hilo_core::tools::Risk;
use hilo_desktop::PermissionKind;
use hilo_shared::theme::{
    ACCENT, ACCENT_BORDER, BORDER, CODE_BG, ERROR, MUTED, OK, SUBTLE, SURFACE, SURFACE_HI, TEXT,
};
use hilo_shared::widgets::{button, empty_hint, section_title, truncate};

use crate::model::{DesktopSnapshot, SETTING_FIELDS, SettingKind, risk_label};

/// Actions emitted by the settings feature panels. The host (workspace view)
/// interprets them against its state and core `App`.
#[derive(Debug, Clone)]
pub enum SettingsAction {
    SaveSettings,
    ClosePanel,
    SelectSetting(usize),
    SwitchEndpoint(String),
    SelectModel(String),
    StartModelFilter,
    ClearModelFilter,
    SelectPermissionRow(usize),
    TogglePolicy(usize),
    RevokeGrant { tool: String, risk: Risk },
    RevokeRule { tool: String, risk: Risk },
    ClearGrants,
    ClearRules,
    DesktopRefresh,
    DesktopRequestPermissions,
    DesktopOpenSettings(PermissionKind),
    DesktopObserve(u64),
}

pub trait SettingsHost: Sized {
    fn settings_action(&mut self, action: SettingsAction, cx: &mut Context<Self>);
}

fn click<V: SettingsHost + 'static>(
    cx: &mut Context<V>,
    action: SettingsAction,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |view: &mut V, _: &ClickEvent, _window, cx| {
        view.settings_action(action.clone(), cx);
    })
}

pub struct SettingsPanelData {
    pub draft: Option<EditableSettings>,
    pub selected: usize,
    pub editing: Option<(String, usize)>,
    pub status: Option<String>,
}

pub fn render_settings_panel<V: SettingsHost + 'static>(
    data: SettingsPanelData,
    cx: &mut Context<V>,
) -> Div {
    let Some(draft) = data.draft else {
        return div().child(empty_hint("Settings are not loaded."));
    };
    let save_click = click(cx, SettingsAction::SaveSettings);
    let discard_click = click(cx, SettingsAction::ClosePanel);
    let mut panel = div().flex().flex_col().gap_2();
    let mut list = div().flex().flex_col().gap_1();
    let mut last_section = "";
    for (index, field) in SETTING_FIELDS.iter().copied().enumerate() {
        let section = field.section();
        if section != last_section {
            last_section = section;
            list = list.child(section_title(section));
        }
        let is_selected = index == data.selected;
        let is_editing = is_selected && data.editing.is_some();
        let raw_value = field.value(&draft);
        let value_text = if is_editing {
            let (text, cursor) = data.editing.clone().unwrap_or_default();
            let mut text = text;
            let cursor = cursor.min(text.len());
            text.insert(cursor, '▌');
            text
        } else {
            raw_value.clone()
        };
        let row_click = click(cx, SettingsAction::SelectSetting(index));
        let kind = match field.kind() {
            SettingKind::Bool => "toggle",
            SettingKind::Choice => "cycle",
            SettingKind::Text => "edit",
            SettingKind::Number => "edit",
        };
        list = list.child(
            div()
                .id(format!("setting-row-{index}"))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .p_2()
                .rounded_md()
                .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                .cursor_pointer()
                .on_click(row_click)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(px(10.))
                                .text_color(rgb(ACCENT))
                                .child(if is_selected { "›" } else { "" }),
                        )
                        .child(div().text_sm().text_color(rgb(TEXT)).child(field.label()))
                        .child(div().text_xs().text_color(rgb(SUBTLE)).child(kind)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(if is_editing { ACCENT } else { MUTED }))
                        .child(truncate(&value_text, 90)),
                ),
        );
    }
    panel = panel.child(list);
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .gap_2()
            .child(button("settings-save", "Save (s)", OK, save_click))
            .child(button(
                "settings-discard",
                "Close (Esc)",
                SUBTLE,
                discard_click,
            )),
    );
    if let Some(status) = data.status {
        panel = panel.child(div().text_sm().text_color(rgb(ACCENT)).child(status));
    }
    panel.child(div().text_xs().text_color(rgb(SUBTLE)).child(
        "↑/↓ select · Enter/Space toggle, cycle or edit · s save · Esc close (discards edits)",
    ))
}

pub struct ModelsPanelData {
    pub endpoints: Vec<EndpointSummary>,
    pub active_endpoint: String,
    pub active_model: String,
    pub models: Vec<String>,
    pub models_endpoint: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub selected: usize,
    pub filtering: bool,
    pub filter_text: String,
}

pub fn render_models_panel<V: SettingsHost + 'static>(
    data: ModelsPanelData,
    cx: &mut Context<V>,
) -> Div {
    let filter_click = click(cx, SettingsAction::StartModelFilter);
    let clear_click = click(cx, SettingsAction::ClearModelFilter);
    let filter_box_click = click(cx, SettingsAction::StartModelFilter);
    let mut panel = div().flex().flex_col().gap_3();
    panel = panel.child(section_title("Endpoints"));
    let mut endpoint_rows = div().flex().flex_col().gap_1();
    for endpoint in data.endpoints {
        let name = endpoint.name.clone();
        let endpoint_click = click(cx, SettingsAction::SwitchEndpoint(name.clone()));
        let active = endpoint.name == data.active_endpoint;
        endpoint_rows = endpoint_rows.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .p_2()
                .rounded_md()
                .when(active, |this| this.bg(rgb(SURFACE)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(rgb(if active { ACCENT } else { TEXT }))
                                .child(format!("{} · {}", endpoint.name, endpoint.provider)),
                        )
                        .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                            "default model: {}{}",
                            endpoint.model,
                            endpoint
                                .context_window
                                .map(|window| format!(" · context {window}"))
                                .unwrap_or_default()
                        ))),
                )
                .child(button(
                    format!("use-endpoint-{}", endpoint.name),
                    if active { "Active" } else { "Use" },
                    ACCENT,
                    endpoint_click,
                )),
        );
    }
    panel = panel.child(endpoint_rows);
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .child(section_title(&format!(
                "Models on {}",
                data.models_endpoint
                    .clone()
                    .unwrap_or_else(|| data.active_endpoint.clone())
            )))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(button("models-filter", "Filter (/)", ACCENT, filter_click))
                    .child(button("models-clear-filter", "Clear", SUBTLE, clear_click)),
            ),
    );
    let filter_display = if data.filter_text.is_empty() {
        if data.filtering {
            "type to filter models…▌".to_string()
        } else {
            "filter models · press /".to_string()
        }
    } else if data.filtering {
        format!("{}▌", data.filter_text)
    } else {
        format!("{} · press / to edit", data.filter_text)
    };
    panel = panel.child(
        div()
            .id("models-filter-box")
            .w_full()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(rgb(CODE_BG))
            .border_1()
            .border_color(rgb(if data.filtering {
                ACCENT_BORDER
            } else {
                BORDER
            }))
            .text_sm()
            .text_color(rgb(if data.filter_text.is_empty() && !data.filtering {
                SUBTLE
            } else {
                TEXT
            }))
            .cursor_pointer()
            .on_click(filter_box_click)
            .child(filter_display),
    );
    if data.loading {
        panel = panel.child(empty_hint("Loading models…"));
    } else if let Some(error) = data.error {
        panel = panel.child(div().text_sm().text_color(rgb(ERROR)).child(error));
    } else if data.models.is_empty() {
        panel = panel.child(empty_hint(
            "No models reported yet. Pick an endpoint to query it.",
        ));
    } else {
        let mut list = div().flex().flex_col().gap_1();
        for (index, model) in data.models.into_iter().enumerate() {
            let model_name = model.clone();
            let model_click = click(cx, SettingsAction::SelectModel(model_name));
            let current = model == data.active_model;
            let is_selected = index == data.selected;
            list = list.child(
                div()
                    .id(format!("model-row-{model}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                    .when(current, |this| this.border_l_2().border_color(rgb(ACCENT)))
                    .child(
                        div()
                            .text_color(rgb(if current { ACCENT } else { TEXT }))
                            .child(format!(
                                "{}{}{}",
                                if is_selected { "› " } else { "" },
                                model,
                                if current { " · current" } else { "" }
                            )),
                    )
                    .child(button(
                        format!("use-model-{model}"),
                        "Use",
                        ACCENT,
                        model_click,
                    )),
            );
        }
        panel = panel.child(list);
    }
    panel.child(
        div()
            .text_xs()
            .text_color(rgb(SUBTLE))
            .child("↑/↓ select · Enter use model · / filter · Esc close"),
    )
}

pub struct PermissionsPanelData {
    pub grants: Vec<(String, Risk)>,
    pub rules: Vec<(String, Risk)>,
    pub settings: Option<EditableSettings>,
    pub selected: usize,
    pub status: Option<String>,
}

pub fn render_permissions_panel<V: SettingsHost + 'static>(
    data: PermissionsPanelData,
    cx: &mut Context<V>,
) -> Div {
    let clear_grants_click = click(cx, SettingsAction::ClearGrants);
    let clear_rules_click = click(cx, SettingsAction::ClearRules);
    let rules_base = 4 + data.grants.len();
    let mut panel = div().flex().flex_col().gap_3();
    panel = panel.child(section_title("Policy"));
    if let Some(settings) = data.settings {
        let policy = [
            ("Allow repository reads", settings.allow_repo_reads),
            ("Allow repository writes", settings.allow_repo_writes),
            ("Auto-approve shell commands", settings.auto_approve_shell),
            (
                "Auto-approve destructive commands",
                settings.auto_approve_destructive,
            ),
        ];
        let mut rows = div().flex().flex_col().gap_1();
        for (index, (label, enabled)) in policy.into_iter().enumerate() {
            let row_click = click(cx, SettingsAction::SelectPermissionRow(index));
            let toggle_click = click(cx, SettingsAction::TogglePolicy(index));
            let is_selected = data.selected == index;
            rows = rows.child(
                div()
                    .id(format!("permission-policy-{index}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                    .cursor_pointer()
                    .on_click(row_click)
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child(format!("{}{label}", if is_selected { "› " } else { "" })),
                    )
                    .child(button(
                        format!("policy-toggle-{index}"),
                        if enabled { "On" } else { "Off" },
                        if enabled { OK } else { SUBTLE },
                        toggle_click,
                    )),
            );
        }
        panel = panel.child(rows);
    } else {
        panel = panel.child(empty_hint("Policy settings are not loaded yet."));
    }
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_title("Session grants"))
            .child(button(
                "clear-grants",
                "Clear all (c)",
                ERROR,
                clear_grants_click,
            )),
    );
    if data.grants.is_empty() {
        panel = panel.child(empty_hint("No session \"always allow\" grants."));
    } else {
        let mut list = div().flex().flex_col().gap_1();
        for (offset, (tool, risk)) in data.grants.into_iter().enumerate() {
            let row_index = 4 + offset;
            let is_selected = data.selected == row_index;
            let tool_name = tool.clone();
            let select_click = click(cx, SettingsAction::SelectPermissionRow(row_index));
            let revoke_click = click(
                cx,
                SettingsAction::RevokeGrant {
                    tool: tool.clone(),
                    risk,
                },
            );
            list = list.child(
                div()
                    .id(format!("grant-row-{tool}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                    .cursor_pointer()
                    .on_click(select_click)
                    .child(format!(
                        "{}{tool_name} · {}",
                        if is_selected { "› " } else { "" },
                        risk_label(risk)
                    ))
                    .child(button(
                        format!("revoke-{tool}"),
                        "Revoke (x)",
                        ERROR,
                        revoke_click,
                    )),
            );
        }
        panel = panel.child(list);
    }
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_title("Persistent rules"))
            .child(button(
                "clear-rules",
                "Clear all (C)",
                ERROR,
                clear_rules_click,
            )),
    );
    if data.rules.is_empty() {
        panel = panel.child(empty_hint("No persistent permission rules in config."));
    } else {
        let mut list = div().flex().flex_col().gap_1();
        for (offset, (tool, risk)) in data.rules.into_iter().enumerate() {
            let row_index = rules_base + offset;
            let is_selected = data.selected == row_index;
            let tool_name = tool.clone();
            let select_click = click(cx, SettingsAction::SelectPermissionRow(row_index));
            let remove_click = click(
                cx,
                SettingsAction::RevokeRule {
                    tool: tool.clone(),
                    risk,
                },
            );
            list = list.child(
                div()
                    .id(format!("rule-row-{tool}"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(if is_selected { SURFACE_HI } else { SURFACE }))
                    .cursor_pointer()
                    .on_click(select_click)
                    .child(format!(
                        "{}{tool_name} · {}",
                        if is_selected { "› " } else { "" },
                        risk_label(risk)
                    ))
                    .child(button(
                        format!("remove-{tool}"),
                        "Remove (x)",
                        ERROR,
                        remove_click,
                    )),
            );
        }
        panel = panel.child(list);
    }
    if let Some(status) = data.status {
        panel = panel.child(div().text_sm().text_color(rgb(ACCENT)).child(status));
    }
    panel.child(div().text_xs().text_color(rgb(SUBTLE)).child(
        "↑/↓ select · Enter/Space toggle or revoke · x revoke · c clear grants · C clear rules",
    ))
}

pub struct DesktopPanelData {
    pub snapshot: DesktopSnapshot,
}

pub fn render_desktop_panel<V: SettingsHost + 'static>(
    data: DesktopPanelData,
    cx: &mut Context<V>,
) -> Div {
    let snapshot = data.snapshot;
    let refresh_click = click(cx, SettingsAction::DesktopRefresh);
    let request_click = click(cx, SettingsAction::DesktopRequestPermissions);
    let mut panel = div().flex().flex_col().gap_3();
    let mut actions = div().flex().flex_row().items_center().gap_2();
    if snapshot.has_missing_permissions() {
        actions = actions.child(button(
            "desktop-request-permissions",
            "Request permissions",
            ACCENT,
            request_click,
        ));
    }
    actions = actions.child(button("desktop-refresh", "Refresh", ACCENT, refresh_click));
    panel = panel.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .child(section_title("Permissions"))
            .child(actions),
    );
    if snapshot.loading {
        panel = panel.child(empty_hint("Loading desktop state…"));
    }
    if let Some(error) = snapshot.error.clone() {
        panel = panel.child(
            div()
                .w_full()
                .p_2()
                .rounded_md()
                .bg(rgb(SURFACE))
                .text_sm()
                .text_color(rgb(ERROR))
                .child(error),
        );
    }
    if let Some(notice) = snapshot.notice.clone() {
        panel = panel.child(
            div()
                .w_full()
                .p_2()
                .rounded_md()
                .bg(rgb(SURFACE))
                .text_sm()
                .text_color(rgb(TEXT))
                .child(notice),
        );
    }
    let permissions = snapshot.permission_lines();
    if permissions.is_empty() {
        panel = panel.child(empty_hint("Permission status not available yet."));
    } else {
        let mut rows = div().flex().flex_col().gap_1();
        for ((label, granted), permission) in permissions.into_iter().zip(PermissionKind::ALL) {
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .text_color(rgb(if granted { OK } else { ERROR }))
                        .child(if granted { "✓" } else { "✗" }),
                )
                .child(div().flex_1().text_color(rgb(TEXT)).child(label));
            if !granted {
                let open_click = click(cx, SettingsAction::DesktopOpenSettings(permission));
                let id = match permission {
                    PermissionKind::Accessibility => "desktop-open-accessibility",
                    PermissionKind::ScreenRecording => "desktop-open-screen-recording",
                };
                row = row.child(button(id, "Open Settings", ACCENT, open_click));
            }
            rows = rows.child(row);
        }
        panel = panel.child(rows);
    }
    panel = panel.child(section_title("On-screen windows"));
    if snapshot.windows.is_empty() {
        panel = panel.child(empty_hint(
            "No windows listed. Accessibility/CoreGraphics access may be missing.",
        ));
    } else {
        let mut windows = div().flex().flex_col().gap_1();
        for window in &snapshot.windows {
            let id = window.id;
            let observe_click = click(cx, SettingsAction::DesktopObserve(id));
            windows = windows.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(SURFACE))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .flex_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .truncate()
                                    .child(format!(
                                        "{} — {}",
                                        window.app,
                                        if window.title.trim().is_empty() {
                                            "(untitled)"
                                        } else {
                                            window.title.as_str()
                                        }
                                    )),
                            )
                            .child(div().text_xs().text_color(rgb(SUBTLE)).child(format!(
                                "#{} · pid {} · {:.0}×{:.0}",
                                window.id, window.pid, window.bounds.width, window.bounds.height
                            ))),
                    )
                    .child(button(
                        format!("observe-window-{id}"),
                        "Observe",
                        ACCENT,
                        observe_click,
                    )),
            );
        }
        panel = panel.child(windows);
    }
    if let Some(observation) = snapshot.observation {
        panel = panel.child(section_title(&format!(
            "Observation: {} — {}",
            observation.window.app,
            if observation.window.title.trim().is_empty() {
                "(untitled)"
            } else {
                observation.window.title.as_str()
            }
        )));
        if !observation.text.trim().is_empty() {
            panel = panel.child(
                div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(CODE_BG))
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(observation.text),
            );
        }
        if observation.text_truncated {
            panel = panel.child(empty_hint(
                "Visible text reached the observation character budget and was truncated.",
            ));
        }
        panel = panel.child(section_title(&format!(
            "Interactive elements ({})",
            observation.elements.len()
        )));
        let mut elements = div().flex().flex_col().gap_1();
        let element_count = observation.elements.len();
        let elements_truncated = observation.elements_truncated;
        for element in observation.elements {
            elements = elements.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .text_sm()
                    .child(
                        div()
                            .w(px(34.))
                            .text_color(rgb(SUBTLE))
                            .child(format!("#{}", element.index)),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .text_color(rgb(ACCENT))
                            .child(element.role),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(if element.enabled { TEXT } else { SUBTLE }))
                            .child(match element.value {
                                Some(value) if !value.trim().is_empty() => {
                                    format!("{} = {}", element.label, value)
                                }
                                _ => element.label,
                            }),
                    ),
            );
        }
        if element_count == 0 {
            panel = panel.child(empty_hint("No interactive elements reported."));
        } else {
            panel = panel.child(elements);
            if elements_truncated {
                panel = panel.child(empty_hint(
                    "Interactive elements reached the observation budget and were truncated.",
                ));
            }
        }
    }
    panel
}
