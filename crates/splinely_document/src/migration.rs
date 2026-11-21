//! Versioned project migrations: every historical format change is one pure
//! step function (`Value` in, `Value` out, plus a change log), registered in
//! order. Loading runs the steps silently; `splinely-cli migrate` runs them
//! with a report and can keep unknown fields instead of failing.
//!
//! Two kinds of steps exist:
//! * **revision steps** inside `schemaVersion` 1: the schema grew additively
//!   and lost features (speech in 0.3). Files carry no revision number, so each
//!   step detects its own input (`detect`) and must be idempotent.
//! * **schema steps** `N → N+1` for a future `schemaVersion` bump: chained from
//!   the file's version up to `SCHEMA_VERSION`. There are none yet; the engine
//!   and its tests use a synthetic chain so the path is exercised.
//!
//! Golden files live in `crates/splinely_document/tests/migrations/`.
use crate::*;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Historical format revisions (within schema 1), oldest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Revision {
    /// Forma 0.1 (before the rename): speech cues, `forma` script global.
    Forma01,
    /// Splinely 0.2: speech cues and `speak` actions.
    Splinely02,
    /// Splinely 0.3 – 0.5: no speech; strict optional fields.
    Splinely03,
    /// Splinely 0.6: blend trees, behaviors, `preserved`.
    Current,
}
impl Revision {
    pub fn label(self) -> &'static str {
        match self {
            Revision::Forma01 => "Forma 0.1 (forma script global)",
            Revision::Splinely02 => "Splinely 0.2 or older (speech)",
            Revision::Splinely03 => "Splinely 0.3-0.5",
            Revision::Current => "Splinely 0.6 (current)",
        }
    }
}

/// One entry of a step's change log.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// JSON pointer of the changed member.
    pub path: String,
    pub what: String,
    /// True when data was removed (and not kept in `preserved`).
    pub lossy: bool,
}

/// Mutable context a step may use: whether to keep removed data, and where.
#[derive(Default)]
pub struct StepContext {
    pub keep_unknown: bool,
    pub preserved: BTreeMap<String, Value>,
    pub warnings: Vec<String>,
}
impl StepContext {
    /// Remove-or-keep: the value is kept under `path` when `keep_unknown`.
    fn retire(&mut self, path: String, value: Value, what: &str, log: &mut Vec<Change>) {
        let lossy = !self.keep_unknown;
        if self.keep_unknown {
            self.preserved.insert(path.clone(), value);
        }
        log.push(Change {
            path,
            what: what.into(),
            lossy,
        });
    }
}

pub type StepFn = fn(Value, &mut StepContext) -> (Value, Vec<Change>);

/// A revision step (see module docs).
pub struct Step {
    pub id: &'static str,
    /// Splinely version that made the change.
    pub since: &'static str,
    /// Oldest revision this step repairs.
    pub repairs: Revision,
    pub description: &'static str,
    pub detect: fn(&Value) -> bool,
    pub apply: StepFn,
}

/// A schema-version step `from → from + 1`.
pub struct SchemaStep {
    pub from: u64,
    pub description: &'static str,
    pub apply: StepFn,
}

/// The production registry, in application order.
pub const STEPS: &[Step] = &[
    Step {
        id: "forma-script-global",
        since: "0.2.0",
        repairs: Revision::Forma01,
        description: "Forma was renamed to Splinely; customJs that uses the `forma` global must be updated by hand (code is never rewritten)",
        detect: uses_forma_global,
        apply: warn_forma_global,
    },
    Step {
        id: "speech-removed",
        since: "0.3.0",
        repairs: Revision::Splinely02,
        description: "speech was removed: drop speechCues and speak actions",
        detect: has_speech,
        apply: drop_speech,
    },
    Step {
        id: "explicit-defaults",
        since: "0.5.0",
        repairs: Revision::Splinely03,
        description: "optional members written with their default value are omitted",
        detect: has_explicit_defaults,
        apply: drop_explicit_defaults,
    },
];

/// Schema-version chain; empty while `SCHEMA_VERSION` is 1.
pub const SCHEMA_STEPS: &[SchemaStep] = &[];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedStep {
    pub id: String,
    pub since: String,
    pub description: String,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationReport {
    pub from_schema_version: u64,
    pub to_schema_version: u64,
    /// Oldest revision whose markers were found.
    pub detected_revision: Revision,
    pub detected_label: String,
    pub applied: Vec<AppliedStep>,
    /// JSON pointers of unknown members kept in `preserved` (`--keep-unknown`).
    pub preserved_unknown: Vec<String>,
    pub warnings: Vec<String>,
    /// True when any change removed data that is not in `preserved`.
    pub lossy: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MigrateOptions {
    /// Keep unknown members (and retired data) in `Project::preserved`
    /// instead of failing / dropping. Kept data is inert: never rendered,
    /// executed or validated beyond its size.
    pub keep_unknown: bool,
}

/// Limits for `Project::preserved`.
pub const MAX_PRESERVED_ENTRIES: usize = 256;
pub const MAX_PRESERVED_BYTES: usize = 1024 * 1024;
pub const MAX_PRESERVED_DEPTH: usize = 32;

fn fail(code: &'static str, message: impl Into<String>) -> StrictLoadError {
    StrictLoadError {
        code,
        message: message.into(),
    }
}

/// Run the schema chain and every detected revision step. Pure: the input is
/// consumed and a new value returned with the report.
pub fn run_steps(
    value: Value,
    steps: &[Step],
    schema_steps: &[SchemaStep],
    target_schema: u64,
    options: MigrateOptions,
) -> Result<(Value, MigrationReport, BTreeMap<String, Value>), StrictLoadError> {
    let mut value = value;
    if !value.is_object() {
        return Err(fail("invalid_project", "Project must be a JSON object"));
    }
    let from = match value.get("schemaVersion") {
        None => target_schema,
        Some(v) => v.as_u64().ok_or_else(|| {
            fail(
                "invalid_project",
                "schemaVersion must be a nonnegative integer",
            )
        })?,
    };
    if from > target_schema {
        return Err(fail(
            "unsupported_schema",
            format!(
                "schemaVersion {from} is newer than this Splinely ({}, schema {target_schema}); update Splinely",
                env!("CARGO_PKG_VERSION")
            ),
        ));
    }
    let mut ctx = StepContext {
        keep_unknown: options.keep_unknown,
        ..Default::default()
    };
    let mut applied = vec![];
    let mut version = from;
    while version < target_schema {
        let step = schema_steps
            .iter()
            .find(|s| s.from == version)
            .ok_or_else(|| {
                fail(
                    "unsupported_schema",
                    format!("no migration from schemaVersion {version}"),
                )
            })?;
        let (next, changes) = (step.apply)(value, &mut ctx);
        value = next;
        version += 1;
        if let Some(root) = value.as_object_mut() {
            root.insert("schemaVersion".into(), Value::from(version));
        }
        applied.push(AppliedStep {
            id: format!("schema-{}-to-{}", version - 1, version),
            since: String::new(),
            description: step.description.into(),
            changes,
        });
    }
    let mut detected = Revision::Current;
    for step in steps {
        if !(step.detect)(&value) {
            continue;
        }
        detected = detected.min(step.repairs);
        let (next, changes) = (step.apply)(value, &mut ctx);
        value = next;
        // Warning-only steps (no changes) appear in `warnings`, not `applied`,
        // so a migrated file migrates again to an empty report.
        if changes.is_empty() {
            continue;
        }
        applied.push(AppliedStep {
            id: step.id.into(),
            since: step.since.into(),
            description: step.description.into(),
            changes,
        });
    }
    let lossy = applied.iter().flat_map(|s| &s.changes).any(|c| c.lossy);
    let report = MigrationReport {
        from_schema_version: from,
        to_schema_version: target_schema,
        detected_revision: detected,
        detected_label: detected.label().into(),
        applied,
        preserved_unknown: vec![],
        warnings: ctx.warnings,
        lossy,
    };
    Ok((value, report, ctx.preserved))
}

/// Normal loading: the production steps without a report, no unknown members kept.
pub(crate) fn normalize(value: &mut Value) {
    let input = std::mem::take(value);
    let mut ctx = StepContext::default();
    let mut current = input;
    for step in STEPS {
        if (step.detect)(&current) {
            current = (step.apply)(current, &mut ctx).0;
        }
    }
    *value = current;
}

/// Migrate a project value of any supported older revision to the current
/// model, with a report. With `keep_unknown`, unknown members are moved into
/// `preserved` (JSON pointer → value) instead of failing.
pub fn migrate_value(
    value: Value,
    options: MigrateOptions,
) -> Result<(Project, MigrationReport), StrictLoadError> {
    if crate::limits::json_depth(&value) > crate::limits::LIMITS.nesting_depth {
        return Err(fail("quota_exceeded", "project nesting is too deep"));
    }
    let (mut value, mut report, retired) =
        run_steps(value, STEPS, SCHEMA_STEPS, SCHEMA_VERSION as u64, options)?;
    let mut preserved: BTreeMap<String, Value> = match value
        .as_object_mut()
        .and_then(|root| root.remove("preserved"))
    {
        None => BTreeMap::new(),
        Some(Value::Object(map)) => map.into_iter().collect(),
        Some(_) => return Err(fail("invalid_project", "preserved must be an object")),
    };
    preserved.extend(retired);
    if options.keep_unknown {
        let canonical = serde_json::to_value(
            <Project as serde::Deserialize>::deserialize(&value)
                .map_err(|e| fail("invalid_project", e.to_string()))?,
        )
        .map_err(|e| fail("serialization_error", e.to_string()))?;
        let mut unknown = vec![];
        collect_unknown(&value, &canonical, String::new(), &mut unknown);
        for (path, _) in &unknown {
            if let Some(v) = take_pointer(&mut value, path) {
                report.preserved_unknown.push(path.clone());
                preserved.insert(path.clone(), v);
            }
        }
    }
    if !preserved.is_empty() {
        value.as_object_mut().expect("checked object").insert(
            "preserved".into(),
            Value::Object(preserved.into_iter().collect()),
        );
    }
    let project = Project::from_value_strict(value)?;
    Ok((project, report))
}

/// Members of `input` that the canonical model does not have.
fn collect_unknown(input: &Value, canonical: &Value, path: String, out: &mut Vec<(String, ())>) {
    match (input, canonical) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                let child = format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"));
                match b.get(key) {
                    None => out.push((child, ())),
                    Some(other) => collect_unknown(value, other, child, out),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                collect_unknown(x, y, format!("{path}/{i}"), out);
            }
        }
        _ => {}
    }
}
fn take_pointer(root: &mut Value, pointer: &str) -> Option<Value> {
    let (parent, last) = pointer.rsplit_once('/')?;
    let key = last.replace("~1", "/").replace("~0", "~");
    root.pointer_mut(parent)?.as_object_mut()?.remove(&key)
}

/// Check the inert `preserved` map (called by `validate`).
pub(crate) fn validate_preserved(preserved: &BTreeMap<String, Value>) -> Result<(), DocumentError> {
    if preserved.len() > MAX_PRESERVED_ENTRIES {
        return Err(DocumentError(format!(
            "preserved: at most {MAX_PRESERVED_ENTRIES} entries"
        )));
    }
    let mut bytes = 0;
    for (key, value) in preserved {
        if !key.starts_with('/') || key.len() > 1024 {
            return Err(DocumentError(
                "preserved keys must be JSON pointers of at most 1024 bytes".into(),
            ));
        }
        if crate::limits::json_depth(value) > MAX_PRESERVED_DEPTH {
            return Err(DocumentError("preserved value nested too deeply".into()));
        }
        bytes += key.len() + serde_json::to_string(value).map_or(usize::MAX, |s| s.len());
        if bytes > MAX_PRESERVED_BYTES {
            return Err(DocumentError("preserved data exceeds 1 MiB".into()));
        }
    }
    Ok(())
}

// ------------------------------------------------------------- the steps

fn machines(v: &Value) -> impl Iterator<Item = &Value> {
    v.get("stateMachines")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}
fn is_speak(a: &Value) -> bool {
    a.get("type").and_then(Value::as_str) == Some("speak")
}
fn action_lists(m: &Value) -> Vec<&Vec<Value>> {
    let mut out = vec![];
    for s in m
        .get("states")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for key in ["onEnter", "onExit"] {
            if let Some(a) = s.get(key).and_then(Value::as_array) {
                out.push(a);
            }
        }
    }
    for t in m
        .get("transitions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(a) = t.get("actions").and_then(Value::as_array) {
            out.push(a);
        }
    }
    out
}

fn uses_forma_global(v: &Value) -> bool {
    v.get("customJs")
        .and_then(Value::as_str)
        .is_some_and(|js| js.contains("forma.") || js.contains("FormaRuntime"))
}
fn warn_forma_global(v: Value, ctx: &mut StepContext) -> (Value, Vec<Change>) {
    ctx.warnings.push(
        "customJs uses the Forma 0.1 global `forma`/`FormaRuntime`; the runtime is now `splinely`/`SplinelyRuntime`. Review and update the code by hand before exporting with --trusted-js.".into(),
    );
    (v, vec![])
}

fn has_speech(v: &Value) -> bool {
    v.get("speechCues").is_some()
        || machines(v).any(|m| action_lists(m).into_iter().flatten().any(is_speak))
}
fn drop_speech(mut v: Value, ctx: &mut StepContext) -> (Value, Vec<Change>) {
    let mut log = vec![];
    let Some(root) = v.as_object_mut() else {
        return (v, log);
    };
    if let Some(cues) = root.remove("speechCues") {
        let empty = cues.as_array().is_some_and(Vec::is_empty);
        if empty {
            log.push(Change {
                path: "/speechCues".into(),
                what: "removed empty speechCues".into(),
                lossy: false,
            });
        } else {
            ctx.retire("/speechCues".into(), cues, "removed speechCues", &mut log);
        }
    }
    if let Some(list) = root.get_mut("stateMachines").and_then(Value::as_array_mut) {
        for (mi, m) in list.iter_mut().enumerate() {
            let states = m.get_mut("states").and_then(Value::as_array_mut);
            for (si, s) in states.into_iter().flatten().enumerate() {
                for key in ["onEnter", "onExit"] {
                    let base = format!("/stateMachines/{mi}/states/{si}/{key}");
                    retire_speak(s.get_mut(key), &base, ctx, &mut log);
                }
            }
            let transitions = m.get_mut("transitions").and_then(Value::as_array_mut);
            for (ti, t) in transitions.into_iter().flatten().enumerate() {
                let base = format!("/stateMachines/{mi}/transitions/{ti}/actions");
                retire_speak(t.get_mut("actions"), &base, ctx, &mut log);
            }
        }
    }
    (v, log)
}
fn retire_speak(
    list: Option<&mut Value>,
    base: &str,
    ctx: &mut StepContext,
    log: &mut Vec<Change>,
) {
    let Some(items) = list.and_then(Value::as_array_mut) else {
        return;
    };
    // Paths name the original index so the report points at the source file.
    let old = std::mem::take(items);
    for (i, a) in old.into_iter().enumerate() {
        if is_speak(&a) {
            ctx.retire(format!("{base}/{i}"), a, "removed speak action", log);
        } else {
            items.push(a);
        }
    }
}

type MemberTest = fn(Option<&Value>) -> bool;
fn is_zero(v: Option<&Value>) -> bool {
    v.and_then(Value::as_f64) == Some(0.0)
}
fn is_null(v: Option<&Value>) -> bool {
    v.is_some_and(Value::is_null)
}
fn is_empty_array(v: Option<&Value>) -> bool {
    v.and_then(Value::as_array).is_some_and(Vec::is_empty)
}
const EMPTY_ROOT_LISTS: [&str; 5] = ["followers", "groups", "guides", "blendTrees", "behaviors"];

fn has_explicit_defaults(v: &Value) -> bool {
    let list = |key: &str| v.get(key).and_then(Value::as_array).into_iter().flatten();
    EMPTY_ROOT_LISTS.iter().any(|k| is_empty_array(v.get(*k)))
        || list("followers").any(|f| {
            is_zero(f.get("restAngle")) || is_null(f.get("origin")) || is_null(f.get("when"))
        })
        || list("nodes").any(|n| is_null(n.get("motionPath")))
        || machines(v).any(|m| {
            m.get("states")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|s| is_empty_array(s.get("onExit")))
                || m.get("transitions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|t| is_zero(t.get("blend")) || is_null(t.get("after")))
        })
}
fn drop_explicit_defaults(mut v: Value, _: &mut StepContext) -> (Value, Vec<Change>) {
    let mut log = vec![];
    let mut note = |path: String| {
        log.push(Change {
            path,
            what: "removed member equal to its default".into(),
            lossy: false,
        })
    };
    let Some(root) = v.as_object_mut() else {
        return (v, vec![]);
    };
    for key in EMPTY_ROOT_LISTS {
        if is_empty_array(root.get(key)) {
            root.remove(key);
            note(format!("/{key}"));
        }
    }
    let remove_if = |obj: &mut Map<String, Value>, key: &str, test: fn(Option<&Value>) -> bool| {
        if test(obj.get(key)) {
            obj.remove(key);
            true
        } else {
            false
        }
    };
    if let Some(list) = root.get_mut("followers").and_then(Value::as_array_mut) {
        for (i, f) in list.iter_mut().enumerate() {
            let Some(f) = f.as_object_mut() else { continue };
            let tests: [(&str, MemberTest); 3] = [
                ("restAngle", is_zero),
                ("origin", is_null),
                ("when", is_null),
            ];
            for (key, test) in tests {
                if remove_if(f, key, test) {
                    note(format!("/followers/{i}/{key}"));
                }
            }
        }
    }
    if let Some(list) = root.get_mut("nodes").and_then(Value::as_array_mut) {
        for (i, n) in list.iter_mut().enumerate() {
            if let Some(n) = n.as_object_mut() {
                if remove_if(n, "motionPath", is_null) {
                    note(format!("/nodes/{i}/motionPath"));
                }
            }
        }
    }
    if let Some(list) = root.get_mut("stateMachines").and_then(Value::as_array_mut) {
        for (mi, m) in list.iter_mut().enumerate() {
            let states = m.get_mut("states").and_then(Value::as_array_mut);
            for (si, s) in states.into_iter().flatten().enumerate() {
                if let Some(s) = s.as_object_mut() {
                    if remove_if(s, "onExit", is_empty_array) {
                        note(format!("/stateMachines/{mi}/states/{si}/onExit"));
                    }
                }
            }
            let transitions = m.get_mut("transitions").and_then(Value::as_array_mut);
            for (ti, t) in transitions.into_iter().flatten().enumerate() {
                if let Some(t) = t.as_object_mut() {
                    if remove_if(t, "blend", is_zero) {
                        note(format!("/stateMachines/{mi}/transitions/{ti}/blend"));
                    }
                    if remove_if(t, "after", is_null) {
                        note(format!("/stateMachines/{mi}/transitions/{ti}/after"));
                    }
                }
            }
        }
    }
    (v, log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bump(mut v: Value, _: &mut StepContext) -> (Value, Vec<Change>) {
        let n = v["counter"].as_u64().unwrap_or(0);
        v["counter"] = json!(n + 1);
        (v, vec![])
    }

    #[test]
    fn schema_chain_runs_in_order_and_sets_the_version() {
        let chain = [
            SchemaStep {
                from: 2,
                description: "two to three",
                apply: bump,
            },
            SchemaStep {
                from: 1,
                description: "one to two",
                apply: bump,
            },
        ];
        let (v, report, _) = run_steps(
            json!({"schemaVersion":1}),
            &[],
            &chain,
            3,
            Default::default(),
        )
        .unwrap();
        assert_eq!(v["schemaVersion"], 3);
        assert_eq!(v["counter"], 2);
        let ids: Vec<_> = report.applied.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["schema-1-to-2", "schema-2-to-3"]);
        // A gap in the chain is an error, newer files are refused.
        let err = run_steps(
            json!({"schemaVersion":0}),
            &[],
            &chain,
            3,
            Default::default(),
        )
        .unwrap_err();
        assert_eq!(err.code, "unsupported_schema");
        let err = run_steps(
            json!({"schemaVersion":4}),
            &[],
            &chain,
            3,
            Default::default(),
        )
        .unwrap_err();
        assert!(err.message.contains("newer"));
    }

    #[test]
    fn revision_steps_are_idempotent() {
        let input = json!({"schemaVersion":1,"speechCues":[{"id":"s"}],"followers":[],
            "stateMachines":[{"id":"m","initial":"a","states":[{"id":"a","onEnter":[{"type":"speak","text":"hi"},{"type":"emit","event":{"name":"x"}}],"onExit":[]}],
            "transitions":[{"from":"a","to":"a","event":{"name":"e"},"blend":0,"after":null,"actions":[{"type":"speak"}]}]}]});
        let (once, report, _) =
            run_steps(input.clone(), STEPS, &[], 1, Default::default()).unwrap();
        assert!(report.lossy);
        assert_eq!(report.detected_revision, Revision::Splinely02);
        let (twice, again, _) = run_steps(once.clone(), STEPS, &[], 1, Default::default()).unwrap();
        assert_eq!(once, twice);
        assert!(again.applied.is_empty());
        assert_eq!(again.detected_revision, Revision::Current);
        assert_eq!(
            once["stateMachines"][0]["states"][0]["onEnter"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn keep_unknown_retires_speech_into_preserved() {
        let input = json!({"speechCues":[{"id":"s","text":"hi"}]});
        let options = MigrateOptions { keep_unknown: true };
        let (_, report, kept) = run_steps(input, STEPS, &[], 1, options).unwrap();
        assert!(!report.lossy);
        assert_eq!(kept["/speechCues"][0]["text"], "hi");
    }
}
