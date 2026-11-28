//! Transparent vector overlay aligned to a centered 16:9 NWD preview image.
use makepad_widgets::*;

const IMAGE_ASPECT: f64 = 16.0 / 9.0;
const MAX_SEGMENTS: usize = 32_768;
const MAX_ABS_UV: f64 = 10_000.0;
const LINE_WIDTH: f32 = 2.6;
const LINE_PADDING: f64 = 3.0;

script_mod! {
    use mod.prelude.widgets.*
    use mod.draw
    use mod.shader.*

    mod.draw.DrawNwdSegment = mod.std.set_type_default() do #(DrawNwdSegment::script_shader(vm)){
        ..mod.draw.DrawQuad
        alpha_blend: true
        draw_depth: 1.0
        pixel: fn() {
            let point = self.pos * self.rect_size
            let edge = self.edge_end - self.edge_start
            let fraction = clamp(
                dot(point - self.edge_start, edge) / max(dot(edge, edge), 0.000001),
                0.0,
                1.0
            )
            let distance = length(point - (self.edge_start + edge * fraction))
            let half_width = self.line_width * 0.5
            let coverage = 1.0 - smoothstep(max(0.0, half_width - 0.65), half_width + 0.65, distance)
            return Pal.premul(vec4(self.line_color.xyz, self.line_color.w * coverage))
        }
    }

    mod.widgets.NwdOverlayBase = #(NwdOverlay::register_widget(vm))
    mod.widgets.NwdOverlay = set_type_default() do mod.widgets.NwdOverlayBase{
        width: Fill
        height: Fill
        draw_line: mod.draw.DrawNwdSegment{}
    }
}

#[derive(Script, ScriptHook, Debug)]
#[repr(C)]
pub struct DrawNwdSegment {
    #[deref]
    draw_super: DrawQuad,
    #[live]
    edge_start: Vec2f,
    #[live]
    edge_end: Vec2f,
    #[live(vec4(0.10, 0.92, 1.0, 0.96))]
    line_color: Vec4f,
    #[live(2.6)]
    line_width: f32,
}

/// Semantic click on the source image. UV origin is its top-left corner.
#[derive(Clone, Debug, Default)]
pub enum NwdOverlayAction {
    #[default]
    None,
    Clicked([f64; 2]),
}

#[derive(Script, ScriptHook, Widget)]
pub struct NwdOverlay {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[layout]
    layout: Layout,
    #[live]
    draw_line: DrawNwdSegment,
    #[area]
    #[redraw]
    #[rust]
    area: Area,
    #[rust]
    image_rect: Option<Rect>,
    #[rust]
    segments: Vec<[[f64; 2]; 2]>,
    #[rust]
    box_segments: Vec<[[f64; 2]; 2]>,
    #[rust(false)]
    input_enabled: bool,
    #[rust]
    click_start: Option<Vec2d>,
}

impl NwdOverlay {
    /// Replace the displayed segments. Input points are UVs relative to the
    /// visible 16:9 image, with `(0, 0)` at its top-left.
    pub fn set_segments(&mut self, cx: &mut Cx, segments: Vec<[[f64; 2]; 2]>) {
        self.segments = sanitize_segments(segments);
        self.area.redraw(cx);
    }

    pub fn set_box_segments(&mut self, cx: &mut Cx, segments: Vec<[[f64; 2]; 2]>) {
        self.box_segments = sanitize_segments(segments);
        self.area.redraw(cx);
    }

    pub fn set_input_enabled(&mut self, cx: &mut Cx, enabled: bool) {
        self.input_enabled = enabled;
        if !enabled {
            self.click_start = None;
        }
        self.area.redraw(cx);
    }

    fn image_uv_at(&self, absolute: Vec2d) -> Option<[f64; 2]> {
        let image = self.image_rect?;
        if !image.contains(absolute)
            || !image.size.x.is_finite()
            || !image.size.y.is_finite()
            || image.size.x <= 0.0
            || image.size.y <= 0.0
        {
            return None;
        }
        let uv = [
            (absolute.x - image.pos.x) / image.size.x,
            (absolute.y - image.pos.y) / image.size.y,
        ];
        uv.iter()
            .all(|value| value.is_finite())
            .then_some([uv[0].clamp(0.0, 1.0), uv[1].clamp(0.0, 1.0)])
    }
}

impl Widget for NwdOverlay {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, _scope: &mut Scope) {
        if !self.input_enabled {
            self.click_start = None;
            return;
        }

        match event.hits(cx, self.area) {
            Hit::FingerDown(event) if event.is_primary_hit() => {
                self.click_start = self.image_uv_at(event.abs).map(|_| event.abs);
            }
            Hit::FingerUp(event) if event.is_primary_hit() => {
                if let Some(start) = self.click_start.take() {
                    if event.is_over && event.was_tap() && (event.abs - start).length() <= 6.0 {
                        if let Some(uv) = self.image_uv_at(event.abs) {
                            cx.widget_action(self.uid, NwdOverlayAction::Clicked(uv));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        cx.begin_turtle(walk, self.layout.with_clip(true, true));
        let rect = cx.turtle().rect();
        self.image_rect = centered_image_rect(rect);

        let mut submitted = 0;
        if let Some(image) = self
            .image_rect
            .filter(|_| !self.segments.is_empty() || !self.box_segments.is_empty())
        {
            self.draw_line.begin_many_instances(cx);
            for (color, segments) in [
                (vec4(1.0, 0.78, 0.22, 0.96), &self.box_segments),
                (vec4(0.10, 0.92, 1.0, 0.96), &self.segments),
            ] {
                self.draw_line.line_color = color;
                for segment in segments {
                    if draw_segment(&mut self.draw_line, cx, image, *segment) {
                        submitted += 1;
                    }
                }
            }
            self.draw_line.end_many_instances(cx);
        }
        if submitted == 0 {
            self.draw_line.draw_vars.area = Area::default();
        }

        cx.end_turtle_with_area(&mut self.area);
        DrawStep::done()
    }
}

impl NwdOverlayRef {
    pub fn set_segments(&self, cx: &mut Cx, segments: Vec<[[f64; 2]; 2]>) {
        if let Some(mut overlay) = self.borrow_mut() {
            overlay.set_segments(cx, segments);
        }
    }

    pub fn set_box_segments(&self, cx: &mut Cx, segments: Vec<[[f64; 2]; 2]>) {
        if let Some(mut overlay) = self.borrow_mut() {
            overlay.set_box_segments(cx, segments);
        }
    }

    pub fn set_input_enabled(&self, cx: &mut Cx, enabled: bool) {
        if let Some(mut overlay) = self.borrow_mut() {
            overlay.set_input_enabled(cx, enabled);
        }
    }

    pub fn clicked(&self, actions: &Actions) -> Option<[f64; 2]> {
        actions
            .filter_widget_actions(self.widget_uid())
            .map(|action| action.cast::<NwdOverlayAction>())
            .find_map(|action| match action {
                NwdOverlayAction::Clicked(uv) => Some(uv),
                NwdOverlayAction::None => None,
            })
    }
}

fn centered_image_rect(bounds: Rect) -> Option<Rect> {
    let width = bounds.size.x;
    let height = bounds.size.y;
    if !width.is_finite() || !height.is_finite() || width <= 1.0 || height <= 1.0 {
        return None;
    }

    let (image_width, image_height) = if width / height > IMAGE_ASPECT {
        (height * IMAGE_ASPECT, height)
    } else {
        (width, width / IMAGE_ASPECT)
    };
    if !image_width.is_finite()
        || !image_height.is_finite()
        || image_width <= 1.0
        || image_height <= 1.0
    {
        return None;
    }

    Some(Rect {
        pos: dvec2(
            bounds.pos.x + (width - image_width) * 0.5,
            bounds.pos.y + (height - image_height) * 0.5,
        ),
        size: dvec2(image_width, image_height),
    })
}

fn sanitize_segments(segments: Vec<[[f64; 2]; 2]>) -> Vec<[[f64; 2]; 2]> {
    let mut safe = Vec::with_capacity(segments.len().min(MAX_SEGMENTS));
    for segment in segments {
        let Some(clipped) = clip_segment_to_unit_square(segment) else {
            continue;
        };
        let dx = clipped[1][0] - clipped[0][0];
        let dy = clipped[1][1] - clipped[0][1];
        if dx.hypot(dy) > f64::EPSILON {
            safe.push(clipped);
            if safe.len() == MAX_SEGMENTS {
                break;
            }
        }
    }
    safe
}

fn clip_segment_to_unit_square(segment: [[f64; 2]; 2]) -> Option<[[f64; 2]; 2]> {
    if segment
        .iter()
        .flatten()
        .any(|value| !value.is_finite() || value.abs() > MAX_ABS_UV)
    {
        return None;
    }

    let [x0, y0] = segment[0];
    let [x1, y1] = segment[1];
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut enter: f64 = 0.0;
    let mut leave: f64 = 1.0;

    for (p, q) in [(-dx, x0), (dx, 1.0 - x0), (-dy, y0), (dy, 1.0 - y0)] {
        if p.abs() <= f64::EPSILON {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let t = q / p;
        if p < 0.0 {
            if t > leave {
                return None;
            }
            enter = enter.max(t);
        } else {
            if t < enter {
                return None;
            }
            leave = leave.min(t);
        }
    }

    (enter <= leave).then_some([
        [
            (x0 + enter * dx).clamp(0.0, 1.0),
            (y0 + enter * dy).clamp(0.0, 1.0),
        ],
        [
            (x0 + leave * dx).clamp(0.0, 1.0),
            (y0 + leave * dy).clamp(0.0, 1.0),
        ],
    ])
}

fn draw_segment(draw: &mut DrawNwdSegment, cx: &mut Cx2d, image: Rect, uv: [[f64; 2]; 2]) -> bool {
    let point = |uv: [f64; 2]| {
        dvec2(
            image.pos.x + uv[0] * image.size.x,
            image.pos.y + uv[1] * image.size.y,
        )
    };
    let a = point(uv[0]);
    let b = point(uv[1]);
    if ![a.x, a.y, b.x, b.y].iter().all(|value| value.is_finite()) {
        return false;
    }

    let right_edge = image.pos.x + image.size.x;
    let bottom_edge = image.pos.y + image.size.y;
    let left = (a.x.min(b.x) - LINE_PADDING).max(image.pos.x);
    let top = (a.y.min(b.y) - LINE_PADDING).max(image.pos.y);
    let right = (a.x.max(b.x) + LINE_PADDING).min(right_edge);
    let bottom = (a.y.max(b.y) + LINE_PADDING).min(bottom_edge);
    let width = right - left;
    let height = bottom - top;
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return false;
    }

    draw.edge_start = vec2((a.x - left) as f32, (a.y - top) as f32);
    draw.edge_end = vec2((b.x - left) as f32, (b.y - top) as f32);
    draw.line_width = LINE_WIDTH;
    draw.draw_abs(
        cx,
        Rect {
            pos: dvec2(left, top),
            size: dvec2(width, height),
        },
    );
    true
}
