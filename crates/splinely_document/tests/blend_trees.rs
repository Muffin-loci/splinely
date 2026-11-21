//! General blend trees: semantics, validation and the shared fixture whose
//! expected values the browser runtime test (`runtime/tests/blend-trees.test.cjs`)
//! also checks.
use splinely_document::blend_tree::{blend1d_weights, blend2d_weights, sync_group_durations};
use splinely_document::*;
use std::collections::BTreeMap;

fn fixture() -> Project {
    Project::from_json(include_str!(
        "../../../runtime/tests/fixtures/blend-trees.json"
    ))
    .unwrap()
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} != {b}");
}

fn local_bone(p: &Project, ctx: &EvaluationContext, t: f64, id: &str) -> (f64, f64) {
    // World poses: root has no parent, arm hangs at root's tip.
    let poses = p.evaluate_bones(t, ctx).unwrap();
    let pose = poses.iter().find(|b| b.id == id).unwrap();
    (pose.x, pose.rotation)
}

fn node<'a>(nodes: &'a [Node], id: &str) -> &'a Node {
    nodes.iter().find(|n| n.id == id).unwrap()
}

#[test]
fn weights_1d_are_piecewise_linear_and_clamped() {
    assert_eq!(blend1d_weights(&[0., 1.], 0.25), vec![0.75, 0.25]);
    assert_eq!(blend1d_weights(&[2., 0., 1.], 1.5), vec![0.5, 0., 0.5]);
    assert_eq!(blend1d_weights(&[0., 1.], -3.), vec![1., 0.]);
    assert_eq!(blend1d_weights(&[0., 1.], 9.), vec![0., 1.]);
    assert_eq!(blend1d_weights(&[4.], 0.), vec![1.]);
    let w = blend2d_weights(&[[0., 0.], [2., 0.]], [1., 0.]);
    close(w[0], 0.5);
    assert_eq!(
        blend2d_weights(&[[0., 0.], [2., 0.]], [2., 0.]),
        vec![0., 1.]
    );
}

#[test]
fn fixture_matches_hand_computed_pose() {
    let p = fixture();
    let ctx = EvaluationContext::default();
    // Sync group: (1 + 2) / 2 = 1.5 s, so t = 0.75 is phase 0.5.
    let lengths = sync_group_durations(&p, &p.blend_trees[0], &BTreeMap::new());
    close(lengths["feet"], 1.5);
    let (x, rotation) = local_bone(&p, &ctx, 0.75, "root");
    close(x, 12.5);
    close(rotation, 10.0);
    let (_, arm) = local_bone(&p, &ctx, 0.75, "arm");
    // blend 22.5 (walk lacks the channel: value under the tree), masked wave layer at 0.5 → 33.75, plus root 10.
    close(arm, 33.75 + 10.0);
    let nodes = p.evaluate(0.75).unwrap();
    let boxed = node(&nodes, "box");
    close(boxed.style.opacity, 0.75);
    close(boxed.transform.x, 7.0);
    close(boxed.transform.y, 0.0); // masked out
}

#[test]
fn parameters_weights_and_phases_come_from_the_context() {
    let p = fixture();
    let mut ctx = EvaluationContext::default();
    ctx.variables.insert("speed".into(), serde_json::json!(1));
    ctx.variables.insert("lean".into(), serde_json::json!(0));
    ctx.variables.insert("wave".into(), serde_json::json!(0));
    // Only run contributes; its group length is 2 s.
    let (x, rotation) = local_bone(&p, &ctx, 0.5, "root");
    close(x, 10.0);
    close(rotation, 0.0);
    ctx.trees.phases.insert("loco/feet".into(), 0.75);
    close(local_bone(&p, &ctx, 0.5, "root").0, 30.0);
    // Tree weight mixes over the pose underneath (the rest pose here).
    ctx.trees.weights.insert("loco".into(), 0.5);
    close(local_bone(&p, &ctx, 0.5, "root").0, 15.0);
    // Explicit playback selection replaces autoplay; empty = no tree.
    ctx.trees.trees = Some(vec![]);
    close(local_bone(&p, &ctx, 0.5, "root").0, 0.0);
    ctx.trees.trees = Some(vec![TreePlayback {
        tree_id: "nope".into(),
        time: 0.,
    }]);
    assert!(p.evaluate_bones(0.5, &ctx).is_err());
}

#[test]
fn validation_rejects_bad_trees() {
    let base = fixture();
    let broken = |edit: &dyn Fn(&mut Project)| {
        let mut p = base.clone();
        edit(&mut p);
        p.validate().unwrap_err().0
    };
    assert!(broken(&|p| p.clips[0].autoplay = true).contains("autoplay"));
    assert!(broken(&|p| {
        p.variables
            .insert("speed".into(), serde_json::json!("fast"));
    })
    .contains("numeric variable"));
    assert!(broken(&|p| p.blend_trees[0].weight = 2.0).contains("0..1"));
    assert!(broken(&|p| {
        if let BlendNode::Layers { layers } = &mut p.blend_trees[0].root {
            layers[1].mask = Some(BlendMask {
                targets: vec!["ghost".into()],
                descendants: true,
            });
        }
    })
    .contains("mask target ghost"));
    assert!(broken(&|p| {
        p.blend_trees[0].root = BlendNode::Clip {
            clip_id: "missing".into(),
            speed: 1.0,
            sync_group: None,
        }
    })
    .contains("unknown clip"));
    assert!(broken(&|p| {
        p.blend_trees[0].root = BlendNode::Blend1d {
            parameter: "speed".into(),
            children: vec![],
        }
    })
    .contains("1..256"));
    assert!(broken(&|p| {
        p.blend_trees[0].id = "walk".into();
    })
    .contains("duplicate ID"));
}

#[test]
fn additive_branches_refuse_paths_and_gradients() {
    let mut p = fixture();
    p.nodes.push(Node::new(
        "shape",
        NodeKind::Path {
            d: "M0 0 L1 1".into(),
            bounds: [0., 0., 1., 1.],
            evenodd: false,
        },
    ));
    p.clips[2].tracks.push(Track {
        node_id: "shape".into(),
        property: Property::D,
        keyframes: vec![Keyframe {
            time: 0.,
            value: AnimValue::Path("M0 0 L2 2".into()),
            easing: Easing::Linear,
        }],
    });
    assert!(p.validate().unwrap_err().0.contains("additive branches"));
}

#[test]
fn nested_blends_and_json_round_trip() {
    let mut p = fixture();
    p.variables.insert("turn".into(), serde_json::json!(0));
    p.blend_trees.push(BlendTree {
        id: "nested".into(),
        autoplay: false,
        weight: 1.0,
        root: BlendNode::Blend2d {
            parameters: ["speed".into(), "turn".into()],
            children: vec![
                Blend2dChild {
                    position: [0., 0.],
                    node: BlendNode::Blend1d {
                        parameter: "speed".into(),
                        children: vec![Blend1dChild {
                            position: 0.,
                            node: BlendNode::Clip {
                                clip_id: "walk".into(),
                                speed: 2.0,
                                sync_group: None,
                            },
                        }],
                    },
                },
                Blend2dChild {
                    position: [1., 0.],
                    node: BlendNode::Clip {
                        clip_id: "run".into(),
                        speed: 1.0,
                        sync_group: None,
                    },
                },
            ],
        },
    });
    p.validate().unwrap();
    let json = p.to_json().unwrap();
    assert!(json.contains("\"type\": \"blend2d\""));
    assert!(!json.contains("\"speed\": 1.0"), "defaults are omitted");
    let back = Project::from_json(&json).unwrap();
    assert_eq!(back, p);
    assert_eq!(Project::from_bytes(&p.to_binary().unwrap()).unwrap(), p);
    // Only the nested tree, at speed 0.5: IDW weights .5/.5 of walk(x2 speed) and run.
    let ctx = EvaluationContext {
        trees: TreeContext {
            trees: Some(vec![TreePlayback {
                tree_id: "nested".into(),
                time: 0.25,
            }]),
            ..Default::default()
        },
        ..Default::default()
    };
    // walk at 0.5 → 5, run at 0.25 → 5 → 5.
    close(local_bone(&p, &ctx, 0.0, "root").0, 5.0);
    // Unknown fields inside tree nodes are rejected like everywhere else.
    let bad = json.replacen(
        "\"type\": \"blend2d\"",
        "\"type\": \"blend2d\", \"wobble\": 1",
        1,
    );
    assert!(Project::from_json(&bad).is_err());
}
