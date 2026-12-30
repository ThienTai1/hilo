//! Settings feature: editable settings, models/endpoints, permissions,
//! account dialogs, and desktop observation.

pub mod account_dialog;
pub mod model;
pub mod settings_view;

pub use model::{SETTING_FIELDS, SettingField, SettingKind};
pub use settings_view::{
    DesktopPanelData, ModelsPanelData, PermissionsPanelData, SettingsAction, SettingsHost,
    SettingsPanelData, render_desktop_panel, render_models_panel, render_permissions_panel,
    render_settings_panel,
};
