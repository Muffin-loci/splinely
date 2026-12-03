//! Human-friendly state-machine editor (0.8): a pan/zoom graph per machine and a
//! details panel. Every edit lands in a draft that is applied automatically as
//! soon as it validates; an invalid draft stays on screen with a plain message.
//! The caller commits the returned Project through its undo history.
//! Arrows describe declared transitions, not reachability.
use std::collections::BTreeMap;

use eframe::egui::{self, Color32, Vec2};
use splinely_document::{
    Event, Guard, Project, State, StateMachine, Transition, ANY_STATE, TIMER_EVENT,
};

#[path = "state_graph_canvas.rs"]
mod canvas;
#[path = "state_graph_controls.rs"]
mod controls;
#[path = "state_graph_project.rs"]
pub mod project_tools;
use splinely_editor::i18n::{language, tr, trf, Lang};

const MAX_DRAWN_STATES: usize = 200;
const MAX_DRAWN_ARROWS: usize = 400;
const MAX_TIMER_SECONDS: f64 = 3600.0;
const MAX_TRANSITION_BLEND_SECONDS: f64 = 60.0;

/// What the graph and the details panel currently show.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Selection {
    #[default]
    None,
    State(String),
    Edge(usize),
}

/// An open rename field (graph overlay or details panel).
#[derive(Clone, Debug, Default, PartialEq)]
struct Renaming {
    old: String,
    text: String,
    error: String,
    focused: bool,
    /// Shown in the details panel instead of over the graph.
    in_panel: bool,
}

#[derive(Default)]
pub struct StateGraph {
    source: Option<(usize, StateMachine)>,
    draft: Option<StateMachine>,
    selection: Selection,
    error: String,
    positions: BTreeMap<String, Vec2>,
    view: canvas::View,
    drag: canvas::Drag,
    connecting: Option<String>,
    renaming: Option<Renaming>,
    confirm_delete: Option<String>,
    /// State renames since the last apply; followers are updated with them.
    renames: Vec<(String, String)>,
    show_any: bool,
    fit_pending: bool,
    reveal_details: bool,
    canvas_id: Option<egui::Id>,
    menu_target: canvas::Hit,
    menu_world: Vec2,
    /// Screen boxes of the last drawn frame (keyboard reveal and tests).
    boxes: Vec<(String, egui::Rect)>,
    canvas_rect: Option<egui::Rect>,
}

impl StateGraph {
    /// Stand-alone use (tests): toolbar, graph, details, apply.
    /// Returns a validated replacement project when the draft changed.
    #[cfg(test)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        machine_index: usize,
    ) -> Option<Project> {
        if !self.sync(project, machine_index) {
            ui.label(tr("Zustandsmaschine zum Bearbeiten wählen."));
            return None;
        }
        ui.push_id(("state_graph", machine_index), |ui| {
            self.canvas_ui(ui, project, None);
            self.details_ui(ui, project);
        });
        self.apply(project, machine_index)
    }

    /// Follow the project: a different machine or an external change (undo,
    /// JSON, variables) restarts the draft but keeps selection and view when
    /// they still make sense. False when there is no such machine.
    pub fn sync(&mut self, project: &Project, machine_index: usize) -> bool {
        let Some(machine) = project.state_machines.get(machine_index) else {
            *self = Self::default();
            return false;
        };
        if !self
            .source
            .as_ref()
            .is_some_and(|(index, source)| *index == machine_index && source == machine)
        {
            self.reset(machine_index, machine);
        }
        true
    }

    /// The draft as a project, when it differs from the source and validates.
    /// An invalid draft keeps its message in `error` and is retried next frame.
    pub fn apply(&mut self, project: &Project, machine_index: usize) -> Option<Project> {
        let (Some(draft), Some((index, source))) = (self.draft.as_ref(), self.source.as_ref())
        else {
            return None;
        };
        if *index != machine_index || draft == source {
            self.error.clear();
            return None;
        }
        match replacement(project, machine_index, draft.clone(), &self.renames) {
            Ok(next) => {
                self.source = Some((machine_index, draft.clone()));
                self.renames.clear();
                self.error.clear();
                Some(next)
            }
            Err(message) => {
                self.error = message;
                None
            }
        }
    }

    /// The validation message of an unapplied draft ("" when everything is applied).
    pub fn pending_error(&self) -> &str {
        &self.error
    }

    /// Throw away the unapplied draft (back to the project's machine).
    pub fn discard(&mut self) {
        if let Some((index, machine)) = self.source.clone() {
            self.reset(index, &machine);
        }
    }

    /// The graph's keyboard focus target, so global shortcuts can tell it apart
    /// from a text field.
    pub fn canvas_id(&self) -> Option<egui::Id> {
        self.canvas_id
    }

    fn reset(&mut self, index: usize, machine: &StateMachine) {
        let same_machine = self
            .source
            .as_ref()
            .is_some_and(|(old, source)| *old == index && source.id == machine.id);
        self.source = Some((index, machine.clone()));
        self.draft = Some(machine.clone());
        self.error.clear();
        self.connecting = None;
        self.drag = canvas::Drag::None;
        self.renaming = None;
        self.confirm_delete = None;
        self.renames.clear();
        if !same_machine {
            self.selection = Selection::None;
            self.positions.clear();
            self.view = canvas::View::default();
            self.fit_pending = true;
            self.show_any = false;
        }
        self.selection = match std::mem::take(&mut self.selection) {
            Selection::State(id) if machine.states.iter().any(|s| s.id == id) => {
                Selection::State(id)
            }
            Selection::Edge(i) if i < machine.transitions.len() => Selection::Edge(i),
            _ => Selection::None,
        };
        self.sync_positions();
    }

    /// Stored layout wins; states without one keep their place or get one from
    /// the automatic layout. Never changes the draft.
    fn sync_positions(&mut self) {
        let Some(machine) = self.draft.as_ref() else {
            return;
        };
        let auto = auto_layout(machine);
        let mut next = BTreeMap::new();
        for (state, fallback) in machine.states.iter().zip(auto) {
            let position = machine
                .layout
                .get(&state.id)
                .map(|[x, y]| Vec2::new(*x as f32, *y as f32))
                .or_else(|| self.positions.get(&state.id).copied())
                .unwrap_or(fallback);
            next.insert(state.id.clone(), position);
        }
        let any = machine
            .layout
            .get(ANY_STATE)
            .map(|[x, y]| Vec2::new(*x as f32, *y as f32))
            .or_else(|| self.positions.get(ANY_STATE).copied())
            .unwrap_or_else(|| any_default_position(&next));
        next.insert(ANY_STATE.into(), any);
        self.positions = next;
    }

    /// Write the current positions into the draft (saved with the next apply).
    fn store_layout(&mut self) {
        let Some(machine) = self.draft.as_mut() else {
            return;
        };
        let any_used = self.show_any || machine.transitions.iter().any(|t| t.from == ANY_STATE);
        machine.layout = self
            .positions
            .iter()
            .filter(|(id, _)| {
                if id.as_str() == ANY_STATE {
                    any_used
                } else {
                    machine.states.iter().any(|s| &s.id == *id)
                }
            })
            .map(|(id, p)| (id.clone(), [round(p.x), round(p.y)]))
            .collect();
    }

    fn select_state(&mut self, id: &str) {
        self.selection = Selection::State(id.into());
    }

    /// Rename in the draft; updates transitions, start, layout and followers.
    fn rename(&mut self, old: &str, typed: &str) -> Result<(), String> {
        let new = normalize_id(typed);
        let draft = self.draft.as_mut().ok_or(tr("Zustandsmaschine fehlt"))?;
        if new == old {
            return Ok(());
        }
        rename_state(draft, old, &new)?;
        if let Some(p) = self.positions.remove(old) {
            self.positions.insert(new.clone(), p);
        }
        self.renames.push((old.into(), new.clone()));
        if self.selection == Selection::State(old.into()) {
            self.selection = Selection::State(new.clone());
        }
        if self.connecting.as_deref() == Some(old) {
            self.connecting = Some(new);
        }
        Ok(())
    }

    fn delete(&mut self, id: &str) -> Result<usize, String> {
        let draft = self.draft.as_mut().ok_or(tr("Zustandsmaschine fehlt"))?;
        let removed = delete_state(draft, id)?;
        self.positions.remove(id);
        self.selection = Selection::None;
        if self.connecting.as_deref() == Some(id) {
            self.connecting = None;
        }
        Ok(removed)
    }

    fn delete_edge(&mut self, index: usize) {
        if let Some(draft) = self.draft.as_mut() {
            if index < draft.transitions.len() {
                draft.transitions.remove(index);
            }
        }
        self.selection = Selection::None;
    }

    /// Add a state with a fresh name at a world position and open its name field.
    fn add_state_at(&mut self, position: Vec2) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let id = fresh_state_id(draft);
        if insert_state(draft, &id).is_ok() {
            self.positions.insert(id.clone(), position);
            self.store_layout();
            self.select_state(&id);
            self.start_rename(&id);
        }
    }

    fn start_rename(&mut self, id: &str) {
        self.renaming = Some(Renaming {
            old: id.into(),
            text: id.into(),
            error: String::new(),
            focused: false,
            in_panel: false,
        });
    }

    fn connect_ids(&mut self, from: &str, to: &str) {
        if let Some(draft) = self.draft.as_mut() {
            if let Some(index) = connect_ids(draft, from, to) {
                self.selection = Selection::Edge(index);
            }
        }
        self.connecting = None;
    }

    // ---------------------------------------------------------------- details

    /// The panel next to the graph: the selected state's card or transition.
    pub fn details_ui(&mut self, ui: &mut egui::Ui, project: &Project) {
        if self.draft.is_none() {
            return;
        }
        if let Some(index) = self.source.as_ref().map(|(i, _)| *i) {
            ui.push_id(("state_details", index), |ui| {
                self.details_inner(ui, project)
            });
        }
    }

    fn details_inner(&mut self, ui: &mut egui::Ui, project: &Project) {
        match self.selection.clone() {
            Selection::State(id) => self.state_card(ui, project, &id),
            Selection::Edge(i) => self.transition_card(ui, project, i),
            Selection::None => {
                ui.heading(tr("Nichts ausgewählt"));
                ui.label(tr("Klicke im Graphen auf einen Zustand oder einen Pfeil, um ihn hier zu bearbeiten."));
                ui.small(tr(
                    "Tipp: Doppelklick auf eine leere Stelle legt einen neuen Zustand an.",
                ));
            }
        }
        ui.separator();
        self.transition_list(ui, project);
    }

    pub(super) fn delete_confirmation_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.confirm_delete.clone() else {
            return;
        };
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        let count = draft
            .transitions
            .iter()
            .filter(|t| t.from == id || t.to == id)
            .count();
        let last = draft.states.len() <= 1;
        let mut close = false;
        let mut confirmed = false;
        egui::Frame::group(ui.style())
            .fill(ui.visuals().extreme_bg_color)
            .show(ui, |ui| {
                if last {
                    ui.label(tr("Der letzte Zustand kann nicht gelöscht werden – eine Maschine braucht mindestens einen."));
                    close = ui.button(tr("OK")).clicked();
                    return;
                }
                ui.label(trf("„{}“ löschen?", std::slice::from_ref(&id)));
                if count > 0 {
                    ui.small(trf(
                        "Dabei werden auch {} Übergänge entfernt, die ihn benutzen.",
                        &[count.to_string()],
                    ));
                }
                ui.horizontal(|ui| {
                    confirmed = ui.button(tr("Löschen")).clicked();
                    close = ui.button(tr("Abbrechen")).clicked();
                });
            });
        if confirmed {
            if let Err(message) = self.delete(&id) {
                self.error = message;
            }
            close = true;
        }
        if close {
            self.confirm_delete = None;
        }
    }

    fn state_card(&mut self, ui: &mut egui::Ui, project: &Project, id: &str) {
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        if !draft.states.iter().any(|s| s.id == id) {
            self.selection = Selection::None;
            return;
        }
        let initial = draft.initial == id;
        ui.horizontal_wrapped(|ui| {
            ui.heading(trf("Zustand „{}“", &[id.to_string()]));
            if initial {
                ui.colored_label(START_COLOR, tr("▶ Startzustand"));
            }
        });
        self.rename_field_ui(ui, id);
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(tr("Umbenennen"))
                .on_hover_text(tr("Auch per Doppelklick im Graphen oder mit F2."))
                .clicked()
            {
                self.start_rename(id);
                if let Some(renaming) = self.renaming.as_mut() {
                    renaming.in_panel = true;
                }
            }
            if ui
                .add_enabled(!initial, egui::Button::new(tr("Als Start setzen")))
                .on_hover_text(tr("In diesem Zustand beginnt die Animation."))
                .clicked()
            {
                if let Some(draft) = self.draft.as_mut() {
                    draft.initial = id.into();
                }
            }
            if ui
                .button(tr("Übergang von hier"))
                .on_hover_text(tr("Danach im Graphen auf den Zielzustand klicken."))
                .clicked()
            {
                self.connecting = Some(id.into());
            }
            if ui.button(tr("Löschen …")).clicked() {
                self.confirm_delete = Some(id.into());
            }
        });
        let reveal = std::mem::take(&mut self.reveal_details);
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let Some(state) = draft.states.iter_mut().find(|s| s.id == id) else {
            return;
        };
        let header = egui::CollapsingHeader::new(tr("Was dieser Zustand tut"))
            .id_salt(("state_card", id))
            .default_open(true)
            .open(reveal.then_some(true))
            .show(ui, |ui| {
                ui.label(tr("So sehen Formen aus, solange dieser Zustand aktiv ist:"));
                ui.push_id(("overrides", id), |ui| {
                    controls::overrides_ui(ui, &mut state.overrides, project)
                });
                ui.add_space(6.0);
                ui.label(egui::RichText::new(tr("Beim Betreten")).strong())
                    .on_hover_text(tr(
                        "Läuft einmal, wenn die Animation in diesen Zustand wechselt.",
                    ));
                ui.push_id(("enter", id), |ui| {
                    controls::actions_ui(ui, &mut state.on_enter, project)
                });
                ui.label(egui::RichText::new(tr("Beim Verlassen")).strong())
                    .on_hover_text(tr(
                        "Läuft einmal, bevor die Animation diesen Zustand verlässt.",
                    ));
                ui.push_id(("exit", id), |ui| {
                    controls::actions_ui(ui, &mut state.on_exit, project)
                });
                ui.add_space(6.0);
                let mut text = state.announce.clone().unwrap_or_default();
                ui.label(tr("Ansage für Screenreader (optional)"))
                    .on_hover_text(tr(
                        "Wird im Browser vorgelesen, wenn dieser Zustand beginnt.",
                    ));
                if ui
                    .add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY))
                    .changed()
                {
                    state.announce = (!text.is_empty()).then_some(text);
                }
            });
        if reveal {
            header.header_response.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr("Wege von hier")).strong());
        let outgoing: Vec<(usize, String)> = draft
            .transitions
            .iter()
            .enumerate()
            .filter(|(_, t)| t.from == id || (t.from == ANY_STATE && t.to != id))
            .map(|(i, t)| {
                (
                    i,
                    format!(
                        "› {} · {}{}",
                        t.to,
                        transition_label(t, project),
                        if t.from == ANY_STATE {
                            tr(" (von jedem Zustand)")
                        } else {
                            ""
                        }
                    ),
                )
            })
            .collect();
        if outgoing.is_empty() {
            ui.small(tr(
                "Noch kein Weg hinaus. „Übergang von hier“ legt einen an.",
            ));
        }
        for (i, text) in outgoing {
            if ui.selectable_label(false, text).clicked() {
                self.selection = Selection::Edge(i);
            }
        }
    }

    /// Inline name field for the details panel (the graph shows its own overlay).
    fn rename_field_ui(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(mut renaming) = self.renaming.clone().filter(|r| r.old == id && r.in_panel) else {
            return;
        };
        let mut done = None;
        ui.horizontal(|ui| {
            ui.label(tr("Neuer Name:"));
            let response = ui.text_edit_singleline(&mut renaming.text);
            if !renaming.focused {
                response.request_focus();
                renaming.focused = true;
            }
            let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(tr("OK")).clicked() || enter {
                done = Some(true);
            }
            if ui.button(tr("Abbrechen")).clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                done = Some(false);
            }
        });
        name_hint(ui, &renaming);
        self.finish_rename(renaming, done);
    }

    fn finish_rename(&mut self, mut renaming: Renaming, done: Option<bool>) {
        match done {
            Some(true) => match self.rename(&renaming.old.clone(), &renaming.text) {
                Ok(()) => self.renaming = None,
                Err(message) => {
                    renaming.error = message;
                    self.renaming = Some(renaming);
                }
            },
            Some(false) => self.renaming = None,
            None => self.renaming = Some(renaming),
        }
    }

    fn transition_card(&mut self, ui: &mut egui::Ui, project: &Project, i: usize) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if i >= draft.transitions.len() {
            self.selection = Selection::None;
            return;
        }
        let count = draft.transitions.len();
        let states: Vec<String> = draft.states.iter().map(|s| s.id.clone()).collect();
        let t = &mut draft.transitions[i];
        ui.heading(trf(
            "Übergang: {} › {}",
            &[from_name(&t.from).to_string(), t.to.clone()],
        ));
        ui.label(egui::RichText::new(transition_label(t, project)).italics());
        ui.horizontal_wrapped(|ui| {
            state_picker(ui, "from", tr("Von"), &mut t.from, &states, true);
            state_picker(ui, "to", tr("Nach"), &mut t.to, &states, false);
        });
        ui.add_space(4.0);
        ui.label(egui::RichText::new(tr("Wann?")).strong());
        let mut timer = t.after.is_some();
        ui.horizontal_wrapped(|ui| {
            let before = timer;
            ui.radio_value(&mut timer, false, tr("Bei einem Ereignis"));
            ui.radio_value(&mut timer, true, tr("Nach einer Wartezeit"))
                .on_hover_text(tr("Der Übergang passiert automatisch, wenn der Zustand so lange aktiv war – z. B. zum Blinzeln oder zum Zurückkehren in Ruhe."));
            if before != timer {
                t.after = timer.then_some(1.0);
                t.event = Event {
                    name: if timer { TIMER_EVENT } else { "click" }.into(),
                    target: None,
                };
            }
        });
        if let Some(after) = t.after.as_mut() {
            ui.horizontal(|ui| {
                ui.label(tr("Warten:"));
                ui.add(
                    egui::DragValue::new(after)
                        .range(0.0..=MAX_TIMER_SECONDS)
                        .speed(0.05)
                        .suffix(" s"),
                );
            });
        } else {
            ui.push_id(("event", i), |ui| {
                controls::trigger_ui(ui, &mut t.event, project)
            });
        }
        ui.add_space(4.0);
        ui.push_id(("transition_guard", i), |ui| {
            controls::guard_ui(ui, &mut t.guard, project)
        });
        ui.horizontal(|ui| {
            ui.label(tr("Weich überblenden:"));
            ui.add(
                egui::DragValue::new(&mut t.blend)
                    .range(0.0..=MAX_TRANSITION_BLEND_SECONDS)
                    .speed(0.05)
                    .max_decimals(2)
                    .suffix(" s"),
            )
            .on_hover_text(tr("Der alte Zustand geht in dieser Zeit weich in den neuen über (0 = sofort). Mehrere Zustandsmaschinen überblenden unabhängig voneinander."));
        });
        ui.label(egui::RichText::new(tr("Dabei ausführen")).strong());
        ui.push_id(("transition_actions", i), |ui| {
            controls::actions_ui(ui, &mut t.actions, project)
        });
        ui.add_space(4.0);
        let mut delete = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(trf(
                "Reihenfolge: {} von {}",
                &[(i + 1).to_string(), count.to_string()],
            ))
            .on_hover_text(tr("Übergänge werden von oben nach unten geprüft. Der erste passende Übergang gewinnt."));
            if ui
                .add_enabled(i > 0, egui::Button::new(tr("früher prüfen")))
                .clicked()
            {
                move_transition(draft, &mut self.selection, i, i - 1);
            }
            if ui
                .add_enabled(i + 1 < count, egui::Button::new(tr("später prüfen")))
                .clicked()
            {
                move_transition(draft, &mut self.selection, i, i + 1);
            }
        });
        if ui
            .button(tr("Übergang löschen"))
            .on_hover_text(tr("Auch mit Entf im Graphen. Rückgängig mit Strg+Z."))
            .clicked()
        {
            delete = true;
        }
        if delete {
            self.delete_edge(i);
        }
    }

    fn transition_list(&mut self, ui: &mut egui::Ui, project: &Project) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let selection = &mut self.selection;
        egui::CollapsingHeader::new(trf(
            "Alle Übergänge ({})",
            &[draft.transitions.len().to_string()],
        ))
        .id_salt("all_transitions")
        .default_open(false)
        .show(ui, |ui| {
            ui.small(tr("Übergänge werden von oben nach unten geprüft. Der erste passende Übergang gewinnt."));
            egui::ScrollArea::vertical()
                .id_salt("transition_list")
                .max_height(220.0)
                .show_rows(ui, 22.0, draft.transitions.len(), |ui, rows| {
                    for i in rows {
                        let t = &draft.transitions[i];
                        let label = format!(
                            "{}. {} › {} · {}",
                            i + 1,
                            from_name(&t.from),
                            t.to,
                            transition_label(t, project)
                        );
                        if ui
                            .selectable_label(*selection == Selection::Edge(i), label)
                            .clicked()
                        {
                            *selection = Selection::Edge(i);
                        }
                    }
                });
        });
    }
}

const START_COLOR: Color32 = Color32::from_rgb(60, 170, 90);

fn round(v: f32) -> f64 {
    (v as f64 * 10.0).round() / 10.0
}

fn any_default_position(positions: &BTreeMap<String, Vec2>) -> Vec2 {
    let min = positions
        .values()
        .fold(Vec2::splat(f32::INFINITY), |m, p| m.min(*p));
    if min.x.is_finite() {
        Vec2::new(min.x - 240.0, min.y)
    } else {
        Vec2::new(-240.0, 60.0)
    }
}

/// "von jedem Zustand" for the any-state source, the id otherwise.
fn from_name(from: &str) -> &str {
    if from == ANY_STATE {
        tr("von jedem Zustand")
    } else {
        from
    }
}

fn name_hint(ui: &mut egui::Ui, renaming: &Renaming) {
    let normalized = normalize_id(&renaming.text);
    if !renaming.error.is_empty() {
        ui.colored_label(Color32::LIGHT_RED, &renaming.error);
    } else if normalized != renaming.text && !normalized.is_empty() {
        ui.small(trf("Wird gespeichert als „{}“.", &[normalized]));
    }
}

/// The validated project with this machine replaced. Renamed states are
/// carried into followers; followers keep only states that still exist.
fn replacement(
    project: &Project,
    index: usize,
    machine: StateMachine,
    renames: &[(String, String)],
) -> Result<Project, String> {
    let mut next = project.clone();
    let slot = next
        .state_machines
        .get_mut(index)
        .ok_or(tr("Zustandsmaschine fehlt"))?;
    *slot = machine;
    let states: Vec<String> = slot.states.iter().map(|s| s.id.clone()).collect();
    slot.layout
        .retain(|id, _| id == ANY_STATE || states.contains(id));
    let machine_id = slot.id.clone();
    for follower in &mut next.followers {
        if let Some(when) = follower.when.as_mut().filter(|w| w.machine == machine_id) {
            for (old, new) in renames {
                for state in &mut when.states {
                    if state == old {
                        *state = new.clone();
                    }
                }
            }
            when.states.retain(|s| states.contains(s));
            if when.states.is_empty() {
                follower.when = None;
            }
        }
    }
    next.validate().map_err(|e| e.to_string())?;
    Ok(next)
}

/// Valid state/machine ids start with a letter or `_` and use ASCII letters,
/// digits, `_`, `-` and `.`.
pub fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Turn a typed name into an id: umlauts become ae/oe/ue/ss, spaces become
/// `_`, other characters that ids cannot hold are dropped.
pub fn normalize_id(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        match c {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'Ä' => out.push_str("Ae"),
            'Ö' => out.push_str("Oe"),
            'Ü' => out.push_str("Ue"),
            'ß' => out.push_str("ss"),
            ' ' | '\t' => out.push('_'),
            c if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') => out.push(c),
            _ => {}
        }
    }
    if out.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') {
        out.insert(0, '_');
    }
    out
}

fn id_error() -> String {
    tr("Ungültiger Name: Mit Buchstabe oder _ beginnen; nur Buchstaben A–Z, Ziffern, _, - und . verwenden.").into()
}

fn insert_state(machine: &mut StateMachine, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(id_error());
    }
    if machine.states.iter().any(|state| state.id == id) {
        return Err(tr("Diesen Namen gibt es in dieser Maschine schon.").into());
    }
    machine.states.push(State {
        id: id.into(),
        on_enter: vec![],
        overrides: vec![],
        on_exit: vec![],
        announce: None,
    });
    Ok(())
}

fn fresh_state_id(machine: &StateMachine) -> String {
    (1..)
        .map(|n| format!("zustand-{n}"))
        .find(|id| !machine.states.iter().any(|s| &s.id == id))
        .unwrap()
}

/// Rename a state and every reference inside the machine (transitions, start,
/// layout). Errors leave the machine unchanged.
pub fn rename_state(machine: &mut StateMachine, old: &str, new: &str) -> Result<(), String> {
    if old == new {
        return Ok(());
    }
    if !valid_id(new) {
        return Err(id_error());
    }
    if machine.states.iter().any(|s| s.id == new) {
        return Err(tr("Diesen Namen gibt es in dieser Maschine schon.").into());
    }
    let state = machine
        .states
        .iter_mut()
        .find(|s| s.id == old)
        .ok_or(tr("Zustand fehlt"))?;
    state.id = new.into();
    for t in &mut machine.transitions {
        if t.from == old {
            t.from = new.into();
        }
        if t.to == old {
            t.to = new.into();
        }
    }
    if machine.initial == old {
        machine.initial = new.into();
    }
    if let Some(p) = machine.layout.remove(old) {
        machine.layout.insert(new.into(), p);
    }
    Ok(())
}

/// Delete a state with every transition from or to it. The start moves to
/// the first remaining state. Returns how many transitions were removed.
pub fn delete_state(machine: &mut StateMachine, id: &str) -> Result<usize, String> {
    if machine.states.len() <= 1 {
        return Err(tr("Der letzte Zustand kann nicht gelöscht werden – eine Maschine braucht mindestens einen.").into());
    }
    let index = machine
        .states
        .iter()
        .position(|s| s.id == id)
        .ok_or(tr("Zustand fehlt"))?;
    machine.states.remove(index);
    let before = machine.transitions.len();
    machine.transitions.retain(|t| t.from != id && t.to != id);
    machine.layout.remove(id);
    if machine.initial == id {
        machine.initial = machine.states[0].id.clone();
    }
    Ok(before - machine.transitions.len())
}

fn move_transition(machine: &mut StateMachine, selected: &mut Selection, from: usize, to: usize) {
    if from >= machine.transitions.len() || to >= machine.transitions.len() {
        return;
    }
    machine.transitions.swap(from, to);
    if let Selection::Edge(index) = selected {
        if *index == from {
            *index = to;
        } else if *index == to {
            *index = from;
        }
    }
}

fn state_picker(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut String,
    states: &[String],
    any: bool,
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{label}: {}", from_name(value)))
        .show_ui(ui, |ui| {
            if any {
                ui.selectable_value(value, ANY_STATE.into(), tr("von jedem Zustand"))
                    .on_hover_text(tr("Gilt in jedem Zustand außer im Ziel selbst."));
            }
            for state in states {
                ui.selectable_value(value, state.clone(), state);
            }
        });
}

/// Deterministic breadth-first layers, including cycles and disconnected
/// components; any-state transitions do not count as links.
fn auto_layout(machine: &StateMachine) -> Vec<Vec2> {
    use std::collections::{HashMap, VecDeque};
    let indices: HashMap<&str, usize> = machine
        .states
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let mut adjacent = vec![vec![]; machine.states.len()];
    for t in &machine.transitions {
        if let (Some(&a), Some(&b)) = (indices.get(t.from.as_str()), indices.get(t.to.as_str())) {
            adjacent[a].push(b);
        }
    }
    let mut layers = vec![None; machine.states.len()];
    let mut roots: Vec<usize> = indices
        .get(machine.initial.as_str())
        .copied()
        .into_iter()
        .collect();
    roots.extend(0..machine.states.len());
    for root in roots {
        if layers[root].is_some() {
            continue;
        }
        layers[root] = Some(0);
        let mut queue = VecDeque::from([root]);
        while let Some(a) = queue.pop_front() {
            for &b in &adjacent[a] {
                if layers[b].is_none() {
                    layers[b] = Some(layers[a].unwrap() + 1);
                    queue.push_back(b);
                }
            }
        }
    }
    let mut rows = vec![0; machine.states.len().max(1)];
    layers
        .into_iter()
        .map(|layer| {
            let layer = layer.unwrap_or(0);
            let position = Vec2::new(
                40.0 + layer as f32 * 340.0,
                60.0 + rows[layer] as f32 * 140.0,
            );
            rows[layer] += 1;
            position
        })
        .collect()
}

fn new_transition(from: String, to: String) -> Transition {
    Transition {
        from,
        to,
        event: Event {
            name: "click".into(),
            target: None,
        },
        guard: None,
        actions: vec![],
        blend: 0.0,
        after: None,
    }
}

/// Add a click transition between two states by index.
#[cfg(test)]
fn connect(machine: &mut StateMachine, from: usize, to: usize) -> Option<usize> {
    let from = machine.states.get(from)?.id.clone();
    let to = machine.states.get(to)?.id.clone();
    connect_ids(machine, &from, &to)
}

/// Add a click transition by id; `from` may be `"*"` (any state).
fn connect_ids(machine: &mut StateMachine, from: &str, to: &str) -> Option<usize> {
    let known = |id: &str| machine.states.iter().any(|s| s.id == id);
    if !(known(from) || from == ANY_STATE) || !known(to) {
        return None;
    }
    machine
        .transitions
        .push(new_transition(from.into(), to.into()));
    Some(machine.transitions.len() - 1)
}

// ------------------------------------------------------------------ labels

/// Seconds in the UI language's number style: "2 s", "0,5 s" (de/es/fr).
pub fn seconds(value: f64) -> String {
    format!("{} s", decimal(value))
}

/// A short number: at most two decimals, trailing zeros dropped, and a
/// decimal comma for German, Spanish and French.
pub fn decimal(value: f64) -> String {
    let mut text = format!("{:.2}", value);
    while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
        text.pop();
    }
    if text == "-0" {
        text = "0".into();
    }
    if matches!(language(), Lang::De | Lang::Es | Lang::Fr) {
        text = text.replace('.', ",");
    }
    text
}

fn node_name(project: &Project, id: &str) -> String {
    project
        .nodes
        .iter()
        .find(|n| n.id == id)
        .map(|n| {
            if n.name.is_empty() {
                n.id.clone()
            } else {
                n.name.clone()
            }
        })
        .unwrap_or_else(|| id.to_string())
}

/// The plain-language trigger of a transition: "bei Klick auf „Knopf“", "nach 2 s".
pub fn trigger_text(t: &Transition, project: &Project) -> String {
    if let Some(after) = t.after {
        return trf("nach {}", &[seconds(after)]);
    }
    let base = match t.event.name.as_str() {
        "click" => tr("bei Klick").to_string(),
        "dblclick" => tr("bei Doppelklick").to_string(),
        "pointerenter" => tr("wenn die Maus drauf kommt").to_string(),
        "pointerleave" => tr("wenn die Maus weggeht").to_string(),
        "pointerdown" => tr("beim Drücken").to_string(),
        "pointerup" => tr("beim Loslassen").to_string(),
        "pointermove" => tr("bei Mausbewegung").to_string(),
        "keydown" => tr("bei Tastendruck").to_string(),
        "keyup" => tr("beim Loslassen einer Taste").to_string(),
        "wheel" => tr("beim Mausrad").to_string(),
        "clip.end" => tr("wenn ein Clip endet").to_string(),
        other => trf("bei „{}“", &[other.to_string()]),
    };
    match &t.event.target {
        Some(target) if t.event.name == "clip.end" => {
            let clip = project
                .clips
                .iter()
                .find(|c| &c.id == target)
                .map(|c| if c.name.is_empty() { &c.id } else { &c.name })
                .unwrap_or(target);
            trf("wenn „{}“ endet", std::slice::from_ref(clip))
        }
        Some(target) => trf("{} auf „{}“", &[base, node_name(project, target)]),
        None => base,
    }
}

fn json_scalar(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Bool(true) => tr("ja").into(),
        serde_json::Value::Bool(false) => tr("nein").into(),
        serde_json::Value::Number(n) => n.as_f64().map(decimal).unwrap_or_else(|| n.to_string()),
        serde_json::Value::String(s) => format!("„{s}“"),
        serde_json::Value::Null => tr("leer").into(),
        other => other.to_string(),
    }
}

/// "wenn punkte ≥ 3", "wenn offen", "wenn nicht offen".
pub fn guard_text(g: &Guard) -> String {
    let mut parts = vec![];
    match &g.equals {
        Some(serde_json::Value::Bool(true)) => parts.push(g.variable.clone()),
        Some(serde_json::Value::Bool(false)) => {
            parts.push(trf("nicht {}", std::slice::from_ref(&g.variable)))
        }
        Some(value) => parts.push(format!("{} = {}", g.variable, json_scalar(value))),
        None => {}
    }
    for (op, bound) in [(">", g.gt), ("≥", g.gte), ("<", g.lt), ("≤", g.lte)] {
        if let Some(bound) = bound {
            parts.push(format!("{} {op} {}", g.variable, decimal(bound)));
        }
    }
    trf("wenn {}", &[parts.join(tr(" und "))])
}

/// The label drawn on a graph edge, e.g.
/// "bei Klick, wenn punkte ≥ 3 · 0,2 s Überblendung".
pub fn transition_label(t: &Transition, project: &Project) -> String {
    let mut text = trigger_text(t, project);
    if let Some(guard) = &t.guard {
        text.push_str(", ");
        text.push_str(&guard_text(guard));
    }
    if t.blend > 0.0 {
        text.push_str(" · ");
        text.push_str(&trf("{} Überblendung", &[seconds(t.blend)]));
    }
    text
}

/// One line under a state's name: what it changes and runs.
fn state_summary(state: &State) -> String {
    let mut parts = vec![];
    if !state.overrides.is_empty() {
        parts.push(trf("{} Änderungen", &[state.overrides.len().to_string()]));
    }
    let actions = state.on_enter.len() + state.on_exit.len();
    if actions > 0 {
        parts.push(trf("{} Aktionen", &[actions.to_string()]));
    }
    if parts.is_empty() {
        tr("noch leer").into()
    } else {
        parts.join(" · ")
    }
}

#[cfg(test)]
#[path = "state_graph_expansion_tests.rs"]
mod expansion_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Project {
        let mut project = Project::default();
        project.state_machines.push(StateMachine {
            id: "machine".into(),
            initial: "idle".into(),
            states: vec![State {
                id: "idle".into(),
                on_enter: vec![],
                overrides: vec![],
                on_exit: vec![],
                announce: None,
            }],
            transitions: vec![],
            layout: Default::default(),
        });
        project
    }

    #[test]
    fn canonical_validation_and_atomic_rejection() {
        let project = fixture();
        let mut machine = project.state_machines[0].clone();
        for id in ["idle", "bad id", "9bad"] {
            machine.states.push(State {
                id: id.into(),
                on_enter: vec![],
                overrides: vec![],
                on_exit: vec![],
                announce: None,
            });
            assert!(replacement(&project, 0, machine.clone(), &[]).is_err());
            machine.states.pop();
        }
        machine.states.push(State {
            id: "active".into(),
            on_enter: vec![],
            overrides: vec![],
            on_exit: vec![],
            announce: None,
        });
        assert!(replacement(&project, 0, machine.clone(), &[]).is_ok());
        machine
            .transitions
            .push(new_transition("idle".into(), "active".into()));
        machine.transitions[0].event.name = "".into();
        assert!(replacement(&project, 0, machine.clone(), &[]).is_err());
        machine.transitions[0].event.name = "click".into();
        machine.transitions[0].event.target = Some("missing-node".into());
        assert!(replacement(&project, 0, machine.clone(), &[]).is_err());
        machine.transitions[0].event.target = None;
        machine.transitions[0].to = "missing-state".into();
        assert!(replacement(&project, 0, machine.clone(), &[]).is_err());
        assert!(replacement(&project, 99, machine, &[]).is_err());
        assert_eq!(project, fixture());
    }

    #[test]
    fn edits_preserve_advanced_fields_and_order() {
        use splinely_document::Action;
        let mut project = fixture();
        project
            .variables
            .insert("ready".into(), serde_json::json!(true));
        let action = Action::SetVariable {
            name: "ready".into(),
            value: serde_json::json!(false),
        };
        project.state_machines[0].states[0]
            .on_enter
            .push(action.clone());
        let mut t = new_transition("idle".into(), "idle".into());
        t.guard = Some(Guard::equals("ready", serde_json::json!(true)));
        t.actions = vec![action];
        project.state_machines[0].transitions = vec![t.clone(), t.clone()];
        let mut draft = project.state_machines[0].clone();
        draft.transitions[0].event.name = "hover".into();
        let next = replacement(&project, 0, draft.clone(), &[]).unwrap();
        assert_eq!(
            next.state_machines[0].states,
            project.state_machines[0].states
        );
        assert_eq!(next.state_machines[0].transitions[0].guard, t.guard);
        assert_eq!(next.state_machines[0].transitions[0].actions, t.actions);
        assert_eq!(next.state_machines[0].transitions[1], t);
        draft.transitions.remove(0);
        assert_eq!(
            replacement(&next, 0, draft, &[]).unwrap().state_machines[0].transitions,
            vec![t]
        );
    }

    #[test]
    fn bounded_graph_handles_loops_parallel_edges_and_large_machines() {
        let mut project = fixture();
        let machine = &mut project.state_machines[0];
        for i in 0..250 {
            machine.states.push(State {
                id: format!("state-{i}"),
                on_enter: vec![],
                overrides: vec![],
                on_exit: vec![],
                announce: None,
            });
        }
        for i in 0..450 {
            machine.transitions.push(new_transition(
                if i % 5 == 0 { ANY_STATE } else { "idle" }.into(),
                if i % 2 == 0 { "idle" } else { "state-79" }.into(),
            ));
        }
        project.validate().unwrap();
        let original = project.clone();
        let mut graph = StateGraph::default();
        let context = egui::Context::default();
        for _ in 0..2 {
            let _ = context.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    assert!(graph.show(ui, &project, 0).is_none());
                });
            });
        }
        assert_eq!(graph.draft.as_ref().unwrap().states.len(), 251);
        assert_eq!(graph.draft.as_ref().unwrap().transitions.len(), 450);
        assert_eq!(project, original);
    }

    #[test]
    fn headless_ui_and_external_refresh() {
        let project = fixture();
        let mut graph = StateGraph::default();
        let context = egui::Context::default();
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(graph.show(ui, &project, 0).is_none());
            });
        });
        graph.draft.as_mut().unwrap().states.clear();
        let mut next = project.clone();
        next.state_machines[0].id = "other".into();
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                assert!(graph.show(ui, &next, 0).is_none());
                assert_eq!(graph.draft.as_ref(), Some(&next.state_machines[0]));
                assert!(graph.show(ui, &next, 99).is_none());
                assert!(graph.draft.is_none());
            });
        });
    }
}
