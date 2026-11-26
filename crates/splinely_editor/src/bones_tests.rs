use super::*;

fn rig_editor() -> Editor {
    let mut e = Editor {
        project: Project::default(),
        ..Editor::default()
    };
    e.project
        .nodes
        .push(Node::rect("limb", 0., -10., 100., 20.));
    e.selected = Some("limb".into());
    e
}

#[test]
fn root_child_and_geometry_changes_validate_and_undo() {
    let mut e = rig_editor();
    let before = e.project.clone();
    e.add_bone(false);
    let root = e.selected_bone.clone().unwrap();
    e.add_bone(true);
    assert_eq!(e.project.bones[1].parent_id.as_ref(), Some(&root));
    let poses = e
        .project
        .evaluate_bones(0., &EvaluationContext::default())
        .unwrap();
    assert_eq!(poses[1].x, poses[0].x + 100.);
    assert!(e.history.undo(&mut e.project));
    assert_eq!(e.project.bones.len(), 1);
    assert!(e.history.undo(&mut e.project));
    assert_eq!(e.project, before);
}

#[test]
fn binding_preserves_base_world_pose_and_rotated_drag_is_local() {
    let mut e = rig_editor();
    e.project.nodes[0].transform.x = 42.;
    e.project.nodes[0].transform.y = 17.;
    e.add_bone(false);
    e.project.bones[0].rotation = 90.;
    let before = e.evaluated()[0].transform;
    e.bind_selected(true);
    assert!(e.project.nodes[0].bone_id.is_some());
    let bound = e.evaluated()[0].transform;
    assert!((bound.x - before.x).abs() < 1e-8);
    assert!((bound.y - before.y).abs() < 1e-8);
    assert!((bound.rotation - before.rotation).abs() < 1e-8);
    e.drag_start = Some(e.project.clone());
    e.drag_by(Vec2::new(20., 0.));
    e.finish_drag();
    assert!((e.evaluated()[0].transform.x - 62.).abs() < 1e-5);
    assert!(e.history.undo(&mut e.project));
    e.bind_selected(false);
    assert!(e.project.nodes[0].bone_id.is_none());
    assert!((e.project.nodes[0].transform.x - 42.).abs() < 1e-8);
}

#[test]
fn bone_pose_keys_are_sorted_replaceable_and_preview_matches_projection() {
    let mut e = rig_editor();
    e.add_bone(false);
    e.bind_selected(true);
    e.project.clips.push(Clip {
        parameter: None,
        audio_cues: vec![],
        id: "pose".into(),
        name: "Pose".into(),
        duration: 3.,
        looping: false,
        autoplay: false,
        blend_mode: BlendMode::Override,
        weight: 1.,
        tracks: vec![],
    });
    e.key_bone();
    e.time = 2.;
    let mut next = e.project.clone();
    next.bones[0].rotation = 90.;
    e.commit(next);
    e.key_bone();
    e.key_bone();
    assert_eq!(e.project.clips[0].tracks.len(), 3);
    assert!(e.project.clips[0]
        .tracks
        .iter()
        .all(|t| t.keyframes.len() == 2 && t.keyframes[0].time == 0.));
    e.time = 1.;
    e.preview_animation = true;
    let context = e.preview_context();
    let poses = e.project.evaluate_bones(e.time, &context).unwrap();
    assert!((poses[0].rotation - 45.).abs() < 1e-8);
    let nodes = e.evaluated();
    let scene = e.projection.evaluate_project(
        &e.project,
        e.time,
        Some("pose".into()),
        true,
        context.states,
        context.overrides,
    );
    let projected = project_node(&nodes[0]).unwrap();
    assert!((scene[0].x - projected.x).abs() < 1e-5);
    assert!((scene[0].rotation - projected.rotation).abs() < 1e-5);
    assert_eq!(e.project.bones[0].rotation, 90.);
}

#[test]
fn cycles_invalid_lengths_and_animated_binding_do_not_change_history() {
    let mut e = rig_editor();
    e.add_bone(false);
    e.add_bone(true);
    let before = e.project.clone();
    let steps = e.history_steps;
    let mut bad = before.clone();
    bad.bones[0].parent_id = Some(bad.bones[1].id.clone());
    e.commit(bad);
    let mut bad = before.clone();
    bad.bones[0].length = 0.;
    e.commit(bad);
    assert_eq!(e.project, before);
    assert_eq!(e.history_steps, steps);
    e.project.nodes[0].locked = true;
    e.bind_selected(true);
    assert!(e.project.nodes[0].bone_id.is_none());
    e.project.nodes[0].locked = false;
    e.project.clips = demo().clips;
    e.project.clips[0].tracks[0].node_id = "limb".into();
    let before = e.project.clone();
    e.bind_selected(true);
    assert_eq!(e.project, before);
    assert_eq!(e.history_steps, steps);
}

#[test]
fn static_export_does_not_apply_binding_twice() {
    let mut e = rig_editor();
    e.add_bone(false);
    e.bind_selected(true);
    e.project.bones[0].rotation = 30.;
    let expected = e.evaluated()[0].transform;
    let path =
        std::env::temp_dir().join(format!("splinely-bone-snapshot-{}.svg", std::process::id()));
    e.export_path = path.to_string_lossy().into();
    e.export(false);
    let svg = fs::read_to_string(&path).unwrap();
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let shape = xml
        .descendants()
        .find(|n| n.attribute("id") == Some("limb"))
        .unwrap();
    assert_eq!(
        shape.attribute("transform").unwrap(),
        format!(
            "translate({} {}) rotate({}) scale({} {})",
            expected.x, expected.y, expected.rotation, expected.scale_x, expected.scale_y
        )
    );
    assert!(!svg.contains("<script"));
    fs::remove_file(path).unwrap();
}

#[test]
fn fit_and_visibility_keep_native_preview_consistent() {
    assert!((fit_zoom(Vec2::new(816., 616.), 800., 600.) - 1.).abs() < 1e-6);
    assert_eq!(fit_zoom(Vec2::new(1., 1.), 800., 600.), MIN_ZOOM);
    let mut node = Node::circle("hidden", 10., 10., 5.);
    node.visible = false;
    assert!(project_node(&node).is_none());
}

#[test]
fn bones_workspace_draws_and_joint_pick_selects_without_document_mutation() {
    let mut e = rig_editor();
    e.add_bone(false);
    e.tab = Tab::Bones;
    e.zoom = 1.;
    let bone = e.project.bones[0].clone();
    e.selected_bone = None;
    let before = e.project.clone();
    let ctx = egui::Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            assert!(e.bone_guides(
                ui.painter(),
                Pos2::ZERO,
                Some(Vec2::new(bone.x as f32, bone.y as f32))
            ));
            e.bones_ui(ui);
            e.canvas(ui);
        });
    });
    assert_eq!(e.selected_bone.as_deref(), Some(bone.id.as_str()));
    assert_eq!(e.project, before);
}

/// Scene transforms of the rig example's nodes while `wave` plays at `t`.
fn rig_frame(project: &Project, t: f64) -> Vec<Transform> {
    let context = EvaluationContext {
        clips: Some(vec![ClipPlayback {
            clip_id: "wave".into(),
            time: t,
        }]),
        ..Default::default()
    };
    project
        .evaluate_with_context(t, &context)
        .unwrap()
        .into_iter()
        .map(|n| n.transform)
        .collect()
}

fn rig_example() -> Editor {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/rig.splinely.json"
    );
    let mut e = Editor {
        project: Project::load_file(path).unwrap(),
        ..Editor::default()
    };
    e.snap_grid = false;
    e
}

#[test]
fn dragging_a_box_selected_rig_while_animated_moves_it_once() {
    let mut e = rig_example();
    let before = e.project.clone();
    let ids: Vec<String> = e.project.nodes.iter().map(|n| n.id.clone()).collect();
    e.set_selection(ids);
    // Scrubbed into the clip: the displayed pose is animated.
    e.preview_animation = true;
    e.time = 0.5;
    e.drag_start = Some(e.project.clone());
    e.drag_by(Vec2::new(20., 0.));
    e.drag_by(Vec2::new(10., -5.));
    e.finish_drag();
    for t in [0., 0.25, 0.5, 1.] {
        for (a, b) in rig_frame(&before, t).iter().zip(rig_frame(&e.project, t)) {
            assert!(
                (b.x - a.x - 30.).abs() < 1e-4 && (b.y - a.y + 5.).abs() < 1e-4,
                "{a:?} {b:?} at {t}"
            );
            assert!((b.rotation - a.rotation).abs() < 1e-6);
        }
    }
    // One undo step restores everything, bones included.
    assert!(e.history.undo(&mut e.project));
    assert_eq!(e.project, before);
}

#[test]
fn dragging_one_bound_shape_in_an_animated_pose_follows_the_pointer() {
    let mut e = rig_example();
    let before = e.project.clone();
    e.set_selection(vec!["right-forearm-shape".into()]);
    e.preview_animation = true;
    e.time = 0.5;
    e.drag_start = Some(e.project.clone());
    e.drag_by(Vec2::new(15., 0.));
    e.finish_drag();
    assert_eq!(e.project.bones, before.bones);
    let index = before
        .nodes
        .iter()
        .position(|n| n.id == "right-forearm-shape")
        .unwrap();
    let (a, b) = (
        rig_frame(&before, 0.5)[index],
        rig_frame(&e.project, 0.5)[index],
    );
    assert!(
        (b.x - a.x - 15.).abs() < 1e-4 && (b.y - a.y).abs() < 1e-4,
        "{a:?} {b:?}"
    );
}

#[test]
fn rig_selections_scale_uniformly_and_snap_by_the_root() {
    let mut e = rig_example();
    let ids: Vec<String> = e.project.nodes.iter().map(|n| n.id.clone()).collect();
    e.set_selection(ids);
    let scene = e.evaluate_scene(&EvaluationContext::default());
    let (_, uniform_only) = e.handle_bounds(&scene).unwrap();
    assert!(uniform_only);
    e.snap_grid = true;
    e.drag_start = Some(e.project.clone());
    e.drag_by(Vec2::new(3.4, 0.));
    e.finish_drag();
    let torso = e.project.bones.iter().find(|b| b.id == "torso").unwrap();
    assert_eq!((torso.x, torso.y), (320., 250.));
    let original = rig_example().project;
    for (a, b) in original.nodes.iter().zip(&e.project.nodes) {
        if a.bone_id.is_some() {
            assert_eq!(a.transform, b.transform, "{}", a.id);
        }
    }
}

fn chain_editor() -> Editor {
    let mut e = rig_editor();
    e.project.bones = vec![
        Bone {
            id: "upper".into(),
            parent_id: None,
            x: 0.,
            y: 0.,
            rotation: 0.,
            length: 50.,
        },
        Bone {
            id: "lower".into(),
            parent_id: Some("upper".into()),
            x: 0.,
            y: 0.,
            rotation: 30.,
            length: 50.,
        },
    ];
    e
}

#[test]
fn pinning_and_dragging_the_ik_target_is_one_undo_step_each() {
    let mut e = chain_editor();
    e.selected_bone = Some("lower".into());
    e.ik_chain = 2;
    e.pin_selected_bone();
    assert_eq!(e.project.ik_constraints.len(), 1);
    let target = e.selected_bone.clone().unwrap();
    let goal = e
        .project
        .bones
        .iter()
        .find(|b| b.id == target)
        .unwrap()
        .clone();
    let steps = e.history_steps;
    assert!(e.begin_rig_gesture(Vec2::new(goal.x as f32, goal.y as f32), false));
    e.rig_gesture_update(Vec2::new(goal.x as f32 - 20., goal.y as f32 + 5.), false);
    e.finish_rig_gesture();
    assert_eq!(e.history_steps, steps + 1);
    let poses = e
        .project
        .evaluate_bones(0., &EvaluationContext::default())
        .unwrap();
    let lower = poses.iter().find(|p| p.id == "lower").unwrap();
    let (s, c) = lower.rotation.to_radians().sin_cos();
    let tip = (lower.x + c * lower.length, lower.y + s * lower.length);
    assert!(
        (tip.0 - goal.x + 20.).abs() < 1e-3 && (tip.1 - goal.y - 5.).abs() < 1e-3,
        "{tip:?}"
    );
    assert!(e.history.undo(&mut e.project));
    assert_eq!(
        e.project.bones.iter().find(|b| b.id == target).unwrap().x,
        goal.x
    );
}

#[test]
fn dragging_a_child_joint_turns_its_parent() {
    let mut e = chain_editor();
    let joint = e
        .project
        .evaluate_bones(0., &EvaluationContext::default())
        .unwrap()[1]
        .clone();
    assert!(e.begin_rig_gesture(Vec2::new(joint.x as f32, joint.y as f32), false));
    e.rig_gesture_update(Vec2::new(0., 50.), false);
    e.finish_rig_gesture();
    assert!((e.project.bones[0].rotation - 90.).abs() < 1e-3);
}

#[test]
fn skinning_and_brushing_weights_from_the_bones_tab() {
    let mut e = chain_editor();
    e.project.nodes = vec![Node::rect("limb", 0., -5., 100., 10.)];
    e.selected = Some("limb".into());
    e.selected_bone = Some("lower".into());
    e.project.bones[1].rotation = 0.;
    e.skin_selected();
    let skin = e.project.nodes[0].skin.clone().expect("skinned");
    assert_eq!(skin.bones.len(), 2);
    e.weight_brush = true;
    e.brush_radius = 30.;
    e.brush_amount = 0.5;
    let steps = e.history_steps;
    assert!(e.begin_rig_gesture(Vec2::new(0., 0.), false));
    e.rig_gesture_update(Vec2::new(5., 0.), false);
    e.finish_rig_gesture();
    assert_eq!(e.history_steps, steps + 1);
    let after = e.project.nodes[0].skin.clone().unwrap();
    let lower = |s: &Skin| s.bones.iter().find(|b| b.bone == "lower").unwrap().weights[0];
    assert!(lower(&after) > lower(&skin));
    // Alt subtracts again.
    assert!(e.begin_rig_gesture(Vec2::new(0., 0.), true));
    e.finish_rig_gesture();
    assert!(lower(e.project.nodes[0].skin.as_ref().unwrap()) < lower(&after));
}
