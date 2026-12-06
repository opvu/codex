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
use codex_protocol::ThreadId;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;
use crossterm::event::MouseButton;
use crossterm::event::MouseEvent;
use crossterm::event::MouseEventKind;
use ratatui::buffer::Buffer;
use ratatui::buffer::CellDiffOption;
use ratatui::buffer::CellWidth;
use ratatui::layout::Rect;

pub(super) fn dispatch_docked_key(
    view: &mut AgentsOverviewView,
    widget: &mut ChatWidget,
    key: KeyEvent,
    activation: Option<KeyBinding>,
) {
    // 工作区允许左箭头关闭停靠。回调安装既有的重复键保护，防止按住左箭头又打开中心。
    view.handle_task_key(key, /*supports_dock*/ true, || {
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

/// 只保存中心已绘制的终端单元格；退出期间它不参与布局，也不响应输入。
struct CenterExit {
    cells: Buffer,
    motion: super::pane_motion::PaneMotion,
}

#[derive(Default)]
pub(super) struct Workspace {
    pub(super) view: Option<AgentsOverviewView>,
    /// None while the dock is closed.
    focus: Option<Pane>,
    motion: super::pane_motion::PaneMotion,
    painted_width: u16,
    viewport_width: Option<u16>,
    pending_exit: Option<(ThreadId, Option<Buffer>)>,
    center_exit: Option<CenterExit>,
    pub(super) width: Option<u16>,
}

impl Workspace {
    pub(super) fn is_open(&self) -> bool {
        self.focus.is_some()
    }

    pub(super) fn focus_center(&mut self) {
        // 会话重新打开中心时，旧中心的向右退出层不应盖住新画面。
        self.center_exit = None;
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
    /// 在异步加载会话之前保留中心画面。没有动画或还没画出中心时，只记住要隐藏哪个会话的左栏。
    pub(super) fn prepare_workspace_task_exit(&mut self, tui: &Tui, thread_id: ThreadId) {
        let previous = tui.terminal.previous_buffer();
        let cells = self
            .conversation_frame
            .command_center
            .filter(|area| {
                self.local_settings.tui.animations
                    && !area.is_empty()
                    && previous.area.intersection(*area) == *area
            })
            .map(|area| {
                let mut cells = Buffer::empty(area);
                for pos in area.positions() {
                    cells[pos] = previous[pos].clone();
                }
                cells
            });
        self.agents_overview.workspace.pending_exit = Some((thread_id, cells));
    }

    /// 清理失败、取消或已经处理完的打开请求；thread_id 不匹配时保留其他会话的请求。
    pub(super) fn discard_workspace_task_exit(&mut self, thread_id: ThreadId) {
        self.agents_overview
            .workspace
            .pending_exit
            .take_if(|(id, _)| *id == thread_id);
    }

    pub(super) fn focus_workspace_opened_task(&mut self, tui: &mut Tui, thread_id: ThreadId) {
        let workspace = &mut self.agents_overview.workspace;
        if let Some((_, cells)) = workspace.pending_exit.take_if(|(id, _)| *id == thread_id) {
            // 立即关闭停靠布局，让会话用最终宽度；CenterExit 仅在绘制阶段盖在会话上。
            workspace.focus = None;
            workspace.painted_width = 0;
            workspace.motion.advance_to(0.0, None);
            workspace.center_exit = cells.map(|cells| CenterExit {
                cells,
                motion: Default::default(),
            });
        }
        self.focus_workspace_composer(tui);
        tui.frame_requester().schedule_frame();
    }

    /// Both blank gutter cells belong to the painted outer divider. The task
    /// details separator inside the center is not a workspace resize handle.
    /// 输入是整个终端的矩形；返回可供鼠标命中的分隔线矩形，没有可拖动的分隔线则返回 `None`。
    pub(super) fn center_divider_area(&self, viewport: Rect) -> Option<Rect> {
        let workspace = &self.agents_overview.workspace;
        // focus 为 Some(Conversation) 表示中心已打开但光标焦点在会话；None 表示中心关闭。
        // 有覆盖层、聊天视图中的弹窗、宽度不足，或动画还没到目标时，都不允许拖动。
        // 先查焦点，可避免中心已切到全屏、下一帧尚未画出时仍命中旧分隔线。
        if workspace.focus != Some(Pane::Conversation)
            || self.overlay.is_some()
            || self.chat_widget.has_active_view()
            || viewport.width < MIN_SPLIT_WIDTH
            || !workspace.motion.is_settled()
        {
            return None;
        }
        // command_center 记录上一帧实际绘制的位置；`?` 在没有绘制中心时直接返回 None。
        let center = self.conversation_frame.command_center?;
        // Between input and paint, only a captured drag may be ahead of the painted center.
        // right() 取矩形右边界，saturating_add() 防止加法溢出。确认留得下分隔线，且布局与画面一致。
        // 布尔值的 then(|| ...) 只在条件成立时构造分隔线矩形；已捕获的拖动允许布局暂时领先画面。
        (center.right().saturating_add(GUTTER_WIDTH) <= viewport.right()
            && (self.divider_drag.is_some()
                || (center.width == self.workspace_target_width(viewport)
                    && self.workspace_areas(viewport).0 == Some(center))))
        .then(|| Rect::new(center.right(), center.y, GUTTER_WIDTH, center.height))
    }

    pub(super) fn workspace_center_owns_input(&self) -> bool {
        // 判断中心是否实际接管输入，不只看保存的焦点。覆盖层或聊天弹窗存在时，输入优先交给它们。
        self.agents_overview.workspace.focus == Some(Pane::Center)
            && self.overlay.is_none()
            && !self.chat_widget.has_active_view()
    }

    pub(super) fn workspace_chat_area(&self, viewport: Rect) -> Rect {
        self.workspace_areas(viewport).1.unwrap_or_default()
    }

    fn workspace_target_width(&self, viewport: Rect) -> u16 {
        // 返回动画终点的列数，而不是本帧已经画出的列数。聚焦优先于分栏门槛。
        if self.workspace_center_owns_input() {
            return viewport.width;
        }
        if !self.agents_overview.workspace.is_open() || viewport.width < MIN_SPLIT_WIDTH {
            return 0;
        }
        // 失焦后按原门槛停靠。依次取拖动预览、保存的宽度、36 列默认值；center_width()
        // 限制最终宽度，为分隔线和会话留足空间。动画不会改写 workspace.width。
        let preferred = self
            .divider_drag
            .and_then(|drag| drag.center_preview(viewport))
            .or(self.agents_overview.workspace.width)
            .unwrap_or(CENTER_WIDTH);
        center_width(i32::from(preferred), viewport.width)
    }

    pub(super) fn advance_workspace_layout(
        &mut self,
        viewport: Rect,
        frames: &crate::tui::FrameRequester,
    ) {
        let target = self.workspace_target_width(viewport);
        let workspace = &mut self.agents_overview.workspace;
        // replace() 返回上次的终端宽度。终端调整、拖动和弹窗需要立刻应用新布局；
        // 其他切换向新目标滑动，由 PaneMotion 自行调度下一帧。
        let resized = workspace
            .viewport_width
            .replace(viewport.width)
            .is_some_and(|old| old != viewport.width);
        let animate = self.local_settings.tui.animations
            && !resized
            && self.divider_drag.is_none()
            && self.overlay.is_none()
            && !self.chat_widget.has_active_view();
        workspace.painted_width = workspace
            .motion
            .advance_to(f64::from(target), animate.then(|| frames.clone()))
            .round() as u16;
    }

    pub(super) fn workspace_areas(&self, viewport: Rect) -> (Option<Rect>, Option<Rect>) {
        let workspace = &self.agents_overview.workspace;
        // 鼠标和渲染共用上次推进后实际画出的列数。视口已变但还没画时，直接用新尺寸的终点。
        let width = if workspace.viewport_width == Some(viewport.width) {
            workspace.painted_width
        } else {
            self.workspace_target_width(viewport)
        };
        if width == 0 {
            return (None, Some(viewport));
        }
        if width == viewport.width {
            return (Some(viewport), None);
        }
        // 滑动时会话可以暂时小于最小停靠宽度；两边都可见时才留间距，至少给会话保留一列。
        let remaining = viewport.width - width;
        let gap = GUTTER_WIDTH.min(remaining - 1);
        let center = Rect { width, ..viewport };
        let conversation = Rect::new(
            center.right() + gap,
            viewport.y,
            remaining - gap,
            viewport.height,
        );
        (Some(center), Some(conversation))
    }

    /// 推进独立的退出层，返回本帧它覆盖的终端矩形。没有退出层或动画结束时返回 None。
    pub(super) fn advance_workspace_exit(
        &mut self,
        viewport: Rect,
        frames: &crate::tui::FrameRequester,
    ) -> Option<Rect> {
        let workspace = &mut self.agents_overview.workspace;
        let exit = workspace.center_exit.as_mut()?;
        let offset = if self.local_settings.tui.animations
            && self.overlay.is_none()
            && !self.chat_widget.has_active_view()
            && viewport.intersection(exit.cells.area) == exit.cells.area
        {
            // PaneMotion 返回 0 到 1 的进度。乘视口宽度得到右移列数，沿用同一缓动和重绘频率。
            (exit.motion.advance(/*open*/ true, Some(frames.clone())) * f64::from(viewport.width))
                .round() as u16
        } else {
            viewport.width
        };
        if offset == viewport.width {
            workspace.center_exit = None;
            return None;
        }
        let area = exit.cells.area;
        Some(viewport.intersection(Rect {
            x: area.x.saturating_add(offset),
            ..area
        }))
    }

    pub(super) fn paint_workspace_exit(
        &self,
        frame: &mut crate::custom_terminal::Frame<'_>,
        area: Rect,
    ) {
        let Some(exit) = &self.agents_overview.workspace.center_exit else {
            return;
        };
        let viewport = frame.area();
        let source = &exit.cells;
        for y in area.top()..area.bottom() {
            // 清掉被左边界切开的会话宽字符，避免残留的半个字符在浮层上方覆盖一列。
            let mut x = viewport.left();
            while x < area.left() {
                let cell = &mut frame.buffer[(x, y)];
                let next = x.saturating_add(cell.cell_width().max(1));
                if next > area.left() {
                    cell.set_symbol(" ").set_diff_option(CellDiffOption::None);
                }
                x = next;
            }
            for dx in 0..area.width {
                let mut cell = source[(source.area.x + dx, y)].clone();
                // 右边被裁掉的宽字符只保留背景，不能写到视口外或换到下一行。
                if cell.cell_width() > area.width - dx {
                    cell.set_symbol(" ").set_diff_option(CellDiffOption::None);
                }
                frame.buffer[(area.x + dx, y)] = cell;
            }
        }
        // 像素图由终端单独绘制，不能依赖字符覆盖；光标也只在未被盖住时显示。
        frame
            .image_placements
            .retain(|image| !area.intersects(image.area));
        if frame.cursor_position.is_some_and(|pos| area.contains(pos)) {
            frame.cursor_position = None;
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
        if (!self.agents_overview.workspace.is_open()
            && self.conversation_frame.command_center.is_none())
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
            // 关闭后的剩余画面只用于过渡，不再响应点击，也不能让事件穿透到会话。
            if !self.agents_overview.workspace.is_open() {
                return true;
            }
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
        center_was_focused || !conversation.is_some_and(|rect| rect.contains(point))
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
