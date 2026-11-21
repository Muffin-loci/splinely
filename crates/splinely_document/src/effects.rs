//! Clip paths, masks, filters, stroke details and embedded raster images:
//! validation and SVG markup shared by every export (interactive, static, PNG/GIF,
//! native preview). See `docs/sply-format.md` ("Effects and images").
use crate::*;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::{Mutex, OnceLock};

/// Format limits for effects and images (hostile-file hardening); the numbers
/// live in the central quota table `crate::LIMITS`.
pub mod effect_limits {
    pub const MATTES: usize = crate::LIMITS.mattes;
    pub const MATTE_MEMBERS: usize = crate::LIMITS.matte_members;
    /// Longest chain matte → (matte clip / member effects) → matte.
    pub const MATTE_DEPTH: usize = crate::LIMITS.matte_depth;
    pub const FILTER_PRIMITIVES: usize = crate::LIMITS.filter_primitives;
    pub const MERGE_INPUTS: usize = 16;
    pub const STD_DEVIATION: f64 = 1000.;
    pub const DASHES: usize = crate::LIMITS.dashes;
    pub const IMAGE_ASSETS: usize = crate::LIMITS.image_assets;
    /// Encoded bytes of one image asset and of all image assets.
    pub const IMAGE_BYTES: usize = crate::LIMITS.image_asset_bytes;
    pub const IMAGE_TOTAL_BYTES: usize = crate::LIMITS.image_bytes;
    /// Pixel edge and pixel count (decoded RGBA stays below 64 MiB).
    pub const IMAGE_EDGE: u32 = crate::LIMITS.image_edge as u32;
    pub const IMAGE_PIXELS: u64 = crate::LIMITS.image_pixels as u64;
}
use effect_limits as lim;

fn fail(message: impl Into<String>) -> DocumentError {
    DocumentError(message.into())
}
fn require(ok: bool, message: impl FnOnce() -> String) -> Result<(), DocumentError> {
    if ok {
        Ok(())
    } else {
        Err(fail(message()))
    }
}
fn finite(values: &[f64]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= 1e7)
}

/// `in`/`in2`/`result` names: SVG keywords or short ID-like names (XML-safe).
fn valid_result_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

impl Effects {
    /// True when nothing would change the rendering.
    pub fn is_empty(&self) -> bool {
        self.clip.is_none()
            && self.mask.is_none()
            && self.filter.is_empty()
            && self.opacity == 1.
            && self.blend.is_none_or(|b| b == BlendEffect::Normal)
    }
}

fn validate_filter(effects: &Effects, owner: &str) -> Result<(), DocumentError> {
    let f = &effects.filter;
    require(f.len() <= lim::FILTER_PRIMITIVES, || {
        format!(
            "{owner}: at most {} filter primitives",
            lim::FILTER_PRIMITIVES
        )
    })?;
    if let Some(r) = effects.filter_region {
        require(finite(&r) && r[2] > 0. && r[3] > 0., || {
            format!("{owner}: filter region must be finite with positive size")
        })?;
    }
    let mut results: HashSet<&str> = HashSet::new();
    let known = |name: &str, results: &HashSet<&str>| {
        name.is_empty() || matches!(name, "SourceGraphic" | "SourceAlpha") || results.contains(name)
    };
    for p in f {
        let check_in = |name: &str| {
            require(known(name, &results), || {
                format!("{owner}: filter input {name:?} is not SourceGraphic, SourceAlpha or an earlier result")
            })
        };
        check_in(&p.input)?;
        let color = |c: &Color| {
            require(
                [c.r, c.g, c.b, c.a]
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
                || format!("{owner}: filter colour channels must be within 0..1"),
            )
        };
        let std_dev = |x: f64, y: f64| {
            require(
                [x, y]
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=lim::STD_DEVIATION).contains(v)),
                || {
                    format!(
                        "{owner}: blur standard deviation must be within 0..{}",
                        lim::STD_DEVIATION
                    )
                },
            )
        };
        match &p.kind {
            FilterKind::GaussianBlur {
                std_dev_x,
                std_dev_y,
            } => std_dev(*std_dev_x, *std_dev_y)?,
            FilterKind::Offset { dx, dy } => require(finite(&[*dx, *dy]), || {
                format!("{owner}: offset must be finite")
            })?,
            FilterKind::DropShadow {
                dx,
                dy,
                std_dev_x,
                std_dev_y,
                color: c,
            } => {
                require(finite(&[*dx, *dy]), || {
                    format!("{owner}: offset must be finite")
                })?;
                std_dev(*std_dev_x, *std_dev_y)?;
                color(c)?;
            }
            FilterKind::Flood { color: c } => color(c)?,
            FilterKind::ColorMatrix { values } => require(
                values.len() == 20 && values.iter().all(|v| v.is_finite() && v.abs() <= 1e6),
                || format!("{owner}: colour matrix needs 20 finite values"),
            )?,
            FilterKind::Saturate { value } => {
                require(value.is_finite() && (0. ..=1e3).contains(value), || {
                    format!("{owner}: saturation must be within 0..1000")
                })?
            }
            FilterKind::HueRotate { degrees } => require(finite(&[*degrees]), || {
                format!("{owner}: hue rotation must be finite")
            })?,
            FilterKind::LuminanceToAlpha => {}
            FilterKind::Opacity { value } => {
                require(value.is_finite() && (0. ..=1.).contains(value), || {
                    format!("{owner}: filter opacity must be within 0..1")
                })?
            }
            FilterKind::Blend { in2, .. } => check_in(in2)?,
            FilterKind::Composite { in2, operator, k } => {
                check_in(in2)?;
                require(
                    (*operator == CompositeOperator::Arithmetic)
                        == k.is_some_and(|k| k.iter().all(|v| v.is_finite() && v.abs() <= 1e6)),
                    || {
                        format!("{owner}: arithmetic composite needs four finite k values (and only it)")
                    },
                )?;
            }
            FilterKind::Merge { inputs } => {
                require(
                    !inputs.is_empty() && inputs.len() <= lim::MERGE_INPUTS,
                    || format!("{owner}: merge needs 1..{} inputs", lim::MERGE_INPUTS),
                )?;
                for i in inputs {
                    check_in(i)?;
                }
            }
        }
        if !p.result.is_empty() {
            require(
                valid_result_name(&p.result)
                    && !matches!(p.result.as_str(), "SourceGraphic" | "SourceAlpha"),
                || format!("{owner}: invalid filter result name {:?}", p.result),
            )?;
            results.insert(&p.result);
        }
    }
    Ok(())
}

fn validate_stroke_style(s: &StrokeStyle, owner: &str) -> Result<(), DocumentError> {
    if let Some(m) = s.miter_limit {
        require(m.is_finite() && (1. ..=1e4).contains(&m), || {
            format!("{owner}: miter limit must be within 1..10000")
        })?;
    }
    require(
        s.dash_array.len() <= lim::DASHES
            && s.dash_array
                .iter()
                .all(|v| v.is_finite() && (0. ..=1e7).contains(v))
            && (s.dash_array.is_empty() || s.dash_array.iter().any(|v| *v > 0.)),
        || {
            format!(
                "{owner}: dash array needs at most {} nonnegative values, not all zero",
                lim::DASHES
            )
        },
    )?;
    require(finite(&[s.dash_offset]), || {
        format!("{owner}: dash offset must be finite")
    })
}

impl Project {
    /// Mattes, effects, stroke styles and image assets/nodes.
    pub(crate) fn validate_effects(&self) -> Result<(), DocumentError> {
        require(self.mattes.len() <= lim::MATTES, || {
            format!("at most {} mattes", lim::MATTES)
        })?;
        let mattes: HashMap<&str, &Matte> =
            self.mattes.iter().map(|m| (m.id.as_str(), m)).collect();
        let nodes: HashMap<&str, &Node> = self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let mut owner_of: HashMap<&str, &str> = HashMap::new();
        for m in &self.mattes {
            require(
                !m.nodes.is_empty() && m.nodes.len() <= lim::MATTE_MEMBERS,
                || {
                    format!(
                        "matte {}: needs 1..{} member nodes",
                        m.id,
                        lim::MATTE_MEMBERS
                    )
                },
            )?;
            for id in &m.nodes {
                let node = nodes
                    .get(id.as_str())
                    .ok_or_else(|| fail(format!("matte {}: missing member node {id}", m.id)))?;
                if let Some(other) = owner_of.insert(id, &m.id) {
                    return Err(fail(format!(
                        "node {id} belongs to mattes {other} and {}",
                        m.id
                    )));
                }
                if m.kind == MatteKind::Clip {
                    require(
                        !matches!(node.kind, NodeKind::Image { .. })
                            && node.effects.as_ref().is_none_or(Effects::is_empty),
                        || {
                            format!(
                                "matte {}: clip members must be shapes or text without effects",
                                m.id
                            )
                        },
                    )?;
                }
            }
            if let Some(r) = m.region {
                require(
                    m.kind != MatteKind::Clip && finite(&r) && r[2] > 0. && r[3] > 0.,
                    || {
                        format!(
                            "matte {}: region is for masks and needs a positive finite size",
                            m.id
                        )
                    },
                )?;
            }
            if let Some(c) = &m.clip {
                require(
                    mattes
                        .get(c.as_str())
                        .is_some_and(|c| c.kind == MatteKind::Clip),
                    || format!("matte {}: clip {c} must be a clip matte", m.id),
                )?;
            }
        }
        let check_refs = |e: &Effects, owner: &str| -> Result<(), DocumentError> {
            if let Some(c) = &e.clip {
                require(
                    mattes
                        .get(c.as_str())
                        .is_some_and(|m| m.kind == MatteKind::Clip),
                    || format!("{owner}: clip {c} must be a clip matte"),
                )?;
            }
            if let Some(c) = &e.mask {
                require(
                    mattes
                        .get(c.as_str())
                        .is_some_and(|m| m.kind != MatteKind::Clip),
                    || format!("{owner}: mask {c} must be a luminance or alpha matte"),
                )?;
            }
            require(
                e.opacity.is_finite() && (0. ..=1.).contains(&e.opacity),
                || format!("{owner}: effect opacity must be within 0..1"),
            )?;
            validate_filter(e, owner)
        };
        for n in &self.nodes {
            if let Some(e) = &n.effects {
                check_refs(e, &format!("node {}", n.id))?;
                require(e.opacity == 1., || {
                    format!(
                        "node {}: effects.opacity is for groups (use style.opacity)",
                        n.id
                    )
                })?;
            }
            if let Some(s) = &n.stroke_style {
                validate_stroke_style(s, &format!("node {}", n.id))?;
            }
        }
        for g in &self.groups {
            if let Some(e) = &g.effects {
                check_refs(e, &format!("group {}", g.id))?;
            }
        }
        // Acyclic and shallow: matte → its clip and its members' mattes.
        fn depth<'a>(
            id: &'a str,
            mattes: &HashMap<&'a str, &'a Matte>,
            nodes: &HashMap<&'a str, &'a Node>,
            memo: &mut HashMap<&'a str, usize>,
            stack: &mut Vec<&'a str>,
        ) -> Result<usize, DocumentError> {
            if let Some(d) = memo.get(id) {
                return Ok(*d);
            }
            if stack.contains(&id) {
                return Err(fail(format!("matte {id} references itself")));
            }
            stack.push(id);
            let m = mattes[id];
            let mut next: Vec<&str> = m.clip.as_deref().into_iter().collect();
            for member in &m.nodes {
                if let Some(e) = nodes.get(member.as_str()).and_then(|n| n.effects.as_ref()) {
                    next.extend(e.clip.as_deref());
                    next.extend(e.mask.as_deref());
                }
            }
            let mut d = 1;
            for n in next {
                d = d.max(1 + depth(n, mattes, nodes, memo, stack)?);
            }
            stack.pop();
            if d > lim::MATTE_DEPTH {
                return Err(fail(format!(
                    "matte {id}: nesting deeper than {}",
                    lim::MATTE_DEPTH
                )));
            }
            memo.insert(id, d);
            Ok(d)
        }
        let mut memo = HashMap::new();
        for m in &self.mattes {
            depth(&m.id, &mattes, &nodes, &mut memo, &mut vec![])?;
        }
        self.validate_images()
    }

    fn validate_images(&self) -> Result<(), DocumentError> {
        require(self.image_assets.len() <= lim::IMAGE_ASSETS, || {
            format!("at most {} image assets", lim::IMAGE_ASSETS)
        })?;
        let mut total = 0usize;
        for a in &self.image_assets {
            require(a.name.len() <= 256, || {
                format!("image {}: name too long", a.id)
            })?;
            require(
                matches!(
                    a.mime_type.as_str(),
                    "image/png" | "image/jpeg" | "image/webp"
                ),
                || {
                    format!(
                        "image {}: MIME type must be image/png, image/jpeg or image/webp",
                        a.id
                    )
                },
            )?;
            total += a.data_base64.len() / 4 * 3;
            require(
                a.data_base64.len() / 4 * 3 <= lim::IMAGE_BYTES + 2
                    && total <= lim::IMAGE_TOTAL_BYTES + 2 * self.image_assets.len(),
                || {
                    format!(
                        "image {}: assets are limited to {} bytes each and {} bytes together",
                        a.id,
                        lim::IMAGE_BYTES,
                        lim::IMAGE_TOTAL_BYTES
                    )
                },
            )?;
            check_image_asset(a).map_err(|e| fail(format!("image {}: {e}", a.id)))?;
        }
        let assets: HashSet<&str> = self.image_assets.iter().map(|a| a.id.as_str()).collect();
        for n in &self.nodes {
            if let NodeKind::Image { asset_id, .. } = &n.kind {
                require(assets.contains(asset_id.as_str()), || {
                    format!("node {}: missing image asset {asset_id}", n.id)
                })?;
            }
        }
        Ok(())
    }
}

/// Assets that already passed the full check in this process, keyed by
/// (length, FNV-1a, CRC-32C) of their base64 text, so validation after every edit
/// does not decode the pictures again.
/// (base64 length, FNV-1a, CRC-32C, width, height).
type ImageKey = (usize, u64, u32, u32, u32);

fn checked_images() -> &'static Mutex<HashSet<ImageKey>> {
    static CHECKED: OnceLock<Mutex<HashSet<ImageKey>>> = OnceLock::new();
    CHECKED.get_or_init(Default::default)
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn check_image_asset(a: &ImageAsset) -> Result<(), String> {
    let key = (
        a.data_base64.len(),
        fnv(a.data_base64.as_bytes()),
        crate::crc32c(a.data_base64.as_bytes()),
        a.width,
        a.height,
    );
    if checked_images()
        .lock()
        .map(|s| s.contains(&key))
        .unwrap_or(false)
    {
        return Ok(());
    }
    let bytes = crate::binary::base64_decode_canonical(&a.data_base64)
        .ok_or("data must be canonical base64")?;
    let (w, h) = decode_image(&a.mime_type, &bytes)?;
    if (w, h) != (a.width, a.height) {
        return Err(format!(
            "declared size {}x{} differs from the image ({w}x{h})",
            a.width, a.height
        ));
    }
    if let Ok(mut set) = checked_images().lock() {
        if set.len() > 4096 {
            set.clear();
        }
        set.insert(key);
    }
    Ok(())
}

/// Structural check (signature, chunks, markers, size caps) followed by a full
/// decode. Returns the pixel size.
pub(crate) fn decode_image(mime: &str, bytes: &[u8]) -> Result<(u32, u32), String> {
    use crate::svg_import_image as img;
    if bytes.len() > lim::IMAGE_BYTES {
        return Err(format!("image data exceeds {} bytes", lim::IMAGE_BYTES));
    }
    let dims = match mime {
        "image/png" => img::validate_png(bytes),
        "image/jpeg" => img::validate_jpeg(bytes),
        "image/webp" => img::validate_webp(bytes),
        other => return Err(format!("unsupported image type {other}")),
    }
    .map_err(|e| e.message())?;
    let (w, h) = dims;
    if w > lim::IMAGE_EDGE || h > lim::IMAGE_EDGE || w as u64 * h as u64 > lim::IMAGE_PIXELS {
        return Err(format!(
            "image is {w}x{h}; limits are {} per edge and {} pixels",
            lim::IMAGE_EDGE,
            lim::IMAGE_PIXELS
        ));
    }
    let decoded = match mime {
        "image/png" => resvg::tiny_skia::Pixmap::decode_png(bytes)
            .map(|p| (p.width(), p.height()))
            .map_err(|e| format!("PNG does not decode: {e}")),
        "image/jpeg" => {
            let options = zune_jpeg::zune_core::options::DecoderOptions::default()
                .set_max_width(lim::IMAGE_EDGE as usize)
                .set_max_height(lim::IMAGE_EDGE as usize);
            let mut d = zune_jpeg::JpegDecoder::new_with_options(bytes, options);
            d.decode()
                .map_err(|e| format!("JPEG does not decode: {e:?}"))
                .and_then(|_| {
                    d.info()
                        .map(|i| (i.width as u32, i.height as u32))
                        .ok_or_else(|| "JPEG has no frame".to_owned())
                })
        }
        _ => {
            let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| format!("WebP does not decode: {e}"))?;
            d.set_memory_limit(lim::IMAGE_PIXELS as usize * 4 + 1024 * 1024);
            let size = d
                .output_buffer_size()
                .ok_or_else(|| "WebP is too large".to_owned())?;
            let dims = d.dimensions();
            let mut buf = vec![0u8; size];
            d.read_image(&mut buf)
                .map_err(|e| format!("WebP does not decode: {e}"))?;
            Ok(dims)
        }
    }?;
    if decoded != dims {
        return Err(format!(
            "decoded size {}x{} differs from the header",
            decoded.0, decoded.1
        ));
    }
    Ok(dims)
}

// ---------------------------------------------------------------- SVG markup

pub fn rgb(c: Color) -> String {
    format!("rgb({}% {}% {}%)", c.r * 100.0, c.g * 100.0, c.b * 100.0)
}

/// `<filter>` element. `region` is the scene-space filter region.
pub fn filter_element(id: &str, filter: &[FilterPrimitive], region: [f64; 4]) -> String {
    let mut s = format!(
        "<filter id=\"{id}\" filterUnits=\"userSpaceOnUse\" primitiveUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\">",
        region[0], region[1], region[2], region[3]
    );
    for p in filter {
        let mut a = String::new();
        if !p.input.is_empty() {
            write!(a, " in=\"{}\"", p.input).unwrap();
        }
        if !p.result.is_empty() {
            write!(a, " result=\"{}\"", p.result).unwrap();
        }
        if p.srgb {
            a.push_str(" color-interpolation-filters=\"sRGB\"");
        }
        match &p.kind {
            FilterKind::GaussianBlur {
                std_dev_x,
                std_dev_y,
            } => write!(s, "<feGaussianBlur{a} stdDeviation=\"{std_dev_x} {std_dev_y}\"/>"),
            FilterKind::Offset { dx, dy } => write!(s, "<feOffset{a} dx=\"{dx}\" dy=\"{dy}\"/>"),
            FilterKind::DropShadow {
                dx,
                dy,
                std_dev_x,
                std_dev_y,
                color,
            } => write!(
                s,
                "<feDropShadow{a} dx=\"{dx}\" dy=\"{dy}\" stdDeviation=\"{std_dev_x} {std_dev_y}\" flood-color=\"{}\" flood-opacity=\"{}\"/>",
                rgb(*color),
                color.a
            ),
            FilterKind::Flood { color } => write!(
                s,
                "<feFlood{a} flood-color=\"{}\" flood-opacity=\"{}\"/>",
                rgb(*color),
                color.a
            ),
            FilterKind::ColorMatrix { values } => {
                let v: Vec<String> = values.iter().map(f64::to_string).collect();
                write!(s, "<feColorMatrix{a} type=\"matrix\" values=\"{}\"/>", v.join(" "))
            }
            FilterKind::Saturate { value } => {
                write!(s, "<feColorMatrix{a} type=\"saturate\" values=\"{value}\"/>")
            }
            FilterKind::HueRotate { degrees } => {
                write!(s, "<feColorMatrix{a} type=\"hueRotate\" values=\"{degrees}\"/>")
            }
            FilterKind::LuminanceToAlpha => {
                write!(s, "<feColorMatrix{a} type=\"luminanceToAlpha\"/>")
            }
            FilterKind::Opacity { value } => write!(
                s,
                "<feColorMatrix{a} type=\"matrix\" values=\"1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 {value} 0\"/>"
            ),
            FilterKind::Blend { in2, mode } => {
                write!(s, "<feBlend{a} in2=\"{in2}\" mode=\"{}\"/>", mode.css())
            }
            FilterKind::Composite { in2, operator, k } => {
                let op = match operator {
                    CompositeOperator::Over => "over",
                    CompositeOperator::In => "in",
                    CompositeOperator::Out => "out",
                    CompositeOperator::Atop => "atop",
                    CompositeOperator::Xor => "xor",
                    CompositeOperator::Arithmetic => "arithmetic",
                };
                let k = k.map_or(String::new(), |k| {
                    format!(
                        " k1=\"{}\" k2=\"{}\" k3=\"{}\" k4=\"{}\"",
                        k[0], k[1], k[2], k[3]
                    )
                });
                write!(s, "<feComposite{a} in2=\"{in2}\" operator=\"{op}\"{k}/>")
            }
            FilterKind::Merge { inputs } => {
                write!(s, "<feMerge{a}>").unwrap();
                for i in inputs {
                    write!(s, "<feMergeNode in=\"{i}\"/>").unwrap();
                }
                write!(s, "</feMerge>")
            }
        }
        .unwrap();
    }
    s.push_str("</filter>");
    s
}

/// Default filter region: `bounds` grown by half its size plus what blurs and
/// offsets of the chain can reach.
pub fn filter_region(filter: &[FilterPrimitive], bounds: [f64; 4]) -> [f64; 4] {
    let mut reach = 0f64;
    for p in filter {
        reach += match p.kind {
            FilterKind::GaussianBlur {
                std_dev_x,
                std_dev_y,
            } => 3. * std_dev_x.max(std_dev_y),
            FilterKind::Offset { dx, dy } => dx.abs().max(dy.abs()),
            FilterKind::DropShadow {
                dx,
                dy,
                std_dev_x,
                std_dev_y,
                ..
            } => dx.abs().max(dy.abs()) + 3. * std_dev_x.max(std_dev_y),
            _ => 0.,
        };
    }
    let mx = bounds[2].max(bounds[3]) * 0.5 + reach + 1.;
    [
        bounds[0] - mx,
        bounds[1] - mx,
        bounds[2] + 2. * mx,
        bounds[3] + 2. * mx,
    ]
}

/// Attributes of the wrapper `<g>` for clip, mask, filter (id given) and blend mode.
pub fn effect_attributes(e: &Effects, filter_id: Option<&str>, group: bool) -> String {
    let mut a = String::new();
    if let Some(f) = filter_id {
        write!(a, " filter=\"url(#{f})\"").unwrap();
    }
    if let Some(c) = &e.clip {
        write!(a, " clip-path=\"url(#{c})\"").unwrap();
    }
    if let Some(m) = &e.mask {
        write!(a, " mask=\"url(#{m})\"").unwrap();
    }
    if group && e.opacity != 1. {
        write!(a, " opacity=\"{}\"", e.opacity).unwrap();
    }
    if let Some(b) = e.blend.filter(|b| *b != BlendEffect::Normal) {
        write!(a, " style=\"mix-blend-mode:{}\"", b.css()).unwrap();
    }
    a
}

pub fn stroke_attributes(s: &StrokeStyle) -> String {
    let mut a = String::new();
    match s.line_cap {
        LineCap::Butt => {}
        LineCap::Round => a.push_str(" stroke-linecap=\"round\""),
        LineCap::Square => a.push_str(" stroke-linecap=\"square\""),
    }
    match s.line_join {
        LineJoin::Miter => {}
        LineJoin::Round => a.push_str(" stroke-linejoin=\"round\""),
        LineJoin::Bevel => a.push_str(" stroke-linejoin=\"bevel\""),
    }
    if let Some(m) = s.miter_limit {
        write!(a, " stroke-miterlimit=\"{m}\"").unwrap();
    }
    if !s.dash_array.is_empty() {
        let v: Vec<String> = s.dash_array.iter().map(f64::to_string).collect();
        write!(a, " stroke-dasharray=\"{}\"", v.join(" ")).unwrap();
        if s.dash_offset != 0. {
            write!(a, " stroke-dashoffset=\"{}\"", s.dash_offset).unwrap();
        }
    }
    a
}

/// Default mask region: the canvas with a margin of its own size.
pub fn mask_region(project: &Project, m: &Matte) -> [f64; 4] {
    m.region.unwrap_or([
        -project.width,
        -project.height,
        project.width * 3.,
        project.height * 3.,
    ])
}
