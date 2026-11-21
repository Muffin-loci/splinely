//! Topology-changing morphs: letters with different numbers of holes ("O" → "B" →
//! "I"), exact hole matching, growing/shrinking at the matched place, fill rules,
//! determinism, and the shared fixture the JavaScript runtime replays.
use splinely_document::*;

/// "O": outline with one hole (font style: outline clockwise, hole counter-clockwise).
const O: &str = "M20 10 H80 C95 10 100 25 100 40 V100 C100 115 95 130 80 130 H20 C5 130 0 115 0 100 V40 C0 25 5 10 20 10 Z \
                 M35 35 V105 H65 V35 Z";
/// "B": outline with two holes (top and bottom bowl).
const B: &str = "M0 10 H70 C90 10 95 30 95 45 C95 60 88 68 80 70 C92 74 100 85 100 100 C100 120 90 130 70 130 H0 Z \
                 M25 32 V60 H60 C70 60 72 52 72 46 C72 38 68 32 60 32 Z M25 80 V108 H65 C75 108 78 100 78 94 C78 86 72 80 65 80 Z";
/// "I": a single bar.
const I: &str = "M40 10 H60 V130 H40 Z";

/// Pixels of path data drawn with a fill rule (120 px square, black on transparent).
fn pixels(d: &str, evenodd: bool) -> Vec<u8> {
    let mut p = Project {
        width: 100.,
        height: 140.,
        ..Project::default()
    };
    let mut node = Node::new(
        "shape",
        NodeKind::Path {
            d: d.into(),
            bounds: path_bounds(d).unwrap(),
            evenodd,
        },
    );
    node.style.fill = Color::rgb(0, 0, 0);
    p.nodes.push(node);
    p.render_rgba(0., 100).unwrap().2
}
fn alpha_difference(a: &[u8], b: &[u8]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .skip(3)
        .step_by(4)
        .map(|(x, y)| (*x as f64 - *y as f64).abs())
        .sum();
    sum / (a.len() as f64 / 4. * 255.)
}
fn drawn(pixels: &[u8]) -> f64 {
    pixels
        .iter()
        .skip(3)
        .step_by(4)
        .map(|a| *a as f64 / 255.)
        .sum()
}

/// Subpaths of path data as point lists (start points of the cubic segments).
fn subpaths(d: &str) -> Vec<Vec<(f64, f64)>> {
    let mut out: Vec<Vec<(f64, f64)>> = vec![];
    let mut nums = vec![];
    let mut cmd = ' ';
    let flush = |cmd: char, nums: &mut Vec<f64>, out: &mut Vec<Vec<(f64, f64)>>| {
        match cmd {
            'M' => out.push(vec![(nums[0], nums[1])]),
            'C' => out.last_mut().unwrap().push((nums[4], nums[5])),
            _ => {}
        }
        nums.clear();
    };
    for token in d
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
    {
        let (head, rest) = token.split_at(
            token
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(token.len()),
        );
        if !head.is_empty() {
            flush(cmd, &mut nums, &mut out);
            cmd = head.chars().last().unwrap();
        }
        if !rest.is_empty() {
            nums.push(rest.parse().unwrap());
        }
    }
    flush(cmd, &mut nums, &mut out);
    out
}
fn is_point(sub: &[(f64, f64)]) -> Option<(f64, f64)> {
    sub.iter()
        .all(|p| (p.0 - sub[0].0).abs() < 1e-9 && (p.1 - sub[0].1).abs() < 1e-9)
        .then_some(sub[0])
}
fn inside(d: &str, evenodd: bool, p: (f64, f64)) -> bool {
    let px = pixels(d, evenodd);
    // 100 px wide for 100 units: one pixel per unit.
    let (x, y) = (p.0.round() as usize, p.1.round() as usize);
    px[(y * 100 + x) * 4 + 3] > 128
}

#[test]
fn o_to_b_to_i_keeps_every_letter_exact_and_matches_holes() {
    let m = morph_chain(&[(O, false), (B, false), (I, false)]).unwrap();
    assert!(m.exact && !m.evenodd);
    assert_eq!(m.paths.len(), 3);
    // One structure for all keyframes: pairwise interpolatable.
    let v: Vec<AnimValue> = m.paths.iter().cloned().map(AnimValue::Path).collect();
    assert!(v[0].compatible(&v[1]) && v[1].compatible(&v[2]));
    // Each keyframe draws its letter exactly.
    for (out, src) in m.paths.iter().zip([O, B, I]) {
        let d = alpha_difference(&pixels(out, false), &pixels(src, false));
        assert!(d < 0.002, "keyframe differs by {d}: {out}");
    }
    // Structure: outline + O's hole + one grown hole = 3 subpaths.
    let keys: Vec<Vec<Vec<(f64, f64)>>> = m.paths.iter().map(|d| subpaths(d)).collect();
    assert_eq!(keys[0].len(), 3, "{}", m.paths[0]);
    // In "O" exactly one subpath is a point: B's second hole grows from it, and it
    // lies in drawn material of the O (not in the O's hole), so it opens a new hole.
    let points: Vec<(f64, f64)> = keys[0].iter().filter_map(|s| is_point(s)).collect();
    assert_eq!(points.len(), 1);
    assert!(
        inside(O, false, points[0]),
        "grows from material, {points:?}"
    );
    // O's hole (centred, 30x70) became the bottom or top bowl of the B, the other bowl grew.
    // In "I" both bowls shrank to points inside the bar.
    let points_i: Vec<(f64, f64)> = keys[2].iter().filter_map(|s| is_point(s)).collect();
    assert_eq!(points_i.len(), 2);
    for p in points_i {
        assert!(inside(I, false, p), "holes close inside the bar: {p:?}");
    }
    // In-between frames are valid outlines that cover a sensible area.
    for (a, b) in [(&v[0], &v[1]), (&v[1], &v[2])] {
        for t in [0.25, 0.5, 0.75] {
            let AnimValue::Path(mid) = a.interpolate(b, t) else {
                panic!()
            };
            path_bounds(&mid).unwrap();
            let area = drawn(&pixels(&mid, m.evenodd));
            assert!(area > 1000., "t={t}: {area}");
        }
    }
    // Deterministic.
    assert_eq!(
        morph_chain(&[(O, false), (B, false), (I, false)]).unwrap(),
        m
    );
}

#[test]
fn hole_matching_prefers_position_and_size() {
    // Two holes left/right turn into two holes top/bottom of different sizes:
    // the big left hole becomes the big bottom hole (size), the small right one the top.
    let from = "M0 0 H100 V100 H0 Z M10 30 V90 H45 V30 Z M70 40 V60 H90 V40 Z";
    let to = "M0 0 H100 V100 H0 Z M40 10 V25 H60 V10 Z M15 40 V95 H85 V40 Z";
    let m = morph_chain(&[(from, false), (to, false)]).unwrap();
    let a = subpaths(&m.paths[0]);
    let b = subpaths(&m.paths[1]);
    assert_eq!(a.len(), 3, "no growing or shrinking when counts match");
    let center = |s: &Vec<(f64, f64)>| {
        let n = s.len() as f64;
        (
            s.iter().map(|p| p.0).sum::<f64>() / n,
            s.iter().map(|p| p.1).sum::<f64>() / n,
        )
    };
    for (sa, sb) in a.iter().zip(&b).skip(1) {
        let (ca, cb) = (center(sa), center(sb));
        if ca.0 < 50. {
            assert!(
                cb.1 > 50.,
                "big left hole -> big bottom hole: {ca:?} -> {cb:?}"
            );
        } else {
            assert!(
                cb.1 < 50.,
                "small right hole -> small top hole: {ca:?} -> {cb:?}"
            );
        }
    }
}

#[test]
fn fill_rules_are_respected() {
    // An even-odd "O" whose hole winds like the outline (as many SVG editors write it)
    // and a nonzero "B": the windings are normalised and both draw exactly.
    let o_same_winding = "M0 10 H100 V130 H0 Z M35 35 H65 V105 H35 Z";
    assert!(
        alpha_difference(
            &pixels(o_same_winding, true),
            &pixels(o_same_winding, false)
        ) > 0.05
    );
    let m = morph_chain(&[(o_same_winding, true), (B, false)]).unwrap();
    assert!(m.exact);
    assert!(
        alpha_difference(
            &pixels(&m.paths[0], m.evenodd),
            &pixels(o_same_winding, true)
        ) < 0.002
    );
    assert!(alpha_difference(&pixels(&m.paths[1], m.evenodd), &pixels(B, false)) < 0.002);
    // Nonzero with an inner contour of the same winding is not a hole (it is drawn):
    // it is matched as a filled part, and the result stays exact.
    let filled_inner = "M0 0 H100 V100 H0 Z M30 30 H70 V70 H30 Z";
    let m = morph_chain(&[(filled_inner, false), (O, false)]).unwrap();
    assert!(
        alpha_difference(
            &pixels(&m.paths[0], m.evenodd),
            &pixels(filled_inner, false)
        ) < 0.002
    );
    assert!(alpha_difference(&pixels(&m.paths[1], m.evenodd), &pixels(O, false)) < 0.002);
    // Overlapping siblings under even-odd cannot be drawn by nonzero: even-odd is kept.
    let overlap = "M0 0 H60 V60 H0 Z M30 30 H90 V90 H30 Z";
    let m = morph_chain(&[(overlap, true), (I, false)]).unwrap();
    assert!(m.evenodd);
    assert!(alpha_difference(&pixels(&m.paths[0], true), &pixels(overlap, true)) < 0.002);
}

#[test]
fn project_chain_morph_and_runtime_fixture() {
    let mut p = Project {
        width: 100.,
        height: 140.,
        ..Project::default()
    };
    for (id, d) in [("o", O), ("b", B), ("i", I)] {
        p.nodes.push(Node::new(
            id,
            NodeKind::Path {
                d: d.into(),
                bounds: path_bounds(d).unwrap(),
                evenodd: false,
            },
        ));
    }
    let clip = p.create_morph_chain("o", &["b", "i"], 1.).unwrap();
    let c = p.clips.iter().find(|c| c.id == clip).unwrap();
    assert_eq!((c.duration, c.tracks[0].keyframes.len()), (2., 3));
    assert!(!p.nodes[1].visible && !p.nodes[2].visible);
    // At t = 1 the source is the B.
    let NodeKind::Path { d, evenodd, .. } = &p.evaluate(1.).unwrap()[0].kind else {
        panic!()
    };
    assert!(alpha_difference(&pixels(d, *evenodd), &pixels(B, false)) < 0.002);
    // Fixture for runtime/tests/morph-topology.test.cjs: the JS runtime must produce the
    // same path data as Rust at these times.
    let times = [0., 0.25, 0.5, 1., 1.5, 2.];
    let expected: Vec<serde_json::Value> = times
        .iter()
        .map(|t| {
            let NodeKind::Path { d, .. } = &p.evaluate(*t).unwrap()[0].kind else {
                panic!()
            };
            serde_json::json!({"time": t, "d": d})
        })
        .collect();
    let fixture =
        serde_json::json!({"project": serde_json::to_value(&p).unwrap(), "expected": expected});
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../runtime/tests/fixtures/morph-topology.json"
    );
    let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
    if std::env::var_os("SPLINELY_UPDATE_FIXTURES").is_some() {
        std::fs::write(path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(path).unwrap_or_default(),
        text,
        "runtime fixture is stale: rerun with SPLINELY_UPDATE_FIXTURES=1"
    );
}
