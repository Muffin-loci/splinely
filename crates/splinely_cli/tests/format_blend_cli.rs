//! CLI: migrate, limits, blend-tree, behavior and native-plugin consent gates.
use serde_json::{json, Value};
use std::process::{Command, Output};

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_splinely-cli"))
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) -> Value {
    let out = invoke(args);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn failure(args: &[&str]) -> Value {
    let out = invoke(args);
    assert!(
        !out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"].clone()
}

#[test]
fn migrate_reports_steps_and_keeps_unknown_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let golden = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../splinely_document/tests/migration_golden"
    );
    let forma = format!("{golden}/forma-0.1-demo.input.json");
    let out = dir.path().join("demo.sply");
    let report = success(&["migrate", &forma, "--output", out.to_str().unwrap()]);
    assert_eq!(report["report"]["applied"][0]["id"], "speech-removed");
    assert!(report["report"]["warnings"][0]
        .as_str()
        .unwrap()
        .contains("forma"));
    success(&["validate", out.to_str().unwrap()]);

    let future = format!("{golden}/future-unknown-fields.input.json");
    let error = failure(&["migrate", &future]);
    assert_eq!(error["code"], "unknown_field");
    assert!(error["hint"].as_str().unwrap().contains("--keep-unknown"));
    let kept = dir.path().join("future.json");
    let report = success(&[
        "migrate",
        &future,
        "--keep-unknown",
        "--output",
        kept.to_str().unwrap(),
    ]);
    assert_eq!(
        report["report"]["preservedUnknown"],
        json!(["/futureTimeline", "/nodes/0/glow"])
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert_eq!(saved["preserved"]["/nodes/0/glow"]["radius"], 4);
    // Report only: nothing written.
    assert_eq!(success(&["migrate", &forma])["saved"], Value::Null);
}

#[test]
fn limits_and_quota_errors() {
    let limits = success(&["limits"]);
    assert_eq!(limits["limits"]["nodes"], 100000);
    assert!(limits["migrationSteps"].as_array().unwrap().len() >= 3);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.json");
    let nodes: Vec<Value> = (0..100_001)
        .map(|i| json!({"id":format!("n{i}"),"kind":{"type":"circle","cx":0,"cy":0,"radius":1}}))
        .collect();
    std::fs::write(&file, serde_json::to_vec(&json!({"nodes":nodes})).unwrap()).unwrap();
    let error = failure(&["validate", file.to_str().unwrap()]);
    assert_eq!(error["code"], "quota_exceeded");
}

#[test]
fn blend_tree_commands_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("trees.json");
    let path = file.to_str().unwrap();
    std::fs::write(
        &file,
        include_str!("../../../runtime/tests/fixtures/blend-trees.json"),
    )
    .unwrap();
    let list = success(&["blend-tree", "list", path]);
    assert_eq!(list["blendTrees"][0]["syncGroups"]["feet"], 1.5);
    let weights = success(&[
        "blend-tree",
        "weights",
        path,
        "--id",
        "loco",
        "--var",
        "speed=1",
        "--var",
        "wave=0",
    ]);
    let leaves = &weights["blendTrees"][0]["leaves"];
    assert_eq!(leaves[0], json!({"clipId":"walk","weight":0.0}));
    assert_eq!(leaves[1], json!({"clipId":"run","weight":1.0}));
    // 1D shortcut and JSON root.
    success(&[
        "blend-tree",
        "remove",
        path,
        "--id",
        "loco",
        "--output",
        path,
    ]);
    success(&[
        "blend-tree",
        "blend1d",
        path,
        "--id",
        "gait",
        "--parameter",
        "pace",
        "--child",
        "walk:0",
        "--child",
        "run:2",
        "--sync",
        "feet",
        "--autoplay",
        "--output",
        path,
    ]);
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["variables"]["pace"], 0);
    assert_eq!(
        saved["blendTrees"][0]["root"]["children"][1]["node"]["syncGroup"],
        "feet"
    );
    success(&[
        "blend-tree",
        "set",
        path,
        "--id",
        "one",
        "--root",
        r#"{"type":"clip","clipId":"wave","speed":2}"#,
        "--output",
        path,
    ]);
    let error = failure(&[
        "blend-tree",
        "set",
        path,
        "--id",
        "bad",
        "--root",
        r#"{"type":"clip","clipId":"wave","wiggle":1}"#,
        "--output",
        path,
    ]);
    assert_eq!(error["code"], "unknown_field");
    let error = failure(&[
        "blend-tree",
        "set",
        path,
        "--id",
        "bad",
        "--root",
        r#"{"type":"clip","clipId":"nope"}"#,
        "--output",
        path,
    ]);
    assert_eq!(error["code"], "validation_error");
    // Evaluate accepts tree playback, weights and phases.
    let context = dir.path().join("ctx.json");
    std::fs::write(
        &context,
        r#"{"trees":[{"treeId":"one","time":0.25}],"treeWeights":{"one":1}}"#,
    )
    .unwrap();
    success(&[
        "evaluate",
        path,
        "--time",
        "0",
        "--context",
        context.to_str().unwrap(),
    ]);
}

#[test]
fn behavior_commands_check_and_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("b.json");
    let path = file.to_str().unwrap();
    std::fs::write(
        &file,
        include_str!("../../../runtime/tests/fixtures/blend-trees.json"),
    )
    .unwrap();
    success(&[
        "behavior",
        "set",
        path,
        "--id",
        "faster",
        "--source",
        "on click(box) { set speed = min(1, speed + 0.5); }",
        "--output",
        path,
    ]);
    let run = success(&[
        "behavior",
        "run",
        path,
        "--id",
        "faster",
        "--trigger",
        "click:box",
    ]);
    assert_eq!(
        run["actions"][0],
        json!({"type":"setVariable","name":"speed","value":1.0})
    );
    let error = failure(&[
        "behavior",
        "set",
        path,
        "--id",
        "x",
        "--source",
        "on start { play ghost; }",
        "--output",
        path,
    ]);
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("unknown clip ghost"));
    let error = failure(&["behavior", "check", "on start { fetch(1); }"]);
    assert_eq!(error["code"], "invalid_script");
    assert_eq!(
        success(&["behavior", "list", path])["behaviors"][0]["rules"][0]["event"],
        "click"
    );
}

#[test]
fn native_plugins_need_explicit_consent_and_a_pin() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store.json");
    let store = store.to_str().unwrap();
    let lib = dir.path().join("lib.so");
    std::fs::write(&lib, b"\x7fELF not really a library").unwrap();
    let lib = lib.to_str().unwrap();
    let info = success(&["native-plugin", "inspect", lib, "--store", store]);
    assert_eq!(info["loaded"], false);
    assert_eq!(info["library"]["format"], "elf");
    let hash = info["library"]["sha256"].as_str().unwrap().to_string();
    assert_eq!(
        failure(&[
            "native-plugin",
            "trust",
            lib,
            "--sha256",
            &hash,
            "--store",
            store
        ])["code"],
        "consent_required"
    );
    let project = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/demo.splinely.json"
    );
    let out = dir.path().join("out.json");
    let out = out.to_str().unwrap();
    assert_eq!(
        failure(&[
            "native-plugin",
            "run",
            lib,
            "--command",
            "echo",
            "--input",
            project,
            "--output",
            out,
            "--store",
            store
        ])["code"],
        "consent_required"
    );
    assert_eq!(
        failure(&[
            "native-plugin",
            "run",
            lib,
            "--command",
            "echo",
            "--input",
            project,
            "--output",
            out,
            "--allow-native-code",
            "--store",
            store
        ])["code"],
        "not_trusted"
    );
    success(&[
        "native-plugin",
        "trust",
        lib,
        "--sha256",
        &hash,
        "--i-understand-native-code",
        "--store",
        store,
    ]);
    assert_eq!(
        success(&["native-plugin", "list", "--store", store])["plugins"][0]["sha256"],
        hash
    );
    // Pinned but not a real library: loading fails cleanly, nothing is written.
    assert_eq!(
        failure(&[
            "native-plugin",
            "run",
            lib,
            "--command",
            "echo",
            "--input",
            project,
            "--output",
            out,
            "--allow-native-code",
            "--store",
            store
        ])["code"],
        "load_error"
    );
    assert!(!std::path::Path::new(out).exists());
    assert_eq!(
        success(&[
            "native-plugin",
            "revoke",
            "--sha256",
            &hash,
            "--store",
            store
        ])["removed"],
        true
    );
}
