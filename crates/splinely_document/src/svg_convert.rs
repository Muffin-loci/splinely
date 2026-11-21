//! SVG → editable document conversion with a structured report (see `docs/svg-import.md`).
//!
//! Stages: (1) strict preflight of the XML (allow-list, resource and size limits, `<use>`
//! expansion bound), (2) `<text>`/`<image>` elements are swapped for placeholder rectangles so
//! that usvg supplies document order, transforms and inherited paint, (3) usvg resolves the tree,
//! (4) the tree is walked into nodes; placeholders become text nodes / image diagnostics / nested
//! vector groups. Unsupported appearance fails the whole import; lossy cases are reported.
use crate::svg_import::{valid_import_id, validate_path};
use crate::svg_import_gradient::{map_paint, Mapped, Notes};
use crate::svg_import_image::{
    image_from_bytes, parse_data_uri, sniff, DataImage, ImageError, ImageFormat,
};
use crate::svg_import_report::{limits, ImportReport, ImportStatus};
use crate::svg_import_text::{self as text, TextPlan};
use crate::*;
use roxmltree::{Document, Node as XNode};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;
use usvg::tiny_skia_path::Transform as Ts;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// Shared state of one import (the top-level document and nested SVG images).
pub(crate) struct Ctx {
    pub report: ImportReport,
    pub nodes: Vec<Node>,
    pub groups: Vec<Group>,
    pub ids: HashSet<String>,
    images: usize,
    image_budget: usize,
    nested: usize,
    stops: usize,
    pub mattes: Vec<Matte>,
    pub assets: Vec<ImageAsset>,
    /// Nodes that are clip/mask members (never drawn in the scene).
    pub member_ids: HashSet<String>,
    matte_cache: HashMap<String, String>,
    pub options: SvgImportOptions,
}

impl Ctx {
    pub fn new() -> Self {
        Self {
            report: ImportReport::default(),
            nodes: vec![],
            groups: vec![],
            ids: HashSet::new(),
            images: 0,
            image_budget: limits::IMAGES_TOTAL_BYTES,
            nested: 0,
            stops: 0,
            mattes: vec![],
            assets: vec![],
            member_ids: HashSet::new(),
            matte_cache: HashMap::new(),
            options: SvgImportOptions::default(),
        }
    }
    pub fn reject(
        &mut self,
        code: &'static str,
        element: &str,
        id: Option<&str>,
        attribute: Option<&str>,
        message: impl Into<String>,
    ) -> DocumentError {
        let message = message.into();
        self.report.push(
            ImportStatus::Rejected,
            code,
            element,
            id,
            attribute,
            message.clone(),
        );
        DocumentError(message)
    }
    pub fn unique(&mut self, wanted: String) -> String {
        let mut id = wanted;
        while !self.ids.insert(id.clone()) {
            id.push('_');
        }
        id
    }
}

pub(crate) struct DocInfo {
    pub width: f64,
    pub height: f64,
    pub title: Option<String>,
}

#[derive(Clone, Copy)]
struct Par {
    ax: f64,
    ay: f64,
    none: bool,
    slice: bool,
}

#[derive(Clone)]
enum PhKind {
    Text(Vec<text::Run>),
    Image {
        image: DataImage,
        x: f64,
        y: f64,
        w: Option<f64>,
        h: Option<f64>,
        par: Par,
    },
}

#[derive(Clone)]
struct Placeholder {
    kind: PhKind,
    src_id: Option<String>,
    in_defs: bool,
    seen: bool,
}

#[derive(Default)]
struct Plan {
    edits: Vec<(Range<usize>, String)>,
    phs: Vec<Placeholder>,
    ph_ids: HashMap<String, usize>,
    candidates: usize,
    has_use: bool,
}

const CSS_SHAPE: &[&str] = &[
    "fill",
    "stroke",
    "fill-opacity",
    "stroke-opacity",
    "opacity",
    "stroke-width",
    "fill-rule",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "display",
    "visibility",
    "color",
    "paint-order",
    "clip-path",
    "clip-rule",
    "mask",
    "mask-type",
    "filter",
    "mix-blend-mode",
    "isolation",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
    "flood-color",
    "flood-opacity",
    "lighting-color",
    "color-interpolation-filters",
    "overflow",
    "transform",
];
const CSS_TEXT: &[&str] = &[
    "font-size",
    "font-family",
    "font-weight",
    "font-style",
    "text-anchor",
    "letter-spacing",
    "word-spacing",
    "text-decoration",
    "dominant-baseline",
    "baseline-shift",
    "writing-mode",
    "direction",
];
const CSS_STOP: &[&str] = &["stop-color", "stop-opacity"];
/// Accepted in `style`, but without effect on the document: reported as dropped.
const CSS_IGNORED: &[&str] = &[
    "line-height",
    "text-align",
    "font-variant",
    "font-stretch",
    "font-size-adjust",
    "font-variation-settings",
    "font-feature-settings",
    "unicode-bidi",
    "white-space",
    "text-anchor-x",
    "text-indent",
    "enable-background",
    "color-interpolation",
    "color-rendering",
    "shape-rendering",
    "image-rendering",
    "text-rendering",
    "solid-color",
    "solid-opacity",
    "vector-effect",
    "stroke-alignment",
    "block-progression",
    "baseline-shift",
    "font",
    "cursor",
    "pointer-events",
    "transform-origin",
    "transform-box",
];
const KNOWN_ATTRS: &[&str] = &[
    "id",
    "d",
    "x",
    "y",
    "width",
    "height",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x1",
    "y1",
    "x2",
    "y2",
    "fx",
    "fy",
    "fr",
    "points",
    "transform",
    "viewBox",
    "preserveAspectRatio",
    "version",
    "style",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "offset",
    "dx",
    "dy",
    "rotate",
    "textLength",
    "lengthAdjust",
    "overflow",
    "marker",
    "href",
    "class",
    "clipPathUnits",
    "maskUnits",
    "maskContentUnits",
    "filterUnits",
    "primitiveUnits",
    "patternUnits",
    "patternContentUnits",
    "patternTransform",
    "markerWidth",
    "markerHeight",
    "markerUnits",
    "refX",
    "refY",
    "orient",
    "stdDeviation",
    "in",
    "in2",
    "result",
    "mode",
    "operator",
    "k1",
    "k2",
    "k3",
    "k4",
    "type",
    "values",
    "edgeMode",
    "requiredFeatures",
    "requiredExtensions",
    "systemLanguage",
    "media",
    "xml:space",
    "target",
    "title",
    "pathLength",
];
/// Accepted but without effect on the imported document (reported as dropped).
const IGNORED_ATTRS: &[&str] = &["vector-effect", "stroke-alignment"];
const ALLOWED_TAGS: &[&str] = &[
    "svg",
    "g",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "title",
    "desc",
    "metadata",
    "defs",
    "use",
    "symbol",
    "text",
    "tspan",
    "image",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "pattern",
    "marker",
    "filter",
    "feGaussianBlur",
    "feOffset",
    "feDropShadow",
    "feFlood",
    "feColorMatrix",
    "feBlend",
    "feComposite",
    "feMerge",
    "feMergeNode",
    "feComponentTransfer",
    "feFuncR",
    "feFuncG",
    "feFuncB",
    "feFuncA",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feSpecularLighting",
    "feDistantLight",
    "fePointLight",
    "feSpotLight",
    "feDisplacementMap",
    "feImage",
    "feMorphology",
    "feTile",
    "feTurbulence",
    "switch",
    "a",
    "view",
];
/// Elements dropped with a report, together with their content (nothing runs or loads).
const DROPPED_TAGS: &[&str] = &[
    "script",
    "foreignObject",
    "animate",
    "animateTransform",
    "animateMotion",
    "animateColor",
    "set",
    "mpath",
    "cursor",
    "font",
    "font-face",
    "glyph",
    "missing-glyph",
    "hkern",
    "vkern",
    "textPath",
    "meshgradient",
    "meshGradient",
    "meshrow",
    "meshpatch",
    "hatch",
    "hatchpath",
    "solidcolor",
    "style",
    "iframe",
    "video",
    "audio",
    "canvas",
    "discard",
];

fn is_svg(n: &XNode) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(SVG_NS)
}
fn svg_name<'a>(n: &XNode<'a, '_>) -> &'a str {
    if is_svg(n) {
        n.tag_name().name()
    } else {
        ""
    }
}
fn href<'a>(el: XNode<'a, '_>) -> Option<&'a str> {
    el.attribute("href")
        .or_else(|| el.attribute((XLINK_NS, "href")))
}

fn escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

/// Remove `url(#id)` references to elements of this file; what is left must be URL-free.
fn strip_refs(value: &str, ids: &HashSet<&str>) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find("url(") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        let Some(end) = after.find(')') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let target = after[..end].trim().trim_matches(['"', '\'']).trim();
        if !target.strip_prefix('#').is_some_and(|t| ids.contains(t)) {
            out.push_str(&rest[start..start + 5 + end]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn len_px(value: Option<&str>, font: f64) -> Option<f64> {
    text::first_len(value?, font).0
}

/// A local file referenced by `<image href>`: only with the user's consent, only
/// regular files inside the SVG's own directory, size-capped and sniffed by content.
fn load_local(href: &str, ctx: &mut Ctx) -> Result<DataImage, (&'static str, String)> {
    let h = href.trim();
    let scheme = h
        .split_once(':')
        .filter(|(s, _)| {
            s.len() > 1
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        })
        .map(|(s, _)| s.to_ascii_lowercase());
    let path = match scheme.as_deref() {
        None => h,
        Some("file") => h[5..].trim_start_matches("//"),
        Some(_) => {
            return Err((
                "image-external",
                format!(
                    "remote image {} was not loaded (nothing is ever fetched)",
                    h.chars().take(60).collect::<String>()
                ),
            ))
        }
    };
    let path = path.split(['#', '?']).next().unwrap_or("");
    if !ctx.options.allow_local_files {
        return Err((
            "image-local-consent",
            format!(
                "local image file {} was not read: allow local files for this import to embed it",
                path.chars().take(80).collect::<String>()
            ),
        ));
    }
    let Some(base) = ctx.options.base_dir.clone() else {
        return Err((
            "image-local-consent",
            "local image file was not read: the SVG has no directory to resolve it against".into(),
        ));
    };
    let decoded = {
        let b = path.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match (
                b[i],
                b.get(i + 1..i + 3)
                    .and_then(|x| std::str::from_utf8(x).ok())
                    .and_then(|x| u8::from_str_radix(x, 16).ok()),
            ) {
                (b'%', Some(v)) => {
                    out.push(v);
                    i += 3;
                }
                (c, _) => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        String::from_utf8(out)
            .map_err(|_| ("image-local", "local image path is not UTF-8".to_owned()))?
    };
    let outside = || {
        (
            "image-local",
            format!("local image {decoded} is outside the SVG's directory and was not read"),
        )
    };
    let base = base.canonicalize().map_err(|_| outside())?;
    let full = base.join(&decoded).canonicalize().map_err(|_| {
        (
            "image-local",
            format!("local image {decoded} was not found"),
        )
    })?;
    if !full.starts_with(&base) {
        return Err(outside());
    }
    let meta = std::fs::metadata(&full)
        .map_err(|e| ("image-local", format!("local image {decoded}: {e}")))?;
    if !meta.is_file() || meta.len() > limits::IMAGE_BYTES as u64 {
        return Err((
            "image-too-large",
            format!(
                "local image {decoded} is not a regular file of at most {} bytes",
                limits::IMAGE_BYTES
            ),
        ));
    }
    let bytes =
        std::fs::read(&full).map_err(|e| ("image-local", format!("local image {decoded}: {e}")))?;
    let format = sniff(&bytes).ok_or_else(|| {
        (
            "image-unsupported-type",
            format!("local file {decoded} is not a PNG, JPEG, WebP or SVG image"),
        )
    })?;
    let image = image_from_bytes(format, bytes, &mut ctx.image_budget)
        .map_err(|e| (e.code(), e.message()))?;
    ctx.report.push(
        ImportStatus::Imported,
        "image-local",
        "image",
        None,
        Some("href"),
        format!("local file {decoded} was read with the user's consent and embedded"),
    );
    Ok(image)
}

fn preflight(
    xml: &Document,
    source: &str,
    ctx: &mut Ctx,
    depth: usize,
) -> Result<Plan, DocumentError> {
    let mut plan = Plan::default();
    let gradients: Vec<XNode> = xml
        .descendants()
        .filter(|n| matches!(svg_name(n), "linearGradient" | "radialGradient"))
        .collect();
    if gradients.len() > limits::GRADIENTS {
        return Err(ctx.reject(
            "limit-gradients",
            "linearGradient",
            None,
            None,
            format!("SVG gradient limit is {}", limits::GRADIENTS),
        ));
    }
    let mut by_id: HashMap<&str, XNode> = HashMap::new();
    let mut count = 0;
    for el in xml.descendants().filter(|n| n.is_element()) {
        if el.ancestors().count() > limits::DEPTH {
            return Err(ctx.reject(
                "limit-depth",
                el.tag_name().name(),
                el.attribute("id"),
                None,
                format!("SVG depth limit is {}", limits::DEPTH),
            ));
        }
        count += 1;
        if count > limits::ELEMENTS {
            return Err(ctx.reject(
                "limit-elements",
                el.tag_name().name(),
                None,
                None,
                format!("SVG element limit is {}", limits::ELEMENTS),
            ));
        }
        if let Some(id) = el.attribute("id") {
            if by_id.contains_key(id) {
                ctx.report.push(
                    ImportStatus::Approximated,
                    "duplicate-id",
                    el.tag_name().name(),
                    Some(id),
                    Some("id"),
                    format!("duplicate SVG id {id}: references use the first element"),
                );
            } else {
                by_id.insert(id, el);
            }
        }
    }
    let all_ids: HashSet<&str> = by_id.keys().copied().collect();
    let root = xml.root_element();
    let mut paint_candidates = 0usize;
    for el in xml.descendants().filter(|n| n.is_element()) {
        let name = el.tag_name().name();
        let id = el.attribute("id");
        let ancestors: Vec<XNode> = el.ancestors().skip(1).filter(|n| n.is_element()).collect();
        // Metadata is kept only as raw source text, never interpreted or executed.
        if ancestors
            .iter()
            .any(|n| matches!(svg_name(n), "metadata" | "title" | "desc"))
            || ancestors
                .iter()
                .any(|n| !is_svg(n) || !ALLOWED_TAGS.contains(&svg_name(n)))
        {
            continue;
        }
        if !is_svg(&el) {
            let parent_ok = el
                .parent()
                .is_some_and(|p| matches!(svg_name(&p), "svg" | "defs" | "metadata"));
            if !parent_ok {
                return Err(ctx.reject(
                    "foreign-element",
                    name,
                    id,
                    None,
                    "Foreign SVG element namespace unsupported",
                ));
            }
            ctx.report.push(
                ImportStatus::Dropped,
                "foreign-element",
                name,
                id,
                None,
                format!(
                    "element from another namespace ({}) has no equivalent and was dropped",
                    el.tag_name().namespace().unwrap_or("none")
                ),
            );
            continue;
        }
        if !ALLOWED_TAGS.contains(&name) {
            let (code, msg) = match name {
                "script" => (
                    "script-dropped",
                    "script was dropped (imports never run code)".to_owned(),
                ),
                "foreignObject" => (
                    "foreign-object",
                    "foreignObject (HTML content) has no vector equivalent and was dropped"
                        .to_owned(),
                ),
                n if n.starts_with("animate") || matches!(n, "set" | "mpath" | "discard") => (
                    "animation-dropped",
                    format!(
                        "SVG animation element <{n}> was dropped; the import is the static picture"
                    ),
                ),
                "textPath" => (
                    "text-path",
                    "text on a path is not supported; its text was dropped".to_owned(),
                ),
                _ => (
                    "element-unsupported",
                    format!("unsupported SVG element <{name}> and its content were dropped"),
                ),
            };
            debug_assert!(DROPPED_TAGS.contains(&name) || code == "element-unsupported");
            ctx.report
                .push(ImportStatus::Dropped, code, name, id, None, msg);
            plan.edits.push((el.range(), String::new()));
            continue;
        }
        match name {
            "title" if el.parent().is_some_and(|p| p == root) => {
                if depth == 0 {
                    ctx.report.push(
                        ImportStatus::Imported,
                        "title",
                        name,
                        id,
                        None,
                        "used as the project name",
                    );
                    continue;
                }
                ctx.report.push(
                    ImportStatus::Dropped,
                    "metadata",
                    name,
                    id,
                    None,
                    "title of a nested SVG image is not used",
                );
                continue;
            }
            "title" | "desc" | "metadata" => {
                ctx.report.push(
                    ImportStatus::Dropped,
                    "metadata",
                    name,
                    id,
                    None,
                    "descriptive metadata is kept only in the preserved source text",
                );
                continue;
            }
            _ => {}
        }
        // Attribute rules.
        for attr in el.attributes() {
            let aname = attr.name();
            match attr.namespace() {
                None => {}
                Some(XLINK_NS) if aname == "href" => {}
                Some(text::XML_NS) => continue,
                Some(ns) => {
                    let prefix = el.lookup_prefix(ns).unwrap_or("ns");
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "foreign-attribute",
                        name,
                        None,
                        Some(&format!("{prefix}:{aname}")),
                        "attribute of another namespace (editor metadata) is not imported",
                    );
                    continue;
                }
            }
            let value = attr.value();
            if aname.starts_with("on") || aname == "src" {
                ctx.report.push(
                    ImportStatus::Dropped,
                    "attribute-unsafe",
                    name,
                    id,
                    Some(aname),
                    format!("event/script attribute {aname} was dropped (imports never run code)"),
                );
                continue;
            }
            if aname == "href" {
                let ok = match name {
                    "image" => true,
                    "use" | "linearGradient" | "radialGradient" | "pattern" | "filter"
                    | "feImage" | "mask" | "clipPath" => value.starts_with('#'),
                    _ => false,
                };
                if !ok {
                    let (code, msg) = match name {
                        "a" => ("link-dropped", "link target is not part of the drawing and was dropped".to_owned()),
                        "use" | "linearGradient" | "radialGradient" | "pattern" | "filter" | "feImage" => (
                            "reference-external",
                            format!("<{name}> references another file; only same-document #references are followed (nothing is fetched), so it was dropped"),
                        ),
                        _ => ("attribute-ignored", format!("href on <{name}> has no effect and was dropped")),
                    };
                    ctx.report
                        .push(ImportStatus::Dropped, code, name, id, Some("href"), msg);
                }
                continue;
            }
            if aname == "style" {
                for declaration in value.split(';').filter(|s| !s.trim().is_empty()) {
                    let Some((prop, val)) = declaration.split_once(':') else {
                        ctx.report.push(
                            ImportStatus::Dropped,
                            "css-malformed",
                            name,
                            id,
                            Some("style"),
                            "malformed CSS declaration was ignored",
                        );
                        continue;
                    };
                    let (prop, val) = (prop.trim(), val.trim());
                    if (prop == "marker" && val == "none")
                        || (prop == "overflow" && val == "visible" && name != "svg")
                    {
                        continue;
                    }
                    if CSS_SHAPE.contains(&prop)
                        || CSS_TEXT.contains(&prop)
                        || CSS_STOP.contains(&prop)
                    {
                        continue;
                    }
                    if CSS_IGNORED.contains(&prop)
                        || prop.starts_with("font-variant")
                        || prop.starts_with("-inkscape-")
                    {
                        ctx.report.push(
                            ImportStatus::Dropped,
                            "css-ignored",
                            name,
                            id,
                            Some(prop),
                            "CSS property has no equivalent in the document",
                        );
                        continue;
                    }
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "css-ignored",
                        name,
                        id,
                        Some(prop),
                        format!("CSS property {prop} is not supported and was ignored"),
                    );
                }
            }
            // Only same-document references are followed (never anything fetched).
            let lower = strip_refs(value, &all_ids).to_lowercase();
            if lower.contains("url(") {
                ctx.report.push(
                    ImportStatus::Dropped,
                    "url-unsupported",
                    name,
                    id,
                    Some(aname),
                    "url() reference to another file or a missing element was ignored (nothing is fetched)",
                );
            }
            if IGNORED_ATTRS.contains(&aname) {
                ctx.report.push(
                    ImportStatus::Dropped,
                    "attribute-ignored",
                    name,
                    id,
                    Some(aname),
                    format!("{aname} has no equivalent and was ignored"),
                );
                continue;
            }
            if !(KNOWN_ATTRS.contains(&aname)
                || CSS_SHAPE.contains(&aname)
                || CSS_TEXT.contains(&aname)
                || CSS_STOP.contains(&aname))
                && !aname.starts_with("xmlns")
            {
                ctx.report.push(
                    ImportStatus::Dropped,
                    "attribute-ignored",
                    name,
                    None,
                    Some(aname),
                    "attribute is not part of the supported subset and was ignored",
                );
            }
        }
        if let Some(d) = el.attribute("d") {
            match validate_path(d) {
                // Like browsers, a path is drawn up to its first error.
                Err(e) if e.0.starts_with("Invalid SVG path") && !d.trim().is_empty() => {
                    ctx.report.push(
                        ImportStatus::Approximated,
                        "path-error",
                        name,
                        id,
                        Some("d"),
                        format!("{}; the path is drawn up to the error", e.0),
                    );
                }
                Err(e) => return Err(ctx.reject("path-invalid", name, id, Some("d"), e.0)),
                Ok(()) => {}
            }
        }
        let hidden = el
            .ancestors()
            .filter(|n| n.is_element())
            .any(|n| text::own_prop(n, "display").as_deref() == Some("none"));
        if hidden && text::own_prop(el, "display").as_deref() == Some("none") && name != "stop" {
            ctx.report.push(
                ImportStatus::Dropped,
                "element-hidden",
                name,
                id,
                Some("display"),
                "display:none elements are not rendered and were dropped",
            );
        }
        let in_defs = el
            .ancestors()
            .any(|n| matches!(svg_name(&n), "defs" | "symbol"));
        let in_text_or_image = ancestors
            .iter()
            .any(|n| matches!(svg_name(n), "text" | "image"));
        match name {
            "use" => {
                plan.has_use = true;
                match href(el).map(|h| h.trim_start_matches('#')) {
                    Some(t) if by_id.contains_key(t) => {}
                    _ if hidden => {}
                    _ => ctx.report.push(
                        ImportStatus::Dropped,
                        "use-unresolved",
                        name,
                        id,
                        Some("href"),
                        "<use> target does not exist; nothing is drawn",
                    ),
                }
            }
            "linearGradient" | "radialGradient" => {
                let n = el.children().filter(|c| svg_name(c) == "stop").count();
                ctx.stops += n;
                if n > limits::STOPS_PER_GRADIENT || ctx.stops > limits::STOPS_TOTAL {
                    return Err(ctx.reject(
                        "limit-stops",
                        name,
                        id,
                        None,
                        format!(
                            "SVG gradient stop limits are {} per gradient and {} per import",
                            limits::STOPS_PER_GRADIENT,
                            limits::STOPS_TOTAL
                        ),
                    ));
                }
                // href inheritance chain: bounded, acyclic.
                let mut seen = HashSet::new();
                let mut cur = el;
                let mut hops = 0;
                while let Some(target) =
                    href(cur).and_then(|h| by_id.get(h.trim_start_matches('#')).copied())
                {
                    if !seen.insert(cur.id()) || target == el {
                        return Err(ctx.reject(
                            "gradient-cycle",
                            name,
                            id,
                            Some("href"),
                            "gradient href chain is cyclic",
                        ));
                    }
                    hops += 1;
                    if hops > limits::GRADIENT_HREF_CHAIN {
                        return Err(ctx.reject(
                            "limit-gradient-chain",
                            name,
                            id,
                            Some("href"),
                            format!(
                                "gradient href chain limit is {}",
                                limits::GRADIENT_HREF_CHAIN
                            ),
                        ));
                    }
                    cur = target;
                }
            }
            "tspan" if !ancestors.iter().any(|n| svg_name(n) == "text") => {
                return Err(ctx.reject(
                    "text-child-unsupported",
                    name,
                    id,
                    None,
                    "<tspan> outside <text> is unsupported; import cancelled",
                ));
            }
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                let size = |a: &str| el.attribute(a).and_then(|v| text::first_len(v, 12.).0);
                let empty = match name {
                    "rect" => {
                        size("width").is_some_and(|w| w <= 0.)
                            || size("height").is_some_and(|h| h <= 0.)
                            || el.attribute("width").is_none()
                            || el.attribute("height").is_none()
                    }
                    "circle" => size("r").is_none_or(|r| r <= 0.),
                    _ => false,
                };
                if empty && !hidden {
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "element-empty",
                        name,
                        id,
                        None,
                        "shape has no positive size and draws nothing; dropped",
                    );
                } else if !in_defs && !hidden && !in_text_or_image {
                    paint_candidates += 1;
                }
            }
            "text" if !in_text_or_image && !hidden => {
                let tp: TextPlan =
                    text::plan(el).map_err(|e| ctx.reject(e.code, "text", id, None, e.message))?;
                for n in &tp.notes {
                    ctx.report.push(
                        n.status,
                        n.code,
                        "text",
                        id,
                        n.attribute.as_deref(),
                        n.message.clone(),
                    );
                }
                if tp.runs.is_empty() {
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "text-empty",
                        "text",
                        id,
                        None,
                        "text without characters has nothing to import",
                    );
                    plan.edits.push((el.range(), String::new()));
                    continue;
                }
                let idx = plan.phs.len();
                let rect_id = id.map_or_else(|| format!("__splinely_ph_{idx}"), str::to_owned);
                plan.edits.push((
                    el.range(),
                    placeholder_rect(source, el, &rect_id, tp.bbox, true),
                ));
                plan.ph_ids.insert(rect_id, idx);
                plan.phs.push(Placeholder {
                    kind: PhKind::Text(tp.runs),
                    src_id: id.map(str::to_owned),
                    in_defs,
                    seen: false,
                });
            }
            "image" if !in_text_or_image && !hidden => {
                ctx.images += 1;
                if ctx.images > limits::IMAGES {
                    return Err(ctx.reject(
                        "limit-images",
                        name,
                        id,
                        None,
                        format!("SVG image limit is {}", limits::IMAGES),
                    ));
                }
                let remove = |plan: &mut Plan| plan.edits.push((el.range(), String::new()));
                if depth > 0 {
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "image-nested-dropped",
                        name,
                        id,
                        Some("href"),
                        "images inside an imported SVG image are not imported (nesting limit 1)",
                    );
                    remove(&mut plan);
                    continue;
                }
                let Some(h) = href(el) else {
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "image-no-href",
                        name,
                        id,
                        None,
                        "<image> without href draws nothing; dropped",
                    );
                    remove(&mut plan);
                    continue;
                };
                let parsed = match parse_data_uri(h, &mut ctx.image_budget) {
                    Err(ImageError::External(_)) => load_local(h, ctx),
                    other => other.map_err(|e| (e.code(), e.message())),
                };
                let image = match parsed.and_then(|image| {
                    if image.format == ImageFormat::Svg {
                        return Ok(image);
                    }
                    crate::effects::decode_image(image.format.mime(), &image.bytes)
                        .map(|_| image)
                        .map_err(|m| ("image-malformed", m))
                }) {
                    Ok(image) => image,
                    Err((code, message)) => {
                        ctx.report.push(
                            ImportStatus::Dropped,
                            code,
                            name,
                            id,
                            Some("href"),
                            message,
                        );
                        remove(&mut plan);
                        continue;
                    }
                };
                let font = text::font_size(el);
                let (x, y) = (
                    len_px(el.attribute("x"), font).unwrap_or(0.),
                    len_px(el.attribute("y"), font).unwrap_or(0.),
                );
                let (w, h) = (
                    len_px(el.attribute("width"), font),
                    len_px(el.attribute("height"), font),
                );
                if w.is_some_and(|v| v <= 0.) || h.is_some_and(|v| v <= 0.) {
                    ctx.report.push(
                        ImportStatus::Dropped,
                        "element-empty",
                        name,
                        id,
                        None,
                        "image with zero width or height draws nothing; dropped",
                    );
                    remove(&mut plan);
                    continue;
                }
                let par = el
                    .attribute("preserveAspectRatio")
                    .and_then(|v| v.parse::<svgtypes::AspectRatio>().ok())
                    .unwrap_or(svgtypes::AspectRatio {
                        defer: false,
                        align: svgtypes::Align::XMidYMid,
                        slice: false,
                    });
                use svgtypes::Align as A;
                let (ax, ay) = match par.align {
                    A::XMinYMin => (0., 0.),
                    A::XMidYMin => (0.5, 0.),
                    A::XMaxYMin => (1., 0.),
                    A::XMinYMid => (0., 0.5),
                    A::XMaxYMid => (1., 0.5),
                    A::XMinYMax => (0., 1.),
                    A::XMidYMax => (0.5, 1.),
                    A::XMaxYMax => (1., 1.),
                    A::XMidYMid | A::None => (0.5, 0.5),
                };
                let (rw, rh) = (
                    w.unwrap_or(f64::from(image.width.max(1))),
                    h.unwrap_or(f64::from(image.height.max(1))),
                );
                let idx = plan.phs.len();
                let rect_id = id.map_or_else(|| format!("__splinely_ph_{idx}"), str::to_owned);
                plan.edits.push((
                    el.range(),
                    placeholder_rect(source, el, &rect_id, [x, y, rw, rh], false),
                ));
                plan.ph_ids.insert(rect_id, idx);
                plan.phs.push(Placeholder {
                    kind: PhKind::Image {
                        image,
                        x,
                        y,
                        w,
                        h,
                        par: Par {
                            ax,
                            ay,
                            none: par.align == A::None,
                            slice: par.slice,
                        },
                    },
                    src_id: id.map(str::to_owned),
                    in_defs,
                    seen: false,
                });
            }
            _ => {}
        }
    }
    plan.candidates = paint_candidates;
    // `<use>` expansion bound (billion laughs): total expanded element count is computed
    // with memoisation, cycles and over-deep chains are rejected before usvg sees the file.
    fn size(
        el: XNode,
        by_id: &HashMap<&str, XNode>,
        memo: &mut HashMap<roxmltree::NodeId, u64>,
        stack: &mut Vec<roxmltree::NodeId>,
        depth: usize,
    ) -> Result<u64, &'static str> {
        if let Some(v) = memo.get(&el.id()) {
            return Ok(*v);
        }
        if stack.contains(&el.id()) {
            return Err("use-cycle");
        }
        if depth > limits::DEPTH + limits::USE_DEPTH {
            return Err("limit-use-depth");
        }
        stack.push(el.id());
        let mut total = 1u64;
        for c in el.children().filter(|c| c.is_element()) {
            total = total.saturating_add(size(c, by_id, memo, stack, depth + 1)?);
        }
        if svg_name(&el) == "use" {
            if let Some(t) = href(el).and_then(|h| by_id.get(h.trim_start_matches('#'))) {
                total = total.saturating_add(size(*t, by_id, memo, stack, depth + 1)?);
            }
        }
        stack.pop();
        if total > limits::EXPANDED_ELEMENTS {
            return Err("limit-expansion");
        }
        memo.insert(el.id(), total);
        Ok(total)
    }
    if plan.has_use {
        let mut memo = HashMap::new();
        if let Err(code) = size(root, &by_id, &mut memo, &mut vec![], 0) {
            let msg = match code {
                "use-cycle" => "<use> references form a cycle".to_owned(),
                "limit-use-depth" => {
                    format!("<use> chain deeper than {} levels", limits::USE_DEPTH)
                }
                _ => format!(
                    "<use> expansion exceeds {} elements (billion-laughs guard)",
                    limits::EXPANDED_ELEMENTS
                ),
            };
            return Err(ctx.reject(code, "use", None, Some("href"), msg));
        }
    }
    Ok(plan)
}

const COPIED: &[&str] = &[
    "transform",
    "opacity",
    "fill",
    "stroke",
    "stroke-width",
    "fill-opacity",
    "stroke-opacity",
    "fill-rule",
    "display",
    "visibility",
    "color",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "paint-order",
];

/// `<rect>` standing in for a `<text>`/`<image>`: same paint, transform and visibility.
fn placeholder_rect(source: &str, el: XNode, id: &str, bbox: [f64; 4], paint: bool) -> String {
    let start = el.range().start;
    let qname_end = source[start + 1..]
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .map_or(start + 1, |i| start + 1 + i);
    let qname = &source[start + 1..qname_end];
    let tag = match qname.rsplit_once(':') {
        Some((prefix, _)) => format!("{prefix}:rect"),
        None => "rect".to_owned(),
    };
    let mut s = format!(
        "<{tag} id=\"{}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"",
        escape(id),
        bbox[0],
        bbox[1],
        bbox[2],
        bbox[3]
    );
    for a in el.attributes().filter(|a| a.namespace().is_none()) {
        let n = a.name();
        if COPIED.contains(&n) && (paint || !matches!(n, "fill" | "stroke")) {
            let _ = write!(s, " {n}=\"{}\"", escape(a.value()));
        }
    }
    if let Some(style) = el.attribute("style") {
        let kept: Vec<&str> = style
            .split(';')
            .filter(|d| {
                d.split_once(':').is_some_and(|(k, _)| {
                    COPIED.contains(&k.trim()) && (paint || !matches!(k.trim(), "fill" | "stroke"))
                })
            })
            .collect();
        if !kept.is_empty() {
            let _ = write!(s, " style=\"{}\"", escape(&kept.join(";")));
        }
    }
    if !paint {
        s.push_str(" fill=\"#000\" stroke=\"none\"");
    }
    s.push_str("/>");
    s
}

fn decompose(t: Ts) -> (Transform, bool, bool) {
    let (a, b, c, d) = (t.sx as f64, t.ky as f64, t.kx as f64, t.sy as f64);
    let sx = a.hypot(b);
    if sx < 1e-9 {
        return (Transform::default(), false, true);
    }
    let sy = (a * d - b * c) / sx;
    let skewed = sy.abs() < 1e-9 || (a * c + b * d).abs() / (sx * sy.abs()) > 1e-4;
    let r = |v: f64| (v * 1e6).round() / 1e6 + 0.;
    (
        Transform {
            x: r(t.tx as f64),
            y: r(t.ty as f64),
            rotation: r(b.atan2(a).to_degrees()),
            scale_x: r(sx),
            scale_y: r(sy),
        },
        skewed,
        false,
    )
}

/// What the walk is producing: scene content, clip-path members or mask members.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Scene,
    Clip,
    Mask,
}

struct Walk<'a> {
    ctx: &'a mut Ctx,
    plan: Plan,
    prefix: &'a str,
    base: Ts,
    depth: usize,
    emitted: usize,
    mode: Mode,
}

fn paint_count(g: &usvg::Group) -> usize {
    g.children()
        .iter()
        .map(|n| match n {
            usvg::Node::Group(g) => paint_count(g),
            usvg::Node::Path(p) => usize::from(p.is_visible()),
            _ => 2,
        })
        .sum()
}

fn blend_effect(mode: usvg::BlendMode) -> BlendEffect {
    use usvg::BlendMode as B;
    match mode {
        B::Normal => BlendEffect::Normal,
        B::Multiply => BlendEffect::Multiply,
        B::Screen => BlendEffect::Screen,
        B::Overlay => BlendEffect::Overlay,
        B::Darken => BlendEffect::Darken,
        B::Lighten => BlendEffect::Lighten,
        B::ColorDodge => BlendEffect::ColorDodge,
        B::ColorBurn => BlendEffect::ColorBurn,
        B::HardLight => BlendEffect::HardLight,
        B::SoftLight => BlendEffect::SoftLight,
        B::Difference => BlendEffect::Difference,
        B::Exclusion => BlendEffect::Exclusion,
        B::Hue => BlendEffect::Hue,
        B::Saturation => BlendEffect::Saturation,
        B::Color => BlendEffect::Color,
        B::Luminosity => BlendEffect::Luminosity,
    }
}

/// Scene bounding box of a local rectangle.
fn transformed_rect(t: Ts, x: f32, y: f32, w: f32, h: f32) -> [f64; 4] {
    let mut pts = [
        usvg::tiny_skia_path::Point::from_xy(x, y),
        usvg::tiny_skia_path::Point::from_xy(x + w, y),
        usvg::tiny_skia_path::Point::from_xy(x, y + h),
        usvg::tiny_skia_path::Point::from_xy(x + w, y + h),
    ];
    t.map_points(&mut pts);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in pts {
        x0 = x0.min(p.x as f64);
        y0 = y0.min(p.y as f64);
        x1 = x1.max(p.x as f64);
        y1 = y1.max(p.y as f64);
    }
    [x0, y0, x1 - x0, y1 - y0]
}

/// True when `t` only rotates, mirrors, uniformly scales and translates.
fn is_similarity(t: Ts) -> bool {
    let (a, b, c, d) = (t.sx as f64, t.ky as f64, t.kx as f64, t.sy as f64);
    let sx = a.hypot(b);
    let sy = c.hypot(d);
    sx > 1e-12 && (sx - sy).abs() <= 1e-5 * sx.max(sy) && (a * c + b * d).abs() <= 1e-5 * sx * sy
}

fn path_data(path: &usvg::tiny_skia_path::Path) -> String {
    let mut d = String::new();
    for segment in path.segments() {
        use usvg::tiny_skia_path::PathSegment::*;
        let _ = match segment {
            MoveTo(p) => write!(d, "M{} {} ", p.x, p.y),
            LineTo(p) => write!(d, "L{} {} ", p.x, p.y),
            QuadTo(a, b) => write!(d, "Q{} {} {} {} ", a.x, a.y, b.x, b.y),
            CubicTo(a, b, c) => {
                write!(d, "C{} {} {} {} {} {} ", a.x, a.y, b.x, b.y, c.x, c.y)
            }
            Close => write!(d, "Z "),
        };
    }
    d
}

/// Which paint of a usvg path a node takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Fill and (uniform) stroke on one node.
    Both,
    FillOnly,
    /// Stroke only (paint order stroke-first: drawn below the fill).
    StrokeOnly,
    /// The stroke converted to a filled outline (nonuniform transform).
    Outline,
}

impl Walk<'_> {
    fn visit(
        &mut self,
        group: &usvg::Group,
        parent_opacity: f32,
        parent_group: Option<String>,
    ) -> Result<(), DocumentError> {
        for child in group.children() {
            match child {
                usvg::Node::Group(g) => self.group(g, parent_opacity, &parent_group)?,
                usvg::Node::Path(path) => self.path(path, parent_opacity, &parent_group)?,
                usvg::Node::Image(_) | usvg::Node::Text(_) => self.ctx.report.push(
                    ImportStatus::Dropped,
                    "node-unsupported",
                    "image",
                    None,
                    None,
                    "element the SVG engine resolved to an unsupported image/text node was dropped",
                ),
            }
        }
        Ok(())
    }

    fn unique_group_id(&mut self, wanted: Option<&str>, fallback: &str) -> String {
        let base = match wanted {
            Some(id)
                if valid_import_id(id)
                    && id != "splinely-project"
                    && !self.plan.ph_ids.contains_key(id) =>
            {
                id.to_owned()
            }
            _ => format!(
                "{fallback}-{}",
                self.ctx.groups.len() + self.ctx.mattes.len() + 1
            ),
        };
        self.ctx.unique(format!("{}{}", self.prefix, base))
    }

    fn group(
        &mut self,
        g: &usvg::Group,
        opacity: f32,
        parent: &Option<String>,
    ) -> Result<(), DocumentError> {
        let has_effects = g.clip_path().is_some()
            || g.mask().is_some()
            || !g.filters().is_empty()
            || g.blend_mode() != usvg::BlendMode::Normal
            || (g.opacity().get() != 1. && paint_count(g) > 1);
        let src_id = (!g.id().is_empty()).then(|| g.id());
        if !has_effects || self.mode == Mode::Clip {
            if has_effects {
                self.ctx.report.push(
                    ImportStatus::Approximated,
                    "clip-nested-effects",
                    "clipPath",
                    src_id,
                    None,
                    "clipping, masks and filters inside a clip path are ignored (only the outlines count)",
                );
            }
            let mut inner = parent.clone();
            if self.mode == Mode::Scene
                && src_id.is_some_and(|id| {
                    valid_import_id(id)
                        && id != "splinely-project"
                        && !self.plan.ph_ids.contains_key(id)
                })
            {
                let id = self.unique_group_id(src_id, "svg-group");
                self.ctx.groups.push(Group {
                    id: id.clone(),
                    name: g.id().to_owned(),
                    parent_id: parent.clone(),
                    rig: None,
                    effects: None,
                });
                self.ctx.report.push(
                    ImportStatus::Imported,
                    "group",
                    "g",
                    Some(&id),
                    None,
                    "became a named group",
                );
                inner = Some(id);
            }
            return self.visit(g, opacity * g.opacity().get(), inner);
        }
        let to_scene = g.abs_transform().post_concat(self.base);
        let mut effects = Effects::default();
        if let Some(c) = g.clip_path() {
            effects.clip = self.clip_matte(c, to_scene)?;
        }
        if let Some(m) = g.mask() {
            effects.mask = self.mask_matte(m, to_scene)?;
        }
        if !g.filters().is_empty() {
            if let Some((filter, region)) = self.filter(g, to_scene)? {
                effects.filter = filter;
                effects.filter_region = Some(region);
            }
        }
        if g.blend_mode() != usvg::BlendMode::Normal {
            effects.blend = Some(blend_effect(g.blend_mode()));
        }
        let (nodes_before, groups_before) = (self.ctx.nodes.len(), self.ctx.groups.len());
        self.visit(g, opacity, parent.clone())?;
        let top: Vec<usize> = (nodes_before..self.ctx.nodes.len())
            .filter(|&i| {
                !self.ctx.member_ids.contains(&self.ctx.nodes[i].id)
                    && self.ctx.nodes[i].group == *parent
            })
            .collect();
        let top_groups: Vec<usize> = (groups_before..self.ctx.groups.len())
            .filter(|&i| self.ctx.groups[i].parent_id == *parent)
            .collect();
        let group_opacity = g.opacity().get() as f64;
        if top.is_empty() && top_groups.is_empty() {
            return Ok(());
        }
        if top.len() == 1 && top_groups.is_empty() && self.ctx.nodes[top[0]].effects.is_none() {
            let node = &mut self.ctx.nodes[top[0]];
            node.style.opacity *= group_opacity;
            if !effects.is_empty() {
                node.effects = Some(effects);
            }
            return Ok(());
        }
        if self.mode == Mode::Mask {
            // Mask members cannot be grouped: the effects go onto each member.
            let lossy = !effects.filter.is_empty() || effects.mask.is_some() || group_opacity != 1.;
            for &i in &top {
                let node = &mut self.ctx.nodes[i];
                node.style.opacity *= group_opacity;
                if node.effects.is_none() && !effects.is_empty() {
                    node.effects = Some(effects.clone());
                }
            }
            if lossy {
                self.ctx.report.push(
                    ImportStatus::Approximated,
                    "mask-group-effects",
                    "mask",
                    src_id,
                    None,
                    "group opacity, filter or mask inside a mask was applied to each shape separately",
                );
            }
            return Ok(());
        }
        effects.opacity = group_opacity;
        let id = self.unique_group_id(src_id, "svg-group");
        for &i in &top {
            self.ctx.nodes[i].group = Some(id.clone());
        }
        for &i in &top_groups {
            self.ctx.groups[i].parent_id = Some(id.clone());
        }
        self.ctx.groups.push(Group {
            id: id.clone(),
            name: g.id().to_owned(),
            parent_id: parent.clone(),
            rig: None,
            effects: Some(effects),
        });
        self.ctx.report.push(
            ImportStatus::Imported,
            "group",
            "g",
            Some(&id),
            None,
            "became a group carrying its clip, mask, filter, opacity or blend mode",
        );
        Ok(())
    }

    /// Walk matte content into member nodes (scene coordinates through `base`).
    fn members(
        &mut self,
        root: &usvg::Group,
        base: Ts,
        mode: Mode,
    ) -> Result<Vec<String>, DocumentError> {
        let saved = (self.base, self.mode);
        self.base = base;
        self.mode = mode;
        let before = self.ctx.nodes.len();
        let result = self.visit(root, 1., None);
        (self.base, self.mode) = saved;
        result?;
        let members: Vec<String> = self.ctx.nodes[before..]
            .iter()
            .map(|n| n.id.clone())
            .filter(|id| !self.ctx.member_ids.contains(id))
            .collect();
        for m in &members {
            self.ctx.member_ids.insert(m.clone());
        }
        Ok(members)
    }

    fn clip_matte(
        &mut self,
        c: &usvg::ClipPath,
        to_scene: Ts,
    ) -> Result<Option<String>, DocumentError> {
        let base = c.transform().post_concat(to_scene);
        let key = format!("clip:{}:{:?}", c.id(), base);
        if let Some(id) = self.ctx.matte_cache.get(&key) {
            return Ok(Some(id.clone()));
        }
        if self.ctx.mattes.len() >= limits::MATTES {
            return Err(self.ctx.reject(
                "limit-mattes",
                "clipPath",
                Some(c.id()),
                None,
                format!("at most {} clip paths and masks", limits::MATTES),
            ));
        }
        let nodes = self.members(c.root(), base, Mode::Clip)?;
        if nodes.is_empty() {
            self.ctx.report.push(
                ImportStatus::Approximated,
                "clip-empty",
                "clipPath",
                Some(c.id()),
                None,
                "clip path without drawable outlines was ignored (it would hide everything)",
            );
            return Ok(None);
        }
        let clip = match c.clip_path() {
            Some(inner) => self.clip_matte(inner, to_scene)?,
            None => None,
        };
        let id = self.unique_group_id(Some(c.id()), "clip");
        self.ctx.mattes.push(Matte {
            id: id.clone(),
            kind: MatteKind::Clip,
            nodes,
            region: None,
            clip,
        });
        self.ctx.matte_cache.insert(key, id.clone());
        self.ctx.report.push(
            ImportStatus::Imported,
            "clip",
            "clipPath",
            Some(&id),
            None,
            "became a clip matte of editable outlines",
        );
        Ok(Some(id))
    }

    fn mask_matte(
        &mut self,
        m: &usvg::Mask,
        to_scene: Ts,
    ) -> Result<Option<String>, DocumentError> {
        let key = format!("mask:{}:{:?}", m.id(), to_scene);
        if let Some(id) = self.ctx.matte_cache.get(&key) {
            return Ok(Some(id.clone()));
        }
        if self.ctx.mattes.len() >= limits::MATTES {
            return Err(self.ctx.reject(
                "limit-mattes",
                "mask",
                Some(m.id()),
                None,
                format!("at most {} clip paths and masks", limits::MATTES),
            ));
        }
        if m.mask().is_some() {
            self.ctx.report.push(
                ImportStatus::Approximated,
                "mask-nested",
                "mask",
                Some(m.id()),
                Some("mask"),
                "a mask on a mask is ignored",
            );
        }
        let r = m.rect();
        let region = transformed_rect(to_scene, r.x(), r.y(), r.width(), r.height());
        if !is_similarity(to_scene) || (to_scene.ky != 0. || to_scene.kx != 0.) {
            self.ctx.report.push(
                ImportStatus::Approximated,
                "mask-region",
                "mask",
                Some(m.id()),
                None,
                "rotated or skewed mask region became its bounding box",
            );
        }
        let nodes = self.members(m.root(), to_scene, Mode::Mask)?;
        let id = self.unique_group_id(Some(m.id()), "mask");
        let kind = match m.kind() {
            usvg::MaskType::Luminance => MatteKind::Luminance,
            usvg::MaskType::Alpha => MatteKind::Alpha,
        };
        if nodes.is_empty() {
            // An empty mask hides everything: keep that with an invisible member.
            let mut hide = Node::new(
                self.ctx.unique(format!("{id}-empty")),
                NodeKind::Rect {
                    x: region[0],
                    y: region[1],
                    width: region[2].max(0.),
                    height: region[3].max(0.),
                    rx: 0.,
                },
            );
            hide.style.fill.a = 0.;
            self.ctx.member_ids.insert(hide.id.clone());
            let hid = hide.id.clone();
            self.push_node(hide, "mask", "empty mask (hides its content)")?;
            self.ctx.mattes.push(Matte {
                id: id.clone(),
                kind,
                nodes: vec![hid],
                region: Some(region),
                clip: None,
            });
        } else {
            self.ctx.mattes.push(Matte {
                id: id.clone(),
                kind,
                nodes,
                region: Some(region),
                clip: None,
            });
        }
        self.ctx.matte_cache.insert(key, id.clone());
        self.ctx.report.push(
            ImportStatus::Imported,
            "mask",
            "mask",
            Some(&id),
            None,
            "became a mask matte of editable nodes",
        );
        Ok(Some(id))
    }

    /// The group's filter as a primitive chain in scene units, or `None` (reported) if unsupported.
    #[allow(clippy::type_complexity)]
    fn filter(
        &mut self,
        g: &usvg::Group,
        to_scene: Ts,
    ) -> Result<Option<(Vec<FilterPrimitive>, [f64; 4])>, DocumentError> {
        use usvg::filter::{ColorMatrixKind, CompositeOperator as Op, Input, Kind};
        let filters = g.filters();
        let f = &filters[0];
        let fid = Some(f.id());
        if filters.len() > 1 {
            self.ctx.report.push(
                ImportStatus::Approximated,
                "filter-chain",
                "filter",
                fid,
                Some("filter"),
                "only the first of several filters is kept",
            );
        }
        let (a, b, c, d) = (
            to_scene.sx as f64,
            to_scene.ky as f64,
            to_scene.kx as f64,
            to_scene.sy as f64,
        );
        let scale = (a * d - b * c).abs().sqrt();
        if !is_similarity(to_scene) {
            self.ctx.report.push(ImportStatus::Approximated, "filter-transform", "filter", fid, None, "filter under a skewed or nonuniform transform: blur radii and offsets use the average scale");
        }
        let map_offset =
            |dx: f32, dy: f32| (a * dx as f64 + c * dy as f64, b * dx as f64 + d * dy as f64);
        let mut names: HashMap<String, String> = HashMap::new();
        let input = |i: &Input, names: &HashMap<String, String>| match i {
            Input::SourceGraphic => "SourceGraphic".to_owned(),
            Input::SourceAlpha => "SourceAlpha".to_owned(),
            Input::Reference(r) => names.get(r).cloned().unwrap_or_default(),
        };
        let color = |c: usvg::Color, o: f32| {
            let mut col = Color::rgb(c.red, c.green, c.blue);
            col.a = o as f64;
            col
        };
        let mut out = vec![];
        let mut subregion = false;
        for (i, p) in f.primitives().iter().enumerate() {
            subregion |= p.rect() != f.rect();
            let (inp, kind) = match p.kind() {
                Kind::GaussianBlur(b) => (
                    input(b.input(), &names),
                    FilterKind::GaussianBlur {
                        std_dev_x: b.std_dev_x().get() as f64 * scale,
                        std_dev_y: b.std_dev_y().get() as f64 * scale,
                    },
                ),
                Kind::Offset(o) => {
                    let (dx, dy) = map_offset(o.dx(), o.dy());
                    (input(o.input(), &names), FilterKind::Offset { dx, dy })
                }
                Kind::DropShadow(s) => {
                    let (dx, dy) = map_offset(s.dx(), s.dy());
                    (
                        input(s.input(), &names),
                        FilterKind::DropShadow {
                            dx,
                            dy,
                            std_dev_x: s.std_dev_x().get() as f64 * scale,
                            std_dev_y: s.std_dev_y().get() as f64 * scale,
                            color: color(s.color(), s.opacity().get()),
                        },
                    )
                }
                Kind::Flood(fl) => (
                    String::new(),
                    FilterKind::Flood {
                        color: color(fl.color(), fl.opacity().get()),
                    },
                ),
                Kind::ColorMatrix(m) => (
                    input(m.input(), &names),
                    match m.kind() {
                        ColorMatrixKind::Matrix(v) => {
                            let v: Vec<f64> = v.iter().map(|x| *x as f64).collect();
                            let identity_rgb =
                                (0..15).all(|k| v[k] == if k % 6 == 0 { 1. } else { 0. });
                            if identity_rgb
                                && v[15..18].iter().all(|x| *x == 0.)
                                && v[19] == 0.
                                && (0. ..=1.).contains(&v[18])
                            {
                                FilterKind::Opacity { value: v[18] }
                            } else {
                                FilterKind::ColorMatrix { values: v }
                            }
                        }
                        ColorMatrixKind::Saturate(s) => FilterKind::Saturate {
                            value: (s.get() as f64).min(1e3),
                        },
                        ColorMatrixKind::HueRotate(deg) => FilterKind::HueRotate {
                            degrees: *deg as f64,
                        },
                        ColorMatrixKind::LuminanceToAlpha => FilterKind::LuminanceToAlpha,
                    },
                ),
                Kind::Blend(bl) => (
                    input(bl.input1(), &names),
                    FilterKind::Blend {
                        in2: input(bl.input2(), &names),
                        mode: blend_effect(bl.mode()),
                    },
                ),
                Kind::Composite(co) => {
                    let (operator, k) = match co.operator() {
                        Op::Over => (CompositeOperator::Over, None),
                        Op::In => (CompositeOperator::In, None),
                        Op::Out => (CompositeOperator::Out, None),
                        Op::Atop => (CompositeOperator::Atop, None),
                        Op::Xor => (CompositeOperator::Xor, None),
                        Op::Arithmetic { k1, k2, k3, k4 } => (
                            CompositeOperator::Arithmetic,
                            Some([k1 as f64, k2 as f64, k3 as f64, k4 as f64]),
                        ),
                    };
                    (
                        input(co.input1(), &names),
                        FilterKind::Composite {
                            in2: input(co.input2(), &names),
                            operator,
                            k,
                        },
                    )
                }
                Kind::Merge(m) => (
                    String::new(),
                    FilterKind::Merge {
                        inputs: m
                            .inputs()
                            .iter()
                            .take(16)
                            .map(|i| input(i, &names))
                            .collect(),
                    },
                ),
                other => {
                    let name = match other {
                        Kind::ComponentTransfer(_) => "feComponentTransfer",
                        Kind::ConvolveMatrix(_) => "feConvolveMatrix",
                        Kind::DiffuseLighting(_) => "feDiffuseLighting",
                        Kind::DisplacementMap(_) => "feDisplacementMap",
                        Kind::Image(_) => "feImage",
                        Kind::Morphology(_) => "feMorphology",
                        Kind::SpecularLighting(_) => "feSpecularLighting",
                        Kind::Tile(_) => "feTile",
                        _ => "feTurbulence",
                    };
                    self.ctx.report.push(ImportStatus::Dropped, "filter-unsupported", "filter", fid, Some(name), format!("{name} is not supported; the filter was left out and the content is drawn unfiltered"));
                    return Ok(None);
                }
            };
            let result = format!("r{i}");
            names.insert(p.result().to_owned(), result.clone());
            out.push(FilterPrimitive {
                input: inp,
                result,
                srgb: p.color_interpolation() == usvg::filter::ColorInterpolation::SRGB,
                kind,
            });
        }
        if out.is_empty() || out.len() > crate::effect_limits::FILTER_PRIMITIVES {
            self.ctx.report.push(
                ImportStatus::Dropped,
                "filter-unsupported",
                "filter",
                fid,
                None,
                "empty filter or more than 16 primitives; left out",
            );
            return Ok(None);
        }
        // Blur radii beyond the format limit are clamped.
        for p in &mut out {
            if let FilterKind::GaussianBlur {
                std_dev_x,
                std_dev_y,
            }
            | FilterKind::DropShadow {
                std_dev_x,
                std_dev_y,
                ..
            } = &mut p.kind
            {
                *std_dev_x = std_dev_x.min(crate::effect_limits::STD_DEVIATION);
                *std_dev_y = std_dev_y.min(crate::effect_limits::STD_DEVIATION);
            }
        }
        if subregion {
            self.ctx.report.push(
                ImportStatus::Approximated,
                "filter-subregion",
                "filter",
                fid,
                None,
                "filter primitive subregions are replaced by the filter region",
            );
        }
        let r = f.rect();
        let region = transformed_rect(to_scene, r.x(), r.y(), r.width(), r.height());
        self.ctx.report.push(
            ImportStatus::Imported,
            "filter",
            "filter",
            fid,
            None,
            format!("{} filter primitives kept", out.len()),
        );
        Ok(Some((out, region)))
    }

    fn push_node(&mut self, node: Node, element: &str, message: &str) -> Result<(), DocumentError> {
        if self.ctx.nodes.len() >= limits::NODES {
            return Err(self.ctx.reject(
                "limit-nodes",
                element,
                Some(&node.id),
                None,
                format!("imported node limit is {}", limits::NODES),
            ));
        }
        self.ctx.report.push(
            ImportStatus::Imported,
            "node",
            element,
            Some(&node.id),
            None,
            message,
        );
        self.ctx.nodes.push(node);
        Ok(())
    }

    /// Fill, stroke and opacity of a node from the usvg path. `to_space`: geometry
    /// transform for gradient mapping; `part` selects which paints are used.
    #[allow(clippy::too_many_arguments)]
    fn style(
        &mut self,
        node: &mut Node,
        path: &usvg::Path,
        opacity: f32,
        to_space: Ts,
        bbox: [f64; 4],
        element: &str,
        stroke_scale: Option<f64>,
        part: Part,
    ) -> Result<(), DocumentError> {
        node.style.opacity = opacity as f64;
        if self.mode == Mode::Clip {
            node.style.fill = Color::rgb(0, 0, 0);
            node.style.stroke = None;
            return Ok(());
        }
        let mut notes: Notes = vec![];
        let transparent = Color {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 0.,
        };
        let solid = |p: &usvg::Paint, o: f32| match p {
            usvg::Paint::Color(c) => {
                let mut c = Color::rgb(c.red, c.green, c.blue);
                c.a = o as f64;
                c
            }
            _ => transparent,
        };
        let fill_paint: Option<(&usvg::Paint, f32)> = match part {
            Part::Both | Part::FillOnly => path.fill().map(|f| (f.paint(), f.opacity().get())),
            Part::Outline => path.stroke().map(|s| (s.paint(), s.opacity().get())),
            Part::StrokeOnly => None,
        };
        node.style.fill = match fill_paint {
            Some((paint, o)) => match map_paint(paint, o, to_space, bbox, &mut notes) {
                Mapped::Gradient(g) => {
                    let first = g.stops[0].color;
                    node.gradient = Some(g);
                    first
                }
                Mapped::Solid(c) => c,
                Mapped::NotGradient => solid(paint, o),
            },
            None => transparent,
        };
        if let Some(s) = path
            .stroke()
            .filter(|_| matches!(part, Part::Both | Part::StrokeOnly))
        {
            node.style.stroke = Some(
                match map_paint(s.paint(), s.opacity().get(), to_space, bbox, &mut notes) {
                    Mapped::Gradient(g) => {
                        notes.push((
                            "gradient-stroke",
                            "stroke gradients are not supported; the first stop colour is used"
                                .into(),
                        ));
                        g.stops[0].color
                    }
                    Mapped::Solid(c) => c,
                    Mapped::NotGradient => solid(s.paint(), s.opacity().get()),
                },
            );
            let k = stroke_scale.unwrap_or(1.);
            node.style.stroke_width = s.width().get() as f64 * k;
            let style = StrokeStyle {
                line_cap: match s.linecap() {
                    usvg::LineCap::Butt => LineCap::Butt,
                    usvg::LineCap::Round => LineCap::Round,
                    usvg::LineCap::Square => LineCap::Square,
                },
                line_join: match s.linejoin() {
                    usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => LineJoin::Miter,
                    usvg::LineJoin::Round => LineJoin::Round,
                    usvg::LineJoin::Bevel => LineJoin::Bevel,
                },
                miter_limit: (s.miterlimit().get() != 4.)
                    .then(|| (s.miterlimit().get() as f64).clamp(1., 1e4)),
                dash_array: s
                    .dasharray()
                    .map(|d| {
                        d.iter()
                            .take(crate::effect_limits::DASHES)
                            .map(|v| *v as f64 * k)
                            .collect()
                    })
                    .unwrap_or_default(),
                dash_offset: if s.dasharray().is_some() {
                    s.dashoffset() as f64 * k
                } else {
                    0.
                },
            };
            if s.linejoin() == usvg::LineJoin::MiterClip {
                notes.push((
                    "stroke-miter-clip",
                    "stroke-linejoin miter-clip became miter".into(),
                ));
            }
            if style != StrokeStyle::default() {
                node.stroke_style = Some(style);
            }
        }
        for (code, message) in notes {
            self.ctx.report.push(
                ImportStatus::Approximated,
                code,
                element,
                Some(&node.id),
                None,
                message,
            );
        }
        Ok(())
    }

    fn path(
        &mut self,
        path: &usvg::Path,
        opacity: f32,
        parent_group: &Option<String>,
    ) -> Result<(), DocumentError> {
        if let Some(idx) = self.plan.ph_ids.get(path.id()).copied() {
            return self.placeholder(idx, path, opacity, parent_group);
        }
        self.emitted += 1;
        let src_id = (!path.id().is_empty()).then(|| path.id());
        if !path.is_visible() {
            self.ctx.report.push(
                ImportStatus::Dropped,
                "element-hidden",
                "path",
                src_id,
                Some("visibility"),
                "invisible element (visibility:hidden or no paint) was dropped",
            );
            return Ok(());
        }
        let abs = path.abs_transform().post_concat(self.base);
        let patterned = |p: &usvg::Paint| matches!(p, usvg::Paint::Pattern(_));
        if self.mode != Mode::Clip
            && (path.fill().is_some_and(|f| patterned(f.paint()))
                || path.stroke().is_some_and(|s| patterned(s.paint())))
        {
            return self.rasterize(path, abs, opacity, parent_group);
        }
        let stroke = path.stroke().filter(|_| self.mode != Mode::Clip);
        let fill = path.fill().is_some() || self.mode == Mode::Clip;
        let uniform = stroke.is_none() || is_similarity(abs);
        let stroke_first = path.paint_order() == usvg::PaintOrder::StrokeAndFill;
        let parts: Vec<Part> = match (stroke.is_some(), fill, uniform, stroke_first) {
            (false, _, _, _) => vec![Part::FillOnly],
            (true, false, true, _) => vec![Part::StrokeOnly],
            (true, true, true, false) => vec![Part::Both],
            (true, true, true, true) => vec![Part::StrokeOnly, Part::FillOnly],
            (true, false, false, _) => vec![Part::Outline],
            (true, true, false, false) => vec![Part::FillOnly, Part::Outline],
            (true, true, false, true) => vec![Part::Outline, Part::FillOnly],
        };
        if !uniform {
            self.ctx.report.push(ImportStatus::Approximated, "stroke-outlined", "path", src_id, Some("stroke"), "stroke under a nonuniform transform became a filled outline (exact look, no longer a stroke)");
        }
        let wanted = if path.id().is_empty()
            || path.id() == "splinely-project"
            || !valid_import_id(path.id())
        {
            format!("svg-path-{}", self.ctx.nodes.len() + 1)
        } else {
            path.id().to_owned()
        };
        for (i, part) in parts.iter().enumerate() {
            let data = if *part == Part::Outline {
                let s = stroke.unwrap();
                match path.data().stroke(&s.to_tiny_skia(), 1.) {
                    Some(outline) => outline,
                    None => continue,
                }
            } else {
                path.data().clone()
            };
            let transformed = data.transform(abs).ok_or_else(|| {
                self.ctx.reject(
                    "transform-invalid",
                    "path",
                    src_id,
                    None,
                    "Invalid SVG transform",
                )
            })?;
            let bounds = transformed.compute_tight_bounds().ok_or_else(|| {
                self.ctx.reject(
                    "bounds-overflow",
                    "path",
                    src_id,
                    None,
                    "SVG path bounds overflow",
                )
            })?;
            let d = path_data(&transformed);
            if d.is_empty() {
                continue;
            }
            let evenodd = *part != Part::Outline
                && path
                    .fill()
                    .is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
            let _ = i;
            let suffix = if parts.len() > 1 && matches!(part, Part::StrokeOnly | Part::Outline) {
                "-stroke"
            } else {
                ""
            };
            let id = self
                .ctx
                .unique(format!("{}{}{}", self.prefix, wanted, suffix));
            let bbox = [
                bounds.x() as f64,
                bounds.y() as f64,
                bounds.width() as f64,
                bounds.height() as f64,
            ];
            let mut node = Node::new(
                id,
                NodeKind::Path {
                    d,
                    bounds: bbox,
                    evenodd,
                },
            );
            node.group = parent_group.clone();
            let scale = (abs.sx as f64).hypot(abs.ky as f64);
            self.style(
                &mut node,
                path,
                opacity,
                abs,
                bbox,
                "path",
                Some(scale),
                *part,
            )?;
            if parts.len() > 1 && *part == Part::StrokeOnly {
                self.ctx.report.push(
                    ImportStatus::Approximated,
                    "paint-order",
                    "path",
                    src_id,
                    Some("paint-order"),
                    "stroke-first paint order became a stroke shape under the fill shape",
                );
            }
            self.push_node(
                node,
                "path",
                "became an editable path with baked transforms",
            )?;
        }
        Ok(())
    }

    /// Image asset for encoded bytes (deduplicated within the import).
    fn asset(&mut self, mime: &str, bytes: &[u8], width: u32, height: u32, name: &str) -> String {
        let key = crate::binary::base64_encode(bytes);
        if let Some(a) = self.ctx.assets.iter().find(|a| a.data_base64 == key) {
            return a.id.clone();
        }
        let id = self.ctx.unique(format!(
            "{}image-{}",
            self.prefix,
            self.ctx.assets.len() + 1
        ));
        self.ctx.assets.push(ImageAsset {
            id: id.clone(),
            name: name.chars().take(200).collect(),
            mime_type: mime.to_owned(),
            width,
            height,
            data_base64: key,
        });
        id
    }

    /// Pattern paint: the shape is rendered (resvg) into an embedded PNG image node.
    fn rasterize(
        &mut self,
        path: &usvg::Path,
        abs: Ts,
        opacity: f32,
        parent: &Option<String>,
    ) -> Result<(), DocumentError> {
        let src_id = (!path.id().is_empty()).then(|| path.id());
        let sb = path.stroke_bounding_box();
        let b = transformed_rect(abs, sb.x(), sb.y(), sb.width(), sb.height());
        let node = usvg::Node::Path(Box::new(path.clone()));
        let layer = node.abs_layer_bounding_box();
        if !(b[2] > 1e-6 && b[3] > 1e-6) || layer.is_none() || b.iter().any(|v| !v.is_finite()) {
            self.ctx.report.push(
                ImportStatus::Dropped,
                "pattern-empty",
                "path",
                src_id,
                Some("fill"),
                "pattern-filled shape without area was dropped",
            );
            return Ok(());
        }
        let layer = layer.unwrap();
        let k = (limits::PATTERN_PIXELS as f64 / b[2].max(b[3])).min(4.);
        let (pw, ph) = (
            (b[2] * k).ceil().max(1.) as u32,
            (b[3] * k).ceil().max(1.) as u32,
        );
        let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(pw, ph) else {
            self.ctx.report.push(
                ImportStatus::Dropped,
                "pattern-empty",
                "path",
                src_id,
                Some("fill"),
                "pattern raster could not be allocated; dropped",
            );
            return Ok(());
        };
        let m = abs
            .post_concat(Ts::from_scale(k as f32, k as f32))
            .post_concat(Ts::from_translate(-(b[0] * k) as f32, -(b[1] * k) as f32));
        let t = Ts::from_translate(layer.x(), layer.y()).post_concat(m);
        resvg::render_node(&node, t, &mut pixmap.as_mut());
        let png = pixmap.encode_png().map_err(|e| {
            self.ctx.reject(
                "pattern-raster",
                "path",
                src_id,
                None,
                format!("pattern raster: {e}"),
            )
        })?;
        let asset = self.asset("image/png", &png, pw, ph, "pattern");
        let wanted = match src_id {
            Some(i) if valid_import_id(i) && i != "splinely-project" => i.to_owned(),
            _ => format!("svg-pattern-{}", self.ctx.nodes.len() + 1),
        };
        let id = self.ctx.unique(format!("{}{}", self.prefix, wanted));
        let mut node = Node::new(
            id,
            NodeKind::Image {
                x: b[0],
                y: b[1],
                width: b[2],
                height: b[3],
                asset_id: asset,
            },
        );
        node.group = parent.clone();
        node.style.opacity = opacity as f64;
        self.ctx.report.push(ImportStatus::Approximated, "pattern-rasterized", "path", Some(&node.id), Some("fill"), format!("pattern paint was rendered into a {pw}x{ph} image (no longer vector or editable as a pattern)"));
        self.push_node(node, "path", "became an image node (rasterized pattern)")
    }

    fn placeholder(
        &mut self,
        idx: usize,
        path: &usvg::Path,
        opacity: f32,
        parent_group: &Option<String>,
    ) -> Result<(), DocumentError> {
        self.plan.phs[idx].seen = true;
        let ph = self.plan.phs[idx].clone();
        let src_id = ph.src_id.as_deref();
        let abs = path.abs_transform().post_concat(self.base);
        match ph.kind {
            PhKind::Text(runs) => {
                if !path.is_visible() {
                    self.ctx.report.push(
                        ImportStatus::Dropped,
                        "element-hidden",
                        "text",
                        src_id,
                        Some("visibility"),
                        "invisible text was dropped",
                    );
                    return Ok(());
                }
                let (transform, skewed, degenerate) = decompose(abs);
                if degenerate {
                    self.ctx.report.push(
                        ImportStatus::Dropped,
                        "text-degenerate-transform",
                        "text",
                        src_id,
                        Some("transform"),
                        "transform collapses the text to nothing; dropped",
                    );
                    return Ok(());
                }
                let first = match src_id {
                    Some(i) if valid_import_id(i) && i != "splinely-project" => i.to_owned(),
                    _ => format!("svg-text-{}", self.ctx.nodes.len() + 1),
                };
                for (i, run) in runs.iter().enumerate() {
                    let wanted = if i == 0 {
                        first.clone()
                    } else {
                        format!("{first}-{}", i + 1)
                    };
                    let id = self.ctx.unique(format!("{}{}", self.prefix, wanted));
                    let mut node = Node::new(
                        id,
                        NodeKind::Text {
                            x: run.x,
                            y: run.y,
                            text: run.text.clone(),
                            font_size: run.font_size,
                        },
                    );
                    node.transform = transform;
                    node.group = parent_group.clone();
                    self.style(
                        &mut node,
                        path,
                        opacity,
                        Ts::identity(),
                        run.bbox(),
                        "text",
                        None,
                        Part::Both,
                    )?;
                    if skewed {
                        self.ctx.report.push(
                            ImportStatus::Approximated,
                            "text-skew",
                            "text",
                            Some(&node.id),
                            Some("transform"),
                            "skew in the text transform is not representable; rotation and scale are kept",
                        );
                    }
                    self.push_node(node, "text", "became an editable text node")?;
                }
            }
            PhKind::Image {
                image,
                x,
                y,
                w,
                h,
                par,
            } => {
                if !path.is_visible() {
                    self.ctx.report.push(
                        ImportStatus::Dropped,
                        "element-hidden",
                        "image",
                        src_id,
                        Some("visibility"),
                        "invisible image was dropped",
                    );
                    return Ok(());
                }
                if self.mode == Mode::Clip {
                    self.ctx.report.push(
                        ImportStatus::Dropped,
                        "image-in-clip",
                        "image",
                        src_id,
                        None,
                        "images inside a clip path have no outline and were dropped",
                    );
                    return Ok(());
                }
                if image.format != ImageFormat::Svg {
                    return self.raster_image(
                        image,
                        x,
                        y,
                        w,
                        h,
                        par,
                        abs,
                        opacity,
                        parent_group,
                        src_id,
                    );
                }
                if self.depth > 0 {
                    return Ok(());
                }
                self.ctx.nested += 1;
                if self.ctx.nested > limits::NESTED_SVGS {
                    return Err(self.ctx.reject(
                        "limit-nested-svgs",
                        "image",
                        src_id,
                        Some("href"),
                        format!("nested SVG image limit is {}", limits::NESTED_SVGS),
                    ));
                }
                let source = String::from_utf8(image.bytes).map_err(|_| {
                    self.ctx.reject(
                        "image-malformed",
                        "image",
                        src_id,
                        Some("href"),
                        "SVG image is not UTF-8",
                    )
                })?;
                let wanted = match src_id {
                    Some(i) if valid_import_id(i) => i.to_owned(),
                    _ => format!("svg-image-{}", self.ctx.nested),
                };
                let gid = self.ctx.unique(format!("{}{}", self.prefix, wanted));
                self.ctx.groups.push(Group {
                    id: gid.clone(),
                    name: wanted,
                    parent_id: parent_group.clone(),
                    rig: None,
                    effects: None,
                });
                let place = move |nw: f64, nh: f64| -> Ts {
                    let (iw, ih) = (w.unwrap_or(nw), h.unwrap_or(nh));
                    let (sx, sy) = if par.none {
                        (iw / nw, ih / nh)
                    } else {
                        let s = if par.slice {
                            (iw / nw).max(ih / nh)
                        } else {
                            (iw / nw).min(ih / nh)
                        };
                        (s, s)
                    };
                    let (tx, ty) = (x + (iw - nw * sx) * par.ax, y + (ih - nh * sy) * par.ay);
                    Ts::from_row(sx as f32, 0., 0., sy as f32, tx as f32, ty as f32)
                        .post_concat(abs)
                };
                let info = convert_document(
                    &source,
                    self.ctx,
                    self.depth + 1,
                    &place,
                    &format!("{gid}-"),
                    Some(gid.clone()),
                    opacity,
                )?;
                // The image box clips the nested drawing.
                let (iw, ih) = (w.unwrap_or(info.width), h.unwrap_or(info.height));
                let clip = self.box_clip(abs, x, y, iw, ih, &gid)?;
                if let Some(g) = self.ctx.groups.iter_mut().find(|g| g.id == gid) {
                    g.effects = Some(Effects {
                        clip: Some(clip),
                        ..Effects::default()
                    });
                }
                self.ctx.report.push(
                    ImportStatus::Imported,
                    "image-svg",
                    "image",
                    Some(&gid),
                    Some("href"),
                    "nested SVG image imported as a group of vector nodes, clipped to its box",
                );
            }
        }
        Ok(())
    }

    /// Clip matte of the local box `x, y, w, h` under `abs`.
    fn box_clip(
        &mut self,
        abs: Ts,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        owner: &str,
    ) -> Result<String, DocumentError> {
        let mut pts = [
            usvg::tiny_skia_path::Point::from_xy(x as f32, y as f32),
            usvg::tiny_skia_path::Point::from_xy((x + w) as f32, y as f32),
            usvg::tiny_skia_path::Point::from_xy((x + w) as f32, (y + h) as f32),
            usvg::tiny_skia_path::Point::from_xy(x as f32, (y + h) as f32),
        ];
        abs.map_points(&mut pts);
        let d = format!(
            "M{} {} L{} {} L{} {} L{} {} Z",
            pts[0].x, pts[0].y, pts[1].x, pts[1].y, pts[2].x, pts[2].y, pts[3].x, pts[3].y
        );
        let bounds = crate::path_bounds(&d).map_err(|e| {
            self.ctx
                .reject("image-clip", "image", Some(owner), None, e.0)
        })?;
        let member = self.ctx.unique(format!("{owner}-box"));
        let mut node = Node::new(
            member.clone(),
            NodeKind::Path {
                d,
                bounds,
                evenodd: false,
            },
        );
        node.style.fill = Color::rgb(0, 0, 0);
        self.ctx.member_ids.insert(member.clone());
        self.push_node(node, "image", "clip outline of an image box")?;
        let id = self.ctx.unique(format!("{owner}-clip"));
        self.ctx.mattes.push(Matte {
            id: id.clone(),
            kind: MatteKind::Clip,
            nodes: vec![member],
            region: None,
            clip: None,
        });
        Ok(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn raster_image(
        &mut self,
        image: DataImage,
        x: f64,
        y: f64,
        w: Option<f64>,
        h: Option<f64>,
        par: Par,
        abs: Ts,
        opacity: f32,
        parent: &Option<String>,
        src_id: Option<&str>,
    ) -> Result<(), DocumentError> {
        let mime = image.format.mime();
        let (nw, nh) = (f64::from(image.width), f64::from(image.height));
        let (iw, ih) = (w.unwrap_or(nw), h.unwrap_or(nh));
        let (rw, rh) = if par.none {
            (iw, ih)
        } else {
            let s = if par.slice {
                (iw / nw).max(ih / nh)
            } else {
                (iw / nw).min(ih / nh)
            };
            (nw * s, nh * s)
        };
        let (rx, ry) = (x + (iw - rw) * par.ax, y + (ih - rh) * par.ay);
        let (transform, skewed, degenerate) = decompose(abs);
        if degenerate {
            self.ctx.report.push(
                ImportStatus::Dropped,
                "image-degenerate-transform",
                "image",
                src_id,
                Some("transform"),
                "transform collapses the image to nothing; dropped",
            );
            return Ok(());
        }
        let name = src_id.unwrap_or("image").to_owned();
        let asset = self.asset(mime, &image.bytes, image.width, image.height, &name);
        let wanted = match src_id {
            Some(i) if valid_import_id(i) && i != "splinely-project" => i.to_owned(),
            _ => format!("svg-image-{}", self.ctx.nodes.len() + 1),
        };
        let id = self.ctx.unique(format!("{}{}", self.prefix, wanted));
        let mut node = Node::new(
            id.clone(),
            NodeKind::Image {
                x: rx,
                y: ry,
                width: rw,
                height: rh,
                asset_id: asset,
            },
        );
        node.transform = transform;
        node.group = parent.clone();
        node.style.opacity = opacity as f64;
        if skewed {
            self.ctx.report.push(
                ImportStatus::Approximated,
                "image-skew",
                "image",
                Some(&id),
                Some("transform"),
                "skew in the image transform is not representable; rotation and scale are kept",
            );
        }
        if par.slice && !par.none && (rw > iw + 1e-9 || rh > ih + 1e-9) {
            let clip = self.box_clip(abs, x, y, iw, ih, &id)?;
            node.effects = Some(Effects {
                clip: Some(clip),
                ..Effects::default()
            });
        }
        self.ctx.report.push(
            ImportStatus::Imported,
            "image-raster",
            "image",
            Some(&id),
            Some("href"),
            format!(
                "{mime} {}x{} ({} bytes) became an embedded image node",
                image.width,
                image.height,
                image.bytes.len()
            ),
        );
        self.push_node(node, "image", "became an image node")
    }
}

/// Convert one SVG document (top level or nested image) into `ctx`.
/// `place(w, h)` gives the matrix from the document's own size to the scene.
pub(crate) fn convert_document(
    source: &str,
    ctx: &mut Ctx,
    depth: usize,
    place: &dyn Fn(f64, f64) -> Ts,
    prefix: &str,
    parent_group: Option<String>,
    parent_opacity: f32,
) -> Result<DocInfo, DocumentError> {
    let (limit, label) = if depth == 0 {
        (limits::SOURCE_BYTES, "4 MiB".to_owned())
    } else {
        (
            limits::NESTED_SVG_BYTES,
            format!("{} bytes", limits::NESTED_SVG_BYTES),
        )
    };
    if source.len() > limit {
        return Err(ctx.reject(
            "limit-source",
            "svg",
            None,
            None,
            format!("SVG import limit is {label}"),
        ));
    }
    let opts = roxmltree::ParsingOptions {
        allow_dtd: crate::svg_import_css::dtd_allowed(source, ctx)?,
        nodes_limit: limits::XML_NODES,
    };
    let xml0 = Document::parse_with_options(source, opts)
        .map_err(|e| ctx.reject("svg-malformed", "svg", None, None, format!("SVG XML: {e}")))?;
    // `<style>` sheets become inline styles first, so every later stage sees them.
    let inlined = crate::svg_import_css::inline_stylesheets(&xml0, source, ctx)?;
    drop(xml0);
    let source: &str = inlined.as_deref().unwrap_or(source);
    let xml = Document::parse_with_options(source, opts)
        .map_err(|e| ctx.reject("svg-malformed", "svg", None, None, format!("SVG XML: {e}")))?;
    let root = xml.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NS) {
        return Err(ctx.reject(
            "svg-root",
            root.tag_name().name(),
            None,
            None,
            "SVG root must be <svg> in the SVG namespace",
        ));
    }
    let mut plan = preflight(&xml, source, ctx, depth)?;
    let title = (depth == 0)
        .then(|| {
            root.children()
                .find(|n| svg_name(n) == "title")
                .and_then(|n| n.text())
                .map(str::to_owned)
        })
        .flatten();
    // Swap text/image elements for placeholders (usvg never sees them).
    let mut edits = std::mem::take(&mut plan.edits);
    edits.sort_by_key(|(r, _)| r.start);
    let mut rewritten = String::with_capacity(source.len());
    let mut at = 0;
    for (range, replacement) in &edits {
        if range.start < at {
            continue;
        }
        rewritten.push_str(&source[at..range.start]);
        rewritten.push_str(replacement);
        at = range.end;
    }
    rewritten.push_str(&source[at..]);
    let xml2 = Document::parse_with_options(&rewritten, opts)
        .map_err(|e| ctx.reject("svg-malformed", "svg", None, None, format!("SVG XML: {e}")))?;
    // No href resolver: nothing is ever read from files or the network; fonts stay empty
    // because text became placeholders.
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&xml2, &options)
        .map_err(|e| ctx.reject("svg-invalid", "svg", None, None, format!("SVG: {e}")))?;
    let (width, height) = (tree.size().width() as f64, tree.size().height() as f64);
    let candidates = plan.candidates;
    let has_use = plan.has_use;
    let mut walk = Walk {
        ctx,
        plan,
        prefix,
        base: place(width, height),
        depth,
        emitted: 0,
        mode: Mode::Scene,
    };
    walk.visit(tree.root(), parent_opacity, parent_group)?;
    let emitted = walk.emitted;
    let unseen: Vec<(bool, Option<String>)> = walk
        .plan
        .phs
        .iter()
        .filter(|p| !p.seen && !p.in_defs)
        .map(|p| (matches!(p.kind, PhKind::Text(_)), p.src_id.clone()))
        .collect();
    for (is_text, id) in unseen {
        walk.ctx.report.push(
            ImportStatus::Dropped,
            if is_text {
                "text-not-rendered"
            } else {
                "image-not-rendered"
            },
            if is_text { "text" } else { "image" },
            id.as_deref(),
            None,
            "element is not rendered (hidden, empty or unreachable) and was dropped",
        );
    }
    if !has_use && candidates > emitted {
        for _ in 0..candidates - emitted {
            walk.ctx.report.push(
                ImportStatus::Dropped,
                "element-not-rendered",
                "shape",
                None,
                None,
                "shape without fill or stroke (or otherwise not rendered by the SVG engine) was dropped",
            );
        }
    }
    Ok(DocInfo {
        width,
        height,
        title,
    })
}
