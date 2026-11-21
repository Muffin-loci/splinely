//! Cached native SVG raster preview. Only embedded image assets are drawn; no
//! file/network image resolvers are enabled.
use eframe::egui;
use splinely_document::{svg_effects, MatteKind, Node, Project};
use splinely_editor::ecs::{SceneNode, Shape};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
#[derive(Default)]
pub struct Raster {
    key: String,
    font_family: String,
    texture: Option<egui::TextureHandle>,
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}
impl Raster {
    /// Rasterize only the part of `rect` (the whole document on screen) that is
    /// visible inside the painter's clip rect, at native pixel density. This keeps
    /// deep zoom sharp and avoids paying for off-screen pixels.
    pub fn paint(
        &mut self,
        painter: &egui::Painter,
        rect: egui::Rect,
        width: f64,
        height: f64,
        project: &Project,
        nodes: &[SceneNode],
    ) -> Result<(), String> {
        self.paint_tinted(
            painter,
            rect,
            width,
            height,
            project,
            nodes,
            egui::Color32::WHITE,
        )
    }

    /// Like `paint`, multiplying the image by `tint` (onion-skin ghosts).
    #[allow(clippy::too_many_arguments)]
    pub fn paint_tinted(
        &mut self,
        painter: &egui::Painter,
        rect: egui::Rect,
        width: f64,
        height: f64,
        project: &Project,
        nodes: &[SceneNode],
        tint: egui::Color32,
    ) -> Result<(), String> {
        let visible = rect.intersect(painter.clip_rect());
        if !visible.is_positive() || width <= 0. || height <= 0. {
            return Ok(());
        }
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#
        );
        svg.push_str(&scene_markup(project, nodes));
        svg.push_str("</svg>");
        let ppp = painter.ctx().pixels_per_point();
        let max_side = painter.ctx().input(|i| i.max_texture_side).clamp(1, 4096) as f32;
        let w = (visible.width() * ppp).round().clamp(1., max_side) as u32;
        let h = (visible.height() * ppp).round().clamp(1., max_side) as u32;
        // Document units -> pixmap pixels, shifted so the visible corner is (0, 0).
        let sx = w as f32 / visible.width() * rect.width() / width as f32;
        let sy = h as f32 / visible.height() * rect.height() / height as f32;
        let tx = (rect.min.x - visible.min.x) * w as f32 / visible.width();
        let ty = (rect.min.y - visible.min.y) * h as f32 / visible.height();
        let key = format!("{w}:{h}:{sx}:{sy}:{tx}:{ty}:{svg}");
        if key != self.key {
            // Shared, process-wide font database and serif fallback.
            let fonts = splinely_document::system_fonts();
            if self.font_family.is_empty() {
                self.font_family = splinely_document::default_font_family(&fonts);
            }
            let options = resvg::usvg::Options {
                font_family: self.font_family.clone(),
                fontdb: fonts,
                // Only the validated embedded image assets (data URIs) are drawn;
                // nothing is ever read from files or the network.
                image_href_resolver: resvg::usvg::ImageHrefResolver {
                    resolve_data: resvg::usvg::ImageHrefResolver::default_data_resolver(),
                    resolve_string: Box::new(|_, _| None),
                },
                ..Default::default()
            };
            let tree = resvg::usvg::Tree::from_str(&svg, &options).map_err(|e| e.to_string())?;
            let mut pixmap =
                resvg::tiny_skia::Pixmap::new(w, h).ok_or("Preview allocation failed")?;
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_row(sx, 0., 0., sy, tx, ty),
                &mut pixmap.as_mut(),
            );
            self.texture = Some(painter.ctx().load_texture(
                "splinely-preview",
                egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], pixmap.data()),
                egui::TextureOptions::LINEAR,
            ));
            self.key = key;
        }
        if let Some(texture) = &self.texture {
            painter.image(
                texture.id(),
                visible,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                tint,
            );
        }
        Ok(())
    }
}

/// Local bounds of a scene shape (text estimated like the runtime).
fn shape_bounds(n: &SceneNode) -> [f64; 4] {
    let local = match &n.shape {
        Shape::Rect { width, height, .. } | Shape::Image { width, height, .. } => {
            [0., 0., *width as f64, *height as f64]
        }
        Shape::Circle { radius } => {
            let r = *radius as f64;
            [-r, -r, 2. * r, 2. * r]
        }
        Shape::Path { bounds, .. } => bounds.map(|v| v as f64),
        Shape::Text { text, size } => {
            let s = *size as f64;
            [0., -s, text.chars().count() as f64 * s * 0.6, s * 1.2]
        }
    };
    let (sin, cos) = (n.rotation as f64).to_radians().sin_cos();
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (px, py) in [
        (local[0], local[1]),
        (local[0] + local[2], local[1]),
        (local[0], local[1] + local[3]),
        (local[0] + local[2], local[1] + local[3]),
    ] {
        let (sx, sy) = (px * n.scale_x as f64, py * n.scale_y as f64);
        let (x, y) = (
            n.x as f64 + sx * cos - sy * sin,
            n.y as f64 + sx * sin + sy * cos,
        );
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    [b[0], b[1], b[2] - b[0], b[3] - b[1]]
}

/// One scene node as a single SVG element (no wrapper, so it also works inside `<clipPath>`).
fn element(
    project: &Project,
    node: Option<&Node>,
    n: &SceneNode,
    index: usize,
    clip: bool,
    defs: &mut String,
) -> String {
    let fill = match &n.gradient {
        Some(gradient) if !clip => {
            let id = format!("splinely-preview-gradient-{index}");
            defs.push_str(&gradient.svg_element(&id));
            format!("url(#{id})")
        }
        _ => escape(&n.fill),
    };
    let stroke_style = node
        .and_then(|n| n.stroke_style.as_ref())
        .map(svg_effects::stroke_attributes)
        .unwrap_or_default();
    let common = format!(
        r#"transform="translate({} {}) rotate({}) scale({} {})" fill="{}" stroke="{}" stroke-width="{}" opacity="{}"{stroke_style}"#,
        n.x,
        n.y,
        n.rotation,
        n.scale_x,
        n.scale_y,
        fill,
        escape(&n.stroke),
        n.stroke_width,
        n.opacity
    );
    match &n.shape {
        Shape::Rect { width, height, rx } => {
            format!(r#"<rect {common} width="{width}" height="{height}" rx="{rx}"/>"#)
        }
        Shape::Circle { radius } => format!(r#"<circle {common} r="{radius}"/>"#),
        Shape::Path { d, evenodd, .. } => {
            let rule = if *evenodd { "evenodd" } else { "nonzero" };
            format!(
                r#"<path {common} d="{}" fill-rule="{rule}" clip-rule="{rule}"/>"#,
                escape(d)
            )
        }
        Shape::Text { text, size } => {
            format!(
                r#"<text {common} font-size="{size}">{}</text>"#,
                escape(text)
            )
        }
        Shape::Image {
            width,
            height,
            asset_id,
        } => match project.image_assets.iter().find(|a| &a.id == asset_id) {
            Some(a) if !clip => format!(
                r#"<image {common} width="{width}" height="{height}" preserveAspectRatio="none" href="data:{};base64,{}"/>"#,
                a.mime_type, a.data_base64
            ),
            _ => String::new(),
        },
    }
}

/// Scene markup with groups, clip paths, masks, filters and images, mirroring the
/// document export (`Project::to_static_svg`) on the (decorated) scene nodes.
pub fn scene_markup(project: &Project, nodes: &[SceneNode]) -> String {
    let by_id: HashMap<&str, &Node> = project.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let scene: HashMap<&str, (usize, &SceneNode)> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), (i, n)))
        .collect();
    let members: HashSet<&str> = project
        .mattes
        .iter()
        .flat_map(|m| &m.nodes)
        .map(String::as_str)
        .collect();
    let mut defs = String::new();
    let mut body = String::new();
    // Wrapper `<g>` with a node's effects; filter regions follow the scene bounds.
    let wrap = |n: &SceneNode, defs: &mut String, index: usize| -> Option<String> {
        let e = by_id
            .get(n.id.as_str())?
            .effects
            .as_ref()
            .filter(|e| !e.is_empty())?;
        let filter = (!e.filter.is_empty()).then(|| {
            let id = format!("splinely-preview-filter-{index}");
            let region = e
                .filter_region
                .unwrap_or_else(|| svg_effects::filter_region(&e.filter, shape_bounds(n)));
            defs.push_str(&svg_effects::filter_element(&id, &e.filter, region));
            id
        });
        Some(format!(
            "<g{}>",
            svg_effects::effect_attributes(e, filter.as_deref(), false)
        ))
    };
    for m in &project.mattes {
        let clip = m.kind == MatteKind::Clip;
        let clip_attr = m
            .clip
            .as_ref()
            .map(|c| format!(r#" clip-path="url(#{c})""#))
            .unwrap_or_default();
        let mut inner = String::new();
        for id in &m.nodes {
            let Some(&(index, n)) = scene.get(id.as_str()) else {
                continue;
            };
            let open = if clip {
                None
            } else {
                wrap(n, &mut defs, index)
            };
            if let Some(open) = &open {
                inner.push_str(open);
            }
            inner.push_str(&element(
                project,
                by_id.get(id.as_str()).copied(),
                n,
                index,
                clip,
                &mut defs,
            ));
            if open.is_some() {
                inner.push_str("</g>");
            }
        }
        if clip {
            let _ = write!(
                defs,
                r#"<clipPath id="{}" clipPathUnits="userSpaceOnUse"{clip_attr}>{inner}</clipPath>"#,
                m.id
            );
        } else {
            let r = svg_effects::mask_region(project, m);
            let alpha = if m.kind == MatteKind::Alpha {
                r#" mask-type="alpha""#
            } else {
                ""
            };
            let inner = if clip_attr.is_empty() {
                inner
            } else {
                format!("<g{clip_attr}>{inner}</g>")
            };
            let _ = write!(
                defs,
                r#"<mask id="{}" maskUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"{alpha}>{inner}</mask>"#,
                m.id, r[0], r[1], r[2], r[3]
            );
        }
    }
    let groups: HashMap<&str, &splinely_document::Group> =
        project.groups.iter().map(|g| (g.id.as_str(), g)).collect();
    let mut open: Vec<&str> = vec![];
    for (index, n) in nodes.iter().enumerate() {
        if members.contains(n.id.as_str()) {
            continue;
        }
        let mut path: Vec<&str> = vec![];
        let mut current = by_id
            .get(n.id.as_str())
            .and_then(|node| node.group.as_deref())
            .and_then(|g| groups.get_key_value(g));
        while let Some((&id, g)) = current {
            path.push(id);
            if path.len() > 32 {
                break;
            }
            current = g.parent_id.as_deref().and_then(|p| groups.get_key_value(p));
        }
        path.reverse();
        let shared = open.iter().zip(&path).take_while(|(a, b)| a == b).count();
        while open.len() > shared {
            open.pop();
            body.push_str("</g>");
        }
        for &id in &path[shared..] {
            let attrs = groups[id].effects.as_ref().map(|e| {
                let filter = (!e.filter.is_empty()).then(|| {
                    let fid = format!("splinely-preview-group-filter-{}", escape(id));
                    let region = e.filter_region.unwrap_or([
                        -project.width,
                        -project.height,
                        project.width * 3.,
                        project.height * 3.,
                    ]);
                    defs.push_str(&svg_effects::filter_element(&fid, &e.filter, region));
                    fid
                });
                svg_effects::effect_attributes(e, filter.as_deref(), true)
            });
            let _ = write!(body, "<g{}>", attrs.unwrap_or_default());
            open.push(id);
        }
        let wrapper = wrap(n, &mut defs, index);
        if let Some(w) = &wrapper {
            body.push_str(w);
        }
        body.push_str(&element(
            project,
            by_id.get(n.id.as_str()).copied(),
            n,
            index,
            false,
            &mut defs,
        ));
        if wrapper.is_some() {
            body.push_str("</g>");
        }
    }
    for _ in open {
        body.push_str("</g>");
    }
    if defs.is_empty() {
        body
    } else {
        format!("<defs>{defs}</defs>{body}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_markup_draws_clips_masks_filters_and_images() {
        let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">
          <clipPath id="c"><circle cx="25" cy="25" r="20"/></clipPath>
          <filter id="f"><feGaussianBlur stdDeviation="2"/></filter>
          <g clip-path="url(#c)" opacity=".5"><rect width="50" height="50" fill="#f00"/><rect width="20" height="20" fill="#00f" filter="url(#f)"/></g></svg>"##;
        let project = Project::from_svg(source).unwrap();
        let scene: Vec<SceneNode> = project
            .evaluate(0.)
            .unwrap()
            .iter()
            .filter_map(splinely_editor::projection::project_node)
            .collect();
        let markup = scene_markup(&project, &scene);
        assert_eq!(markup.matches("<clipPath").count(), 1);
        assert!(markup.contains("<feGaussianBlur") && markup.contains("opacity=\"0.5\""));
        // The clip member is drawn only inside the clip path.
        assert_eq!(
            markup.matches("<circle").count() + markup.matches("<path").count(),
            3
        );
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="50">{markup}</svg>"#
        );
        resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
    }
}
