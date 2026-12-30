//! Application shell: tab strip, active workspace view, and tab shortcuts.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gpui::{
    App, AppContext, ClickEvent, Context, Entity, FocusHandle, IntoElement, KeyDownEvent,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::*, px, rgb,
};
use hilo_core::app::App as CoreApp;
use hilo_core::session::Session;
use hilo_shared::theme::{
    ACCENT_BORDER, ACCENT_SOFT, ACCENT_TEXT, BG, BORDER, BORDER_STRONG, ELEVATED, ERROR, MUTED,
    SUBTLE, SURFACE, SURFACE_HI, TEXT, WARN,
};
use hilo_shared::widgets::button;
use hilo_workspace::WorkspaceView;
use hilo_workspace::workspace_view::WorkspaceRequest;
use tokio::runtime::Handle;

use crate::tabs::{CloseAction, TabId, TabSet, close_action};

struct RuntimeTab {
    view: Entity<WorkspaceView>,
    _observe: Subscription,
    _requests: Subscription,
}

/// Root application view owning the tabs for one window.
pub struct GuiApp {
    core: Arc<CoreApp>,
    tokio: Handle,
    tabs: TabSet,
    views: HashMap<TabId, RuntimeTab>,
    pending_close: Option<TabId>,
    pending_requests: VecDeque<(TabId, WorkspaceRequest)>,
    notice: Option<String>,
    focus_handle: FocusHandle,
}

impl GuiApp {
    pub fn new(
        core: Arc<CoreApp>,
        session: Session,
        tokio: Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let mut app = Self {
            core,
            tokio,
            tabs: TabSet::new(),
            views: HashMap::new(),
            pending_close: None,
            pending_requests: VecDeque::new(),
            notice: None,
            focus_handle,
        };
        app.add_tab(session, cx);
        app
    }

    /// Focus handle of the active workspace, used to give it keyboard focus
    /// when the window opens or the active tab changes.
    pub fn active_focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        let id = self.tabs.active_id()?;
        let tab = self.views.get(&id)?;
        Some(tab.view.read(cx).focus_handle_clone())
    }

    fn add_tab(&mut self, session: Session, cx: &mut Context<Self>) -> TabId {
        let core = Arc::clone(&self.core);
        let tokio = self.tokio.clone();
        let view = cx.new(|cx| WorkspaceView::new(core, session, tokio, cx));
        let title = view.read(cx).tab_title();
        let id = self.tabs.open(title);
        let observe = cx.observe(&view, |this: &mut GuiApp, _, cx| {
            this.sync_tabs(cx);
            cx.notify();
        });
        let requests = cx.subscribe(
            &view,
            move |this: &mut GuiApp, _: Entity<WorkspaceView>, request: &WorkspaceRequest, cx| {
                this.pending_requests.push_back((id, request.clone()));
                cx.notify();
            },
        );
        self.views.insert(
            id,
            RuntimeTab {
                view,
                _observe: observe,
                _requests: requests,
            },
        );
        self.sync_tabs(cx);
        id
    }

    fn sync_tabs(&mut self, cx: &mut Context<Self>) {
        let updates: Vec<(TabId, String, bool, bool)> = self
            .tabs
            .tabs()
            .iter()
            .filter_map(|meta| {
                self.views.get(&meta.id).map(|runtime| {
                    let view = runtime.view.read(cx);
                    (
                        meta.id,
                        view.tab_title(),
                        view.is_running(),
                        view.needs_attention(),
                    )
                })
            })
            .collect();
        for (id, title, running, attention) in updates {
            self.tabs.set_title(id, title);
            self.tabs.set_running(id, running);
            let is_active = self.tabs.active_id() == Some(id);
            self.tabs.set_attention(id, attention && !is_active);
        }
        // Active tab is always allowed to show its modal; clear stale attention.
        if let Some(active) = self.tabs.active_id() {
            self.tabs.set_attention(active, false);
        }
    }

    fn focus_tab(&self, id: TabId, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.views.get(&id) {
            let handle = tab.view.read(cx).focus_handle_clone();
            window.focus(&handle, cx);
        }
    }

    fn activate_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close.is_some() {
            return;
        }
        if self.tabs.activate(id) {
            self.focus_tab(id, window, cx);
            self.sync_tabs(cx);
            cx.notify();
        }
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close.is_some() {
            return;
        }
        if let Some(id) = self.tabs.cycle(forward) {
            self.focus_tab(id, window, cx);
            self.sync_tabs(cx);
            cx.notify();
        }
    }

    fn open_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close.is_some() {
            return;
        }
        match self.core.new_session() {
            Ok(session) => {
                let id = self.add_tab(session, cx);
                self.focus_tab(id, window, cx);
                self.notice = None;
                cx.notify();
            }
            Err(error) => {
                self.notice = Some(format!("new session failed: {error}"));
                cx.notify();
            }
        }
    }

    fn request_close(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_close.is_some() {
            return;
        }
        let running = self
            .views
            .get(&id)
            .map(|tab| tab.view.read(cx).is_running())
            .unwrap_or(false);
        if close_action(running) == CloseAction::ConfirmCancel {
            self.pending_close = Some(id);
            if let Some(tab) = self.views.get(&id) {
                tab.view.update(cx, |view, cx| {
                    view.set_input_blocked(true, cx);
                });
            }
            self.notice =
                Some("close tab with a running turn? y/Enter closes, Esc/n keeps it".into());
            cx.notify();
            return;
        }
        self.close_tab(id, window, cx);
    }

    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.pending_close.take() else {
            return;
        };
        if let Some(tab) = self.views.get(&id) {
            tab.view.update(cx, |view, cx| {
                view.set_input_blocked(false, cx);
                view.cancel_for_close(cx);
            });
        }
        self.close_tab(id, window, cx);
    }

    fn cancel_close(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pending_close.take() else {
            return;
        };
        if let Some(tab) = self.views.get(&id) {
            tab.view.update(cx, |view, cx| {
                view.set_input_blocked(false, cx);
            });
        }
        self.notice = None;
        cx.notify();
    }

    fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.views.remove(&id).is_none() {
            return;
        }
        self.tabs.close(id);
        self.notice = None;
        if self.tabs.is_empty() {
            match self.core.new_session() {
                Ok(session) => {
                    let new_id = self.add_tab(session, cx);
                    self.focus_tab(new_id, window, cx);
                }
                Err(error) => {
                    self.notice = Some(format!("new session failed: {error}"));
                }
            }
        } else if let Some(active) = self.tabs.active_id() {
            self.focus_tab(active, window, cx);
        }
        self.sync_tabs(cx);
        cx.notify();
    }

    fn handle_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.to_ascii_lowercase();
        if let Some(_id) = self.pending_close {
            match key.as_str() {
                "y" | "enter" => self.confirm_close(window, cx),
                "n" | "escape" => self.cancel_close(cx),
                _ => {}
            }
            return;
        }
        let command_mod = keystroke.modifiers.platform || keystroke.modifiers.control;
        if keystroke.modifiers.control && key == "tab" {
            self.cycle_tab(!keystroke.modifiers.shift, window, cx);
            return;
        }
        if !command_mod {
            return;
        }
        if key == "t" && !keystroke.modifiers.shift {
            self.open_new_tab(window, cx);
            return;
        }
        if key == "w" && !keystroke.modifiers.shift {
            if let Some(active) = self.tabs.active_id() {
                self.request_close(active, window, cx);
            }
            return;
        }
        if !keystroke.modifiers.shift
            && let Ok(digit) = key.parse::<usize>()
            && (1..=9).contains(&digit)
            && self.tabs.activate_index(digit - 1)
        {
            if let Some(active) = self.tabs.active_id() {
                self.focus_tab(active, window, cx);
            }
            self.sync_tabs(cx);
            cx.notify();
        }
    }

    fn process_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some((source, request)) = self.pending_requests.pop_front() {
            if self.pending_close.is_some() || !self.views.contains_key(&source) {
                continue;
            }
            match request {
                WorkspaceRequest::NewTab => self.open_new_tab(window, cx),
                WorkspaceRequest::OpenSessionInNewTab { session_id } => {
                    match self.core.resume_session(&session_id) {
                        Ok(session) => {
                            let id = self.add_tab(session, cx);
                            self.focus_tab(id, window, cx);
                            self.notice = None;
                        }
                        Err(error) => {
                            self.notice = Some(format!("open session failed: {error}"));
                        }
                    }
                    cx.notify();
                }
            }
        }
    }

    fn render_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut strip = div()
            .id("tab-strip")
            .w_full()
            .h(px(40.))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .bg(rgb(BG))
            .border_b_1()
            .border_color(rgb(BORDER));
        strip = strip.child(
            div()
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .bg(rgb(ACCENT_SOFT))
                .border_1()
                .border_color(rgb(ACCENT_BORDER))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(ACCENT_TEXT))
                .child("H"),
        );
        let mut tabs_row = div()
            .id("tab-strip-tabs")
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .flex_1()
            .min_w(px(0.))
            .overflow_x_scroll();
        for meta in self.tabs.tabs() {
            let id = meta.id;
            let active = self.tabs.active_id() == Some(id);
            let activate = cx.listener(move |app: &mut GuiApp, _: &ClickEvent, window, cx| {
                app.activate_tab(id, window, cx);
            });
            let close = cx.listener(move |app: &mut GuiApp, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                app.request_close(id, window, cx);
            });
            let title = if meta.title.chars().count() > 26 {
                format!("{}…", meta.title.chars().take(25).collect::<String>())
            } else {
                meta.title.clone()
            };
            let indicator = if meta.running {
                Some(WARN)
            } else if meta.attention {
                Some(ERROR)
            } else {
                None
            };
            let mut tab = div()
                .id(("tab", id.0 as usize))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(30.))
                .px_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(if active { BORDER } else { BG }))
                .bg(rgb(if active { SURFACE } else { BG }))
                .cursor_pointer()
                .hover(move |style| {
                    style
                        .bg(rgb(if active { SURFACE_HI } else { SURFACE }))
                        .border_color(rgb(if active { BORDER_STRONG } else { BORDER }))
                })
                .on_click(activate);
            if let Some(color) = indicator {
                tab = tab.child(div().size(px(6.)).rounded_full().bg(rgb(color)));
            }
            tab = tab
                .child(
                    div()
                        .text_sm()
                        .font_weight(if active {
                            gpui::FontWeight::MEDIUM
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(rgb(if active { TEXT } else { SUBTLE }))
                        .child(title),
                )
                .child(
                    div()
                        .id(("tab-close", id.0 as usize))
                        .px_1()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(if active { MUTED } else { SUBTLE }))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(SURFACE_HI)).text_color(rgb(TEXT)))
                        .on_click(close)
                        .child("×"),
                );
            tabs_row = tabs_row.child(tab);
        }
        let new_tab = cx.listener(|app: &mut GuiApp, _: &ClickEvent, window, cx| {
            app.open_new_tab(window, cx);
        });
        tabs_row = tabs_row.child(
            div()
                .id("tab-new")
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_color(rgb(MUTED))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(SURFACE)).text_color(rgb(TEXT)))
                .on_click(new_tab)
                .child("＋"),
        );
        strip = strip.child(tabs_row);
        if let Some(notice) = &self.notice {
            strip = strip.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(rgb(SURFACE))
                    .border_1()
                    .border_color(rgb(if self.pending_close.is_some() {
                        WARN
                    } else {
                        BORDER
                    }))
                    .text_xs()
                    .text_color(rgb(if self.pending_close.is_some() {
                        WARN
                    } else {
                        MUTED
                    }))
                    .child(notice.clone()),
            );
        }
        strip
    }
}

impl Render for GuiApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_tabs(cx);
        if !self.pending_requests.is_empty() {
            cx.defer_in(window, |app, window, cx| app.process_requests(window, cx));
        }
        if let Some(meta) = self.tabs.active_meta() {
            let title = if meta.running {
                format!("● {} — Hilo", meta.title)
            } else {
                format!("{} — Hilo", meta.title)
            };
            window.set_window_title(&title);
        }
        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .key_context("HiloApp")
            .track_focus(&self.focus_handle)
            .on_key_down(
                cx.listener(|app: &mut GuiApp, event: &KeyDownEvent, window, cx| {
                    app.handle_key(event, window, cx);
                }),
            )
            .child(self.render_tab_strip(cx));
        if let Some(active) = self.tabs.active_id()
            && let Some(tab) = self.views.get(&active)
        {
            root = root.child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .child(tab.view.clone()),
            );
        }
        if let Some(id) = self.pending_close {
            let title = self
                .tabs
                .meta(id)
                .map(|meta| meta.title.clone())
                .unwrap_or_else(|| "this tab".into());
            let keep_click = cx.listener(|app: &mut GuiApp, _: &ClickEvent, _window, cx| {
                app.cancel_close(cx);
            });
            let close_click = cx.listener(|app: &mut GuiApp, _: &ClickEvent, window, cx| {
                app.confirm_close(window, cx);
            });
            root = root.child(
                div()
                    .id("close-confirm")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(gpui::rgba(0x000000b8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(440.))
                            .p_5()
                            .rounded_xl()
                            .bg(rgb(ELEVATED))
                            .border_1()
                            .border_color(rgb(BORDER_STRONG))
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .size(px(28.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded_full()
                                            .bg(rgb(0x2a1f10))
                                            .text_color(rgb(WARN))
                                            .child("!"),
                                    )
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT))
                                            .child(format!("Close \"{title}\"?")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .line_height(px(21.))
                                    .text_color(rgb(MUTED))
                                    .child("A turn is still running in this tab. Closing it cancels the turn and discards the tab's draft and queue."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(SUBTLE))
                                            .child("Enter / y closes · Esc / n keeps open"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap_2()
                                            .child(button(
                                                "close-confirm-cancel",
                                                "Keep open",
                                                MUTED,
                                                keep_click,
                                            ))
                                            .child(button(
                                                "close-confirm-close",
                                                "Cancel turn & close",
                                                ERROR,
                                                close_click,
                                            )),
                                    ),
                            ),
                    ),
            );
        }
        root
    }
}
