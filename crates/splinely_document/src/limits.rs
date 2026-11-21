//! Central resource quotas for every collection and size in a project.
//!
//! One table (`LIMITS`) is enforced in three places with the same numbers:
//! parsing (`Project::validate` runs `check_quotas` first, before any
//! per-item work), editing (every CLI/editor edit validates its candidate
//! before committing) and the runtimes (the native runtime loads through
//! `validate`; the browser runtime's `normalize()` mirrors the table and
//! bounds the per-frame evaluation work, see `runtime/src/splinely.js`).
//!
//! Quotas bound memory and work for hostile files; they are deliberately far
//! above anything a real project needs. They are not an execution sandbox.
use crate::*;
use serde::Serialize;

/// Upper bounds, all inclusive. `serde` names are the stable keys reported by
/// `splinely-cli limits` and in quota errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub nodes: usize,
    pub bones: usize,
    pub groups: usize,
    /// Group parent chain (also enforced as "nesting deeper than 32").
    pub group_depth: usize,
    /// Bone parent chain.
    pub bone_depth: usize,
    pub clips: usize,
    /// Tracks over all clips.
    pub tracks: usize,
    /// Keyframes in one track.
    pub keyframes_per_track: usize,
    /// Keyframes over all clips.
    pub keyframes: usize,
    /// Coordinates in one path `d` (node, keyframe or override value).
    pub path_points_per_path: usize,
    /// Coordinates over every path value in the project.
    pub path_points: usize,
    pub state_machines: usize,
    /// States over all machines.
    pub states: usize,
    /// Transitions over all machines.
    pub transitions: usize,
    /// Actions over all states and transitions (enter, exit, transition).
    pub actions: usize,
    /// Property overrides over all states.
    pub overrides: usize,
    pub variables: usize,
    pub blend_spaces: usize,
    pub blend_trees: usize,
    /// Nodes in one blend tree (leaves included).
    pub blend_tree_nodes: usize,
    /// Depth of one blend tree (root = 1).
    pub blend_tree_depth: usize,
    /// Masked layers over all trees (each is expanded once per project).
    pub blend_tree_masks: usize,
    pub behaviors: usize,
    /// Source bytes of one behavior script.
    pub behavior_source_bytes: usize,
    pub followers: usize,
    pub audio_assets: usize,
    pub audio_cues: usize,
    /// Base64 text of one audio asset.
    pub audio_asset_bytes: usize,
    /// Base64 text of all audio assets together.
    pub audio_bytes: usize,
    /// `data:image/...` URIs inside `rawSvg` (the imported source text; drawn
    /// images live in `imageAssets`, see `image_assets`).
    pub embedded_images: usize,
    /// Bytes of those data URIs together.
    pub embedded_image_bytes: usize,
    /// UTF-8 bytes of one text node's text.
    pub text_bytes: usize,
    /// Names (project, nodes, clips) and other short labels.
    pub name_bytes: usize,
    pub custom_js_bytes: usize,
    pub raw_svg_bytes: usize,
    /// JSON nesting depth (the binary decoder uses the same value, `SPLY_MAX_DEPTH`).
    pub nesting_depth: usize,
    /// Worst-case track samples one frame can need: every clip track plus every
    /// blend-tree leaf track (a clip used by N leaves counts N times).
    pub evaluation_work_per_frame: usize,
    /// IK chains (`ikConstraints`), solved every frame after forward kinematics.
    pub ik_constraints: usize,
    /// Bones in one IK chain (also bounds its joint limits).
    pub ik_chain: usize,
    /// Bones influencing one skinned path.
    pub skin_bones: usize,
    /// Skin weights over all skinned paths (one per point and skin bone).
    pub skin_weights: usize,
    /// Clip paths and masks (`mattes`).
    pub mattes: usize,
    /// Member nodes of one matte.
    pub matte_members: usize,
    /// Longest chain matte → (matte clip / member effects) → matte.
    pub matte_depth: usize,
    /// Filter primitives in one node or group filter.
    pub filter_primitives: usize,
    /// Entries of one stroke dash array.
    pub dashes: usize,
    /// Embedded raster images (`imageAssets`).
    pub image_assets: usize,
    /// Decoded bytes of one image asset.
    pub image_asset_bytes: usize,
    /// Decoded bytes of all image assets together.
    pub image_bytes: usize,
    /// Longest pixel edge of one image asset.
    pub image_edge: usize,
    /// Pixels of one image asset (decoded RGBA stays below 64 MiB).
    pub image_pixels: usize,
}

pub const LIMITS: Limits = Limits {
    nodes: 100_000,
    bones: 100_000,
    groups: 100_000,
    group_depth: 32,
    bone_depth: 128,
    clips: 10_000,
    tracks: 200_000,
    keyframes_per_track: 100_000,
    keyframes: 1_000_000,
    path_points_per_path: 1_000_000,
    path_points: 8_000_000,
    state_machines: 1_000,
    states: 10_000,
    transitions: 50_000,
    actions: 100_000,
    overrides: 200_000,
    variables: 10_000,
    blend_spaces: 1_000,
    blend_trees: 1_000,
    blend_tree_nodes: 1_024,
    blend_tree_depth: 32,
    blend_tree_masks: 1_024,
    behaviors: 256,
    behavior_source_bytes: 64 * 1024,
    followers: 10_000,
    audio_assets: 256,
    audio_cues: 10_000,
    audio_asset_bytes: 32 * 1024 * 1024,
    audio_bytes: 48 * 1024 * 1024,
    embedded_images: 32,
    embedded_image_bytes: 8 * 1024 * 1024,
    text_bytes: 64 * 1024,
    name_bytes: 4 * 1024,
    custom_js_bytes: 4 * 1024 * 1024,
    raw_svg_bytes: 16 * 1024 * 1024,
    nesting_depth: crate::binary::SPLY_MAX_DEPTH,
    evaluation_work_per_frame: 2_000_000,
    ik_constraints: 256,
    ik_chain: 32,
    skin_bones: 32,
    skin_weights: 4_000_000,
    mattes: 4096,
    matte_members: 4096,
    matte_depth: 16,
    filter_primitives: 16,
    dashes: 64,
    image_assets: 64,
    image_asset_bytes: 8 * 1024 * 1024,
    image_bytes: 32 * 1024 * 1024,
    image_edge: 8192,
    image_pixels: 16 * 1024 * 1024,
};

/// A broken quota: `key` is the `Limits` field (camelCase), `actual` what the
/// file contains (or the first count over the limit), `limit` the bound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaError {
    pub key: &'static str,
    pub actual: usize,
    pub limit: usize,
    pub context: String,
}
impl std::fmt::Display for QuotaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "resource quota exceeded: {} {} > {} ({})",
            self.key, self.actual, self.limit, self.context
        )
    }
}
impl From<QuotaError> for DocumentError {
    fn from(e: QuotaError) -> Self {
        DocumentError(e.to_string())
    }
}

/// Coordinates in path data: the number of numeric tokens, counted in one
/// linear pass without parsing (an over-count only for odd authoring).
pub fn path_numbers(d: &str) -> usize {
    let bytes = d.as_bytes();
    let mut count = 0;
    let mut in_number = false;
    let mut seen_dot = false;
    let mut prev = 0u8;
    for &b in bytes {
        let digit = b.is_ascii_digit();
        let starts = match b {
            b'0'..=b'9' => !in_number,
            b'.' => !in_number || seen_dot,
            b'-' | b'+' => !matches!(prev, b'e' | b'E'),
            _ => false,
        };
        if starts {
            count += 1;
            in_number = true;
            seen_dot = b == b'.';
        } else if b == b'.' {
            seen_dot = true;
        } else if !(digit || matches!(b, b'e' | b'E') || (matches!(b, b'-' | b'+') && in_number)) {
            in_number = false;
            seen_dot = false;
        }
        prev = b;
    }
    count
}

/// `data:image/` URIs in raw SVG source: count and total bytes up to the next quote.
fn embedded_images(raw: &str) -> (usize, usize) {
    let (mut count, mut bytes) = (0, 0);
    let mut rest = raw;
    while let Some(start) = find_ascii_ci(rest, "data:image/") {
        let tail = &rest[start..];
        let end = tail.find(['"', '\'', ')', '<']).unwrap_or(tail.len());
        count += 1;
        bytes += end;
        rest = &tail[end.max(1)..];
    }
    (count, bytes)
}
fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    (0..h.len().saturating_sub(n.len() - 1)).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

struct Counter {
    error: Option<QuotaError>,
}
impl Counter {
    fn at_most(&mut self, key: &'static str, actual: usize, limit: usize, context: &str) {
        if self.error.is_none() && actual > limit {
            self.error = Some(QuotaError {
                key,
                actual,
                limit,
                context: context.to_string(),
            });
        }
    }
}

impl Project {
    /// Check every quota in `LIMITS`. Runs in time linear in the document size
    /// and allocates nothing per item; `validate` calls it first.
    pub fn check_quotas(&self) -> Result<(), QuotaError> {
        let l = LIMITS;
        let mut q = Counter { error: None };
        q.at_most("nodes", self.nodes.len(), l.nodes, "project.nodes");
        q.at_most("bones", self.bones.len(), l.bones, "project.bones");
        q.at_most("groups", self.groups.len(), l.groups, "project.groups");
        q.at_most("clips", self.clips.len(), l.clips, "project.clips");
        q.at_most(
            "stateMachines",
            self.state_machines.len(),
            l.state_machines,
            "project.stateMachines",
        );
        q.at_most(
            "variables",
            self.variables.len(),
            l.variables,
            "project.variables",
        );
        q.at_most(
            "blendSpaces",
            self.blend_spaces.len(),
            l.blend_spaces,
            "project.blendSpaces",
        );
        q.at_most(
            "blendTrees",
            self.blend_trees.len(),
            l.blend_trees,
            "project.blendTrees",
        );
        q.at_most(
            "behaviors",
            self.behaviors.len(),
            l.behaviors,
            "project.behaviors",
        );
        q.at_most(
            "followers",
            self.followers.len(),
            l.followers,
            "project.followers",
        );
        q.at_most(
            "audioAssets",
            self.audio_assets.len(),
            l.audio_assets,
            "project.audioAssets",
        );
        q.at_most(
            "customJsBytes",
            self.custom_js.len(),
            l.custom_js_bytes,
            "project.customJs",
        );
        q.at_most(
            "rawSvgBytes",
            self.raw_svg.len(),
            l.raw_svg_bytes,
            "project.rawSvg",
        );
        q.at_most("nameBytes", self.name.len(), l.name_bytes, "project.name");
        q.at_most(
            "nameBytes",
            self.description.len(),
            l.name_bytes,
            "project.description",
        );
        if let Some(e) = q.error {
            return Err(e);
        }
        let mut points = 0usize;
        for n in &self.nodes {
            q.at_most(
                "nameBytes",
                n.name.len(),
                l.name_bytes,
                &format!("node {}", n.id),
            );
            match &n.kind {
                NodeKind::Text { text, .. } => q.at_most(
                    "textBytes",
                    text.len(),
                    l.text_bytes,
                    &format!("node {}", n.id),
                ),
                NodeKind::Path { d, .. } => {
                    let p = path_numbers(d);
                    q.at_most(
                        "pathPointsPerPath",
                        p,
                        l.path_points_per_path,
                        &format!("node {}", n.id),
                    );
                    points += p;
                }
                _ => {}
            }
            if let Some(original) = &n.original_kind {
                if let NodeKind::Text { text, .. } = original.as_ref() {
                    q.at_most(
                        "textBytes",
                        text.len(),
                        l.text_bytes,
                        &format!("node {}", n.id),
                    );
                }
            }
            if let Some(m) = &n.motion_path {
                q.at_most(
                    "nameBytes",
                    m.path.len(),
                    l.name_bytes,
                    &format!("node {}", n.id),
                );
            }
            if q.error.is_some() {
                break;
            }
        }
        let (mut tracks, mut keyframes, mut cues) = (0usize, 0usize, self.audio_cues.len());
        for c in &self.clips {
            q.at_most(
                "nameBytes",
                c.name.len(),
                l.name_bytes,
                &format!("clip {}", c.id),
            );
            tracks += c.tracks.len();
            cues += c.audio_cues.len();
            for t in &c.tracks {
                let context = || format!("clip {} track {}.{:?}", c.id, t.node_id, t.property);
                if t.keyframes.len() > l.keyframes_per_track {
                    q.at_most(
                        "keyframesPerTrack",
                        t.keyframes.len(),
                        l.keyframes_per_track,
                        &context(),
                    );
                }
                keyframes += t.keyframes.len();
                if t.property == Property::D {
                    for k in &t.keyframes {
                        if let AnimValue::Path(d) = &k.value {
                            let p = path_numbers(d);
                            if p > l.path_points_per_path {
                                q.at_most(
                                    "pathPointsPerPath",
                                    p,
                                    l.path_points_per_path,
                                    &context(),
                                );
                            }
                            points += p;
                        }
                    }
                }
            }
            if q.error.is_some() || tracks > l.tracks || keyframes > l.keyframes {
                break;
            }
        }
        q.at_most("tracks", tracks, l.tracks, "all clips");
        q.at_most("keyframes", keyframes, l.keyframes, "all clips");
        q.at_most("audioCues", cues, l.audio_cues, "project and clip cues");
        let (mut states, mut transitions, mut actions, mut overrides) = (0, 0, 0, 0);
        for m in &self.state_machines {
            states += m.states.len();
            transitions += m.transitions.len();
            for s in &m.states {
                actions += s.on_enter.len() + s.on_exit.len();
                overrides += s.overrides.len();
                if let Some(a) = &s.announce {
                    q.at_most(
                        "nameBytes",
                        a.len(),
                        l.name_bytes,
                        &format!("machine {} state {}", m.id, s.id),
                    );
                }
                for o in &s.overrides {
                    if let AnimValue::Path(d) = &o.value {
                        points += path_numbers(d);
                    }
                }
            }
            for t in &m.transitions {
                actions += t.actions.len();
            }
        }
        q.at_most("states", states, l.states, "all machines");
        q.at_most("transitions", transitions, l.transitions, "all machines");
        q.at_most("actions", actions, l.actions, "all states and transitions");
        q.at_most("overrides", overrides, l.overrides, "all states");
        q.at_most("pathPoints", points, l.path_points, "all path values");
        let mut audio = 0usize;
        for a in &self.audio_assets {
            q.at_most(
                "audioAssetBytes",
                a.data_base64.len(),
                l.audio_asset_bytes,
                &format!("audio asset {}", a.id),
            );
            q.at_most(
                "nameBytes",
                a.name.len().max(a.mime_type.len()),
                l.name_bytes,
                &format!("audio asset {}", a.id),
            );
            audio += a.data_base64.len();
        }
        q.at_most("audioBytes", audio, l.audio_bytes, "all audio assets");
        let (images, image_bytes) = embedded_images(&self.raw_svg);
        q.at_most(
            "embeddedImages",
            images,
            l.embedded_images,
            "rawSvg data:image URIs",
        );
        q.at_most(
            "embeddedImageBytes",
            image_bytes,
            l.embedded_image_bytes,
            "rawSvg data:image URIs",
        );
        let clip_tracks: std::collections::HashMap<&str, usize> = if self.blend_trees.is_empty() {
            Default::default()
        } else {
            self.clips
                .iter()
                .map(|c| (c.id.as_str(), c.tracks.len()))
                .collect()
        };
        let mut leaf_tracks = 0usize;
        let mut masks = 0usize;
        for tree in &self.blend_trees {
            let (count, depth) = tree.root.size_and_depth();
            q.at_most(
                "blendTreeNodes",
                count,
                l.blend_tree_nodes,
                &format!("blend tree {}", tree.id),
            );
            q.at_most(
                "blendTreeDepth",
                depth,
                l.blend_tree_depth,
                &format!("blend tree {}", tree.id),
            );
            if q.error.is_some() {
                break;
            }
            let mut stack = vec![&tree.root];
            while let Some(node) = stack.pop() {
                if let BlendNode::Layers { layers } = node {
                    masks += layers.iter().filter(|l| l.mask.is_some()).count();
                }
                stack.extend(node.children());
            }
            tree.root.visit_clips(&mut |clip_id| {
                leaf_tracks += clip_tracks.get(clip_id).copied().unwrap_or(0);
            });
        }
        q.at_most(
            "blendTreeMasks",
            masks,
            l.blend_tree_masks,
            "all blend trees",
        );
        for b in &self.behaviors {
            q.at_most(
                "behaviorSourceBytes",
                b.source.len(),
                l.behavior_source_bytes,
                &format!("behavior {}", b.id),
            );
        }
        self.check_rig_quotas(&mut q);
        self.check_effect_quotas(&mut q);
        q.at_most(
            "evaluationWorkPerFrame",
            tracks.saturating_add(leaf_tracks),
            l.evaluation_work_per_frame,
            "clip tracks plus blend-tree leaf tracks",
        );
        match q.error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Project {
    /// IK chains and skins (see `ik.rs`, `skin.rs`).
    fn check_rig_quotas(&self, q: &mut Counter) {
        let l = LIMITS;
        q.at_most(
            "ikConstraints",
            self.ik_constraints.len(),
            l.ik_constraints,
            "project.ikConstraints",
        );
        for ik in &self.ik_constraints {
            let context = || format!("IK constraint {}", ik.id);
            if ik.chain as usize > l.ik_chain || ik.limits.len() > l.ik_chain {
                q.at_most(
                    "ikChain",
                    (ik.chain as usize).max(ik.limits.len()),
                    l.ik_chain,
                    &context(),
                );
            }
        }
        let mut weights = 0usize;
        for n in &self.nodes {
            let Some(skin) = &n.skin else { continue };
            q.at_most(
                "skinBones",
                skin.bones.len(),
                l.skin_bones,
                &format!("node {} skin", n.id),
            );
            for b in &skin.bones {
                weights = weights.saturating_add(b.weights.len());
            }
            if weights > l.skin_weights || q.error.is_some() {
                break;
            }
        }
        q.at_most("skinWeights", weights, l.skin_weights, "all skins");
    }

    /// Mattes, filters, dashes and embedded images (see `effects.rs`).
    fn check_effect_quotas(&self, q: &mut Counter) {
        let l = LIMITS;
        q.at_most("mattes", self.mattes.len(), l.mattes, "project.mattes");
        for m in &self.mattes {
            if m.nodes.len() > l.matte_members {
                q.at_most(
                    "matteMembers",
                    m.nodes.len(),
                    l.matte_members,
                    &format!("matte {}", m.id),
                );
            }
        }
        let effects = self
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.effects.as_ref()))
            .chain(
                self.groups
                    .iter()
                    .map(|g| (g.id.as_str(), g.effects.as_ref())),
            );
        for (id, e) in effects {
            if let Some(e) = e {
                if e.filter.len() > l.filter_primitives {
                    q.at_most(
                        "filterPrimitives",
                        e.filter.len(),
                        l.filter_primitives,
                        &format!("{id} filter"),
                    );
                }
            }
        }
        for n in &self.nodes {
            if let Some(s) = &n.stroke_style {
                if s.dash_array.len() > l.dashes {
                    q.at_most(
                        "dashes",
                        s.dash_array.len(),
                        l.dashes,
                        &format!("node {} strokeStyle", n.id),
                    );
                }
            }
        }
        q.at_most(
            "imageAssets",
            self.image_assets.len(),
            l.image_assets,
            "project.imageAssets",
        );
        let mut total = 0usize;
        for a in &self.image_assets {
            let context = || format!("image asset {}", a.id);
            let bytes = base64_decoded_len(&a.data_base64);
            if bytes > l.image_asset_bytes {
                q.at_most("imageAssetBytes", bytes, l.image_asset_bytes, &context());
            }
            total = total.saturating_add(bytes);
            let edge = a.width.max(a.height) as usize;
            if edge > l.image_edge {
                q.at_most("imageEdge", edge, l.image_edge, &context());
            }
            let pixels = (a.width as u64 * a.height as u64).min(usize::MAX as u64) as usize;
            if pixels > l.image_pixels {
                q.at_most("imagePixels", pixels, l.image_pixels, &context());
            }
        }
        q.at_most("imageBytes", total, l.image_bytes, "all image assets");
    }
}

/// Decoded length of canonical base64 text (padding excluded).
fn base64_decoded_len(text: &str) -> usize {
    let pad = text.bytes().rev().take(2).filter(|&b| b == b'=').count();
    (text.len() / 4 * 3).saturating_sub(pad)
}

/// Deepest nesting of arrays/objects in a JSON value (iterative, no recursion).
pub fn json_depth(value: &serde_json::Value) -> usize {
    let mut max = 0;
    let mut stack = vec![(value, 1usize)];
    while let Some((v, depth)) = stack.pop() {
        match v {
            serde_json::Value::Array(items) => {
                max = max.max(depth);
                stack.extend(items.iter().map(|i| (i, depth + 1)));
            }
            serde_json::Value::Object(map) => {
                max = max.max(depth);
                stack.extend(map.values().map(|i| (i, depth + 1)));
            }
            _ => {}
        }
    }
    max
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_numbers_counts_coordinates() {
        assert_eq!(path_numbers("M0 0 L10 10"), 4);
        assert_eq!(path_numbers("M-1-2.5.5e-3,4"), 4);
        assert_eq!(path_numbers("M1e5 2E-3Z"), 2);
        assert_eq!(path_numbers(""), 0);
        assert_eq!(path_numbers("M.5.5"), 2);
    }

    #[test]
    fn embedded_images_are_counted_case_insensitively() {
        let raw = r#"<image href="data:image/png;base64,AAAA"/><image href='DATA:IMAGE/jpeg;base64,BB'/>"#;
        let (count, bytes) = embedded_images(raw);
        assert_eq!(count, 2);
        assert_eq!(
            bytes,
            "data:image/png;base64,AAAA".len() + "DATA:IMAGE/jpeg;base64,BB".len()
        );
        assert_eq!(embedded_images("no images"), (0, 0));
    }

    #[test]
    fn json_depth_is_iterative() {
        let mut v = serde_json::json!(1);
        for _ in 0..1_000 {
            v = serde_json::Value::Array(vec![v]);
        }
        assert_eq!(json_depth(&v), 1_000);
    }
}
