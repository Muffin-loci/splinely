//! Inverse kinematics.
//!
//! * `IkConstraint` chains are solved on every evaluation after forward
//!   kinematics (`solve_posed`), in document order, so animated targets, poles
//!   and FK keys drive them. The browser runtime implements the same steps.
//! * `pose_two_bone_ik` / `pose_ik` are authoring-time helpers that bake a pose
//!   into the base rotations.
//!
//! Solver (identical in Rust and JS): the chain's joints and the effector tip
//! form segments of fixed length (a child's joint offset is rigid in its
//! parent's frame). Interior joints are first reflected to the bend side of
//! the line root → target (the pole's side, or `bendPositive`); two-segment
//! chains are then solved exactly (law of cosines), longer ones by up to
//! `IK_ITERATIONS` FABRIK passes until the tip is within `1e-9 * (1 +
//! reach)`. Segment directions become local rotations, which are clamped to
//! the joint limits; if a limit clamps, `IK_CCD_ITERATIONS` CCD passes (tip to
//! root, clamped) refine. Finally rotations blend from FK by `mix` along the
//! shortest arc. Unreachable targets stretch the chain straight toward them.
use crate::{Bone, BonePose, DocumentError, IkConstraint, Project};
use std::collections::HashMap;

/// FABRIK pass count (fixed, so results are deterministic).
pub const IK_ITERATIONS: usize = 64;
/// CCD refinement passes when a joint limit clamps.
pub const IK_CCD_ITERATIONS: usize = 32;
/// Longest IK chain.
pub const IK_MAX_CHAIN: u32 = crate::LIMITS.ik_chain as u32;
/// Most IK constraints per project.
pub const IK_MAX_CONSTRAINTS: usize = crate::LIMITS.ik_constraints;

type P = (f64, f64);

fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}
fn cross(a: P, b: P) -> f64 {
    a.0 * b.1 - a.1 * b.0
}
fn len(a: P) -> f64 {
    a.0.hypot(a.1)
}
fn toward(from: P, to: P, length: f64) -> P {
    let d = sub(to, from);
    let l = len(d);
    if l < 1e-300 {
        (from.0 + length, from.1)
    } else {
        (from.0 + d.0 / l * length, from.1 + d.1 / l * length)
    }
}
fn angle(a: P) -> f64 {
    a.1.atan2(a.0).to_degrees()
}
/// `v` shifted by whole turns to lie within 180° of `reference`.
pub(crate) fn nearest_turn(v: f64, reference: f64) -> f64 {
    reference + (v - reference + 180.).rem_euclid(360.) - 180.
}
/// Clamp a local rotation to `[min, max]` after moving it to the nearest turn
/// of the limit centre.
pub(crate) fn clamp_limit(v: f64, min: f64, max: f64) -> (f64, bool) {
    let mid = (min + max) / 2.;
    let w = nearest_turn(v, mid);
    let c = w.clamp(min, max);
    (if c == w { v } else { c }, c != w)
}

/// The chain of `ik`: bone indices from the chain root to the effector bone.
pub(crate) fn chain_indices(
    bones: &[Bone],
    ik: &IkConstraint,
) -> Result<Vec<usize>, DocumentError> {
    let index: HashMap<&str, usize> = bones
        .iter()
        .enumerate()
        .map(|(i, b)| (b.id.as_str(), i))
        .collect();
    let mut chain = vec![];
    let mut current = *index
        .get(ik.bone.as_str())
        .ok_or_else(|| DocumentError(format!("ik {}: missing bone {}", ik.id, ik.bone)))?;
    for i in 0..ik.chain {
        chain.push(current);
        if i + 1 < ik.chain {
            current = bones[current]
                .parent_id
                .as_deref()
                .and_then(|p| index.get(p).copied())
                .ok_or_else(|| {
                    DocumentError(format!(
                        "ik {}: chain of {} bones needs more parents above {}",
                        ik.id, ik.chain, ik.bone
                    ))
                })?;
        }
    }
    chain.reverse();
    Ok(chain)
}

/// Forward kinematics plus every IK constraint.
pub(crate) fn solve_posed(
    bones: &[Bone],
    constraints: &[IkConstraint],
) -> Result<Vec<BonePose>, DocumentError> {
    let mut poses = crate::bones::solve_bones(bones)?;
    if constraints.is_empty() {
        return Ok(poses);
    }
    let mut local = bones.to_vec();
    for ik in constraints {
        if ik.mix <= 0. {
            continue;
        }
        let by_id: HashMap<&str, usize> = poses
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.as_str(), i))
            .collect();
        let find = |id: &str| {
            by_id
                .get(id)
                .map(|&i| (poses[i].x, poses[i].y))
                .ok_or_else(|| DocumentError(format!("ik {}: missing bone {id}", ik.id)))
        };
        let target = find(&ik.target)?;
        let pole = ik.pole.as_deref().map(find).transpose()?;
        for (i, rotation) in solve_constraint(&local, &poses, ik, target, pole)? {
            local[i].rotation = rotation;
        }
        poses = crate::bones::solve_bones(&local)?;
    }
    Ok(poses)
}

/// New local rotations `(bone index, degrees)` of one constraint's chain for
/// FK `poses` of `local` bones and a scene target/pole.
fn solve_constraint(
    local: &[Bone],
    poses: &[BonePose],
    ik: &IkConstraint,
    target: P,
    pole: Option<P>,
) -> Result<Vec<(usize, f64)>, DocumentError> {
    let chain = chain_indices(local, ik)?;
    let first = &poses[chain[0]];
    let parent_angle = first.rotation - local[chain[0]].rotation;
    let limits: Vec<Option<(f64, f64)>> = chain
        .iter()
        .map(|&i| {
            ik.limits
                .iter()
                .find(|l| l.bone == local[i].id)
                .map(|l| (l.min, l.max))
        })
        .collect();
    // Segment k: chain joint k to joint k+1 (or the tip), in bone k's frame.
    let segments: Vec<P> = (0..chain.len())
        .map(|k| {
            let bone = &local[chain[k]];
            match chain.get(k + 1) {
                Some(&child) => (bone.length + local[child].x, local[child].y),
                None => (bone.length, 0.),
            }
        })
        .collect();
    let fk: Vec<f64> = chain.iter().map(|&i| local[i].rotation).collect();
    let solved = solve_chain(
        (first.x, first.y),
        parent_angle,
        &segments,
        &fk,
        &limits,
        target,
        pole,
        ik.bend_positive,
    );
    Ok(chain
        .iter()
        .enumerate()
        .map(|(k, &i)| {
            let ik_value = nearest_turn(solved[k], fk[k]);
            (i, fk[k] + ik.mix.min(1.) * (ik_value - fk[k]))
        })
        .collect())
}

impl Project {
    /// Pin the tip of `bone` where it is now: add an unbound root bone
    /// `target_id` at the tip (authored pose) and an IK constraint `id` for
    /// the `chain` bones ending at `bone`, bending the way the chain bends
    /// now (`bend` overrides). Moving or animating the chain's parents then
    /// keeps the end in place; moving the target moves it.
    pub fn pin_ik(
        &mut self,
        bone: &str,
        chain: u32,
        id: &str,
        target_id: &str,
        bend: Option<bool>,
    ) -> Result<(), DocumentError> {
        let probe = IkConstraint {
            id: id.into(),
            bone: bone.into(),
            chain,
            target: target_id.into(),
            pole: None,
            bend_positive: true,
            mix: 1.,
            limits: vec![],
        };
        let indices = chain_indices(&self.bones, &probe)?;
        let poses = self
            .authored()
            .evaluate_bones(0., &Self::authored_context())?;
        let tip = |p: &BonePose| {
            let (s, c) = p.rotation.to_radians().sin_cos();
            (p.x + c * p.length, p.y + s * p.length)
        };
        let end = tip(&poses[indices[indices.len() - 1]]);
        let root = (poses[indices[0]].x, poses[indices[0]].y);
        let bend_positive = bend.unwrap_or_else(|| {
            // Keep the current bend: the first interior joint's side.
            indices
                .get(1)
                .is_none_or(|&j| cross(sub(end, root), sub((poses[j].x, poses[j].y), root)) <= 0.)
        });
        let mut next = self.clone();
        next.bones.push(Bone {
            id: target_id.into(),
            parent_id: None,
            x: end.0,
            y: end.1,
            rotation: 0.,
            length: 10.,
        });
        next.ik_constraints.push(IkConstraint {
            bend_positive,
            ..probe
        });
        next.validate()?;
        *self = next;
        Ok(())
    }
}

impl Project {
    /// Authoring-time n-bone IK: bake the pose that makes the tip of `end`
    /// reach `target` into the base rotations of the `chain` bones ending at
    /// `end` (same solver as runtime constraints; limits of an existing
    /// constraint on `end` apply). Returns a validated project.
    pub fn pose_ik_chain(
        &self,
        end: &str,
        chain: u32,
        target: [f64; 2],
        bend_positive: bool,
        pole: Option<[f64; 2]>,
    ) -> Result<Self, DocumentError> {
        self.validate()?;
        let finite = |p: [f64; 2]| p.iter().all(|v| v.is_finite() && v.abs() <= 1e30);
        if !finite(target) || !pole.is_none_or(finite) {
            return Err(DocumentError(
                "IK target must be finite and within +/- 1e30".into(),
            ));
        }
        if !(1..=IK_MAX_CHAIN).contains(&chain) {
            return Err(DocumentError(format!(
                "chain must be 1..={IK_MAX_CHAIN} bones"
            )));
        }
        let limits = self
            .ik_constraints
            .iter()
            .find(|c| c.bone == end)
            .map(|c| c.limits.clone())
            .unwrap_or_default();
        let ik = IkConstraint {
            id: "pose".into(),
            bone: end.into(),
            chain,
            target: String::new(),
            pole: None,
            bend_positive,
            mix: 1.,
            limits,
        };
        // Bake against the authored pose (other constraints included).
        let authored = self.authored();
        let local = authored.bones.clone();
        let poses = authored.evaluate_bones(0., &Self::authored_context())?;
        let mut next = self.clone();
        // Express the solved world chain in the base rotations: solve on FK
        // poses whose chain root already includes earlier constraints.
        let mut fk_local = local.clone();
        for (pose, bone) in poses.iter().zip(fk_local.iter_mut()) {
            let parent = bone
                .parent_id
                .as_deref()
                .and_then(|p| poses.iter().find(|q| q.id == p))
                .map_or(0., |q| q.rotation);
            bone.rotation = pose.rotation - parent;
        }
        for (i, rotation) in solve_constraint(
            &fk_local,
            &poses,
            &ik,
            (target[0], target[1]),
            pole.map(|p| (p[0], p[1])),
        )? {
            next.bones[i].rotation = nearest_turn(rotation, self.bones[i].rotation);
        }
        next.validate()?;
        Ok(next)
    }
}

/// Structural checks of `Project::ik_constraints`.
pub(crate) fn validate(project: &Project) -> Result<(), DocumentError> {
    let fail = |ik: &IkConstraint, m: String| Err(DocumentError(format!("ik {}: {m}", ik.id)));
    if project.ik_constraints.len() > IK_MAX_CONSTRAINTS {
        return Err(DocumentError(format!(
            "at most {IK_MAX_CONSTRAINTS} IK constraints"
        )));
    }
    let by_id: HashMap<&str, &Bone> = project.bones.iter().map(|b| (b.id.as_str(), b)).collect();
    // Whether `bone` is `ancestor` or below it.
    let within = |bone: &str, ancestor: &str| {
        let mut current = by_id.get(bone).copied();
        for _ in 0..130 {
            match current {
                Some(b) if b.id == ancestor => return true,
                Some(b) => current = b.parent_id.as_deref().and_then(|p| by_id.get(p).copied()),
                None => return false,
            }
        }
        false
    };
    for ik in &project.ik_constraints {
        if !(1..=IK_MAX_CHAIN).contains(&ik.chain) {
            return fail(ik, format!("chain must be 1..={IK_MAX_CHAIN} bones"));
        }
        let chain = chain_indices(&project.bones, ik)?;
        let root = &project.bones[chain[0]].id;
        for (role, id) in [("target", Some(&ik.target)), ("pole", ik.pole.as_ref())] {
            let Some(id) = id else { continue };
            if !by_id.contains_key(id.as_str()) {
                return fail(ik, format!("missing {role} bone {id}"));
            }
            if within(id, root) {
                return fail(ik, format!(
                    "{role} bone {id} moves with the chain (it is {root} or below it); use a bone outside the chain, e.g. an unbound root"
                ));
            }
        }
        if !(ik.mix.is_finite() && (0.0..=1.0).contains(&ik.mix)) {
            return fail(ik, "mix must be within 0..1".into());
        }
        let mut seen = std::collections::HashSet::new();
        for limit in &ik.limits {
            if !chain.iter().any(|&i| project.bones[i].id == limit.bone) {
                return fail(ik, format!("limit bone {} is not in the chain", limit.bone));
            }
            if !seen.insert(limit.bone.as_str()) {
                return fail(ik, format!("bone {} limited twice", limit.bone));
            }
            if !(limit.min.is_finite()
                && limit.max.is_finite()
                && limit.min.abs() <= 1e6
                && limit.max.abs() <= 1e6
                && limit.min <= limit.max)
            {
                return fail(
                    ik,
                    format!(
                        "limit of {} needs finite min <= max within +/- 1e6",
                        limit.bone
                    ),
                );
            }
        }
    }
    // Every constraint must solve for the authored rest pose.
    solve_posed(&project.bones, &project.ik_constraints)?;
    Ok(())
}

/// World joint positions and tip of a chain for local rotations `rot`.
fn chain_points(root: P, parent_angle: f64, segments: &[P], rot: &[f64]) -> Vec<P> {
    let mut points = vec![root];
    let mut a = parent_angle;
    let mut p = root;
    for (s, r) in segments.iter().zip(rot) {
        a += r;
        let (sin, cos) = a.to_radians().sin_cos();
        p = (p.0 + cos * s.0 - sin * s.1, p.1 + sin * s.0 + cos * s.1);
        points.push(p);
    }
    points
}

#[allow(clippy::too_many_arguments)]
fn solve_chain(
    root: P,
    parent_angle: f64,
    segments: &[P],
    fk: &[f64],
    limits: &[Option<(f64, f64)>],
    target: P,
    pole: Option<P>,
    bend_positive: bool,
) -> Vec<f64> {
    let n = segments.len();
    let lengths: Vec<f64> = segments.iter().map(|s| len(*s)).collect();
    let offsets: Vec<f64> = segments.iter().map(|s| angle(*s)).collect();
    let mut q = chain_points(root, parent_angle, segments, fk);
    let reach: f64 = lengths.iter().sum();
    let axis = sub(target, root);
    // Bend side as the sign of cross(root → target, root → joint): the pole's
    // side, or the side where the joints turn positively (`bend_positive`).
    let mut side = if bend_positive { -1. } else { 1. };
    if let Some(pole) = pole {
        let c = cross(axis, sub(pole, root));
        if c != 0. {
            side = c.signum();
        }
    }
    if len(axis) >= reach {
        for k in 0..n {
            q[k + 1] = toward(q[k], target, lengths[k]);
        }
    } else if n == 2 {
        // Exact two-segment solution (law of cosines) on the bend side.
        let (l0, l1) = (lengths[0], lengths[1]);
        let d = len(axis).clamp((l0 - l1).abs(), l0 + l1).max(1e-300);
        let cosine = ((l0 * l0 + d * d - l1 * l1) / (2. * l0 * d)).clamp(-1., 1.);
        let a = axis.1.atan2(axis.0) + side * cosine.acos();
        q[1] = (root.0 + l0 * a.cos(), root.1 + l0 * a.sin());
        q[2] = toward(q[1], target, l1);
    } else {
        let axis_len = len(axis).max(1e-300);
        for k in 1..n {
            let c = cross(axis, sub(q[k], root));
            if c * side < 0. {
                // Reflect across the line root → target.
                let d = sub(q[k], root);
                let u = (axis.0 / axis_len, axis.1 / axis_len);
                let along = d.0 * u.0 + d.1 * u.1;
                q[k] = (
                    root.0 + 2. * along * u.0 - d.0,
                    root.1 + 2. * along * u.1 - d.1,
                );
            } else if c.abs() <= 1e-9 * (1. + lengths[k - 1]) {
                // Straight chain: nudge the joint to the bend side.
                let normal = (-axis.1 / axis_len * side, axis.0 / axis_len * side);
                let nudge = 1e-3 * lengths[k - 1].max(1e-9);
                q[k] = (q[k].0 + normal.0 * nudge, q[k].1 + normal.1 * nudge);
            }
        }
        let tolerance = 1e-9 * (1. + reach);
        for _ in 0..IK_ITERATIONS {
            q[n] = target;
            for k in (0..n).rev() {
                q[k] = toward(q[k + 1], q[k], lengths[k]);
            }
            q[0] = root;
            for k in 0..n {
                q[k + 1] = toward(q[k], q[k + 1], lengths[k]);
            }
            if len(sub(q[n], target)) <= tolerance {
                break;
            }
        }
    }
    let mut rot = Vec::with_capacity(n);
    let mut previous = parent_angle;
    for k in 0..n {
        let world = angle(sub(q[k + 1], q[k])) - offsets[k];
        let local = nearest_turn(world - previous, fk[k]);
        rot.push(local);
        previous += local;
    }
    let mut clamped = false;
    for k in 0..n {
        if let Some((min, max)) = limits[k] {
            let (v, c) = clamp_limit(rot[k], min, max);
            rot[k] = v;
            clamped |= c;
        }
    }
    if clamped {
        for _ in 0..IK_CCD_ITERATIONS {
            for k in (0..n).rev() {
                let points = chain_points(root, parent_angle, segments, &rot);
                let joint = points[k];
                let tip = points[n];
                let delta = nearest_turn(angle(sub(target, joint)) - angle(sub(tip, joint)), 0.);
                let mut v = rot[k] + delta;
                if let Some((min, max)) = limits[k] {
                    v = clamp_limit(v, min, max).0;
                }
                rot[k] = v;
            }
        }
    }
    rot
}

impl Project {
    /// Authoring-time two-bone IK. Returns a validated pose; runtime uses ordinary
    /// rotations. Lower bone must be a direct child with no joint offset.
    /// Unreachable targets clamp to the nearest reachable radius.
    pub fn pose_two_bone_ik(
        &self,
        upper_id: &str,
        lower_id: &str,
        target: [f64; 2],
        bend_positive: bool,
    ) -> Result<Self, DocumentError> {
        self.validate()?;
        if self.bones.iter().any(|bone| bone.rotation.abs() > 1e6) {
            return Err(DocumentError("IK requires bone rotations within +/- 1000000 degrees; normalize large rotations first".into()));
        }
        if !target.iter().all(|v| v.is_finite() && v.abs() <= 1e30) {
            return Err(DocumentError(
                "IK target must be finite and within +/- 1e30".into(),
            ));
        }
        let upper = self
            .bones
            .iter()
            .position(|b| b.id == upper_id)
            .ok_or_else(|| DocumentError(format!("missing upper bone {upper_id}")))?;
        let lower = self
            .bones
            .iter()
            .position(|b| b.id == lower_id)
            .ok_or_else(|| DocumentError(format!("missing lower bone {lower_id}")))?;
        let a = &self.bones[upper];
        let b = &self.bones[lower];
        if b.parent_id.as_deref() != Some(upper_id) || b.x != 0.0 || b.y != 0.0 {
            return Err(DocumentError(
                "two-bone IK requires a direct child with zero joint offset".into(),
            ));
        }
        let pose = crate::bones::solve_bones(&self.bones)?
            .into_iter()
            .find(|p| p.id == upper_id)
            .unwrap();
        let dx = target[0] - pose.x;
        let dy = target[1] - pose.y;
        let distance = dx
            .hypot(dy)
            .clamp((a.length - b.length).abs(), a.length + b.length);
        let angle = if dx == 0.0 && dy == 0.0 {
            pose.rotation.to_radians()
        } else {
            dy.atan2(dx)
        };
        // Normalize first to avoid cancellation and overflow for huge lengths.
        let scale = a.length.max(b.length);
        let l1 = a.length / scale;
        let l2 = b.length / scale;
        if l1 * l2 == 0.0 {
            return Err(DocumentError("IK length ratio is too extreme".into()));
        }
        let d = distance / scale;
        let sum = l1 + l2;
        let difference = (l1 - l2).abs();
        let folded = ((sum - d).max(0.) * (sum + d)).sqrt();
        let extended = ((d - difference).max(0.) * (d + difference)).sqrt();
        let sign = if bend_positive { 1.0 } else { -1.0 };
        let elbow = 2.0 * folded.atan2(extended) * sign;
        let shoulder_offset = if d == 0.0 {
            std::f64::consts::FRAC_PI_2 * sign
        } else {
            let cosine = ((d * d + (l1 - l2) * sum) / (2.0 * d * l1)).clamp(-1., 1.);
            let sine = (folded * extended / (2.0 * d * l1)).clamp(0., 1.);
            sine.atan2(cosine) * sign
        };
        let shoulder = angle - shoulder_offset;
        let parent_angle = pose.rotation - a.rotation;
        let mut next = self.clone();
        let nearest = |angle: f64, previous: f64| {
            previous + (angle - previous + 180.0).rem_euclid(360.0) - 180.0
        };
        next.bones[upper].rotation = nearest(shoulder.to_degrees() - parent_angle, a.rotation);
        next.bones[lower].rotation = nearest(elbow.to_degrees(), b.rotation);
        next.validate()?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use crate::*;
    fn rig() -> Project {
        Project {
            bones: vec![
                Bone {
                    id: "a".into(),
                    parent_id: None,
                    x: 50.,
                    y: 70.,
                    rotation: 0.,
                    length: 100.,
                },
                Bone {
                    id: "b".into(),
                    parent_id: Some("a".into()),
                    x: 0.,
                    y: 0.,
                    rotation: 0.,
                    length: 100.,
                },
            ],
            ..Default::default()
        }
    }
    fn tip(p: &Project) -> [f64; 2] {
        let context = EvaluationContext {
            clips: Some(vec![]),
            ..Default::default()
        };
        let pose = p.evaluate_bones(0., &context).unwrap().pop().unwrap();
        [
            pose.x + pose.length * pose.rotation.to_radians().cos(),
            pose.y + pose.length * pose.rotation.to_radians().sin(),
        ]
    }
    #[test]
    fn reachable_both_bends_and_unreachable_clamp() {
        for bend in [true, false] {
            let p = rig()
                .pose_two_bone_ik("a", "b", [130., 150.], bend)
                .unwrap();
            let t = tip(&p);
            assert!((t[0] - 130.).abs() < 1e-8 && (t[1] - 150.).abs() < 1e-8);
        }
        let p = rig().pose_two_bone_ik("a", "b", [500., 70.], true).unwrap();
        assert!((tip(&p)[0] - 250.).abs() < 1e-8);
        assert!(rig()
            .pose_two_bone_ik("a", "b", [f64::NAN, 0.], true)
            .is_err());
    }
    #[test]
    fn validates_topology_and_folded_pose() {
        let mut p = rig();
        p.bones[1].x = 1.;
        assert!(p.pose_two_bone_ik("a", "b", [10., 20.], true).is_err());
        let p = rig().pose_two_bone_ik("a", "b", [50., 70.], true).unwrap();
        let t = tip(&p);
        assert!((t[0] - 50.).abs() < 1e-8 && (t[1] - 70.).abs() < 1e-8);
    }
    #[test]
    fn precision_guards_and_nearly_folded_lengths() {
        let mut p = rig();
        p.bones[0].rotation = 1e20;
        assert!(p.pose_two_bone_ik("a", "b", [100., 100.], true).is_err());
        p.bones[0].rotation = 0.;
        p.bones[0].x = 0.;
        p.bones[0].y = 0.;
        p.bones[0].length = 1e10;
        p.bones[1].length = 1e10;
        let posed = p.pose_two_bone_ik("a", "b", [1., 0.], true).unwrap();
        let actual = tip(&posed);
        assert!(
            (actual[0] - 1.).abs() < 1e-4 && actual[1].abs() < 1e-4,
            "{actual:?}"
        );
    }
}
