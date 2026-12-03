//! Project-level parts of the States tab: the variables table and creating,
//! renaming and deleting machines. The pure functions explain problems in
//! plain sentences; the UI functions return a replacement project.
use std::collections::BTreeMap;

use eframe::egui;
use serde_json::Value;
use splinely_document::{Action, BlendNode, Project, State, StateMachine};
use splinely_editor::i18n::{tr, trf};

/// The three kinds of variables people pick from (others stay untouched).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Bool,
    Number,
    Text,
    Other,
}

impl VarKind {
    pub fn of(value: &Value) -> Self {
        match value {
            Value::Bool(_) => VarKind::Bool,
            Value::Number(_) => VarKind::Number,
            Value::String(_) => VarKind::Text,
            _ => VarKind::Other,
        }
    }
    fn label(self) -> &'static str {
        match self {
            VarKind::Bool => tr("Ja/Nein"),
            VarKind::Number => tr("Zahl"),
            VarKind::Text => tr("Text"),
            VarKind::Other => tr("anderer Typ"),
        }
    }
    pub fn default_value(self) -> Value {
        match self {
            VarKind::Bool => Value::Bool(false),
            VarKind::Number => Value::from(0),
            VarKind::Text => Value::String(String::new()),
            VarKind::Other => Value::Null,
        }
    }
}

fn visit_tree(node: &mut BlendNode, f: &mut dyn FnMut(&mut String)) {
    match node {
        BlendNode::Clip { .. } => {}
        BlendNode::Blend1d {
            parameter,
            children,
        } => {
            f(parameter);
            for child in children {
                visit_tree(&mut child.node, f);
            }
        }
        BlendNode::Blend2d {
            parameters,
            children,
        } => {
            for p in parameters {
                f(p);
            }
            for child in children {
                visit_tree(&mut child.node, f);
            }
        }
        BlendNode::Additive {
            base,
            additive,
            weight_parameter,
            ..
        } => {
            if let Some(p) = weight_parameter {
                f(p);
            }
            visit_tree(base, f);
            visit_tree(additive, f);
        }
        BlendNode::Layers { layers } => {
            for layer in layers {
                if let Some(p) = &mut layer.weight_parameter {
                    f(p);
                }
                visit_tree(&mut layer.node, f);
            }
        }
    }
}

fn machine_actions(machine: &mut StateMachine) -> impl Iterator<Item = &mut Action> {
    let StateMachine {
        states,
        transitions,
        ..
    } = machine;
    states
        .iter_mut()
        .flat_map(|s| s.on_enter.iter_mut().chain(s.on_exit.iter_mut()))
        .chain(transitions.iter_mut().flat_map(|t| t.actions.iter_mut()))
}

/// Every place that names a variable: guards, "Variable setzen", parameter
/// clips, blend spaces and blend trees.
fn visit_variable_names(project: &mut Project, f: &mut dyn FnMut(&mut String)) {
    for machine in &mut project.state_machines {
        for t in &mut machine.transitions {
            if let Some(guard) = &mut t.guard {
                f(&mut guard.variable);
            }
        }
        for action in machine_actions(machine) {
            if let Action::SetVariable { name, .. } = action {
                f(name);
            }
        }
    }
    for clip in &mut project.clips {
        if let Some(p) = &mut clip.parameter {
            f(&mut p.variable);
        }
    }
    for space in &mut project.blend_spaces {
        for p in &mut space.parameters {
            f(p);
        }
    }
    for tree in &mut project.blend_trees {
        visit_tree(&mut tree.root, f);
    }
}

fn bump(counts: &mut BTreeMap<String, usize>, name: &str) {
    *counts.entry(name.to_string()).or_default() += 1;
}

fn count_tree(node: &BlendNode, counts: &mut BTreeMap<String, usize>) {
    match node {
        BlendNode::Clip { .. } => {}
        BlendNode::Blend1d {
            parameter,
            children,
        } => {
            bump(counts, parameter);
            for child in children {
                count_tree(&child.node, counts);
            }
        }
        BlendNode::Blend2d {
            parameters,
            children,
        } => {
            for p in parameters {
                bump(counts, p);
            }
            for child in children {
                count_tree(&child.node, counts);
            }
        }
        BlendNode::Additive {
            base,
            additive,
            weight_parameter,
            ..
        } => {
            if let Some(p) = weight_parameter {
                bump(counts, p);
            }
            count_tree(base, counts);
            count_tree(additive, counts);
        }
        BlendNode::Layers { layers } => {
            for layer in layers {
                if let Some(p) = &layer.weight_parameter {
                    bump(counts, p);
                }
                count_tree(&layer.node, counts);
            }
        }
    }
}

/// How often each variable is used (the same places renaming updates).
pub fn variable_use_counts(project: &Project) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for machine in &project.state_machines {
        for t in &machine.transitions {
            if let Some(guard) = &t.guard {
                *counts.entry(guard.variable.clone()).or_default() += 1;
            }
        }
        let actions = machine
            .states
            .iter()
            .flat_map(|s| s.on_enter.iter().chain(&s.on_exit))
            .chain(machine.transitions.iter().flat_map(|t| &t.actions));
        for action in actions {
            if let Action::SetVariable { name, .. } = action {
                *counts.entry(name.clone()).or_default() += 1;
            }
        }
    }
    for clip in &project.clips {
        if let Some(p) = &clip.parameter {
            *counts.entry(p.variable.clone()).or_default() += 1;
        }
    }
    for space in &project.blend_spaces {
        for p in &space.parameters {
            *counts.entry(p.clone()).or_default() += 1;
        }
    }
    for tree in &project.blend_trees {
        count_tree(&tree.root, &mut counts);
    }
    counts
}

/// How many places use the variable.
pub fn variable_uses(project: &Project, name: &str) -> usize {
    variable_use_counts(project).get(name).copied().unwrap_or(0)
}

fn check(next: &Project, what: &str) -> Result<(), String> {
    next.validate()
        .map_err(|e| trf("{} geht nicht: {}", &[what.to_string(), e.to_string()]))
}

/// A new number variable named "wert", "wert2", …
pub fn add_variable(project: &mut Project) -> String {
    let name = (1..)
        .map(|n| {
            if n == 1 {
                "wert".to_string()
            } else {
                format!("wert{n}")
            }
        })
        .find(|n| !project.variables.contains_key(n))
        .unwrap();
    project.variables.insert(name.clone(), Value::from(0));
    name
}

/// Rename a variable and every reference to it. Behavior scripts are text and
/// are not rewritten; if one still needs the old name, the rename is refused.
pub fn rename_variable(project: &mut Project, old: &str, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new == old {
        return Ok(());
    }
    if new.is_empty() {
        return Err(tr("Eine Variable braucht einen Namen.").into());
    }
    if project.variables.contains_key(new) {
        return Err(tr("Diese Variable gibt es schon.").into());
    }
    let mut next = project.clone();
    let value = next.variables.remove(old).ok_or(tr("Variable fehlt"))?;
    next.variables.insert(new.into(), value);
    visit_variable_names(&mut next, &mut |n| {
        if n == old {
            *n = new.into();
        }
    });
    check(&next, tr("Umbenennen"))?;
    *project = next;
    Ok(())
}

/// Change a variable's kind; conditions and "Variable setzen" actions on it
/// start over with the new kind's default value.
pub fn set_variable_kind(project: &mut Project, name: &str, kind: VarKind) -> Result<(), String> {
    if kind == VarKind::Other {
        return Ok(());
    }
    let mut next = project.clone();
    let value = kind.default_value();
    next.variables.insert(name.into(), value.clone());
    for machine in &mut next.state_machines {
        for t in &mut machine.transitions {
            if let Some(guard) = t.guard.as_mut().filter(|g| g.variable == name) {
                if kind != VarKind::Number || !guard.has_comparison() {
                    *guard = splinely_document::Guard::equals(name, value.clone());
                }
            }
        }
        for action in machine_actions(machine) {
            if let Action::SetVariable { name: n, value: v } = action {
                if n == name && VarKind::of(v) != kind {
                    *v = value.clone();
                }
            }
        }
    }
    check(&next, tr("Typ ändern"))?;
    *project = next;
    Ok(())
}

/// Remove an unused variable.
pub fn remove_variable(project: &mut Project, name: &str) -> Result<(), String> {
    let uses = variable_uses(project, name);
    if uses > 0 {
        return Err(trf(
            "„{}“ wird noch {}× benutzt – zuerst dort entfernen.",
            &[name.to_string(), uses.to_string()],
        ));
    }
    let mut next = project.clone();
    next.variables.remove(name);
    check(&next, tr("Löschen"))?;
    *project = next;
    Ok(())
}

/// Name fields of the table (kept while typing) and the last problem.
#[derive(Default)]
pub struct VariablesTable {
    names: BTreeMap<String, String>,
    error: String,
}

/// The variables as a table: name, kind and start value.
pub fn variables_ui(
    ui: &mut egui::Ui,
    project: &Project,
    table: &mut VariablesTable,
) -> Option<Project> {
    let mut values = project.variables.clone();
    let uses = variable_use_counts(project);
    let mut add = false;
    table
        .names
        .retain(|name, _| project.variables.contains_key(name));
    ui.small(tr("Variablen merken sich Werte, z. B. Punkte oder ob eine Tür offen ist. Bedingungen und Aktionen benutzen sie."));
    if project.variables.is_empty() {
        ui.small(tr("Noch keine Variablen."));
    }
    let mut rename = None;
    let mut kind_change = None;
    let mut remove = None;
    egui::Grid::new("variables_table")
        .num_columns(4)
        .striped(true)
        .show(ui, |ui| {
            if !project.variables.is_empty() {
                ui.strong(tr("Name"));
                ui.strong(tr("Art"));
                ui.strong(tr("Startwert"));
                ui.label("");
                ui.end_row();
            }
            for (name, value) in &project.variables {
                ui.push_id(name, |ui| {
                    let buffer = table
                        .names
                        .entry(name.clone())
                        .or_insert_with(|| name.clone());
                    let response = ui.add(egui::TextEdit::singleline(buffer).desired_width(110.0));
                    if response.lost_focus() && *buffer != *name {
                        rename = Some((name.clone(), buffer.clone()));
                    }
                });
                let kind = VarKind::of(value);
                let mut chosen = kind;
                egui::ComboBox::from_id_salt(("variable_kind", name))
                    .selected_text(kind.label())
                    .show_ui(ui, |ui| {
                        for k in [VarKind::Bool, VarKind::Number, VarKind::Text] {
                            ui.selectable_value(&mut chosen, k, k.label());
                        }
                    });
                if chosen != kind {
                    kind_change = Some((name.clone(), chosen));
                }
                ui.push_id(("variable_value", name), |ui| {
                    let slot = values.get_mut(name).unwrap();
                    match slot {
                        Value::Bool(v) => {
                            ui.checkbox(v, if *v { tr("ja") } else { tr("nein") });
                        }
                        Value::Number(n) => {
                            super::controls::number_ui(ui, n);
                        }
                        Value::String(s) => {
                            ui.add(egui::TextEdit::singleline(s).desired_width(110.0));
                        }
                        other => {
                            ui.label(other.to_string());
                        }
                    }
                });
                let uses = uses.get(name).copied().unwrap_or(0);
                if ui
                    .add_enabled(uses == 0, egui::Button::new("×"))
                    .on_hover_text(tr("Variable löschen"))
                    .on_disabled_hover_text(trf(
                        "Wird noch {}× benutzt – zuerst dort entfernen.",
                        &[uses.to_string()],
                    ))
                    .clicked()
                {
                    remove = Some(name.clone());
                }
                ui.end_row();
            }
        });
    if ui.button(tr("+ Variable")).clicked() {
        add = true;
        table.error.clear();
    }
    if !add
        && rename.is_none()
        && kind_change.is_none()
        && remove.is_none()
        && values == project.variables
    {
        if !table.error.is_empty() {
            ui.colored_label(egui::Color32::LIGHT_RED, &table.error);
        }
        return None;
    }
    let mut next = project.clone();
    next.variables = values;
    if add {
        add_variable(&mut next);
    }
    let result = |outcome: Result<(), String>, table: &mut VariablesTable| {
        if let Err(message) = outcome {
            table.error = message;
        } else {
            table.error.clear();
        }
    };
    if let Some((old, typed)) = rename {
        let outcome = rename_variable(&mut next, &old, &typed);
        if outcome.is_err() {
            table.names.insert(old.clone(), old);
        } else {
            table.names.remove(&old);
        }
        result(outcome, table);
    }
    if let Some((name, kind)) = kind_change {
        result(set_variable_kind(&mut next, &name, kind), table);
    }
    if let Some(name) = remove {
        result(remove_variable(&mut next, &name), table);
    }
    if !table.error.is_empty() {
        ui.colored_label(egui::Color32::LIGHT_RED, &table.error);
    }
    (next != *project).then_some(next)
}

/// Create a machine with one state "start"; returns its index.
pub fn new_machine(project: &mut Project) -> usize {
    for n in 1.. {
        let mut next = project.clone();
        next.state_machines.push(StateMachine {
            id: format!("maschine-{n}"),
            initial: "start".into(),
            states: vec![State {
                id: "start".into(),
                on_enter: vec![],
                overrides: vec![],
                on_exit: vec![],
                announce: None,
            }],
            transitions: vec![],
            layout: Default::default(),
        });
        if next.validate().is_ok() || n > 10_000 {
            *project = next;
            break;
        }
    }
    project.state_machines.len() - 1
}

/// Rename a machine (typed names are turned into ids); followers follow.
pub fn rename_machine(project: &mut Project, index: usize, typed: &str) -> Result<(), String> {
    let new = super::normalize_id(typed);
    if !super::valid_id(&new) {
        return Err(super::id_error());
    }
    let mut next = project.clone();
    let machine = next
        .state_machines
        .get_mut(index)
        .ok_or(tr("Zustandsmaschine fehlt"))?;
    let old = std::mem::replace(&mut machine.id, new.clone());
    if old == new {
        return Ok(());
    }
    for follower in &mut next.followers {
        if let Some(when) = follower.when.as_mut().filter(|w| w.machine == old) {
            when.machine = new.clone();
        }
    }
    next.validate()
        .map_err(|_| tr("Diesen Namen benutzt schon etwas anderes im Projekt.").to_string())?;
    *project = next;
    Ok(())
}

/// Delete a machine; followers that waited for its states always follow.
pub fn delete_machine(project: &mut Project, index: usize) {
    if index >= project.state_machines.len() {
        return;
    }
    let id = project.state_machines.remove(index).id;
    for follower in &mut project.followers {
        if follower.when.as_ref().is_some_and(|w| w.machine == id) {
            follower.when = None;
        }
    }
}

/// Picker and buttons above the graph.
#[derive(Default)]
pub struct MachineBar {
    renaming: Option<String>,
    confirm_delete: bool,
    error: String,
}

/// Choose, create, rename or delete machines. Returns the changed project
/// (if any) and the machine to show.
pub fn machine_bar_ui(
    ui: &mut egui::Ui,
    project: &Project,
    index: &mut usize,
    bar: &mut MachineBar,
) -> Option<Project> {
    let mut next: Option<Project> = None;
    let count = project.state_machines.len();
    if *index >= count {
        *index = count.saturating_sub(1);
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Zustandsmaschine:"));
        if count == 0 {
            ui.weak(tr("noch keine"));
        } else {
            egui::ComboBox::from_id_salt("machine_picker")
                .selected_text(&project.state_machines[*index].id)
                .show_ui(ui, |ui| {
                    for (i, machine) in project.state_machines.iter().enumerate() {
                        ui.selectable_value(index, i, &machine.id);
                    }
                });
        }
        if ui
            .button(tr("+ Neue Maschine"))
            .on_hover_text(tr("Eine Maschine ist ein eigener Ablauf, z. B. „Augen“ oder „Knopf“. Mehrere laufen gleichzeitig."))
            .clicked()
        {
            let changed = next.get_or_insert_with(|| project.clone());
            *index = new_machine(changed);
            bar.renaming = Some(changed.state_machines[*index].id.clone());
            bar.confirm_delete = false;
        }
        if count > 0 {
            if ui.button(tr("Umbenennen")).clicked() {
                bar.renaming = Some(project.state_machines[*index].id.clone());
                bar.confirm_delete = false;
            }
            if ui.button(tr("Löschen …")).clicked() {
                bar.confirm_delete = true;
                bar.renaming = None;
            }
        }
    });
    if let Some(text) = bar.renaming.as_mut() {
        let mut done = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Name der Maschine:"));
            let response = ui.text_edit_singleline(text);
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                done = Some(true);
            }
            if ui.button(tr("OK")).clicked() {
                done = Some(true);
            }
            if ui.button(tr("Abbrechen")).clicked() {
                done = Some(false);
            }
            let normalized = super::normalize_id(text);
            if normalized != *text && !normalized.is_empty() {
                ui.small(trf("Wird gespeichert als „{}“.", &[normalized]));
            }
        });
        match done {
            Some(true) => {
                match rename_machine(next.get_or_insert_with(|| project.clone()), *index, text) {
                    Ok(()) => {
                        bar.renaming = None;
                        bar.error.clear();
                    }
                    Err(message) => bar.error = message,
                }
            }
            Some(false) => {
                bar.renaming = None;
                bar.error.clear();
            }
            None => {}
        }
    }
    if bar.confirm_delete && *index < count {
        let id = project.state_machines[*index].id.clone();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(trf(
                "Maschine „{}“ mit allen Zuständen und Übergängen löschen?",
                &[id],
            ));
            ui.horizontal(|ui| {
                if ui.button(tr("Löschen")).clicked() {
                    delete_machine(next.get_or_insert_with(|| project.clone()), *index);
                    *index = index.saturating_sub(1);
                    bar.confirm_delete = false;
                }
                if ui.button(tr("Abbrechen")).clicked() {
                    bar.confirm_delete = false;
                }
            });
        });
    }
    if !bar.error.is_empty() {
        ui.colored_label(egui::Color32::LIGHT_RED, &bar.error);
    }
    next.filter(|next| next != project)
}

/// Editor-side state of the States tab outside the graph.
#[derive(Default)]
pub struct StatesPanel {
    pub machines: MachineBar,
    pub variables: VariablesTable,
}
