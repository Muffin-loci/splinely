//! Structured controls for the state graph: what a state changes, triggers,
//! conditions and actions. Pickers show names, the document keeps ids.
use eframe::egui;
use splinely_document::{
    Action, AnimValue, Color, Event, Guard, Project, Property, PropertyOverride,
};
use splinely_editor::i18n::{tr, trf};

/// A combo box over `(id, label)` pairs; unknown ids stay as they are.
fn labeled_picker(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut String,
    choices: &[(String, String)],
) -> bool {
    let old = value.clone();
    let shown = choices
        .iter()
        .find(|(id, _)| id == value)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| value.clone());
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (choice, label) in choices {
                ui.selectable_value(value, choice.clone(), label)
                    .on_hover_text(choice);
            }
        });
    old != *value
}

fn picker(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut String,
    choices: impl Iterator<Item = String>,
) -> bool {
    let choices: Vec<(String, String)> = choices.map(|c| (c.clone(), c)).collect();
    labeled_picker(ui, id, value, &choices)
}

/// Node ids with display names; equal names get the id appended.
pub(super) fn node_choices(project: &Project) -> Vec<(String, String)> {
    let mut names: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for n in &project.nodes {
        *names.entry(n.name.as_str()).or_default() += 1;
    }
    project
        .nodes
        .iter()
        .map(|n| {
            let label = if n.name.is_empty() {
                n.id.clone()
            } else if names[n.name.as_str()] > 1 {
                format!("{} ({})", n.name, n.id)
            } else {
                n.name.clone()
            };
            (n.id.clone(), label)
        })
        .collect()
}

fn target_choices(project: &Project) -> Vec<(String, String)> {
    let mut choices = node_choices(project);
    choices.extend(
        project
            .bones
            .iter()
            .map(|b| (b.id.clone(), trf("Knochen {}", std::slice::from_ref(&b.id)))),
    );
    choices
}

fn clip_choices(project: &Project, weighted_only: bool) -> Vec<(String, String)> {
    project
        .clips
        .iter()
        .filter(|c| c.parameter.is_none())
        .filter(|c| !weighted_only || c.blend_mode != splinely_document::BlendMode::Override)
        .map(|c| {
            (
                c.id.clone(),
                if c.name.is_empty() {
                    c.id.clone()
                } else {
                    c.name.clone()
                },
            )
        })
        .collect()
}

fn variable_ui(
    ui: &mut egui::Ui,
    name: &mut String,
    value: &mut serde_json::Value,
    project: &Project,
) {
    if picker(ui, "variable", name, project.variables.keys().cloned()) {
        *value = project.variables[name].clone();
    }
    ui.label(tr("auf"));
    ui.push_id(name.as_str(), |ui| scalar_ui(ui, value));
}

fn scalar_ui(ui: &mut egui::Ui, value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Bool(v) => {
            egui::ComboBox::from_id_salt("bool")
                .selected_text(if *v { tr("ja") } else { tr("nein") })
                .show_ui(ui, |ui| {
                    ui.selectable_value(v, true, tr("ja"));
                    ui.selectable_value(v, false, tr("nein"));
                });
        }
        serde_json::Value::Number(n) => {
            number_ui(ui, n);
        }
        serde_json::Value::String(v) => {
            ui.text_edit_singleline(v);
        }
        serde_json::Value::Null => {
            ui.label(tr("leer"));
        }
        _ => {
            ui.label(tr(
                "Komplexer Wert bleibt erhalten; im Maschinen-JSON bearbeiten.",
            ));
        }
    }
}

// Retain incomplete input between frames, without normalizing untouched JSON numbers.
// In particular, 1, 1.0 and integers above f64's exact range must stay distinct.
pub(super) fn number_ui(ui: &mut egui::Ui, number: &mut serde_json::Number) -> egui::Response {
    let id = ui.id().with("numeric_value");
    let (previous, mut text) = ui.data_mut(|data| {
        data.get_temp::<(serde_json::Number, String)>(id)
            .unwrap_or_else(|| (number.clone(), number.to_string()))
    });
    if previous != *number {
        text = number.to_string();
    }
    let response = ui
        .add(egui::TextEdit::singleline(&mut text).desired_width(72.0))
        .on_hover_text(tr("Zahl, z. B. 3 oder 0.5"));
    if response.changed() {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Number>(&text) {
            *number = parsed;
        }
    }
    if serde_json::from_str::<serde_json::Number>(&text).is_err() {
        ui.colored_label(egui::Color32::LIGHT_RED, tr("Bitte eine Zahl eingeben."));
    }
    if !response.has_focus() {
        text = number.to_string();
    }
    ui.data_mut(|data| data.insert_temp(id, (number.clone(), text)));
    response
}

/// The single comparison a simple guard uses.
#[derive(Clone, Copy, PartialEq)]
enum Op {
    Equals,
    Gt,
    Gte,
    Lt,
    Lte,
}

impl Op {
    const ALL: [Op; 5] = [Op::Equals, Op::Gt, Op::Gte, Op::Lt, Op::Lte];
    fn symbol(self) -> &'static str {
        match self {
            Op::Equals => "=",
            Op::Gt => ">",
            Op::Gte => "≥",
            Op::Lt => "<",
            Op::Lte => "≤",
        }
    }
}

/// The operator and value of a guard with exactly one condition.
fn guard_op(guard: &Guard) -> Option<(Op, f64)> {
    let present = usize::from(guard.equals.is_some())
        + [guard.gt, guard.gte, guard.lt, guard.lte]
            .iter()
            .filter(|b| b.is_some())
            .count();
    if present != 1 {
        return None;
    }
    Some(match (guard.gt, guard.gte, guard.lt, guard.lte) {
        (Some(b), ..) => (Op::Gt, b),
        (_, Some(b), ..) => (Op::Gte, b),
        (_, _, Some(b), _) => (Op::Lt, b),
        (.., Some(b)) => (Op::Lte, b),
        _ => (
            Op::Equals,
            guard
                .equals
                .as_ref()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
        ),
    })
}

fn set_op(guard: &mut Guard, op: Op, value: f64) {
    guard.gt = None;
    guard.gte = None;
    guard.lt = None;
    guard.lte = None;
    guard.equals = None;
    match op {
        Op::Equals => {
            let number = if value.fract() == 0.0 && value.abs() < 1e15 {
                serde_json::Number::from(value as i64)
            } else {
                serde_json::Number::from_f64(value).unwrap_or_else(|| 0.into())
            };
            guard.equals = Some(serde_json::Value::Number(number));
        }
        Op::Gt => guard.gt = Some(value),
        Op::Gte => guard.gte = Some(value),
        Op::Lt => guard.lt = Some(value),
        Op::Lte => guard.lte = Some(value),
    }
}

pub(super) fn guard_ui(ui: &mut egui::Ui, guard: &mut Option<Guard>, project: &Project) {
    let mut enabled = guard.is_some();
    if ui
        .add_enabled(
            !project.variables.is_empty() || enabled,
            egui::Checkbox::new(&mut enabled, tr("Nur wenn …")),
        )
        .on_hover_text(tr(
            "Der Übergang passiert nur, wenn diese Bedingung gerade stimmt.",
        ))
        .on_disabled_hover_text(tr("Zuerst bei „Variablen“ eine Variable anlegen."))
        .changed()
    {
        *guard = if enabled {
            project
                .variables
                .iter()
                .next()
                .map(|(name, value)| Guard::equals(name.clone(), value.clone()))
        } else {
            None
        };
    }
    let Some(guard) = guard else {
        return;
    };
    ui.push_id("guard", |ui| {
        ui.horizontal_wrapped(|ui| {
            let before = guard.variable.clone();
            picker(
                ui,
                "variable",
                &mut guard.variable,
                project.variables.keys().cloned(),
            );
            let declared = project.variables.get(&guard.variable).cloned();
            if before != guard.variable {
                *guard = Guard::equals(
                    guard.variable.clone(),
                    declared.clone().unwrap_or(serde_json::Value::Null),
                );
            }
            let Some((op, value)) = guard_op(guard) else {
                ui.label(super::guard_text(guard));
                ui.small(tr("Mehrere Bedingungen – im JSON-Bereich bearbeiten."));
                return;
            };
            if declared.as_ref().is_some_and(|v| v.is_number()) {
                let mut chosen = op;
                egui::ComboBox::from_id_salt("op")
                    .width(40.0)
                    .selected_text(op.symbol())
                    .show_ui(ui, |ui| {
                        for candidate in Op::ALL {
                            ui.selectable_value(&mut chosen, candidate, candidate.symbol());
                        }
                    });
                if chosen != op {
                    set_op(guard, chosen, value);
                }
            } else {
                ui.label("=");
            }
            let name = guard.variable.clone();
            ui.push_id(name.as_str(), |ui| {
                let bound = [&mut guard.gt, &mut guard.gte, &mut guard.lt, &mut guard.lte]
                    .into_iter()
                    .flatten()
                    .next();
                if let Some(bound) = bound {
                    ui.add(egui::DragValue::new(bound).speed(0.1));
                } else {
                    scalar_ui(ui, guard.equals.get_or_insert(serde_json::Value::Null));
                }
            });
        });
    });
}

const KNOWN_EVENTS: [(&str, &str); 8] = [
    ("click", "Klick"),
    ("dblclick", "Doppelklick"),
    ("pointerenter", "Maus kommt drauf"),
    ("pointerleave", "Maus geht weg"),
    ("pointerdown", "Maustaste gedrückt"),
    ("pointerup", "Maustaste losgelassen"),
    ("keydown", "Taste gedrückt"),
    ("clip.end", "Clip ist zu Ende"),
];

/// Event names already used somewhere in the project (own events).
fn custom_events(project: &Project) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for machine in &project.state_machines {
        for t in &machine.transitions {
            if t.after.is_none() {
                names.insert(t.event.name.clone());
            }
            for action in &t.actions {
                if let Action::Emit { event } = action {
                    names.insert(event.name.clone());
                }
            }
        }
        for state in &machine.states {
            for action in state.on_enter.iter().chain(&state.on_exit) {
                if let Action::Emit { event } = action {
                    names.insert(event.name.clone());
                }
            }
        }
    }
    names
        .into_iter()
        .filter(|n| !n.is_empty() && !KNOWN_EVENTS.iter().any(|(k, _)| k == n))
        .collect()
}

/// Which event, on which form (or which clip for "clip.end").
pub(super) fn trigger_ui(ui: &mut egui::Ui, event: &mut Event, project: &Project) {
    let known = KNOWN_EVENTS.iter().find(|(name, _)| *name == event.name);
    let before = event.name.clone();
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Ereignis:"));
        let shown = match known {
            Some((_, label)) => tr(label).to_string(),
            None => trf("eigenes: {}", std::slice::from_ref(&event.name)),
        };
        egui::ComboBox::from_id_salt("event_name")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (name, label) in KNOWN_EVENTS {
                    ui.selectable_value(&mut event.name, name.into(), tr(label));
                }
                let custom = custom_events(project);
                if !custom.is_empty() {
                    ui.separator();
                    for name in custom {
                        let label = trf("eigenes: {}", std::slice::from_ref(&name));
                        ui.selectable_value(&mut event.name, name, label);
                    }
                }
                ui.separator();
                if ui
                    .selectable_label(false, tr("Eigenen Namen eingeben …"))
                    .clicked()
                {
                    event.name = "mein-ereignis".into();
                }
            });
        if known.is_none() {
            ui.add(egui::TextEdit::singleline(&mut event.name).desired_width(120.0))
                .on_hover_text(tr(
                    "Eigene Ereignisse schickt eine Aktion „Ereignis senden“ oder dein Code.",
                ));
        }
    });
    if (before == "clip.end") != (event.name == "clip.end") {
        event.target = None;
    }
    ui.horizontal_wrapped(|ui| {
        if event.name == "clip.end" {
            ui.label(tr("Welcher Clip:"));
            let mut choices = vec![(String::new(), tr("jeder Clip").to_string())];
            choices.extend(clip_choices(project, false));
            choices.push(("@timeline".into(), tr("Zeitleiste").to_string()));
            target_picker(ui, &mut event.target, &choices);
        } else {
            ui.label(tr("Auf:"));
            let mut choices = vec![(String::new(), tr("jede Form").to_string())];
            choices.extend(node_choices(project));
            target_picker(ui, &mut event.target, &choices);
        }
    });
}

fn target_picker(ui: &mut egui::Ui, target: &mut Option<String>, choices: &[(String, String)]) {
    let mut value = target.clone().unwrap_or_default();
    if labeled_picker(ui, "event_target", &mut value, choices) {
        *target = (!value.is_empty()).then_some(value);
    }
}

fn color_ui(ui: &mut egui::Ui, color: &mut Color) {
    let mut rgba = [
        color.r as f32,
        color.g as f32,
        color.b as f32,
        color.a as f32,
    ];
    if ui.color_edit_button_rgba_unmultiplied(&mut rgba).changed() {
        *color = Color {
            r: rgba[0] as f64,
            g: rgba[1] as f64,
            b: rgba[2] as f64,
            a: rgba[3] as f64,
        };
    }
}

fn property_label(property: Property) -> &'static str {
    tr(match property {
        Property::MotionProgress => "Pfadfortschritt",
        Property::X => "Position X",
        Property::Y => "Position Y",
        Property::Rotation => "Drehung °",
        Property::ScaleX => "Skalierung X",
        Property::ScaleY => "Skalierung Y",
        Property::Opacity => "Deckkraft",
        Property::Fill => "Füllfarbe",
        Property::Stroke => "Konturfarbe",
        Property::Width => "Breite",
        Property::Height => "Höhe",
        Property::Radius => "Radius",
        Property::FontSize => "Schriftgröße",
        Property::Gradient => "Farbverlauf",
        Property::D => "Pfadform (Morph)",
    })
}

const ALL_PROPERTIES: [Property; 15] = [
    Property::X,
    Property::Y,
    Property::Rotation,
    Property::ScaleX,
    Property::ScaleY,
    Property::Opacity,
    Property::Fill,
    Property::Stroke,
    Property::Width,
    Property::Height,
    Property::Radius,
    Property::FontSize,
    Property::MotionProgress,
    Property::D,
    Property::Gradient,
];

/// Properties that make sense for this node or bone; all for unknown ids.
pub(super) fn valid_properties(project: &Project, target: &str) -> Vec<Property> {
    if project.bones.iter().any(|b| b.id == target) {
        return vec![Property::X, Property::Y, Property::Rotation];
    }
    match project.nodes.iter().find(|n| n.id == target) {
        Some(node) => ALL_PROPERTIES
            .into_iter()
            .filter(|p| *p == Property::Stroke || node.property_value(*p).is_some())
            .collect(),
        None => ALL_PROPERTIES.to_vec(),
    }
}

/// The target's current value of a property, as a starting point.
pub(super) fn base_value(project: &Project, target: &str, property: Property) -> AnimValue {
    if let Some(bone) = project.bones.iter().find(|b| b.id == target) {
        return AnimValue::Number(match property {
            Property::Y => bone.y,
            Property::Rotation => bone.rotation,
            _ => bone.x,
        });
    }
    project
        .nodes
        .iter()
        .find(|n| n.id == target)
        .and_then(|n| n.property_value(property))
        .unwrap_or_else(|| match property {
            Property::Fill | Property::Stroke => AnimValue::Color(Color::rgb(0, 0, 0)),
            Property::D => AnimValue::Path(String::new()),
            Property::Gradient => AnimValue::Gradient(splinely_document::Gradient::linear(
                0.0,
                Color::rgb(0, 0, 0),
                Color::rgb(255, 255, 255),
            )),
            Property::ScaleX | Property::ScaleY | Property::Opacity => AnimValue::Number(1.0),
            _ => AnimValue::Number(0.0),
        })
}

/// Form (or bone), property and value. Changing the form or property starts
/// from the form's current value; untouched values are never rewritten.
fn property_ui(
    ui: &mut egui::Ui,
    node_id: &mut String,
    property: &mut Property,
    value: &mut AnimValue,
    project: &Project,
) {
    if labeled_picker(ui, "node", node_id, &target_choices(project)) {
        let valid = valid_properties(project, node_id);
        if !valid.contains(property) {
            *property = valid.first().copied().unwrap_or(Property::X);
        }
        *value = base_value(project, node_id, *property);
    }
    let old = *property;
    egui::ComboBox::from_id_salt("property")
        .selected_text(property_label(*property))
        .show_ui(ui, |ui| {
            for p in valid_properties(project, node_id) {
                ui.selectable_value(property, p, property_label(p));
            }
        });
    if old != *property {
        *value = base_value(project, node_id, *property);
    }
    value_ui(ui, *property, value);
}

fn value_ui(ui: &mut egui::Ui, property: Property, value: &mut AnimValue) {
    match value {
        AnimValue::Number(v) => {
            let widget = match property {
                Property::Opacity | Property::MotionProgress => {
                    egui::DragValue::new(v).range(0.0..=1.0).speed(0.01)
                }
                Property::Rotation => egui::DragValue::new(v).speed(0.5).suffix("°"),
                Property::ScaleX | Property::ScaleY => egui::DragValue::new(v).speed(0.01),
                _ => egui::DragValue::new(v).speed(0.5),
            };
            ui.add(widget);
        }
        AnimValue::Color(c) => color_ui(ui, c),
        AnimValue::Path(d) => {
            ui.text_edit_multiline(d);
        }
        AnimValue::Gradient(g) => {
            ui.checkbox(&mut g.radial, tr("Radial"));
            ui.add(egui::DragValue::new(&mut g.angle).suffix("°"));
            for (i, stop) in g.stops.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut stop.offset)
                                .range(0.0..=1.0)
                                .speed(0.01),
                        );
                        color_ui(ui, &mut stop.color);
                    })
                });
            }
        }
    }
}

/// "Was dieser Zustand tut": one row per property a state changes while active.
pub(super) fn overrides_ui(
    ui: &mut egui::Ui,
    overrides: &mut Vec<PropertyOverride>,
    project: &Project,
) {
    if overrides.is_empty() {
        ui.small(tr(
            "Noch nichts – in diesem Zustand bleiben alle Formen, wie sie sind.",
        ));
    }
    let mut remove = None;
    for (i, o) in overrides.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                property_ui(ui, &mut o.node_id, &mut o.property, &mut o.value, project);
                if ui
                    .small_button("×")
                    .on_hover_text(tr("Diese Änderung entfernen"))
                    .clicked()
                {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        overrides.remove(i);
    }
    let first = project.nodes.first();
    if ui
        .add_enabled(
            first.is_some(),
            egui::Button::new(tr("+ Eigenschaft ändern")),
        )
        .on_hover_text(tr(
            "Zum Beispiel: Knopf wird rot, Auge geht zu, Text wird größer.",
        ))
        .on_disabled_hover_text(tr("Zuerst eine Form zeichnen."))
        .clicked()
    {
        if let Some(node) = first {
            overrides.push(PropertyOverride {
                node_id: node.id.clone(),
                property: Property::Opacity,
                value: base_value(project, &node.id, Property::Opacity),
            });
        }
    }
}

/// New actions always use a declared reference. Absent assets disable the corresponding type.
fn action_choices(project: &Project) -> Vec<(&'static str, Action)> {
    let mut choices = vec![(
        "Ereignis senden",
        Action::Emit {
            event: Event {
                name: "click".into(),
                target: None,
            },
        },
    )];
    if let Some((name, value)) = project.variables.iter().next() {
        choices.push((
            "Variable setzen",
            Action::SetVariable {
                name: name.clone(),
                value: value.clone(),
            },
        ));
    }
    if let Some(n) = project.nodes.first() {
        choices.push((
            "Eigenschaft setzen",
            Action::SetProperty {
                node_id: n.id.clone(),
                property: Property::X,
                value: AnimValue::Number(n.transform.x),
            },
        ));
    }
    if let Some((id, _)) = clip_choices(project, false).first() {
        choices.push((
            "Clip starten",
            Action::PlayClip {
                clip_id: id.clone(),
            },
        ));
        choices.push((
            "Clip stoppen",
            Action::StopClip {
                clip_id: id.clone(),
            },
        ));
    }
    if let Some((id, _)) = clip_choices(project, true).first() {
        choices.push((
            "Clip gewichten",
            Action::BlendClip {
                clip_id: id.clone(),
                weight: 1.0,
                duration: 0.0,
            },
        ));
    }
    if let Some(a) = project.audio_assets.first() {
        choices.push((
            "Audio abspielen",
            Action::PlayAudio {
                asset_id: a.id.clone(),
            },
        ));
    }
    choices
}

fn action_label(action: &Action) -> &'static str {
    match action {
        Action::Emit { .. } => "Ereignis senden",
        Action::SetVariable { .. } => "Variable setzen",
        Action::SetProperty { .. } => "Eigenschaft setzen",
        Action::PlayClip { .. } => "Clip starten",
        Action::StopClip { .. } => "Clip stoppen",
        Action::BlendClip { .. } => "Clip gewichten",
        Action::PlayAudio { .. } => "Audio abspielen",
    }
}

pub(super) fn actions_ui(ui: &mut egui::Ui, actions: &mut Vec<Action>, project: &Project) {
    let mut remove = None;
    let mut movement = None;
    let len = actions.len();
    for (i, action) in actions.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("{} · {}", i + 1, tr(action_label(action))));
                    if ui
                        .add_enabled(i > 0, egui::Button::new("⏶"))
                        .on_hover_text(tr("Aktion nach oben"))
                        .clicked()
                    {
                        movement = Some((i, i - 1));
                    }
                    if ui
                        .add_enabled(i + 1 < len, egui::Button::new("⏷"))
                        .on_hover_text(tr("Aktion nach unten"))
                        .clicked()
                    {
                        movement = Some((i, i + 1));
                    }
                    if ui.button("×").on_hover_text(tr("Entfernen")).clicked() {
                        remove = Some(i);
                    }
                });
                // Editing never normalizes or replaces untouched advanced values.
                ui.horizontal_wrapped(|ui| match action {
                    Action::Emit { event } => trigger_ui(ui, event, project),
                    Action::SetVariable { name, value } => variable_ui(ui, name, value, project),
                    Action::SetProperty {
                        node_id,
                        property,
                        value,
                    } => property_ui(ui, node_id, property, value, project),
                    Action::PlayClip { clip_id } | Action::StopClip { clip_id } => {
                        labeled_picker(ui, "clip", clip_id, &clip_choices(project, false));
                    }
                    Action::BlendClip {
                        clip_id,
                        weight,
                        duration,
                    } => {
                        labeled_picker(ui, "clip", clip_id, &clip_choices(project, true));
                        ui.label(tr("Gewicht"));
                        ui.add(egui::DragValue::new(weight).range(0.0..=1.0).speed(0.01));
                        ui.label(tr("Dauer"));
                        ui.add(
                            egui::DragValue::new(duration)
                                .range(0.0..=f64::MAX)
                                .speed(0.05)
                                .suffix(" s"),
                        );
                    }
                    Action::PlayAudio { asset_id } => {
                        let choices: Vec<(String, String)> = project
                            .audio_assets
                            .iter()
                            .map(|a| (a.id.clone(), a.name.clone()))
                            .collect();
                        labeled_picker(ui, "audio", asset_id, &choices);
                    }
                });
            })
        });
    }
    if let Some(i) = remove {
        actions.remove(i);
    } else if let Some((a, b)) = movement {
        actions.swap(a, b);
    }
    ui.menu_button(tr("+ Aktion"), |ui| {
        for (label, action) in action_choices(project) {
            if ui.button(tr(label)).clicked() {
                actions.push(action);
                ui.close_menu();
            }
        }
    });
}
