//! Mesh skinning: linear blend skinning of a path node's anchors and handles.
//!
//! A skinned node's path data is kept in a canonical form (absolute `M L Q C
//! Z` commands, each with its exact coordinate count) so that both runtimes
//! enumerate the same points: point `i` is the `i`-th coordinate pair. For
//! each point (in scene space, after the node's own transform) the solver
//! computes `sum_b w_b * Pose_b * Bind_b^-1 * p / sum_b w_b`, then maps the
//! result back through the node's transform, so local coordinates, stroke
//! widths and node animation keep working. A pose equal to the bind pose
//! leaves the path data untouched.
use crate::geometry::{apply, invert, matrix};
use crate::values::{rebuild_path, tokenize, Token};
use crate::*;
use std::collections::HashMap;

/// Most bones one skinned node may use.
pub const SKIN_MAX_BONES: usize = crate::LIMITS.skin_bones;
/// Influences kept per point by automatic weights.
pub const SKIN_AUTO_INFLUENCES: usize = 4;
/// Default exponent of the inverse-distance falloff of automatic weights.
pub const SKIN_DEFAULT_FALLOFF: f64 = 4.0;

fn fail(message: impl Into<String>) -> DocumentError {
    DocumentError(message.into())
}

/// Number of points in canonical path data, or an error explaining why the
/// data is not canonical.
pub fn skin_point_count(d: &str) -> Result<usize, DocumentError> {
    let tokens = tokenize(d)
        .ok_or_else(|| fail("skinned path data must be canonical (absolute M L Q C Z)"))?;
    let mut points = 0;
    let mut i = 0;
    while i < tokens.len() {
        let Token::Command(c) = tokens[i] else {
            return Err(fail(
                "skinned path data must start every segment with a command",
            ));
        };
        let numbers = match c {
            'M' | 'L' => 2,
            'Q' => 4,
            'C' => 6,
            'Z' => 0,
            other => {
                return Err(fail(format!(
                    "skinned path data allows only absolute M L Q C Z commands, found {other}; re-bind the skin to normalize it"
                )))
            }
        };
        for k in 1..=numbers {
            if !matches!(tokens.get(i + k), Some(Token::Number(_))) {
                return Err(fail(format!(
                    "skinned path data: {c} needs {numbers} numbers"
                )));
            }
        }
        i += numbers + 1;
        points += numbers / 2;
    }
    if points == 0 {
        return Err(fail("skinned path has no points"));
    }
    Ok(points)
}

/// Absolute `M L Q C Z` path data equivalent to `d` (arcs become cubics).
pub fn canonical_path(d: &str) -> Result<String, DocumentError> {
    use svgtypes::SimplePathSegment::*;
    crate::path_bounds(d)?;
    let n = crate::values::path_number;
    let mut out = vec![];
    for segment in svgtypes::SimplifyingPathParser::from(d) {
        out.push(
            match segment.map_err(|e| fail(format!("Invalid SVG path: {e}")))? {
                MoveTo { x, y } => format!("M{} {}", n(x), n(y)),
                LineTo { x, y } => format!("L{} {}", n(x), n(y)),
                Quadratic { x1, y1, x, y } => format!("Q{} {} {} {}", n(x1), n(y1), n(x), n(y)),
                CurveTo {
                    x1,
                    y1,
                    x2,
                    y2,
                    x,
                    y,
                } => format!("C{} {} {} {} {} {}", n(x1), n(y1), n(x2), n(y2), n(x), n(y)),
                ClosePath => "Z".into(),
            },
        );
    }
    Ok(out.join(" "))
}

fn points_of(d: &str) -> Vec<(f64, f64)> {
    let numbers: Vec<f64> = tokenize(d)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| match t {
            Token::Number(v) => Some(v),
            Token::Command(_) => None,
        })
        .collect();
    numbers.chunks(2).map(|c| (c[0], c[1])).collect()
}

fn pose_matrix(x: f64, y: f64, rotation: f64) -> crate::geometry::Matrix {
    matrix(&Transform {
        x,
        y,
        rotation,
        scale_x: 1.,
        scale_y: 1.,
    })
}

/// Deform every skinned node of evaluated `nodes` by the solved `poses`.
pub(crate) fn apply_skins(nodes: &mut [Node], poses: &[BonePose]) -> Result<(), DocumentError> {
    if !nodes.iter().any(|n| n.skin.is_some()) {
        return Ok(());
    }
    let by_id: HashMap<&str, &BonePose> = poses.iter().map(|p| (p.id.as_str(), p)).collect();
    for node in nodes.iter_mut() {
        let Some(skin) = &node.skin else { continue };
        let NodeKind::Path { d, bounds, .. } = &mut node.kind else {
            continue;
        };
        let mut deform = vec![];
        let mut moved = false;
        for b in &skin.bones {
            let pose = by_id
                .get(b.bone.as_str())
                .ok_or_else(|| fail(format!("node {}: missing skin bone {}", node.id, b.bone)))?;
            moved |= pose.x != b.bind[0] || pose.y != b.bind[1] || pose.rotation != b.bind[2];
            let bind = invert(pose_matrix(b.bind[0], b.bind[1], b.bind[2])).expect("rigid");
            let m = pose_matrix(pose.x, pose.y, pose.rotation);
            deform.push((m, bind, &b.weights));
        }
        if !moved {
            continue;
        }
        let world = matrix(&node.transform);
        let Some(local) = invert(world) else { continue };
        let points = points_of(d);
        let mut numbers = Vec::with_capacity(points.len() * 2);
        for (i, p) in points.iter().enumerate() {
            let total: f64 = deform
                .iter()
                .map(|(_, _, w)| w.get(i).copied().unwrap_or(0.))
                .sum();
            if total <= 0. {
                numbers.extend([p.0, p.1]);
                continue;
            }
            let scene = apply(world, *p);
            let (mut x, mut y) = (0., 0.);
            for (m, bind, w) in &deform {
                let w = w.get(i).copied().unwrap_or(0.) / total;
                if w == 0. {
                    continue;
                }
                let q = apply(*m, apply(*bind, scene));
                x += w * q.0;
                y += w * q.1;
            }
            let back = apply(local, (x, y));
            if !(back.0.is_finite() && back.1.is_finite())
                || back.0.abs() > 1e7
                || back.1.abs() > 1e7
            {
                return Err(fail(format!(
                    "node {}: skinned point out of range",
                    node.id
                )));
            }
            numbers.extend([back.0, back.1]);
        }
        let deformed = rebuild_path(d, &numbers);
        if let Ok(b) = crate::path_bounds(&deformed) {
            *bounds = b;
        }
        *d = deformed;
    }
    Ok(())
}

/// Validation of every `Node::skin`.
pub(crate) fn validate(project: &Project) -> Result<(), DocumentError> {
    let bones: std::collections::HashSet<&str> =
        project.bones.iter().map(|b| b.id.as_str()).collect();
    for node in &project.nodes {
        let Some(skin) = &node.skin else { continue };
        let id = &node.id;
        if node.bone_id.is_some() {
            return Err(fail(format!(
                "node {id}: a skinned node cannot also be bound to a bone (unbind it first)"
            )));
        }
        if node.motion_path.is_some() {
            return Err(fail(format!(
                "node {id}: a skinned node cannot follow a motion path"
            )));
        }
        let NodeKind::Path { d, .. } = &node.kind else {
            return Err(fail(format!(
                "node {id}: only paths can be skinned (convert it to a path first)"
            )));
        };
        let count = skin_point_count(d).map_err(|e| fail(format!("node {id}: {e}")))?;
        if skin.bones.is_empty() || skin.bones.len() > SKIN_MAX_BONES {
            return Err(fail(format!(
                "node {id}: a skin needs 1..={SKIN_MAX_BONES} bones"
            )));
        }
        let mut seen = std::collections::HashSet::new();
        for b in &skin.bones {
            if !bones.contains(b.bone.as_str()) {
                return Err(fail(format!("node {id}: missing skin bone {}", b.bone)));
            }
            if !seen.insert(b.bone.as_str()) {
                return Err(fail(format!(
                    "node {id}: skin bone {} listed twice",
                    b.bone
                )));
            }
            if !b.bind.iter().all(|v| v.is_finite() && v.abs() <= 1e30) {
                return Err(fail(format!("node {id}: skin bind pose must be finite")));
            }
            if b.weights.len() != count {
                return Err(fail(format!(
                    "node {id}: skin bone {} has {} weights for {count} path points (re-run automatic weights after editing the path)",
                    b.bone,
                    b.weights.len()
                )));
            }
            if !b
                .weights
                .iter()
                .all(|w| w.is_finite() && (0.0..=1.0).contains(w))
            {
                return Err(fail(format!("node {id}: skin weights must be within 0..1")));
            }
        }
        // Morph keys must keep the point layout.
        let same = |value: &AnimValue| match value {
            AnimValue::Path(p) => skin_point_count(p).ok() == Some(count),
            _ => true,
        };
        let tracks_ok = project
            .clips
            .iter()
            .flat_map(|c| &c.tracks)
            .filter(|t| &t.node_id == id)
            .all(|t| t.keyframes.iter().all(|k| same(&k.value)));
        let overrides_ok = project
            .state_machines
            .iter()
            .flat_map(|m| &m.states)
            .flat_map(|s| &s.overrides)
            .filter(|o| &o.node_id == id)
            .all(|o| same(&o.value));
        if !tracks_ok || !overrides_ok {
            return Err(fail(format!(
                "node {id}: path keys of a skinned node must keep its canonical point layout"
            )));
        }
    }
    Ok(())
}

fn segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0. {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0., 1.)
    } else {
        0.
    };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

impl Project {
    fn rest_poses(&self) -> Result<Vec<BonePose>, DocumentError> {
        self.authored()
            .evaluate_bones(0., &Self::authored_context())
    }

    /// Scene positions of a node's path points in the authored rest pose.
    pub fn skin_rest_points(&self, node: &str) -> Result<Vec<[f64; 2]>, DocumentError> {
        let n = self
            .nodes
            .iter()
            .find(|n| n.id == node)
            .ok_or_else(|| fail(format!("missing node {node}")))?;
        let NodeKind::Path { d, .. } = &n.kind else {
            return Err(fail(format!("node {node} is not a path")));
        };
        let world = matrix(&n.transform);
        Ok(points_of(d)
            .into_iter()
            .map(|p| {
                let q = apply(world, p);
                [q.0, q.1]
            })
            .collect())
    }

    /// Bind `node` to `bones` with automatic inverse-distance weights: each
    /// point weighs every bone by `1 / distance^falloff` to the bone segment
    /// in the rest pose, keeps the strongest four and normalizes. Rects and
    /// circles are converted to paths; the path data becomes canonical.
    /// Existing rigid bindings and skins are replaced (the shape stays put).
    pub fn skin_node(
        &mut self,
        node: &str,
        bones: &[String],
        falloff: f64,
    ) -> Result<(), DocumentError> {
        self.require_editable(&[node.to_owned()])?;
        if !(falloff.is_finite() && (0.0..=16.0).contains(&falloff)) {
            return Err(fail("falloff must be within 0..16"));
        }
        if bones.is_empty() {
            return Err(fail("skinning needs at least one bone"));
        }
        let poses = self.rest_poses()?;
        let world = self
            .authored()
            .evaluate_with_context(0., &Self::authored_context())?;
        let mut next = self.clone();
        let index = next.nodes.iter().position(|n| n.id == node).unwrap();
        // Keep the shape where it is: take the scene transform of a bound node.
        let placed = world.iter().find(|n| n.id == node).unwrap().transform;
        let target = &mut next.nodes[index];
        if target.bone_id.take().is_some() {
            target.transform = placed;
        }
        if matches!(target.kind, NodeKind::Rect { .. } | NodeKind::Circle { .. }) {
            target.convert_to_path()?;
            target.original_kind = None;
        }
        let NodeKind::Path { d, bounds, .. } = &mut target.kind else {
            return Err(fail(format!(
                "node {node}: only paths, rects and circles can be skinned"
            )));
        };
        let canonical = canonical_path(d)?;
        *bounds = crate::path_bounds(&canonical)?;
        *d = canonical;
        target.skin = None;
        let mut skin_bones = vec![];
        for id in bones {
            let pose = poses
                .iter()
                .find(|p| &p.id == id)
                .ok_or_else(|| fail(format!("missing bone {id}")))?;
            if skin_bones.iter().any(|b: &SkinBone| &b.bone == id) {
                continue;
            }
            skin_bones.push(SkinBone {
                bone: id.clone(),
                bind: [pose.x, pose.y, pose.rotation],
                weights: vec![],
            });
        }
        target.skin = Some(Skin { bones: skin_bones });
        let points = next.skin_rest_points(node)?;
        let segments: Vec<((f64, f64), (f64, f64))> = next.nodes[index]
            .skin
            .as_ref()
            .unwrap()
            .bones
            .iter()
            .map(|b| {
                let pose = poses.iter().find(|p| p.id == b.bone).unwrap();
                let (s, c) = pose.rotation.to_radians().sin_cos();
                (
                    (pose.x, pose.y),
                    (pose.x + c * pose.length, pose.y + s * pose.length),
                )
            })
            .collect();
        let skin = next.nodes[index].skin.as_mut().unwrap();
        for b in &mut skin.bones {
            b.weights = vec![0.; points.len()];
        }
        for (i, p) in points.iter().enumerate() {
            let mut raw: Vec<(usize, f64)> = segments
                .iter()
                .enumerate()
                .map(|(k, (a, b))| {
                    let d = segment_distance((p[0], p[1]), *a, *b);
                    (k, 1. / (d + 1e-6).powf(falloff))
                })
                .collect();
            raw.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            raw.truncate(SKIN_AUTO_INFLUENCES);
            let total: f64 = raw.iter().map(|r| r.1).sum();
            for (k, w) in raw {
                let w = if total > 0. && total.is_finite() {
                    w / total
                } else {
                    1.
                };
                skin.bones[k].weights[i] = ((w * 1e6).round() / 1e6).clamp(0., 1.);
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Remove a node's skin; the path keeps its rest shape.
    pub fn unskin_node(&mut self, node: &str) -> Result<(), DocumentError> {
        let mut next = self.clone();
        let n = next
            .nodes
            .iter_mut()
            .find(|n| n.id == node)
            .ok_or_else(|| fail(format!("missing node {node}")))?;
        if n.skin.take().is_none() {
            return Err(fail(format!("node {node} has no skin")));
        }
        self.commit_checked(next)
    }

    /// Set one point's weight for `bone` and rescale its other weights so the
    /// point's weights sum to 1. A bone not yet in the skin is added with its
    /// current rest pose as bind pose.
    pub fn set_skin_weight(
        &mut self,
        node: &str,
        point: usize,
        bone: &str,
        weight: f64,
    ) -> Result<(), DocumentError> {
        self.paint_skin(node, bone, &mut |i, _| (i == point).then_some(weight))
    }

    /// Brush: add `amount` (negative subtracts) to `bone`'s weight of every
    /// point within `radius` of the scene point `center` (rest pose), fading
    /// quadratically to the brush edge; other weights rescale to sum to 1.
    pub fn paint_skin_weights(
        &mut self,
        node: &str,
        bone: &str,
        center: [f64; 2],
        radius: f64,
        amount: f64,
    ) -> Result<usize, DocumentError> {
        if !(radius.is_finite() && radius > 0. && amount.is_finite()) {
            return Err(fail("brush radius must be positive and amount finite"));
        }
        let points = self.skin_rest_points(node)?;
        let mut count = 0;
        let mut current: Option<Vec<f64>> = None;
        if let Some(skin) = self
            .nodes
            .iter()
            .find(|n| n.id == node)
            .and_then(|n| n.skin.as_ref())
        {
            current = skin
                .bones
                .iter()
                .find(|b| b.bone == bone)
                .map(|b| b.weights.clone());
        }
        self.paint_skin(node, bone, &mut |i, _| {
            let p = points[i];
            let d = (p[0] - center[0]).hypot(p[1] - center[1]);
            if d > radius {
                return None;
            }
            count += 1;
            let f = (1. - d / radius).powi(2);
            let old = current.as_ref().map_or(0., |w| w[i]);
            Some((old + amount * f).clamp(0., 1.))
        })?;
        Ok(count)
    }

    fn paint_skin(
        &mut self,
        node: &str,
        bone: &str,
        weight_of: &mut dyn FnMut(usize, f64) -> Option<f64>,
    ) -> Result<(), DocumentError> {
        self.require_editable(&[node.to_owned()])?;
        let poses = self.rest_poses()?;
        let pose = poses
            .iter()
            .find(|p| p.id == bone)
            .ok_or_else(|| fail(format!("missing bone {bone}")))?;
        let mut next = self.clone();
        let n = next.nodes.iter_mut().find(|n| n.id == node).unwrap();
        let NodeKind::Path { d, .. } = &n.kind else {
            return Err(fail(format!("node {node} is not a path")));
        };
        let count = skin_point_count(d)?;
        let skin = n
            .skin
            .as_mut()
            .ok_or_else(|| fail(format!("node {node} has no skin; bind one first")))?;
        let k = match skin.bones.iter().position(|b| b.bone == bone) {
            Some(k) => k,
            None => {
                skin.bones.push(SkinBone {
                    bone: bone.to_owned(),
                    bind: [pose.x, pose.y, pose.rotation],
                    weights: vec![0.; count],
                });
                skin.bones.len() - 1
            }
        };
        for i in 0..count {
            let old = skin.bones[k].weights[i];
            let Some(w) = weight_of(i, old) else { continue };
            if !(w.is_finite() && (0.0..=1.0).contains(&w)) {
                return Err(fail("weights must be within 0..1"));
            }
            let others: f64 = skin
                .bones
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != k)
                .map(|(_, b)| b.weights[i])
                .sum();
            skin.bones[k].weights[i] = w;
            if others > 0. {
                let scale = (1. - w) / others;
                for (j, b) in skin.bones.iter_mut().enumerate() {
                    if j != k {
                        b.weights[i] = (b.weights[i] * scale).clamp(0., 1.);
                    }
                }
            }
        }
        self.commit_checked(next)
    }
}
