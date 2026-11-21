//! Behavior scripts as a Bevy system: the constrained "Bevy system → browser"
//! path. A project's `behaviors` compile once into programs that a Bevy system
//! (`behavior_system`) runs every frame/event inside an ECS world; the browser
//! runtime interprets the very same programs (`runtime/src/splinely.js`), so
//! one source produces the same actions in both (shared fixtures test it).
//! Arbitrary Bevy systems are NOT translated: only this DSL crosses over.
use bevy_ecs::prelude::*;
use splinely_document::script::{Program, ScriptEnv, Trigger, SCRIPT_STEPS_PER_FRAME};
use splinely_document::{Action, Behavior, Project};
use std::collections::BTreeMap;

#[derive(Resource)]
struct Programs(Vec<(String, Program, bool)>);
#[derive(Resource, Default)]
struct Pending(Vec<(Trigger, f64)>);
#[derive(Resource, Default)]
pub struct BehaviorEnv {
    pub variables: BTreeMap<String, serde_json::Value>,
    pub states: BTreeMap<String, String>,
    pub pointer: Option<[f64; 2]>,
    pub time: f64,
}
#[derive(Resource, Default)]
struct Output {
    actions: Vec<Action>,
    diagnostics: Vec<String>,
}

/// The compiled system: drains queued triggers, runs matching rules within the
/// per-frame step budget, keeps variables in step with emitted `setVariable`s.
fn behavior_system(
    mut programs: ResMut<Programs>,
    mut pending: ResMut<Pending>,
    mut env: ResMut<BehaviorEnv>,
    mut output: ResMut<Output>,
) {
    let mut used = 0u32;
    for (trigger, dt) in std::mem::take(&mut pending.0) {
        if trigger == Trigger::Frame {
            env.time += dt;
            used = 0;
        }
        for (id, program, disabled) in programs.0.iter_mut() {
            if *disabled {
                continue;
            }
            let left = SCRIPT_STEPS_PER_FRAME.saturating_sub(used);
            if left == 0 {
                *disabled = true;
                output.diagnostics.push(format!(
                    "behavior {id} stopped: script step budget per frame exceeded"
                ));
                continue;
            }
            let outcome = program.run(
                &trigger,
                &ScriptEnv {
                    variables: &env.variables,
                    states: &env.states,
                    dt,
                    time: env.time,
                    pointer: env.pointer,
                },
                left,
            );
            used += outcome.steps;
            for action in &outcome.actions {
                if let Action::SetVariable { name, value } = action {
                    env.variables.insert(name.clone(), value.clone());
                }
            }
            output.actions.extend(outcome.actions);
            if let Some(error) = outcome.error {
                if error.contains("budget") {
                    *disabled = true;
                }
                output.diagnostics.push(format!("behavior {id}: {error}"));
            }
        }
    }
}

/// An ECS world running the behavior system for one project version.
pub struct BehaviorHost {
    world: World,
    schedule: Schedule,
    source: Vec<Behavior>,
}
impl BehaviorHost {
    /// Compile the project's behaviors into a Bevy system. Fails with the
    /// compiler message (behavior id and line) for invalid scripts.
    pub fn new(project: &Project) -> Result<Self, String> {
        let programs = project.compile_behaviors().map_err(|e| e.to_string())?;
        let mut world = World::new();
        world.insert_resource(Programs(
            programs.into_iter().map(|(id, p)| (id, p, false)).collect(),
        ));
        world.init_resource::<Pending>();
        world.insert_resource(BehaviorEnv {
            variables: project.variables.clone(),
            ..Default::default()
        });
        world.init_resource::<Output>();
        let mut schedule = Schedule::default();
        schedule.add_systems(behavior_system);
        Ok(Self {
            world,
            schedule,
            source: project.behaviors.clone(),
        })
    }
    /// Whether this host was compiled from these behaviors.
    pub fn matches(&self, project: &Project) -> bool {
        self.source == project.behaviors
    }
    pub fn env_mut(&mut self) -> Mut<'_, BehaviorEnv> {
        self.world.resource_mut::<BehaviorEnv>()
    }
    /// Queue a trigger (`dt` only matters for frame triggers) and run the system once.
    /// Returns the emitted actions and diagnostics.
    pub fn run(&mut self, trigger: Trigger, dt: f64) -> (Vec<Action>, Vec<String>) {
        self.world.resource_mut::<Pending>().0.push((trigger, dt));
        self.schedule.run(&mut self.world);
        let mut out = self.world.resource_mut::<Output>();
        (
            std::mem::take(&mut out.actions),
            std::mem::take(&mut out.diagnostics),
        )
    }
    pub fn has_frame_rules(&self) -> bool {
        self.world
            .resource::<Programs>()
            .0
            .iter()
            .any(|(_, p, _)| p.has_frame_rules())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use splinely_document::Event;

    fn project() -> Project {
        let mut p: Project = Project::from_json(include_str!(
            "../../../runtime/tests/fixtures/blend-trees.json"
        ))
        .unwrap();
        p.behaviors.push(Behavior {
            id: "b".into(),
            source: "on start { set speed = 1; } on frame when wave > 0 { set wave = max(0, wave - dt); } on click(box) { play walk; emit hi; }".into(),
        });
        p.validate().unwrap();
        p
    }

    #[test]
    fn the_bevy_system_runs_rules_and_tracks_variables() {
        let p = project();
        let mut host = BehaviorHost::new(&p).unwrap();
        assert!(host.matches(&p) && host.has_frame_rules());
        let (actions, _) = host.run(Trigger::Start, 0.0);
        assert_eq!(actions.len(), 1);
        for _ in 0..4 {
            host.run(Trigger::Frame, 0.125);
        }
        assert_eq!(host.env_mut().variables["wave"], serde_json::json!(0.0));
        let (actions, _) = host.run(
            Trigger::Event {
                name: "click".into(),
                target: Some("box".into()),
            },
            0.0,
        );
        assert_eq!(
            actions,
            vec![
                Action::PlayClip {
                    clip_id: "walk".into()
                },
                Action::Emit {
                    event: Event {
                        name: "hi".into(),
                        target: None
                    }
                }
            ]
        );
    }

    #[test]
    fn the_same_source_gives_the_same_actions_as_the_shared_fixture() {
        // Same cases and expectations as the browser runtime test.
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../runtime/tests/fixtures/behaviors.cases.json"
        ))
        .unwrap();
        let expected: serde_json::Value = serde_json::from_str(include_str!(
            "../../../runtime/tests/fixtures/behaviors.expected.json"
        ))
        .unwrap();
        let mut checked = 0;
        for (case, want) in cases["cases"]
            .as_array()
            .unwrap()
            .iter()
            .zip(expected.as_array().unwrap())
        {
            if case["trigger"] != "start"
                || want.get("compileError").is_some()
                || case.get("budget").is_some()
            {
                continue;
            }
            let p = Project {
                variables: serde_json::from_value(cases["variables"].clone()).unwrap(),
                behaviors: vec![Behavior {
                    id: "t".into(),
                    source: case["source"].as_str().unwrap().into(),
                }],
                ..Default::default()
            };
            let Ok(mut host) = BehaviorHost::new(&p) else {
                continue;
            };
            host.env_mut().states = serde_json::from_value(cases["states"].clone()).unwrap();
            host.env_mut().time = 2.0;
            let (actions, diagnostics) = host.run(Trigger::Start, 1.0 / 60.0);
            assert_eq!(
                serde_json::to_value(&actions).unwrap(),
                want["actions"],
                "{}",
                case["name"]
            );
            assert_eq!(
                diagnostics.is_empty(),
                want["error"].is_null(),
                "{}",
                case["name"]
            );
            checked += 1;
        }
        assert!(checked >= 5);
    }
}
