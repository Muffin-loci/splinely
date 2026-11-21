//! The native runtime evaluates IK chains and skins like the core and the
//! browser runtime (shared fixture `runtime/tests/fixtures/ik-skin.json`).
use splinely_document::*;
use splinely_runtime::*;

#[test]
fn native_runtime_matches_the_shared_ik_and_skin_fixture() {
    let text = include_str!("../../../runtime/tests/fixtures/ik-skin.json");
    let fixture: serde_json::Value = serde_json::from_str(text).unwrap();
    let project = Project::from_json(&fixture["project"].to_string()).unwrap();
    let mut runtime = Runtime::new(project).unwrap();
    for expected in fixture["expected"].as_array().unwrap() {
        runtime.execute(Request::ClearOverrides).unwrap();
        for set in expected["set"].as_array().unwrap() {
            let property: Property = serde_json::from_value(set[1].clone()).unwrap();
            runtime
                .execute(Request::Action {
                    action: Action::SetProperty {
                        node_id: set[0].as_str().unwrap().into(),
                        property,
                        value: AnimValue::Number(set[2].as_f64().unwrap()),
                    },
                })
                .unwrap();
        }
        let frame = runtime.evaluate().unwrap();
        for b in expected["bones"].as_array().unwrap() {
            let pose = frame
                .bones
                .iter()
                .find(|p| p.id == b[0].as_str().unwrap())
                .unwrap();
            assert!((pose.x - b[1].as_f64().unwrap()).abs() < 1e-9);
            assert!((pose.y - b[2].as_f64().unwrap()).abs() < 1e-9);
            assert!(
                (pose.rotation - b[3].as_f64().unwrap()).abs() < 1e-9,
                "{}",
                pose.id
            );
        }
        let NodeKind::Path { d, .. } = &frame.nodes[0].kind else {
            panic!()
        };
        assert_eq!(d, expected["d"].as_str().unwrap());
    }
}
