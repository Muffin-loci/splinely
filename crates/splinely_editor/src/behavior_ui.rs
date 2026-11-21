//! Behavior-script editor: one text box per script, checked with the same
//! compiler the runtimes use; "Übernehmen" validates the whole project.
use eframe::egui;
use splinely_document::{script::compile, Behavior, Project};
use splinely_editor::i18n::tr;

#[derive(Clone, Default)]
struct Draft {
    /// The project's behaviors the draft started from; an outside change (undo,
    /// JSON apply) resets the draft.
    base: Vec<Behavior>,
    behaviors: Vec<Behavior>,
    message: String,
}

/// Returns a validated replacement project when the user applies the drafts.
pub(super) fn behaviors(ui: &mut egui::Ui, project: &Project) -> Option<Project> {
    let mut result = None;
    ui.collapsing(tr("Verhaltensskripte"), |ui| {
        ui.small(tr("Kleine Regeln (on start / frame / Ereignis) für Browser, native Runtime und Vorschau. Keine Schleifen, kein Netzwerk, kein Dateizugriff; Schrittbudget je Bild."));
        let id = ui.make_persistent_id("behavior_drafts");
        let mut draft = ui
            .ctx()
            .data_mut(|d| d.get_temp::<Draft>(id))
            .filter(|d| d.base == project.behaviors)
            .unwrap_or_else(|| Draft {
                base: project.behaviors.clone(),
                behaviors: project.behaviors.clone(),
                message: String::new(),
            });
        let mut remove = None;
        for (i, b) in draft.behaviors.iter_mut().enumerate() {
            ui.push_id(("behavior", i), |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("ID"));
                    ui.text_edit_singleline(&mut b.id);
                    if ui.small_button(tr("Löschen")).clicked() {
                        remove = Some(i);
                    }
                });
                ui.add(egui::TextEdit::multiline(&mut b.source).code_editor().desired_rows(4));
                if let Err(e) = compile(&b.source) {
                    ui.colored_label(ui.visuals().error_fg_color, e.to_string());
                }
            });
        }
        if let Some(i) = remove {
            draft.behaviors.remove(i);
        }
        ui.horizontal(|ui| {
            if ui.button(tr("Skript hinzufügen")).clicked() {
                let mut n = draft.behaviors.len() + 1;
                while draft.behaviors.iter().any(|b| b.id == format!("behavior-{n}")) {
                    n += 1;
                }
                draft.behaviors.push(Behavior {
                    id: format!("behavior-{n}"),
                    source: "on start {\n}\n".into(),
                });
            }
            if ui.button(tr("Übernehmen")).clicked() {
                let mut candidate = project.clone();
                candidate.behaviors = draft.behaviors.clone();
                match candidate.validate() {
                    Ok(()) => {
                        draft.message.clear();
                        result = Some(candidate);
                    }
                    Err(e) => draft.message = e.to_string(),
                }
            }
            if ui.button(tr("Verwerfen")).clicked() {
                draft.behaviors = project.behaviors.clone();
                draft.message.clear();
            }
        });
        if !draft.message.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &draft.message);
        }
        ui.ctx().data_mut(|d| d.insert_temp(id, draft));
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_and_keeps_the_project_unchanged() {
        let ctx = egui::Context::default();
        let mut p = Project::default();
        p.behaviors.push(Behavior {
            id: "b".into(),
            source: "on start { emit hi; }".into(),
        });
        let mut out = None;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| out = behaviors(ui, &p));
        });
        assert!(out.is_none());
    }
}
