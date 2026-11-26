//! Native runtime: parameter springs, any-state transitions with comparison
//! guards, variable.change on setVariable, interrupted crossfades.
use serde_json::json;
use splinely_document::*;
use splinely_runtime::*;

fn bar() -> Runtime {
    Runtime::from_json(include_str!(
        "../../splinely_document/tests/fixtures/parameter-bar.json"
    ))
    .unwrap()
}
fn set(r: &mut Runtime, value: f64) -> Response {
    r.execute(Request::Action {
        action: Action::SetVariable {
            name: "wert".into(),
            value: json!(value),
        },
    })
    .unwrap()
}
fn scale_y(f: &Frame) -> f64 {
    f.nodes
        .iter()
        .find(|n| n.id == "balken")
        .unwrap()
        .transform
        .scale_y
}

#[test]
fn springs_follow_the_variable_identically_under_segmented_ticks() {
    let (mut a, mut b) = (bar(), bar());
    set(&mut a, 82.0);
    set(&mut b, 82.0);
    let fa = a.tick(0.2).unwrap().frame;
    let mut fb = None;
    for _ in 0..20 {
        fb = Some(b.tick(0.01).unwrap().frame);
    }
    let fb = fb.unwrap();
    assert!((scale_y(&fa) - scale_y(&fb)).abs() < 1e-9);
    assert!(scale_y(&fa) > 0.3 && scale_y(&fa) < 0.82);
    assert!((fa.parameters["balken_wert"] - fb.parameters["balken_wert"]).abs() < 1e-9);
    assert!(a.settling());
    a.tick(2.0).unwrap();
    assert!(!a.settling());
    assert!((scale_y(&a.evaluate().unwrap()) - 0.82).abs() < 1e-9);
}

#[test]
fn retargeting_mid_motion_never_jumps() {
    let mut r = bar();
    set(&mut r, 37.0);
    r.tick(2.0).unwrap();
    set(&mut r, 82.0);
    let mut last = scale_y(&r.evaluate().unwrap());
    assert!(
        (last - 0.37).abs() < 1e-9,
        "a new value starts from the current height"
    );
    for i in 0..60 {
        if i == 10 {
            let before = scale_y(&r.evaluate().unwrap());
            let after = scale_y(&set(&mut r, 20.0).frame);
            assert!((before - after).abs() < 1e-12);
        }
        let now = scale_y(&r.tick(1.0 / 60.0).unwrap().frame);
        assert!((now - last).abs() < 0.08, "step {i}: {last} -> {now}");
        last = now;
    }
    assert!((last - 0.20).abs() < 0.01);
}

#[test]
fn guarded_any_state_transitions_react_to_set_variable() {
    let mut r = bar();
    assert_eq!(r.evaluate().unwrap().states["farbe"], "low");
    let f = set(&mut r, 80.0).frame;
    assert_eq!(f.states["farbe"], "high");
    let f = set(&mut r, 60.0).frame;
    assert_eq!(f.states["farbe"], "high");
    let f = set(&mut r, 10.0).frame;
    assert_eq!(f.states["farbe"], "low");
}

#[test]
fn an_interrupted_crossfade_continues_from_the_pose_on_screen() {
    let mut r = bar();
    set(&mut r, 80.0);
    r.tick(0.1).unwrap();
    let dot = |f: &Frame| f.nodes.iter().find(|n| n.id == "dot").unwrap().style.fill;
    let before = dot(&r.evaluate().unwrap());
    let after = dot(&set(&mut r, 10.0).frame);
    assert!((before.g - after.g).abs() < 1e-9 && (before.r - after.r).abs() < 1e-9);
    r.tick(1.0).unwrap();
    let end = dot(&r.evaluate().unwrap());
    assert!((end.r - 0.9).abs() < 1e-9);
}

/// The browser runtime replays the same script (runtime/tests/parameters.test.cjs)
/// and compares against these values. `SPLINELY_WRITE_FIXTURES=1` rewrites them.
#[test]
fn browser_parity_fixture() {
    let mut r = bar();
    let mut rows = vec![];
    for frame in 0..90 {
        match frame {
            0 => {
                set(&mut r, 82.0);
            }
            30 => {
                set(&mut r, 20.0);
            }
            45 => {
                set(&mut r, 64.0);
            }
            _ => {}
        }
        let f = r.tick(1.0 / 60.0).unwrap().frame;
        let dot = f.nodes.iter().find(|n| n.id == "dot").unwrap().style.fill;
        rows.push(json!({"frame": frame, "scaleY": scale_y(&f), "state": f.states["farbe"], "dotG": dot.g}));
    }
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../runtime/tests/fixtures/parameters.expected.json"
    );
    let text = serde_json::to_string_pretty(&rows).unwrap() + "\n";
    if std::env::var("SPLINELY_WRITE_FIXTURES").is_ok() {
        std::fs::write(path, &text).unwrap();
    }
    let stored: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (a, b) in stored.as_array().unwrap().iter().zip(&rows) {
        assert_eq!(a["state"], b["state"]);
        for k in ["scaleY", "dotG"] {
            assert!(
                (a[k].as_f64().unwrap() - b[k].as_f64().unwrap()).abs() < 1e-9,
                "{a} vs {b}"
            );
        }
    }
}
