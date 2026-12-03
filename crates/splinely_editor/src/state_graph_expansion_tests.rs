use super::*;
use eframe::egui::{Pos2, Rect};
use splinely_document::{FollowCondition, FollowMode, Follower};
use splinely_editor::i18n::set_thread_language;

fn machine() -> StateMachine {
    StateMachine {
        id: "machine".into(),
        initial: "idle".into(),
        states: ["idle", "active", "disconnected"]
            .into_iter()
            .map(|id| State {
                id: id.into(),
                on_enter: vec![],
                on_exit: vec![],
                announce: None,
                overrides: vec![],
            })
            .collect(),
        transitions: vec![],
        layout: Default::default(),
    }
}

fn project_with(m: StateMachine) -> Project {
    let mut project = Project::default();
    project.state_machines.push(m);
    project
}

thread_local! {
    static CLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Frames are 0.7 s apart, so clicks in different frames never form double or triple clicks.
fn tick() -> f64 {
    CLOCK.with(|c| {
        c.set(c.get() + 0.7);
        c.get()
    })
}

/// One headless frame of the stand-alone graph; returns what it applied.
fn frame(
    ctx: &egui::Context,
    graph: &mut StateGraph,
    project: &mut Project,
    events: Vec<egui::Event>,
) -> Option<Project> {
    let mut applied = None;
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0))),
            events,
            time: Some(tick()),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                applied = graph.show(ui, project, 0);
            });
        },
    );
    if let Some(next) = applied.clone() {
        *project = next;
    }
    applied
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn click(at: Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        button(at, true),
        button(at, false),
    ]
}

fn rect_of(graph: &StateGraph, id: &str) -> Rect {
    graph
        .boxes
        .iter()
        .find(|(b, _)| b == id)
        .map(|(_, r)| *r)
        .unwrap_or_else(|| panic!("{id} is not drawn"))
}

/// Press at `from`, drag through a few frames and release at `to`.
fn drag(
    ctx: &egui::Context,
    graph: &mut StateGraph,
    project: &mut Project,
    from: Pos2,
    to: Pos2,
) -> Option<Project> {
    frame(
        ctx,
        graph,
        project,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    frame(
        ctx,
        graph,
        project,
        vec![egui::Event::PointerMoved(from + Vec2::new(12.0, 3.0))],
    );
    frame(ctx, graph, project, vec![egui::Event::PointerMoved(to)]);
    let applied = frame(ctx, graph, project, vec![button(to, false)]);
    frame(ctx, graph, project, vec![]).or(applied)
}

#[test]
fn connections_preserve_order_support_loops_and_validate_atomically() {
    let mut m = machine();
    assert_eq!(connect(&mut m, 0, 1), Some(0));
    assert_eq!(connect(&mut m, 0, 1), Some(1));
    assert_eq!(connect(&mut m, 1, 1), Some(2));
    let saved = m.clone();
    assert_eq!(connect(&mut m, 99, 0), None);
    assert_eq!(connect(&mut m, 0, 99), None);
    assert_eq!(connect_ids(&mut m, "missing", "idle"), None);
    assert_eq!(m, saved);
    let project = project_with(m.clone());
    replacement(&project, 0, m, &[]).unwrap();
    assert_eq!(project.state_machines[0].transitions[2].from, "active");
}

#[test]
fn layout_is_deterministic_nonoverlapping_and_cycle_safe() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    connect(&mut m, 1, 0);
    connect(&mut m, 1, 1);
    connect_ids(&mut m, ANY_STATE, "disconnected");
    let before = m.clone();
    let positions = auto_layout(&m);
    assert_eq!(positions, auto_layout(&m));
    assert!(positions[1].x > positions[0].x);
    assert_eq!(positions[2].x, positions[0].x);
    for (i, p) in positions.iter().enumerate() {
        for q in positions.iter().skip(i + 1) {
            assert!(!Rect::from_min_size(p.to_pos2(), Vec2::new(300.0, 54.0))
                .intersects(Rect::from_min_size(q.to_pos2(), Vec2::new(300.0, 54.0))));
        }
    }
    assert_eq!(m, before);
    assert!(auto_layout(&StateMachine {
        states: vec![],
        ..m
    })
    .is_empty());
}

#[test]
fn rename_updates_transitions_start_layout_and_followers() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    connect(&mut m, 1, 0);
    connect_ids(&mut m, ANY_STATE, "idle");
    m.layout.insert("idle".into(), [10.0, 20.0]);
    let mut project = project_with(m);
    project
        .nodes
        .push(splinely_document::Node::circle("eye", 0.0, 0.0, 5.0));
    project.followers.push(Follower {
        id: "look".into(),
        target: "eye".into(),
        mode: FollowMode::Offset,
        strength: 1.0,
        max: 4.0,
        smoothing: 0.0,
        rest_angle: 0.0,
        origin: None,
        when: Some(FollowCondition {
            machine: "machine".into(),
            states: vec!["idle".into()],
        }),
    });
    project.validate().unwrap();
    let mut graph = StateGraph::default();
    assert!(graph.sync(&project, 0));
    graph.select_state("idle");
    // Typed names become ids: umlauts and spaces are converted.
    graph.rename("idle", "Müde Ruhe").unwrap();
    assert_eq!(graph.selection, Selection::State("Muede_Ruhe".into()));
    assert!(graph.rename("Muede_Ruhe", "active").is_err());
    assert!(graph.rename("Muede_Ruhe", "!!!").is_err());
    let next = graph.apply(&project, 0).unwrap();
    let m = &next.state_machines[0];
    assert_eq!(m.initial, "Muede_Ruhe");
    assert_eq!(m.transitions[0].from, "Muede_Ruhe");
    assert_eq!(m.transitions[1].to, "Muede_Ruhe");
    assert_eq!(m.transitions[2].from, ANY_STATE);
    assert_eq!(m.transitions[2].to, "Muede_Ruhe");
    assert_eq!(m.layout.get("Muede_Ruhe"), Some(&[10.0, 20.0]));
    assert!(!m.layout.contains_key("idle"));
    assert_eq!(
        next.followers[0].when.as_ref().unwrap().states,
        vec!["Muede_Ruhe".to_string()]
    );
    assert_eq!(normalize_id("  9 Leben "), "_9_Leben");
    assert_eq!(normalize_id("Größe"), "Groesse");
}

#[test]
fn delete_removes_state_with_its_transitions_and_moves_start() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    connect(&mut m, 1, 2);
    connect(&mut m, 2, 2);
    connect_ids(&mut m, ANY_STATE, "idle");
    m.layout.insert("idle".into(), [0.0, 0.0]);
    let mut lone = m.clone();
    assert_eq!(delete_state(&mut m, "idle").unwrap(), 2);
    assert_eq!(m.initial, "active");
    assert_eq!(m.states.len(), 2);
    assert!(m
        .transitions
        .iter()
        .all(|t| t.from != "idle" && t.to != "idle"));
    assert!(m.layout.is_empty());
    assert!(delete_state(&mut m, "missing").is_err());
    lone.states.truncate(1);
    lone.transitions.clear();
    assert!(delete_state(&mut lone, "idle").is_err());
    // Through the UI: Delete asks first, confirming removes and applies.
    let mut m = machine();
    connect(&mut m, 0, 1);
    let mut project = project_with(m);
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    let active = rect_of(&graph, "active").center();
    frame(&ctx, &mut graph, &mut project, click(active));
    assert_eq!(graph.selection, Selection::State("active".into()));
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Delete, Default::default())],
    );
    assert_eq!(graph.confirm_delete.as_deref(), Some("active"));
    assert_eq!(project.state_machines[0].states.len(), 3);
    graph.delete("active").unwrap();
    graph.confirm_delete = None;
    frame(&ctx, &mut graph, &mut project, vec![]);
    assert_eq!(project.state_machines[0].states.len(), 2);
    assert!(project.state_machines[0].transitions.is_empty());
}

#[test]
fn pointer_drag_from_a_port_connects_and_escape_cancels() {
    let mut project = project_with(machine());
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    let port = rect_of(&graph, "idle").right_center();
    let target = rect_of(&graph, "active").center();
    drag(&ctx, &mut graph, &mut project, port, target);
    let m = &project.state_machines[0];
    assert_eq!(m.transitions.len(), 1);
    assert_eq!(
        (m.transitions[0].from.as_str(), m.transitions[0].to.as_str()),
        ("idle", "active")
    );
    assert_eq!(graph.selection, Selection::Edge(0));
    assert_eq!(graph.connecting, None);
    // Click mode ("Übergang von hier"): the next click on a state connects.
    graph.connecting = Some("active".into());
    let idle = rect_of(&graph, "idle").center();
    frame(&ctx, &mut graph, &mut project, click(idle));
    frame(&ctx, &mut graph, &mut project, vec![]);
    assert_eq!(project.state_machines[0].transitions.len(), 2);
    assert_eq!(project.state_machines[0].transitions[1].from, "active");
    // Escape on the focused graph cancels; releasing outside connects nothing.
    graph.connecting = Some("idle".into());
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Escape, Default::default())],
    );
    assert_eq!(graph.connecting, None);
    let outside = graph.canvas_rect.unwrap().right_bottom() + Vec2::new(50.0, 50.0);
    drag(&ctx, &mut graph, &mut project, port, outside);
    assert_eq!(project.state_machines[0].transitions.len(), 2);
}

#[test]
fn dragging_a_state_moves_it_and_saves_the_layout() {
    let mut project = project_with(machine());
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    let before = graph.positions["idle"];
    let center = rect_of(&graph, "idle").center();
    let applied = drag(
        &ctx,
        &mut graph,
        &mut project,
        center,
        center + Vec2::new(60.0, 30.0),
    );
    assert!(applied.is_some());
    let moved = graph.positions["idle"] - before;
    let expected = Vec2::new(60.0, 30.0) / graph.view.zoom;
    assert!(
        (moved - expected).length() < 0.5,
        "{moved:?} vs {expected:?}"
    );
    let layout = &project.state_machines[0].layout;
    assert_eq!(layout.len(), 3);
    assert!((layout["idle"][0] - graph.positions["idle"].x as f64).abs() < 0.1);
    // Only the layout changed; states and transitions are untouched.
    let mut without = project.state_machines[0].clone();
    without.layout.clear();
    assert_eq!(without, machine());
    // An external refresh (undo, JSON) keeps the stored positions.
    let mut graph = StateGraph::default();
    graph.sync(&project, 0);
    assert!((graph.positions["idle"].x as f64 - layout["idle"][0]).abs() < 0.1);
}

#[test]
fn panning_and_zooming_keep_the_point_under_the_pointer() {
    let mut view = canvas::View::default();
    let origin = Pos2::new(100.0, 50.0);
    let cursor = Pos2::new(400.0, 300.0);
    let world = view.to_world(origin, cursor);
    view.zoom_at(origin, cursor, 1.7);
    assert!((view.to_screen(origin, world) - cursor).length() < 1e-3);
    view.zoom_at(origin, cursor, 1000.0);
    assert_eq!(view.zoom, 3.0);
    view.fit(
        Vec2::new(800.0, 500.0),
        Rect::from_min_size(Pos2::new(-500.0, 0.0), Vec2::new(2000.0, 300.0)),
    );
    let left = view.to_screen(Pos2::ZERO, Vec2::new(-500.0, 0.0));
    let right = view.to_screen(Pos2::ZERO, Vec2::new(1500.0, 300.0));
    assert!(left.x >= 0.0 && right.x <= 800.0 && left.y >= 0.0 && right.y <= 500.0);
    // Dragging empty space pans the view without touching the document.
    let mut project = project_with(machine());
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    let pan = graph.view.pan;
    let empty = graph.canvas_rect.unwrap().left_bottom() + Vec2::new(30.0, -30.0);
    assert!(drag(
        &ctx,
        &mut graph,
        &mut project,
        empty,
        empty + Vec2::new(-80.0, -40.0)
    )
    .is_none());
    assert!((graph.view.pan - pan - Vec2::new(-80.0, -40.0)).length() < 1.0);
    assert_eq!(project.state_machines[0], machine());
}

#[test]
fn any_state_transitions_are_drawn_from_their_own_box_and_can_be_created() {
    let mut m = machine();
    connect_ids(&mut m, ANY_STATE, "disconnected");
    let mut project = project_with(m);
    project.validate().unwrap();
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    let any = rect_of(&graph, ANY_STATE);
    assert!(graph.boxes.iter().filter(|(id, _)| id == ANY_STATE).count() == 1);
    // A second any-state transition by dragging from the box's port.
    let target = rect_of(&graph, "active").center();
    drag(&ctx, &mut graph, &mut project, any.right_center(), target);
    let m = &project.state_machines[0];
    assert_eq!(m.transitions.len(), 2);
    assert_eq!(m.transitions[1].from, ANY_STATE);
    assert_eq!(m.transitions[1].to, "active");
    assert!(m.layout.is_empty() || m.layout.contains_key(ANY_STATE));
    // Without any-state transitions the box is hidden.
    let mut graph = StateGraph::default();
    let mut plain = project_with(machine());
    frame(&ctx, &mut graph, &mut plain, vec![]);
    assert!(!graph.boxes.iter().any(|(id, _)| id == ANY_STATE));
}

#[test]
fn opposite_and_parallel_edges_get_separate_lanes() {
    let lanes = canvas::lanes(&[
        (0, 0, 1),
        (1, 1, 0),
        (2, 0, 1),
        (3, 2, 1),
        (4, 2, 1),
        (5, 2, 1),
    ]);
    assert!(lanes[&0] > 0.0 && lanes[&2] > lanes[&0]);
    assert!(lanes[&1] < 0.0);
    let one_way: Vec<f32> = [3, 4, 5].iter().map(|i| lanes[i]).collect();
    assert_eq!(one_way, vec![0.0, 1.0, -1.0]);
}

#[test]
fn edge_labels_speak_plain_language() {
    set_thread_language(Some(splinely_editor::i18n::Lang::De));
    let mut project = project_with(machine());
    let mut node = splinely_document::Node::circle("knopf-1", 0.0, 0.0, 5.0);
    node.name = "Knopf".into();
    project.nodes.push(node);
    let mut t = new_transition("idle".into(), "active".into());
    assert_eq!(transition_label(&t, &project), "bei Klick");
    t.event.target = Some("knopf-1".into());
    assert_eq!(transition_label(&t, &project), "bei Klick auf „Knopf“");
    t.event.target = None;
    t.guard = Some(Guard {
        variable: "punkte".into(),
        equals: None,
        gt: None,
        gte: Some(3.0),
        lt: None,
        lte: None,
    });
    t.blend = 0.2;
    assert_eq!(
        transition_label(&t, &project),
        "bei Klick, wenn punkte ≥ 3 · 0,2 s Überblendung"
    );
    t.guard = Some(Guard::equals("offen", serde_json::json!(false)));
    t.blend = 0.0;
    t.after = Some(2.0);
    t.event.name = TIMER_EVENT.into();
    assert_eq!(transition_label(&t, &project), "nach 2 s, wenn nicht offen");
    t.after = None;
    t.guard = None;
    t.event.name = "pointerenter".into();
    assert_eq!(transition_label(&t, &project), "wenn die Maus drauf kommt");
    t.event.name = "boom".into();
    assert_eq!(transition_label(&t, &project), "bei „boom“");
    set_thread_language(Some(splinely_editor::i18n::Lang::En));
    t.event.name = TIMER_EVENT.into();
    t.after = Some(0.5);
    assert_eq!(transition_label(&t, &project), "after 0.5 s");
    set_thread_language(None);
}

#[test]
fn keyboard_tab_selects_arrows_move_enter_reveals_delete_removes_edges() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    let mut project = project_with(m);
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    // Focus the graph by clicking empty space.
    let empty = graph.canvas_rect.unwrap().left_bottom() + Vec2::new(30.0, -30.0);
    frame(&ctx, &mut graph, &mut project, click(empty));
    // The focus lock (Tab, arrows) holds from the frame after focusing.
    frame(&ctx, &mut graph, &mut project, vec![]);
    let none = egui::Modifiers::default();
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Tab, none)],
    );
    assert_eq!(graph.selection, Selection::State("idle".into()));
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Tab, none)],
    );
    assert_eq!(graph.selection, Selection::State("active".into()));
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Tab, egui::Modifiers::SHIFT)],
    );
    assert_eq!(graph.selection, Selection::State("idle".into()));
    let before = graph.positions["idle"];
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::ArrowRight, none)],
    );
    frame(&ctx, &mut graph, &mut project, vec![]);
    assert_eq!(graph.positions["idle"], before + Vec2::new(10.0, 0.0));
    assert_eq!(
        project.state_machines[0].layout["idle"][0],
        (before.x + 10.0) as f64
    );
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Enter, none)],
    );
    // Enter opens the card; the details panel consumes the request.
    assert!(!graph.reveal_details);
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::F2, none)],
    );
    assert_eq!(
        graph.renaming.as_ref().map(|r| r.old.as_str()),
        Some("idle")
    );
    graph.renaming = None;
    graph.selection = Selection::Edge(0);
    frame(&ctx, &mut graph, &mut project, click(empty));
    frame(&ctx, &mut graph, &mut project, vec![]);
    graph.selection = Selection::Edge(0);
    frame(
        &ctx,
        &mut graph,
        &mut project,
        vec![key(egui::Key::Delete, none)],
    );
    frame(&ctx, &mut graph, &mut project, vec![]);
    assert!(project.state_machines[0].transitions.is_empty());
}

#[test]
fn double_click_renames_states_and_creates_new_ones() {
    let mut project = project_with(machine());
    let mut graph = StateGraph::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut graph, &mut project, vec![]);
    let idle = rect_of(&graph, "idle").center();
    let mut events = click(idle);
    events.extend([button(idle, true), button(idle, false)]);
    frame(&ctx, &mut graph, &mut project, events);
    assert_eq!(
        graph.renaming.as_ref().map(|r| r.old.as_str()),
        Some("idle")
    );
    graph.renaming = None;
    let empty = graph.canvas_rect.unwrap().left_bottom() + Vec2::new(40.0, -40.0);
    let mut events = click(empty);
    events.extend([button(empty, true), button(empty, false)]);
    frame(&ctx, &mut graph, &mut project, events);
    frame(&ctx, &mut graph, &mut project, vec![]);
    let m = &project.state_machines[0];
    assert_eq!(m.states.len(), 4);
    assert_eq!(m.states[3].id, "zustand-1");
    assert_eq!(
        graph.renaming.as_ref().map(|r| r.old.as_str()),
        Some("zustand-1")
    );
}

#[test]
fn invalid_drafts_wait_with_a_message_and_can_be_discarded() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    let mut project = project_with(m);
    let mut graph = StateGraph::default();
    assert!(graph.sync(&project, 0));
    graph.draft.as_mut().unwrap().transitions[0]
        .event
        .name
        .clear();
    assert!(graph.apply(&project, 0).is_none());
    assert!(!graph.pending_error().is_empty());
    graph.draft.as_mut().unwrap().transitions[0].event.name = "tap".into();
    project = graph.apply(&project, 0).unwrap();
    assert!(graph.pending_error().is_empty());
    assert_eq!(project.state_machines[0].transitions[0].event.name, "tap");
    graph.draft.as_mut().unwrap().states[0].id = "bad id".into();
    assert!(graph.apply(&project, 0).is_none());
    graph.discard();
    assert_eq!(graph.draft.as_ref(), Some(&project.state_machines[0]));
}

#[test]
fn structured_controls_do_not_mutate_untouched_advanced_values() {
    use splinely_document::Action;
    let mut project = Project::default();
    project
        .variables
        .insert("count".into(), serde_json::json!(2));
    let mut guard = Some(Guard::equals("count", serde_json::json!(2)));
    let mut actions = vec![
        Action::SetVariable {
            name: "count".into(),
            value: serde_json::json!(9007199254740993_u64),
        },
        Action::BlendClip {
            clip_id: "unresolved".into(),
            weight: 0.5,
            duration: 7200.0,
        },
        Action::SetProperty {
            node_id: "unresolved".into(),
            property: splinely_document::Property::Gradient,
            value: splinely_document::AnimValue::Gradient(splinely_document::Gradient::linear(
                27.0,
                splinely_document::Color::rgb(10, 20, 30),
                splinely_document::Color::rgb(40, 50, 60),
            )),
        },
    ];
    let mut overrides = vec![splinely_document::PropertyOverride {
        node_id: "unresolved".into(),
        property: splinely_document::Property::Fill,
        value: splinely_document::AnimValue::Color(splinely_document::Color::rgb(1, 2, 3)),
    }];
    let original = actions.clone();
    let original_guard = guard.clone();
    let original_overrides = overrides.clone();
    let context = egui::Context::default();
    for _ in 0..2 {
        let _ = context.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                controls::guard_ui(ui, &mut guard, &project);
                controls::actions_ui(ui, &mut actions, &project);
                controls::overrides_ui(ui, &mut overrides, &project);
            });
        });
    }
    assert_eq!(actions, original);
    assert_eq!(guard, original_guard);
    assert_eq!(overrides, original_overrides);
}

#[test]
fn override_pickers_offer_only_properties_the_form_has() {
    use splinely_document::{AnimValue, Node, Property};
    let mut project = Project::default();
    project.nodes.push(Node::circle("ball", 10.0, 20.0, 7.0));
    let circle = controls::valid_properties(&project, "ball");
    assert!(circle.contains(&Property::Radius));
    assert!(!circle.contains(&Property::Width));
    assert!(!circle.contains(&Property::FontSize));
    assert!(!circle.contains(&Property::D));
    assert_eq!(
        controls::base_value(&project, "ball", Property::Radius),
        AnimValue::Number(7.0)
    );
    project.nodes[0].name = "Ball".into();
    assert_eq!(
        controls::node_choices(&project),
        vec![("ball".to_string(), "Ball".to_string())]
    );
}

#[test]
fn invalid_new_ids_are_rejected_without_losing_staged_edits() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    let before = m.clone();
    for id in ["", "idle", "bad id", "9bad", "ä", "a/b", " a", "a\n"] {
        assert!(insert_state(&mut m, id).is_err(), "{id:?}");
        assert_eq!(m, before);
    }
    for id in ["_ready", "Ready-2.0"] {
        insert_state(&mut m, id).unwrap();
    }
    project_with(m).validate().unwrap();
}

#[test]
fn priority_reorder_keeps_selected_transition_and_changes_first_match() {
    use splinely_document::MachineInstance;
    let mut m = machine();
    connect(&mut m, 0, 0); // Earlier self-loop shadows the new connection.
    connect(&mut m, 0, 1);
    let event = m.transitions[0].event.clone();
    let mut project = project_with(m.clone());
    let mut instance = MachineInstance::new(&project, "machine").unwrap();
    instance.send(&project, &event).unwrap();
    assert_eq!(instance.current_state, "idle");
    let mut selected = Selection::Edge(1);
    let selected_transition = m.transitions[1].clone();
    move_transition(&mut m, &mut selected, 1, 0);
    assert_eq!(selected, Selection::Edge(0));
    assert_eq!(m.transitions[0], selected_transition);
    project.state_machines[0] = m.clone();
    instance.send(&project, &event).unwrap();
    assert_eq!(instance.current_state, "active");
    move_transition(&mut m, &mut selected, 0, 1);
    assert_eq!(selected, Selection::Edge(1));
    assert_eq!(m.transitions[1], selected_transition);
}

#[test]
fn numeric_text_edits_allow_fractions_and_preserve_json_representations() {
    let context = egui::Context::default();
    let mut number = serde_json::Number::from(1);
    let frame = |number: &mut serde_json::Number, text: Option<&str>| {
        let mut events = vec![];
        if let Some(text) = text {
            let modifiers = egui::Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            };
            events.push(key(egui::Key::A, modifiers));
            events.push(egui::Event::Text(text.into()));
            events.push(egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            });
        }
        let _ = context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    controls::number_ui(ui, number).request_focus();
                });
            },
        );
    };
    frame(&mut number, None);
    frame(&mut number, Some("1.5"));
    assert_eq!(number.to_string(), "1.5");
    frame(&mut number, Some("1.0"));
    assert!(number.is_f64());
    frame(&mut number, None);
    assert_eq!(number.to_string(), "1.0");
    frame(&mut number, Some("1"));
    assert!(number.is_i64());
    frame(&mut number, Some("-"));
    assert_eq!(number.to_string(), "1"); // Incomplete edits do not corrupt the draft.
    frame(&mut number, Some("2.5"));
    assert_eq!(number.to_string(), "2.5");
    for text in ["9007199254740993", "18446744073709551615", "1.0", "1"] {
        number = serde_json::from_str(text).unwrap();
        frame(&mut number, None);
        frame(&mut number, None);
        assert_eq!(number.to_string(), text);
    }
}

#[test]
fn numeric_pending_input_does_not_leak_between_equal_valued_variables() {
    let context = egui::Context::default();
    let mut project = Project::default();
    project.variables.insert("a".into(), serde_json::json!(1));
    project.variables.insert("b".into(), serde_json::json!(1));
    let mut guard = Some(Guard::equals("a", serde_json::json!(1)));
    let frame = |guard: &mut Option<Guard>, events| {
        context.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    controls::guard_ui(ui, guard, &project);
                });
            },
        )
    };
    let number_rect = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "1" => {
                    Some(Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .expect("numeric field must show the selected variable's value")
    };
    let output = frame(&mut guard, vec![]);
    let pos = number_rect(&output).center();
    frame(
        &mut guard,
        vec![
            egui::Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ],
    );
    frame(
        &mut guard,
        vec![
            key(
                egui::Key::A,
                egui::Modifiers {
                    ctrl: true,
                    command: true,
                    ..Default::default()
                },
            ),
            egui::Event::Text("-".into()),
        ],
    );
    assert_eq!(guard.as_ref().unwrap().equals, Some(serde_json::json!(1)));
    guard.as_mut().unwrap().variable = "b".into();
    let output = frame(&mut guard, vec![]);
    number_rect(&output);
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text() == "-")));
}

#[test]
fn timing_widget_limits_match_canonical_validation() {
    let mut m = machine();
    connect(&mut m, 0, 1);
    let t = &mut m.transitions[0];
    t.after = Some(MAX_TIMER_SECONDS);
    t.blend = MAX_TRANSITION_BLEND_SECONDS;
    t.event.name = TIMER_EVENT.into();
    let project = project_with(m.clone());
    replacement(&project, 0, m.clone(), &[]).unwrap();
    m.transitions[0].after = Some(MAX_TIMER_SECONDS + 0.01);
    assert!(replacement(&project, 0, m.clone(), &[]).is_err());
    m.transitions[0].after = Some(MAX_TIMER_SECONDS);
    m.transitions[0].blend = MAX_TRANSITION_BLEND_SECONDS + 0.01;
    assert!(replacement(&project, 0, m, &[]).is_err());
}

#[test]
fn variables_table_renames_and_retypes_with_references() {
    use project_tools::*;
    use splinely_document::Action;
    let mut m = machine();
    connect(&mut m, 0, 1);
    m.transitions[0].guard = Some(Guard {
        variable: "punkte".into(),
        equals: None,
        gt: None,
        gte: Some(3.0),
        lt: None,
        lte: None,
    });
    m.states[1].on_enter.push(Action::SetVariable {
        name: "punkte".into(),
        value: serde_json::json!(0),
    });
    let mut project = project_with(m);
    project
        .variables
        .insert("punkte".into(), serde_json::json!(0));
    project
        .variables
        .insert("offen".into(), serde_json::json!(true));
    project.validate().unwrap();
    assert_eq!(variable_uses(&project, "punkte"), 2);
    assert!(rename_variable(&mut project, "punkte", "offen").is_err());
    assert!(rename_variable(&mut project, "punkte", " ").is_err());
    rename_variable(&mut project, "punkte", "score").unwrap();
    assert!(!project.variables.contains_key("punkte"));
    let m = &project.state_machines[0];
    assert_eq!(m.transitions[0].guard.as_ref().unwrap().variable, "score");
    assert!(
        matches!(&m.states[1].on_enter[0], Action::SetVariable { name, .. } if name == "score")
    );
    assert!(remove_variable(&mut project, "score").is_err());
    remove_variable(&mut project, "offen").unwrap();
    set_variable_kind(&mut project, "score", VarKind::Text).unwrap();
    assert_eq!(project.variables["score"], serde_json::json!(""));
    let m = &project.state_machines[0];
    assert_eq!(
        m.transitions[0].guard,
        Some(Guard::equals("score", serde_json::json!("")))
    );
    assert!(
        matches!(&m.states[1].on_enter[0], Action::SetVariable { value, .. } if *value == serde_json::json!(""))
    );
    project.validate().unwrap();
    let name = add_variable(&mut project);
    assert_eq!(name, "wert");
    assert_eq!(add_variable(&mut project), "wert2");
    // The table itself: renaming in a name field and leaving it applies.
    let ctx = egui::Context::default();
    let mut table = VariablesTable::default();
    let mut next = None;
    let mut run = |events: Vec<egui::Event>, next: &mut Option<Project>| {
        ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if let Some(p) = variables_ui(ui, &project, &mut table) {
                        *next = Some(p);
                    }
                });
            },
        )
    };
    let output = run(vec![], &mut next);
    let field = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "score" => {
                Some(Rect::from_min_size(text.pos, text.galley.size()).center())
            }
            _ => None,
        })
        .unwrap();
    run(click(field), &mut next);
    let all = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    run(
        vec![key(egui::Key::A, all), egui::Event::Text("tore".into())],
        &mut next,
    );
    run(vec![key(egui::Key::Enter, Default::default())], &mut next);
    let next = next.expect("rename applied");
    assert!(next.variables.contains_key("tore"));
    assert_eq!(
        next.state_machines[0].transitions[0]
            .guard
            .as_ref()
            .unwrap()
            .variable,
        "tore"
    );
}

#[test]
fn machines_are_created_renamed_and_deleted_with_followers() {
    use project_tools::*;
    let mut project = project_with(machine());
    project
        .nodes
        .push(splinely_document::Node::circle("eye", 0.0, 0.0, 5.0));
    project.followers.push(Follower {
        id: "look".into(),
        target: "eye".into(),
        mode: FollowMode::Offset,
        strength: 1.0,
        max: 4.0,
        smoothing: 0.0,
        rest_angle: 0.0,
        origin: None,
        when: Some(FollowCondition {
            machine: "machine".into(),
            states: vec!["idle".into()],
        }),
    });
    let index = new_machine(&mut project);
    assert_eq!(index, 1);
    assert_eq!(project.state_machines[1].id, "maschine-1");
    assert_eq!(new_machine(&mut project), 2);
    assert_eq!(project.state_machines[2].id, "maschine-2");
    assert!(rename_machine(&mut project, 0, "maschine-1").is_err());
    assert!(rename_machine(&mut project, 0, "eye").is_err());
    rename_machine(&mut project, 0, "Augen Bewegung").unwrap();
    assert_eq!(project.state_machines[0].id, "Augen_Bewegung");
    assert_eq!(
        project.followers[0].when.as_ref().unwrap().machine,
        "Augen_Bewegung"
    );
    delete_machine(&mut project, 0);
    assert_eq!(project.state_machines.len(), 2);
    assert!(project.followers[0].when.is_none());
    project.validate().unwrap();
}

#[test]
fn every_state_editor_string_is_translated() {
    use splinely_editor::i18n::{translation, Lang};
    let sources = [
        include_str!("state_graph.rs"),
        include_str!("state_graph_canvas.rs"),
        include_str!("state_graph_controls.rs"),
        include_str!("state_graph_project.rs"),
    ];
    let mut keys = vec![];
    for source in sources {
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        for marker in ["tr(\"", "trf(\""] {
            let mut rest = production;
            while let Some(i) = rest.find(marker) {
                // `push_str("…")` also ends in `tr("`: require a word start.
                let call = !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                rest = &rest[i + marker.len()..];
                let end = rest.find('"').unwrap();
                if call {
                    keys.push(rest[..end].to_string());
                }
            }
        }
    }
    keys.extend(
        [
            "Klick",
            "Doppelklick",
            "Maus kommt drauf",
            "Clip ist zu Ende",
        ]
        .map(String::from),
    );
    assert!(keys.len() > 120, "found {} keys", keys.len());
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::De) {
        for key in &keys {
            assert!(
                translation(lang, key).is_some(),
                "{lang:?} lacks a translation for {key:?}"
            );
        }
    }
}
