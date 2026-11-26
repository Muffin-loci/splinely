//! Versioned, editor-independent Splinely documents, evaluation, export and history.
mod accessibility;
mod animation;
mod arrange;
mod behavior;
mod binary;
mod blend_space;
pub mod blend_tree;
mod bones;
mod boolean;
mod browser_host;
mod conversion;
pub mod crash;
mod effects;
mod follow;
mod geometry;
mod groups;
mod history;
mod ik;
mod isolated_preview;
mod json_loading;
pub mod limits;
pub mod migration;
mod model;
mod morph;
mod motion;
pub mod path_edit;
pub mod platform_dirs;
pub mod plugin;
mod primitives;
mod project_file;
mod render;
pub use render::{encode_png, rasterize_svg};
mod rig_edit;
pub mod script;
mod skin;
mod svg;
mod svg_convert;
mod svg_import;
mod svg_import_css;
mod svg_import_gradient;
mod svg_import_image;
mod svg_import_report;
mod svg_import_text;
mod svg_source;
mod text_outline;
mod tree;
mod validation;
mod values;

pub use accessibility::{
    A11yRole, NodeA11y, A11Y_DESCRIPTION_MAX, A11Y_LABEL_MAX, INTERACTIVE_EVENTS,
};
pub use animation::{ClipPlayback, EvalIndex, EvaluationContext};
pub use arrange::{transformed_bounds, AlignEdge, AlignTarget, ArrangePose, Axis, Bounds, Stack};
pub use behavior::*;
pub use binary::{
    crc32c, decode_to_value, encode_value, FALLBACK_MAX_VALUES, SPLY_MAGIC, SPLY_MAJOR,
    SPLY_MAX_DEPTH, SPLY_MINOR,
};
pub use blend_tree::{
    Blend1dChild, Blend2dChild, BlendLayer, BlendMask, BlendNode, BlendTree, LayerMode,
    TreeContext, TreePlayback,
};
pub use boolean::BooleanOp;
pub use effects::effect_limits;
/// SVG markup of effects, shared by exports and the editor's native preview.
pub mod svg_effects {
    pub use crate::effects::{
        effect_attributes, filter_element, filter_region, mask_region, rgb, stroke_attributes,
    };
}
pub use browser_host::BrowserExportOptions;
pub use follow::{blend_values, fade_from_value, smooth_toward, StateFade, MAX_FADE_CHAIN};
pub use groups::group_rig_bone;
pub use history::*;
pub use ik::{IK_CCD_ITERATIONS, IK_ITERATIONS, IK_MAX_CHAIN, IK_MAX_CONSTRAINTS};
pub use limits::{Limits, QuotaError, LIMITS};
pub use model::*;
pub use morph::{morph_chain, morph_paths, Morph};
pub use motion::{MOTION_MAX_CHORDS, MOTION_TOTAL_CHORDS};
pub use project_file::MAX_PROJECT_FILE_BYTES;
pub use script::Behavior;
pub use skin::{
    canonical_path, skin_point_count, SKIN_AUTO_INFLUENCES, SKIN_DEFAULT_FALLOFF, SKIN_MAX_BONES,
};
pub use svg::{EmbedFormat, SvgOptions, MAX_SVG_BYTES, MAX_SVG_GROUP_MARKUP_BYTES};
pub use svg_import::{path_bounds, SvgImportOptions};
pub use svg_import_report::{
    limits as svg_import_limits, ImportDiagnostic, ImportFailure, ImportOutcome, ImportReport,
    ImportStatus,
};
pub use svg_source::SourceSync;
pub use text_outline::{default_font_family, fontdb, system_fonts};
pub use validation::{MAX_ID_BYTES, MIN_CLIP_DURATION, RESERVED_ID};

use serde::Deserialize;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentError(pub String);
impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DocumentError {}
impl From<serde_json::Error> for DocumentError {
    fn from(error: serde_json::Error) -> Self {
        Self(error.to_string())
    }
}

/// Parse a serializable wire type without duplicate members, unknown nested
/// fields, oversized integer tokens, or numeric loss. Missing defaults are allowed.
pub fn from_json_strict<T: serde::de::DeserializeOwned + serde::Serialize>(
    json: &str,
) -> Result<T, DocumentError> {
    let input = json_loading::load_value(json)?;
    let value = T::deserialize(&input)?;
    ensure_preserved(&input, &value)?;
    Ok(value)
}

/// `check_preserved(input, to_value(value))`, skipping the canonical `Value`
/// when the comparing serializer can prove success; otherwise the reference
/// check runs and reports the exact error.
fn ensure_preserved<T: serde::Serialize>(
    input: &serde_json::Value,
    value: &T,
) -> Result<(), DocumentError> {
    if tree::preserved_by(&tree::Tree::from_value(input), value) {
        return Ok(());
    }
    json_loading::check_preserved(input, &serde_json::to_value(value)?, "")
}

/// A strict-load failure with the stable machine-readable code the CLI reports
/// (`invalid_project`, `unknown_field`, `data_loss`, `validation_error`,
/// `serialization_error`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrictLoadError {
    pub code: &'static str,
    pub message: String,
}
impl fmt::Display for StrictLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for StrictLoadError {}

impl Project {
    /// Strictly load a project from an already parsed JSON value tree (for
    /// example `decode_to_value`): normalise, deserialize, reject unknown
    /// fields and any lossy change, then `validate()`. Takes the value by
    /// move; nothing is cloned.
    pub fn from_value_strict(mut value: serde_json::Value) -> Result<Self, StrictLoadError> {
        let fail = |code, message: &dyn fmt::Display| StrictLoadError {
            code,
            message: message.to_string(),
        };
        if !value.is_object() {
            return Err(fail("invalid_project", &"Project must be a JSON object"));
        }
        normalize_project_value(&mut value);
        let project = Self::deserialize(&value).map_err(|e| fail("invalid_project", &e))?;
        let canonical =
            serde_json::to_value(&project).map_err(|e| fail("serialization_error", &e))?;
        json_loading::check_preserved_coded(&value, &canonical, "")?;
        project.validate().map_err(|e| {
            let code = if e.0.starts_with("resource quota exceeded") {
                "quota_exceeded"
            } else {
                "validation_error"
            };
            fail(code, &e)
        })?;
        Ok(project)
    }
    pub fn to_json(&self) -> Result<String, DocumentError> {
        self.validate()?;
        Ok(serde_json::to_string_pretty(self)?)
    }
    /// Strict load from JSON text; text over `MAX_PROJECT_FILE_BYTES` is rejected unparsed.
    pub fn from_json(json: &str) -> Result<Self, DocumentError> {
        if json.len() as u64 > MAX_PROJECT_FILE_BYTES {
            return Err(DocumentError("project file exceeds 64 MiB limit".into()));
        }
        let mut input = json_loading::load_value(json)?;
        normalize_project_value(&mut input);
        let project = Self::deserialize(&input)?;
        ensure_preserved(&input, &project)?;
        project.validate()?;
        Ok(project)
    }
}

/// Fast strict load straight from an arena (binary `.sply`). `None` means
/// "use the reference pipeline": the document would be normalized, fails to
/// deserialize, or the comparing serializer could not prove that nothing is lost.
/// The flag is true when the input also holds every canonical member.
pub(crate) fn fast_load(tree: &tree::Tree<'_>) -> Option<(Project, bool)> {
    if would_normalize(tree) {
        return None;
    }
    let project = <Project as serde::Deserialize>::deserialize(tree.deserializer()).ok()?;
    let complete = tree::preservation(tree, &project)?;
    Some((project, complete))
}

/// Read-only twin of `normalize_project_value`: true if it could change anything.
/// Must stay at least as broad as `drop_legacy_speech` + `drop_explicit_defaults`.
fn would_normalize(t: &tree::Tree<'_>) -> bool {
    use tree::{View, ROOT};
    let is_null = |id: Option<u32>| id.is_some_and(|id| matches!(t.view(id), View::Null));
    let is_zero = |id: Option<u32>| {
        id.is_some_and(|id| match t.view(id) {
            View::U64(0) => true,
            View::F64(f) => f == 0.0,
            _ => false,
        })
    };
    let ids =
        |id: Option<u32>| -> Vec<u32> { id.and_then(|id| t.array_ids(id)).unwrap_or(&[]).to_vec() };
    let is_speak = |action: u32| {
        t.get(action, "type")
            .is_some_and(|ty| matches!(t.view(ty), View::Str("speak")))
    };
    if !matches!(t.view(ROOT), View::Object(_)) {
        return false;
    }
    if t.get(ROOT, "speechCues").is_some() {
        return true;
    }
    for key in ["followers", "groups", "guides", "blendTrees", "behaviors"] {
        if t.get(ROOT, key).is_some_and(|id| t.is_empty_array(id)) {
            return true;
        }
    }
    for follower in ids(t.get(ROOT, "followers")) {
        if is_zero(t.get(follower, "restAngle"))
            || is_null(t.get(follower, "origin"))
            || is_null(t.get(follower, "when"))
        {
            return true;
        }
    }
    for node in ids(t.get(ROOT, "nodes")) {
        if is_null(t.get(node, "motionPath")) {
            return true;
        }
    }
    for machine in ids(t.get(ROOT, "stateMachines")) {
        for state in ids(t.get(machine, "states")) {
            if t.get(state, "onExit")
                .is_some_and(|id| t.is_empty_array(id))
                || ids(t.get(state, "onEnter")).into_iter().any(is_speak)
                || ids(t.get(state, "onExit")).into_iter().any(is_speak)
            {
                return true;
            }
        }
        for transition in ids(t.get(machine, "transitions")) {
            if is_zero(t.get(transition, "blend"))
                || is_null(t.get(transition, "after"))
                || ids(t.get(transition, "actions")).into_iter().any(is_speak)
            {
                return true;
            }
        }
    }
    false
}

/// Prepare authored project JSON for strict loading: run the historical
/// migration steps (`migration::STEPS`) silently. Unknown members still fail
/// later; `migration::migrate_value` reports and can keep them.
pub fn normalize_project_value(project: &mut serde_json::Value) {
    migration::normalize(project);
}
