//! Native runtime: blend-tree clocks/phases and behavior scripts.
use serde_json::{json, Value};
use splinely_runtime::{HostAction, Request, Runtime};

const FIXTURE: &str = include_str!("../../../runtime/tests/fixtures/blend-trees.json");

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-4, "{a} != {b}");
}

#[test]
fn ticking_matches_the_stateless_core_expectations() {
    let expected: Value = serde_json::from_str(include_str!(
        "../../../runtime/tests/fixtures/blend-trees.expected.json"
    ))
    .unwrap();
    for case in expected.as_array().unwrap() {
        let mut project: Value = serde_json::from_str(FIXTURE).unwrap();
        for (k, v) in case["variables"].as_object().unwrap() {
            project["variables"][k] = v.clone();
        }
        let mut runtime = Runtime::from_json(&project.to_string()).unwrap();
        let time = case["time"].as_f64().unwrap();
        let steps = (time * 600.0).round() as usize;
        let mut frame = runtime.evaluate().unwrap();
        for _ in 0..steps {
            frame = runtime.tick(time / steps as f64).unwrap().frame;
        }
        for bone in case["bones"].as_array().unwrap() {
            let got = frame.bones.iter().find(|b| b.id == bone["id"]).unwrap();
            near(got.x, bone["x"].as_f64().unwrap());
            near(got.rotation, bone["rotation"].as_f64().unwrap());
        }
        let boxed = frame.nodes.iter().find(|n| n.id == "box").unwrap();
        near(
            boxed.style.opacity,
            case["box"]["opacity"].as_f64().unwrap(),
        );
        near(boxed.transform.x, case["box"]["x"].as_f64().unwrap());
    }
}

#[test]
fn tree_requests_control_playback_and_weight() {
    let mut runtime = Runtime::from_json(FIXTURE).unwrap();
    let root_x = |r: &Runtime| {
        r.evaluate()
            .unwrap()
            .bones
            .iter()
            .find(|b| b.id == "root")
            .unwrap()
            .x
    };
    runtime
        .execute(Request::SeekTree {
            tree_id: "loco".into(),
            time: 0.75,
        })
        .unwrap();
    near(root_x(&runtime), 12.5);
    runtime
        .execute(Request::SetTreeWeight {
            tree_id: "loco".into(),
            weight: 0.5,
        })
        .unwrap();
    near(root_x(&runtime), 6.25);
    runtime
        .execute(Request::FadeTree {
            tree_id: "loco".into(),
            weight: 1.0,
            duration: 1.0,
        })
        .unwrap();
    runtime
        .execute(Request::PauseTree {
            tree_id: "loco".into(),
        })
        .unwrap();
    let frame = runtime.tick(0.5).unwrap().frame;
    near(frame.trees[0].weight, 0.75);
    runtime
        .execute(Request::StopTree {
            tree_id: "loco".into(),
        })
        .unwrap();
    near(root_x(&runtime), 0.0);
    assert!(runtime
        .execute(Request::PlayTree {
            tree_id: "nope".into()
        })
        .is_err());
    // JSON protocol
    let out: Value = serde_json::from_str(
        &runtime
            .request_json(r#"{"type":"playTree","treeId":"loco"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(out["frame"]["trees"][0]["playing"], true);
}

#[test]
fn behaviors_run_on_start_events_and_frames() {
    let mut project: Value = serde_json::from_str(FIXTURE).unwrap();
    project["blendTrees"][0]["autoplay"] = json!(false);
    project["behaviors"] = json!([{"id":"b","source":
        "on start { set speed = 1; } on click(box) { set lean = 0; play walk; emit clicked; } on clicked { set wave = 1; } on frame when wave > 0 { set wave = max(0, wave - dt); }"}]);
    let mut runtime = Runtime::from_json(&project.to_string()).unwrap();
    let frame = runtime.evaluate().unwrap();
    assert_eq!(frame.variables["speed"], json!(1.0));
    let response = runtime
        .event(splinely_document::Event {
            name: "click".into(),
            target: Some("box".into()),
        })
        .unwrap();
    assert_eq!(response.frame.variables["lean"], json!(0.0));
    assert_eq!(response.frame.variables["wave"], json!(1.0));
    assert!(response
        .frame
        .clips
        .iter()
        .any(|c| c.id == "walk" && c.playing));
    let frame = runtime.tick(0.25).unwrap().frame;
    near(frame.variables["wave"].as_f64().unwrap(), 0.75);

    // Script errors are diagnostics, not request failures.
    project["behaviors"] = json!([{"id":"bad","source":"on frame { set speed = 1; set speed = 1 / 0 + speed * \"x\"; }"}]);
    let mut runtime = Runtime::from_json(&project.to_string()).unwrap();
    let response = runtime.tick(0.1).unwrap();
    assert!(response.host_actions.iter().any(
        |a| matches!(a, HostAction::Diagnostic { message } if message.contains("expected a number"))
    ));
}

#[test]
fn many_heavy_scripts_hit_the_frame_budget() {
    let mut project: Value = serde_json::from_str(FIXTURE).unwrap();
    let body = "if wave < -1 { }".repeat(1200);
    project["behaviors"] = json!((0..20)
        .map(|i| json!({"id":format!("s{i}"),"source":format!("on frame {{ {body} }}")}))
        .collect::<Vec<_>>());
    let mut runtime = Runtime::from_json(&project.to_string()).unwrap();
    let response = runtime.tick(0.01).unwrap();
    assert!(response.host_actions.iter().any(
        |a| matches!(a, HostAction::Diagnostic { message } if message.contains("budget per frame"))
    ));
}
