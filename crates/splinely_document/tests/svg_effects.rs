//! Clip paths, masks, filters, stylesheets, `<use>`, nested viewBoxes, markers, dashes and
//! patterns: imported into the document model and drawn like the source (pixel comparison
//! against resvg rendering the original file), plus validation of the new model parts.
use splinely_document::*;

fn svg(body: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">{body}</svg>"##
    )
}
fn import(source: &str) -> ImportOutcome {
    Project::from_svg_report(source)
        .unwrap_or_else(|e| panic!("{}: {:?}", e.error, e.report.diagnostics))
}
fn has(report: &ImportReport, status: ImportStatus, code: &str) -> bool {
    report
        .diagnostics
        .iter()
        .any(|d| d.status == status && d.code == code)
}

/// Original rendered by resvg vs. the imported project rendered by the document
/// exporter: mean absolute RGBA difference (0..1) at 100x100.
fn difference(source: &str, project: &Project) -> f64 {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(source, &options).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(100, 100).unwrap();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(
            100. / tree.size().width(),
            100. / tree.size().height(),
        ),
        &mut pixmap.as_mut(),
    );
    let (w, h, ours) = project.render_rgba(0., 100).unwrap();
    assert_eq!((w, h), (100, 100));
    let total: f64 = pixmap
        .data()
        .iter()
        .zip(&ours)
        .map(|(a, b)| (*a as f64 - *b as f64).abs())
        .sum();
    total / (pixmap.data().len() as f64 * 255.)
}
fn same_picture(source: &str) -> ImportOutcome {
    let out = import(source);
    // The comparison is meaningful: an empty canvas is far off.
    let blank = Project {
        width: 100.,
        height: 100.,
        ..Project::default()
    };
    assert!(difference(source, &blank) > 0.01, "test picture too faint");
    let d = difference(source, &out.project);
    assert!(d < 0.004, "pixel difference {d} for {source}");
    // Export and re-import keep the picture as well.
    let exported = out.project.to_static_svg(0.).unwrap();
    let again = import(&exported);
    let d2 = difference(&exported, &again.project);
    assert!(d2 < 0.004, "re-import difference {d2}: {exported}");
    out
}

#[test]
fn clip_paths_become_clip_mattes() {
    let out = same_picture(&svg(
        r##"<defs><clipPath id="round"><circle cx="50" cy="50" r="30"/><rect x="0" y="0" width="20" height="20"/></clipPath></defs>
        <rect id="sq" width="100" height="100" fill="#28a" clip-path="url(#round)"/>"##,
    ));
    let p = &out.project;
    let sq = p.nodes.iter().find(|n| n.id == "sq").unwrap();
    let clip = sq.effects.as_ref().unwrap().clip.clone().unwrap();
    let matte = p.mattes.iter().find(|m| m.id == clip).unwrap();
    assert_eq!((matte.kind, matte.nodes.len()), (MatteKind::Clip, 2));
    assert!(has(&out.report, ImportStatus::Imported, "clip"));
    // Members are editable nodes that are not drawn in the scene.
    let exported = p.to_static_svg(0.).unwrap();
    assert_eq!(exported.matches("<clipPath").count(), 1);
    // Group clip (several shapes, objectBoundingBox units) and a clip on a transformed group.
    same_picture(&svg(
        r##"<clipPath id="half" clipPathUnits="objectBoundingBox"><rect width="0.5" height="1"/></clipPath>
        <g clip-path="url(#half)" transform="rotate(10 50 50)"><rect width="60" height="60" fill="red"/><circle cx="60" cy="60" r="30" fill="blue"/></g>"##,
    ));
    // clip-rule evenodd and a clip path that is itself clipped.
    same_picture(&svg(
        r##"<clipPath id="a"><path clip-rule="evenodd" d="M10 10H90V90H10Z M30 30H70V70H30Z"/></clipPath>
        <clipPath id="b" clip-path="url(#a)"><rect width="60" height="100"/></clipPath>
        <rect width="100" height="100" fill="green" clip-path="url(#b)"/>"##,
    ));
}

#[test]
fn masks_become_luminance_or_alpha_mattes() {
    let out = same_picture(&svg(
        r##"<defs><linearGradient id="fade"><stop offset="0" stop-color="#fff"/><stop offset="1" stop-color="#000"/></linearGradient>
        <mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="100" height="100"><rect width="100" height="100" fill="url(#fade)"/></mask>
        <mask id="a" style="mask-type:alpha"><circle cx="50" cy="50" r="25" fill="#000" fill-opacity="0.5"/></mask></defs>
        <rect width="100" height="50" fill="#c33" mask="url(#m)"/>
        <rect y="50" width="100" height="50" fill="#33c" mask="url(#a)"/>"##,
    ));
    let kinds: Vec<MatteKind> = out.project.mattes.iter().map(|m| m.kind).collect();
    assert!(kinds.contains(&MatteKind::Luminance) && kinds.contains(&MatteKind::Alpha));
}

#[test]
fn filters_become_primitive_chains() {
    let out = same_picture(&svg(
        r##"<filter id="soft" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="3"/></filter>
        <filter id="shadow" x="-50%" y="-50%" width="200%" height="200%">
          <feOffset in="SourceAlpha" dx="4" dy="4" result="o"/><feGaussianBlur in="o" stdDeviation="2" result="b"/>
          <feFlood flood-color="#000" flood-opacity="0.5"/><feComposite in2="b" operator="in" result="s"/>
          <feMerge><feMergeNode in="s"/><feMergeNode in="SourceGraphic"/></feMerge></filter>
        <filter id="grey"><feColorMatrix type="saturate" values="0.2"/></filter>
        <filter id="drop" x="-50%" y="-50%" width="200%" height="200%"><feDropShadow dx="2" dy="3" stdDeviation="1.5" flood-color="#0a0"/></filter>
        <circle cx="25" cy="25" r="15" fill="#e52" filter="url(#soft)"/>
        <rect x="55" y="10" width="30" height="30" fill="#2ae" filter="url(#shadow)"/>
        <rect x="10" y="55" width="30" height="30" fill="#e2a" filter="url(#grey)"/>
        <rect x="55" y="55" width="30" height="30" fill="#ea2" filter="url(#drop)"/>"##,
    ));
    let filters: Vec<&Vec<FilterPrimitive>> = out
        .project
        .nodes
        .iter()
        .filter_map(|n| n.effects.as_ref().map(|e| &e.filter))
        .collect();
    assert_eq!(filters.len(), 4);
    assert!(
        matches!(filters[0][0].kind, FilterKind::GaussianBlur { std_dev_x, .. } if std_dev_x == 3.)
    );
    assert_eq!(filters[1].len(), 5);
    assert!(
        matches!(filters[2][0].kind, FilterKind::Saturate { value } if (value - 0.2).abs() < 1e-6)
    );
    assert!(matches!(filters[3][0].kind, FilterKind::DropShadow { .. }));
    // Unsupported primitives drop the whole filter with a report (content still drawn).
    let o = import(&svg(
        r##"<filter id="t"><feTurbulence baseFrequency="0.1"/></filter><rect width="50" height="50" filter="url(#t)"/>"##,
    ));
    assert!(has(&o.report, ImportStatus::Dropped, "filter-unsupported"));
    assert!(o.project.nodes[0].effects.is_none());
    // A filtered group keeps the filter on the group, scaled into scene units.
    let o = import(&svg(
        r##"<filter id="b"><feGaussianBlur stdDeviation="1"/></filter><g filter="url(#b)" transform="scale(2)"><rect width="10" height="10"/><rect x="20" width="10" height="10"/></g>"##,
    ));
    let g = &o.project.groups[0];
    let f = &g.effects.as_ref().unwrap().filter;
    assert!(
        matches!(f[0].kind, FilterKind::GaussianBlur { std_dev_x, .. } if (std_dev_x - 2.).abs() < 1e-9)
    );
}

#[test]
fn stylesheets_use_symbols_nested_viewboxes_and_markers() {
    let out = same_picture(&svg(
        r##"<style>.warm { fill: #d40 } #b { fill: #04d } g > .s { stroke: #000; stroke-width: 3 } rect:first-child { opacity: .5 }</style>
        <g><rect class="warm" width="40" height="40"/><rect id="b" class="warm s" x="50" width="40" height="40" style="fill:#0a0"/></g>
        <circle class="warm" cx="20" cy="70" r="10"/>"##,
    ));
    let fills: Vec<Color> = out.project.nodes.iter().map(|n| n.style.fill).collect();
    assert_eq!(fills[0], Color::rgb(0xdd, 0x44, 0x00));
    assert_eq!(
        fills[1],
        Color::rgb(0, 0xaa, 0),
        "inline style wins over the sheet"
    );
    assert_eq!(out.project.nodes[0].style.opacity, 0.5);
    assert!(out.project.nodes[1].style.stroke.is_some());
    assert!(has(&out.report, ImportStatus::Imported, "css-stylesheet"));
    // <symbol>/<use> with viewBox, nested <svg> with viewBox (clipped), markers.
    same_picture(&svg(
        r##"<defs><symbol id="star" viewBox="0 0 10 10"><path d="M5 0L6 4L10 5L6 6L5 10L4 6L0 5L4 4Z" fill="#f80"/></symbol>
        <marker id="arrow" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L10 5L0 10Z" fill="#000"/></marker></defs>
        <use href="#star" x="5" y="5" width="30" height="30"/><use xlink:href="#star" x="40" y="5" width="20" height="20" transform="rotate(20 50 15)"/>
        <svg x="60" y="40" width="40" height="40" viewBox="0 0 10 10"><circle cx="10" cy="10" r="8" fill="#08f"/></svg>
        <path d="M10 80 L50 60 L90 80" fill="none" stroke="#333" stroke-width="2" marker-end="url(#arrow)" marker-start="url(#arrow)"/>"##,
    ));
}

#[test]
fn dashes_caps_joins_and_paint_order_are_kept() {
    let out = same_picture(&svg(
        r##"<path d="M10 20H90" stroke="#000" stroke-width="6" stroke-dasharray="10 5" stroke-dashoffset="3" stroke-linecap="round"/>
        <path d="M10 50L50 80L90 50" fill="none" stroke="#a00" stroke-width="8" stroke-linejoin="bevel"/>
        <rect x="20" y="60" width="20" height="20" fill="#0a0" stroke="#000" stroke-width="6" paint-order="stroke"/>
        <ellipse cx="80" cy="85" rx="10" ry="5" fill="none" stroke="#00f" stroke-width="2" transform="scale(1 1.1)"/>"##,
    ));
    let s = out.project.nodes[0].stroke_style.as_ref().unwrap();
    assert_eq!(
        (s.dash_array.clone(), s.dash_offset, s.line_cap),
        (vec![10., 5.], 3., LineCap::Round)
    );
    assert_eq!(
        out.project.nodes[1]
            .stroke_style
            .as_ref()
            .unwrap()
            .line_join,
        LineJoin::Bevel
    );
    assert!(has(&out.report, ImportStatus::Approximated, "paint-order"));
    assert!(has(
        &out.report,
        ImportStatus::Approximated,
        "stroke-outlined"
    ));
}

#[test]
fn patterns_are_rasterized_into_images() {
    let source = svg(
        r##"<pattern id="checks" width="10" height="10" patternUnits="userSpaceOnUse"><rect width="5" height="5" fill="#000"/><rect x="5" y="5" width="5" height="5" fill="#000"/></pattern>
        <rect x="10" y="10" width="80" height="80" fill="url(#checks)"/>"##,
    );
    let out = import(&source);
    assert!(has(
        &out.report,
        ImportStatus::Approximated,
        "pattern-rasterized"
    ));
    assert!(matches!(out.project.nodes[0].kind, NodeKind::Image { .. }));
    assert_eq!(out.project.image_assets[0].mime_type, "image/png");
    // Rasterized at 4x (capped at 1024 px): close to the vector original.
    assert!(difference(&source, &out.project) < 0.03);
}

#[test]
fn matte_and_effect_validation() {
    let mut p = import(&svg(
        r##"<clipPath id="c"><circle cx="50" cy="50" r="30"/></clipPath><rect id="r" width="100" height="100" clip-path="url(#c)"/>"##,
    ))
    .project;
    p.validate().unwrap();
    let member = p.mattes[0].nodes[0].clone();
    let good = p.clone();
    // missing member, members of two mattes, clip referencing a mask, cycles
    p.mattes[0].nodes.push("nope".into());
    assert!(p.validate().is_err());
    let mut p = good.clone();
    p.mattes.push(Matte {
        id: "again".into(),
        kind: MatteKind::Clip,
        nodes: vec![member.clone()],
        region: None,
        clip: None,
    });
    assert!(p.validate().is_err(), "a node belongs to one matte");
    let mut p = good.clone();
    p.mattes[0].kind = MatteKind::Luminance;
    assert!(p.validate().is_err(), "clip must reference a clip matte");
    let mut p = good.clone();
    let id = p.mattes[0].id.clone();
    p.mattes[0].clip = Some(id);
    assert!(p.validate().is_err(), "self-referencing matte");
    // filters: unknown input, too many primitives, blur limit
    let mut p = good.clone();
    let blur = |input: &str| FilterPrimitive {
        input: input.into(),
        result: String::new(),
        srgb: false,
        kind: FilterKind::GaussianBlur {
            std_dev_x: 1.,
            std_dev_y: 1.,
        },
    };
    p.nodes[1].effects.as_mut().unwrap().filter = vec![blur("later")];
    assert!(p.validate().is_err());
    p.nodes[1].effects.as_mut().unwrap().filter = vec![blur("SourceAlpha"); 17];
    assert!(p.validate().is_err());
    p.nodes[1].effects.as_mut().unwrap().filter = vec![FilterPrimitive {
        kind: FilterKind::GaussianBlur {
            std_dev_x: 1e4,
            std_dev_y: 1.,
        },
        ..blur("")
    }];
    assert!(p.validate().is_err());
    p.nodes[1].effects.as_mut().unwrap().filter = vec![
        blur("SourceGraphic"),
        FilterPrimitive {
            result: "x\"y".into(),
            ..blur("")
        },
    ];
    assert!(p.validate().is_err(), "result names stay XML-safe");
    // stroke styles
    let mut p = good.clone();
    p.nodes[1].stroke_style = Some(StrokeStyle {
        dash_array: vec![0., 0.],
        ..Default::default()
    });
    assert!(p.validate().is_err());
    // effects opacity is for groups only
    let mut p = good;
    p.nodes[1].effects.as_mut().unwrap().opacity = 0.5;
    assert!(p.validate().is_err());
}

#[test]
fn image_asset_validation() {
    let png = Project::default().render_png(0., 8).unwrap();
    let asset = |data: &[u8], w: u32, h: u32, mime: &str| ImageAsset {
        id: "img".into(),
        name: String::new(),
        mime_type: mime.into(),
        width: w,
        height: h,
        data_base64: encode(data),
    };
    let mut p = Project::default();
    p.nodes.push(Node::new(
        "pic",
        NodeKind::Image {
            x: 0.,
            y: 0.,
            width: 10.,
            height: 10.,
            asset_id: "img".into(),
        },
    ));
    assert!(p.validate().is_err(), "missing asset");
    p.image_assets = vec![asset(&png, 8, 6, "image/png")];
    p.validate().unwrap();
    assert!(p.to_static_svg(0.).unwrap().contains("<image "));
    for bad in [
        asset(&png, 9, 6, "image/png"),
        asset(&png, 8, 6, "image/gif"),
        asset(&png[..png.len() - 4], 8, 6, "image/png"),
        asset(b"not an image", 8, 6, "image/png"),
    ] {
        p.image_assets = vec![bad.clone()];
        assert!(
            p.validate().is_err(),
            "{} {}x{}",
            bad.mime_type,
            bad.width,
            bad.height
        );
    }
    let mut p2 = p.clone();
    p2.image_assets = vec![asset(&png, 8, 6, "image/png")];
    p2.image_assets[0].data_base64.push('=');
    assert!(p2.validate().is_err(), "non-canonical base64");
    // Width/height animate on image nodes.
    let mut p = p2;
    p.image_assets = vec![asset(&png, 8, 6, "image/png")];
    p.validate().unwrap();
    p.clips.push(Clip {
        parameter: None,
        audio_cues: vec![],
        id: "grow".into(),
        name: String::new(),
        duration: 1.,
        looping: false,
        autoplay: true,
        blend_mode: BlendMode::Override,
        weight: 1.,
        tracks: vec![Track {
            node_id: "pic".into(),
            property: Property::Width,
            keyframes: vec![
                Keyframe {
                    time: 0.,
                    value: AnimValue::Number(10.),
                    easing: Easing::Linear,
                },
                Keyframe {
                    time: 1.,
                    value: AnimValue::Number(30.),
                    easing: Easing::Linear,
                },
            ],
        }],
    });
    p.validate().unwrap();
    let NodeKind::Image { width, .. } = p.evaluate(0.5).unwrap()[0].kind else {
        panic!()
    };
    assert_eq!(width, 20.);
}

fn encode(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let v = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(v >> 18) as usize & 63] as char);
        s.push(T[(v >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(v >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[v as usize & 63] as char
        } else {
            '='
        });
    }
    s
}
