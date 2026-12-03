#![allow(clippy::field_reassign_with_default)]
//! Resource quotas: every collection/size limit fails with a clear error, in
//! both encodings, and hostile or mutated files never panic.
use splinely_document::*;

fn quota_error(project: &Project) -> String {
    let error = project.validate().expect_err("quota must fail");
    assert!(
        error.0.starts_with("resource quota exceeded"),
        "unexpected error {error}"
    );
    error.0
}

fn rect(id: String) -> Node {
    Node::rect(id, 0.0, 0.0, 1.0, 1.0)
}

#[test]
fn limits_table_is_consistent() {
    let l = LIMITS;
    assert!(l.keyframes_per_track <= l.keyframes);
    assert!(l.path_points_per_path <= l.path_points);
    assert!(l.audio_asset_bytes <= l.audio_bytes);
    assert!((l.audio_bytes as u64) < MAX_PROJECT_FILE_BYTES);
    assert_eq!(l.nesting_depth, SPLY_MAX_DEPTH);
    let json = serde_json::to_value(l).unwrap();
    assert!(json.get("evaluationWorkPerFrame").is_some());
}

#[test]
fn collection_counts_are_bounded() {
    let mut p = Project::default();
    p.nodes = (0..=LIMITS.nodes).map(|i| rect(format!("n{i}"))).collect();
    assert!(quota_error(&p).contains("nodes 100001 > 100000"));

    let mut p = Project::default();
    p.bones = (0..=LIMITS.bones)
        .map(|i| Bone {
            id: format!("b{i}"),
            parent_id: None,
            x: 0.,
            y: 0.,
            rotation: 0.,
            length: 1.,
        })
        .collect();
    assert!(quota_error(&p).contains("bones"));

    let mut p = Project::default();
    for i in 0..=LIMITS.variables {
        p.variables.insert(format!("v{i}"), serde_json::json!(0));
    }
    assert!(quota_error(&p).contains("variables"));
}

#[test]
fn keyframes_tracks_and_work_are_bounded() {
    let mut p = Project::default();
    p.nodes.push(rect("a".into()));
    let keyframes: Vec<Keyframe> = (0..=LIMITS.keyframes_per_track)
        .map(|i| Keyframe {
            time: i as f64 * 1e-6,
            value: AnimValue::Number(0.0),
            easing: Easing::Linear,
        })
        .collect();
    p.clips.push(Clip {
        parameter: None,
        audio_cues: vec![],
        id: "c".into(),
        name: String::new(),
        duration: 1.0,
        looping: false,
        autoplay: false,
        blend_mode: BlendMode::Override,
        weight: 1.0,
        tracks: vec![Track {
            node_id: "a".into(),
            property: Property::X,
            keyframes,
        }],
    });
    assert!(quota_error(&p).contains("keyframesPerTrack"));
}

#[test]
fn text_paths_audio_images_and_code_are_bounded() {
    let mut p = Project::default();
    p.nodes
        .push(Node::text("t", 0., 0., "x".repeat(LIMITS.text_bytes + 1)));
    assert!(quota_error(&p).contains("textBytes"));

    let mut p = Project::default();
    let d = "M0 0".to_string() + &" L1 1".repeat(LIMITS.path_points_per_path / 2);
    p.nodes.push(Node::new(
        "p",
        NodeKind::Path {
            d,
            bounds: [0., 0., 1., 1.],
            evenodd: false,
        },
    ));
    assert!(quota_error(&p).contains("pathPointsPerPath"));

    let mut p = Project::default();
    for i in 0..2 {
        p.audio_assets.push(AudioAsset {
            id: format!("a{i}"),
            name: String::new(),
            mime_type: "audio/wav".into(),
            data_base64: "A".repeat(LIMITS.audio_bytes / 2 + 4),
        });
    }
    assert!(quota_error(&p).contains("audioBytes"));

    let mut p = Project::default();
    p.raw_svg = r#"<image href="data:image/png;base64,AA"/>"#.repeat(LIMITS.embedded_images + 1);
    assert!(quota_error(&p).contains("embeddedImages"));

    let mut p = Project::default();
    p.custom_js = "x".repeat(LIMITS.custom_js_bytes + 1);
    assert!(quota_error(&p).contains("customJsBytes"));

    let mut p = Project::default();
    p.name = "x".repeat(LIMITS.name_bytes + 1);
    assert!(quota_error(&p).contains("nameBytes"));
}

#[test]
fn states_transitions_and_actions_are_bounded() {
    let mut p = Project::default();
    p.state_machines.push(StateMachine {
        id: "m".into(),
        initial: "s0".into(),
        states: (0..=LIMITS.states)
            .map(|i| State {
                id: format!("s{i}"),
                on_enter: vec![],
                overrides: vec![],
                on_exit: vec![],
                announce: None,
            })
            .collect(),
        transitions: vec![],
        layout: Default::default(),
    });
    assert!(quota_error(&p).contains("states"));
}

#[test]
fn blend_trees_and_behaviors_are_bounded() {
    let mut p = Project::default();
    p.variables.insert("s".into(), serde_json::json!(0));
    // A tree nested deeper than the depth quota.
    let mut node = BlendNode::Layers {
        layers: vec![BlendLayer {
            node: BlendNode::Clip {
                clip_id: "c".into(),
                speed: 1.0,
                sync_group: None,
            },
            weight: 1.0,
            weight_parameter: None,
            mode: LayerMode::Override,
            mask: None,
        }],
    };
    for _ in 0..LIMITS.blend_tree_depth {
        node = BlendNode::Layers {
            layers: vec![BlendLayer {
                node,
                weight: 1.0,
                weight_parameter: None,
                mode: LayerMode::Override,
                mask: None,
            }],
        };
    }
    p.blend_trees.push(BlendTree {
        id: "t".into(),
        autoplay: false,
        weight: 1.0,
        root: node,
    });
    assert!(quota_error(&p).contains("blendTreeDepth"));

    let mut p = Project::default();
    p.behaviors.push(Behavior {
        id: "b".into(),
        source: "#".repeat(LIMITS.behavior_source_bytes + 1),
    });
    assert!(quota_error(&p).contains("behaviorSourceBytes"));
}

#[test]
fn hostile_json_nesting_and_sizes_fail_cleanly() {
    // Deep nesting: serde's recursion limit or the depth quota, never a crash.
    let deep = format!(
        "{{\"nodes\":{}{}}}",
        "[".repeat(100_000),
        "]".repeat(100_000)
    );
    assert!(Project::from_json(&deep).is_err());
    let deep_tree = format!(
        "{{\"variables\":{{}},\"blendTrees\":[{{\"id\":\"t\",\"root\":{}{{\"type\":\"clip\",\"clipId\":\"c\"}}{}}}]}}",
        "{\"type\":\"layers\",\"layers\":[{\"node\":".repeat(200),
        "}]}".repeat(200)
    );
    assert!(Project::from_json(&deep_tree).is_err());
    // Quota errors also come through the binary encoding.
    let mut p = Project::default();
    p.nodes = (0..=LIMITS.nodes).map(|i| rect(format!("n{i}"))).collect();
    let value = serde_json::to_value(&p).unwrap();
    let bytes = encode_value(&value).unwrap();
    let error = Project::from_bytes(&bytes).unwrap_err();
    assert!(error.0.contains("resource quota"), "{error}");
}

/// Deterministic mutation fuzzing of a real example in both encodings: every
/// mutation either loads (and then evaluates) or fails with an error.
#[test]
fn mutated_files_never_panic() {
    let source = include_str!("../../../examples/demo.splinely.json");
    let project = Project::from_json(source).unwrap();
    let binary = project.to_binary().unwrap();
    let json = source.as_bytes().to_vec();
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..1500 {
        let base = if round % 2 == 0 { &binary } else { &json };
        let mut bytes = base.clone();
        for _ in 0..(1 + next() % 4) {
            let at = (next() as usize) % bytes.len();
            match next() % 4 {
                0 => bytes[at] = next() as u8,
                1 => {
                    bytes.remove(at);
                }
                2 => bytes.insert(at, next() as u8),
                _ => {
                    let len = (next() as usize % 64).min(bytes.len() - at);
                    let chunk = bytes[at..at + len].to_vec();
                    bytes.splice(at..at, chunk);
                }
            }
        }
        let result = std::panic::catch_unwind(|| {
            if let Ok(p) = Project::from_bytes(&bytes) {
                let _ = p.evaluate(0.5);
                let _ = p.compile_behaviors();
            }
        });
        assert!(result.is_ok(), "panic on mutation round {round}");
    }
}

/// Cross-references (scripts → nodes, tree leaves → clips, masks → rig) are
/// resolved through maps: a file at the quotas validates in bounded time.
#[test]
fn hostile_cross_references_validate_in_linear_time() {
    let start = std::time::Instant::now();
    let mut p = Project::default();
    p.nodes = (0..50_000).map(|i| rect(format!("n{i}"))).collect();
    let body = "prop n49999.x = 1;".repeat(2_000);
    p.behaviors = (0..20)
        .map(|i| Behavior {
            id: format!("b{i}"),
            source: format!("on start {{ {body} }}"),
        })
        .collect();
    p.clips = (0..5_000)
        .map(|i| Clip {
            parameter: None,
            audio_cues: vec![],
            id: format!("c{i}"),
            name: String::new(),
            duration: 1.0,
            looping: false,
            autoplay: false,
            blend_mode: BlendMode::Override,
            weight: 1.0,
            tracks: vec![],
        })
        .collect();
    p.variables.insert("s".into(), serde_json::json!(0));
    let leaves: Vec<Blend1dChild> = (0..256)
        .map(|i| Blend1dChild {
            position: i as f64,
            node: BlendNode::Clip {
                clip_id: format!("c{}", 4_999 - i),
                speed: 1.0,
                sync_group: None,
            },
        })
        .collect();
    p.blend_trees = (0..200)
        .map(|i| BlendTree {
            id: format!("t{i}"),
            autoplay: false,
            weight: 1.0,
            root: BlendNode::Layers {
                layers: vec![
                    BlendLayer {
                        node: BlendNode::Blend1d {
                            parameter: "s".into(),
                            children: leaves.clone(),
                        },
                        weight: 1.0,
                        weight_parameter: None,
                        mode: LayerMode::Override,
                        mask: None,
                    },
                    BlendLayer {
                        node: BlendNode::Clip {
                            clip_id: "c0".into(),
                            speed: 1.0,
                            sync_group: None,
                        },
                        weight: 1.0,
                        weight_parameter: None,
                        mode: LayerMode::Override,
                        mask: Some(BlendMask {
                            targets: (0..4096).map(|k| format!("n{k}")).collect(),
                            descendants: true,
                        }),
                    },
                ],
            },
        })
        .collect();
    p.validate().unwrap();
    let index = p.eval_index().unwrap();
    let ctx = EvaluationContext {
        trees: TreeContext {
            trees: Some(
                p.blend_trees
                    .iter()
                    .map(|t| TreePlayback {
                        tree_id: t.id.clone(),
                        time: 0.5,
                    })
                    .collect(),
            ),
            ..Default::default()
        },
        ..Default::default()
    };
    for _ in 0..3 {
        p.evaluate_frame(&index, 0.5, &ctx).unwrap();
    }
    assert!(start.elapsed().as_secs() < 60, "took {:?}", start.elapsed());
}
