use crate::{failure, load, project_value, save_project, validated, Result};
use clap::{Subcommand, ValueEnum};
use serde_json::{json, Value};
use splinely_document::{IkConstraint, JointLimit, Node, Project, SKIN_DEFAULT_FALLOFF};

// Clap must not silently round integer tokens before model validation sees them.
pub fn number(source: &str) -> std::result::Result<f64, String> {
    crate::reject_oversized_integers(source).map_err(|e| e.message)?;
    let value: Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    let number = value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or("Expected a finite JSON number")?;
    crate::check_preserved(&value, &json!(number), "argument").map_err(|e| e.message)?;
    Ok(number)
}

#[derive(Clone, Copy, ValueEnum)]
pub enum BoneProperty {
    X,
    Y,
    Rotation,
}
impl BoneProperty {
    fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Rotation => "rotation",
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Bend {
    Positive,
    Negative,
}

fn limit(source: &str) -> std::result::Result<JointLimit, String> {
    let parts: Vec<&str> = source.split(':').collect();
    let [bone, min, max] = parts[..] else {
        return Err("expected BONE:MIN:MAX (degrees)".into());
    };
    Ok(JointLimit {
        bone: bone.into(),
        min: number(min)?,
        max: number(max)?,
    })
}

#[derive(Subcommand)]
pub enum IkCommand {
    /// Add (or replace) an IK chain solved every frame: CHAIN bones ending at
    /// --bone reach for the root of --target.
    Add {
        input: String,
        #[arg(long)]
        id: String,
        /// Last bone of the chain (its tip reaches the target).
        #[arg(long)]
        bone: String,
        #[arg(long, default_value = "2")]
        chain: u32,
        /// Bone whose root is the goal (usually an unbound root bone).
        #[arg(long)]
        target: String,
        /// Bone whose root the joints bend toward.
        #[arg(long)]
        pole: Option<String>,
        #[arg(long, value_enum, default_value = "positive")]
        bend: Bend,
        #[arg(long, default_value = "1", value_parser = number)]
        mix: f64,
        /// Joint limit BONE:MIN:MAX in local degrees (repeatable).
        #[arg(long = "limit", value_parser = limit, allow_hyphen_values = true)]
        limits: Vec<JointLimit>,
        #[arg(long)]
        output: String,
    },
    /// Pin the tip of --bone where it is now: adds an unbound target bone at
    /// the tip and an IK chain to it, so moving the parents keeps the end fixed.
    Pin {
        input: String,
        #[arg(long)]
        bone: String,
        #[arg(long, default_value = "2")]
        chain: u32,
        /// Constraint ID (default: BONE-pin).
        #[arg(long)]
        id: Option<String>,
        /// Target bone ID (default: BONE-pin-target).
        #[arg(long)]
        target_id: Option<String>,
        /// Bend direction (default: the way the chain bends now).
        #[arg(long, value_enum)]
        bend: Option<Bend>,
        #[arg(long)]
        output: String,
    },
    /// Remove an IK constraint (its target bone stays).
    Remove {
        input: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        output: String,
    },
    /// Bake a pose: rotate the chain so the tip of --bone reaches (x, y).
    Pose {
        input: String,
        #[arg(long)]
        bone: String,
        #[arg(long, default_value = "2")]
        chain: u32,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        x: f64,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        y: f64,
        #[arg(long, value_enum, default_value = "positive")]
        bend: Bend,
        #[arg(long)]
        output: String,
    },
    /// List IK constraints with their chains and solved effector positions.
    List { input: String },
}

#[derive(Subcommand)]
pub enum BoneCommand {
    /// IK chains: add, pin, remove, pose, list.
    Ik {
        #[command(subcommand)]
        command: IkCommand,
    },
    /// Skin a path (rects/circles are converted) to several bones with
    /// automatic inverse-distance weights (linear blend skinning).
    Skin {
        input: String,
        #[arg(long)]
        node: String,
        /// Comma-separated bone IDs.
        #[arg(long, value_delimiter = ',')]
        bones: Vec<String>,
        /// Exponent of the 1/distance^falloff weighting (0..16).
        #[arg(long, default_value_t = SKIN_DEFAULT_FALLOFF, value_parser = number)]
        falloff: f64,
        #[arg(long)]
        output: String,
    },
    /// Remove a node's skin (the path keeps its rest shape).
    Unskin {
        input: String,
        #[arg(long)]
        node: String,
        #[arg(long)]
        output: String,
    },
    /// Set one path point's weight for a bone; other weights rescale to 1.
    Weight {
        input: String,
        #[arg(long)]
        node: String,
        #[arg(long)]
        point: usize,
        #[arg(long)]
        bone: String,
        #[arg(long, value_parser = number)]
        weight: f64,
        #[arg(long)]
        output: String,
    },
    /// Weight brush: add --amount (negative subtracts) to a bone's weight of
    /// all points within --radius of (x, y) in the rest pose.
    Paint {
        input: String,
        #[arg(long)]
        node: String,
        #[arg(long)]
        bone: String,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        x: f64,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        y: f64,
        #[arg(long, value_parser = number)]
        radius: f64,
        #[arg(long, default_value = "0.5", value_parser = number, allow_hyphen_values = true)]
        amount: f64,
        #[arg(long)]
        output: String,
    },
    /// Print a skinned node's points (rest scene position) and weights.
    Weights {
        input: String,
        #[arg(long)]
        node: String,
    },
    /// Add a root or child bone; child offsets are relative to the parent tip.
    Add {
        input: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        parent: Option<String>,
        #[arg(long, default_value = "0", value_parser = number, allow_hyphen_values = true)]
        x: f64,
        #[arg(long, default_value = "0", value_parser = number, allow_hyphen_values = true)]
        y: f64,
        #[arg(long, default_value = "0", value_parser = number, allow_hyphen_values = true)]
        rotation: f64,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        length: f64,
        #[arg(long)]
        output: String,
    },
    /// Update a bone. --root clears its parent; omitted fields stay unchanged.
    Update {
        input: String,
        #[arg(long)]
        id: String,
        #[arg(long, conflicts_with = "root")]
        parent: Option<String>,
        #[arg(long)]
        root: bool,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        x: Option<f64>,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        y: Option<f64>,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        rotation: Option<f64>,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        length: Option<f64>,
        #[arg(long)]
        output: String,
    },
    /// Bind a node to a bone without changing its authored local transform.
    Bind {
        input: String,
        #[arg(long, alias = "nodes")]
        node: String,
        #[arg(long)]
        bone: String,
        #[arg(long)]
        output: String,
    },
    /// Insert/replace a numeric keyframe in an existing clip, sorted by time.
    Keyframe {
        input: String,
        #[arg(long)]
        bone: String,
        #[arg(long)]
        clip: String,
        #[arg(long, value_enum, default_value = "rotation")]
        property: BoneProperty,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        time: f64,
        #[arg(long, value_parser = number, allow_hyphen_values = true)]
        value: f64,
        #[arg(long)]
        output: String,
    },
}

fn find<'a>(value: &'a mut Value, collection: &str, id: &str) -> Result<&'a mut Value> {
    let ids: Vec<String> = value[collection]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    value[collection]
        .as_array_mut()
        .and_then(|items| items.iter_mut().find(|item| item["id"] == id))
        .ok_or_else(|| {
            let what = collection.trim_end_matches('s');
            crate::assist::not_found(what, id, ids.iter().map(String::as_str))
        })
}
fn edit(input: &str) -> Result<Value> {
    project_value(&load(input)?)
}
fn save(value: Value, output: &str) -> Result<Value> {
    save_project(&validated(value)?, output)
}

fn doc(e: splinely_document::DocumentError) -> crate::Failure {
    failure("validation_error", e)
}

fn tip(project: &Project, bone: &str) -> Result<[f64; 2]> {
    // Solved tip in the authored pose (runtime IK constraints included).
    let context = splinely_document::EvaluationContext {
        clips: Some(vec![]),
        ..Default::default()
    };
    let mut base = project.clone();
    base.clips.clear();
    base.state_machines.clear();
    let pose = base
        .evaluate_bones(0., &context)
        .map_err(doc)?
        .into_iter()
        .find(|p| p.id == bone)
        .ok_or_else(|| {
            crate::assist::not_found("bone", bone, project.bones.iter().map(|b| b.id.as_str()))
        })?;
    let (s, c) = pose.rotation.to_radians().sin_cos();
    Ok([pose.x + c * pose.length, pose.y + s * pose.length])
}

pub fn run_ik(command: IkCommand) -> Result<Value> {
    match command {
        IkCommand::Add {
            input,
            id,
            bone,
            chain,
            target,
            pole,
            bend,
            mix,
            limits,
            output,
        } => {
            let mut p = load(&input)?;
            p.ik_constraints.retain(|c| c.id != id);
            p.ik_constraints.push(IkConstraint {
                id,
                bone,
                chain,
                target,
                pole,
                bend_positive: matches!(bend, Bend::Positive),
                mix,
                limits,
            });
            save_project(&p, &output)
        }
        IkCommand::Pin {
            input,
            bone,
            chain,
            id,
            target_id,
            bend,
            output,
        } => {
            let mut p = load(&input)?;
            let id = id.unwrap_or_else(|| format!("{bone}-pin"));
            let target = target_id.unwrap_or_else(|| format!("{bone}-pin-target"));
            p.pin_ik(
                &bone,
                chain,
                &id,
                &target,
                bend.map(|b| matches!(b, Bend::Positive)),
            )
            .map_err(doc)?;
            save_project(&p, &output)
        }
        IkCommand::Remove { input, id, output } => {
            let mut p = load(&input)?;
            let before = p.ik_constraints.len();
            p.ik_constraints.retain(|c| c.id != id);
            if p.ik_constraints.len() == before {
                return Err(crate::assist::not_found(
                    "IK constraint",
                    &id,
                    p.ik_constraints.iter().map(|c| c.id.as_str()),
                ));
            }
            save_project(&p, &output)
        }
        IkCommand::Pose {
            input,
            bone,
            chain,
            x,
            y,
            bend,
            output,
        } => {
            let p = load(&input)?;
            let next = p
                .pose_ik_chain(&bone, chain, [x, y], matches!(bend, Bend::Positive), None)
                .map_err(doc)?;
            save_project(&next, &output)
        }
        IkCommand::List { input } => {
            let p = load(&input)?;
            let mut list = vec![];
            for c in &p.ik_constraints {
                let mut chain = vec![c.bone.clone()];
                while chain.len() < c.chain as usize {
                    let parent = p
                        .bones
                        .iter()
                        .find(|b| Some(&b.id) == chain.last())
                        .and_then(|b| b.parent_id.clone());
                    match parent {
                        Some(parent) => chain.push(parent),
                        None => break,
                    }
                }
                chain.reverse();
                list.push(json!({
                    "id": c.id, "chain": chain, "target": c.target, "pole": c.pole,
                    "bend": if c.bend_positive { "positive" } else { "negative" },
                    "mix": c.mix, "limits": c.limits, "tip": tip(&p, &c.bone)?,
                }));
            }
            Ok(json!({ "ikConstraints": list }))
        }
    }
}

pub fn run(command: BoneCommand) -> Result<Value> {
    match command {
        BoneCommand::Ik { command } => run_ik(command),
        BoneCommand::Skin {
            input,
            node,
            bones,
            falloff,
            output,
        } => {
            let mut p = load(&input)?;
            p.skin_node(&node, &bones, falloff).map_err(doc)?;
            save_project(&p, &output)
        }
        BoneCommand::Unskin {
            input,
            node,
            output,
        } => {
            let mut p = load(&input)?;
            p.unskin_node(&node).map_err(doc)?;
            save_project(&p, &output)
        }
        BoneCommand::Weight {
            input,
            node,
            point,
            bone,
            weight,
            output,
        } => {
            let mut p = load(&input)?;
            p.set_skin_weight(&node, point, &bone, weight)
                .map_err(doc)?;
            save_project(&p, &output)
        }
        BoneCommand::Paint {
            input,
            node,
            bone,
            x,
            y,
            radius,
            amount,
            output,
        } => {
            let mut p = load(&input)?;
            let touched = p
                .paint_skin_weights(&node, &bone, [x, y], radius, amount)
                .map_err(doc)?;
            let mut result = save_project(&p, &output)?;
            result["pointsPainted"] = json!(touched);
            Ok(result)
        }
        BoneCommand::Weights { input, node } => {
            let p = load(&input)?;
            let n = p.nodes.iter().find(|n| n.id == node).ok_or_else(|| {
                crate::assist::not_found("node", &node, p.nodes.iter().map(|n| n.id.as_str()))
            })?;
            let skin = n
                .skin
                .as_ref()
                .ok_or_else(|| failure("validation_error", format!("node {node} has no skin")))?;
            let points = p.skin_rest_points(&node).map_err(doc)?;
            let rows: Vec<Value> = points
                .iter()
                .enumerate()
                .map(|(i, at)| {
                    let weights: serde_json::Map<String, Value> = skin
                        .bones
                        .iter()
                        .filter(|b| b.weights[i] > 0.)
                        .map(|b| (b.bone.clone(), json!(b.weights[i])))
                        .collect();
                    json!({ "point": i, "at": at, "weights": weights })
                })
                .collect();
            Ok(
                json!({ "node": node, "bones": skin.bones.iter().map(|b| json!({"bone": b.bone, "bind": b.bind})).collect::<Vec<_>>(), "points": rows }),
            )
        }
        BoneCommand::Add {
            input,
            id,
            parent,
            x,
            y,
            rotation,
            length,
            output,
        } => {
            let mut value = edit(&input)?;
            value["bones"].as_array_mut().ok_or_else(|| failure("invalid_project", "Core bone schema is unavailable"))?
                .push(json!({"id":id,"parentId":parent,"x":x,"y":y,"rotation":rotation,"length":length}));
            save(value, &output)
        }
        BoneCommand::Update {
            input,
            id,
            parent,
            root,
            x,
            y,
            rotation,
            length,
            output,
        } => {
            let mut value = edit(&input)?;
            let bone = find(&mut value, "bones", &id)?;
            if root {
                bone["parentId"] = Value::Null;
            } else if let Some(parent) = parent {
                bone["parentId"] = json!(parent);
            }
            for (field, number) in [
                ("x", x),
                ("y", y),
                ("rotation", rotation),
                ("length", length),
            ] {
                if let Some(number) = number {
                    bone[field] = json!(number);
                }
            }
            save(value, &output)
        }
        BoneCommand::Bind {
            input,
            node,
            bone,
            output,
        } => {
            let mut value = edit(&input)?;
            find(&mut value, "bones", &bone)?;
            find(&mut value, "nodes", &node)?["boneId"] = json!(bone);
            save(value, &output)
        }
        BoneCommand::Keyframe {
            input,
            bone,
            clip,
            property,
            time,
            value: number,
            output,
        } => {
            let mut value = edit(&input)?;
            find(&mut value, "bones", &bone)?;
            let clip = find(&mut value, "clips", &clip)?;
            if time < 0.0 || time > clip["duration"].as_f64().unwrap_or(0.0) {
                return Err(failure(
                    "invalid_time",
                    "Keyframe time must be within clip duration",
                ));
            }
            let tracks = clip["tracks"]
                .as_array_mut()
                .expect("validated clip tracks");
            let index = tracks
                .iter()
                .position(|t| t["nodeId"] == bone && t["property"] == property.name())
                .unwrap_or_else(|| {
                    tracks.push(json!({"nodeId":bone,"property":property.name(),"keyframes":[]}));
                    tracks.len() - 1
                });
            let keys = tracks[index]["keyframes"]
                .as_array_mut()
                .expect("validated keyframes");
            let key = json!({"time":time,"value":{"type":"number","value":number},"easing":{"type":"linear"}});
            if let Some(existing) = keys.iter_mut().find(|k| k["time"].as_f64() == Some(time)) {
                *existing = key;
            } else {
                keys.push(key);
            }
            keys.sort_by(|a, b| {
                a["time"]
                    .as_f64()
                    .unwrap()
                    .total_cmp(&b["time"].as_f64().unwrap())
            });
            save(value, &output)
        }
    }
}

pub fn rig_demo() -> Result<Project> {
    let mut project = Project {
        name: "Pivot-style bone demo".into(),
        width: 640.0,
        height: 480.0,
        ..Project::default()
    };
    project
        .nodes
        .push(Node::rect("background", 0.0, 0.0, 640.0, 480.0));
    let definitions = [
        ("torso", None, 320.0, 245.0, -90.0, 95.0),
        ("neck", Some("torso"), 0.0, 0.0, 0.0, 25.0),
        ("left-arm", Some("torso"), 0.0, 0.0, -135.0, 65.0),
        ("left-forearm", Some("left-arm"), 0.0, 0.0, -25.0, 55.0),
        ("right-arm", Some("torso"), 0.0, 0.0, 135.0, 65.0),
        ("right-forearm", Some("right-arm"), 0.0, 0.0, 25.0, 55.0),
        ("left-thigh", None, 320.0, 245.0, 115.0, 80.0),
        ("left-shin", Some("left-thigh"), 0.0, 0.0, -20.0, 75.0),
        ("right-thigh", None, 320.0, 245.0, 65.0, 80.0),
        ("right-shin", Some("right-thigh"), 0.0, 0.0, 20.0, 75.0),
    ];
    for (id, _, _, _, _, length) in definitions {
        project
            .nodes
            .push(Node::rect(format!("{id}-shape"), 0.0, -5.0, length, 10.0));
    }
    project.nodes.push(Node::circle("head", 25.0, 0.0, 22.0));
    let mut value = project_value(&project)?;
    value["bones"] = json!(definitions.iter().map(|(id, parent, x, y, rotation, length)|
        json!({"id":id,"parentId":parent,"x":x,"y":y,"rotation":rotation,"length":length})).collect::<Vec<_>>());
    value["nodes"][0]["style"]["fill"] = json!({"r":0.95,"g":0.96,"b":0.98,"a":1.0});
    for (index, (id, _, _, _, _, _)) in definitions.iter().enumerate() {
        value["nodes"][index + 1]["boneId"] = json!(id);
        value["nodes"][index + 1]["style"]["fill"] = json!({"r":0.12,"g":0.22,"b":0.4,"a":1.0});
    }
    value["nodes"][11]["boneId"] = json!("neck");
    value["clips"] = json!([{"id":"wave","name":"Wave","duration":2.0,"looping":true,"autoplay":true,
    "tracks":[{"nodeId":"right-forearm","property":"rotation","keyframes":[
        {"time":0.0,"value":{"type":"number","value":25.0}},
        {"time":1.0,"value":{"type":"number","value":-110.0}},
        {"time":2.0,"value":{"type":"number","value":25.0}}
    ]}]}]);
    validated(value)
}
