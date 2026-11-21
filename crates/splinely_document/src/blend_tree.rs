//! General blend trees: nested 1D/2D blends, additive branches, masked layers
//! and sync groups with normalized time. See `BLENDING_SPEC.md` ("Blend trees").
//!
//! A tree evaluates to a *pose*: values for the channels (target + property)
//! its clip leaves animate. Channels a branch does not animate use the value
//! *under the tree* (after states and the ordinary clip stack). The pose is
//! then mixed over that value with the tree weight. Additive references are the
//! immutable document rest pose, exactly like additive clips.
use crate::animation::{clip_time, get_target, sample_track, set_target, EvalIndex, TargetRef};
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

fn one() -> f64 {
    1.0
}
fn is_one(v: &f64) -> bool {
    *v == 1.0
}

/// A named tree of blend nodes, played on its own clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendTree {
    pub id: String,
    /// Start with the scene (like clip autoplay). Otherwise hosts start it.
    #[serde(default)]
    pub autoplay: bool,
    /// Mix of the whole tree over the pose underneath it (0..1).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub weight: f64,
    pub root: BlendNode,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BlendNode {
    /// Samples a clip's tracks on the tree clock (times `speed`).
    Clip {
        clip_id: String,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        speed: f64,
        /// Leaves sharing a group advance one normalized phase (0..1) whose
        /// length is the weight-averaged duration of the contributing members.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sync_group: Option<String>,
    },
    /// Piecewise-linear blend along one numeric variable.
    #[serde(rename = "blend1d")]
    Blend1d {
        parameter: String,
        children: Vec<Blend1dChild>,
    },
    /// Inverse-distance blend over two numeric variables (as blend spaces).
    #[serde(rename = "blend2d")]
    Blend2d {
        parameters: [String; 2],
        children: Vec<Blend2dChild>,
    },
    /// `base + weight * (additive - rest)` for every channel `additive` animates.
    Additive {
        base: Box<BlendNode>,
        additive: Box<BlendNode>,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        weight: f64,
        /// Numeric variable (clamped to 0..1) that replaces `weight` when set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weight_parameter: Option<String>,
    },
    /// Base layer plus override/additive layers, each optionally masked.
    Layers { layers: Vec<BlendLayer> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Blend1dChild {
    pub position: f64,
    pub node: BlendNode,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Blend2dChild {
    pub position: [f64; 2],
    pub node: BlendNode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LayerMode {
    #[default]
    Override,
    Additive,
}
fn is_default_mode(m: &LayerMode) -> bool {
    *m == LayerMode::Override
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendLayer {
    pub node: BlendNode,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub weight: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight_parameter: Option<String>,
    #[serde(default, skip_serializing_if = "is_default_mode")]
    pub mode: LayerMode,
    /// Only these targets are affected by the layer (all when absent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<BlendMask>,
}

/// A subset of the rig: node, bone or group IDs. Bones include their
/// descendant bones and the nodes bound to any of them; groups include every
/// nested member node and their rig bones; `descendants: false` keeps only the
/// listed bones themselves (and their bound nodes).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendMask {
    pub targets: Vec<String>,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub descendants: bool,
}
fn yes() -> bool {
    true
}
fn is_yes(v: &bool) -> bool {
    *v
}

/// Limits specific to tree nodes (collection totals live in `limits::LIMITS`).
pub const MAX_BLEND_CHILDREN: usize = 256;
pub const MAX_BLEND_LAYERS: usize = 64;
pub const MAX_MASK_TARGETS: usize = 4096;
pub const MAX_LEAF_SPEED: f64 = 100.0;

impl BlendNode {
    /// Direct children in a fixed order.
    pub fn children(&self) -> Vec<&BlendNode> {
        match self {
            BlendNode::Clip { .. } => vec![],
            BlendNode::Blend1d { children, .. } => children.iter().map(|c| &c.node).collect(),
            BlendNode::Blend2d { children, .. } => children.iter().map(|c| &c.node).collect(),
            BlendNode::Additive { base, additive, .. } => vec![base, additive],
            BlendNode::Layers { layers } => layers.iter().map(|l| &l.node).collect(),
        }
    }
    /// Node count and depth (root = 1), iteratively so hostile nesting cannot
    /// overflow the stack before the depth quota rejects it.
    pub fn size_and_depth(&self) -> (usize, usize) {
        let (mut count, mut depth) = (0, 0);
        let mut stack = vec![(self, 1usize)];
        while let Some((node, d)) = stack.pop() {
            count += 1;
            depth = depth.max(d);
            stack.extend(node.children().into_iter().map(|c| (c, d + 1)));
        }
        (count, depth)
    }
    /// Every clip leaf's clip ID, iteratively.
    pub fn visit_clips(&self, f: &mut dyn FnMut(&str)) {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            if let BlendNode::Clip { clip_id, .. } = node {
                f(clip_id);
            }
            stack.extend(node.children());
        }
    }
    pub fn kind_name(&self) -> &'static str {
        match self {
            BlendNode::Clip { .. } => "clip",
            BlendNode::Blend1d { .. } => "blend1d",
            BlendNode::Blend2d { .. } => "blend2d",
            BlendNode::Additive { .. } => "additive",
            BlendNode::Layers { .. } => "layers",
        }
    }
}

/// Normalized piecewise-linear weights along one axis (outside: clamp to the end).
pub fn blend1d_weights(positions: &[f64], value: f64) -> Vec<f64> {
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by(|a, b| positions[*a].total_cmp(&positions[*b]));
    let mut weights = vec![0.0; positions.len()];
    if order.is_empty() {
        return weights;
    }
    let (first, last) = (order[0], *order.last().unwrap());
    if value <= positions[first] {
        weights[first] = 1.0;
    } else if value >= positions[last] {
        weights[last] = 1.0;
    } else {
        for pair in order.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if value >= positions[a] && value <= positions[b] {
                let t = (value - positions[a]) / (positions[b] - positions[a]);
                weights[a] = 1.0 - t;
                weights[b] = t;
                break;
            }
        }
    }
    weights
}

/// Inverse squared distance weights, one-hot on an exact hit (see blend spaces).
pub fn blend2d_weights(positions: &[[f64; 2]], point: [f64; 2]) -> Vec<f64> {
    let distances: Vec<f64> = positions
        .iter()
        .map(|p| (p[0] - point[0]).powi(2) + (p[1] - point[1]).powi(2))
        .collect();
    let nearest = distances.iter().copied().fold(f64::INFINITY, f64::min);
    if nearest == 0.0 {
        let hit = distances.iter().position(|d| *d == 0.0).unwrap();
        return (0..distances.len()).map(|i| f64::from(i == hit)).collect();
    }
    let raw: Vec<f64> = distances.iter().map(|d| nearest / d).collect();
    let sum: f64 = raw.iter().sum();
    raw.iter().map(|w| w / sum).collect()
}

// ---------------------------------------------------------------- validation

fn err(tree: &str, message: impl std::fmt::Display) -> DocumentError {
    DocumentError(format!("blend tree {tree}: {message}"))
}

impl Project {
    pub(crate) fn validate_blend_trees(&self) -> Result<(), DocumentError> {
        let clips: HashMap<&str, &Clip> = self.clips.iter().map(|c| (c.id.as_str(), c)).collect();
        let in_spaces: HashSet<&str> = self
            .blend_spaces
            .iter()
            .flat_map(|s| &s.samples)
            .map(|s| s.clip_id.as_str())
            .collect();
        let targets: HashSet<&str> = self
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .chain(self.bones.iter().map(|b| b.id.as_str()))
            .chain(self.groups.iter().map(|g| g.id.as_str()))
            .collect();
        for tree in &self.blend_trees {
            let id = tree.id.as_str();
            if !(tree.weight.is_finite() && (0.0..=1.0).contains(&tree.weight)) {
                return Err(err(id, "weight must be 0..1"));
            }
            let (_, depth) = tree.root.size_and_depth();
            if depth > crate::limits::LIMITS.blend_tree_depth {
                return Err(err(id, "too deep"));
            }
            // (node, inside an additive input)
            let mut stack = vec![(&tree.root, false)];
            while let Some((node, additive)) = stack.pop() {
                match node {
                    BlendNode::Clip {
                        clip_id,
                        speed,
                        sync_group,
                    } => {
                        let clip = clips
                            .get(clip_id.as_str())
                            .ok_or_else(|| err(id, format!("unknown clip {clip_id}")))?;
                        if clip.autoplay {
                            return Err(err(
                                id,
                                format!("clip {clip_id} is autoplay; tree clips must not also play on their own"),
                            ));
                        }
                        if in_spaces.contains(clip_id.as_str()) {
                            return Err(err(
                                id,
                                format!("clip {clip_id} already belongs to a blend space"),
                            ));
                        }
                        if !(speed.is_finite() && *speed > 0.0 && *speed <= MAX_LEAF_SPEED) {
                            return Err(err(id, "leaf speed must be in (0, 100]"));
                        }
                        if let Some(group) = sync_group {
                            crate::validation::check_id(group)
                                .map_err(|_| err(id, format!("invalid sync group {group:?}")))?;
                        }
                        if additive
                            && clip
                                .tracks
                                .iter()
                                .any(|t| matches!(t.property, Property::Gradient | Property::D))
                        {
                            return Err(err(
                                id,
                                format!("clip {clip_id}: additive branches support numeric and RGBA tracks only"),
                            ));
                        }
                    }
                    BlendNode::Blend1d {
                        parameter,
                        children,
                    } => {
                        self.tree_parameter(id, parameter)?;
                        if children.is_empty() || children.len() > MAX_BLEND_CHILDREN {
                            return Err(err(id, "blend1d needs 1..256 children"));
                        }
                        for (i, c) in children.iter().enumerate() {
                            if !(c.position.is_finite() && c.position.abs() <= 1e7) {
                                return Err(err(id, "blend1d position out of range"));
                            }
                            if children[..i]
                                .iter()
                                .any(|o| (o.position - c.position).abs() <= 1e-6)
                            {
                                return Err(err(
                                    id,
                                    "blend1d positions must be more than 0.000001 apart",
                                ));
                            }
                        }
                        stack.extend(children.iter().map(|c| (&c.node, additive)));
                    }
                    BlendNode::Blend2d {
                        parameters,
                        children,
                    } => {
                        if parameters[0] == parameters[1] {
                            return Err(err(id, "blend2d needs two distinct parameters"));
                        }
                        for p in parameters {
                            self.tree_parameter(id, p)?;
                        }
                        if children.is_empty() || children.len() > MAX_BLEND_CHILDREN {
                            return Err(err(id, "blend2d needs 1..256 children"));
                        }
                        for (i, c) in children.iter().enumerate() {
                            if !c.position.iter().all(|v| v.is_finite() && v.abs() <= 1e7) {
                                return Err(err(id, "blend2d position out of range"));
                            }
                            if children[..i].iter().any(|o| {
                                (o.position[0] - c.position[0]).powi(2)
                                    + (o.position[1] - c.position[1]).powi(2)
                                    <= 1e-12
                            }) {
                                return Err(err(
                                    id,
                                    "blend2d positions must be more than 0.000001 apart",
                                ));
                            }
                        }
                        stack.extend(children.iter().map(|c| (&c.node, additive)));
                    }
                    BlendNode::Additive {
                        base,
                        additive: add,
                        weight,
                        weight_parameter,
                    } => {
                        unit_weight(id, *weight)?;
                        if let Some(p) = weight_parameter {
                            self.tree_parameter(id, p)?;
                        }
                        stack.push((base, additive));
                        stack.push((add, true));
                    }
                    BlendNode::Layers { layers } => {
                        if layers.is_empty() || layers.len() > MAX_BLEND_LAYERS {
                            return Err(err(id, "layers needs 1..64 layers"));
                        }
                        for (i, layer) in layers.iter().enumerate() {
                            unit_weight(id, layer.weight)?;
                            if let Some(p) = &layer.weight_parameter {
                                self.tree_parameter(id, p)?;
                            }
                            if let Some(mask) = &layer.mask {
                                if mask.targets.is_empty() || mask.targets.len() > MAX_MASK_TARGETS
                                {
                                    return Err(err(id, "mask needs 1..4096 targets"));
                                }
                                for t in &mask.targets {
                                    if !targets.contains(t.as_str()) {
                                        return Err(err(
                                            id,
                                            format!("mask target {t} is no node, bone or group"),
                                        ));
                                    }
                                }
                            }
                            let add = additive || (i > 0 && layer.mode == LayerMode::Additive);
                            stack.push((&layer.node, add));
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn tree_parameter(&self, tree: &str, name: &str) -> Result<(), DocumentError> {
        crate::blend_space::parameter(self.variables.get(name))
            .map(|_| ())
            .map_err(|_| {
                err(
                    tree,
                    format!(
                        "parameter {name} must be a declared numeric variable within +/- 10000000"
                    ),
                )
            })
    }
}
fn unit_weight(tree: &str, w: f64) -> Result<(), DocumentError> {
    if w.is_finite() && (0.0..=1.0).contains(&w) {
        Ok(())
    } else {
        Err(err(tree, "weights must be 0..1"))
    }
}

// ---------------------------------------------------------------- evaluation

/// Playback of one tree for stateless evaluation.
#[derive(Clone, Debug, PartialEq)]
pub struct TreePlayback {
    pub tree_id: String,
    /// Seconds on the tree's clock.
    pub time: f64,
}

/// A channel: what a track animates.
type Channel = (TargetRef, Property);

/// Values for a set of channels, in first-seen order.
#[derive(Default, Clone, Debug)]
struct Pose {
    order: Vec<Channel>,
    values: HashMap<Channel, AnimValue>,
}
impl Pose {
    fn put(&mut self, ch: Channel, v: AnimValue) {
        if self.values.insert(ch, v).is_none() {
            self.order.push(ch);
        }
    }
}

/// Everything a tree evaluation reads.
struct TreeEval<'a> {
    project: &'a Project,
    index: &'a EvalIndex,
    variables: &'a BTreeMap<String, serde_json::Value>,
    /// Pose under the tree (current values).
    under: (&'a [Node], &'a [Bone]),
    time: f64,
    /// Normalized phase per sync group.
    phases: HashMap<String, f64>,
}

impl TreeEval<'_> {
    fn number(&self, name: &str) -> f64 {
        crate::blend_space::parameter(
            self.variables
                .get(name)
                .or_else(|| self.project.variables.get(name)),
        )
        .unwrap_or(0.0)
    }
    fn weight_of(&self, weight: f64, parameter: &Option<String>) -> f64 {
        match parameter {
            Some(p) => self.number(p).clamp(0.0, 1.0),
            None => weight,
        }
    }
    /// Child weights of a blend node (before multiplying by the parent weight).
    fn child_weights(&self, node: &BlendNode) -> Vec<f64> {
        match node {
            BlendNode::Clip { .. } => vec![],
            BlendNode::Blend1d {
                parameter,
                children,
            } => {
                let positions: Vec<f64> = children.iter().map(|c| c.position).collect();
                blend1d_weights(&positions, self.number(parameter))
            }
            BlendNode::Blend2d {
                parameters,
                children,
            } => {
                let positions: Vec<[f64; 2]> = children.iter().map(|c| c.position).collect();
                blend2d_weights(
                    &positions,
                    [self.number(&parameters[0]), self.number(&parameters[1])],
                )
            }
            BlendNode::Additive {
                weight,
                weight_parameter,
                ..
            } => vec![1.0, self.weight_of(*weight, weight_parameter)],
            BlendNode::Layers { layers } => layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    if i == 0 {
                        1.0
                    } else {
                        self.weight_of(l.weight, &l.weight_parameter)
                    }
                })
                .collect(),
        }
    }
    /// Effective (product) weight of every leaf, for sync groups.
    fn leaf_weights<'n>(&self, root: &'n BlendNode) -> Vec<(&'n BlendNode, f64)> {
        let mut out = vec![];
        let mut stack = vec![(root, 1.0)];
        while let Some((node, w)) = stack.pop() {
            if let BlendNode::Clip { .. } = node {
                out.push((node, w));
                continue;
            }
            for (child, cw) in node.children().into_iter().zip(self.child_weights(node)) {
                stack.push((child, w * cw));
            }
        }
        out
    }
    fn under_value(&self, ch: Channel) -> AnimValue {
        get_target(self.under.0, self.under.1, ch.0, ch.1)
    }
    fn rest_value(&self, ch: Channel) -> AnimValue {
        get_target(&self.project.nodes, &self.project.bones, ch.0, ch.1)
    }
    fn eval(&self, node: &BlendNode) -> Pose {
        match node {
            BlendNode::Clip {
                clip_id,
                speed,
                sync_group,
            } => {
                let i = self.index.clip_index(clip_id).expect("validated tree clip");
                let clip = &self.project.clips[i];
                let local = match sync_group.as_ref().and_then(|g| self.phases.get(g)) {
                    Some(phase) => {
                        if clip.looping {
                            phase * clip.duration
                        } else {
                            (phase * clip.duration).min(clip.duration)
                        }
                    }
                    None => clip_time(clip, self.time * speed),
                };
                let mut pose = Pose::default();
                for (track, target) in clip.tracks.iter().zip(self.index.clip_targets(i)) {
                    let target = target.expect("validated track target");
                    pose.put((target, track.property), sample_track(track, local));
                }
                pose
            }
            BlendNode::Blend1d { .. } | BlendNode::Blend2d { .. } => {
                let weights = self.child_weights(node);
                let children = node.children();
                let parts: Vec<(Pose, f64)> = children
                    .into_iter()
                    .zip(weights)
                    .filter(|(_, w)| *w > 0.0)
                    .map(|(c, w)| (self.eval(c), w))
                    .collect();
                self.mix(&parts)
            }
            BlendNode::Additive {
                base,
                additive,
                weight,
                weight_parameter,
            } => {
                let mut pose = self.eval(base);
                let w = self.weight_of(*weight, weight_parameter);
                if w > 0.0 {
                    let add = self.eval(additive);
                    self.add_onto(&mut pose, &add, w, None);
                }
                pose
            }
            BlendNode::Layers { layers } => {
                let mut pose = self.eval(&layers[0].node);
                for layer in &layers[1..] {
                    let w = self.weight_of(layer.weight, &layer.weight_parameter);
                    if w <= 0.0 {
                        continue;
                    }
                    let mask = layer.mask.as_ref().map(|m| self.mask_set(m));
                    let mask = mask.as_deref();
                    let top = self.eval(&layer.node);
                    match layer.mode {
                        LayerMode::Additive => self.add_onto(&mut pose, &top, w, mask),
                        LayerMode::Override => {
                            for ch in &top.order {
                                if mask.is_some_and(|m| !m.contains(&ch.0)) {
                                    continue;
                                }
                                let below = pose
                                    .values
                                    .get(ch)
                                    .cloned()
                                    .unwrap_or_else(|| self.under_value(*ch));
                                pose.put(*ch, mix_two(&below, &top.values[ch], w));
                            }
                        }
                    }
                }
                pose
            }
        }
    }
    /// Normalized weighted average; channels a part lacks use the value under the tree.
    fn mix(&self, parts: &[(Pose, f64)]) -> Pose {
        let total: f64 = parts.iter().map(|(_, w)| w).sum();
        let mut out = Pose::default();
        if parts.len() == 1 {
            return parts[0].0.clone();
        }
        let mut channels: Vec<Channel> = vec![];
        let mut seen = HashSet::new();
        for (pose, _) in parts {
            for ch in &pose.order {
                if seen.insert(*ch) {
                    channels.push(*ch);
                }
            }
        }
        for ch in channels {
            let under = self.under_value(ch);
            let values: Vec<(&AnimValue, f64)> = parts
                .iter()
                .map(|(p, w)| (p.values.get(&ch).unwrap_or(&under), w / total))
                .collect();
            out.put(ch, weighted_sum(&values));
        }
        out
    }
    fn add_onto(&self, pose: &mut Pose, add: &Pose, w: f64, mask: Option<&HashSet<TargetRef>>) {
        for ch in &add.order {
            if mask.is_some_and(|m| !m.contains(&ch.0)) {
                continue;
            }
            let below = pose
                .values
                .get(ch)
                .cloned()
                .unwrap_or_else(|| self.under_value(*ch));
            let rest = self.rest_value(*ch);
            let sample = &add.values[ch];
            if !(below.compatible(sample) && rest.compatible(sample))
                || matches!(below, AnimValue::Gradient(_) | AnimValue::Path(_))
            {
                continue;
            }
            let mixed: Vec<f64> = below
                .numbers()
                .iter()
                .zip(sample.numbers())
                .zip(rest.numbers())
                .map(|((b, s), r)| b + w * (s - r))
                .collect();
            let mut value = below.with_numbers(&mixed);
            clamp_value(&mut value, ch.1);
            pose.put(*ch, value);
        }
    }
    fn mask_set(&self, mask: &BlendMask) -> std::borrow::Cow<'_, HashSet<TargetRef>> {
        match self.index.mask(mask) {
            Some(set) => std::borrow::Cow::Borrowed(set),
            None => std::borrow::Cow::Owned(expand_mask(self.project, self.index, mask)),
        }
    }
}

/// Expand a mask to its targets in time linear in the project (parent → child
/// maps, one breadth-first walk). `EvalIndex::build` caches every mask.
pub(crate) fn expand_mask(
    project: &Project,
    index: &EvalIndex,
    mask: &BlendMask,
) -> HashSet<TargetRef> {
    let mut bone_children: HashMap<&str, Vec<&str>> = HashMap::new();
    for b in &project.bones {
        if let Some(parent) = &b.parent_id {
            bone_children.entry(parent).or_default().push(&b.id);
        }
    }
    let mut group_children: HashMap<&str, Vec<&str>> = HashMap::new();
    for g in &project.groups {
        if let Some(parent) = &g.parent_id {
            group_children.entry(parent).or_default().push(&g.id);
        }
    }
    let mut bones: HashSet<&str> = HashSet::new();
    let mut nodes: HashSet<&str> = HashSet::new();
    let mut groups: HashSet<&str> = HashSet::new();
    let mut group_queue = vec![];
    for t in &mask.targets {
        if index.bone(t).is_some() {
            bones.insert(t);
        } else if index.node(t).is_some() {
            nodes.insert(t);
        } else if groups.insert(t) {
            group_queue.push(t.as_str());
        }
    }
    while let Some(g) = group_queue.pop() {
        for child in group_children.get(g).into_iter().flatten() {
            if groups.insert(child) {
                group_queue.push(child);
            }
        }
    }
    if !groups.is_empty() {
        for g in &project.groups {
            if let (true, Some(rig)) = (groups.contains(g.id.as_str()), &g.rig) {
                bones.extend([
                    rig.move_bone.as_str(),
                    rig.turn_bone.as_str(),
                    rig.attach_bone.as_str(),
                ]);
            }
        }
        for n in &project.nodes {
            if n.group.as_deref().is_some_and(|g| groups.contains(g)) {
                nodes.insert(&n.id);
            }
        }
    }
    if mask.descendants {
        let mut queue: Vec<&str> = bones.iter().copied().collect();
        while let Some(b) = queue.pop() {
            for child in bone_children.get(b).into_iter().flatten() {
                if bones.insert(child) {
                    queue.push(child);
                }
            }
        }
    }
    for n in &project.nodes {
        if n.bone_id.as_deref().is_some_and(|b| bones.contains(b)) {
            nodes.insert(&n.id);
        }
    }
    bones
        .into_iter()
        .filter_map(|b| index.bone(b).map(TargetRef::Bone))
        .chain(
            nodes
                .into_iter()
                .filter_map(|n| index.node(n).map(TargetRef::Node)),
        )
        .collect()
}

/// Every mask of every tree, in a fixed iterative order.
pub(crate) fn all_masks(project: &Project) -> Vec<&BlendMask> {
    let mut out = vec![];
    for tree in &project.blend_trees {
        let mut stack = vec![&tree.root];
        while let Some(node) = stack.pop() {
            if let BlendNode::Layers { layers } = node {
                out.extend(layers.iter().filter_map(|l| l.mask.as_ref()));
            }
            stack.extend(node.children());
        }
    }
    out
}

/// Sum of weighted values (weights sum to 1); structured values that cannot
/// blend number by number take the heaviest contribution.
fn weighted_sum(values: &[(&AnimValue, f64)]) -> AnimValue {
    let first = values[0].0;
    if values.iter().all(|(v, _)| v.compatible(first)) {
        let mut mixed = vec![0.0; first.numbers().len()];
        for (v, w) in values {
            for (m, n) in mixed.iter_mut().zip(v.numbers()) {
                *m += n * w;
            }
        }
        first.with_numbers(&mixed)
    } else {
        values
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(v, _)| (*v).clone())
            .unwrap()
    }
}
fn mix_two(a: &AnimValue, b: &AnimValue, t: f64) -> AnimValue {
    if t >= 1.0 {
        return b.clone();
    }
    weighted_sum(&[(a, 1.0 - t), (b, t)])
}
fn clamp_value(value: &mut AnimValue, property: Property) {
    match value {
        AnimValue::Color(c) => {
            c.r = c.r.clamp(0., 1.);
            c.g = c.g.clamp(0., 1.);
            c.b = c.b.clamp(0., 1.);
            c.a = c.a.clamp(0., 1.);
        }
        AnimValue::Number(v) => match property {
            Property::Opacity | Property::MotionProgress => *v = v.clamp(0., 1.),
            Property::Width | Property::Height | Property::Radius | Property::FontSize => {
                *v = v.max(0.)
            }
            _ => {}
        },
        _ => {}
    }
}

/// Sync-group lengths: weight-averaged member durations (`duration / speed`)
/// over members with positive effective weight; the plain mean when all are 0.
pub fn sync_group_durations(
    project: &Project,
    tree: &BlendTree,
    variables: &BTreeMap<String, serde_json::Value>,
) -> BTreeMap<String, f64> {
    sync_group_durations_indexed(project, &EvalIndex::build(project), tree, variables)
}
/// `sync_group_durations` with a prebuilt index (hosts that tick repeatedly).
pub fn sync_group_durations_indexed(
    project: &Project,
    index: &EvalIndex,
    tree: &BlendTree,
    variables: &BTreeMap<String, serde_json::Value>,
) -> BTreeMap<String, f64> {
    let eval = TreeEval {
        project,
        index,
        variables,
        under: (&project.nodes, &project.bones),
        time: 0.0,
        phases: HashMap::new(),
    };
    group_durations(&eval, tree)
}
fn group_durations(eval: &TreeEval<'_>, tree: &BlendTree) -> BTreeMap<String, f64> {
    let mut sums: BTreeMap<String, (f64, f64, f64, usize)> = BTreeMap::new();
    for (leaf, w) in eval.leaf_weights(&tree.root) {
        if let BlendNode::Clip {
            clip_id,
            speed,
            sync_group: Some(group),
        } = leaf
        {
            let i = eval.index.clip_index(clip_id).expect("validated tree clip");
            let d = eval.project.clips[i].duration / speed;
            let e = sums.entry(group.clone()).or_default();
            if w > 0.0 {
                e.0 += w * d;
                e.1 += w;
            }
            e.2 += d;
            e.3 += 1;
        }
    }
    sums.into_iter()
        .map(|(g, (wd, w, d, n))| (g, if w > 0.0 { wd / w } else { d / n as f64 }))
        .collect()
}

/// Live inputs for trees during one evaluation.
#[derive(Clone, Debug, Default)]
pub struct TreeContext {
    /// None plays autoplay trees at the scene time; Some replaces that selection.
    pub trees: Option<Vec<TreePlayback>>,
    /// Live tree weights (absent = `BlendTree::weight`).
    pub weights: BTreeMap<String, f64>,
    /// Normalized sync phases keyed `"<tree>/<group>"` (absent = `time / group length`).
    pub phases: BTreeMap<String, f64>,
}

impl Project {
    pub(crate) fn apply_blend_trees(
        &self,
        index: &EvalIndex,
        nodes: &mut [Node],
        bones: &mut [Bone],
        time: f64,
        variables: &BTreeMap<String, serde_json::Value>,
        context: &TreeContext,
    ) -> Result<(), DocumentError> {
        if self.blend_trees.is_empty() {
            if context.trees.as_ref().is_some_and(|t| !t.is_empty()) || !context.weights.is_empty()
            {
                return Err(DocumentError("unknown blend tree".into()));
            }
            return Ok(());
        }
        let by_id: HashMap<&str, &BlendTree> = self
            .blend_trees
            .iter()
            .map(|t| (t.id.as_str(), t))
            .collect();
        for (id, w) in &context.weights {
            if !by_id.contains_key(id.as_str()) {
                return Err(DocumentError(format!("unknown blend tree {id}")));
            }
            crate::validation::validate_clip_weight(*w)?;
        }
        for (key, phase) in &context.phases {
            if !phase.is_finite() || !by_id.contains_key(key.split('/').next().unwrap_or("")) {
                return Err(DocumentError(format!("invalid sync phase {key}")));
            }
        }
        let selected: Vec<(&BlendTree, f64)> = match &context.trees {
            Some(list) => list
                .iter()
                .map(|p| {
                    if !(p.time.is_finite() && p.time >= 0.0) {
                        return Err(DocumentError(
                            "tree time must be nonnegative and finite".into(),
                        ));
                    }
                    by_id
                        .get(p.tree_id.as_str())
                        .map(|t| (*t, p.time))
                        .ok_or_else(|| DocumentError(format!("unknown blend tree {}", p.tree_id)))
                })
                .collect::<Result<_, _>>()?,
            None => self
                .blend_trees
                .iter()
                .filter(|t| t.autoplay)
                .map(|t| (t, time))
                .collect(),
        };
        for (tree, tree_time) in selected {
            let weight = context
                .weights
                .get(&tree.id)
                .copied()
                .unwrap_or(tree.weight);
            if weight <= 0.0 {
                continue;
            }
            let mut eval = TreeEval {
                project: self,
                index,
                variables,
                under: (nodes, bones),
                time: tree_time,
                phases: HashMap::new(),
            };
            for (group, length) in group_durations(&eval, tree) {
                let key = format!("{}/{group}", tree.id);
                let phase = match context.phases.get(&key) {
                    Some(p) => p.rem_euclid(1.0),
                    None => (tree_time / length).fract(),
                };
                eval.phases.insert(group, phase);
            }
            let pose = eval.eval(&tree.root);
            drop(eval);
            for ch in pose.order {
                let value = &pose.values[&ch];
                let below = get_target(nodes, bones, ch.0, ch.1);
                set_target(nodes, bones, ch.0, ch.1, mix_two(&below, value, weight));
            }
        }
        Ok(())
    }
}

/// Effective weight of every clip leaf (product of the weights on its path),
/// in depth-first order, for inspection tools.
pub fn leaf_weights(
    project: &Project,
    tree: &BlendTree,
    variables: &BTreeMap<String, serde_json::Value>,
) -> Vec<(String, f64)> {
    let index = EvalIndex::build(project);
    let eval = TreeEval {
        project,
        index: &index,
        variables,
        under: (&project.nodes, &project.bones),
        time: 0.0,
        phases: HashMap::new(),
    };
    let mut out: Vec<(String, f64)> = eval
        .leaf_weights(&tree.root)
        .into_iter()
        .filter_map(|(leaf, w)| match leaf {
            BlendNode::Clip { clip_id, .. } => Some((clip_id.clone(), w)),
            _ => None,
        })
        .collect();
    out.reverse();
    out
}
