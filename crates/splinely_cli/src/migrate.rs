//! `migrate` (older project files → current model, with a report) and `limits`.
use crate::{failure, project_bytes_value, read_bytes, save_project, Result};
use serde_json::{json, Value};
use splinely_document::migration::{migrate_value, MigrateOptions, STEPS};
use splinely_document::LIMITS;

pub fn run(input: &str, output: Option<&str>, keep_unknown: bool) -> Result<Value> {
    let bytes = read_bytes(input)?;
    let value = project_bytes_value(&bytes, input)?;
    let (project, report) = migrate_value(value, MigrateOptions { keep_unknown })
        .map_err(|e| {
            let f = failure(e.code, e.message);
            if e.code == "unknown_field" {
                f.hint("Re-run with --keep-unknown to keep unknown members in project.preserved (inert data)")
            } else {
                f
            }
        })?;
    let report = serde_json::to_value(report).map_err(|e| failure("serialization_error", e))?;
    let saved = match output {
        Some(path) => save_project(&project, path)?,
        None => json!(null),
    };
    Ok(json!({"ok":true,"report":report,"saved":saved}))
}

/// The registered steps and the quota table, for tools and LLMs.
pub fn describe() -> Value {
    let steps: Vec<Value> = STEPS
        .iter()
        .map(|s| json!({"id":s.id,"since":s.since,"repairs":s.repairs.label(),"description":s.description}))
        .collect();
    json!({"ok":true,"limits":LIMITS,"migrationSteps":steps,
        "scriptLimits":{"stepsPerRun":splinely_document::script::SCRIPT_STEPS_PER_RUN,
            "stepsPerFrame":splinely_document::script::SCRIPT_STEPS_PER_FRAME,
            "nodes":splinely_document::script::SCRIPT_MAX_NODES,
            "depth":splinely_document::script::SCRIPT_MAX_DEPTH,
            "actionsPerRun":splinely_document::script::SCRIPT_MAX_ACTIONS},
        "projectFileBytes":splinely_document::MAX_PROJECT_FILE_BYTES})
}
