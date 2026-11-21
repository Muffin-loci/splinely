//! Mesh skinning: weighted multi-bone deformation of path points.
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

/// A 200×20 strip along two 100-unit bones from (0, 100).
fn strip() -> Project {
    let mut p = Project {
        bones: vec![
            bone("upper", None, 0., 100., 0., 100.),
            bone("lower", Some("upper"), 0., 0., 0., 100.),
        ],
        nodes: vec![Node::rect("strip", 0., 90., 200., 20.)],
        ..Default::default()
    };
    p.skin_node(
        "strip",
        &["upper".into(), "lower".into()],
        SKIN_DEFAULT_FALLOFF,
    )
    .unwrap();
    p
}

fn d_of(n: &Node) -> String {
    match &n.kind {
        NodeKind::Path { d, .. } => d.clone(),
        _ => panic!("not a path"),
    }
}

fn numbers(d: &str) -> Vec<f64> {
    d.split(|c: char| c.is_ascii_alphabetic() || c == ' ')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().unwrap())
        .collect()
}

fn bend(p: &mut Project, degrees: f64) {
    p.bones[1].rotation = degrees;
}

#[test]
fn rest_pose_leaves_the_path_untouched_and_weights_are_normalized() {
    let p = strip();
    let node = &p.nodes[0];
    let skin = node.skin.as_ref().unwrap();
    let count = skin_point_count(&d_of(node)).unwrap();
    assert_eq!(skin.bones.len(), 2);
    for i in 0..count {
        let total: f64 = skin.bones.iter().map(|b| b.weights[i]).sum();
        assert!((total - 1.).abs() < 1e-5, "point {i}: {total}");
    }
    assert_eq!(d_of(&p.evaluate(0.).unwrap()[0]), d_of(node));
    // The far end belongs to the lower bone, the start to the upper bone.
    let points = p.skin_rest_points("strip").unwrap();
    let far = points.iter().position(|q| q[0] > 199.).unwrap();
    let near = points.iter().position(|q| q[0] < 1.).unwrap();
    assert!(skin.bones[1].weights[far] > 0.9 && skin.bones[0].weights[near] > 0.9);
}

#[test]
fn bending_the_lower_bone_bends_only_its_side_of_the_strip() {
    let mut p = strip();
    let rest = numbers(&d_of(&p.nodes[0]));
    bend(&mut p, 90.);
    let posed = numbers(&d_of(&p.evaluate(0.).unwrap()[0]));
    let weights = &p.nodes[0].skin.as_ref().unwrap().bones;
    for (i, pair) in rest.chunks(2).enumerate() {
        let moved = &posed[2 * i..2 * i + 2];
        // A residual weight w of the other bone moves a point by at most w·300.
        let slack = |w: f64| (1. - w) * 300. + 2e-3;
        let w0 = weights[0].weights[i];
        if w0 > 0.999 {
            assert!(
                (moved[0] - pair[0]).abs() < slack(w0) && (moved[1] - pair[1]).abs() < slack(w0)
            );
        }
        let w1 = weights[1].weights[i];
        if w1 > 0.999 {
            // Rotated 90° around the elbow at (100, 100).
            let (dx, dy) = (pair[0] - 100., pair[1] - 100.);
            assert!(
                (moved[0] - (100. - dy)).abs() < slack(w1)
                    && (moved[1] - (100. + dx)).abs() < slack(w1),
                "{i}"
            );
        }
    }
    // Static SVG shows the deformed path; the interactive export keeps the rest data.
    let svg = p.to_static_svg(0.).unwrap();
    assert!(svg.contains(&d_of(&p.evaluate(0.).unwrap()[0])));
}

#[test]
fn node_transform_applies_before_deformation() {
    let mut p = strip();
    p.nodes[0].transform.scale_x = 1.;
    p.nodes[0].transform.x = 0.;
    // Moving the shape alone (no rig) keeps the skin consistent at rest.
    p.translate_nodes(&["strip".to_string()], 0., 0.).unwrap();
    let mut moved = p.clone();
    moved.nodes[0].transform.x = 10.;
    let a = p.evaluate(0.).unwrap();
    let b = moved.evaluate(0.).unwrap();
    assert_eq!(d_of(&a[0]), d_of(&b[0]));
    assert_eq!(b[0].transform.x, 10.);
}

#[test]
fn painting_and_explicit_weights_renormalize_other_bones() {
    let mut p = strip();
    p.set_skin_weight("strip", 0, "lower", 0.25).unwrap();
    let bones = &p.nodes[0].skin.as_ref().unwrap().bones;
    assert!((bones[1].weights[0] - 0.25).abs() < 1e-12);
    assert!((bones[0].weights[0] - 0.75).abs() < 1e-9);
    let touched = p
        .paint_skin_weights("strip", "lower", [0., 100.], 30., 1.)
        .unwrap();
    assert!(touched > 0);
    assert!(p.set_skin_weight("strip", 0, "lower", 2.).is_err());
    assert!(p
        .paint_skin_weights("strip", "nope", [0., 0.], 5., 1.)
        .is_err());
}

#[test]
fn invalid_skins_are_rejected() {
    let mut p = strip();
    p.nodes[0].skin.as_mut().unwrap().bones[0].weights.pop();
    assert!(p.validate().unwrap_err().0.contains("weights for"));
    let mut p = strip();
    p.nodes[0].bone_id = Some("upper".into());
    assert!(p.validate().unwrap_err().0.contains("cannot also be bound"));
    let mut p = strip();
    if let NodeKind::Path { d, .. } = &mut p.nodes[0].kind {
        *d = "m0 0 l10 10".into();
    }
    assert!(p.validate().is_err());
    let mut p = strip();
    p.nodes[0].skin.as_mut().unwrap().bones[0].bone = "missing".into();
    assert!(p.validate().is_err());
    // Skinless documents serialize as before.
    assert!(!Project::default().to_json().unwrap().contains("skin"));
    let json = strip().to_json().unwrap();
    assert_eq!(Project::from_json(&json).unwrap(), strip());
}

#[test]
fn canonical_paths_expand_relative_commands_and_arcs() {
    let d = canonical_path("m0 0 h10 v10 a5 5 0 0 1 -5 5 z").unwrap();
    assert!(d.starts_with("M0 0 L10 0 L10 10 C"), "{d}");
    assert!(skin_point_count(&d).unwrap() >= 4);
}

#[test]
fn moving_a_skinned_figure_moves_mesh_bones_and_binds_once() {
    let p = strip();
    let ids = vec!["strip".to_string()];
    assert!(p.selection_carries_rig(&ids));
    let mut bent = p.clone();
    bend(&mut bent, 45.);
    let mut moved = bent.clone();
    moved.translate_nodes(&ids, 30., -10.).unwrap();
    let world = |p: &Project| {
        let n = &p.evaluate(0.).unwrap()[0];
        let t = n.transform;
        numbers(&d_of(n))
            .chunks(2)
            .map(|c| (c[0] + t.x, c[1] + t.y))
            .collect::<Vec<_>>()
    };
    for (a, b) in world(&bent).iter().zip(world(&moved)) {
        assert!((b.0 - a.0 - 30.).abs() < 2e-3 && (b.1 - a.1 + 10.).abs() < 2e-3);
    }
    // Rest shape equals bind shape after the move (binds moved too).
    let rest = moved.nodes[0].skin.as_ref().unwrap().bones[0].bind;
    assert_eq!(rest, [30., 90., 0.]);
    let mut flipped = bent.clone();
    flipped.flip_nodes(&ids, Axis::Horizontal).unwrap();
    flipped.flip_nodes(&ids, Axis::Horizontal).unwrap();
    for (a, b) in world(&bent).iter().zip(world(&flipped)) {
        assert!((b.0 - a.0).abs() < 2e-3 && (b.1 - a.1).abs() < 2e-3);
    }
}
