//! A bounded, scrollable flat-row tree for the local NWD navigation bridge.
//!
//! The host owns tree loading, filtering and reveal policy. This widget only
//! draws the rows the host has made visible and returns typed row actions.

use makepad_widgets::*;

const ROW_HEIGHT: f64 = 34.0;
const MAX_ROWS: usize = 20_000;
const MAX_PATH_DEPTH: usize = 512;
const MAX_LABEL_CHARS: usize = 2_048;
const MAX_DETAIL_CHARS: usize = 4_096;
const INDENT: f64 = 15.0;
const DISCLOSURE_SIZE: f64 = 12.0;

script_mod! {
    use mod.prelude.widgets.*
    use mod.draw

    mod.widgets.NwdTreeBase = #(NwdTree::register_widget(vm))
    mod.widgets.NwdTree = set_type_default() do mod.widgets.NwdTreeBase{
        width: Fill
        height: Fill
        draw_bg: mod.draw.DrawColor{color: #x151b22 draw_depth: 0.0}
        draw_row: mod.draw.DrawColor{color: #x202a35 draw_depth: 1.0}
        draw_hover: mod.draw.DrawColor{color: #x283542 draw_depth: 1.1}
        draw_selected: mod.draw.DrawColor{color: #x183e4a draw_depth: 1.1}
        draw_focus: mod.draw.DrawColor{color: #x2d8190 draw_depth: 1.2}
        draw_guide: mod.draw.DrawColor{color: #x35424e draw_depth: 1.3}
        draw_disclosure: mod.draw.DrawColor{color: #x8fa0ae draw_depth: 1.4}
        draw_label: mod.draw.DrawText{
            color: #xe8eef5
            draw_depth: 2.0
            text_style: theme.font_regular{font_size: 11.5}
            text_overflow: TextOverflow.Clip
            max_lines: 1
        }
        draw_detail: mod.draw.DrawText{
            color: #x9eacba
            draw_depth: 2.0
            text_style: theme.font_regular{font_size: 9.5}
            text_overflow: TextOverflow.Clip
            max_lines: 1
        }
        draw_special: mod.draw.DrawText{
            color: #x57c4d1
            draw_depth: 2.0
            text_style: theme.font_regular{font_size: 11.0}
            text_overflow: TextOverflow.Clip
            max_lines: 1
        }
        draw_scroll_track: mod.draw.DrawColor{color: #x25303a draw_depth: 1.5}
        draw_scroll_thumb: mod.draw.DrawColor{color: #x687987 draw_depth: 1.6}
    }
}

/// The host's row category. The widget does not infer child data from labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NwdTreeRowKind {
    #[default]
    Node,
    /// A lazy-load affordance whose `path` is the parent branch to continue.
    LoadMore,
    /// A search hit whose full `path` can be selected and revealed by the host.
    SearchResult,
    /// A non-interactive information or empty-state row.
    Status,
}

/// A single visible row supplied by the navigation state owner.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NwdTreeRow {
    pub path: Vec<i32>,
    pub label: String,
    pub detail: Option<String>,
    pub depth: u16,
    pub kind: NwdTreeRowKind,
    pub has_children: bool,
    pub expanded: bool,
    pub selected: bool,
}

impl NwdTreeRow {
    pub fn node(
        path: Vec<i32>,
        label: impl Into<String>,
        depth: u16,
        has_children: bool,
        expanded: bool,
        selected: bool,
    ) -> Self {
        Self {
            path,
            label: label.into(),
            detail: None,
            depth,
            kind: NwdTreeRowKind::Node,
            has_children,
            expanded,
            selected,
        }
    }

    pub fn load_more(path: Vec<i32>, label: impl Into<String>, depth: u16) -> Self {
        Self {
            path,
            label: label.into(),
            detail: None,
            depth,
            kind: NwdTreeRowKind::LoadMore,
            ..Self::default()
        }
    }

    pub fn search_result(path: Vec<i32>, label: impl Into<String>, detail: Option<String>) -> Self {
        Self {
            path,
            label: label.into(),
            detail,
            kind: NwdTreeRowKind::SearchResult,
            ..Self::default()
        }
    }

    pub fn status(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            kind: NwdTreeRowKind::Status,
            ..Self::default()
        }
    }
}

/// User intent emitted by the view. The host performs every model operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NwdTreeAction {
    #[default]
    None,
    Expand {
        path: Vec<i32>,
    },
    Collapse {
        path: Vec<i32>,
    },
    Select {
        path: Vec<i32>,
    },
    ToggleSelected {
        path: Vec<i32>,
    },
    LoadMore {
        path: Vec<i32>,
    },
    SearchResult {
        path: Vec<i32>,
    },
}

#[derive(Clone, Copy)]
struct DrawnRow {
    index: usize,
    rect: Rect,
    disclosure: Option<Rect>,
}

#[derive(Script, ScriptHook, Widget)]
pub struct NwdTree {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[layout]
    layout: Layout,
    #[live]
    draw_bg: DrawColor,
    #[live]
    draw_row: DrawColor,
    #[live]
    draw_hover: DrawColor,
    #[live]
    draw_selected: DrawColor,
    #[live]
    draw_focus: DrawColor,
    #[live]
    draw_guide: DrawColor,
    #[live]
    draw_disclosure: DrawColor,
    #[live]
    draw_label: DrawText,
    #[live]
    draw_detail: DrawText,
    #[live]
    draw_special: DrawText,
    #[live]
    draw_scroll_track: DrawColor,
    #[live]
    draw_scroll_thumb: DrawColor,
    #[area]
    #[redraw]
    #[rust]
    area: Area,
    #[rust]
    rows: Vec<NwdTreeRow>,
    #[rust]
    drawn_rows: Vec<DrawnRow>,
    #[rust]
    hover_row: Option<usize>,
    #[rust]
    focus_row: Option<usize>,
    #[rust]
    scroll_y: f64,
    #[rust]
    viewport: Option<Rect>,
}

impl NwdTree {
    /// Replace the visible model slice. The host remains authoritative for
    /// expansion, loaded branches, selected objects and search reveal state.
    pub fn set_rows(&mut self, cx: &mut Cx, rows: Vec<NwdTreeRow>) {
        let focus_key = self
            .focus_row
            .and_then(|index| self.rows.get(index))
            .map(|row| (row.kind, row.path.clone()));
        self.rows = sanitize_rows(rows);
        self.drawn_rows.clear();
        self.hover_row = None;
        self.focus_row = focus_key
            .and_then(|(kind, path)| {
                self.rows
                    .iter()
                    .position(|row| row.kind == kind && row.path == path)
            })
            .or_else(|| self.rows.iter().position(|row| row.selected));
        if let Some(viewport) = self.viewport {
            self.keep_focus_visible(viewport.size.y);
        }
        self.area.redraw(cx);
    }

    fn emit(&self, cx: &mut Cx, action: NwdTreeAction) {
        if !matches!(action, NwdTreeAction::None) {
            cx.widget_action(self.uid, action);
        }
    }

    fn max_scroll(&self, viewport_height: f64) -> f64 {
        (self.rows.len() as f64 * ROW_HEIGHT - viewport_height).max(0.0)
    }

    fn keep_focus_visible(&mut self, viewport_height: f64) {
        let Some(index) = self.focus_row else {
            self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll(viewport_height));
            return;
        };
        let top = index as f64 * ROW_HEIGHT;
        let bottom = top + ROW_HEIGHT;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if bottom > self.scroll_y + viewport_height {
            self.scroll_y = bottom - viewport_height;
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll(viewport_height));
    }

    fn focus(&mut self, cx: &mut Cx, index: usize) {
        if index >= self.rows.len() {
            return;
        }
        self.focus_row = Some(index);
        if let Some(viewport) = self.viewport {
            self.keep_focus_visible(viewport.size.y);
        }
        self.area.redraw(cx);
    }

    fn row_at(&self, abs: Vec2d) -> Option<DrawnRow> {
        self.drawn_rows
            .iter()
            .copied()
            .find(|row| row.rect.contains(abs))
    }

    fn activate(&self, cx: &mut Cx, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let action = match row.kind {
            NwdTreeRowKind::Node => NwdTreeAction::Select {
                path: row.path.clone(),
            },
            NwdTreeRowKind::LoadMore => NwdTreeAction::LoadMore {
                path: row.path.clone(),
            },
            NwdTreeRowKind::SearchResult => NwdTreeAction::SearchResult {
                path: row.path.clone(),
            },
            NwdTreeRowKind::Status => NwdTreeAction::None,
        };
        self.emit(cx, action);
    }

    fn toggle_selected(&self, cx: &mut Cx, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if matches!(
            row.kind,
            NwdTreeRowKind::Node | NwdTreeRowKind::SearchResult
        ) {
            self.emit(
                cx,
                NwdTreeAction::ToggleSelected {
                    path: row.path.clone(),
                },
            );
        }
    }

    fn toggle_branch(&self, cx: &mut Cx, index: usize) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if row.kind != NwdTreeRowKind::Node || !row.has_children {
            return;
        }
        let action = if row.expanded {
            NwdTreeAction::Collapse {
                path: row.path.clone(),
            }
        } else {
            NwdTreeAction::Expand {
                path: row.path.clone(),
            }
        };
        self.emit(cx, action);
    }

    fn move_focus(&mut self, cx: &mut Cx, step: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() - 1;
        let index = match self.focus_row {
            Some(at) => (at as isize + step).clamp(0, last as isize) as usize,
            None if step >= 0 => 0,
            None => last,
        };
        self.focus(cx, index);
    }

    fn move_to_parent(&mut self, cx: &mut Cx) {
        let Some(index) = self.focus_row else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        let mut parent = row.path.clone();
        if parent.pop().is_none() {
            return;
        }
        if let Some(at) = self.rows.iter().position(|candidate| {
            candidate.kind == NwdTreeRowKind::Node && candidate.path == parent
        }) {
            self.focus(cx, at);
        }
    }
}

impl Widget for NwdTree {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, _scope: &mut Scope) {
        match event.hits(cx, self.area) {
            Hit::FingerHoverIn(fe) | Hit::FingerHoverOver(fe) => {
                let next = self.row_at(fe.abs).map(|row| row.index);
                if next != self.hover_row {
                    self.hover_row = next;
                    cx.set_cursor(if next.is_some() {
                        MouseCursor::Hand
                    } else {
                        MouseCursor::Default
                    });
                    self.area.redraw(cx);
                }
            }
            Hit::FingerHoverOut(_) => {
                if self.hover_row.take().is_some() {
                    self.area.redraw(cx);
                }
            }
            Hit::FingerDown(fe) if fe.is_primary_hit() => {
                cx.set_key_focus(self.area);
                if let Some(hit) = self.row_at(fe.abs) {
                    self.focus(cx, hit.index);
                    if hit.disclosure.is_some_and(|rect| rect.contains(fe.abs)) {
                        self.toggle_branch(cx, hit.index);
                    } else if fe.modifiers.control
                        && self.rows.get(hit.index).is_some_and(|row| {
                            matches!(
                                row.kind,
                                NwdTreeRowKind::Node | NwdTreeRowKind::SearchResult
                            )
                        })
                    {
                        self.toggle_selected(cx, hit.index);
                    } else {
                        self.activate(cx, hit.index);
                    }
                }
            }
            Hit::FingerScroll(fe) => {
                let height = self
                    .viewport
                    .map(|rect| rect.size.y)
                    .unwrap_or(fe.rect.size.y);
                self.scroll_y = (self.scroll_y - fe.scroll.y * ROW_HEIGHT * 2.0)
                    .clamp(0.0, self.max_scroll(height));
                self.area.redraw(cx);
            }
            Hit::KeyFocus(_) | Hit::KeyFocusLost(_) => self.area.redraw(cx),
            Hit::KeyDown(ke) => match ke.key_code {
                KeyCode::ArrowDown => self.move_focus(cx, 1),
                KeyCode::ArrowUp => self.move_focus(cx, -1),
                KeyCode::Home if !self.rows.is_empty() => self.focus(cx, 0),
                KeyCode::End if !self.rows.is_empty() => self.focus(cx, self.rows.len() - 1),
                KeyCode::ArrowRight => {
                    if let Some(index) = self.focus_row {
                        if let Some(row) = self.rows.get(index) {
                            if row.kind == NwdTreeRowKind::Node && row.has_children {
                                if !row.expanded {
                                    self.toggle_branch(cx, index);
                                } else if let Some(child) = self.rows.get(index + 1) {
                                    if child.depth > row.depth {
                                        self.focus(cx, index + 1);
                                    }
                                }
                            }
                        }
                    }
                }
                KeyCode::ArrowLeft => {
                    if let Some(index) = self.focus_row {
                        if self.rows.get(index).is_some_and(|row| {
                            row.kind == NwdTreeRowKind::Node && row.has_children && row.expanded
                        }) {
                            self.toggle_branch(cx, index);
                        } else {
                            self.move_to_parent(cx);
                        }
                    }
                }
                KeyCode::Space if ke.modifiers.control => {
                    if let Some(index) = self.focus_row {
                        self.toggle_selected(cx, index);
                    }
                }
                KeyCode::ReturnKey | KeyCode::Space => {
                    if let Some(index) = self.focus_row {
                        self.activate(cx, index);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout.with_clip(true, true));
        let viewport = cx.turtle().rect();
        self.viewport = Some(viewport);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll(viewport.size.y));
        self.drawn_rows.clear();
        self.draw_bg.draw_abs(cx, viewport);

        let total_height = self.rows.len() as f64 * ROW_HEIGHT;
        let first = ((self.scroll_y / ROW_HEIGHT).floor() as usize).min(self.rows.len());
        let end = (((self.scroll_y + viewport.size.y) / ROW_HEIGHT).ceil() as usize + 1)
            .min(self.rows.len());
        let keyed = cx.cx.cx.has_key_focus(self.area);

        for index in first..end {
            let row = &self.rows[index];
            let y = viewport.pos.y + index as f64 * ROW_HEIGHT - self.scroll_y;
            let row_rect = Rect {
                pos: dvec2(viewport.pos.x, y),
                size: dvec2(viewport.size.x, ROW_HEIGHT),
            };
            if row.selected {
                self.draw_selected.draw_abs(cx, row_rect);
            } else if self.hover_row == Some(index) {
                self.draw_hover.draw_abs(cx, row_rect);
            } else {
                self.draw_row.draw_abs(cx, row_rect);
            }
            if keyed && self.focus_row == Some(index) {
                self.draw_focus.draw_abs(
                    cx,
                    Rect {
                        pos: dvec2(row_rect.pos.x, y + ROW_HEIGHT - 2.0),
                        size: dvec2((row_rect.size.x - 5.0).max(0.0), 1.0),
                    },
                );
            }

            let depth = usize::from(row.depth).min(32);
            for level in 0..depth {
                let x = viewport.pos.x + 12.0 + level as f64 * INDENT;
                self.draw_guide.draw_abs(
                    cx,
                    Rect {
                        pos: dvec2(x, y + 1.0),
                        size: dvec2(1.0, ROW_HEIGHT - 2.0),
                    },
                );
            }

            let disclosure = if row.kind == NwdTreeRowKind::Node && row.has_children {
                let x = viewport.pos.x + 7.0 + depth as f64 * INDENT;
                let rect = Rect {
                    pos: dvec2(x, y + (ROW_HEIGHT - DISCLOSURE_SIZE) * 0.5),
                    size: dvec2(DISCLOSURE_SIZE, DISCLOSURE_SIZE),
                };
                let inset = 3.0;
                self.draw_disclosure.draw_abs(
                    cx,
                    Rect {
                        pos: dvec2(rect.pos.x + inset, rect.pos.y + DISCLOSURE_SIZE * 0.5),
                        size: dvec2(DISCLOSURE_SIZE - inset * 2.0, 1.0),
                    },
                );
                if !row.expanded {
                    self.draw_disclosure.draw_abs(
                        cx,
                        Rect {
                            pos: dvec2(rect.pos.x + DISCLOSURE_SIZE * 0.5, rect.pos.y + inset),
                            size: dvec2(1.0, DISCLOSURE_SIZE - inset * 2.0),
                        },
                    );
                }
                Some(rect)
            } else {
                None
            };

            let left = viewport.pos.x + 8.0 + depth as f64 * INDENT;
            let text_x = if disclosure.is_some() {
                left + DISCLOSURE_SIZE + 5.0
            } else {
                left + 4.0
            };
            let text_width = (viewport.pos.x + viewport.size.x - text_x - 8.0).max(0.0);
            let label_pos = if row.detail.is_some() {
                y + 4.0
            } else {
                y + 10.0
            };
            let label_walk = Walk {
                abs_pos: Some(dvec2(text_x, label_pos)),
                width: Size::Fixed(text_width),
                height: Size::Fixed(16.0),
                ..Walk::default()
            };
            if matches!(
                row.kind,
                NwdTreeRowKind::LoadMore | NwdTreeRowKind::SearchResult
            ) {
                self.draw_special
                    .draw_walk(cx, label_walk, Align { x: 0.0, y: 0.5 }, &row.label);
            } else {
                self.draw_label
                    .draw_walk(cx, label_walk, Align { x: 0.0, y: 0.5 }, &row.label);
            }
            if let Some(detail) = row.detail.as_deref() {
                self.draw_detail.draw_walk(
                    cx,
                    Walk {
                        abs_pos: Some(dvec2(text_x, y + 20.0)),
                        width: Size::Fixed(text_width),
                        height: Size::Fixed(12.0),
                        ..Walk::default()
                    },
                    Align { x: 0.0, y: 0.5 },
                    detail,
                );
            }

            self.drawn_rows.push(DrawnRow {
                index,
                rect: row_rect,
                disclosure,
            });
        }

        if total_height > viewport.size.y && viewport.size.y > 2.0 {
            let track = Rect {
                pos: dvec2(viewport.pos.x + viewport.size.x - 4.0, viewport.pos.y),
                size: dvec2(3.0, viewport.size.y),
            };
            self.draw_scroll_track.draw_abs(cx, track);
            let thumb_height = (viewport.size.y * viewport.size.y / total_height)
                .max(18.0)
                .min(viewport.size.y);
            let thumb_y = viewport.pos.y
                + (viewport.size.y - thumb_height)
                    * (self.scroll_y / self.max_scroll(viewport.size.y).max(1.0));
            self.draw_scroll_thumb.draw_abs(
                cx,
                Rect {
                    pos: dvec2(track.pos.x, thumb_y),
                    size: dvec2(track.size.x, thumb_height),
                },
            );
        }

        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }
}

impl NwdTreeRef {
    pub fn set_rows(&self, cx: &mut Cx, rows: Vec<NwdTreeRow>) {
        if let Some(mut tree) = self.borrow_mut() {
            tree.set_rows(cx, rows);
        }
    }

    pub fn actions(&self, actions: &Actions) -> Vec<NwdTreeAction> {
        actions
            .filter_widget_actions(self.widget_uid())
            .map(|action| action.cast::<NwdTreeAction>())
            .filter(|action| !matches!(action, NwdTreeAction::None))
            .collect()
    }
}

fn sanitize_rows(rows: Vec<NwdTreeRow>) -> Vec<NwdTreeRow> {
    rows.into_iter()
        .filter(|row| row.path.len() <= MAX_PATH_DEPTH)
        .take(MAX_ROWS)
        .map(|mut row| {
            row.label = sanitize_text(row.label, MAX_LABEL_CHARS);
            row.detail = row
                .detail
                .take()
                .map(|detail| sanitize_text(detail, MAX_DETAIL_CHARS))
                .filter(|detail| !detail.is_empty());
            row.depth = row.depth.min(512);
            row
        })
        .collect()
}

fn sanitize_text(text: String, limit: usize) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(limit)
        .collect()
}
