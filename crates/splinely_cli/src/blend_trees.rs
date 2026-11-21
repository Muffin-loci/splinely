//! Blend-tree authoring: whole trees as JSON, a 1D shortcut, inspection.
use crate::{failure, json_value, load, read_json, save_project, Result};
use clap::Subcommand;
use serde_json::{json, Value};
use splinely_document::blend_tree::{leaf_weights, sync_group_durations};
use splinely_document::{Blend1dChild, BlendNode, BlendTree};
use std::collections::BTreeMap;

#[derive(Subcommand)]
pub enum BlendTreeCommand {
    /// List trees with their leaf weights and sync-group lengths at the authored variables.
    List { input: String },
    /// Create/replace a tree from a root-node JSON (text or `@FILE`).
    Set {
        input: String,
        #[arg(long)]
        id: String,
        /// Root node JSON, e.g. '{"type":"clip","clipId":"walk"}', or @path/to/root.json.
        #[arg(long)]
        root: String,
        #[arg(long)]
        autoplay: bool,
        #[arg(long, default_value_t = 1.0, value_parser = crate::bones::number)]
        weight: f64,
        #[arg(long)]
        output: String,
    },
    /// Shortcut: a 1D blend of clips along one numeric variable (created at 0 if missing).
    Blend1d {
        input: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        parameter: String,
        /// CLIP:POSITION; repeat for each child.
        #[arg(long, required = true, allow_hyphen_values = true)]
        child: Vec<String>,
        /// Put every child in this sync group (normalized time).
        #[arg(long)]
        sync: Option<String>,
        #[arg(long)]
        autoplay: bool,
        #[arg(long)]
        output: String,
    },
    /// Remove a tree (its clips and variables stay).
    Remove {
        input: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        output: String,
    },
    /// Leaf weights and sync-group lengths for given parameter values (read-only).
    Weights {
        input: String,
        #[arg(long)]
        id: String,
        /// NAME=NUMBER; repeat to override variables.
        #[arg(long = "var", allow_hyphen_values = true)]
        vars: Vec<String>,
    },
}

fn parse_root(text: &str) -> Result<BlendNode> {
    let value = match text.strip_prefix('@') {
        Some(path) => read_json(path)?,
        None => json_value(text)?,
    };
    let node: BlendNode =
        serde_json::from_value(value.clone()).map_err(|e| failure("invalid_tree", e))?;
    let canonical = serde_json::to_value(&node).map_err(|e| failure("serialization_error", e))?;
    crate::check_preserved(&value, &canonical, "/root")?;
    Ok(node)
}

fn put(project: &mut splinely_document::Project, tree: BlendTree) {
    match project.blend_trees.iter_mut().find(|t| t.id == tree.id) {
        Some(existing) => *existing = tree,
        None => project.blend_trees.push(tree),
    }
}

fn describe(project: &splinely_document::Project, vars: &BTreeMap<String, Value>) -> Value {
    let trees: Vec<Value> = project
        .blend_trees
        .iter()
        .map(|t| {
            let leaves: Vec<Value> = leaf_weights(project, t, vars)
                .into_iter()
                .map(|(clip, w)| json!({"clipId":clip,"weight":w}))
                .collect();
            json!({"id":t.id,"autoplay":t.autoplay,"weight":t.weight,"leaves":leaves,
                "syncGroups":sync_group_durations(project, t, vars),"tree":t})
        })
        .collect();
    json!({"ok":true,"blendTrees":trees})
}

pub fn run(command: BlendTreeCommand) -> Result<Value> {
    match command {
        BlendTreeCommand::List { input } => {
            let project = load(&input)?;
            Ok(describe(&project, &BTreeMap::new()))
        }
        BlendTreeCommand::Set {
            input,
            id,
            root,
            autoplay,
            weight,
            output,
        } => {
            let mut project = load(&input)?;
            let root = parse_root(&root)?;
            put(
                &mut project,
                BlendTree {
                    id,
                    autoplay,
                    weight,
                    root,
                },
            );
            save_project(&project, &output)
        }
        BlendTreeCommand::Blend1d {
            input,
            id,
            parameter,
            child,
            sync,
            autoplay,
            output,
        } => {
            let mut project = load(&input)?;
            let children = child
                .iter()
                .map(|c| {
                    let (clip, position) = c.rsplit_once(':').ok_or_else(|| {
                        failure("invalid_arguments", "Child must be CLIP:POSITION")
                    })?;
                    Ok(Blend1dChild {
                        position: crate::bones::number(position)
                            .map_err(|e| failure("invalid_arguments", e))?,
                        node: BlendNode::Clip {
                            clip_id: clip.into(),
                            speed: 1.0,
                            sync_group: sync.clone(),
                        },
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            project
                .variables
                .entry(parameter.clone())
                .or_insert(json!(0));
            put(
                &mut project,
                BlendTree {
                    id,
                    autoplay,
                    weight: 1.0,
                    root: BlendNode::Blend1d {
                        parameter,
                        children,
                    },
                },
            );
            save_project(&project, &output)
        }
        BlendTreeCommand::Remove { input, id, output } => {
            let mut project = load(&input)?;
            let index = project
                .blend_trees
                .iter()
                .position(|t| t.id == id)
                .ok_or_else(|| failure("not_found", format!("No blend tree {id}")))?;
            project.blend_trees.remove(index);
            save_project(&project, &output)
        }
        BlendTreeCommand::Weights { input, id, vars } => {
            let mut project = load(&input)?;
            project.blend_trees.retain(|t| t.id == id);
            if project.blend_trees.is_empty() {
                return Err(failure("not_found", format!("No blend tree {id}")));
            }
            let mut overrides = BTreeMap::new();
            for v in vars {
                let (name, value) = v
                    .split_once('=')
                    .ok_or_else(|| failure("invalid_arguments", "--var must be NAME=NUMBER"))?;
                let n = crate::bones::number(value).map_err(|e| failure("invalid_arguments", e))?;
                overrides.insert(name.to_string(), json!(n));
            }
            Ok(describe(&project, &overrides))
        }
    }
}
