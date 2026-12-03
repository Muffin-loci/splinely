//! 0.8: `stateMachine.layout` keeps editor graph positions. It is optional,
//! omitted when empty and ignored by the runtimes.
use serde_json::json;
use splinely_document::*;

fn project() -> Project {
    Project::from_json(
        &json!({
            "stateMachines": [{
                "id": "ampel",
                "initial": "rot",
                "states": [{"id": "rot"}, {"id": "gruen"}],
                "transitions": [
                    {"from": "rot", "to": "gruen", "event": {"name": "click"}},
                    {"from": "*", "to": "rot", "event": {"name": "reset"}}
                ]
            }]
        })
        .to_string(),
    )
    .unwrap()
}

#[test]
fn old_files_load_and_save_without_layout() {
    let p = project();
    assert!(p.state_machines[0].layout.is_empty());
    assert!(!p.to_json().unwrap().contains("\"layout\""));
}

#[test]
fn layout_round_trips_through_json_and_sply() {
    let mut p = project();
    let layout = &mut p.state_machines[0].layout;
    layout.insert("rot".into(), [20.0, 40.5]);
    layout.insert("gruen".into(), [260.25, -12.0]);
    layout.insert(ANY_STATE.into(), [-180.0, 40.0]);
    let text = p.to_json().unwrap();
    assert!(text.contains("\"layout\""));
    let back = Project::from_json(&text).unwrap();
    assert_eq!(back, p);
    let binary = p.to_binary().unwrap();
    assert_eq!(Project::from_binary(&binary).unwrap(), p);
    assert_eq!(Project::from_bytes(&binary).unwrap(), p);
}

#[test]
fn layout_does_not_change_behavior() {
    let plain = project();
    let mut placed = plain.clone();
    placed.state_machines[0]
        .layout
        .insert("gruen".into(), [500.0, 500.0]);
    let event = Event {
        name: "click".into(),
        target: None,
    };
    let mut a = MachineInstance::new(&plain, "ampel").unwrap();
    let mut b = MachineInstance::new(&placed, "ampel").unwrap();
    a.send(&plain, &event).unwrap();
    b.send(&placed, &event).unwrap();
    assert_eq!(a.current_state, b.current_state);
    assert_eq!(a.current_state, "gruen");
}

#[test]
fn layout_is_validated() {
    for (key, pos) in [
        ("missing", [0.0, 0.0]),
        ("rot", [f64::NAN, 0.0]),
        ("rot", [0.0, 2.0e7]),
    ] {
        let mut p = project();
        p.state_machines[0].layout.insert(key.into(), pos);
        assert!(p.validate().is_err(), "{key} {pos:?}");
    }
}
