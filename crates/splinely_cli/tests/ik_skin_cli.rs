//! CLI: `bone ik …`, `bone skin/weight/paint/weights` and rig-aware arrange.
use serde_json::Value;
use std::process::Command;

fn success(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_splinely-cli"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn error(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_splinely-cli"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    serde_json::from_slice(&output.stderr).unwrap()
}
fn bone<'a>(frame: &'a Value, id: &str) -> &'a Value {
    frame["bones"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == id)
        .unwrap()
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

#[test]
fn ik_pin_add_pose_list_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.json");
    let path = path.to_str().unwrap();
    success(&["rig-demo", "--output", path]);
    let listed = success(&[
        "bone",
        "ik",
        "pin",
        path,
        "--bone",
        "left-shin",
        "--chain",
        "2",
        "--output",
        path,
    ]);
    assert_eq!(listed["ok"], true, "{listed}");
    let list = success(&["bone", "ik", "list", path]);
    let pin = &list["ikConstraints"][0];
    assert_eq!(pin["chain"], serde_json::json!(["left-thigh", "left-shin"]));
    let tip = (f(&pin["tip"][0]), f(&pin["tip"][1]));
    // Moving the pinned leg's target moves the foot; the thigh root stays.
    success(&[
        "bone",
        "update",
        path,
        "--id",
        "left-shin-pin-target",
        "--x",
        &format!("{}", tip.0 + 20.),
        "--output",
        path,
    ]);
    let frame = success(&["evaluate", path, "--time", "0"]);
    let shin = bone(&frame, "left-shin");
    let (s, c) = f(&shin["rotation"]).to_radians().sin_cos();
    let reached = (
        f(&shin["x"]) + c * f(&shin["length"]),
        f(&shin["y"]) + s * f(&shin["length"]),
    );
    assert!(
        (reached.0 - tip.0 - 20.).abs() < 1e-6 && (reached.1 - tip.1).abs() < 1e-6,
        "{reached:?}"
    );
    // A limited, pole-driven arm chain; invalid chains are typed errors.
    success(&[
        "bone",
        "add",
        path,
        "--id",
        "hand-goal",
        "--x",
        "250",
        "--y",
        "200",
        "--length",
        "5",
        "--output",
        path,
    ]);
    success(&[
        "bone",
        "ik",
        "add",
        path,
        "--id",
        "arm",
        "--bone",
        "left-forearm",
        "--chain",
        "2",
        "--target",
        "hand-goal",
        "--bend",
        "negative",
        "--limit",
        "left-forearm:-90:0",
        "--output",
        path,
    ]);
    let response = error(&[
        "bone",
        "ik",
        "add",
        path,
        "--id",
        "bad",
        "--bone",
        "left-forearm",
        "--chain",
        "9",
        "--target",
        "hand-goal",
        "--output",
        path,
    ]);
    assert_eq!(response["error"]["code"], "validation_error");
    success(&[
        "bone", "ik", "remove", path, "--id", "arm", "--output", path,
    ]);
    assert_eq!(
        success(&["bone", "ik", "list", path])["ikConstraints"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Baking a pose writes base rotations; the runtime constraint is not needed.
    let rest = |p: &str| -> Value {
        let saved: Value = serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap();
        saved["bones"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["id"] == "right-arm")
            .unwrap()["rotation"]
            .clone()
    };
    let before = rest(path);
    success(&[
        "bone",
        "ik",
        "pose",
        path,
        "--bone",
        "right-forearm",
        "--chain",
        "2",
        "--x",
        "260",
        "--y",
        "120",
        "--output",
        path,
    ]);
    assert_ne!(rest(path), before);
}

#[test]
fn skin_weights_paint_and_whole_rig_moves() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rig.json");
    let path = path.to_str().unwrap();
    success(&["rig-demo", "--output", path]);
    // Replace the rigid leg shapes by one skinned path over thigh and shin.
    success(&[
        "bone",
        "skin",
        path,
        "--node",
        "left-thigh-shape",
        "--bones",
        "left-thigh,left-shin",
        "--output",
        path,
    ]);
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let node = saved["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "left-thigh-shape")
        .unwrap();
    assert!(node["boneId"].is_null() && node["skin"]["bones"].as_array().unwrap().len() == 2);
    let weights = success(&["bone", "weights", path, "--node", "left-thigh-shape"]);
    assert!(weights["points"].as_array().unwrap().len() >= 4);
    success(&[
        "bone",
        "weight",
        path,
        "--node",
        "left-thigh-shape",
        "--point",
        "0",
        "--bone",
        "left-shin",
        "--weight",
        "0.5",
        "--output",
        path,
    ]);
    let painted = success(&[
        "bone",
        "paint",
        path,
        "--node",
        "left-thigh-shape",
        "--bone",
        "left-shin",
        "--x",
        "320",
        "--y",
        "245",
        "--radius",
        "40",
        "--amount",
        "-0.2",
        "--output",
        path,
    ]);
    assert!(painted["pointsPainted"].as_u64().unwrap() >= 1, "{painted}");
    let error = error(&[
        "bone",
        "weight",
        path,
        "--node",
        "left-thigh-shape",
        "--point",
        "0",
        "--bone",
        "left-shin",
        "--weight",
        "3",
        "--output",
        path,
    ]);
    assert_eq!(error["error"]["code"], "validation_error");
    // Moving every shape moves the rig: bones shift, bound transforms stay.
    let before = success(&["evaluate", path, "--time", "0.5"]);
    let ids: Vec<String> = saved["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_string())
        .collect();
    success(&[
        "arrange",
        "move",
        path,
        "--nodes",
        &ids.join(","),
        "--dx",
        "40",
        "--output",
        path,
    ]);
    let after = success(&["evaluate", path, "--time", "0.5"]);
    for (a, b) in before["bones"]
        .as_array()
        .unwrap()
        .iter()
        .zip(after["bones"].as_array().unwrap())
    {
        assert!((f(&b["x"]) - f(&a["x"]) - 40.).abs() < 1e-6, "{a} {b}");
    }
    for (a, b) in before["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .zip(after["nodes"].as_array().unwrap())
    {
        let (ta, tb) = (&a["transform"], &b["transform"]);
        assert!(
            (f(&tb["x"]) - f(&ta["x"]) - 40.).abs() < 1e-6 || a["id"] == "left-thigh-shape",
            "{}",
            a["id"]
        );
    }
    success(&[
        "bone",
        "unskin",
        path,
        "--node",
        "left-thigh-shape",
        "--output",
        path,
    ]);
}
