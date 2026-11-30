use super::*;
use crate::nwd_tree::{NwdTreeAction, NwdTreeRow, NwdTreeRowKind, NwdTreeWidgetRefExt};
use std::collections::{BTreeMap, BTreeSet};

type NodePath = Vec<i32>;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(transparent)]
pub(super) struct SectionBounds([f64; 6]);

impl SectionBounds {
    fn valid(self) -> bool {
        self.0.iter().all(|v| v.is_finite() && v.abs() <= 1e12)
            && (0..3).all(|i| self.0[i + 3] - self.0[i] >= 0.001)
    }

    pub(super) fn argument(self) -> String {
        self.0.map(|value| value.to_string()).join(",")
    }

    pub(super) fn contains_surface_point(self, point: [f64; 3]) -> bool {
        self.valid()
            && (0..3).all(|i| point[i] >= self.0[i] - 1e-7 && point[i] <= self.0[i + 3] + 1e-7)
    }

    pub(super) fn same_request(a: Option<Self>, b: Option<Self>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.valid()
                    && b.valid()
                    && a.0.into_iter().zip(b.0).all(|(x, y)| (x - y).abs() <= 1e-7)
            }
            _ => false,
        }
    }

    fn from_node(mut self) -> Option<Self> {
        for i in 0..3 {
            if self.0[i + 3] < self.0[i] {
                return None;
            }
            if self.0[i + 3] - self.0[i] < 0.001 {
                self.0[i] -= 0.01;
                self.0[i + 3] += 0.01;
            }
        }
        self.valid().then_some(self)
    }
}

const BOUND_FIELDS: [&[LiveId]; 6] = [
    ids!(nwd_x0),
    ids!(nwd_y0),
    ids!(nwd_z0),
    ids!(nwd_x1),
    ids!(nwd_y1),
    ids!(nwd_z1),
];

pub(super) fn path_argument(path: &[i32]) -> String {
    if path.is_empty() {
        return "-".into();
    }
    path.iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn camera_label(camera: &str) -> &str {
    match camera {
        "top" => "вид сверху",
        "bottom" => "вид снизу",
        "front" => "вид спереди",
        "back" => "вид сзади",
        "left" => "вид слева",
        "right" => "вид справа",
        "default" => "исходный вид",
        _ => "пространственный вид",
    }
}

#[derive(Clone, Deserialize)]
struct TreeNode {
    index_path: NodePath,
    #[serde(default)]
    name: String,
    #[serde(default)]
    class_name: String,
    #[serde(default)]
    class_display_name: String,
    #[serde(default)]
    is_layer: bool,
    #[serde(default)]
    has_children: bool,
    bounds_m: Option<SectionBounds>,
}

impl TreeNode {
    fn label(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else if !self.class_display_name.is_empty() {
            &self.class_display_name
        } else if !self.class_name.is_empty() {
            &self.class_name
        } else {
            "Объект NWD"
        }
    }
}

#[derive(Deserialize)]
struct TreeMatch {
    #[serde(flatten)]
    node: TreeNode,
    #[serde(default)]
    ancestry: Vec<TreeNode>,
    room_evidence: Option<RoomEvidence>,
}

#[derive(Deserialize)]
struct RoomEvidence {
    classification: String,
    confirmed_room_or_space: bool,
}

#[derive(Deserialize)]
struct TreeReply {
    input_sha256: String,
    tree: TreePayload,
}

#[derive(Deserialize)]
struct TreePayload {
    #[serde(default)]
    parent_path: NodePath,
    #[serde(default)]
    children: Vec<TreeNode>,
    #[serde(default)]
    matches: Vec<TreeMatch>,
    next_offset: Option<usize>,
    total_children: Option<usize>,
    #[serde(default)]
    truncated: bool,
}

#[derive(Default)]
struct Branch {
    next_offset: Option<usize>,
    loaded: bool,
    paths: BTreeSet<NodePath>,
}

#[derive(Default)]
pub(super) struct Navigation {
    job: Option<TreeJob>,
    nodes: BTreeMap<NodePath, TreeNode>,
    branches: BTreeMap<NodePath, Branch>,
    expanded: BTreeSet<NodePath>,
    matches: Option<Vec<TreeMatch>>,
    selected: Option<NodePath>,
    selected_paths: BTreeSet<NodePath>,
}

impl Navigation {
    pub(super) fn cancel(&mut self) {
        self.job = None;
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn selected_node(&self) -> Option<&TreeNode> {
        self.nodes.get(self.selected.as_ref()?)
    }

    fn merge(&mut self, node: TreeNode) {
        let path = node.index_path.clone();
        if let Some((_, parent)) = path.split_last() {
            self.branches
                .entry(parent.to_vec())
                .or_default()
                .paths
                .insert(path.clone());
            self.nodes.insert(path, node);
        }
    }

    fn rows(&self) -> Vec<NwdTreeRow> {
        let mut rows = Vec::new();
        if let Some(matches) = &self.matches {
            for hit in matches {
                let mut detail = hit
                    .ancestry
                    .iter()
                    .filter(|node| node.index_path != hit.node.index_path)
                    .map(TreeNode::label)
                    .collect::<Vec<_>>()
                    .join(" / ");
                if let Some(evidence) = &hit.room_evidence {
                    let kind = if evidence.confirmed_room_or_space {
                        "Помещение"
                    } else if evidence.classification == "label_or_annotation_candidate" {
                        "Возможная подпись"
                    } else {
                        "Кандидат, объём не подтверждён"
                    };
                    detail = format!("{kind} · {detail}");
                }
                rows.push(NwdTreeRow {
                    path: hit.node.index_path.clone(),
                    label: hit.node.label().into(),
                    detail: (!detail.is_empty()).then_some(detail),
                    depth: 0,
                    kind: NwdTreeRowKind::SearchResult,
                    has_children: false,
                    expanded: false,
                    selected: self.selected_paths.contains(&hit.node.index_path),
                });
            }
        } else {
            self.append_rows(&[], 0, &mut rows);
        }
        rows
    }

    fn append_rows(&self, parent: &[i32], depth: u16, rows: &mut Vec<NwdTreeRow>) {
        let Some(branch) = self.branches.get(parent) else {
            return;
        };
        for path in &branch.paths {
            if rows.len() >= 20_000 {
                return;
            }
            let Some(node) = self.nodes.get(path) else {
                continue;
            };
            let expanded = self.expanded.contains(path);
            rows.push(NwdTreeRow {
                path: path.clone(),
                label: node.label().into(),
                detail: node.is_layer.then(|| "Слой".into()),
                depth,
                kind: NwdTreeRowKind::Node,
                has_children: node.has_children,
                expanded,
                selected: self.selected_paths.contains(path),
            });
            if expanded {
                self.append_rows(path, depth + 1, rows);
            }
        }
        if branch.next_offset.is_some() || (!branch.loaded && !parent.is_empty()) {
            rows.push(NwdTreeRow {
                path: parent.to_vec(),
                label: "Загрузить ещё".into(),
                detail: None,
                depth,
                kind: NwdTreeRowKind::LoadMore,
                has_children: false,
                expanded: false,
                selected: false,
            });
        }
    }
}

enum TreeRequest {
    Children(NodePath, usize),
    Search(String),
    Rooms,
}

struct TreeJob {
    worker: WorkerRun,
    request: TreeRequest,
}

impl TreeJob {
    fn spawn(source: &Path, request: TreeRequest) -> Result<Self, String> {
        let worker = WorkerRun::spawn("frame.json", |command, output| match &request {
            TreeRequest::Children(path, offset) => {
                command
                    .args(["--tree"])
                    .arg(source)
                    .arg(output)
                    .arg(path_argument(path))
                    .arg(offset.to_string());
            }
            TreeRequest::Search(query) => {
                command
                    .args(["--search"])
                    .arg(source)
                    .arg(output)
                    .arg(query);
            }
            TreeRequest::Rooms => {
                command.args(["--rooms"]).arg(source).arg(output);
            }
        })?;
        Ok(Self { worker, request })
    }

    fn poll(&mut self) -> Result<Option<TreeReply>, String> {
        let unavailable = Availability::ApiUnavailable;
        match self.worker.poll("Дерево NWD не ответило вовремя.")? {
            Some(status) if status.success() => {
                let bytes = self
                    .worker
                    .read_bounded("frame.json", MAX_FRAME)
                    .map_err(|error| unavailable.message(error))?;
                serde_json::from_slice(&bytes)
                    .map(Some)
                    .map_err(|error| unavailable.message(format_args!("Ответ дерева NWD: {error}")))
            }
            Some(status) => Err(self.worker.failure(
                "NWD_TREE_FAILED",
                status,
                "Не удалось прочитать ветвь дерева NWD.",
            )),
            None => Ok(None),
        }
    }
}

impl App {
    pub(super) fn reset_nwd_navigation(&mut self, cx: &mut Cx) {
        self.nwd_preview.navigation = Navigation::default();
        self.nwd_preview.source_sha256 = None;
        self.nwd_preview.model_bounds = None;
        self.nwd_preview.section = None;
        self.nwd_preview.section_anchor = None;
        self.nwd_preview.isolated.clear();
        self.ui
            .text_input(cx, ids!(nwd_tree_search))
            .set_text(cx, "");
        for id in BOUND_FIELDS {
            self.ui.text_input(cx, id).set_text(cx, "");
        }
        self.ui
            .label(cx, ids!(nwd_section_status))
            .set_text(cx, "Выключен");
        self.update_nwd_tree(cx, "Откройте NWD");
    }

    pub(super) fn open_nwd_navigation(&mut self, cx: &mut Cx, bounds: Option<SectionBounds>) {
        self.nwd_preview.model_bounds = bounds.filter(|b| b.valid());
        if let Some(bounds) = self.nwd_preview.model_bounds {
            self.write_nwd_section(cx, bounds);
        }
        self.start_tree_request(cx, TreeRequest::Children(Vec::new(), 0));
    }

    fn start_tree_request(&mut self, cx: &mut Cx, request: TreeRequest) {
        if self.nwd_preview.source_sha256.is_none() {
            self.update_nwd_tree(cx, "Сначала откройте NWD");
            return;
        }
        let source = self.ui.text_input(cx, ids!(nwd_path)).text();
        match TreeJob::spawn(Path::new(source.trim()), request) {
            Ok(job) => {
                self.nwd_preview.navigation.job = Some(job);
                self.update_nwd_tree(cx, "Чтение дерева NWD…");
            }
            Err(error) => self.update_nwd_tree(cx, &error),
        }
    }

    fn update_nwd_tree(&self, cx: &mut Cx, text: &str) {
        self.ui
            .nwd_tree(cx, ids!(nwd_tree_view))
            .set_rows(cx, self.nwd_preview.navigation.rows());
        self.ui.label(cx, ids!(nwd_tree_info)).set_text(cx, text);
        self.ui.redraw(cx);
    }

    pub(super) fn poll_nwd_navigation(&mut self, cx: &mut Cx) {
        let Some(job) = self.nwd_preview.navigation.job.as_mut() else {
            return;
        };
        let reply = match job.poll() {
            Ok(None) => return,
            Ok(Some(reply)) => Ok(reply),
            Err(error) => Err(error),
        };
        let Some(job) = self.nwd_preview.navigation.job.take() else {
            return;
        };
        let text = match reply {
            Err(error) => error,
            Ok(reply) if self.nwd_preview.source_sha256.as_ref() != Some(&reply.input_sha256) => {
                self.clear_nwd_frame(cx);
                self.reset_nwd_navigation(cx);
                "Файл NWD изменился. Откройте его снова.".into()
            }
            Ok(reply) => self.accept_nwd_tree_reply(&job.request, reply.tree),
        };
        self.update_nwd_tree(cx, &text);
    }

    fn accept_nwd_tree_reply(&mut self, request: &TreeRequest, payload: TreePayload) -> String {
        let nav = &mut self.nwd_preview.navigation;
        match request {
            TreeRequest::Children(path, _) => {
                if payload.parent_path != *path {
                    return "Ветка ответа NWD не совпала с запросом.".into();
                }
                let has_exact_count = payload.total_children.is_some();
                let count = payload.total_children.unwrap_or(payload.children.len());
                for node in payload.children {
                    nav.merge(node);
                }
                let branch = nav.branches.entry(path.clone()).or_default();
                branch.next_offset = payload.next_offset;
                branch.loaded = true;
                if has_exact_count {
                    format!("В ветви: {count}")
                } else {
                    format!("Загружено: {} · есть ещё", branch.paths.len())
                }
            }
            TreeRequest::Search(_) | TreeRequest::Rooms => {
                let count = payload.matches.len();
                let confirmed = payload
                    .matches
                    .iter()
                    .filter(|hit| {
                        hit.room_evidence
                            .as_ref()
                            .is_some_and(|evidence| evidence.confirmed_room_or_space)
                    })
                    .count();
                nav.matches = Some(payload.matches);
                if matches!(request, TreeRequest::Rooms) {
                    return if count == 0 {
                        "Помещения в дереве не подтверждены".into()
                    } else {
                        format!("Кандидаты: {count} · объёмы: {confirmed}")
                    };
                }
                format!(
                    "Найдено: {count}{}",
                    if payload.truncated { "+" } else { "" }
                )
            }
        }
    }

    pub(super) fn nwd_navigation_actions(
        &mut self,
        cx: &mut Cx,
        actions: &Actions,
        camera: &str,
    ) -> bool {
        let search = self.ui.text_input(cx, ids!(nwd_tree_search));
        if self.ui.button(cx, ids!(nwd_tree_find)).clicked(actions)
            || search.returned(actions).is_some()
        {
            let query = search.text().trim().to_owned();
            if query.is_empty() || query.chars().count() > 160 {
                self.update_nwd_tree(cx, "Введите от 1 до 160 символов");
            } else {
                self.start_tree_request(cx, TreeRequest::Search(query));
            }
        } else if self.ui.button(cx, ids!(nwd_tree_rooms)).clicked(actions) {
            self.start_tree_request(cx, TreeRequest::Rooms);
        } else if self.ui.button(cx, ids!(nwd_tree_home)).clicked(actions) {
            self.nwd_preview.navigation.matches = None;
            if self.nwd_preview.navigation.branches.is_empty() {
                self.start_tree_request(cx, TreeRequest::Children(Vec::new(), 0));
            } else {
                self.update_nwd_tree(cx, "Дерево модели");
            }
        } else if self.ui.button(cx, ids!(nwd_tree_isolate)).clicked(actions) {
            let selected = &self.nwd_preview.navigation.selected_paths;
            if selected.is_empty() {
                self.set_nwd_item(cx, "Выберите ветвь для изоляции.");
                return true;
            }
            self.nwd_preview.isolated = selected.iter().cloned().collect();
            self.start_nwd_request(cx, active_camera(camera), "all", None);
        } else if self.ui.button(cx, ids!(nwd_tree_show_all)).clicked(actions) {
            self.nwd_preview.isolated.clear();
            self.start_nwd_request(cx, active_camera(camera), "all", None);
        } else if self.ui.button(cx, ids!(nwd_section_apply)).clicked(actions) {
            if let Some(bounds) = self.read_nwd_section(cx) {
                self.activate_nwd_section(cx, bounds, active_camera(camera));
            }
        } else if self.ui.button(cx, ids!(nwd_section_clear)).clicked(actions) {
            self.nwd_preview.section = None;
            self.nwd_preview.section_anchor = None;
            self.nwd_preview.tool = NwdTool::View;
            self.start_nwd_request(cx, active_camera(camera), "all", None);
        } else if self.ui.button(cx, ids!(nwd_section_fit)).clicked(actions) {
            let bounds = self
                .nwd_preview
                .navigation
                .selected_node()
                .and_then(|node| node.bounds_m)
                .and_then(SectionBounds::from_node);
            if let Some(bounds) = bounds {
                self.write_nwd_section(cx, bounds);
                self.activate_nwd_section(cx, bounds, active_camera(camera));
            } else {
                self.set_nwd_item(
                    cx,
                    "Выберите в дереве объект с пространственными габаритами.",
                );
            }
        } else if self.ui.button(cx, ids!(nwd_section_xy)).clicked(actions) {
            self.nwd_preview.section_anchor = None;
            self.nwd_preview.tool = NwdTool::SectionXy;
            if self.nwd_preview.section.take().is_some() || camera != "top" {
                self.start_nwd_request(cx, "top", "all", None);
            } else {
                self.set_nwd_item(cx, "Укажите первый угол объёма на плане.");
                self.sync_nwd_overlay(cx);
            }
        } else {
            let widget = self.ui.nwd_tree(cx, ids!(nwd_tree_view));
            let Some(action) = widget.actions(actions).into_iter().next() else {
                return false;
            };
            self.apply_nwd_tree_action(cx, action);
        }
        true
    }

    fn apply_nwd_tree_action(&mut self, cx: &mut Cx, action: NwdTreeAction) {
        let nav = &mut self.nwd_preview.navigation;
        match action {
            NwdTreeAction::None => {}
            NwdTreeAction::Expand { path } => {
                nav.expanded.insert(path.clone());
                if nav.branches.get(&path).is_some_and(|branch| branch.loaded) {
                    self.update_nwd_tree(cx, "Дерево модели");
                } else {
                    self.start_tree_request(cx, TreeRequest::Children(path, 0));
                }
            }
            NwdTreeAction::Collapse { path } => {
                nav.expanded.remove(&path);
                self.update_nwd_tree(cx, "Дерево модели");
            }
            NwdTreeAction::LoadMore { path } => {
                let offset = nav
                    .branches
                    .get(&path)
                    .and_then(|branch| branch.next_offset)
                    .unwrap_or(0);
                self.start_tree_request(cx, TreeRequest::Children(path, offset));
            }
            NwdTreeAction::Select { path } => self.select_nwd_tree_node(cx, path),
            NwdTreeAction::ToggleSelected { path } => {
                if nav.selected_paths.remove(&path) {
                    if nav.selected.as_ref() == Some(&path) {
                        nav.selected = nav.selected_paths.iter().next().cloned();
                    }
                } else {
                    if nav.selected_paths.len() >= 64 {
                        self.set_nwd_item(cx, "Можно выбрать до 64 ветвей одновременно.");
                        return;
                    }
                    if !nav.nodes.contains_key(&path) {
                        let node = nav
                            .matches
                            .as_ref()
                            .and_then(|hits| hits.iter().find(|hit| hit.node.index_path == path))
                            .map(|hit| hit.node.clone());
                        if let Some(node) = node {
                            nav.merge(node);
                        }
                    }
                    if nav.nodes.contains_key(&path) {
                        nav.selected_paths.insert(path.clone());
                        nav.selected = Some(path);
                    }
                }
                let count = nav.selected_paths.len();
                self.set_nwd_item(cx, &format!("Выбрано ветвей: {count}"));
                self.update_nwd_tree(cx, &format!("Выбрано ветвей: {count}"));
            }
            NwdTreeAction::SearchResult { path } => {
                if let Some(hit) = nav
                    .matches
                    .take()
                    .and_then(|hits| hits.into_iter().find(|hit| hit.node.index_path == path))
                {
                    for node in hit.ancestry {
                        if node.index_path != path {
                            nav.expanded.insert(node.index_path.clone());
                        }
                        nav.merge(node);
                    }
                    nav.merge(hit.node);
                    self.select_nwd_tree_node(cx, path);
                }
            }
        }
    }

    fn select_nwd_tree_node(&mut self, cx: &mut Cx, path: NodePath) {
        let nav = &mut self.nwd_preview.navigation;
        if !nav.nodes.contains_key(&path) {
            return;
        }
        nav.selected = Some(path.clone());
        nav.selected_paths.clear();
        nav.selected_paths.insert(path.clone());
        let Some(node) = nav.selected_node() else {
            return;
        };
        let mut text = format!(
            "{} · {} · /{}",
            node.label(),
            node.class_display_name,
            path_argument(&path)
        );
        if let Some(SectionBounds([x0, y0, z0, x1, y1, z1])) = node.bounds_m {
            text.push_str(&format!(
                " · {:.2} × {:.2} × {:.2} м",
                x1 - x0,
                y1 - y0,
                z1 - z0
            ));
        }
        self.set_nwd_item(cx, &text);
        self.update_nwd_tree(cx, "Дерево модели");
    }

    fn read_nwd_section(&self, cx: &mut Cx) -> Option<SectionBounds> {
        let values = SectionBounds(BOUND_FIELDS.map(|id| {
            self.ui
                .text_input(cx, id)
                .text()
                .trim()
                .replace(',', ".")
                .parse()
                .unwrap_or(f64::NAN)
        }));
        if values.valid() {
            Some(values)
        } else {
            self.set_nwd_item(cx, "Введите шесть конечных координат. Верхняя граница каждой оси должна быть выше нижней хотя бы на 1 мм.");
            None
        }
    }

    fn write_nwd_section(&self, cx: &mut Cx, bounds: SectionBounds) {
        for (id, value) in BOUND_FIELDS.into_iter().zip(bounds.0) {
            self.ui
                .text_input(cx, id)
                .set_text(cx, &format!("{value:.6}"));
        }
    }

    fn activate_nwd_section(&mut self, cx: &mut Cx, bounds: SectionBounds, camera: &str) {
        self.nwd_preview.tool = NwdTool::View;
        self.nwd_preview.section = Some(bounds);
        self.nwd_preview.section_anchor = None;
        self.start_nwd_request(cx, camera, "all", None);
    }

    pub(super) fn nwd_section_xy_click(&mut self, cx: &mut Cx, uv: [f64; 2]) {
        let point = self
            .nwd_preview
            .frame
            .as_ref()
            .and_then(|frame| frame.plan)
            .and_then(|plan| plan.world_at(uv));
        let Some(point) = point else {
            self.set_nwd_item(cx, "Кадр не имеет подтверждённой привязки XY.");
            return;
        };
        if let Some(first) = self.nwd_preview.section_anchor.take() {
            let mut bounds = BOUND_FIELDS.map(|id| {
                self.ui
                    .text_input(cx, id)
                    .text()
                    .trim()
                    .replace(',', ".")
                    .parse()
                    .unwrap_or(f64::NAN)
            });
            bounds[0] = first[0].min(point[0]);
            bounds[1] = first[1].min(point[1]);
            bounds[3] = first[0].max(point[0]);
            bounds[4] = first[1].max(point[1]);
            let bounds = SectionBounds(bounds);
            if bounds.valid() {
                self.write_nwd_section(cx, bounds);
                self.activate_nwd_section(cx, bounds, "front-left-top");
            } else {
                self.set_nwd_item(
                    cx,
                    "Укажите два разных угла и корректные нижнюю и верхнюю отметки Z.",
                );
                self.sync_nwd_overlay(cx);
            }
        } else {
            self.nwd_preview.section_anchor = Some(point);
            self.sync_nwd_overlay(cx);
            self.set_nwd_item(cx, "Укажите противоположный угол объёма.");
        }
    }
}

fn active_camera(camera: &str) -> &str {
    if camera == "default" { "fit" } else { camera }
}
