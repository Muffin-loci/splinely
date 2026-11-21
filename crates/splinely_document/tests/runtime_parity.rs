//! Expected values the browser runtime tests compare against (generated here
//! from the Rust core with `SPLINELY_UPDATE_GOLDEN=1`, checked otherwise), and
//! the quota table the JavaScript runtime mirrors.
use serde_json::{json, Value};
use splinely_document::script::{compile, ScriptEnv, Trigger, SCRIPT_STEPS_PER_RUN};
use splinely_document::*;
use std::collections::BTreeMap;
use std::path::Path;

fn fixtures() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../runtime/tests/fixtures"
    ))
}

fn golden(name: &str, value: &Value) {
    let path = fixtures().join(name);
    let text = serde_json::to_string_pretty(value).unwrap() + "\n";
    if std::env::var_os("SPLINELY_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, text).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).expect("run with SPLINELY_UPDATE_GOLDEN=1");
    assert_eq!(
        expected, text,
        "{name} is stale; regenerate with SPLINELY_UPDATE_GOLDEN=1"
    );
}

#[test]
fn blend_tree_expected_poses() {
    let project = Project::from_json(include_str!(
        "../../../runtime/tests/fixtures/blend-trees.json"
    ))
    .unwrap();
    let cases = [
        (0.75, json!({})),
        (0.3, json!({"speed": 0.25})),
        (1.1, json!({"speed": 1, "lean": 0.5, "wave": 1})),
        (2.6, json!({"speed": 0, "lean": 0, "wave": 0})),
    ];
    let mut out = vec![];
    for (time, vars) in cases {
        let variables: BTreeMap<String, Value> = serde_json::from_value(vars.clone()).unwrap();
        let ctx = EvaluationContext {
            variables,
            ..Default::default()
        };
        let nodes = project.evaluate_with_context(time, &ctx).unwrap();
        let bones = project.evaluate_bones(time, &ctx).unwrap();
        let boxed = nodes.iter().find(|n| n.id == "box").unwrap();
        out.push(json!({"time":time,"variables":vars,
            "bones":bones.iter().map(|b| json!({"id":b.id,"x":b.x,"y":b.y,"rotation":b.rotation})).collect::<Vec<_>>(),
            "box":{"x":boxed.transform.x,"y":boxed.transform.y,"opacity":boxed.style.opacity}}));
    }
    golden("blend-trees.expected.json", &json!(out));
}

fn trigger(text: &str) -> Trigger {
    match text {
        "start" => Trigger::Start,
        "frame" => Trigger::Frame,
        other => {
            let (name, target) = other
                .split_once(':')
                .map_or((other, None), |(n, t)| (n, Some(t.to_string())));
            Trigger::Event {
                name: name.into(),
                target,
            }
        }
    }
}

#[test]
fn behavior_expected_outcomes() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../runtime/tests/fixtures/behaviors.cases.json"
    ))
    .unwrap();
    let variables: BTreeMap<String, Value> =
        serde_json::from_value(cases["variables"].clone()).unwrap();
    let states: BTreeMap<String, String> = serde_json::from_value(cases["states"].clone()).unwrap();
    let mut out = vec![];
    for case in cases["cases"].as_array().unwrap() {
        let source = case["source"].as_str().unwrap();
        let result = match compile(source) {
            Err(e) => json!({"name":case["name"],"compileError":e.to_string()}),
            Ok(program) => {
                let env = ScriptEnv {
                    variables: &variables,
                    states: &states,
                    dt: case["dt"].as_f64().unwrap_or(1.0 / 60.0),
                    time: 2.0,
                    pointer: None,
                };
                let budget = case["budget"]
                    .as_u64()
                    .map_or(SCRIPT_STEPS_PER_RUN, |b| b as u32);
                let outcome =
                    program.run(&trigger(case["trigger"].as_str().unwrap()), &env, budget);
                json!({"name":case["name"],"actions":outcome.actions,"steps":outcome.steps,"error":outcome.error})
            }
        };
        out.push(result);
    }
    golden("behaviors.expected.json", &json!(out));
}

#[test]
fn javascript_limits_mirror_the_rust_table() {
    let js = include_str!("../../../runtime/src/splinely.js");
    let start = js.find("const LIMITS={").expect("LIMITS in splinely.js") + "const LIMITS=".len();
    let end = start + js[start..].find("};").unwrap() + 1;
    let text = js[start..end].replace(|c: char| c.is_whitespace(), "");
    // {key:number,...} → JSON
    let quoted = regex_free_quote(&text);
    let mirrored: BTreeMap<String, u64> = serde_json::from_str(&quoted).unwrap();
    let rust = serde_json::to_value(LIMITS).unwrap();
    assert!(mirrored.len() >= 20);
    for (key, value) in mirrored {
        assert_eq!(
            rust[&key],
            json!(value),
            "LIMITS.{key} differs between Rust and JavaScript"
        );
    }
}

fn regex_free_quote(text: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars() {
        if c.is_ascii_alphabetic() {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            out.push('"');
            out.push_str(&word);
            out.push('"');
            word.clear();
        }
        out.push(c);
    }
    out
}
