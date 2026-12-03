//! The graph canvas: a pan/zoom view with boxes for states, curved labelled
//! arrows for transitions and a "von jedem Zustand" box for any-state
//! transitions. Positions are world coordinates of a box's top-left corner.
use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    epaint::CubicBezierShape, Align2, FontId, Galley, PointerButton, Pos2, Rect, Sense, Shape,
    Stroke,
};

use super::*;

const NODE_HEIGHT: f32 = 54.0;
const ANY_SIZE: Vec2 = Vec2::new(170.0, 40.0);
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 3.0;
const PORT_RADIUS: f32 = 6.0;
const LANE: f32 = 36.0;
const MIN_CANVAS_HEIGHT: f32 = 420.0;
const ACCENT: Color32 = Color32::from_rgb(235, 165, 35);
const LIVE: Color32 = Color32::from_rgb(250, 200, 60);
const ANY_COLOR: Color32 = Color32::from_rgb(160, 120, 220);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct View {
    pub pan: Vec2,
    pub zoom: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            pan: Vec2::ZERO,
            zoom: 1.0,
        }
    }
}

impl View {
    pub fn to_screen(self, origin: Pos2, world: Vec2) -> Pos2 {
        origin + self.pan + world * self.zoom
    }
    pub fn to_world(self, origin: Pos2, screen: Pos2) -> Vec2 {
        (screen - origin - self.pan) / self.zoom
    }
    /// Zoom by `factor`, keeping the world point under `cursor` in place.
    pub fn zoom_at(&mut self, origin: Pos2, cursor: Pos2, factor: f32) {
        let world = self.to_world(origin, cursor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan = cursor - origin - world * self.zoom;
    }
    /// Show all of `bounds` (world) in a viewport of `size`.
    pub fn fit(&mut self, size: Vec2, bounds: Rect) {
        if !bounds.is_finite() || bounds.width() <= 0.0 {
            return;
        }
        let margin = 48.0;
        self.zoom = ((size.x - 2.0 * margin).max(40.0) / bounds.width())
            .min((size.y - 2.0 * margin).max(40.0) / bounds.height())
            .clamp(MIN_ZOOM, 1.25);
        self.pan = size * 0.5 - bounds.center().to_vec2() * self.zoom;
    }
}

/// What an ongoing pointer drag does.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Drag {
    #[default]
    None,
    Pan,
    Move(String),
    Connect(String),
}

/// What lies under the pointer (`Node("*")` is the any-state box).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Hit {
    #[default]
    Background,
    Node(String),
    Port(String),
    Edge(usize),
}

struct NodeBox {
    id: String,
    /// Index into `states`; `None` for the any-state box.
    state: Option<usize>,
    rect: Rect,
}

struct EdgeShape {
    index: usize,
    points: [Pos2; 4],
    label: Option<(Arc<Galley>, Rect)>,
    any: bool,
}

struct Geometry {
    origin: Pos2,
    nodes: Vec<NodeBox>,
    edges: Vec<EdgeShape>,
}

impl Geometry {
    fn node(&self, id: &str) -> Option<&NodeBox> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

fn port(rect: Rect) -> Pos2 {
    rect.right_center()
}

fn bezier(p: &[Pos2; 4], t: f32) -> Pos2 {
    let u = 1.0 - t;
    let v = p[0].to_vec2() * (u * u * u)
        + p[1].to_vec2() * (3.0 * u * u * t)
        + p[2].to_vec2() * (3.0 * u * t * t)
        + p[3].to_vec2() * (t * t * t);
    v.to_pos2()
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

fn near_curve(points: &[Pos2; 4], p: Pos2, tolerance: f32) -> bool {
    let mut previous = points[0];
    (1..=24).any(|i| {
        let next = bezier(points, i as f32 / 24.0);
        let hit = distance_to_segment(p, previous, next) <= tolerance;
        previous = next;
        hit
    })
}

/// Where the ray from the rect's centre towards `toward` leaves the rect.
fn boundary(rect: Rect, toward: Pos2, gap: f32) -> Pos2 {
    let c = rect.center();
    let d = toward - c;
    if d.length() < 1e-3 {
        return c;
    }
    let sx = if d.x.abs() > 1e-6 {
        (rect.width() * 0.5 + gap) / d.x.abs()
    } else {
        f32::INFINITY
    };
    let sy = if d.y.abs() > 1e-6 {
        (rect.height() * 0.5 + gap) / d.y.abs()
    } else {
        f32::INFINITY
    };
    c + d * sx.min(sy)
}

/// A curve between two boxes, bent `lane` steps sideways from the line
/// between the canonical pair (so opposite directions use opposite sides).
fn curve(a: Rect, b: Rect, canonical: (Pos2, Pos2), lane: f32, zoom: f32) -> [Pos2; 4] {
    let d = canonical.1 - canonical.0;
    let normal = Vec2::new(-d.y, d.x) / d.length().max(1.0);
    let mid = a.center().lerp(b.center(), 0.5);
    let bent = mid + normal * lane * LANE * zoom;
    // Quadratic control point whose curve passes through `bent` at t = 0.5.
    let q = bent + (bent - mid);
    let p0 = boundary(a, q, 2.0 * zoom);
    let p3 = boundary(b, q, 4.0 * zoom);
    [
        p0,
        p0 + (q - p0) * (2.0 / 3.0),
        p3 + (q - p3) * (2.0 / 3.0),
        p3,
    ]
}

fn self_loop(rect: Rect, nth: usize, zoom: f32) -> [Pos2; 4] {
    let top = rect.top();
    let x = rect.center().x;
    let height = (54.0 + 30.0 * nth as f32) * zoom;
    let spread = (44.0 + 14.0 * nth as f32) * zoom;
    [
        Pos2::new(x - 16.0 * zoom, top),
        Pos2::new(x - spread, top - height),
        Pos2::new(x + spread, top - height),
        Pos2::new(x + 16.0 * zoom, top - 3.0 * zoom),
    ]
}

/// 0, 1, -1, 2, -2, … for edges that all run the same way.
fn zigzag(n: usize) -> f32 {
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        n.div_ceil(2) as f32
    } else {
        -((n / 2) as f32)
    }
}

/// Side-offset of every edge between two different boxes: one direction only
/// fans out around the straight line, both directions use opposite sides.
pub(super) fn lanes(edges: &[(usize, usize, usize)]) -> HashMap<usize, f32> {
    let mut groups: HashMap<(usize, usize), Vec<(usize, bool)>> = HashMap::new();
    for &(index, a, b) in edges {
        if a != b {
            groups
                .entry((a.min(b), a.max(b)))
                .or_default()
                .push((index, a < b));
        }
    }
    let mut out = HashMap::new();
    for members in groups.values() {
        let both = members.iter().any(|m| m.1) && members.iter().any(|m| !m.1);
        let (mut forward, mut backward) = (0usize, 0usize);
        for &(index, is_forward) in members {
            let lane = if both {
                if is_forward {
                    forward += 1;
                    forward as f32
                } else {
                    backward += 1;
                    -(backward as f32)
                }
            } else {
                let n = forward;
                forward += 1;
                zigzag(n)
            };
            out.insert(index, lane);
        }
    }
    out
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.into()
    } else {
        let mut short: String = text.chars().take(max - 1).collect();
        short.push('…');
        short
    }
}

impl StateGraph {
    /// Toolbar, graph and a status line. `active` is the live preview's state.
    pub fn canvas_ui(&mut self, ui: &mut egui::Ui, project: &Project, active: Option<&str>) {
        if self.draft.is_none() {
            return;
        }
        let index = self.source.as_ref().map(|(i, _)| *i).unwrap_or(0);
        ui.push_id(("state_canvas", index), |ui| {
            self.canvas_inner(ui, project, active)
        });
    }

    fn any_visible(&self) -> bool {
        self.show_any
            || self
                .draft
                .as_ref()
                .is_some_and(|m| m.transitions.iter().any(|t| t.from == ANY_STATE))
    }

    fn world_size(&self, ui: &egui::Ui, state: &State, initial: bool) -> Vec2 {
        let name = if initial {
            format!("▶ {}", state.id)
        } else {
            state.id.clone()
        };
        let width = ui.fonts(|f| {
            f.layout_no_wrap(name, FontId::proportional(15.0), Color32::WHITE)
                .size()
                .x
        });
        Vec2::new((width + 48.0).clamp(130.0, 300.0), NODE_HEIGHT)
    }

    fn geometry(&self, ui: &egui::Ui, project: &Project, origin: Pos2) -> Geometry {
        let machine = self.draft.as_ref().unwrap();
        let zoom = self.view.zoom;
        let mut nodes = vec![];
        for (i, state) in machine.states.iter().take(MAX_DRAWN_STATES).enumerate() {
            let position = self.positions.get(&state.id).copied().unwrap_or_default();
            let size = self.world_size(ui, state, state.id == machine.initial);
            nodes.push(NodeBox {
                id: state.id.clone(),
                state: Some(i),
                rect: Rect::from_min_size(self.view.to_screen(origin, position), size * zoom),
            });
        }
        if self.any_visible() {
            let position = self.positions.get(ANY_STATE).copied().unwrap_or_default();
            nodes.push(NodeBox {
                id: ANY_STATE.into(),
                state: None,
                rect: Rect::from_min_size(self.view.to_screen(origin, position), ANY_SIZE * zoom),
            });
        }
        let lookup: HashMap<&str, usize> = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let resolved: Vec<(usize, usize, usize)> = machine
            .transitions
            .iter()
            .take(MAX_DRAWN_ARROWS)
            .enumerate()
            .filter_map(|(i, t)| {
                Some((
                    i,
                    *lookup.get(t.from.as_str())?,
                    *lookup.get(t.to.as_str())?,
                ))
            })
            .collect();
        let lanes = lanes(&resolved);
        let mut loops: HashMap<usize, usize> = HashMap::new();
        let font = FontId::proportional((12.0 * zoom).min(16.0));
        let show_labels = zoom >= 0.45;
        let edges = resolved
            .iter()
            .map(|&(index, a, b)| {
                let points = if a == b {
                    let nth = loops.entry(a).or_default();
                    *nth += 1;
                    self_loop(nodes[a].rect, *nth - 1, zoom)
                } else {
                    let (first, second) = (a.min(b), a.max(b));
                    curve(
                        nodes[a].rect,
                        nodes[b].rect,
                        (nodes[first].rect.center(), nodes[second].rect.center()),
                        lanes.get(&index).copied().unwrap_or(0.0),
                        zoom,
                    )
                };
                let label = show_labels.then(|| {
                    let text = shorten(&transition_label(&machine.transitions[index], project), 44);
                    let galley =
                        ui.fonts(|f| f.layout_no_wrap(text, font.clone(), Color32::PLACEHOLDER));
                    let center = if a == b {
                        bezier(&points, 0.5) - Vec2::new(0.0, galley.size().y * 0.5 + 2.0)
                    } else {
                        bezier(&points, 0.5)
                    };
                    let rect = Rect::from_center_size(center, galley.size())
                        .expand2(Vec2::new(5.0, 2.0) * zoom.max(0.6));
                    (galley, rect)
                });
                EdgeShape {
                    index,
                    points,
                    label,
                    any: machine.transitions[index].from == ANY_STATE,
                }
            })
            .collect();
        Geometry {
            origin,
            nodes,
            edges,
        }
    }

    fn hit(&self, g: &Geometry, pos: Pos2) -> Hit {
        let reach = (PORT_RADIUS * self.view.zoom).max(4.0) + 5.0;
        for node in g.nodes.iter().rev() {
            if port(node.rect).distance(pos) <= reach {
                return Hit::Port(node.id.clone());
            }
        }
        for node in g.nodes.iter().rev() {
            if node.rect.contains(pos) {
                return Hit::Node(node.id.clone());
            }
        }
        for edge in g.edges.iter().rev() {
            if edge.label.as_ref().is_some_and(|(_, r)| r.contains(pos)) {
                return Hit::Edge(edge.index);
            }
        }
        for edge in g.edges.iter().rev() {
            if near_curve(&edge.points, pos, 6.0) {
                return Hit::Edge(edge.index);
            }
        }
        Hit::Background
    }

    /// Bounds of every drawn box in world coordinates.
    fn world_bounds(&self, ui: &egui::Ui) -> Rect {
        let machine = self.draft.as_ref().unwrap();
        let mut bounds = Rect::NOTHING;
        for state in machine.states.iter().take(MAX_DRAWN_STATES) {
            let p = self.positions.get(&state.id).copied().unwrap_or_default();
            let size = self.world_size(ui, state, state.id == machine.initial);
            bounds = bounds.union(Rect::from_min_size(p.to_pos2(), size));
        }
        if self.any_visible() {
            let p = self.positions.get(ANY_STATE).copied().unwrap_or_default();
            bounds = bounds.union(Rect::from_min_size(p.to_pos2(), ANY_SIZE));
        }
        // Room for self-loops above the boxes.
        bounds.min.y -= 70.0;
        bounds
    }

    fn arrange(&mut self) {
        let Some(machine) = self.draft.as_ref() else {
            return;
        };
        let auto = auto_layout(machine);
        for (state, p) in machine.states.iter().zip(auto) {
            self.positions.insert(state.id.clone(), p);
        }
        let without_any: BTreeMap<String, Vec2> = self
            .positions
            .iter()
            .filter(|(id, _)| id.as_str() != ANY_STATE)
            .map(|(id, p)| (id.clone(), *p))
            .collect();
        self.positions
            .insert(ANY_STATE.into(), any_default_position(&without_any));
        self.store_layout();
        self.fit_pending = true;
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let mut add = false;
        let mut fit = false;
        ui.horizontal_wrapped(|ui| {
            add = ui
                .button(tr("+ Zustand"))
                .on_hover_text(tr("Neuer Zustand in der Mitte. Auch: Doppelklick auf eine leere Stelle."))
                .clicked();
            if ui
                .button(tr("+ Übergang von jedem Zustand"))
                .on_hover_text(tr("Ein Weg, der aus jedem Zustand führt – z. B. „Zurücksetzen“. Danach auf das Ziel klicken."))
                .clicked()
            {
                self.show_any = true;
                self.connecting = Some(ANY_STATE.into());
            }
            ui.separator();
            fit = ui
                .button(tr("Alles zeigen"))
                .on_hover_text(tr("Zoom und Ausschnitt so wählen, dass alle Zustände zu sehen sind."))
                .clicked();
            if ui
                .button(tr("Automatisch anordnen"))
                .on_hover_text(tr("Ordnet alle Zustände neu an, vom Start aus von links nach rechts."))
                .clicked()
            {
                self.arrange();
            }
            ui.separator();
            if ui.button("−").on_hover_text(tr("Verkleinern")).clicked() {
                self.view.zoom = (self.view.zoom / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            }
            ui.label(format!("{:.0} %", self.view.zoom * 100.0));
            if ui.button("+").on_hover_text(tr("Vergrößern")).clicked() {
                self.view.zoom = (self.view.zoom * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
            }
        });
        if let Some(from) = self.connecting.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    ACCENT,
                    trf(
                        "Neuer Übergang {} › … Jetzt auf den Zielzustand klicken (Esc bricht ab).",
                        &[from_name(&from).to_string()],
                    ),
                );
                if ui.button(tr("Abbrechen")).clicked() {
                    self.connecting = None;
                }
            });
        }
        (add, fit)
    }

    fn canvas_inner(&mut self, ui: &mut egui::Ui, project: &Project, active: Option<&str>) {
        let (add, fit) = self.toolbar(ui);
        let (states, arrows) = {
            let m = self.draft.as_ref().unwrap();
            (m.states.len(), m.transitions.len())
        };
        if states > MAX_DRAWN_STATES || arrows > MAX_DRAWN_ARROWS {
            ui.small(trf(
                "Der Graph zeigt höchstens {} Zustände und {} Pfeile. Alle bleiben über die Liste rechts bearbeitbar.",
                &[MAX_DRAWN_STATES.to_string(), MAX_DRAWN_ARROWS.to_string()],
            ));
        }
        let size = Vec2::new(
            ui.available_width().max(200.0),
            (ui.available_height() - 26.0).max(MIN_CANVAS_HEIGHT),
        );
        let (_, rect) = ui.allocate_space(size);
        let id = ui.id().with("graph_canvas");
        self.canvas_id = Some(id);
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let origin = rect.min;
        if fit || std::mem::take(&mut self.fit_pending) {
            let bounds = self.world_bounds(ui);
            self.view.fit(rect.size(), bounds);
        }
        if add {
            let center = self.view.to_world(origin, rect.center());
            self.add_state_at(center - Vec2::new(70.0, NODE_HEIGHT * 0.5));
        }
        let visible = rect.intersect(ui.clip_rect());
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let mut g = self.geometry(ui, project, origin);
        let hovered = pointer
            .filter(|p| visible.contains(*p))
            .map(|p| self.hit(&g, p))
            .unwrap_or_default();
        self.pointer_input(ui, &response, &g, rect, pointer);
        self.keyboard_input(ui, &response);
        // Draw what the input just changed.
        g = self.geometry(ui, project, origin);
        let painter = ui.painter_at(rect);
        self.paint(
            ui,
            &painter,
            &g,
            rect,
            &hovered,
            active,
            pointer,
            response.has_focus(),
        );
        self.boxes = g.nodes.iter().map(|n| (n.id.clone(), n.rect)).collect();
        self.canvas_rect = Some(rect);
        self.overlays(ui, &g, rect);
        self.status_line(ui, project, &hovered, active);
    }

    fn pointer_input(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        g: &Geometry,
        rect: Rect,
        pointer: Option<Pos2>,
    ) {
        let origin = g.origin;
        let visible = rect.intersect(ui.clip_rect());
        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.raw_scroll_delta, i.zoom_delta()));
            let factor = if pinch != 1.0 {
                pinch
            } else if scroll.y != 0.0 {
                (scroll.y * 0.0015).exp()
            } else {
                1.0
            };
            if let (true, Some(p)) = (factor != 1.0, pointer) {
                self.view.zoom_at(origin, p, factor);
            }
        }
        if response.clicked() || response.drag_started() || response.secondary_clicked() {
            response.request_focus();
        }
        if response.drag_started_by(PointerButton::Middle) {
            self.drag = Drag::Pan;
        } else if response.drag_started_by(PointerButton::Primary) {
            let start = ui
                .input(|i| i.pointer.press_origin())
                .or(pointer)
                .unwrap_or(rect.center());
            self.drag = match self.hit(g, start) {
                Hit::Port(id) => {
                    self.connecting = Some(id.clone());
                    Drag::Connect(id)
                }
                Hit::Node(id) => {
                    if id != ANY_STATE {
                        self.select_state(&id);
                    }
                    Drag::Move(id)
                }
                _ => Drag::Pan,
            };
        }
        if response.dragged() {
            let delta = response.drag_delta();
            match &self.drag {
                Drag::Pan => self.view.pan += delta,
                Drag::Move(id) => {
                    if let Some(p) = self.positions.get_mut(id) {
                        *p += delta / self.view.zoom;
                    }
                }
                _ => {}
            }
        }
        if response.drag_stopped() {
            match std::mem::take(&mut self.drag) {
                Drag::Move(_) => self.store_layout(),
                Drag::Connect(from) => {
                    let target = pointer
                        .filter(|p| visible.contains(*p))
                        .map(|p| self.hit(g, p));
                    if let Some(Hit::Node(to) | Hit::Port(to)) = target {
                        if to != ANY_STATE {
                            self.connect_ids(&from, &to);
                        }
                    }
                    self.connecting = None;
                }
                _ => {}
            }
        }
        let at = pointer
            .filter(|p| visible.contains(*p))
            .map(|p| self.hit(g, p))
            .unwrap_or_default();
        // Enter/Space "click" a focused widget too; only real pointer clicks count here.
        if response.clicked_by(PointerButton::Primary) {
            match (&at, self.connecting.clone()) {
                (Hit::Node(to) | Hit::Port(to), Some(from)) if to != ANY_STATE => {
                    self.connect_ids(&from, to);
                }
                (Hit::Background, Some(_)) => self.connecting = None,
                (Hit::Node(id) | Hit::Port(id), None) if id != ANY_STATE => {
                    self.select_state(id);
                }
                (Hit::Edge(i), _) => {
                    self.connecting = None;
                    self.selection = Selection::Edge(*i);
                }
                (Hit::Background, None) => self.selection = Selection::None,
                _ => {}
            }
        }
        if response.double_clicked() {
            match &at {
                Hit::Node(id) if id != ANY_STATE => self.start_rename(id),
                Hit::Edge(i) => {
                    self.selection = Selection::Edge(*i);
                    self.reveal_details = true;
                }
                Hit::Background => {
                    if let Some(p) = pointer {
                        let world = self.view.to_world(origin, p);
                        self.add_state_at(world - Vec2::new(70.0, NODE_HEIGHT * 0.5));
                    }
                }
                _ => {}
            }
        }
        if response.secondary_clicked() {
            self.menu_target = at;
            self.menu_world = pointer
                .map(|p| self.view.to_world(origin, p))
                .unwrap_or_default();
        }
        response.context_menu(|ui| self.context_menu(ui));
    }

    fn context_menu(&mut self, ui: &mut egui::Ui) {
        let initial = self
            .draft
            .as_ref()
            .map(|m| m.initial.clone())
            .unwrap_or_default();
        match self.menu_target.clone() {
            Hit::Node(id) | Hit::Port(id) if id == ANY_STATE => {
                if ui.button(tr("Übergang von jedem Zustand …")).clicked() {
                    self.connecting = Some(ANY_STATE.into());
                    ui.close_menu();
                }
                let used = self
                    .draft
                    .as_ref()
                    .is_some_and(|m| m.transitions.iter().any(|t| t.from == ANY_STATE));
                if ui
                    .add_enabled(!used, egui::Button::new(tr("Ausblenden")))
                    .clicked()
                {
                    self.show_any = false;
                    ui.close_menu();
                }
            }
            Hit::Node(id) | Hit::Port(id) => {
                ui.label(egui::RichText::new(&id).strong());
                if ui.button(tr("Umbenennen")).clicked() {
                    self.select_state(&id);
                    self.start_rename(&id);
                    ui.close_menu();
                }
                if ui
                    .add_enabled(id != initial, egui::Button::new(tr("Als Start setzen")))
                    .clicked()
                {
                    if let Some(m) = self.draft.as_mut() {
                        m.initial = id.clone();
                    }
                    ui.close_menu();
                }
                if ui.button(tr("Übergang von hier")).clicked() {
                    self.select_state(&id);
                    self.connecting = Some(id.clone());
                    ui.close_menu();
                }
                if ui.button(tr("Was dieser Zustand tut …")).clicked() {
                    self.select_state(&id);
                    self.reveal_details = true;
                    ui.close_menu();
                }
                ui.separator();
                if ui.button(tr("Löschen …")).clicked() {
                    self.select_state(&id);
                    self.confirm_delete = Some(id.clone());
                    ui.close_menu();
                }
            }
            Hit::Edge(i) => {
                if ui.button(tr("Bearbeiten")).clicked() {
                    self.selection = Selection::Edge(i);
                    self.reveal_details = true;
                    ui.close_menu();
                }
                if ui.button(tr("Übergang löschen")).clicked() {
                    self.delete_edge(i);
                    ui.close_menu();
                }
            }
            Hit::Background => {
                if ui.button(tr("Neuer Zustand hier")).clicked() {
                    let at = self.menu_world - Vec2::new(70.0, NODE_HEIGHT * 0.5);
                    self.add_state_at(at);
                    ui.close_menu();
                }
                if ui.button(tr("Übergang von jedem Zustand …")).clicked() {
                    self.show_any = true;
                    self.connecting = Some(ANY_STATE.into());
                    ui.close_menu();
                }
                if ui.button(tr("Alles zeigen")).clicked() {
                    self.fit_pending = true;
                    ui.close_menu();
                }
                if ui.button(tr("Automatisch anordnen")).clicked() {
                    self.arrange();
                    ui.close_menu();
                }
            }
        }
    }

    fn keyboard_input(&mut self, ui: &mut egui::Ui, response: &egui::Response) {
        if !response.has_focus() {
            return;
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        let presses: Vec<(egui::Key, egui::Modifiers)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (key, modifiers) in presses {
            if modifiers.command || modifiers.alt {
                continue;
            }
            let step = if modifiers.shift { 50.0 } else { 10.0 };
            let arrow = match key {
                egui::Key::ArrowLeft => Some(Vec2::new(-step, 0.0)),
                egui::Key::ArrowRight => Some(Vec2::new(step, 0.0)),
                egui::Key::ArrowUp => Some(Vec2::new(0.0, -step)),
                egui::Key::ArrowDown => Some(Vec2::new(0.0, step)),
                _ => None,
            };
            match (key, self.selection.clone()) {
                (egui::Key::Tab, _) => self.cycle_states(modifiers.shift),
                (_, Selection::State(id)) if arrow.is_some() => {
                    if let Some(p) = self.positions.get_mut(&id) {
                        *p += arrow.unwrap();
                    }
                    self.store_layout();
                }
                _ if arrow.is_some() => self.view.pan -= arrow.unwrap() * 4.0,
                (egui::Key::Enter, Selection::State(_) | Selection::Edge(_)) => {
                    self.reveal_details = true
                }
                (egui::Key::F2, Selection::State(id)) => self.start_rename(&id),
                (egui::Key::Delete | egui::Key::Backspace, Selection::State(id)) => {
                    self.confirm_delete = Some(id)
                }
                (egui::Key::Delete | egui::Key::Backspace, Selection::Edge(i)) => {
                    self.delete_edge(i)
                }
                (egui::Key::Escape, _) => {
                    if self.connecting.is_some() {
                        self.connecting = None;
                    } else if self.confirm_delete.is_some() {
                        self.confirm_delete = None;
                    } else {
                        self.selection = Selection::None;
                    }
                }
                _ => {}
            }
        }
    }

    /// Tab / Shift+Tab: next / previous state in list order.
    fn cycle_states(&mut self, backwards: bool) {
        let Some(machine) = self.draft.as_ref() else {
            return;
        };
        let count = machine.states.len();
        if count == 0 {
            return;
        }
        let current = match &self.selection {
            Selection::State(id) => machine.states.iter().position(|s| &s.id == id),
            _ => None,
        };
        let next = match (current, backwards) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(i), false) => (i + 1) % count,
            (Some(i), true) => (i + count - 1) % count,
        };
        let id = machine.states[next].id.clone();
        self.select_state(&id);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        g: &Geometry,
        rect: Rect,
        hovered: &Hit,
        active: Option<&str>,
        pointer: Option<Pos2>,
        focused: bool,
    ) {
        let visuals = ui.visuals();
        let zoom = self.view.zoom;
        painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
        // Dot grid for orientation.
        let step = 40.0 * zoom;
        if step >= 14.0 {
            let dot = visuals.weak_text_color().gamma_multiply(0.35);
            let start = g.origin + self.view.pan;
            let first_x = rect.left() + (start.x - rect.left()).rem_euclid(step);
            let first_y = rect.top() + (start.y - rect.top()).rem_euclid(step);
            let mut y = first_y;
            while y < rect.bottom() {
                let mut x = first_x;
                while x < rect.right() {
                    painter.circle_filled(Pos2::new(x, y), 1.0, dot);
                    x += step;
                }
                y += step;
            }
        }
        let machine = self.draft.as_ref().unwrap();
        let edge_color = visuals.text_color().gamma_multiply(0.7);
        let width = (1.6 * zoom).clamp(1.0, 3.0);
        for edge in &g.edges {
            let selected = self.selection == Selection::Edge(edge.index);
            let hot = *hovered == Hit::Edge(edge.index);
            let color = if selected {
                ACCENT
            } else if edge.any {
                ANY_COLOR
            } else if hot {
                visuals.strong_text_color()
            } else {
                edge_color
            };
            let stroke = Stroke::new(if selected || hot { width + 1.0 } else { width }, color);
            draw_curve(painter, &edge.points, stroke, edge.any);
            arrow_head(painter, &edge.points, color, zoom);
            if let Some((galley, label)) = &edge.label {
                painter.rect(
                    *label,
                    4.0,
                    visuals.panel_fill.gamma_multiply(0.95),
                    Stroke::new(
                        1.0_f32,
                        color.gamma_multiply(if selected { 1.0 } else { 0.5 }),
                    ),
                    egui::StrokeKind::Inside,
                );
                painter.galley(
                    label.center() - galley.size() * 0.5,
                    galley.clone(),
                    if selected {
                        ACCENT
                    } else {
                        visuals.text_color()
                    },
                );
            }
        }
        for node in &g.nodes {
            let r = node.rect;
            let Some(index) = node.state else {
                // The any-state box: dashed outline.
                let color = ANY_COLOR;
                painter.rect_filled(r, 8.0 * zoom, color.gamma_multiply(0.12));
                let corners = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ];
                painter.extend(Shape::dashed_line(
                    &corners,
                    Stroke::new(1.5_f32, color),
                    6.0,
                    4.0,
                ));
                painter.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    tr("von jedem Zustand"),
                    FontId::proportional(13.0 * zoom),
                    color,
                );
                painter.circle_filled(port(r), (PORT_RADIUS * zoom).max(3.0), color);
                continue;
            };
            let state = &machine.states[index];
            let selected = self.selection == Selection::State(state.id.clone());
            let initial = state.id == machine.initial;
            let live = active == Some(state.id.as_str());
            let hot = matches!(hovered, Hit::Node(id) | Hit::Port(id) if *id == state.id);
            let radius = 8.0 * zoom;
            if live {
                painter.rect_stroke(
                    r.expand(5.0 * zoom),
                    radius + 4.0,
                    Stroke::new(3.0 * zoom.max(0.5), LIVE),
                    egui::StrokeKind::Outside,
                );
            }
            let fill = if selected {
                visuals.selection.bg_fill
            } else if hot {
                visuals.widgets.hovered.bg_fill
            } else {
                visuals.widgets.inactive.bg_fill
            };
            let border = if initial {
                Stroke::new(2.5 * zoom.max(0.5), START_COLOR)
            } else {
                visuals.widgets.noninteractive.bg_stroke
            };
            painter.rect(r, radius, fill, border, egui::StrokeKind::Inside);
            if selected {
                painter.rect_stroke(
                    r.expand(2.0),
                    radius + 2.0,
                    Stroke::new(2.0_f32, ACCENT),
                    egui::StrokeKind::Outside,
                );
            }
            let text_color = if selected {
                Color32::WHITE
            } else {
                visuals.strong_text_color()
            };
            let name = if initial {
                format!("▶ {}", state.id)
            } else {
                state.id.clone()
            };
            let clip = painter.with_clip_rect(r.intersect(rect));
            if zoom >= 0.5 {
                clip.text(
                    Pos2::new(r.center().x, r.top() + r.height() * 0.38),
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(15.0 * zoom),
                    text_color,
                );
                clip.text(
                    Pos2::new(r.center().x, r.top() + r.height() * 0.74),
                    Align2::CENTER_CENTER,
                    state_summary(state),
                    FontId::proportional(11.0 * zoom),
                    text_color.gamma_multiply(0.7),
                );
            } else {
                clip.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(15.0 * zoom),
                    text_color,
                );
            }
            if live {
                painter.text(
                    r.right_top() + Vec2::new(-4.0, -4.0) * zoom,
                    Align2::RIGHT_BOTTOM,
                    tr("⚫ jetzt aktiv"),
                    FontId::proportional((11.0 * zoom).max(9.0)),
                    LIVE,
                );
            }
            let port_hot = *hovered == Hit::Port(state.id.clone());
            painter.circle(
                port(r),
                (PORT_RADIUS * zoom).max(3.0) + if port_hot { 2.0 } else { 0.0 },
                if port_hot { ACCENT } else { edge_color },
                Stroke::new(1.0_f32, visuals.extreme_bg_color),
            );
        }
        // Rubber band of a new connection.
        if let (Some(from), Some(p)) = (self.connecting.as_ref(), pointer) {
            if let Some(source) = g.node(from) {
                let a = port(source.rect);
                let points = [a, a + (p - a) * 0.33, a + (p - a) * 0.66, p];
                draw_curve(painter, &points, Stroke::new(2.0_f32, ACCENT), true);
                arrow_head(painter, &points, ACCENT, zoom.max(0.8));
            }
        }
        if focused {
            painter.rect_stroke(
                rect.shrink(1.0),
                4.0,
                Stroke::new(1.5_f32, visuals.selection.stroke.color),
                egui::StrokeKind::Inside,
            );
        }
    }

    /// Floating name field at a state and the delete confirmation.
    fn overlays(&mut self, ui: &mut egui::Ui, g: &Geometry, rect: Rect) {
        if let Some(mut renaming) = self.renaming.clone().filter(|r| !r.in_panel) {
            if let Some(node) = g.node(&renaming.old) {
                let mut done = None;
                let at = node.rect.left_top().clamp(rect.min, rect.max);
                egui::Area::new(ui.id().with("rename_state"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(at)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.label(tr("Name des Zustands:"));
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut renaming.text)
                                    .desired_width(node.rect.width().max(180.0)),
                            );
                            if !renaming.focused {
                                response.request_focus();
                                renaming.focused = true;
                            }
                            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                            if response.lost_focus() {
                                done = Some(!escape);
                            }
                            name_hint(ui, &renaming);
                            ui.horizontal(|ui| {
                                if ui.button(tr("OK")).clicked() {
                                    done = Some(true);
                                }
                                if ui.button(tr("Abbrechen")).clicked() {
                                    done = Some(false);
                                }
                            });
                        });
                    });
                self.finish_rename(renaming, done);
            }
        }
        if self.confirm_delete.is_some() {
            egui::Area::new(ui.id().with("confirm_delete"))
                .order(egui::Order::Foreground)
                .fixed_pos(rect.min + Vec2::new(12.0, 12.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| self.delete_confirmation_ui(ui));
                });
        }
    }

    fn status_line(
        &self,
        ui: &mut egui::Ui,
        project: &Project,
        hovered: &Hit,
        active: Option<&str>,
    ) {
        let machine = self.draft.as_ref().unwrap();
        let text = match hovered {
            Hit::Node(id) | Hit::Port(id) if id == ANY_STATE => {
                tr("Von hier ziehen: ein Weg, der aus jedem Zustand führt.").to_string()
            }
            Hit::Port(id) => trf(
                "Vom Punkt an „{}“ auf einen Zustand ziehen, um einen Übergang anzulegen.",
                std::slice::from_ref(id),
            ),
            Hit::Node(id) => machine
                .states
                .iter()
                .find(|s| &s.id == id)
                .map(|s| {
                    trf(
                        "„{}“: {} · Doppelklick zum Umbenennen, Rechtsklick für mehr.",
                        &[s.id.clone(), state_summary(s)],
                    )
                })
                .unwrap_or_default(),
            Hit::Edge(i) => machine
                .transitions
                .get(*i)
                .map(|t| {
                    format!(
                        "{} › {}: {}",
                        from_name(&t.from),
                        t.to,
                        transition_label(t, project)
                    )
                })
                .unwrap_or_default(),
            Hit::Background => match active {
                Some(state) => trf(
                    "Vorschau ist gerade in „{}“. Ziehen verschiebt die Ansicht, Mausrad zoomt.",
                    &[state.to_string()],
                ),
                None => tr("Ziehen verschiebt die Ansicht, Mausrad zoomt. Doppelklick: neuer Zustand. Tab wählt Zustände, Pfeiltasten verschieben.").to_string(),
            },
        };
        ui.small(text);
    }
}

fn draw_curve(painter: &egui::Painter, points: &[Pos2; 4], stroke: Stroke, dashed: bool) {
    if dashed {
        let samples: Vec<Pos2> = (0..=32).map(|i| bezier(points, i as f32 / 32.0)).collect();
        painter.extend(Shape::dashed_line(&samples, stroke, 7.0, 5.0));
    } else {
        painter.add(CubicBezierShape::from_points_stroke(
            *points,
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    }
}

fn arrow_head(painter: &egui::Painter, points: &[Pos2; 4], color: Color32, zoom: f32) {
    let tip = points[3];
    let back = bezier(points, 0.92);
    let direction = (tip - back).normalized();
    if !direction.is_finite() {
        return;
    }
    let length = (11.0 * zoom).clamp(6.0, 18.0);
    let side = Vec2::new(-direction.y, direction.x) * length * 0.5;
    let base = tip - direction * length;
    painter.add(Shape::convex_polygon(
        vec![tip, base + side, base - side],
        color,
        Stroke::NONE,
    ));
}
