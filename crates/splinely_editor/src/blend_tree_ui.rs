//! Blend-tree graph editor. Same staged pattern as the state graph: edits go to
//! a draft, "Übernehmen" validates the whole project and commits through the
//! caller's history path. The graph shows live weights at the authored variables.
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use splinely_document::blend_tree::{blend1d_weights, blend2d_weights};
use splinely_document::*;
use splinely_editor::i18n::tr;

const NODE_SIZE: Vec2 = Vec2::new(150.0, 44.0);
const COLUMN: f32 = 185.0;
const ROW: f32 = 56.0;
const MAX_DRAWN: usize = 256;

#[derive(Clone)]
pub(super) struct Draft {
    original: Option<String>,
    pub(super) tree: BlendTree,
    /// Path of child indices from the root to the selected node.
    selected: Vec<usize>,
    json: String,
    error: String,
}

pub(super) fn node_at<'a>(root: &'a BlendNode, path: &[usize]) -> Option<&'a BlendNode> {
    let mut node = root;
    for &i in path {
        node = *node.children().get(i)?;
    }
    Some(node)
}
pub(super) fn node_at_mut<'a>(
    root: &'a mut BlendNode,
    path: &[usize],
) -> Option<&'a mut BlendNode> {
    let mut node = root;
    for &i in path {
        node = match node {
            BlendNode::Clip { .. } => return None,
            BlendNode::Blend1d { children, .. } => &mut children.get_mut(i)?.node,
            BlendNode::Blend2d { children, .. } => &mut children.get_mut(i)?.node,
            BlendNode::Additive { base, additive, .. } => match i {
                0 => base,
                1 => additive,
                _ => return None,
            },
            BlendNode::Layers { layers } => &mut layers.get_mut(i)?.node,
        };
    }
    Some(node)
}

fn number(project: &Project, name: &str) -> f64 {
    project
        .variables
        .get(name)
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}
/// Child weights at the authored variables (what the graph labels show).
pub(super) fn child_weights(project: &Project, node: &BlendNode) -> Vec<f64> {
    let weight =
        |w: f64, p: &Option<String>| p.as_ref().map_or(w, |p| number(project, p).clamp(0.0, 1.0));
    match node {
        BlendNode::Clip { .. } => vec![],
        BlendNode::Blend1d {
            parameter,
            children,
        } => blend1d_weights(
            &children.iter().map(|c| c.position).collect::<Vec<_>>(),
            number(project, parameter),
        ),
        BlendNode::Blend2d {
            parameters,
            children,
        } => blend2d_weights(
            &children.iter().map(|c| c.position).collect::<Vec<_>>(),
            [
                number(project, &parameters[0]),
                number(project, &parameters[1]),
            ],
        ),
        BlendNode::Additive {
            weight: w,
            weight_parameter,
            ..
        } => vec![1.0, weight(*w, weight_parameter)],
        BlendNode::Layers { layers } => layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if i == 0 {
                    1.0
                } else {
                    weight(l.weight, &l.weight_parameter)
                }
            })
            .collect(),
    }
}

/// Layout: leaves get rows in depth-first order, parents sit at their children's middle.
pub(super) fn layout(root: &BlendNode) -> Vec<(Vec<usize>, Vec2)> {
    fn walk(
        node: &BlendNode,
        path: Vec<usize>,
        depth: usize,
        row: &mut f32,
        out: &mut Vec<(Vec<usize>, Vec2)>,
    ) -> f32 {
        if out.len() >= MAX_DRAWN {
            return *row;
        }
        let at = out.len();
        out.push((path.clone(), Vec2::ZERO));
        let children = node.children();
        let y = if children.is_empty() {
            let y = *row;
            *row += ROW;
            y
        } else {
            let ys: Vec<f32> = children
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let mut p = path.clone();
                    p.push(i);
                    walk(c, p, depth + 1, row, out)
                })
                .collect();
            (ys[0] + ys[ys.len() - 1]) / 2.0
        };
        out[at].1 = Vec2::new(depth as f32 * COLUMN + 8.0, y + 8.0);
        y
    }
    let mut out = vec![];
    walk(root, vec![], 0, &mut 0.0, &mut out);
    out
}

fn summary(node: &BlendNode) -> String {
    match node {
        BlendNode::Clip {
            clip_id,
            sync_group,
            ..
        } => match sync_group {
            Some(g) => format!("▶ {clip_id} ⟳{g}"),
            None => format!("▶ {clip_id}"),
        },
        BlendNode::Blend1d { parameter, .. } => format!("1D · {parameter}"),
        BlendNode::Blend2d { parameters, .. } => {
            format!("2D · {} × {}", parameters[0], parameters[1])
        }
        BlendNode::Additive { .. } => tr("Additiv").to_string(),
        BlendNode::Layers { layers } => format!("{} · {}", tr("Ebenen"), layers.len()),
    }
}

fn first_free_clip(project: &Project) -> Option<String> {
    project
        .clips
        .iter()
        .find(|c| {
            !c.autoplay
                && !project
                    .blend_spaces
                    .iter()
                    .any(|s| s.samples.iter().any(|x| x.clip_id == c.id))
        })
        .map(|c| c.id.clone())
}

fn apply(project: &mut Project, draft: &Draft) -> Result<(), DocumentError> {
    let mut candidate = project.clone();
    match &draft.original {
        Some(original) => {
            let slot = candidate
                .blend_trees
                .iter_mut()
                .find(|t| &t.id == original)
                .ok_or_else(|| DocumentError("unknown blend tree".into()))?;
            *slot = draft.tree.clone();
        }
        None => candidate.blend_trees.push(draft.tree.clone()),
    }
    candidate.validate()?;
    *project = candidate;
    Ok(())
}

pub(super) fn trees(ui: &mut egui::Ui, project: &mut Project) {
    ui.collapsing(tr("Mischbäume"), |ui| {
        ui.small(tr("Verschachtelte 1D/2D-Mischungen, additive Zweige, maskierte Ebenen und Sync-Gruppen. Baum-Clips laufen nicht selbst (kein Autoplay)."));
        let id = ui.make_persistent_id("blend_tree_draft");
        let mut draft = ui.ctx().data_mut(|d| d.get_temp::<Draft>(id));
        let mut remove = None;
        for tree in &project.blend_trees {
            ui.horizontal_wrapped(|ui| {
                ui.label(&tree.id);
                if tree.autoplay {
                    ui.small(tr("Autoplay"));
                }
                if ui.small_button(tr("Bearbeiten")).clicked() {
                    draft = Some(Draft {
                        original: Some(tree.id.clone()),
                        json: serde_json::to_string_pretty(&tree.root).unwrap_or_default(),
                        tree: tree.clone(),
                        selected: vec![],
                        error: String::new(),
                    });
                }
                if ui.small_button(tr("Löschen")).clicked() {
                    remove = Some(tree.id.clone());
                }
            });
        }
        if let Some(id) = remove {
            project.blend_trees.retain(|t| t.id != id);
        }
        if draft.is_none() && ui.button(tr("Mischbaum hinzufügen")).clicked() {
            match first_free_clip(project) {
                None => draft = None,
                Some(clip) => {
                    let mut n = project.blend_trees.len() + 1;
                    let taken = |id: &str| {
                        project.nodes.iter().any(|x| x.id == id)
                            || project.clips.iter().any(|x| x.id == id)
                            || project.blend_trees.iter().any(|x| x.id == id)
                    };
                    while taken(&format!("tree-{n}")) {
                        n += 1;
                    }
                    let root = BlendNode::Clip {
                        clip_id: clip,
                        speed: 1.0,
                        sync_group: None,
                    };
                    draft = Some(Draft {
                        original: None,
                        json: serde_json::to_string_pretty(&root).unwrap_or_default(),
                        tree: BlendTree {
                            id: format!("tree-{n}"),
                            autoplay: true,
                            weight: 1.0,
                            root,
                        },
                        selected: vec![],
                        error: String::new(),
                    });
                }
            }
            if draft.is_none() {
                ui.small(tr("Zuerst einen Clip ohne Autoplay erstellen."));
            }
        }
        let mut keep = true;
        if let Some(d) = &mut draft {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr("ID"));
                ui.text_edit_singleline(&mut d.tree.id);
                ui.checkbox(&mut d.tree.autoplay, tr("Autoplay"));
            });
            ui.add(egui::Slider::new(&mut d.tree.weight, 0.0..=1.0).text(tr("Gewicht")));
            draw_graph(ui, project, &d.tree.root, &mut d.selected);
            node_inspector(ui, project, d);
            ui.collapsing(tr("Wurzel als JSON"), |ui| {
                ui.add(egui::TextEdit::multiline(&mut d.json).code_editor().desired_rows(6));
                if ui.button(tr("JSON übernehmen")).clicked() {
                    match serde_json::from_str::<BlendNode>(&d.json) {
                        Ok(root) => {
                            d.tree.root = root;
                            d.selected.clear();
                            d.error.clear();
                        }
                        Err(e) => d.error = e.to_string(),
                    }
                }
            });
            if !d.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &d.error);
            }
            ui.horizontal(|ui| {
                if ui.button(tr("Übernehmen")).clicked() {
                    match apply(project, d) {
                        Ok(()) => keep = false,
                        Err(e) => d.error = e.to_string(),
                    }
                }
                if ui.button(tr("Abbrechen")).clicked() {
                    keep = false;
                }
            });
        }
        ui.ctx().data_mut(|data| match draft.filter(|_| keep) {
            Some(d) => data.insert_temp(id, d),
            None => data.remove::<Draft>(id),
        });
    });
}

fn draw_graph(ui: &mut egui::Ui, project: &Project, root: &BlendNode, selected: &mut Vec<usize>) {
    let boxes = layout(root);
    if boxes.len() >= MAX_DRAWN {
        ui.small(tr(
            "Graphvorschau zeigt höchstens 256 Knoten; der Rest bleibt als JSON bearbeitbar.",
        ));
    }
    egui::ScrollArea::both()
        .id_salt("blend_tree_canvas")
        .max_height(260.0)
        .show(ui, |ui| {
            let size = boxes.iter().fold(Vec2::new(400.0, 80.0), |s, (_, p)| {
                s.max(*p + NODE_SIZE + Vec2::splat(16.0))
            });
            let (canvas, _) = ui.allocate_exact_size(size, Sense::hover());
            let painter = ui.painter_at(canvas);
            let rect_of = |p: Vec2| Rect::from_min_size(canvas.min + p, NODE_SIZE);
            let position = |path: &[usize]| boxes.iter().find(|(p, _)| p == path).map(|(_, v)| *v);
            for (path, at) in &boxes {
                let Some(node) = node_at(root, path) else {
                    continue;
                };
                let weights = child_weights(project, node);
                for (i, _) in node.children().iter().enumerate() {
                    let mut child = path.clone();
                    child.push(i);
                    let Some(to) = position(&child) else { continue };
                    let (a, b) = (rect_of(*at).right_center(), rect_of(to).left_center());
                    let w = weights.get(i).copied().unwrap_or(0.0);
                    let color = if w > 0.0 {
                        Color32::LIGHT_BLUE
                    } else {
                        Color32::DARK_GRAY
                    };
                    let stroke = Stroke::new(1.0 + 2.0 * w as f32, color);
                    let mid = Pos2::new((a.x + b.x) / 2.0, b.y);
                    painter.line_segment([a, Pos2::new(mid.x, a.y)], stroke);
                    painter.line_segment([Pos2::new(mid.x, a.y), mid], stroke);
                    painter.arrow(mid, b - mid, stroke);
                    painter.text(
                        mid + Vec2::new(2.0, -2.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("{w:.2}"),
                        egui::FontId::proportional(10.0),
                        color,
                    );
                }
            }
            for (path, at) in &boxes {
                let Some(node) = node_at(root, path) else {
                    continue;
                };
                let rect = rect_of(*at);
                let is_selected = selected == path;
                let fill = if is_selected {
                    ui.visuals().selection.bg_fill
                } else {
                    ui.visuals().faint_bg_color
                };
                painter.rect_filled(rect, 6.0, fill);
                painter.rect_stroke(
                    rect,
                    6.0,
                    Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.fg_stroke.color),
                    egui::StrokeKind::Inside,
                );
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    summary(node),
                    egui::FontId::proportional(12.0),
                    ui.visuals().text_color(),
                );
                let response = ui
                    .interact(
                        rect,
                        ui.id().with(("tree_node", path.clone())),
                        Sense::click(),
                    )
                    .on_hover_text(node.kind_name());
                if response.clicked() {
                    *selected = path.clone();
                }
            }
        });
}

fn node_inspector(ui: &mut egui::Ui, project: &Project, d: &mut Draft) {
    let path = d.selected.clone();
    let numeric: Vec<String> = project
        .variables
        .iter()
        .filter(|(_, v)| v.is_number())
        .map(|(k, _)| k.clone())
        .collect();
    let clips: Vec<String> = project
        .clips
        .iter()
        .filter(|c| !c.autoplay)
        .map(|c| c.id.clone())
        .collect();
    let mut replace: Option<BlendNode> = None;
    let mut delete = false;
    let Some(node) = node_at_mut(&mut d.tree.root, &path) else {
        d.selected.clear();
        return;
    };
    ui.label(format!("{}: {}", tr("Gewählter Knoten"), node.kind_name()));
    let pick = |ui: &mut egui::Ui, salt: &str, value: &mut String, options: &[String]| {
        egui::ComboBox::from_id_salt(salt)
            .selected_text(value.clone())
            .show_ui(ui, |ui| {
                for o in options {
                    ui.selectable_value(value, o.clone(), o);
                }
            });
    };
    match node {
        BlendNode::Clip {
            clip_id,
            speed,
            sync_group,
        } => {
            ui.horizontal(|ui| {
                ui.label(tr("Clip"));
                pick(ui, "tree_clip", clip_id, &clips);
            });
            ui.add(egui::Slider::new(speed, 0.01..=10.0).text(tr("Tempo")));
            let mut group = sync_group.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(tr("Sync-Gruppe"));
                ui.text_edit_singleline(&mut group);
            });
            *sync_group = (!group.trim().is_empty()).then(|| group.trim().to_string());
        }
        BlendNode::Blend1d {
            parameter,
            children,
        } => {
            ui.horizontal(|ui| {
                ui.label(tr("Parameter"));
                pick(ui, "tree_param", parameter, &numeric);
            });
            for (i, c) in children.iter_mut().enumerate() {
                ui.add(
                    egui::DragValue::new(&mut c.position)
                        .speed(0.05)
                        .prefix(format!("#{} ", i + 1)),
                );
            }
        }
        BlendNode::Blend2d {
            parameters,
            children,
        } => {
            ui.horizontal(|ui| {
                ui.label(tr("X-Variable"));
                pick(ui, "tree_px", &mut parameters[0], &numeric);
                ui.label(tr("Y-Variable"));
                pick(ui, "tree_py", &mut parameters[1], &numeric);
            });
            for (i, c) in children.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(format!("#{}", i + 1));
                    ui.add(egui::DragValue::new(&mut c.position[0]).speed(0.05));
                    ui.add(egui::DragValue::new(&mut c.position[1]).speed(0.05));
                });
            }
        }
        BlendNode::Additive {
            weight,
            weight_parameter,
            ..
        } => {
            ui.add(egui::Slider::new(weight, 0.0..=1.0).text(tr("Gewicht")));
            let mut p = weight_parameter.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(tr("Gewichtsvariable"));
                ui.text_edit_singleline(&mut p);
            });
            *weight_parameter = (!p.trim().is_empty()).then(|| p.trim().to_string());
        }
        BlendNode::Layers { layers } => {
            for (i, layer) in layers.iter_mut().enumerate().skip(1) {
                ui.push_id(("layer", i), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} {}", tr("Ebene"), i + 1));
                        ui.add(egui::Slider::new(&mut layer.weight, 0.0..=1.0));
                        ui.selectable_value(&mut layer.mode, LayerMode::Override, tr("Ersetzen"));
                        ui.selectable_value(&mut layer.mode, LayerMode::Additive, tr("Additiv"));
                    });
                    let mut mask = layer
                        .mask
                        .as_ref()
                        .map(|m| m.targets.join(", "))
                        .unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label(tr("Maske (IDs)"));
                        ui.text_edit_singleline(&mut mask);
                    });
                    let targets: Vec<String> = mask
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    layer.mask = (!targets.is_empty()).then(|| BlendMask {
                        targets,
                        descendants: layer.mask.as_ref().is_none_or(|m| m.descendants),
                    });
                });
            }
        }
    }
    let leaf = || BlendNode::Clip {
        clip_id: clips.first().cloned().unwrap_or_default(),
        speed: 1.0,
        sync_group: None,
    };
    let parameter = numeric.first().cloned().unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        match node {
            BlendNode::Blend1d { children, .. } if ui.button(tr("Kind hinzufügen")).clicked() => {
                let next = children.iter().map(|c| c.position).fold(-1.0, f64::max) + 1.0;
                children.push(Blend1dChild {
                    position: next,
                    node: leaf(),
                });
            }
            BlendNode::Blend2d { children, .. } if ui.button(tr("Kind hinzufügen")).clicked() => {
                let next = children.iter().map(|c| c.position[0]).fold(-1.0, f64::max) + 1.0;
                children.push(Blend2dChild {
                    position: [next, 0.0],
                    node: leaf(),
                });
            }
            BlendNode::Layers { layers } if ui.button(tr("Ebene hinzufügen")).clicked() => {
                layers.push(BlendLayer {
                    node: leaf(),
                    weight: 1.0,
                    weight_parameter: None,
                    mode: LayerMode::Override,
                    mask: None,
                });
            }
            _ => {}
        }
        let current = node.clone();
        if ui.button(tr("In 1D-Mischung einpacken")).clicked() {
            replace = Some(BlendNode::Blend1d {
                parameter: parameter.clone(),
                children: vec![Blend1dChild {
                    position: 0.0,
                    node: current.clone(),
                }],
            });
        }
        if ui.button(tr("In Ebenen einpacken")).clicked() {
            replace = Some(BlendNode::Layers {
                layers: vec![BlendLayer {
                    node: current.clone(),
                    weight: 1.0,
                    weight_parameter: None,
                    mode: LayerMode::Override,
                    mask: None,
                }],
            });
        }
        if ui.button(tr("Additiv darüberlegen")).clicked() {
            replace = Some(BlendNode::Additive {
                base: Box::new(current),
                additive: Box::new(leaf()),
                weight: 1.0,
                weight_parameter: None,
            });
        }
        if !path.is_empty() && ui.button(tr("Knoten entfernen")).clicked() {
            delete = true;
        }
    });
    if let Some(new) = replace {
        *node = new;
    }
    if delete {
        let (last, parent_path) = path.split_last().unwrap();
        if let Some(parent) = node_at_mut(&mut d.tree.root, parent_path) {
            let ok = match parent {
                BlendNode::Blend1d { children, .. } if children.len() > 1 => {
                    children.remove(*last);
                    true
                }
                BlendNode::Blend2d { children, .. } if children.len() > 1 => {
                    children.remove(*last);
                    true
                }
                BlendNode::Layers { layers } if layers.len() > 1 => {
                    layers.remove(*last);
                    true
                }
                _ => false,
            };
            if ok {
                d.selected = parent_path.to_vec();
            } else {
                d.error = tr("Dieser Knoten braucht mindestens ein Kind.").to_string();
            }
        }
    }
    if let Ok(json) = serde_json::to_string_pretty(&d.tree.root) {
        if replace_json_allowed(&d.json, &json) {
            d.json = json;
        }
    }
}

/// Keep the JSON box in step with graph edits unless the user typed invalid JSON there.
fn replace_json_allowed(current: &str, _next: &str) -> bool {
    serde_json::from_str::<BlendNode>(current).is_ok() || current.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Project {
        Project::from_json(include_str!(
            "../../../runtime/tests/fixtures/blend-trees.json"
        ))
        .unwrap()
    }

    #[test]
    fn layout_paths_and_weights_follow_the_tree() {
        let p = fixture();
        let root = &p.blend_trees[0].root;
        let boxes = layout(root);
        assert_eq!(boxes.len(), 7);
        assert_eq!(boxes[0].0, Vec::<usize>::new());
        assert!(node_at(root, &[0, 0, 1])
            .is_some_and(|n| matches!(n, BlendNode::Clip { clip_id, .. } if clip_id == "run")));
        let blend = node_at(root, &[0, 0]).unwrap();
        assert_eq!(child_weights(&p, blend), vec![0.5, 0.5]);
        assert_eq!(child_weights(&p, root), vec![1.0, 0.5]);
        // Leaves are in separate rows; parents sit between their children.
        let y = |path: &[usize]| boxes.iter().find(|(p, _)| p == path).unwrap().1.y;
        assert!(y(&[0, 0, 0]) < y(&[0, 0, 1]));
        assert_eq!(y(&[0, 0]), (y(&[0, 0, 0]) + y(&[0, 0, 1])) / 2.0);
    }

    #[test]
    fn staged_drafts_commit_only_when_valid() {
        let mut p = fixture();
        let mut draft = Draft {
            original: Some("loco".into()),
            tree: p.blend_trees[0].clone(),
            selected: vec![],
            json: String::new(),
            error: String::new(),
        };
        if let Some(BlendNode::Clip { clip_id, .. }) = node_at_mut(&mut draft.tree.root, &[1]) {
            *clip_id = "ghost".into();
        }
        assert!(apply(&mut p, &draft).is_err());
        assert_eq!(p, fixture(), "invalid drafts leave the project unchanged");
        if let Some(BlendNode::Clip { clip_id, .. }) = node_at_mut(&mut draft.tree.root, &[1]) {
            *clip_id = "lean".into();
        }
        apply(&mut p, &draft).unwrap();
        assert!(
            matches!(node_at(&p.blend_trees[0].root, &[1]), Some(BlendNode::Clip { clip_id, .. }) if clip_id == "lean")
        );
    }

    #[test]
    fn the_section_renders_headless() {
        let ctx = egui::Context::default();
        let mut p = fixture();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| trees(ui, &mut p));
        });
        assert_eq!(p, fixture());
    }
}
