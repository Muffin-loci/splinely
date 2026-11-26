//! Clip paths, masks, filters and images in the native runtime: evaluated nodes keep
//! their effects, and `RenderSvg` hands hosts the frame as drawable SVG.
use splinely_document::*;
use splinely_runtime::*;

fn project() -> Project {
    let source = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
      <defs>
        <clipPath id="c"><circle cx="50" cy="50" r="30"/></clipPath>
        <filter id="f"><feGaussianBlur stdDeviation="2"/></filter>
      </defs>
      <rect id="box" width="100" height="100" fill="#3a7" clip-path="url(#c)" filter="url(#f)"/>
    </svg>"##;
    let mut p = Project::from_svg(source).unwrap();
    let member = p.mattes[0].nodes[0].clone();
    p.clips.push(Clip {
        parameter: None,
        audio_cues: vec![],
        id: "move".into(),
        name: String::new(),
        duration: 1.,
        looping: false,
        autoplay: true,
        blend_mode: BlendMode::Override,
        weight: 1.,
        tracks: vec![Track {
            node_id: member,
            property: Property::X,
            keyframes: vec![
                Keyframe {
                    time: 0.,
                    value: AnimValue::Number(0.),
                    easing: Easing::Linear,
                },
                Keyframe {
                    time: 1.,
                    value: AnimValue::Number(20.),
                    easing: Easing::Linear,
                },
            ],
        }],
    });
    p.validate().unwrap();
    p
}

#[test]
fn frames_keep_effects_and_render_as_svg() {
    let mut rt = Runtime::new(project()).unwrap();
    let response = rt.execute(Request::Tick { delta: 0.5 }).unwrap();
    assert!(response.svg.is_none());
    let boxed = response.frame.nodes.iter().find(|n| n.id == "box").unwrap();
    let effects = boxed.effects.as_ref().unwrap();
    assert!(effects.clip.is_some() && !effects.filter.is_empty());
    let svg = rt.execute(Request::RenderSvg).unwrap().svg.unwrap();
    assert!(
        svg.contains("<clipPath")
            && svg.contains("<feGaussianBlur")
            && svg.contains("clip-path=\"url(#")
    );
    // The animated clip member is drawn at its frame position (x = 10 at 0.5 s).
    assert!(svg.contains("translate(10 0)"), "{svg}");
    assert_eq!(svg, rt.frame_svg().unwrap());
    let json = rt.request_json(r#"{"type":"renderSvg"}"#).unwrap();
    assert!(json.contains("\"svg\":\"<svg"));
}
