//! Bones tab: runtime IK chains, mesh skins (automatic weights and a weight
//! brush) and canvas joint drags. Every gesture is one undo step.
use super::*;

/// A running Bones-tab canvas gesture; `start` is the document before it.
pub(super) enum RigGesture {
    /// Dragging a joint: a root bone moves, a child bone turns its parent.
    Joint {
        bone: String,
        start: Project,
        grab: Vec2,
    },
    /// Painting weights of `bone` on skinned `node`.
    Paint {
        node: String,
        bone: String,
        start: Project,
    },
}

/// Tree of `bone`: its root and every descendant, in bone order.
fn bone_tree(project: &Project, bone: &str) -> Vec<String> {
    let parent = |id: &str| {
        project
            .bones
            .iter()
            .find(|b| b.id == id)
            .and_then(|b| b.parent_id.clone())
    };
    let root_of = |id: &str| {
        let mut current = id.to_owned();
        for _ in 0..130 {
            match parent(&current) {
                Some(p) => current = p,
                None => break,
            }
        }
        current
    };
    let root = root_of(bone);
    project
        .bones
        .iter()
        .filter(|b| root_of(&b.id) == root)
        .map(|b| b.id.clone())
        .collect()
}

impl Editor {
    fn selected_skinned(&self) -> Option<&Node> {
        self.project
            .nodes
            .iter()
            .find(|n| Some(&n.id) == self.selected.as_ref() && n.skin.is_some())
    }

    /// Runtime IK chains of the selected bone (Bones tab).
    pub(super) fn ik_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing(tr("IK-Ketten (in jedem Bild gelöst)"), |ui| {
            ui.label(tr("Die Spitze des gewählten Knochens folgt einem Zielknochen. „Anheften“ legt das Ziel an die jetzige Spitze; Ziel auf der Zeichenfläche ziehen oder animieren."));
            ui.horizontal(|ui| {
                ui.label(tr("Kettenlänge"));
                ui.add(egui::DragValue::new(&mut self.ik_chain).range(1..=IK_MAX_CHAIN));
                if ui
                    .add_enabled(self.selected_bone.is_some(), egui::Button::new(tr("📌 Spitze anheften")))
                    .clicked()
                {
                    self.pin_selected_bone();
                }
            });
            let bones: Vec<String> = self.project.bones.iter().map(|b| b.id.clone()).collect();
            let mut next = self.project.clone();
            let mut remove = None;
            for (index, ik) in next.ik_constraints.iter_mut().enumerate() {
                ui.separator();
                ui.label(format!("{} · {} · {}", ik.id, ik.bone, ik.target));
                ui.horizontal(|ui| {
                    ui.label(tr("Kettenlänge"));
                    ui.add(egui::DragValue::new(&mut ik.chain).range(1..=IK_MAX_CHAIN));
                    ui.checkbox(&mut ik.bend_positive, tr("Positiv beugen"));
                });
                ui.add(egui::Slider::new(&mut ik.mix, 0.0..=1.0).text(tr("Mischung FK/IK")));
                egui::ComboBox::from_id_salt(("ik_pole", index))
                    .selected_text(ik.pole.as_deref().unwrap_or(tr("kein Pol")))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut ik.pole, None, tr("kein Pol"));
                        for id in bones.iter().filter(|b| **b != ik.target) {
                            ui.selectable_value(&mut ik.pole, Some(id.clone()), id);
                        }
                    });
                if let Some(bone) = &self.selected_bone {
                    let limited = ik.limits.iter().position(|l| &l.bone == bone);
                    let mut on = limited.is_some();
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, trf("Gelenkgrenze für {}", std::slice::from_ref(bone))).changed() {
                            if on {
                                ik.limits.push(JointLimit {
                                    bone: bone.clone(),
                                    min: -90.,
                                    max: 90.,
                                });
                            } else if let Some(i) = limited {
                                ik.limits.remove(i);
                            }
                        }
                        if let Some(limit) = ik.limits.iter_mut().find(|l| &l.bone == bone) {
                            ui.add(egui::DragValue::new(&mut limit.min).speed(1.).suffix("°"));
                            ui.add(egui::DragValue::new(&mut limit.max).speed(1.).suffix("°"));
                        }
                    });
                }
                if ui.button(tr("Kette entfernen")).clicked() {
                    remove = Some(index);
                }
            }
            if let Some(index) = remove {
                next.ik_constraints.remove(index);
            }
            if next != self.project {
                self.commit(next);
            }
        });
    }

    /// Pin the selected bone's tip with a new runtime IK chain.
    pub(super) fn pin_selected_bone(&mut self) {
        let Some(bone) = self.selected_bone.clone() else {
            return;
        };
        let mut next = self.project.clone();
        let id = next.unused_id(&format!("{bone}-ik"));
        let target = next.unused_id(&format!("{bone}-ziel"));
        match next.pin_ik(&bone, self.ik_chain, &id, &target, None) {
            Ok(()) => {
                self.commit(next);
                self.selected_bone = Some(target);
                self.status =
                    tr("Spitze angeheftet · Zielknochen ziehen oder animieren, die Kette folgt.")
                        .into();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Mesh skin of the selected shape (Bones tab).
    pub(super) fn skin_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing(tr("Haut (gewichtete Verformung)"), |ui| {
            ui.label(tr("Verformt einen Pfad mit mehreren Knochen; jeder Punkt hat Gewichte. Rechtecke und Kreise werden zu Pfaden."));
            ui.horizontal(|ui| {
                ui.label(tr("Abfall"));
                ui.add(egui::DragValue::new(&mut self.skin_falloff).range(0.0..=16.0).speed(0.1));
            });
            let ready = self.selected.is_some() && self.selected_bone.is_some();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(ready, egui::Button::new(tr("Form an Knochenbaum binden")))
                    .on_hover_text(tr("Alle Knochen des Baums des gewählten Knochens, Gewichte nach Abstand."))
                    .clicked()
                {
                    self.skin_selected();
                }
                if ui
                    .add_enabled(self.selected_skinned().is_some(), egui::Button::new(tr("Haut lösen")))
                    .clicked()
                {
                    let mut next = self.project.clone();
                    if let Some(id) = self.selected.clone() {
                        match next.unskin_node(&id) {
                            Ok(()) => self.commit(next),
                            Err(error) => self.status = error.to_string(),
                        }
                    }
                }
            });
            ui.checkbox(&mut self.weight_brush, tr("Gewichte malen (Alt: abziehen)"));
            if self.weight_brush {
                ui.horizontal(|ui| {
                    ui.label(tr("Pinsel"));
                    ui.add(egui::DragValue::new(&mut self.brush_radius).range(1.0..=500.0).speed(0.5));
                    ui.label(tr("Stärke"));
                    ui.add(egui::DragValue::new(&mut self.brush_amount).range(0.01..=1.0).speed(0.01));
                });
            }
            if let Some(node) = self.selected_skinned() {
                let skin = node.skin.as_ref().unwrap();
                for b in &skin.bones {
                    let strong = b.weights.iter().filter(|w| **w >= 0.5).count();
                    ui.label(trf("{}: {} von {} Punkten überwiegend", &[b.bone.clone(), strong.to_string(), b.weights.len().to_string()]));
                }
            }
        });
    }

    /// Skin the selected shape to the whole tree of the selected bone.
    pub(super) fn skin_selected(&mut self) {
        let (Some(node), Some(bone)) = (self.selected.clone(), self.selected_bone.clone()) else {
            return;
        };
        let bones = bone_tree(&self.project, &bone);
        let mut next = self.project.clone();
        match next.skin_node(&node, &bones, self.skin_falloff) {
            Ok(()) => {
                self.commit(next);
                self.status = trf(
                    "Haut mit {} Knochen gebunden · Gewichte malen, um nachzubessern.",
                    &[bones.len().to_string()],
                );
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Bones-tab canvas gestures (weight brush, joint drags). Returns true
    /// while it owns the pointer.
    pub(super) fn rig_canvas(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        origin: Pos2,
    ) -> bool {
        let to_scene = |p: Pos2| (p - origin) / self.zoom;
        if self.rig_gesture.is_some() {
            if let Some(p) = response.interact_pointer_pos() {
                if response.dragged() {
                    let erase = ui.input(|i| i.modifiers.alt);
                    self.rig_gesture_update(to_scene(p), erase);
                }
            }
            if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                self.finish_rig_gesture();
            }
            return true;
        }
        if !response.drag_started() {
            return false;
        }
        let Some(press) = ui.input(|i| i.pointer.press_origin()).map(to_scene) else {
            return false;
        };
        let erase = ui.input(|i| i.modifiers.alt);
        self.begin_rig_gesture(press, erase)
    }

    /// Start a brush stroke or a joint drag at scene point `press`.
    pub(super) fn begin_rig_gesture(&mut self, press: Vec2, erase: bool) -> bool {
        if self.weight_brush {
            if let (Some(node), Some(bone)) = (
                self.selected_skinned().map(|n| n.id.clone()),
                self.selected_bone.clone(),
            ) {
                self.rig_gesture = Some(RigGesture::Paint {
                    node,
                    bone,
                    start: self.project.clone(),
                });
                self.rig_gesture_update(press, erase);
                return true;
            }
        }
        let Ok(poses) = self
            .project
            .evaluate_bones(self.time, &self.preview_context())
        else {
            return false;
        };
        let Some(pose) = poses
            .iter()
            .rev()
            .find(|b| (Vec2::new(b.x as f32, b.y as f32) - press).length() * self.zoom <= 10.)
        else {
            return false;
        };
        self.selected_bone = Some(pose.id.clone());
        self.rig_gesture = Some(RigGesture::Joint {
            bone: pose.id.clone(),
            start: self.project.clone(),
            grab: Vec2::new(pose.x as f32, pose.y as f32) - press,
        });
        true
    }

    pub(super) fn rig_gesture_update(&mut self, pointer: Vec2, erase: bool) {
        let context = self.preview_context();
        let time = self.time;
        let (radius, amount) = (self.brush_radius, self.brush_amount);
        let Some(gesture) = &self.rig_gesture else {
            return;
        };
        let result = match gesture {
            RigGesture::Paint { node, bone, .. } => {
                let mut next = self.project.clone();
                let amount = if erase { -amount } else { amount };
                next.paint_skin_weights(
                    node,
                    bone,
                    [pointer.x as f64, pointer.y as f64],
                    radius,
                    amount,
                )
                .map(|_| next)
            }
            RigGesture::Joint { bone, start, grab } => {
                let target = pointer + *grab;
                (|| -> Result<Project, DocumentError> {
                    let mut next = start.clone();
                    let poses = start.evaluate_bones(time, &context)?;
                    let index = next.bones.iter().position(|b| &b.id == bone).unwrap();
                    match next.bones[index].parent_id.clone() {
                        None => {
                            // A root (e.g. an IK target) moves; the chain follows.
                            let pose = poses.iter().find(|p| &p.id == bone).unwrap();
                            next.bones[index].x += target.x as f64 - pose.x;
                            next.bones[index].y += target.y as f64 - pose.y;
                        }
                        Some(parent) => {
                            // A child joint turns its parent toward the pointer.
                            let p = poses.iter().find(|p| p.id == parent).unwrap();
                            let joint = poses.iter().find(|p| &p.id == bone).unwrap();
                            let angle = |x: f64, y: f64| (y - p.y).atan2(x - p.x).to_degrees();
                            let delta =
                                angle(target.x as f64, target.y as f64) - angle(joint.x, joint.y);
                            let parent_bone =
                                next.bones.iter_mut().find(|b| b.id == parent).unwrap();
                            parent_bone.rotation += (delta + 180.).rem_euclid(360.) - 180.;
                        }
                    }
                    next.validate()?;
                    Ok(next)
                })()
            }
        };
        match result {
            Ok(next) => self.project = next,
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn finish_rig_gesture(&mut self) {
        let Some(gesture) = self.rig_gesture.take() else {
            return;
        };
        let (RigGesture::Joint { start, .. } | RigGesture::Paint { start, .. }) = gesture;
        let after = std::mem::replace(&mut self.project, start);
        self.commit(after);
    }

    /// Weight overlay of the selected skinned shape: rest points tinted by
    /// the selected bone's weight, plus the brush circle.
    pub(super) fn paint_skin_overlay(
        &self,
        painter: &egui::Painter,
        origin: Pos2,
        hover: Option<Pos2>,
    ) {
        let Some(node) = self.selected_skinned() else {
            return;
        };
        let Ok(points) = self.project.skin_rest_points(&node.id) else {
            return;
        };
        let skin = node.skin.as_ref().unwrap();
        let weights = skin
            .bones
            .iter()
            .find(|b| Some(&b.bone) == self.selected_bone.as_ref())
            .map(|b| b.weights.as_slice());
        for (i, p) in points.iter().enumerate() {
            let w = weights.and_then(|w| w.get(i)).copied().unwrap_or(0.) as f32;
            let color = Color32::from_rgb(
                (40. + 215. * w) as u8,
                (90. * (1. - w)) as u8,
                (200. * (1. - w)) as u8,
            );
            let at = origin + Vec2::new(p[0] as f32, p[1] as f32) * self.zoom;
            painter.circle_filled(at, 3.5, color);
        }
        if self.weight_brush {
            if let Some(h) = hover {
                painter.circle_stroke(
                    h,
                    self.brush_radius as f32 * self.zoom,
                    egui::Stroke::new(1_f32, Color32::from_rgb(255, 125, 0)),
                );
            }
        }
    }
}
