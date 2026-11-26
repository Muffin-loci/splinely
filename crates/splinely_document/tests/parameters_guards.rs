//! Schema 1, 0.7: any-state transitions, comparison guards, parameter clips
//! and interrupted crossfades that continue from the pose on screen.
use serde_json::json;
use splinely_document::*;

fn bar() -> Project {
    Project::from_json(include_str!("fixtures/parameter-bar.json")).unwrap()
}
fn scale_y(nodes: &[Node]) -> f64 {
    nodes
        .iter()
        .find(|n| n.id == "balken")
        .unwrap()
        .transform
        .scale_y
}
fn fill(nodes: &[Node], id: &str) -> Color {
    nodes.iter().find(|n| n.id == id).unwrap().style.fill
}

#[test]
fn guards_round_trip_and_keep_old_files_identical() {
    let old = json!({"variable": "a", "equals": 1});
    let g: Guard = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(g, Guard::equals("a", json!(1)));
    assert_eq!(serde_json::to_value(&g).unwrap(), old);
    // A present null is a condition, a missing equals is not.
    let null: Guard = serde_json::from_value(json!({"variable": "a", "equals": null})).unwrap();
    assert_eq!(null.equals, Some(serde_json::Value::Null));
    assert_eq!(
        serde_json::to_value(&null).unwrap(),
        json!({"variable": "a", "equals": null})
    );
    let cmp: Guard = serde_json::from_value(json!({"variable": "a", "gte": 50, "lt": 80})).unwrap();
    assert_eq!(cmp.equals, None);
    assert!(cmp.holds(Some(&json!(50))));
    assert!(cmp.holds(Some(&json!(79.9))));
    assert!(!cmp.holds(Some(&json!(80))));
    assert!(!cmp.holds(Some(&json!(49))));
    assert!(!cmp.holds(Some(&json!("x"))));
    assert!(!cmp.holds(None));
    // An old project serializes exactly as before (no new members appear).
    let p = bar();
    let text = p.to_json().unwrap();
    assert!(!text.contains("\"prior\""));
    assert!(!text.contains("\"gt\""));
}

#[test]
fn validation_of_new_fields() {
    let mut p = bar();
    p.validate().unwrap();
    // A guard needs a condition.
    let mut q = p.clone();
    q.state_machines[0].transitions[0].guard = Some(Guard {
        variable: "wert".into(),
        equals: None,
        gt: None,
        gte: None,
        lt: None,
        lte: None,
    });
    assert!(q.validate().is_err());
    // Comparisons need a numeric variable.
    let mut q = p.clone();
    q.variables.insert("flag".into(), json!(true));
    q.state_machines[0].transitions[0].guard = Some(Guard {
        gt: Some(1.0),
        ..Guard::equals("flag", json!(true))
    });
    assert!(q.validate().is_err());
    // "*" only as a source.
    let mut q = p.clone();
    q.state_machines[0].transitions[0].to = "*".into();
    assert!(q.validate().is_err());
    // Parameter clips: numeric variable, min < max, never autoplay or played by actions.
    let mut q = p.clone();
    q.clips[0].parameter.as_mut().unwrap().variable = "missing".into();
    assert!(q.validate().is_err());
    let mut q = p.clone();
    q.clips[0].parameter.as_mut().unwrap().max = 0.0;
    assert!(q.validate().is_err());
    let mut q = p.clone();
    q.clips[0].autoplay = true;
    assert!(q.validate().is_err());
    let mut q = p.clone();
    q.state_machines[0].states[0]
        .on_enter
        .push(Action::PlayClip {
            clip_id: "balken_wert".into(),
        });
    assert!(q.validate().is_err());
    p.clips[0].parameter.as_mut().unwrap().smooth = 61.0;
    assert!(p.validate().is_err());
}

#[test]
fn any_state_transitions_skip_their_target_and_obey_guards() {
    let p = bar();
    let mut m = MachineInstance::new(&p, "farbe").unwrap();
    let change = Event {
        name: "variable.change".into(),
        target: None,
    };
    m.variables.insert("wert".into(), json!(82));
    assert!(!m.send(&p, &change).unwrap().is_empty() || m.current_state == "high");
    assert_eq!(m.current_state, "high");
    // Already high: "*" -> high does not re-enter, and "* -> low" does not hold.
    m.send(&p, &change).unwrap();
    assert!(m.last_transition.is_none());
    m.variables.insert("wert".into(), json!(49.5));
    m.send(&p, &change).unwrap();
    assert_eq!(m.current_state, "low");
    assert_eq!(m.last_transition, Some(("high".into(), 0.3)));
}

#[test]
fn any_state_timer_transitions() {
    let mut p = bar();
    p.state_machines[0].transitions.push(Transition {
        from: "*".into(),
        to: "low".into(),
        event: Event {
            name: "after".into(),
            target: None,
        },
        guard: None,
        actions: vec![],
        blend: 0.0,
        after: Some(2.0),
    });
    p.validate().unwrap();
    let mut m = MachineInstance::new(&p, "farbe").unwrap();
    assert_eq!(m.next_timer(&p), None); // in "low" the timer targets itself
    m.current_state = "high".into();
    assert_eq!(m.next_timer(&p), Some(2.0));
    m.send_timeout(&p, 1.0).unwrap();
    assert_eq!(m.current_state, "high");
    m.send_timeout(&p, 2.0).unwrap();
    assert_eq!(m.current_state, "low");
}

#[test]
fn parameter_clips_sample_at_the_displayed_value() {
    let p = bar();
    // Authored variable 0 -> bar at 0.
    assert_eq!(scale_y(&p.evaluate(0.0).unwrap()), 0.0);
    let mut c = EvaluationContext::default();
    c.variables.insert("wert".into(), json!(37));
    assert!((scale_y(&p.evaluate_with_context(5.0, &c).unwrap()) - 0.37).abs() < 1e-9);
    // The displayed (smoothed) value wins over the variable; values clamp to min..max.
    c.parameters.insert("balken_wert".into(), 50.0);
    assert!((scale_y(&p.evaluate_with_context(0.0, &c).unwrap()) - 0.5).abs() < 1e-9);
    c.parameters.insert("balken_wert".into(), 140.0);
    assert_eq!(scale_y(&p.evaluate_with_context(0.0, &c).unwrap()), 1.0);
    // Unknown or non-finite parameter entries are refused.
    let mut bad = EvaluationContext::default();
    bad.parameters.insert("nope".into(), 1.0);
    assert!(p.evaluate_with_context(0.0, &bad).is_err());
    // Selecting the parameter clip like an ordinary clip changes nothing.
    let mut c = EvaluationContext::default();
    c.variables.insert("wert".into(), json!(20));
    let a = p.evaluate_with_context(0.0, &c).unwrap();
    c.clips = Some(vec![ClipPlayback {
        clip_id: "balken_wert".into(),
        time: 0.9,
    }]);
    assert_eq!(a, p.evaluate_with_context(0.0, &c).unwrap());
}

#[test]
fn parameter_clips_apply_after_ordinary_clips_with_their_blend_mode() {
    let mut p = bar();
    // An ordinary autoplay clip that also sets scaleY is overridden by the parameter clip.
    let mut other = p.clips[0].clone();
    other.id = "hold".into();
    other.parameter = None;
    other.autoplay = true;
    other.tracks[0].keyframes.truncate(1);
    other.tracks[0].keyframes[0].value = AnimValue::Number(0.9);
    p.clips.insert(0, other);
    p.variables.insert("wert".into(), json!(40));
    assert!((scale_y(&p.evaluate(0.0).unwrap()) - 0.4).abs() < 1e-9);
    // Weighted at 0.5 mixes with the value underneath.
    p.clips[1].blend_mode = BlendMode::Weighted;
    p.clips[1].weight = 0.5;
    assert!((scale_y(&p.evaluate(0.0).unwrap()) - (0.9 * 0.5 + 0.4 * 0.5)).abs() < 1e-9);
}

#[test]
fn spring_steps_are_exact_under_any_segmentation() {
    let (mut a, mut va) = (37.0, 0.0);
    let (mut b, mut vb) = (37.0, 0.0);
    let omega = 6.6 / 0.4;
    (a, va) = spring_step(a, va, 82.0, omega, 0.3);
    for _ in 0..30 {
        (b, vb) = spring_step(b, vb, 82.0, omega, 0.01);
    }
    assert!((a - b).abs() < 1e-9 && (va - vb).abs() < 1e-9);
    // Monotonic approach without overshoot, settled after `smooth`-ish seconds.
    let (mut x, mut v, mut last) = (37.0, 0.0, 37.0);
    for _ in 0..60 {
        (x, v) = spring_step(x, v, 82.0, omega, 1.0 / 60.0);
        assert!(x >= last - 1e-12 && x <= 82.0 + 1e-9);
        last = x;
    }
    assert!((82.0 - x).abs() < 0.01);
    // Retargeting mid-way keeps the velocity: no jump in value.
    let (x1, v1) = spring_step(37.0, 0.0, 82.0, omega, 0.1);
    let (x2, _) = spring_step(x1, v1, 20.0, omega, 1e-6);
    assert!((x2 - x1).abs() < 1e-3);
}

#[test]
fn interrupted_fades_continue_from_the_pose_on_screen() {
    let mut p = bar();
    // A third state so a fade low -> high can be interrupted by high -> mid.
    let mut mid = p.state_machines[0].states[1].clone();
    mid.id = "mid".into();
    mid.overrides[0].value = AnimValue::Color(Color {
        r: 0.1,
        g: 0.1,
        b: 0.9,
        a: 1.0,
    });
    p.state_machines[0].states.push(mid);
    p.validate().unwrap();
    let ctx = |fade: StateFade, state: &str| {
        let mut c = EvaluationContext::default();
        c.states.insert("farbe".into(), state.into());
        c.state_fades.insert("farbe".into(), fade);
        c
    };
    let running = StateFade {
        from: "low".into(),
        progress: 0.4,
        prior: None,
    };
    let before = fill(
        &p.evaluate_with_context(0.0, &ctx(running.clone(), "high"))
            .unwrap(),
        "dot",
    );
    // The machine now leaves "high" for "mid" with a new fade at progress 0.
    let next = StateFade::interrupting("high".into(), Some(running.clone()));
    assert_eq!(next.prior.as_deref(), Some(&running));
    let after = fill(
        &p.evaluate_with_context(0.0, &ctx(next.clone(), "mid"))
            .unwrap(),
        "dot",
    );
    for (x, y) in [
        (before.r, after.r),
        (before.g, after.g),
        (before.b, after.b),
    ] {
        assert!((x - y).abs() < 1e-9, "{before:?} vs {after:?}");
    }
    // Without the prior chain it would have jumped to the "high" colour.
    let jump = fill(
        &p.evaluate_with_context(
            0.0,
            &ctx(
                StateFade {
                    from: "high".into(),
                    progress: 0.0,
                    prior: None,
                },
                "mid",
            ),
        )
        .unwrap(),
        "dot",
    );
    assert!((jump.g - before.g).abs() > 0.05);
    // At the end the target state's value is reached.
    let done = fill(
        &p.evaluate_with_context(
            0.0,
            &ctx(
                StateFade {
                    progress: 0.999999,
                    ..next.clone()
                },
                "mid",
            ),
        )
        .unwrap(),
        "dot",
    );
    assert!((done.b - 0.9).abs() < 1e-3);
    // Chains are cut at MAX_FADE_CHAIN fades.
    let mut f = StateFade {
        from: "low".into(),
        progress: 0.5,
        prior: None,
    };
    for _ in 0..10 {
        f = StateFade::interrupting("low".into(), Some(StateFade { progress: 0.5, ..f }));
    }
    let mut depth = 0;
    let mut cursor = Some(&f);
    while let Some(x) = cursor {
        depth += 1;
        cursor = x.prior.as_deref();
    }
    assert_eq!(depth, MAX_FADE_CHAIN);
}
