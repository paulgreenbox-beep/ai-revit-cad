//! Compact, interactive orientation cube for the application-owned camera.

use makepad_widgets::*;
use viewer_core::{Camera, CameraState, Vec3 as CoreVec3};

script_mod! {
    use mod.prelude.widgets_internal.*
    use mod.widgets.*
    use mod.shader.*
    use mod.draw

    mod.draw.DrawOrientationCube = mod.std.set_type_default() do #(DrawOrientationCube::script_shader(vm)) {
        ..mod.draw.DrawQuad
        camera_right: vec3(1.0, 0.0, 0.0)
        camera_up: vec3(0.0, 1.0, 0.0)
        camera_back: vec3(0.0, 0.0, 1.0)

        project: fn(point: vec3) -> vec2 {
            let x = dot(point, self.camera_right)
            let y = dot(point, self.camera_up)
            return vec2(
                self.rect_size.x * 0.5 + x * min(self.rect_size.x, self.rect_size.y) * 0.34,
                self.rect_size.y * 0.5 - y * min(self.rect_size.x, self.rect_size.y) * 0.34
            )
        }

        pixel: fn() {
            let sdf = Sdf2d.viewport(self.pos * self.rect_size)
            let x_face = self.camera_back.x
            let y_face = self.camera_back.y
            let z_face = self.camera_back.z

            // The six transforms below are projected from the actual cube
            // vertices. Only the camera-facing side of each axis is drawn.
            if x_face > 0.001 {
                let a = self.project(vec3(1.0, -1.0, -1.0))
                let b = self.project(vec3(1.0, 1.0, -1.0))
                let c = self.project(vec3(1.0, 1.0, 1.0))
                let d = self.project(vec3(1.0, -1.0, 1.0))
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
                sdf.move_to(a.x, a.y)
                if area > 0.0 {
                    sdf.line_to(b.x, b.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(d.x, d.y)
                } else {
                    sdf.line_to(d.x, d.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(b.x, b.y)
                }
                sdf.close_path()
                sdf.fill(#x397da6)
                sdf.stroke(#xe4f0f7, 1.4)
            } else {
                let a = self.project(vec3(-1.0, -1.0, 1.0))
                let b = self.project(vec3(-1.0, 1.0, 1.0))
                let c = self.project(vec3(-1.0, 1.0, -1.0))
                let d = self.project(vec3(-1.0, -1.0, -1.0))
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
                sdf.move_to(a.x, a.y)
                if area > 0.0 {
                    sdf.line_to(b.x, b.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(d.x, d.y)
                } else {
                    sdf.line_to(d.x, d.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(b.x, b.y)
                }
                sdf.close_path()
                sdf.fill(#x397da6)
                sdf.stroke(#xe4f0f7, 1.4)
            }

            if y_face > 0.001 {
                let a = self.project(vec3(-1.0, 1.0, 1.0))
                let b = self.project(vec3(1.0, 1.0, 1.0))
                let c = self.project(vec3(1.0, 1.0, -1.0))
                let d = self.project(vec3(-1.0, 1.0, -1.0))
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
                sdf.move_to(a.x, a.y)
                if area > 0.0 {
                    sdf.line_to(b.x, b.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(d.x, d.y)
                } else {
                    sdf.line_to(d.x, d.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(b.x, b.y)
                }
                sdf.close_path()
                sdf.fill(#x7ca9c1)
                sdf.stroke(#xe4f0f7, 1.4)
            } else {
                let a = self.project(vec3(-1.0, -1.0, -1.0))
                let b = self.project(vec3(1.0, -1.0, -1.0))
                let c = self.project(vec3(1.0, -1.0, 1.0))
                let d = self.project(vec3(-1.0, -1.0, 1.0))
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
                sdf.move_to(a.x, a.y)
                if area > 0.0 {
                    sdf.line_to(b.x, b.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(d.x, d.y)
                } else {
                    sdf.line_to(d.x, d.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(b.x, b.y)
                }
                sdf.close_path()
                sdf.fill(#x7ca9c1)
                sdf.stroke(#xe4f0f7, 1.4)
            }

            if z_face > 0.001 {
                let a = self.project(vec3(-1.0, -1.0, 1.0))
                let b = self.project(vec3(1.0, -1.0, 1.0))
                let c = self.project(vec3(1.0, 1.0, 1.0))
                let d = self.project(vec3(-1.0, 1.0, 1.0))
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
                sdf.move_to(a.x, a.y)
                if area > 0.0 {
                    sdf.line_to(b.x, b.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(d.x, d.y)
                } else {
                    sdf.line_to(d.x, d.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(b.x, b.y)
                }
                sdf.close_path()
                sdf.fill(#x4b91b8)
                sdf.stroke(#xe4f0f7, 1.4)
            } else {
                let a = self.project(vec3(1.0, -1.0, -1.0))
                let b = self.project(vec3(-1.0, -1.0, -1.0))
                let c = self.project(vec3(-1.0, 1.0, -1.0))
                let d = self.project(vec3(1.0, 1.0, -1.0))
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
                sdf.move_to(a.x, a.y)
                if area > 0.0 {
                    sdf.line_to(b.x, b.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(d.x, d.y)
                } else {
                    sdf.line_to(d.x, d.y)
                    sdf.line_to(c.x, c.y)
                    sdf.line_to(b.x, b.y)
                }
                sdf.close_path()
                sdf.fill(#x4b91b8)
                sdf.stroke(#xe4f0f7, 1.4)
            }
            return sdf.result
        }
    }

    mod.widgets.CubeVisualBase = #(CubeVisual::register_widget(vm))
    mod.widgets.CubeVisual = set_type_default() do mod.widgets.CubeVisualBase {
        width: 84.0
        height: 84.0
        draw_cube: mod.draw.DrawOrientationCube {}
    }

    mod.widgets.ViewCubeBase = #(ViewCube::register_widget(vm))

    mod.widgets.ViewCube = set_type_default() do mod.widgets.ViewCubeBase {
        width: 150.0
        height: Fit
        flow: Down
        spacing: 1.0
        padding: 3.0
        show_bg: true
        new_batch: true
        draw_bg.color: #x263545
        draw_bg.border_radius: 7.0

        cube_title := Label {
            width: Fill
            height: Fit
            text: "КУБ ВИДА"
            draw_text.color: #xa8c0d0
            draw_text.text_style.font_size: 9.0
            draw_text.align: Align{x: 0.5, y: 0.5}
        }

        cube_row := View {
            width: Fill
            height: 84.0
            flow: Right
            spacing: 3.0

            left_arrow := ButtonFlat {
                width: 24.0
                height: 30.0
                text: "◀"
                draw_text.color: #xe7edf4
                draw_text.text_style.font_size: 11.0
            }

            orientation_cube := mod.widgets.CubeVisual {
                width: 84.0
                height: 84.0
            }

            right_arrow := ButtonFlat {
                width: 24.0
                height: 30.0
                text: "▶"
                draw_text.color: #xe7edf4
                draw_text.text_style.font_size: 11.0
            }
        }

        orientation_label := Label {
            width: Fill
            height: Fit
            text: "ПЕРЕД"
            draw_text.color: #xa8c0d0
            draw_text.text_style.font_size: 9.0
            draw_text.align: Align{x: 0.5, y: 0.5}
        }

        cube_hint := Label {
            width: Fill
            height: Fit
            text: "Перетащите для вращения"
            draw_text.color: #x8390a2
            draw_text.text_style.font_size: 8.0
            draw_text.align: Align{x: 0.5, y: 0.5}
        }
    }
}

#[derive(Script, ScriptHook, Debug)]
#[repr(C)]
pub struct DrawOrientationCube {
    #[deref]
    draw_super: DrawQuad,
    #[live]
    camera_right: Vec3f,
    #[live]
    camera_up: Vec3f,
    #[live]
    camera_back: Vec3f,
}

#[derive(Script, ScriptHook, WidgetRef, WidgetRegister)]
pub struct CubeVisual {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[walk]
    walk: Walk,
    #[live]
    draw_cube: DrawOrientationCube,
    #[rust]
    area: Area,
}

impl CubeVisual {
    fn set_camera(&mut self, camera: Camera, cx: &mut Cx) {
        let to_draw = |v: CoreVec3| vec3(v.x as f32, v.y as f32, v.z as f32);
        self.draw_cube.camera_right = to_draw(camera.right());
        self.draw_cube.camera_up = to_draw(camera.camera_up());
        self.draw_cube.camera_back = to_draw(-camera.forward());
        self.area.redraw(cx);
    }

    fn direction_at(&self, cx: &Cx, screen: DVec2) -> Option<FaceDirection> {
        let rect = self.area.rect(cx);
        let scale = rect.size.x.min(rect.size.y) * 0.34;
        if !rect.contains(screen) || scale <= 1.0 {
            return None;
        }

        let camera_x = (screen.x - rect.pos.x - rect.size.x * 0.5) / scale;
        let camera_y = -(screen.y - rect.pos.y - rect.size.y * 0.5) / scale;
        let to_core = |v: Vec3f| CoreVec3::new(v.x as f64, v.y as f64, v.z as f64);
        cube_hit_direction(
            to_core(self.draw_cube.camera_right),
            to_core(self.draw_cube.camera_up),
            to_core(self.draw_cube.camera_back),
            camera_x,
            camera_y,
        )
    }
}

fn cube_hit_direction(
    right: CoreVec3,
    up: CoreVec3,
    back: CoreVec3,
    camera_x: f64,
    camera_y: f64,
) -> Option<FaceDirection> {
    let origin = right * camera_x + up * camera_y + back * 3.0;
    let ray = -back;

    let mut near = f64::NEG_INFINITY;
    let mut far = f64::INFINITY;
    for (position, direction) in [(origin.x, ray.x), (origin.y, ray.y), (origin.z, ray.z)] {
        if direction.abs() < 1.0e-8 {
            if !(-1.0..=1.0).contains(&position) {
                return None;
            }
            continue;
        }
        let mut first = (-1.0 - position) / direction;
        let mut second = (1.0 - position) / direction;
        if first > second {
            std::mem::swap(&mut first, &mut second);
        }
        near = near.max(first);
        far = far.min(second);
        if near > far {
            return None;
        }
    }
    if far < near.max(0.0) {
        return None;
    }

    let distance = near.max(0.0);
    let hit = (
        origin.x + ray.x * distance,
        origin.y + ray.y * distance,
        origin.z + ray.z * distance,
    );
    let coordinates = [hit.0, hit.1, hit.2];
    let face_axis = (0..3).max_by(|left, right| {
        coordinates[*left]
            .abs()
            .total_cmp(&coordinates[*right].abs())
    })?;
    let face_sign = coordinates[face_axis].signum();
    let mut other_axes: Vec<(usize, f64)> = (0..3)
        .filter(|axis| *axis != face_axis)
        .map(|axis| (axis, coordinates[axis]))
        .collect();
    other_axes.sort_by(|left, right| right.1.abs().total_cmp(&left.1.abs()));

    if other_axes[0].1.abs() >= 0.68 && other_axes[1].1.abs() >= 0.68 {
        let mut signs = [0.0; 3];
        signs[face_axis] = face_sign;
        signs[other_axes[0].0] = other_axes[0].1.signum();
        signs[other_axes[1].0] = other_axes[1].1.signum();
        return Some(FaceDirection::corner(signs[0], signs[1], signs[2]));
    }

    Some(FaceDirection::axis(face_axis, face_sign))
}

impl WidgetNode for CubeVisual {
    fn widget_uid(&self) -> WidgetUid {
        self.uid
    }

    fn children(&self, _visit: &mut dyn FnMut(LiveId, WidgetRef)) {}

    fn walk(&mut self, _cx: &mut Cx) -> Walk {
        self.walk
    }

    fn area(&self) -> Area {
        self.area
    }

    fn redraw(&mut self, cx: &mut Cx) {
        self.area.redraw(cx);
    }

    fn find_widgets_from_point(&self, _cx: &Cx, _point: DVec2, _found: &mut dyn FnMut(&WidgetRef)) {
    }
}

impl Widget for CubeVisual {
    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}

    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        let rect = cx.walk_turtle_with_area(&mut self.area, walk);
        self.draw_cube.draw_abs(cx, rect);
        self.area = cx.cx.update_area_refs(self.area, self.draw_cube.area());
        DrawStep::done()
    }
}

/// Six axis-aligned faces and all eight vertices of the orientation cube.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FaceDirection {
    #[default]
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
    FrontLeftTop,
    FrontRightTop,
    BackLeftTop,
    BackRightTop,
    FrontLeftBottom,
    FrontRightBottom,
    BackLeftBottom,
    BackRightBottom,
}

impl FaceDirection {
    pub const ALL: [Self; 14] = [
        Self::Front,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
        Self::FrontLeftTop,
        Self::FrontRightTop,
        Self::BackLeftTop,
        Self::BackRightTop,
        Self::FrontLeftBottom,
        Self::FrontRightBottom,
        Self::BackLeftBottom,
        Self::BackRightBottom,
    ];

    fn axis(axis: usize, sign: f64) -> Self {
        match (axis, sign < 0.0) {
            (0, true) => Self::Left,
            (0, false) => Self::Right,
            (1, true) => Self::Bottom,
            (1, false) => Self::Top,
            (2, true) => Self::Back,
            (2, false) => Self::Front,
            _ => Self::Front,
        }
    }

    fn corner(x: f64, y: f64, z: f64) -> Self {
        match (x < 0.0, y < 0.0, z < 0.0) {
            (true, false, false) => Self::FrontLeftTop,
            (false, false, false) => Self::FrontRightTop,
            (true, false, true) => Self::BackLeftTop,
            (false, false, true) => Self::BackRightTop,
            (true, true, false) => Self::FrontLeftBottom,
            (false, true, false) => Self::FrontRightBottom,
            (true, true, true) => Self::BackLeftBottom,
            (false, true, true) => Self::BackRightBottom,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Front => "ПЕРЕД",
            Self::Back => "СЗАДИ",
            Self::Left => "СЛЕВА",
            Self::Right => "СПРАВА",
            Self::Top => "СВЕРХУ",
            Self::Bottom => "СНИЗУ",
            Self::FrontLeftTop => "ПЕРЕД · СЛЕВА · ВЕРХ",
            Self::FrontRightTop => "ПЕРЕД · СПРАВА · ВЕРХ",
            Self::BackLeftTop => "СЗАДИ · СЛЕВА · ВЕРХ",
            Self::BackRightTop => "СЗАДИ · СПРАВА · ВЕРХ",
            Self::FrontLeftBottom => "ПЕРЕД · СЛЕВА · НИЗ",
            Self::FrontRightBottom => "ПЕРЕД · СПРАВА · НИЗ",
            Self::BackLeftBottom => "СЗАДИ · СЛЕВА · НИЗ",
            Self::BackRightBottom => "СЗАДИ · СПРАВА · НИЗ",
        }
    }

    /// Target-to-camera offset before normalization and distance scaling.
    /// World axes: Y is up, +Z is the front face.
    pub fn camera_offset(self) -> (f64, f64, f64) {
        match self {
            Self::Front => (0.0, 0.0, 1.0),
            Self::Back => (0.0, 0.0, -1.0),
            Self::Left => (-1.0, 0.0, 0.0),
            Self::Right => (1.0, 0.0, 0.0),
            Self::Top => (0.0, 1.0, 0.0),
            Self::Bottom => (0.0, -1.0, 0.0),
            Self::FrontLeftTop => (-1.0, 1.0, 1.0),
            Self::FrontRightTop => (1.0, 1.0, 1.0),
            Self::BackLeftTop => (-1.0, 1.0, -1.0),
            Self::BackRightTop => (1.0, 1.0, -1.0),
            Self::FrontLeftBottom => (-1.0, -1.0, 1.0),
            Self::FrontRightBottom => (1.0, -1.0, 1.0),
            Self::BackLeftBottom => (-1.0, -1.0, -1.0),
            Self::BackRightBottom => (1.0, -1.0, -1.0),
        }
    }

    /// Stable up vector for the selected view.
    pub fn camera_up(self) -> (f64, f64, f64) {
        match self {
            Self::Top => (0.0, 0.0, -1.0),
            Self::Bottom => (0.0, 0.0, 1.0),
            _ => {
                let (x, y, z) = self.camera_offset();
                let length = (x * x + y * y + z * z).sqrt();
                let nx = x / length;
                let ny = y / length;
                let nz = z / length;
                (-nx * ny, 1.0 - ny * ny, -nz * ny)
            }
        }
    }
}

fn camera_orientation_label(camera_yaw: f64, camera_pitch: f64) -> &'static str {
    let horizontal = camera_pitch.cos();
    let x = camera_yaw.sin() * horizontal;
    let y = camera_pitch.sin();
    let z = camera_yaw.cos() * horizontal;
    if y.abs() > 0.88 {
        return FaceDirection::axis(1, y).label();
    }
    if x.abs() > 0.88 {
        return FaceDirection::axis(0, x).label();
    }
    if z.abs() > 0.88 {
        return FaceDirection::axis(2, z).label();
    }
    if x.abs() > 0.3 && y.abs() > 0.3 && z.abs() > 0.3 {
        return FaceDirection::corner(x, y, z).label();
    }
    "ДИАГОНАЛЬ"
}

/// Typed actions sent to the parent application by Makepad widget IDs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ViewCubeAction {
    #[default]
    None,
    /// The user clicked a visible cube face or corner.
    FaceSelected(FaceDirection),
    /// Incremental camera orbit deltas from the two arrows or cube drag.
    CameraDragged {
        yaw_delta_radians: f64,
        pitch_delta_radians: f64,
    },
}

#[derive(Script, ScriptHook, WidgetRef, WidgetRegister)]
pub struct ViewCube {
    #[uid]
    uid: WidgetUid,
    #[source]
    source: ScriptObjectRef,
    #[deref]
    view: View,
    #[rust]
    drag_last: Option<(f64, f64)>,
    #[rust]
    drag_moved: bool,
}

impl ViewCube {
    fn sync_to_camera(&mut self, cx: &mut Cx, camera: Camera) {
        let direction = -camera.forward();
        let camera_yaw = direction.x.atan2(direction.z);
        let camera_pitch = direction.y.clamp(-1.0, 1.0).asin();
        self.view
            .label(cx, ids!(orientation_label))
            .set_text(cx, camera_orientation_label(camera_yaw, camera_pitch));
        if let Some(mut cube) = self
            .view
            .widget(cx, ids!(cube_row.orientation_cube))
            .borrow_mut::<CubeVisual>()
        {
            cube.set_camera(camera, cx);
        }
    }

    fn select_direction(&mut self, cx: &mut Cx, direction: FaceDirection) {
        cx.widget_action(self.uid, ViewCubeAction::FaceSelected(direction));
    }
}

impl WidgetNode for ViewCube {
    fn widget_uid(&self) -> WidgetUid {
        self.uid
    }

    fn children(&self, visit: &mut dyn FnMut(LiveId, WidgetRef)) {
        self.view.children(visit);
    }

    fn walk(&mut self, cx: &mut Cx) -> Walk {
        self.view.walk(cx)
    }

    fn area(&self) -> Area {
        self.view.area()
    }

    fn redraw(&mut self, cx: &mut Cx) {
        self.view.redraw(cx);
    }

    fn find_widgets_from_point(&self, cx: &Cx, point: DVec2, found: &mut dyn FnMut(&WidgetRef)) {
        self.view.find_widgets_from_point(cx, point, found);
    }

    fn visible(&self) -> bool {
        self.view.visible()
    }

    fn set_visible(&mut self, cx: &mut Cx, visible: bool) {
        self.view.set_visible(cx, visible);
    }
}

impl Widget for ViewCube {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event, scope: &mut Scope) {
        self.view.handle_event(cx, event, scope);
        let cube_area = self.view.widget(cx, ids!(cube_row.orientation_cube)).area();

        match event.hits(cx, cube_area) {
            Hit::FingerHoverIn(_) => cx.set_cursor(MouseCursor::Grab),
            Hit::FingerHoverOver(_) if self.drag_last.is_none() => cx.set_cursor(MouseCursor::Grab),
            Hit::FingerDown(fe) if fe.is_primary_hit() => {
                self.drag_last = Some((fe.abs.x, fe.abs.y));
                self.drag_moved = false;
                cx.set_cursor(MouseCursor::Grabbing);
            }
            Hit::FingerMove(fe) => {
                if let Some((last_x, last_y)) = self.drag_last {
                    let dx = fe.abs.x - last_x;
                    let dy = fe.abs.y - last_y;
                    self.drag_last = Some((fe.abs.x, fe.abs.y));
                    if !self.drag_moved && fe.move_distance() < 3.0 {
                        return;
                    }
                    self.drag_moved = true;
                    cx.widget_action(
                        self.uid,
                        ViewCubeAction::CameraDragged {
                            yaw_delta_radians: -dx * 0.012,
                            pitch_delta_radians: dy * 0.012,
                        },
                    );
                    cx.set_cursor(MouseCursor::Grabbing);
                }
            }
            Hit::FingerUp(fe) if fe.is_primary_hit() => {
                self.drag_last = None;
                if !self.drag_moved && fe.is_over {
                    let selected = self
                        .view
                        .widget(cx, ids!(cube_row.orientation_cube))
                        .borrow::<CubeVisual>()
                        .and_then(|cube| cube.direction_at(cx, fe.abs));
                    if let Some(direction) = selected {
                        self.select_direction(cx, direction);
                    }
                }
                self.drag_moved = false;
                if fe.is_over {
                    cx.set_cursor(MouseCursor::Grab);
                }
            }
            _ => {}
        }

        let Event::Actions(actions) = event else {
            return;
        };
        if self
            .view
            .button(cx, ids!(cube_row.left_arrow))
            .clicked(actions)
        {
            cx.widget_action(
                self.uid,
                ViewCubeAction::CameraDragged {
                    yaw_delta_radians: -std::f64::consts::FRAC_PI_4,
                    pitch_delta_radians: 0.0,
                },
            );
        }
        if self
            .view
            .button(cx, ids!(cube_row.right_arrow))
            .clicked(actions)
        {
            cx.widget_action(
                self.uid,
                ViewCubeAction::CameraDragged {
                    yaw_delta_radians: std::f64::consts::FRAC_PI_4,
                    pitch_delta_radians: 0.0,
                },
            );
        }
    }

    fn draw_walk(&mut self, cx: &mut Cx2d, scope: &mut Scope, walk: Walk) -> DrawStep {
        self.view.draw_walk(cx, scope, walk)
    }
}

impl ViewCubeRef {
    /// Returns the typed cube actions emitted during this event.
    pub fn actions(&self, actions: &Actions) -> Vec<ViewCubeAction> {
        actions
            .filter_widget_actions_cast::<ViewCubeAction>(self.widget_uid())
            .collect()
    }

    /// Projects the full core camera basis, including its roll and pole views.
    pub fn set_camera(&self, cx: &mut Cx, state: CameraState) {
        if let (Some(mut cube), Ok(camera)) = (self.borrow_mut(), Camera::from_state(state)) {
            cube.sync_to_camera(cx, camera);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera_for(direction: FaceDirection) -> Camera {
        let (x, y, z) = direction.camera_offset();
        let (up_x, up_y, up_z) = direction.camera_up();
        Camera {
            position: CoreVec3::new(x * 4.0, y * 4.0, z * 4.0),
            target: CoreVec3::ZERO,
            pivot: CoreVec3::ZERO,
            up: CoreVec3::new(up_x, up_y, up_z),
            ..Camera::default()
        }
    }

    fn hit_face_center(camera: Camera, center: CoreVec3) -> Option<FaceDirection> {
        let right = camera.right();
        let up = camera.camera_up();
        cube_hit_direction(
            right,
            up,
            -camera.forward(),
            center.dot(right),
            center.dot(up),
        )
    }

    #[test]
    fn front_face_edges_stay_front_and_points_outside_cube_miss() {
        let camera = camera_for(FaceDirection::Front);
        let right = camera.right();
        let up = camera.camera_up();
        let back = -camera.forward();

        for camera_x in [-0.7, 0.7] {
            assert_eq!(
                cube_hit_direction(right, up, back, camera_x, 0.0),
                Some(FaceDirection::Front),
                "front-face point at x={camera_x} must remain on Front"
            );
        }
        for camera_x in [-1.01, 1.01] {
            assert_eq!(
                cube_hit_direction(right, up, back, camera_x, 0.0),
                None,
                "point at x={camera_x} is outside the projected cube"
            );
        }
    }

    #[test]
    fn rolled_oblique_camera_hits_projected_axis_face_centers() {
        let mut camera = camera_for(FaceDirection::FrontRightTop);
        let angle = 0.63_f64;
        let right = camera.right();
        let up = camera.camera_up();
        // Rotate the camera-up hint around the view direction while keeping
        // the same oblique camera position.
        camera.up = up * angle.cos() + right * angle.sin();

        for (center, expected) in [
            (CoreVec3::new(1.0, 0.0, 0.0), FaceDirection::Right),
            (CoreVec3::new(0.0, 1.0, 0.0), FaceDirection::Top),
            (CoreVec3::new(0.0, 0.0, 1.0), FaceDirection::Front),
        ] {
            assert_eq!(
                hit_face_center(camera, center),
                Some(expected),
                "rolled camera should select the world face centered at {center:?}"
            );
        }
    }

    #[test]
    fn top_and_bottom_views_keep_face_centers_after_orbit() {
        let cases = [
            (
                FaceDirection::Top,
                [
                    (CoreVec3::new(0.0, 1.0, 0.0), FaceDirection::Top),
                    (CoreVec3::new(0.0, 0.0, 1.0), FaceDirection::Front),
                    (CoreVec3::new(1.0, 0.0, 0.0), FaceDirection::Right),
                ],
            ),
            (
                FaceDirection::Bottom,
                [
                    (CoreVec3::new(0.0, -1.0, 0.0), FaceDirection::Bottom),
                    (CoreVec3::new(0.0, 0.0, -1.0), FaceDirection::Back),
                    (CoreVec3::new(1.0, 0.0, 0.0), FaceDirection::Right),
                ],
            ),
        ];

        for (view, visible_centers) in cases {
            let mut camera = camera_for(view);
            camera
                .orbit(0.35, 0.25)
                .expect("valid top/bottom camera orbit");

            for (center, expected) in visible_centers {
                assert_eq!(
                    hit_face_center(camera, center),
                    Some(expected),
                    "after orbiting {view:?}, center {center:?} should select {expected:?}"
                );
            }
        }
    }
}
