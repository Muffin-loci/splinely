//! Behavior scripts (`project.behaviors`): author, check and dry-run.
use crate::{failure, load, read_bytes, save_project, utf8, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use splinely_document::script::{compile, ScriptEnv, Trigger, SCRIPT_STEPS_PER_RUN};
use splinely_document::Behavior;
use std::collections::BTreeMap;

#[derive(Subcommand)]
pub enum BehaviorCommand {
    /// List behaviors with their rules.
    List { input: String },
    /// Create/replace a behavior from source text or a file (`@PATH`).
    Set {
        input: String,
        #[arg(long)]
        id: String,
        /// Script text, or @path/to/script.sbs.
        #[arg(long)]
        source: String,
        #[arg(long)]
        output: String,
    },
    Remove {
        input: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        output: String,
    },
    /// Compile a script without a project (syntax only), e.g. in an editor or CI.
    Check {
        /// Script text, or @path/to/script.sbs.
        source: String,
    },
    /// Dry-run one trigger and print the actions it would emit (nothing is saved).
    Run {
        input: String,
        #[arg(long)]
        id: String,
        /// start, frame, or EVENT[:TARGET] (e.g. click:button, clip.end:wave).
        #[arg(long)]
        trigger: String,
        #[arg(long, default_value_t = 1.0 / 60.0, value_parser = crate::bones::number)]
        dt: f64,
        #[arg(long, default_value_t = 0.0, value_parser = crate::bones::number)]
        time: f64,
    },
}

fn source_text(source: &str) -> Result<String> {
    match source.strip_prefix('@') {
        Some(path) => Ok(utf8(&read_bytes(path)?, path)?.to_string()),
        None => Ok(source.to_string()),
    }
}

fn trigger(text: &str) -> Trigger {
    match text {
        "start" => Trigger::Start,
        "frame" => Trigger::Frame,
        other => {
            let (name, target) = match other.split_once(':') {
                Some((n, t)) => (n, Some(t.to_string())),
                None => (other, None),
            };
            Trigger::Event {
                name: name.into(),
                target,
            }
        }
    }
}

fn rules(source: &str) -> Value {
    match compile(source) {
        Ok(p) => json!(p
            .rules
            .iter()
            .map(|r| match &r.trigger {
                Trigger::Start => json!("start"),
                Trigger::Frame => json!("frame"),
                Trigger::Event { name, target } => json!({"event":name,"target":target}),
            })
            .collect::<Vec<_>>()),
        Err(e) => json!({"error":e.to_string(),"line":e.line}),
    }
}

pub fn run(command: BehaviorCommand) -> Result<Value> {
    match command {
        BehaviorCommand::List { input } => {
            let project = load(&input)?;
            let list: Vec<Value> = project
                .behaviors
                .iter()
                .map(|b| json!({"id":b.id,"bytes":b.source.len(),"rules":rules(&b.source)}))
                .collect();
            Ok(json!({"ok":true,"behaviors":list}))
        }
        BehaviorCommand::Set {
            input,
            id,
            source,
            output,
        } => {
            let mut project = load(&input)?;
            let source = source_text(&source)?;
            compile(&source).map_err(|e| failure("invalid_script", e))?;
            let behavior = Behavior { id, source };
            match project.behaviors.iter_mut().find(|b| b.id == behavior.id) {
                Some(existing) => *existing = behavior,
                None => project.behaviors.push(behavior),
            }
            save_project(&project, &output)
        }
        BehaviorCommand::Remove { input, id, output } => {
            let mut project = load(&input)?;
            let before = project.behaviors.len();
            project.behaviors.retain(|b| b.id != id);
            if project.behaviors.len() == before {
                return Err(failure("not_found", format!("No behavior {id}")));
            }
            save_project(&project, &output)
        }
        BehaviorCommand::Check { source } => {
            let source = source_text(&source)?;
            compile(&source).map_err(|e| failure("invalid_script", e))?;
            Ok(json!({"ok":true,"rules":rules(&source)}))
        }
        BehaviorCommand::Run {
            input,
            id,
            trigger: t,
            dt,
            time,
        } => {
            let project = load(&input)?;
            let behavior = project
                .behaviors
                .iter()
                .find(|b| b.id == id)
                .ok_or_else(|| failure("not_found", format!("No behavior {id}")))?;
            let program = compile(&behavior.source).map_err(|e| failure("invalid_script", e))?;
            let states: BTreeMap<String, String> = project
                .state_machines
                .iter()
                .map(|m| (m.id.clone(), m.initial.clone()))
                .collect();
            let env = ScriptEnv {
                variables: &project.variables,
                states: &states,
                dt,
                time,
                pointer: None,
            };
            let outcome = program.run(&trigger(&t), &env, SCRIPT_STEPS_PER_RUN);
            Ok(
                json!({"ok":outcome.error.is_none(),"actions":outcome.actions,"steps":outcome.steps,"error":outcome.error}),
            )
        }
    }
}
