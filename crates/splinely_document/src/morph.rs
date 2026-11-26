//! Shape morphing: make several arbitrary paths structurally identical (same
//! subpaths, same number of cubic segments, matched start points and winding)
//! so they can be interpolated number by number in Rust and in the runtime.
//!
//! Topology may differ between the shapes (an "O" has a hole, a "B" two, an "I"
//! none). Subpaths are organised into a containment tree (outlines, their holes,
//! islands inside holes …) and matched level by level: roots with roots, the
//! holes of matched outlines with each other, and so on. Inside one level a
//! minimum-cost assignment (Hungarian method) pairs subpaths by their position
//! relative to the parent's box, their relative area, their role (filled or
//! hole) and whether they are closed. Subpaths without a partner grow from (or
//! shrink to) a single point at the matching place of the other shape; for holes
//! that point lies in drawn material, so a new hole opens inside the shape and not
//! inside another hole. Windings are normalised (filled = clockwise, hole =
//! counter-clockwise) only when that keeps what the fill rule draws, and one fill
//! rule is chosen that draws every keyframe exactly like its original.
//! Everything is deterministic (stable orders, index tie-breaks).
use crate::geometry::{apply, dist, invert, matrix, parse, to_d, Cubic, SubPath, P};
use crate::*;

/// Most subpaths per level for the optimal assignment (beyond: greedy).
const HUNGARIAN_LIMIT: usize = 96;
/// Most subpaths per shape at all.
const MAX_SUBPATHS: usize = 2048;

/// Split the longest segments until the subpath has `count` segments.
fn subdivide_to(sub: &mut SubPath, count: usize) {
    while sub.segs.len() < count {
        let (index, _) = sub
            .segs
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.length().total_cmp(&b.1.length()))
            .unwrap();
        let (a, b) = sub.segs[index].split(0.5);
        sub.segs.splice(index..=index, [a, b]);
    }
}

/// A subpath collapsed to a single point with `count` segments.
fn point_subpath(at: P, count: usize, closed: bool) -> SubPath {
    SubPath {
        segs: vec![Cubic::curve(at, at, at, at); count.max(1)],
        closed,
    }
}

/// Rotate a closed subpath's start so its vertices best match `reference`.
fn best_rotation(sub: &SubPath, reference: &SubPath) -> SubPath {
    if !sub.closed || !reference.closed {
        return sub.clone();
    }
    let n = sub.segs.len();
    let cost = |k: usize| -> f64 {
        (0..n)
            .map(|i| {
                let a = reference.segs[i].start();
                let b = sub.segs[(i + k) % n].start();
                dist(a, b).powi(2)
            })
            .sum()
    };
    let k = (0..n)
        .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
        .unwrap_or(0);
    SubPath {
        segs: (0..n).map(|i| sub.segs[(i + k) % n]).collect(),
        closed: sub.closed,
    }
}

/// Flattened outline (8 points per segment).
fn polygon(sub: &SubPath) -> Vec<P> {
    sub.segs
        .iter()
        .flat_map(|s| (0..8).map(move |i| s.eval(i as f64 / 8.)))
        .collect()
}

/// Winding number of `poly` (implicitly closed) around `p`.
fn winding(poly: &[P], p: P) -> i32 {
    let mut w = 0;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let side = (b.0 - a.0) * (p.1 - a.1) - (p.0 - a.0) * (b.1 - a.1);
        if a.1 <= p.1 {
            if b.1 > p.1 && side > 0. {
                w += 1;
            }
        } else if b.1 <= p.1 && side < 0. {
            w -= 1;
        }
    }
    w
}

/// `[min_x, min_y, max_x, max_y]`.
fn bbox(poly: &[P]) -> [f64; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in poly {
        b = [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)];
    }
    b
}

/// Whether `p` is drawn by `subs` under the fill rule.
fn filled(polys: &[Vec<P>], subs: &[SubPath], p: P, evenodd: bool) -> bool {
    let w: i32 = polys
        .iter()
        .zip(subs)
        .filter(|(_, s)| s.closed)
        .map(|(poly, _)| winding(poly, p))
        .sum();
    if evenodd {
        w % 2 != 0
    } else {
        w != 0
    }
}

/// Points just to both sides of the longest segment of `s`: first the side that is
/// inside for a positive-area (clockwise on screen, y down) outline, then the other.
fn side_points(s: &SubPath, b: [f64; 4]) -> (P, P) {
    let seg = s
        .segs
        .iter()
        .max_by(|a, b| a.length().total_cmp(&b.length()))
        .unwrap();
    let (m, t) = (seg.eval(0.5), seg.tangent(0.5));
    let len = t.0.hypot(t.1).max(1e-12);
    let eps = ((b[2] - b[0]).min(b[3] - b[1]) * 1e-3).max(1e-6);
    let (nx, ny) = (-t.1 / len * eps, t.0 / len * eps);
    ((m.0 + nx, m.1 + ny), (m.0 - nx, m.1 - ny))
}

/// One input shape with its containment tree.
struct Shape {
    subs: Vec<SubPath>,
    polys: Vec<Vec<P>>,
    boxes: Vec<[f64; 4]>,
    parent: Vec<Option<usize>>,
    /// Drawn (true) or hole (false) just inside the outline, under the shape's own rule.
    solid: Vec<bool>,
    evenodd: bool,
    frame: [f64; 4],
}

impl Shape {
    fn new(d: &str, evenodd: bool) -> Result<Self, DocumentError> {
        let subs = parse(d, &|p| p)?;
        if subs.is_empty() {
            return Err(DocumentError("morphing needs two visible outlines".into()));
        }
        if subs.len() > MAX_SUBPATHS {
            return Err(DocumentError(format!(
                "morphing supports at most {MAX_SUBPATHS} subpaths per shape"
            )));
        }
        let polys: Vec<Vec<P>> = subs.iter().map(polygon).collect();
        let boxes: Vec<[f64; 4]> = polys.iter().map(|p| bbox(p)).collect();
        let areas: Vec<f64> = subs.iter().map(|s| s.area().abs()).collect();
        // Parent: the smallest closed subpath that contains this one's start.
        let parent: Vec<Option<usize>> = (0..subs.len())
            .map(|i| {
                (0..subs.len())
                    .filter(|&j| {
                        j != i
                            && subs[j].closed
                            && areas[j] > areas[i]
                            && winding(&polys[j], subs[i].start()) != 0
                    })
                    .min_by(|a, b| areas[*a].total_cmp(&areas[*b]).then(a.cmp(b)))
            })
            .collect();
        let frame = boxes
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            });
        // Role: is the area just inside the outline drawn?
        let solid = (0..subs.len())
            .map(|i| {
                let s = &subs[i];
                if !s.closed || s.area() == 0. {
                    return true;
                }
                let (cw_inside, ccw_inside) = side_points(s, boxes[i]);
                let inside = if s.area() > 0. { cw_inside } else { ccw_inside };
                filled(&polys, &subs, inside, evenodd)
            })
            .collect();
        Ok(Shape {
            subs,
            polys,
            boxes,
            parent,
            solid,
            evenodd,
            frame,
        })
    }

    /// Filled outlines clockwise, holes counter-clockwise, if that keeps the
    /// drawing (under rule `evenodd`) identical at the probe points next to every outline.
    fn normalized(&self, evenodd: bool) -> Option<Vec<SubPath>> {
        let subs: Vec<SubPath> = self
            .subs
            .iter()
            .zip(&self.solid)
            .map(|(s, solid)| {
                let want = if *solid { 1. } else { -1. };
                if s.closed && s.area() != 0. && s.area().signum() != want {
                    s.reversed()
                } else {
                    s.clone()
                }
            })
            .collect();
        let polys: Vec<Vec<P>> = subs.iter().map(polygon).collect();
        // Both sides of every segment's midpoint (at most ~4096 probes).
        let total: usize = self.subs.iter().map(|s| s.segs.len()).sum();
        let stride = total.div_ceil(2048).max(1);
        let same = self
            .subs
            .iter()
            .enumerate()
            .filter(|(_, s)| s.closed)
            .flat_map(|(i, s)| {
                let b = self.boxes[i];
                let eps = ((b[2] - b[0]).min(b[3] - b[1]) * 1e-3).max(1e-6);
                s.segs.iter().step_by(stride).flat_map(move |seg| {
                    let (m, t) = (seg.eval(0.5), seg.tangent(0.5));
                    let len = t.0.hypot(t.1).max(1e-12);
                    let (nx, ny) = (-t.1 / len * eps, t.0 / len * eps);
                    [(m.0 + nx, m.1 + ny), (m.0 - nx, m.1 - ny)]
                })
            })
            .all(|p| {
                filled(&self.polys, &self.subs, p, self.evenodd)
                    == filled(&polys, &subs, p, evenodd)
            });
        same.then_some(subs)
    }

    /// Position of `p` relative to box `b` (0..1).
    fn rel(b: [f64; 4], p: P) -> P {
        (
            (p.0 - b[0]) / (b[2] - b[0]).max(1e-9),
            (p.1 - b[1]) / (b[3] - b[1]).max(1e-9),
        )
    }
    fn abs(b: [f64; 4], r: P) -> P {
        (b[0] + r.0 * (b[2] - b[0]), b[1] + r.1 * (b[3] - b[1]))
    }
    fn center(&self, k: usize) -> P {
        let b = self.boxes[k];
        ((b[0] + b[2]) / 2., (b[1] + b[3]) / 2.)
    }

    /// The point in the drawn material of `parent` (inside it, outside its other
    /// children) closest to `near`; `near` itself when it already is.
    fn material_point(&self, parent: Option<usize>, near: P) -> P {
        let Some(par) = parent else {
            return near;
        };
        let holes: Vec<usize> = (0..self.subs.len())
            .filter(|&k| self.parent[k] == Some(par) && self.subs[k].closed)
            .collect();
        let inside = |p: P| {
            winding(&self.polys[par], p) != 0
                && holes.iter().all(|&h| winding(&self.polys[h], p) == 0)
        };
        if inside(near) {
            return near;
        }
        let b = self.boxes[par];
        let mut best: Option<(f64, P)> = None;
        for gy in 0..=48 {
            for gx in 0..=48 {
                let p = Self::abs(b, (gx as f64 / 48., gy as f64 / 48.));
                if inside(p) {
                    let d = dist(p, near);
                    if best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, p));
                    }
                }
            }
        }
        best.map_or(near, |(_, p)| p)
    }
}

/// Minimum-cost assignment of rows to columns (Hungarian method, O(n³)) for a
/// rectangular cost matrix; returns `(row, column)` pairs, min(rows, cols) of them.
fn assignment(cost: &[Vec<f64>]) -> Vec<(usize, usize)> {
    let rows = cost.len();
    let cols = cost.first().map_or(0, Vec::len);
    if rows == 0 || cols == 0 {
        return vec![];
    }
    if rows > cols {
        let t: Vec<Vec<f64>> = (0..cols)
            .map(|c| (0..rows).map(|r| cost[r][c]).collect())
            .collect();
        let mut out: Vec<(usize, usize)> =
            assignment(&t).into_iter().map(|(c, r)| (r, c)).collect();
        out.sort();
        return out;
    }
    if cols > HUNGARIAN_LIMIT {
        // Greedy by increasing cost (deterministic tie-break by index).
        let mut pairs: Vec<(f64, usize, usize)> = (0..rows)
            .flat_map(|r| (0..cols).map(move |c| (r, c)))
            .map(|(r, c)| (cost[r][c], r, c))
            .collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        let (mut used_r, mut used_c) = (vec![false; rows], vec![false; cols]);
        let mut out = vec![];
        for (_, r, c) in pairs {
            if !used_r[r] && !used_c[c] {
                used_r[r] = true;
                used_c[c] = true;
                out.push((r, c));
            }
        }
        out.sort();
        return out;
    }
    // rows <= cols: potentials method (1-based, column 0 is the dummy).
    let inf = f64::INFINITY;
    let (mut u, mut v) = (vec![0.; rows + 1], vec![0.; cols + 1]);
    let (mut p, mut way) = (vec![0usize; cols + 1], vec![0usize; cols + 1]);
    for i in 1..=rows {
        p[0] = i;
        let mut j0 = 0;
        let mut minv = vec![inf; cols + 1];
        let mut used = vec![false; cols + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let (mut delta, mut j1) = (inf, 0);
            for j in 1..=cols {
                if !used[j] {
                    let cur = cost[i0 - 1][j - 1] - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }
            for j in 0..=cols {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }
        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }
    let mut out: Vec<(usize, usize)> = (1..=cols)
        .filter(|&j| p[j] != 0)
        .map(|j| (p[j] - 1, j - 1))
        .collect();
    out.sort();
    out
}

/// What happens to a subpath between two consecutive shapes.
enum Link {
    Pair(usize, usize),
    /// Subpath of the first shape shrinks to the point.
    Shrink(usize, P),
    /// Subpath of the second shape grows from the point.
    Grow(usize, P),
}

/// Correspondence between the subpaths of shapes `a` and `b`, level by level.
fn correspond(a: &Shape, b: &Shape) -> Vec<Link> {
    let mut out = vec![];
    let mut queue: Vec<(Option<usize>, Option<usize>)> = vec![(None, None)];
    let mut qi = 0;
    while qi < queue.len() {
        let (pa, pb) = queue[qi];
        qi += 1;
        let kids = |s: &Shape, p: Option<usize>| -> Vec<usize> {
            (0..s.subs.len()).filter(|&k| s.parent[k] == p).collect()
        };
        let (ka, kb) = (kids(a, pa), kids(b, pb));
        let fa = pa.map_or(a.frame, |p| a.boxes[p]);
        let fb = pb.map_or(b.frame, |p| b.boxes[p]);
        let rel_area = |s: &Shape, k: usize, f: [f64; 4]| {
            (s.subs[k].area().abs() / ((f[2] - f[0]) * (f[3] - f[1])).max(1e-12)).max(1e-9)
        };
        let cost: Vec<Vec<f64>> = ka
            .iter()
            .map(|&i| {
                kb.iter()
                    .map(|&j| {
                        let ra = Shape::rel(fa, a.center(i));
                        let rb = Shape::rel(fb, b.center(j));
                        let d = (ra.0 - rb.0).powi(2) + (ra.1 - rb.1).powi(2);
                        let size = (rel_area(a, i, fa) / rel_area(b, j, fb)).ln().powi(2);
                        let role = if a.solid[i] == b.solid[j] { 0. } else { 4. };
                        let open = if a.subs[i].closed == b.subs[j].closed {
                            0.
                        } else {
                            4.
                        };
                        d + 0.1 * size + role + open
                    })
                    .collect()
            })
            .collect();
        let (mut used_a, mut used_b) = (vec![false; ka.len()], vec![false; kb.len()]);
        for (r, c) in assignment(&cost) {
            used_a[r] = true;
            used_b[c] = true;
            out.push(Link::Pair(ka[r], kb[c]));
            queue.push((Some(ka[r]), Some(kb[c])));
        }
        // Unmatched subtrees collapse onto points at the matching place of the other shape.
        let mut collapse = |from: &Shape, to: &Shape, k: usize, ff, ft, parent_to, shrink: bool| {
            let mut stack = vec![k];
            while let Some(s) = stack.pop() {
                let near = Shape::abs(ft, Shape::rel(ff, from.center(s)));
                let at = if from.solid[s] {
                    near
                } else {
                    to.material_point(parent_to, near)
                };
                out.push(if shrink {
                    Link::Shrink(s, at)
                } else {
                    Link::Grow(s, at)
                });
                let mut children: Vec<usize> = (0..from.subs.len())
                    .filter(|&c| from.parent[c] == Some(s))
                    .collect();
                children.reverse();
                stack.extend(children);
            }
        };
        for (r, &k) in ka.iter().enumerate() {
            if !used_a[r] {
                collapse(a, b, k, fa, fb, pb, true);
            }
        }
        for (c, &k) in kb.iter().enumerate() {
            if !used_b[c] {
                collapse(b, a, k, fb, fa, pa, false);
            }
        }
    }
    out
}

/// Result of [`morph_chain`].
#[derive(Clone, Debug, PartialEq)]
pub struct Morph {
    /// One path per input shape, all with identical command structure.
    pub paths: Vec<String>,
    /// Fill rule that draws every keyframe like its original.
    pub evenodd: bool,
    /// False when no single fill rule reproduces every input exactly (e.g.
    /// overlapping subpaths under different rules); the first shape's rule is
    /// used then and windings are left as authored.
    pub exact: bool,
}

/// Make `shapes` (path data, even-odd fill rule) morph-compatible: every output
/// path has the same subpaths and segment counts; matched subpaths keep their role
/// and drawing direction, unmatched ones grow from or shrink to a point.
pub fn morph_chain(shapes: &[(&str, bool)]) -> Result<Morph, DocumentError> {
    if shapes.len() < 2 {
        return Err(DocumentError("morphing needs at least two shapes".into()));
    }
    let parsed: Vec<Shape> = shapes
        .iter()
        .map(|(d, evenodd)| Shape::new(d, *evenodd))
        .collect::<Result<_, _>>()?;
    // One fill rule for all keyframes: nonzero if it works, then even-odd.
    let mut chosen = None;
    for rule in [false, true] {
        let all: Option<Vec<Vec<SubPath>>> = parsed.iter().map(|s| s.normalized(rule)).collect();
        if let Some(all) = all {
            chosen = Some((rule, all, true));
            break;
        }
    }
    let (evenodd, normalized, exact) = chosen.unwrap_or_else(|| {
        (
            shapes[0].1,
            parsed.iter().map(|s| s.subs.clone()).collect(),
            false,
        )
    });
    // Tracks: one per morphing subpath, with a subpath (or point) per keyframe.
    let mut tracks: Vec<Vec<SubPath>> = normalized[0].iter().map(|s| vec![s.clone()]).collect();
    // Track of each subpath of the current shape.
    let mut current: Vec<usize> = (0..parsed[0].subs.len()).collect();
    for k in 1..parsed.len() {
        let mut next = vec![usize::MAX; parsed[k].subs.len()];
        let mut touched = vec![false; tracks.len()];
        let mut grown = vec![];
        for link in correspond(&parsed[k - 1], &parsed[k]) {
            match link {
                Link::Pair(i, j) => {
                    let t = current[i];
                    tracks[t].push(normalized[k][j].clone());
                    touched[t] = true;
                    next[j] = t;
                }
                Link::Shrink(i, at) => {
                    let t = current[i];
                    let s = &normalized[k - 1][i];
                    tracks[t].push(point_subpath(at, s.segs.len(), s.closed));
                    touched[t] = true;
                }
                Link::Grow(j, at) => grown.push((j, at)),
            }
        }
        // Tracks that already ended as points stay points.
        for (t, track) in tracks.iter_mut().enumerate() {
            if !touched[t] {
                let last = track.last().unwrap().clone();
                track.push(last);
            }
        }
        for (j, at) in grown {
            let s = &normalized[k][j];
            let mut track: Vec<SubPath> = (0..k)
                .map(|_| point_subpath(at, s.segs.len(), s.closed))
                .collect();
            track.push(s.clone());
            next[j] = tracks.len();
            tracks.push(track);
        }
        current = next;
    }
    // Equalise every track: closedness, segment count, start point.
    for track in &mut tracks {
        let closed = track.iter().any(|s| s.closed);
        let count = track.iter().map(|s| s.segs.len()).max().unwrap_or(1);
        for s in track.iter_mut() {
            s.closed = closed;
            subdivide_to(s, count);
        }
        for k in 1..track.len() {
            let (prev, rest) = track.split_at_mut(k);
            let (a, b) = (&prev[k - 1], &mut rest[0]);
            // Normalised shapes already agree in direction; even-odd (or an inexact
            // result) may flip a subpath freely so it does not turn inside out.
            if (evenodd || !exact)
                && a.area() != 0.
                && b.area() != 0.
                && a.area().signum() != b.area().signum()
            {
                *b = b.reversed();
            }
            *b = best_rotation(b, a);
        }
    }
    let paths = (0..parsed.len())
        .map(|k| {
            let subs: Vec<SubPath> = tracks.iter().map(|t| t[k].clone()).collect();
            to_d(&subs, false)
        })
        .collect();
    Ok(Morph {
        paths,
        evenodd,
        exact,
    })
}

/// Make two path data strings morph-compatible (non-zero fill rule). Returns
/// both outlines with identical command structure (all segments as cubics).
pub fn morph_paths(from: &str, to: &str) -> Result<(String, String), DocumentError> {
    let m = morph_chain(&[(from, false), (to, false)])?;
    let mut it = m.paths.into_iter();
    Ok((it.next().unwrap(), it.next().unwrap()))
}

fn local_path(node: &Node) -> Result<(String, bool), DocumentError> {
    match &node.kind {
        NodeKind::Path { d, evenodd, .. } => Ok((d.clone(), *evenodd)),
        NodeKind::Text { .. } => Err(DocumentError(format!(
            "node {}: convert text to a path before morphing",
            node.id
        ))),
        kind => match crate::conversion::generated_path(kind)? {
            NodeKind::Path { d, evenodd, .. } => Ok((d, evenodd)),
            _ => unreachable!(),
        },
    }
}

impl Project {
    /// Animate `source` into the outline of `target` (as seen on the canvas).
    /// The source becomes a morph-ready path; a new autoplay clip of
    /// `duration` seconds holds the two shapes; the target is hidden.
    /// Returns the clip ID.
    pub fn create_morph(
        &mut self,
        source: &str,
        target: &str,
        duration: f64,
    ) -> Result<String, DocumentError> {
        self.create_morph_chain(source, &[target], duration)
    }

    /// Animate `source` through the outlines of `targets` in order, `step`
    /// seconds per change (e.g. "O" → "B" → "I"). Shapes may differ in their
    /// number of subpaths and holes (see [`morph_chain`]); the source takes the
    /// fill rule that draws every shape exactly. The targets are hidden.
    pub fn create_morph_chain(
        &mut self,
        source: &str,
        targets: &[&str],
        step: f64,
    ) -> Result<String, DocumentError> {
        if targets.is_empty() || targets.contains(&source) {
            return Err(DocumentError("choose two different shapes to morph".into()));
        }
        if !(step.is_finite() && step > 0.) {
            return Err(DocumentError("morph duration must be positive".into()));
        }
        self.require_editable(&[source.to_owned()])?;
        let posed: std::collections::HashMap<String, Node> = self
            .authored()
            .evaluate_with_context(0., &Self::authored_context())?
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect();
        let find = |id: &str| {
            self.nodes
                .iter()
                .find(|n| n.id == id)
                .ok_or_else(|| DocumentError(format!("missing node {id}")))
        };
        let mut shapes = vec![local_path(find(source)?)?];
        // Targets as seen on the canvas, in the source's local coordinates.
        let to_local = invert(matrix(&posed[source].transform))
            .ok_or_else(|| DocumentError(format!("node {source} has zero scale")))?;
        for t in targets {
            let (d, evenodd) = local_path(find(t)?)?;
            let to_world = matrix(&posed[*t].transform);
            let subs = parse(&d, &|p| apply(to_local, apply(to_world, p)))?;
            shapes.push((to_d(&subs, false), evenodd));
        }
        let refs: Vec<(&str, bool)> = shapes.iter().map(|(d, e)| (d.as_str(), *e)).collect();
        let morph = morph_chain(&refs)?;
        let mut next = self.clone();
        let node = next.nodes.iter_mut().find(|n| n.id == source).unwrap();
        node.kind = NodeKind::Path {
            bounds: crate::path_bounds(&morph.paths[0])?,
            d: morph.paths[0].clone(),
            evenodd: morph.evenodd,
        };
        node.original_kind = None;
        for t in targets {
            next.nodes.iter_mut().find(|n| n.id == *t).unwrap().visible = false;
        }
        let id = next.unused_id("morph");
        let ease = Easing::CubicBezier {
            x1: 0.42,
            y1: 0.,
            x2: 0.58,
            y2: 1.,
        };
        let last = morph.paths.len() - 1;
        next.clips.push(Clip {
            parameter: None,
            audio_cues: vec![],
            id: id.clone(),
            name: "Morph".into(),
            duration: step * last as f64,
            looping: false,
            autoplay: true,
            blend_mode: BlendMode::Override,
            weight: 1.,
            tracks: vec![Track {
                node_id: source.to_owned(),
                property: Property::D,
                keyframes: morph
                    .paths
                    .into_iter()
                    .enumerate()
                    .map(|(k, d)| Keyframe {
                        time: step * k as f64,
                        value: AnimValue::Path(d),
                        easing: if k == last { Easing::Linear } else { ease },
                    })
                    .collect(),
            }],
        });
        next.validate()?;
        *self = next;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_and_circle_become_compatible() {
        let square = "M0 0 H100 V100 H0 Z";
        let circle = crate::conversion::generated_path(&NodeKind::Circle {
            cx: 50.,
            cy: 50.,
            radius: 50.,
        })
        .unwrap();
        let NodeKind::Path { d: circle, .. } = circle else {
            panic!()
        };
        let (a, b) = morph_paths(square, &circle).unwrap();
        let (va, vb) = (AnimValue::Path(a.clone()), AnimValue::Path(b.clone()));
        assert!(va.compatible(&vb), "{a}\n{b}");
        // The ends still draw the original shapes.
        assert!((crate::path_bounds(&a).unwrap()[2] - 100.).abs() < 1e-6);
        assert!((crate::path_bounds(&b).unwrap()[2] - 100.).abs() < 0.01);
        // Halfway is a valid, in-between outline.
        let AnimValue::Path(mid) = va.interpolate(&vb, 0.5) else {
            panic!()
        };
        assert!(crate::path_bounds(&mid).is_ok());
    }

    #[test]
    fn different_subpath_counts_grow_from_points() {
        let (a, b) =
            morph_paths("M0 0 H10 V10 H0 Z", "M0 0 H10 V10 H0 Z M20 0 H30 V10 H20 Z").unwrap();
        assert_eq!(a.matches('M').count(), 2);
        assert!(AnimValue::Path(a).compatible(&AnimValue::Path(b)));
    }

    #[test]
    fn hungarian_assignment_is_optimal() {
        let cost = vec![vec![4., 1., 3.], vec![2., 0., 5.], vec![3., 2., 2.]];
        let pairs = assignment(&cost);
        let total: f64 = pairs.iter().map(|&(r, c)| cost[r][c]).sum();
        assert_eq!(total, 5.);
        assert_eq!(assignment(&[vec![5., 1., 9.]]), vec![(0, 1)]);
        assert_eq!(assignment(&[vec![5.], vec![1.], vec![9.]]), vec![(1, 0)]);
    }

    #[test]
    fn project_morph_creates_a_clip_in_source_coordinates() {
        let mut p = Project::default();
        let mut star = Node::star("star", 0., 0., 50., 5, 0.5).unwrap();
        star.transform.x = 300.;
        star.transform.y = 200.;
        p.nodes = vec![Node::rect("box", 10., 10., 80., 80.), star];
        let clip = p.create_morph("box", "star", 2.).unwrap();
        assert!(!p.nodes[1].visible, "target hidden");
        // At the end the source looks like the star, at the star's place.
        let end = p.evaluate(2.).unwrap();
        let b = crate::arrange::transformed_bounds(&end[0]);
        assert!((b[0] + b[2] / 2. - 300.).abs() < 1., "{b:?}");
        assert!((b[1] + b[3] / 2. - 200.).abs() < 5., "{b:?}");
        let start = p.evaluate(0.).unwrap();
        let b = crate::arrange::transformed_bounds(&start[0]);
        assert!(
            (b[0] - 10.).abs() < 1e-6 && (b[2] - 80.).abs() < 1e-6,
            "{b:?}"
        );
        assert!(p.clips.iter().any(|c| c.id == clip && c.autoplay));
        let json = p.to_json().unwrap();
        assert_eq!(Project::from_json(&json).unwrap(), p);
        assert!(p.create_morph("box", "box", 1.).is_err());
    }
}
