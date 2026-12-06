//! The docked Command Center requires the owned transcript renderer.
//! Its view stays in the workspace when focus moves to the conversation.

use super::App;
use super::agents_overview_view::AgentsOverviewView;
use super::sidebar::PaneFocus;
use crate::activation_key_guard::ActivationKeyGuard;
use crate::activation_key_guard::ActivationKeySuppression;
use crate::app_event::AppEvent;
use crate::app_event::ExitMode;
use crate::app_server_session::AppServerSession;
use crate::bottom_pane::BottomPaneView;
use crate::bottom_pane::CancellationEvent;
use crate::chatwidget::ChatWidget;
use crate::key_hint::KeyBinding;
use crate::key_hint::KeyBindingListExt;
use crate::render::renderable::Renderable;
use crate::tui::Tui;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use crossterm::event::MouseButton;
use crossterm::event::MouseEvent;
use crossterm::event::MouseEventKind;
use ratatui::layout::Constraint;
use ratatui::layout::Layout;
use ratatui::layout::Rect;

pub(super) fn dispatch_docked_key(
    view: &mut AgentsOverviewView,
    widget: &mut ChatWidget,
    key: KeyEvent,
    activation: Option<KeyBinding>,
) {
    view.handle_task_key(key, || {
        widget.set_view_transition_key_guard(ActivationKeyGuard::for_task_action(
            activation.unwrap_or_else(|| KeyBinding::from_event(key)),
            Instant::now(),
        ));
    });
}

const CENTER_WIDTH: u16 = 36;
// One column for the divider and one for padding before the conversation.
const GUTTER_WIDTH: u16 = 2;
const MIN_CHAT_WIDTH: u16 = 48;
const MIN_SPLIT_WIDTH: u16 = CENTER_WIDTH + GUTTER_WIDTH + MIN_CHAT_WIDTH;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Center,
    Conversation,
}

#[derive(Default)]
pub(super) struct Workspace {
    pub(super) view: Option<AgentsOverviewView>,
    /// None while the dock is closed.
    focus: Option<Pane>,
    pub(super) motion: super::pane_motion::PaneMotion,
    pub(super) fraction: Option<f64>,
    pub(super) width: Option<u16>,
}

impl Workspace {
    pub(super) fn is_open(&self) -> bool {
        self.focus.is_some()
    }

    pub(super) fn focus_center(&mut self) {
        self.focus = Some(Pane::Center);
        if let Some(view) = &self.view {
            view.follow_keyboard_selection();
        }
    }

    pub(super) fn replace_view(&mut self, mut view: AgentsOverviewView) {
        if self.focus == Some(Pane::Conversation)
            && let Some(previous) = &self.view
        {
            view.follow_changed_conversation(previous);
        }
        self.view = Some(view);
    }

    pub(super) fn selected_index(&self) -> Option<usize> {
        self.view.as_ref()?.selected_index()
    }
}

pub(super) fn center_width(width: i32, total: u16) -> u16 {
    width.clamp(
        24,
        i32::from(total.saturating_sub(MIN_CHAT_WIDTH + GUTTER_WIDTH).max(24)),
    ) as u16
}

impl App {
    /// Both blank gutter cells belong to the painted outer divider. The task
    /// details separator inside the center is not a workspace resize handle.
    /// 输入是整个终端的矩形；返回可供鼠标命中的分隔线矩形，没有可拖动的分隔线则返回 `None`。
    pub(super) fn center_divider_area(&self, viewport: Rect) -> Option<Rect> {
        let workspace = &self.agents_overview.workspace;
        // focus 为 Some(Conversation) 表示中心已打开但光标焦点在会话；None 表示中心关闭。
        // 有覆盖层、聊天视图中的弹窗、宽度不足，或动画进度未到 1 时，都不允许拖动。
        // 先查焦点，可避免中心已切到全屏、下一帧尚未画出时仍命中旧分隔线。
        if workspace.focus != Some(Pane::Conversation)
            || self.overlay.is_some()
            || self.chat_widget.has_active_view()
            || viewport.width < MIN_SPLIT_WIDTH
            || workspace.fraction != Some(1.0)
        {
            return None;
        }
        // command_center 记录上一帧实际绘制的位置；`?` 在没有绘制中心时直接返回 None。
        let center = self.conversation_frame.command_center?;
        // Between input and paint, only a captured drag may be ahead of the painted center.
        // right() 取矩形右边界，saturating_add() 防止加法溢出。确认留得下分隔线，且布局与画面一致。
        // 布尔值的 then(|| ...) 只在条件成立时构造分隔线矩形；已捕获的拖动允许布局暂时领先画面。
        (center.right().saturating_add(GUTTER_WIDTH) <= viewport.right()
            && (self.divider_drag.is_some() || self.workspace_areas(viewport).0 == Some(center)))
        .then(|| Rect::new(center.right(), center.y, GUTTER_WIDTH, center.height))
    }

    pub(super) fn workspace_center_owns_input(&self) -> bool {
        // 判断中心是否实际接管输入，不只看保存的焦点。覆盖层或聊天弹窗存在时，输入优先交给它们。
        self.agents_overview.workspace.focus == Some(Pane::Center)
            && self.overlay.is_none()
            && !self.chat_widget.has_active_view()
    }

    pub(super) fn workspace_chat_area(&self, viewport: Rect) -> Rect {
        if self.agents_overview.workspace.is_open()
            || self
                .agents_overview
                .workspace
                .fraction
                .is_some_and(|fraction| fraction > 0.0)
        {
            self.workspace_areas(viewport).1.unwrap_or_default()
        } else {
            viewport
        }
    }

    pub(super) fn workspace_areas(&self, viewport: Rect) -> (Option<Rect>, Option<Rect>) {
        // 返回值分别是 Command Center 和会话的绘制区域。先看输入焦点：
        // 聚焦时把整个视口交给 Command Center，不给会话分配区域，也不修改保存的侧栏宽度。
        if self.workspace_center_owns_input() {
            (Some(viewport), None)
        } else if viewport.width >= MIN_SPLIT_WIDTH {
            // 失焦后仍按原宽度门槛停靠（36 列左栏 + 2 列分隔间距 + 48 列会话）。
            // and_then() 在有拖动时调用 center_preview()，仅当前视口的左栏有效预览才返回 Some。
            // or() 在没有预览宽度时取上次保存的宽度，unwrap_or() 再兜底为默认的 36 列。
            let preferred = self
                .divider_drag
                .and_then(|drag| drag.center_preview(viewport))
                .or(self.agents_overview.workspace.width)
                .unwrap_or(CENTER_WIDTH);
            // center_width() 把左栏限制在可用宽度内，为分隔线和会话留空间。
            let width = center_width(i32::from(preferred), viewport.width);
            // Layout::horizontal().areas() 将视口切成左栏、分隔间距、会话三个 Rect。
            // Length 指定列数，Min 保证会话最小宽度；左栏用动画进度缩放后四舍五入到整列。
            // `_` 是不需要单独返回的分隔区，它的大小仍会占用布局空间。
            let [center, _, conversation] = Layout::horizontal([
                Constraint::Length(
                    (f64::from(width) * self.agents_overview.workspace.fraction.unwrap_or(1.0))
                        .round() as u16,
                ),
                Constraint::Length(GUTTER_WIDTH),
                Constraint::Min(MIN_CHAT_WIDTH),
            ])
            .areas(viewport);
            (Some(center), Some(conversation))
        } else {
            // 窄屏放不下两栏，焦点回到会话时只显示会话。
            (None, Some(viewport))
        }
    }

    pub(super) fn focus_workspace_composer(&mut self, tui: &mut Tui) {
        if self.agents_overview.workspace.is_open() {
            self.agents_overview.workspace.focus = Some(Pane::Conversation);
        }
        if self.panel_focus() == Some(PaneFocus::Sidebar) {
            let pane = self.sidebar_mut();
            if let Some(content) = pane.visible_content() {
                pane.show(content, PaneFocus::Main);
            }
        }
        self.cancel_transcript_browsing(tui);
        self.transcript_view.end_select_mode();
        self.transcript_view.end_selection(&self.transcript_cells);
        self.transcript_view.cancel_search();
        self.transcript_view.clear_activity_focus();
        self.cancel_pending_key_chord();
    }

    pub(super) async fn handle_workspace_key(
        &mut self,
        tui: &mut Tui,
        app_server: &mut AppServerSession,
        mut key: KeyEvent,
    ) {
        if self.should_recover_vim_insert_escape(tui, key)
            && let Some(view) = &mut self.agents_overview.workspace.view
        {
            view.handle_key_event(KeyCode::Esc.into());
            key.modifiers.remove(KeyModifiers::ALT);
        }
        let Some(key) = self.route_key_chord_event(tui, key) else {
            return;
        };
        if self.handle_voice_toggle_key(tui, key).await {
            return;
        }
        if self
            .agents_overview
            .workspace
            .view
            .as_ref()
            .is_some_and(|view| !view.owns_nested_input())
            && !self.keymap.agents_binding_matches(key)
        {
            let bindings = &self.keymap.app;
            let main = bindings.focus_main_composer.is_pressed(key);
            if main || bindings.focus_pane_right.is_pressed(key) {
                if key.kind == crossterm::event::KeyEventKind::Press
                    && self
                        .agents_overview
                        .workspace
                        .view
                        .as_ref()
                        .is_some_and(|view| view.can_return_to_chat)
                {
                    let activation = self
                        .routed_key_activation
                        .take()
                        .unwrap_or_else(|| KeyBinding::from_event(key));
                    if main && let Err(err) = self.focus_main_composer(tui, app_server).await {
                        self.chat_widget.add_error_message(err.to_string());
                        return;
                    }
                    self.focus_workspace_composer(tui);
                    self.chat_widget.suppress_current_view_key_until_release(
                        activation,
                        Instant::now(),
                        ActivationKeySuppression::ViewTransition,
                    );
                    tui.frame_requester().schedule_frame();
                }
                return;
            }
            if bindings.open_agents.is_pressed(key) || bindings.focus_pane_left.is_pressed(key) {
                return;
            }
        }
        let Some(view) = &mut self.agents_overview.workspace.view else {
            return;
        };
        if !view.owns_nested_input() && self.keymap.app.select_transcript.is_pressed(key) {
            self.focus_workspace_composer(tui);
            self.transcript_view
                .begin_select_mode(&self.transcript_cells);
        } else {
            if crate::key_hint::ctrl(KeyCode::Char('c')).is_press(key) {
                if view.on_ctrl_c() == CancellationEvent::NotHandled {
                    self.app_event_tx
                        .send(AppEvent::Exit(ExitMode::ShutdownFirst));
                }
            } else {
                let activation = self.routed_key_activation;
                // The destination widget inherits this guard, including during a slow resume.
                if self.keymap.list.action_for(key) == Some(crate::keymap::ListAction::Accept) {
                    let activation = self
                        .routed_key_activation
                        .take()
                        .unwrap_or_else(|| crate::key_hint::KeyBinding::from_event(key));
                    self.chat_widget.suppress_current_view_key_until_release(
                        activation,
                        std::time::Instant::now(),
                        crate::activation_key_guard::ActivationKeySuppression::ReportedRepeats,
                    );
                }
                dispatch_docked_key(view, &mut self.chat_widget, key, activation);
            }
            if view.is_complete() {
                self.agents_overview.workspace.focus = None;
                self.focus_workspace_composer(tui);
                self.conversation_frame = Default::default();
            }
        }
        tui.frame_requester().schedule_frame();
    }

    pub(super) fn handle_workspace_mouse(&mut self, tui: &mut Tui, mouse: MouseEvent) -> bool {
        if !self.agents_overview.workspace.is_open()
            || self.overlay.is_some()
            || self.chat_widget.has_active_view()
        {
            return false;
        }
        let viewport: Rect = tui.terminal.last_known_screen_size.into();
        let center_was_focused = self.agents_overview.workspace.focus == Some(Pane::Center);
        // The press chose the owner. Let its selection finish even outside its pane.
        if matches!(mouse.kind, MouseEventKind::Drag(_) | MouseEventKind::Up(_)) {
            return center_was_focused;
        }

        let (center, conversation) = self.workspace_areas(viewport);
        let point = (mouse.column, mouse.row).into();
        let pressed = matches!(mouse.kind, MouseEventKind::Down(_));
        if center.is_some_and(|rect| rect.contains(point)) {
            if pressed {
                self.agents_overview.workspace.focus_center();
                self.cancel_pending_key_chord();
                if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                    && let Some(view) = &mut self.agents_overview.workspace.view
                {
                    view.click_row(point);
                }
            }
            if pressed
                || self
                    .agents_overview
                    .workspace
                    .view
                    .as_ref()
                    .is_some_and(|view| view.scroll_mouse(mouse))
            {
                tui.frame_requester().schedule_frame();
            }
            return true;
        }
        // is_some_and() 在有会话矩形时用 contains(point) 做命中检测，没有矩形时返回 false。
        // 取反后，命中会话返回 false，表示本处理器没有消费事件，交给会话继续处理；
        // 命中分隔间隙或没有可见会话时返回 true，避免点击穿透到隐藏的会话。
        !conversation.is_some_and(|rect| rect.contains(point))
    }

    pub(super) fn paint_command_center(
        &mut self,
        frame: &mut crate::custom_terminal::Frame<'_>,
        center: Rect,
        conversation: Option<Rect>,
        frames: &crate::tui::FrameRequester,
        hint_focus: crate::footer_hint::HintFocus,
    ) {
        // 单独检查绘制时的输入归属：只有中心实际接管输入时才清除会话光标；
        // 若仍有会话区域，这个值也用于标记停靠的中心是否聚焦。
        let center_focused = self.workspace_center_owns_input();
        frame
            .image_placements
            .retain(|image| !center.intersects(image.area));
        if center_focused {
            frame.cursor_position = None;
        }
        let area = center;
        if let Some(view) = &mut self.agents_overview.workspace.view {
            view.dock_focused = conversation.map(|_| center_focused);
            view.hint_focus = hint_focus;
            view.dock_motion = Some((
                crate::motion::MotionMode::from_animations_enabled(
                    self.local_settings.tui.animations,
                ),
                frames.clone(),
            ));
            view.render(area, frame.buffer);
            if hint_focus.is_active() {
                frame.cursor_position = view.cursor_pos(area).map(Into::into);
                frame.set_cursor_style(view.cursor_style(area));
            }
        }
    }
}
