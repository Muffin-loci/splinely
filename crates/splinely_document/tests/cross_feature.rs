//! Features from separate branches working together: a skinned strip on a
//! 3-bone IK leg, inside a group clipped by a matte, whose IK target is
//! driven by a blend tree. The project is written as an older Splinely file,
//! migrated, checked against the quota table, and its frames are stored in
//! `runtime/tests/fixtures/cross-feature.json`, which
//! `runtime/tests/cross-feature.test.cjs` replays in the browser runtime.
//! Set `SPLINELY_UPDATE_FIXTURES=1` to rewrite the fixture.
use serde_json::{json, Value};
use splinely_document::migration::{migrate_value, MigrateOptions};
use splinely_document::*;
use std::collections::BTreeMap;

fn project() -> Project {
    // Nodes are added below (the matte needs its member), so parse unvalidated.
    let mut p: Project = serde_json::from_value(json!({
        "schemaVersion": 1,
        "name": "Cross-feature fixture",
        "width": 400, "height": 400,
        "bones": [
            {"id": "hip", "x": 200, "y": 150, "rotation": 80, "length": 70},
            {"id": "knee", "parentId": "hip", "x": 0, "y": 0, "rotation": -20, "length": 70},
            {"id": "foot", "parentId": "knee", "x": 0, "y": 0, "rotation": 0, "length": 25},
            {"id": "goal", "x": 260, "y": 290, "rotation": 0, "length": 10}
        ],
        "groups": [{"id": "body", "name": "Body", "effects": {"clip": "frame", "opacity": 0.9}}],
        "mattes": [{"id": "frame", "kind": "clip", "nodes": ["window"]}],
        "ikConstraints": [{"id": "leg", "bone": "foot", "chain": 3, "target": "goal",
            "limits": [{"bone": "knee", "min": -120, "max": 0}]}],
        "variables": {"reach": 0.25},
        "clips": [
            {"id": "near", "duration": 1, "tracks": [
                {"nodeId": "goal", "property": "x", "keyframes": [
                    {"time": 0, "value": {"type": "number", "value": 230}},
                    {"time": 1, "value": {"type": "number", "value": 180}}]},
                {"nodeId": "goal", "property": "y", "keyframes": [
                    {"time": 0, "value": {"type": "number", "value": 280}}]}]},
            {"id": "far", "duration": 1, "tracks": [
                {"nodeId": "goal", "property": "x", "keyframes": [
                    {"time": 0, "value": {"type": "number", "value": 300}},
                    {"time": 1, "value": {"type": "number", "value": 330}}]},
                {"nodeId": "goal", "property": "y", "keyframes": [
                    {"time": 0, "value": {"type": "number", "value": 250}}]}]}
        ],
        "blendTrees": [{"id": "reach", "autoplay": true, "root": {"type": "blend1d", "parameter": "reach",
            "children": [
                {"position": 0, "node": {"type": "clip", "clipId": "near"}},
                {"position": 1, "node": {"type": "clip", "clipId": "far"}}]}}]
    }))
    .unwrap();
    let mut strip = Node::rect("strip", 195., 150., 10., 140.);
    strip.group = Some("body".into());
    p.nodes = vec![strip, Node::rect("window", 100., 100., 220., 260.)];
    p.skin_node(
        "strip",
        &["hip".into(), "knee".into()],
        SKIN_DEFAULT_FALLOFF,
    )
    .unwrap();
    p
}

/// The same document as a Splinely 0.2-era file: empty speech cues and
/// members written with their default values.
fn older_file(p: &Project) -> Value {
    let mut v = serde_json::to_value(p).unwrap();
    let root = v.as_object_mut().unwrap();
    root.insert("speechCues".into(), json!([]));
    root.insert("followers".into(), json!([]));
    root.insert("guides".into(), json!([]));
    for n in root["nodes"].as_array_mut().unwrap() {
        n.as_object_mut()
            .unwrap()
            .insert("motionPath".into(), Value::Null);
    }
    v
}

#[test]
fn migrated_rig_with_ik_skin_matte_and_blend_tree_matches_the_fixture() {
    let current = project();
    let (migrated, report) =
        migrate_value(older_file(&current), MigrateOptions::default()).unwrap();
    assert!(!report.lossy, "{report:?}");
    let applied: Vec<&str> = report.applied.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(applied, ["speech-removed", "explicit-defaults"]);
    assert_eq!(
        serde_json::to_value(&migrated).unwrap(),
        serde_json::to_value(&current).unwrap()
    );
    migrated.validate().unwrap();

    // The clip matte reaches the static SVG on the group.
    let svg = migrated.to_static_svg(0.5).unwrap();
    assert!(svg.contains("clipPath"), "no clipPath in {svg}");

    let index = migrated.eval_index().unwrap();
    let mut expected = vec![];
    for (time, reach) in [(0., 0.25), (0.5, 0.), (0.5, 0.6), (1., 1.)] {
        let variables: BTreeMap<String, Value> =
            [("reach".to_string(), json!(reach))].into_iter().collect();
        let ctx = EvaluationContext {
            variables,
            ..Default::default()
        };
        let (nodes, poses) = migrated.evaluate_frame(&index, time, &ctx).unwrap();
        let strip = nodes.iter().find(|n| n.id == "strip").unwrap();
        let NodeKind::Path { d, .. } = &strip.kind else {
            panic!("skinned strip must be a path")
        };
        // The blend tree moves the target; the leg follows it.
        let goal = poses.iter().find(|b| b.id == "goal").unwrap();
        let blend = |a: f64, b: f64| a * (1. - reach) + b * reach;
        assert!((goal.x - blend(230. - 50. * time, 300. + 30. * time)).abs() < 1e-9);
        assert!((goal.y - blend(280., 250.)).abs() < 1e-9);
        expected.push(json!({
            "time": time, "reach": reach,
            "bones": poses.iter().map(|b| json!([b.id, b.x, b.y, b.rotation])).collect::<Vec<_>>(),
            "d": d,
        }));
    }
    // Different blend weights give different skinned shapes.
    assert_ne!(expected[1]["d"], expected[3]["d"]);

    let fixture = json!({
        "project": serde_json::to_value(&current).unwrap(),
        "older": older_file(&current),
        "expected": expected,
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../runtime/tests/fixtures/cross-feature.json"
    );
    let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
    if std::env::var_os("SPLINELY_UPDATE_FIXTURES").is_some()
        || !std::path::Path::new(path).exists()
    {
        std::fs::write(path, &text).unwrap();
    }
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        stored, fixture,
        "run with SPLINELY_UPDATE_FIXTURES=1 to refresh {path}"
    );
}

#[test]
fn the_combined_rig_is_bounded_by_the_quota_table() {
    let mut p = project();
    p.validate().unwrap();
    p.ik_constraints[0].chain = LIMITS.ik_chain as u32 + 1;
    let e = p.validate().unwrap_err().0;
    assert!(e.contains("resource quota exceeded: ikChain"), "{e}");

    let mut p = project();
    p.mattes[0].nodes = vec!["window".into(); LIMITS.matte_members + 1];
    let e = p.validate().unwrap_err().0;
    assert!(e.contains("resource quota exceeded: matteMembers"), "{e}");

    let mut p = project();
    let skin = p.nodes[0].skin.as_mut().unwrap();
    let bone = skin.bones[0].clone();
    skin.bones = vec![bone; LIMITS.skin_bones + 1];
    let e = p.validate().unwrap_err().0;
    assert!(e.contains("resource quota exceeded: skinBones"), "{e}");
}
