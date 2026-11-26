//! Regression tests: arranging selections that contain whole bone rigs (box
//! select, groups, nested groups) must transform the rig exactly once and keep
//! it consistent at every time; partial selections move shapes relative to
//! their bones.
use splinely_document::*;

const EPS: f64 = 1e-6;

fn load(name: &str) -> Project {
    let path = format!("{}/../../examples/{name}", env!("CARGO_MANIFEST_DIR"));
    Project::load_file(path).unwrap()
}

/// 2×3 world matrix `[a, b, c, d, e, f]` of an evaluated transform.
fn matrix(t: &Transform) -> [f64; 6] {
    let (s, c) = t.rotation.to_radians().sin_cos();
    [
        c * t.scale_x,
        s * t.scale_x,
        -s * t.scale_y,
        c * t.scale_y,
        t.x,
        t.y,
    ]
}

fn compose(g: [f64; 6], m: [f64; 6]) -> [f64; 6] {
    [
        g[0] * m[0] + g[2] * m[1],
        g[1] * m[0] + g[3] * m[1],
        g[0] * m[2] + g[2] * m[3],
        g[1] * m[2] + g[3] * m[3],
        g[0] * m[4] + g[2] * m[5] + g[4],
        g[1] * m[4] + g[3] * m[5] + g[5],
    ]
}

fn close(a: [f64; 6], b: [f64; 6], what: &str) {
    for (x, y) in a.iter().zip(b) {
        assert!(
            (x - y).abs() < 1e-6 * (1. + y.abs()),
            "{what}: {a:?} vs {b:?}"
        );
    }
}

fn frame(p: &Project, clip: Option<&str>, time: f64) -> Vec<Node> {
    let context = EvaluationContext {
        clips: Some(
            clip.map(|c| {
                vec![ClipPlayback {
                    clip_id: c.into(),
                    time,
                }]
            })
            .unwrap_or_default(),
        ),
        ..Default::default()
    };
    p.evaluate_with_context(time, &context).unwrap()
}

/// Every node of `ids` is transformed by the scene matrix `g` at every
/// sampled time of `clip`; all other nodes are unchanged.
fn assert_transformed(
    before: &Project,
    after: &Project,
    ids: &[String],
    clip: Option<&str>,
    g: [f64; 6],
) {
    let duration = clip
        .and_then(|c| before.clips.iter().find(|x| x.id == c))
        .map_or(0., |c| c.duration);
    for step in 0..=8 {
        let t = duration * step as f64 / 8.;
        let (a, b) = (frame(before, clip, t), frame(after, clip, t));
        for (x, y) in a.iter().zip(&b) {
            let expected = if ids.contains(&x.id) {
                compose(g, matrix(&x.transform))
            } else {
                matrix(&x.transform)
            };
            close(matrix(&y.transform), expected, &format!("{} at {t}", x.id));
        }
    }
}

fn all_ids(p: &Project) -> Vec<String> {
    p.nodes.iter().map(|n| n.id.clone()).collect()
}

fn translation(dx: f64, dy: f64) -> [f64; 6] {
    [1., 0., 0., 1., dx, dy]
}

#[test]
fn moving_a_whole_rig_moves_bones_once_and_keeps_the_animation() {
    let p = load("rig.splinely.json");
    let ids = all_ids(&p);
    assert!(p.selection_carries_rig(&ids));
    let mut moved = p.clone();
    moved.translate_nodes(&ids, 50., -20.).unwrap();
    // Bound shapes keep their bone-local transforms; root bones move.
    for (a, b) in p.nodes.iter().zip(&moved.nodes) {
        if a.bone_id.is_some() {
            assert_eq!(a.transform, b.transform, "{}", a.id);
        }
    }
    let torso = moved.bones.iter().find(|b| b.id == "torso").unwrap();
    assert_eq!((torso.x, torso.y), (370., 225.));
    assert_transformed(&p, &moved, &ids, Some("wave"), translation(50., -20.));
    let poses = |p: &Project| {
        p.evaluate_bones(0.4, &EvaluationContext::default())
            .unwrap()
    };
    for (a, b) in poses(&p).iter().zip(poses(&moved)) {
        assert!((b.x - a.x - 50.).abs() < EPS && (b.y - a.y + 20.).abs() < EPS);
        assert!((b.rotation - a.rotation).abs() < EPS);
    }
}

#[test]
fn moving_part_of_a_rig_changes_only_the_binding_offset() {
    let p = load("rig.splinely.json");
    let ids = vec!["right-forearm-shape".to_string()];
    assert!(!p.selection_carries_rig(&ids));
    let mut moved = p.clone();
    moved.translate_nodes(&ids, 10., 5.).unwrap();
    assert_eq!(moved.bones, p.bones);
    // At rest the shape moves by the delta; animated, it follows its bone.
    assert_transformed(&p, &moved, &ids, None, translation(10., 5.));
}

#[test]
fn whole_figure_with_animated_root_moves_at_every_time() {
    let p = load("desert-stickfight.splinely.json");
    // Box-select one fighter: every shape bound to Reed's bones.
    let reed: Vec<String> = p
        .nodes
        .iter()
        .filter(|n| n.bone_id.as_deref().is_some_and(|b| b.starts_with("reed-")))
        .map(|n| n.id.clone())
        .collect();
    assert_eq!(p.carried_rig_roots(&reed), ["reed-torso"]);
    let mut moved = p.clone();
    moved.translate_nodes(&reed, -35., 12.).unwrap();
    for clip in ["approach", "punches", "impact"] {
        assert_transformed(&p, &moved, &reed, Some(clip), translation(-35., 12.));
    }
}

#[test]
fn groups_and_nested_groups_of_a_rig_move_consistently() {
    let mut p = load("rig.splinely.json");
    let arms: Vec<String> = [
        "left-arm-shape",
        "left-forearm-shape",
        "right-arm-shape",
        "right-forearm-shape",
    ]
    .map(String::from)
    .to_vec();
    p.group_nodes(&arms, Some("Arme")).unwrap();
    let bound: Vec<String> = p
        .nodes
        .iter()
        .filter(|n| n.bone_id.is_some())
        .map(|n| n.id.clone())
        .collect();
    p.group_nodes(&bound, Some("Figur")).unwrap();
    // A click on any shape selects the whole outer group.
    let selection = p.group_members("left-arm-shape");
    assert_eq!(selection.len(), bound.len());
    let mut moved = p.clone();
    moved.translate_nodes(&selection, 25., 25.).unwrap();
    assert_transformed(&p, &moved, &selection, Some("wave"), translation(25., 25.));
    // Entering the group and moving only the arms keeps the bones.
    let inner = p.nodes_in_group(&p.groups.iter().find(|g| g.name == "Arme").unwrap().id);
    let mut arms_moved = p.clone();
    arms_moved.translate_nodes(&inner, 5., 0.).unwrap();
    assert_eq!(arms_moved.bones, p.bones);
}

#[test]
fn rotating_scaling_and_flipping_a_whole_rig_is_exact_at_every_time() {
    let p = load("rig.splinely.json");
    let ids = all_ids(&p);
    let pivot = (300., 200.);
    let mut turned = p.clone();
    turned.rotate_nodes(&ids, 30., pivot).unwrap();
    let (s, c) = 30f64.to_radians().sin_cos();
    let g = [
        c,
        s,
        -s,
        c,
        pivot.0 - c * pivot.0 + s * pivot.1,
        pivot.1 - s * pivot.0 - c * pivot.1,
    ];
    assert_transformed(&p, &turned, &ids, Some("wave"), g);

    let mut scaled = p.clone();
    scaled.scale_nodes(&ids, 1.5, 1.5, pivot).unwrap();
    let g = [1.5, 0., 0., 1.5, pivot.0 * -0.5, pivot.1 * -0.5];
    assert_transformed(&p, &scaled, &ids, Some("wave"), g);
    assert!(p.clone().scale_nodes(&ids, 2., 1., pivot).is_err());
    assert!(p.clone().scale_nodes(&ids, -1., -1., pivot).is_err());

    for axis in [Axis::Horizontal, Axis::Vertical] {
        let centre = {
            let b = p.bounds_of(&ids).unwrap();
            (b[0] + b[2] / 2., b[1] + b[3] / 2.)
        };
        let mut flipped = p.clone();
        flipped.flip_nodes(&ids, axis).unwrap();
        let g = match axis {
            Axis::Horizontal => [-1., 0., 0., 1., 2. * centre.0, 0.],
            Axis::Vertical => [1., 0., 0., -1., 0., 2. * centre.1],
        };
        assert_transformed(&p, &flipped, &ids, Some("wave"), g);
        let mut twice = flipped.clone();
        twice.flip_nodes(&ids, axis).unwrap();
        assert_transformed(&p, &twice, &ids, Some("wave"), [1., 0., 0., 1., 0., 0.]);
    }
}

#[test]
fn rotating_a_rig_with_animated_root_position_is_refused_without_change() {
    let p = load("desert-stickfight.splinely.json");
    let reed: Vec<String> = p
        .nodes
        .iter()
        .filter(|n| n.bone_id.as_deref().is_some_and(|b| b.starts_with("reed-")))
        .map(|n| n.id.clone())
        .collect();
    let mut q = p.clone();
    let error = q.rotate_nodes(&reed, 20., (100., 100.)).unwrap_err();
    assert!(error.0.contains("position keys"), "{error:?}");
    assert_eq!(q, p);
    // A whole turn is fine, and so are scale and flip (per-channel maps).
    q.rotate_nodes(&reed, 360., (100., 100.)).unwrap();
    let mut scaled = p.clone();
    scaled.scale_nodes(&reed, 0.5, 0.5, (100., 100.)).unwrap();
    assert_transformed(
        &p,
        &scaled,
        &reed,
        Some("punches"),
        [0.5, 0., 0., 0.5, 50., 50.],
    );
}

#[test]
fn align_and_distribute_treat_a_whole_rig_as_one_object() {
    let mut p = load("rig.splinely.json");
    p.nodes.push(Node::rect("box-a", 600., 50., 20., 20.));
    p.nodes.push(Node::rect("box-b", 700., 400., 20., 20.));
    let figure: Vec<String> = p
        .nodes
        .iter()
        .filter(|n| n.bone_id.is_some())
        .map(|n| n.id.clone())
        .collect();
    let mut ids = figure.clone();
    ids.push("box-a".into());
    let mut aligned = p.clone();
    aligned
        .align_nodes(&ids, AlignEdge::Top, AlignTarget::Selection)
        .unwrap();
    let before = p.bounds_of(&figure).unwrap();
    let after = aligned.bounds_of(&figure).unwrap();
    let top = before[1].min(50.);
    assert!((after[1] - top).abs() < EPS, "{after:?}");
    // The figure moved rigidly: same size, bones moved with it.
    assert!(
        (after[3] - before[3]).abs() < EPS && (after[2] - before[2]).abs() < EPS,
        "{before:?} {after:?}"
    );
    assert_transformed(
        &p,
        &aligned,
        &figure,
        Some("wave"),
        translation(0., top - before[1]),
    );
    ids.push("box-b".into());
    let mut spread = p.clone();
    spread.distribute_nodes(&ids, Axis::Horizontal).unwrap();
    let b = spread.bounds_of(&figure).unwrap();
    assert!((b[2] - before[2]).abs() < EPS);
    // Three shapes of one rig are a single object: nothing to distribute.
    assert!(p
        .clone()
        .distribute_nodes(&figure[..3], Axis::Horizontal)
        .is_ok());
    assert!(p
        .clone()
        .distribute_nodes(&figure, Axis::Horizontal)
        .is_err());
}

#[test]
fn posed_moves_follow_the_displayed_bone_angle() {
    let p = load("rig.splinely.json");
    let ids = vec!["right-forearm-shape".to_string()];
    let context = EvaluationContext {
        clips: Some(vec![ClipPlayback {
            clip_id: "wave".into(),
            time: 0.5,
        }]),
        ..Default::default()
    };
    let at = |p: &Project| {
        let n = p.evaluate_with_context(0.5, &context).unwrap();
        n.into_iter().find(|n| n.id == ids[0]).unwrap().transform
    };
    let mut moved = p.clone();
    moved
        .translate_nodes_in(&ids, 12., 0., &ArrangePose::at(0.5, context.clone()))
        .unwrap();
    let (a, b) = (at(&p), at(&moved));
    assert!(
        (b.x - a.x - 12.).abs() < EPS && (b.y - a.y).abs() < EPS,
        "{a:?} {b:?}"
    );
    // The authored-pose variant moves along the rest angle instead.
    let mut authored = p.clone();
    authored.translate_nodes(&ids, 12., 0.).unwrap();
    let c = at(&authored);
    assert!(
        (c.y - a.y).abs() > 0.1,
        "rest and posed angles differ in this clip"
    );
}

#[test]
fn grid_snap_moves_a_rig_by_its_root_and_keeps_bindings() {
    let mut p = load("rig.splinely.json");
    p.translate_nodes(&all_ids(&p), 3.3, -1.2).unwrap();
    let ids = all_ids(&p);
    let before = p.clone();
    p.snap_nodes_to_grid_in(&ids, 10., &ArrangePose::default())
        .unwrap();
    let torso = p.bones.iter().find(|b| b.id == "torso").unwrap();
    assert_eq!((torso.x, torso.y), (320., 240.));
    for (a, b) in before.nodes.iter().zip(&p.nodes) {
        if a.bone_id.is_some() {
            assert_eq!(a.transform, b.transform);
        }
    }
}

#[test]
fn group_rig_members_move_with_their_rig() {
    let mut p = Project {
        nodes: vec![
            Node::rect("a", 0., 0., 10., 10.),
            Node::rect("b", 30., 0., 10., 10.),
        ],
        ..Default::default()
    };
    let group = p.group_nodes(&["a".into(), "b".into()], None).unwrap();
    p.rig_group(&group).unwrap();
    let rig = p.groups[0].rig.clone().unwrap();
    p.clips.push(Clip {
        parameter: None,
        id: "slide".into(),
        name: "slide".into(),
        duration: 1.,
        looping: true,
        autoplay: true,
        blend_mode: BlendMode::Override,
        weight: 1.,
        audio_cues: vec![],
        tracks: vec![Track {
            node_id: rig.move_bone.clone(),
            property: Property::X,
            keyframes: vec![
                Keyframe {
                    time: 0.,
                    value: AnimValue::Number(0.),
                    easing: Easing::Linear,
                },
                Keyframe {
                    time: 1.,
                    value: AnimValue::Number(100.),
                    easing: Easing::Linear,
                },
            ],
        }],
    });
    p.validate().unwrap();
    let ids = p.group_members("a");
    let mut moved = p.clone();
    moved.translate_nodes(&ids, 7., 9.).unwrap();
    assert_transformed(&p, &moved, &ids, Some("slide"), translation(7., 9.));
}
