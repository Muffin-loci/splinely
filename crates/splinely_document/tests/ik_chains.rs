//! Runtime IK constraints (n-bone chains, bend side, poles, limits, mix).
use splinely_document::*;

fn bone(id: &str, parent: Option<&str>, x: f64, y: f64, rotation: f64, length: f64) -> Bone {
    Bone {
        id: id.into(),
        parent_id: parent.map(Into::into),
        x,
        y,
        rotation,
        length,
    }
}

/// Three 50-unit bones from (100, 100) pointing right, and a target bone.
fn arm(chain: u32, target: (f64, f64)) -> Project {
    Project {
        bones: vec![
            bone("a", None, 100., 100., 0., 50.),
            bone("b", Some("a"), 0., 0., 0., 50.),
            bone("c", Some("b"), 0., 0., 0., 50.),
            bone("goal", None, target.0, target.1, 0., 10.),
            bone("knee", None, 150., 0., 0., 10.),
        ],
        ik_constraints: vec![IkConstraint {
            id: "reach".into(),
            bone: "c".into(),
            chain,
            target: "goal".into(),
            pole: None,
            bend_positive: true,
            mix: 1.,
            limits: vec![],
        }],
        ..Default::default()
    }
}

fn poses(p: &Project) -> Vec<BonePose> {
    p.evaluate_bones(0., &EvaluationContext::default()).unwrap()
}

fn tip(p: &BonePose) -> (f64, f64) {
    let (s, c) = p.rotation.to_radians().sin_cos();
    (p.x + c * p.length, p.y + s * p.length)
}

fn pose<'a>(poses: &'a [BonePose], id: &str) -> &'a BonePose {
    poses.iter().find(|p| p.id == id).unwrap()
}

#[test]
fn chains_of_one_to_three_bones_reach_the_target() {
    for chain in 1..=3u32 {
        // Reachable for every chain length (one bone reaches only its radius).
        let target = if chain == 1 {
            (200., 150.)
        } else {
            (180., 60.)
        };
        let p = arm(chain, target);
        p.validate().unwrap();
        let solved = poses(&p);
        let t = tip(pose(&solved, "c"));
        assert!(
            (t.0 - target.0).abs() < 1e-6 && (t.1 - target.1).abs() < 1e-6,
            "chain {chain}: {t:?}"
        );
        // Bones above the chain keep their FK pose; lengths never change.
        if chain < 3 {
            assert_eq!(pose(&solved, "a").rotation, 0.);
        }
    }
}

#[test]
fn unreachable_targets_stretch_the_chain_toward_them() {
    let p = arm(3, (100., 500.));
    let solved = poses(&p);
    for id in ["a", "b", "c"] {
        assert!(
            (pose(&solved, id).rotation.rem_euclid(360.) - 90.).abs() < 1e-6,
            "{id}"
        );
    }
}

#[test]
fn bend_direction_and_pole_choose_the_joint_side() {
    let side = |p: &Project| {
        let s = poses(p);
        let (a, j, g) = (pose(&s, "a"), pose(&s, "c"), (180., 100.));
        // Sign of the middle joint relative to root → target (y down).
        let cross = (g.0 - a.x) * (j.y - a.y) - (g.1 - a.y) * (j.x - a.x);
        cross.signum()
    };
    let mut p = arm(2, (180., 100.));
    p.bones[1].length = 50.;
    p.ik_constraints[0].bone = "b".into();
    let side_b = |p: &Project| {
        let s = poses(p);
        let b = pose(&s, "b");
        (b.y - 100.).signum()
    };
    assert_eq!(side_b(&p), 1.);
    p.ik_constraints[0].bend_positive = false;
    assert_eq!(side_b(&p), -1.);
    // A pole above (y = 0) wins over the bend flag.
    p.ik_constraints[0].bend_positive = true;
    p.ik_constraints[0].pole = Some("knee".into());
    assert_eq!(side_b(&p), -1.);
    let _ = side;
}

#[test]
fn joint_limits_hold_and_the_tip_gets_as_close_as_they_allow() {
    let mut p = arm(2, (150., 140.));
    p.ik_constraints[0].bone = "b".into();
    p.ik_constraints[0].limits = vec![JointLimit {
        bone: "b".into(),
        min: -30.,
        max: 30.,
    }];
    p.validate().unwrap();
    let s = poses(&p);
    let elbow = pose(&s, "b").rotation - pose(&s, "a").rotation;
    assert!((-30. - 1e-9..=30. + 1e-9).contains(&elbow), "{elbow}");
    // The unconstrained solution needs about 106°, so the limit binds.
    assert!((elbow.abs() - 30.).abs() < 1e-6, "{elbow}");
    // Deterministic: identical output on every evaluation.
    assert_eq!(poses(&p), poses(&p));
}

#[test]
fn mix_blends_fk_and_ik_and_animated_targets_drive_the_chain() {
    let mut p = arm(2, (150., 140.));
    p.ik_constraints[0].bone = "b".into();
    let full = pose(&poses(&p), "a").rotation;
    p.ik_constraints[0].mix = 0.5;
    let half = pose(&poses(&p), "a").rotation;
    assert!((half - full / 2.).abs() < 1e-9);
    p.ik_constraints[0].mix = 1.;
    p.clips.push(Clip {
        id: "move-goal".into(),
        name: "goal".into(),
        duration: 1.,
        looping: false,
        autoplay: true,
        blend_mode: BlendMode::Override,
        weight: 1.,
        audio_cues: vec![],
        tracks: vec![Track {
            node_id: "goal".into(),
            property: Property::Y,
            keyframes: vec![
                Keyframe {
                    time: 0.,
                    value: AnimValue::Number(140.),
                    easing: Easing::Linear,
                },
                Keyframe {
                    time: 1.,
                    value: AnimValue::Number(60.),
                    easing: Easing::Linear,
                },
            ],
        }],
    });
    p.validate().unwrap();
    for t in [0., 0.5, 1.] {
        let s = p.evaluate_bones(t, &EvaluationContext::default()).unwrap();
        let reached = tip(pose(&s, "b"));
        let y = 140. - 80. * t;
        assert!(
            (reached.0 - 150.).abs() < 1e-6 && (reached.1 - y).abs() < 1e-6,
            "{t}: {reached:?}"
        );
    }
}

#[test]
fn invalid_constraints_are_rejected_and_old_files_stay_unchanged() {
    let mut p = arm(4, (150., 140.));
    assert!(p.validate().unwrap_err().0.contains("more parents"));
    p.ik_constraints[0].chain = 2;
    p.ik_constraints[0].target = "b".into();
    assert!(p.validate().unwrap_err().0.contains("moves with the chain"));
    // A bone above the chain is fine.
    p.ik_constraints[0].target = "a".into();
    p.validate().unwrap();
    p.ik_constraints[0].target = "goal".into();
    p.ik_constraints[0].mix = 2.;
    assert!(p.validate().is_err());
    p.ik_constraints[0].mix = 1.;
    p.ik_constraints[0].limits = vec![JointLimit {
        bone: "goal".into(),
        min: 0.,
        max: 1.,
    }];
    assert!(p.validate().unwrap_err().0.contains("not in the chain"));
    p.ik_constraints[0].limits.clear();
    p.ik_constraints[0].id = "goal".into();
    assert!(p.validate().unwrap_err().0.contains("duplicate"));
    // Projects without IK serialize exactly as before.
    let plain = Project {
        bones: arm(1, (0., 0.)).bones,
        ..Default::default()
    };
    assert!(!plain.to_json().unwrap().contains("ikConstraints"));
    let mut with = arm(2, (150., 140.));
    with.ik_constraints[0].bone = "b".into();
    let json = with.to_json().unwrap();
    assert!(json.contains("ikConstraints") && !json.contains("\"mix\""));
    assert_eq!(Project::from_json(&json).unwrap(), with);
}

#[test]
fn bound_shapes_follow_the_ik_pose_in_export() {
    let mut p = arm(2, (150., 140.));
    p.ik_constraints[0].bone = "b".into();
    let mut hand = Node::rect("hand", 0., -5., 50., 10.);
    hand.bone_id = Some("b".into());
    p.nodes.push(hand);
    let nodes = p.evaluate(0.).unwrap();
    let s = poses(&p);
    let b = pose(&s, "b");
    assert!(
        (nodes[0].transform.x - b.x).abs() < 1e-9
            && (nodes[0].transform.rotation - b.rotation).abs() < 1e-9
    );
    let svg = p.to_static_svg(0.).unwrap();
    assert!(svg.contains("hand"));
}
