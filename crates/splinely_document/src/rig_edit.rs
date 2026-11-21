//! Whole-rig edits for arrange operations.
//!
//! A bone tree (a root bone and all its descendants) is *carried* by a node
//! selection when the selection contains every node bound to that tree (and at
//! least one). Moving, rotating, scaling or mirroring such a selection then
//! transforms the rig itself – the root bone, and where needed the child
//! offsets, lengths and every keyframe/override/action value of those bones –
//! instead of pushing each bound shape away from its bone. The bound shapes
//! keep their bone-local transforms, so the figure moves exactly once and stays
//! consistent at every time of every clip.
//!
//! Selections that contain only some of a tree's shapes keep the per-shape
//! behaviour: the shapes move relative to their bones (their binding offset
//! changes), bones stay where they are.
use crate::*;
use std::collections::{HashMap, HashSet};

/// `value -> a + b * value` on one numeric channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Affine {
    pub a: f64,
    pub b: f64,
}

impl Affine {
    pub fn shift(a: f64) -> Self {
        Self { a, b: 1. }
    }
    pub fn scale(b: f64) -> Self {
        Self { a: 0., b }
    }
    pub fn apply(self, v: f64) -> f64 {
        // `+ 0.` turns -0.0 into 0.0 so editors do not show "-0".
        self.a + self.b * v + 0.
    }
    fn is_identity(self) -> bool {
        self.a == 0. && self.b == 1.
    }
}

/// Bone trees carried by a node selection.
#[derive(Clone, Debug, Default)]
pub(crate) struct Carried {
    /// Root bones of the carried trees, in bone order.
    pub roots: Vec<String>,
    /// Non-root bones of the carried trees.
    pub children: Vec<String>,
    /// Carried roots per selected node (every root its rig unit moves with).
    pub roots_of_node: HashMap<String, Vec<String>>,
}

impl Carried {
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }
    pub fn carries(&self, node: &str) -> bool {
        self.roots_of_node.contains_key(node)
    }
    pub fn all_bones(&self) -> impl Iterator<Item = &String> {
        self.roots.iter().chain(&self.children)
    }
}

impl Project {
    /// Root bone of `bone` (the bone itself for roots). Bounded like the solver.
    pub(crate) fn bone_root(&self, bone: &str) -> Option<String> {
        let by_id: HashMap<&str, &Bone> = self.bones.iter().map(|b| (b.id.as_str(), b)).collect();
        let mut current = *by_id.get(bone)?;
        for _ in 0..130 {
            match current.parent_id.as_deref().and_then(|p| by_id.get(p)) {
                Some(parent) => current = parent,
                None => return Some(current.id.clone()),
            }
        }
        None
    }

    /// Bones a node follows (its rigid binding and its skin bones).
    pub(crate) fn node_bones<'a>(&self, node: &'a Node) -> Vec<&'a str> {
        let mut bones: Vec<&str> = node.bone_id.as_deref().into_iter().collect();
        if let Some(skin) = &node.skin {
            bones.extend(skin.bones.iter().map(|b| b.bone.as_str()));
        }
        bones
    }

    /// Whether `ids` carries some bone tree as a whole (see module docs).
    pub fn selection_carries_rig(&self, ids: &[String]) -> bool {
        !self.carried(ids).is_empty()
    }

    /// Root bones of the bone trees that `ids` moves as a whole.
    pub fn carried_rig_roots(&self, ids: &[String]) -> Vec<String> {
        self.carried(ids).roots
    }

    pub(crate) fn carried(&self, ids: &[String]) -> Carried {
        let selected: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let roots: HashMap<&str, String> = self
            .bones
            .iter()
            .filter_map(|b| Some((b.id.as_str(), self.bone_root(&b.id)?)))
            .collect();
        // Bound nodes per tree, and whether every one of them is selected.
        let mut members: HashMap<String, Vec<String>> = HashMap::new();
        let mut complete: HashMap<String, bool> = HashMap::new();
        for node in &self.nodes {
            for bone in self.node_bones(node) {
                let Some(root) = roots.get(bone) else {
                    continue;
                };
                let list = members.entry(root.clone()).or_default();
                if !list.contains(&node.id) {
                    list.push(node.id.clone());
                }
                let ok = complete.entry(root.clone()).or_insert(true);
                *ok &= selected.contains(node.id.as_str());
            }
        }
        let mut carried: HashSet<String> = complete
            .iter()
            .filter(|(_, ok)| **ok)
            .map(|(root, _)| root.clone())
            .collect();
        // IK targets and poles follow a carried chain when nothing outside the selection
        // is bound to the target's tree.
        let mut extra: HashMap<String, Vec<String>> = HashMap::new();
        loop {
            let mut grew = false;
            for ik in &self.ik_constraints {
                let Some(chain_root) = roots.get(ik.bone.as_str()) else {
                    continue;
                };
                for helper in std::iter::once(&ik.target).chain(&ik.pole) {
                    let Some(helper_root) = roots.get(helper.as_str()) else {
                        continue;
                    };
                    if carried.contains(chain_root)
                        && !carried.contains(helper_root)
                        && complete.get(helper_root).copied().unwrap_or(true)
                    {
                        carried.insert(helper_root.clone());
                        extra
                            .entry(chain_root.clone())
                            .or_default()
                            .push(helper_root.clone());
                        grew = true;
                    }
                }
            }
            if !grew {
                break;
            }
        }
        // Rig units: trees joined by shared nodes (skins) or IK targets move together.
        let mut unit: HashMap<String, Vec<String>> = HashMap::new();
        for node in ids {
            let Some(n) = self.nodes.iter().find(|n| &n.id == node) else {
                continue;
            };
            let mut list: Vec<String> = vec![];
            let push = |root: &String, list: &mut Vec<String>| {
                if !list.contains(root) {
                    list.push(root.clone());
                }
            };
            for bone in self.node_bones(n) {
                if let Some(root) = roots.get(bone).filter(|r| carried.contains(*r)) {
                    push(root, &mut list);
                }
            }
            // Transitively add IK target trees.
            let mut i = 0;
            while i < list.len() {
                for target in extra.get(&list[i]).cloned().unwrap_or_default() {
                    push(&target, &mut list);
                }
                i += 1;
            }
            if !list.is_empty() {
                unit.insert(node.clone(), list);
            }
        }
        let mut result = Carried {
            roots_of_node: unit,
            ..Default::default()
        };
        for bone in &self.bones {
            let Some(root) = roots.get(bone.id.as_str()) else {
                continue;
            };
            if carried.contains(root) {
                if bone.parent_id.is_none() {
                    result.roots.push(bone.id.clone());
                } else {
                    result.children.push(bone.id.clone());
                }
            }
        }
        result
    }

    /// Whether any clip, state override or property action animates a channel.
    pub(crate) fn channel_animated(&self, target: &str, property: Property) -> bool {
        let action = |a: &Action| matches!(a, Action::SetProperty { node_id, property: p, .. } if node_id == target && *p == property);
        self.clips.iter().any(|c| {
            c.tracks
                .iter()
                .any(|t| t.node_id == target && t.property == property)
        }) || self.state_machines.iter().any(|m| {
            m.states.iter().any(|s| {
                s.overrides
                    .iter()
                    .any(|o| o.node_id == target && o.property == property)
                    || s.on_enter.iter().any(action)
                    || s.on_exit.iter().any(action)
            }) || m.transitions.iter().any(|t| t.actions.iter().any(action))
        })
    }

    /// Apply `f` to a numeric channel everywhere it is authored: the base value
    /// and every keyframe, state override and property action. Affine maps
    /// commute with linear/eased interpolation, override/weighted/additive
    /// blending and state crossfades, so the channel is mapped at every time.
    pub(crate) fn map_channel(&mut self, target: &str, property: Property, f: Affine) {
        if f.is_identity() {
            return;
        }
        if let Some(bone) = self.bones.iter_mut().find(|b| b.id == target) {
            match property {
                Property::X => bone.x = f.apply(bone.x),
                Property::Y => bone.y = f.apply(bone.y),
                Property::Rotation => bone.rotation = f.apply(bone.rotation),
                _ => {}
            }
        } else if let Some(node) = self.nodes.iter_mut().find(|n| n.id == target) {
            let t = &mut node.transform;
            match property {
                Property::X => t.x = f.apply(t.x),
                Property::Y => t.y = f.apply(t.y),
                Property::Rotation => t.rotation = f.apply(t.rotation),
                Property::ScaleX => t.scale_x = f.apply(t.scale_x),
                Property::ScaleY => t.scale_y = f.apply(t.scale_y),
                _ => {}
            }
        }
        let map = |value: &mut AnimValue| {
            if let AnimValue::Number(v) = value {
                *v = f.apply(*v);
            }
        };
        for clip in &mut self.clips {
            for track in clip
                .tracks
                .iter_mut()
                .filter(|t| t.node_id == target && t.property == property)
            {
                for key in &mut track.keyframes {
                    map(&mut key.value);
                }
            }
        }
        let action = |a: &mut Action| {
            if let Action::SetProperty {
                node_id,
                property: p,
                value,
            } = a
            {
                if node_id == target && *p == property {
                    map(value);
                }
            }
        };
        for machine in &mut self.state_machines {
            for state in &mut machine.states {
                for o in state
                    .overrides
                    .iter_mut()
                    .filter(|o| o.node_id == target && o.property == property)
                {
                    map(&mut o.value);
                }
                state.on_enter.iter_mut().for_each(action);
                state.on_exit.iter_mut().for_each(action);
            }
            for transition in &mut machine.transitions {
                transition.actions.iter_mut().for_each(action);
            }
        }
    }

    /// Carried trees: translate by a scene delta (root bones and their keys).
    pub(crate) fn carry_translate(&mut self, roots: &[String], dx: f64, dy: f64) {
        for root in roots {
            self.map_channel(root, Property::X, Affine::shift(dx));
            self.map_channel(root, Property::Y, Affine::shift(dy));
        }
    }

    /// Skinned node of a carried rig: move its own transform and bind poses
    /// with the bones, so the rest shape stays equal to the bind shape.
    pub(crate) fn carry_skinned(&mut self, node: &str, dx: f64, dy: f64) {
        self.map_channel(node, Property::X, Affine::shift(dx));
        self.map_channel(node, Property::Y, Affine::shift(dy));
        self.map_binds(node, |b| [b[0] + dx, b[1] + dy, b[2]]);
    }

    fn map_binds(&mut self, node: &str, f: impl Fn([f64; 3]) -> [f64; 3]) {
        if let Some(skin) = self
            .nodes
            .iter_mut()
            .find(|n| n.id == node)
            .and_then(|n| n.skin.as_mut())
        {
            for b in &mut skin.bones {
                b.bind = f(b.bind);
            }
        }
    }

    fn carried_nodes(&self, carried: &Carried) -> (Vec<String>, Vec<String>) {
        let (mut bound, mut skinned) = (vec![], vec![]);
        for node in &self.nodes {
            if carried.carries(&node.id) {
                if node.skin.is_some() {
                    skinned.push(node.id.clone());
                } else {
                    bound.push(node.id.clone());
                }
            }
        }
        (bound, skinned)
    }

    /// Carried rigs: rotate around a scene pivot.
    pub(crate) fn carry_rotate(
        &mut self,
        carried: &Carried,
        degrees: f64,
        pivot: (f64, f64),
    ) -> Result<(), DocumentError> {
        if carried.is_empty() {
            return Ok(());
        }
        let (_, skinned) = self.carried_nodes(carried);
        let whole_turn = degrees.rem_euclid(360.) == 0.;
        for id in carried.roots.iter().chain(&skinned) {
            if !whole_turn
                && (self.channel_animated(id, Property::X)
                    || self.channel_animated(id, Property::Y))
            {
                return Err(DocumentError(format!(
                    "{id} has position keys, overrides or actions; a whole rig with an animated root position cannot be rotated (rotate its root bone's rotation instead)"
                )));
            }
        }
        let turn = |x: f64, y: f64| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let (dx, dy) = (x - pivot.0, y - pivot.1);
            (pivot.0 + dx * cos - dy * sin, pivot.1 + dx * sin + dy * cos)
        };
        for root in &carried.roots {
            let bone = self.bones.iter_mut().find(|b| &b.id == root).unwrap();
            (bone.x, bone.y) = turn(bone.x, bone.y);
            self.map_channel(root, Property::Rotation, Affine::shift(degrees));
        }
        for id in &skinned {
            let node = self.nodes.iter_mut().find(|n| &n.id == id).unwrap();
            (node.transform.x, node.transform.y) = turn(node.transform.x, node.transform.y);
            self.map_channel(id, Property::Rotation, Affine::shift(degrees));
            self.map_binds(id, |b| {
                let (x, y) = turn(b[0], b[1]);
                [x, y, b[2] + degrees]
            });
        }
        Ok(())
    }

    /// Carried rigs: uniform positive scale around a scene anchor.
    pub(crate) fn carry_scale(&mut self, carried: &Carried, s: f64, anchor: (f64, f64)) {
        if carried.is_empty() {
            return;
        }
        let (bound, skinned) = self.carried_nodes(carried);
        let ax = Affine {
            a: anchor.0 * (1. - s),
            b: s,
        };
        let ay = Affine {
            a: anchor.1 * (1. - s),
            b: s,
        };
        for root in &carried.roots {
            self.map_channel(root, Property::X, ax);
            self.map_channel(root, Property::Y, ay);
        }
        for child in &carried.children {
            self.map_channel(child, Property::X, Affine::scale(s));
            self.map_channel(child, Property::Y, Affine::scale(s));
        }
        let all: HashSet<&String> = carried.all_bones().collect();
        for bone in self.bones.iter_mut().filter(|b| all.contains(&b.id)) {
            bone.length *= s;
        }
        for id in &bound {
            for p in [Property::X, Property::Y, Property::ScaleX, Property::ScaleY] {
                self.map_channel(id, p, Affine::scale(s));
            }
        }
        for id in &skinned {
            self.map_channel(id, Property::X, ax);
            self.map_channel(id, Property::Y, ay);
            self.map_channel(id, Property::ScaleX, Affine::scale(s));
            self.map_channel(id, Property::ScaleY, Affine::scale(s));
            self.map_binds(id, |b| [ax.apply(b[0]), ay.apply(b[1]), b[2]]);
        }
    }

    /// Carried rigs: mirror across the vertical (`Horizontal` flip) or
    /// horizontal line through `centre`. With the mirror `F` and the local
    /// flip `V = diag(1, -1)`, every bone frame `M` becomes `F·M·V`: roots get
    /// a mirrored position and angle (180° − a or −a), children and bound
    /// shapes negate their local y, rotation (and shapes their y scale). Joint
    /// limits and bend directions of the rig's IK chains flip with them.
    pub(crate) fn carry_flip(&mut self, carried: &Carried, axis: Axis, centre: f64) {
        if carried.is_empty() {
            return;
        }
        let (bound, skinned) = self.carried_nodes(carried);
        let neg = Affine::scale(-1.);
        let mirror = Affine {
            a: 2. * centre,
            b: -1.,
        };
        let (position, root_turn) = match axis {
            Axis::Horizontal => (Property::X, Affine { a: 180., b: -1. }),
            Axis::Vertical => (Property::Y, neg),
        };
        for root in &carried.roots {
            self.map_channel(root, position, mirror);
            self.map_channel(root, Property::Rotation, root_turn);
        }
        for child in &carried.children {
            self.map_channel(child, Property::Y, neg);
            self.map_channel(child, Property::Rotation, neg);
        }
        for id in &bound {
            for p in [Property::Y, Property::Rotation, Property::ScaleY] {
                self.map_channel(id, p, neg);
            }
        }
        for id in &skinned {
            self.map_channel(id, position, mirror);
            self.map_channel(id, Property::Rotation, neg);
            let scale = match axis {
                Axis::Horizontal => Property::ScaleX,
                Axis::Vertical => Property::ScaleY,
            };
            self.map_channel(id, scale, neg);
            self.map_binds(id, |b| match axis {
                Axis::Horizontal => [mirror.apply(b[0]), b[1], root_turn.apply(b[2])],
                Axis::Vertical => [b[0], mirror.apply(b[1]), root_turn.apply(b[2])],
            });
        }
        let roots: HashSet<&String> = carried.roots.iter().collect();
        let all: HashSet<&String> = carried.all_bones().collect();
        for ik in &mut self.ik_constraints {
            if !all.contains(&ik.bone) {
                continue;
            }
            ik.bend_positive = !ik.bend_positive;
            for limit in &mut ik.limits {
                let f = if roots.contains(&limit.bone) {
                    root_turn
                } else {
                    neg
                };
                let (a, b) = (f.apply(limit.min), f.apply(limit.max));
                (limit.min, limit.max) = (a.min(b), a.max(b));
            }
        }
    }
}
