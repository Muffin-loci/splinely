//! `render --input/--then/--sequence`: play the project in the native runtime
//! (state machines, crossfades, parameter clips) and render frames across a
//! change of variables, so a reviewer can check for jumps.
use crate::{failure, load, Failure, Result};
use serde_json::{json, Value};
use splinely_document::{encode_png, rasterize_svg, Action};
use splinely_runtime::{Request, Runtime};

const STEP: f64 = 1.0 / 60.0;
const MAX_SETTLE: f64 = 10.0;
const MAX_FRAMES: usize = 240;

fn sim_error(e: impl ToString) -> Failure {
    failure("simulation_error", e)
}

/// `NAME=VALUE`; VALUE is JSON (number, true/false, "text") or else plain text.
fn assignment(text: &str) -> Result<(String, Value)> {
    let (name, value) = text.split_once('=').ok_or_else(|| {
        failure(
            "invalid_argument",
            format!("expected NAME=VALUE, got {text:?}"),
        )
        .hint("Example: --input wert=37 --then wert=82")
    })?;
    let value = serde_json::from_str(value.trim()).unwrap_or_else(|_| Value::String(value.into()));
    Ok((name.trim().to_owned(), value))
}

fn set_all(runtime: &mut Runtime, values: &[(String, Value)]) -> Result<()> {
    for (name, value) in values {
        if !runtime.project().variables.contains_key(name) {
            return Err(
                failure("not_found", format!("unknown variable {name}")).hint(format!(
                    "Declared variables: {}",
                    runtime
                        .project()
                        .variables
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            );
        }
        runtime
            .execute(Request::Action {
                action: Action::SetVariable {
                    name: name.clone(),
                    value: value.clone(),
                },
            })
            .map_err(sim_error)?;
    }
    Ok(())
}

fn settle(runtime: &mut Runtime) -> Result<()> {
    let mut t = 0.0;
    while runtime.settling() && t < MAX_SETTLE {
        runtime.tick(STEP).map_err(sim_error)?;
        t += STEP;
    }
    Ok(())
}

/// Longest crossfade or parameter smoothing in the project, plus a margin.
fn default_duration(runtime: &Runtime) -> f64 {
    let p = runtime.project();
    let blend = p
        .state_machines
        .iter()
        .flat_map(|m| &m.transitions)
        .map(|t| t.blend)
        .fold(0.0, f64::max);
    let smooth = p
        .clips
        .iter()
        .filter_map(|c| c.parameter.as_ref())
        .map(|c| c.smooth)
        .fold(0.0, f64::max);
    (blend.max(smooth) + 0.25).max(0.5)
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    input: &str,
    output: &str,
    width: Option<u32>,
    inputs: &[String],
    then: &[String],
    sequence: Option<&str>,
    frames: usize,
    duration: Option<f64>,
) -> Result<Value> {
    if frames == 0 || frames > MAX_FRAMES {
        return Err(failure(
            "invalid_argument",
            format!("--frames must be 1..{MAX_FRAMES}"),
        ));
    }
    let project = load(input)?;
    let width = width.unwrap_or(project.width.ceil() as u32);
    let mut runtime = Runtime::new(project).map_err(sim_error)?;
    let start = inputs
        .iter()
        .map(|a| assignment(a))
        .collect::<Result<Vec<_>>>()?;
    set_all(&mut runtime, &start)?;
    settle(&mut runtime)?;
    let mut steps: Vec<Vec<(String, Value)>> = vec![];
    if let Some(seq) = sequence {
        for step in seq.split(';').filter(|s| !s.trim().is_empty()) {
            steps.push(
                step.split(',')
                    .map(assignment)
                    .collect::<Result<Vec<_>>>()?,
            );
        }
    }
    if !then.is_empty() {
        steps.insert(
            0,
            then.iter()
                .map(|a| assignment(a))
                .collect::<Result<Vec<_>>>()?,
        );
    }
    if steps.is_empty() {
        steps.push(vec![]);
    }
    let duration = duration.unwrap_or_else(|| default_duration(&runtime));
    if !(duration.is_finite() && duration > 0.0 && duration <= 60.0) {
        return Err(failure(
            "invalid_argument",
            "--duration must be within (0, 60] seconds",
        ));
    }
    let mut images: Vec<Vec<(u32, u32, Vec<u8>)>> = vec![];
    for step in &steps {
        set_all(&mut runtime, step)?;
        let mut row = vec![];
        for i in 0..frames {
            if frames == 1 {
                settle(&mut runtime)?;
            } else if i > 0 {
                let dt = duration / (frames - 1) as f64;
                // Small ticks keep timers and springs as exact as the browser's frames.
                let n = (dt / STEP).ceil().max(1.0) as usize;
                for _ in 0..n {
                    runtime.tick(dt / n as f64).map_err(sim_error)?;
                }
            }
            let svg = runtime.frame_svg().map_err(sim_error)?;
            row.push(rasterize_svg(&svg, width).map_err(|e| failure("export_error", e))?);
        }
        images.push(row);
    }
    let pattern = output.contains("%d") || output.contains("{}");
    let mut written = vec![];
    let (fw, fh) = (images[0][0].0, images[0][0].1);
    if pattern {
        let mut n = 0;
        for row in images {
            for (w, h, data) in row {
                let path = output
                    .replace("%d", &format!("{n:03}"))
                    .replace("{}", &format!("{n:03}"));
                let png = encode_png(w, h, data).map_err(|e| failure("export_error", e))?;
                crate::atomic_write(&path, &png)?;
                written.push(path);
                n += 1;
            }
        }
    } else {
        let gap = 4u32;
        let cols = frames as u32;
        let rows = images.len() as u32;
        let (w, h) = (cols * fw + (cols - 1) * gap, rows * fh + (rows - 1) * gap);
        let mut canvas = vec![0u8; (w * h * 4) as usize];
        for (r, row) in images.iter().enumerate() {
            for (c, (iw, ih, data)) in row.iter().enumerate() {
                let (ox, oy) = (c as u32 * (fw + gap), r as u32 * (fh + gap));
                for y in 0..(*ih).min(fh) {
                    let src = (y * iw * 4) as usize;
                    let dst = (((oy + y) * w + ox) * 4) as usize;
                    let len = ((*iw).min(fw) * 4) as usize;
                    canvas[dst..dst + len].copy_from_slice(&data[src..src + len]);
                }
            }
        }
        let png = encode_png(w, h, canvas).map_err(|e| failure("export_error", e))?;
        crate::atomic_write(output, &png)?;
        written.push(output.to_owned());
    }
    Ok(json!({
        "ok": true,
        "output": written,
        "frames": frames,
        "steps": steps.iter().map(|s| s.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")).collect::<Vec<_>>(),
        "duration": duration,
        "frameWidth": fw,
        "frameHeight": fh,
    }))
}
