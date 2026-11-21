# Author Splinely with another LLM

Copy [prompts/splinely-author.md](prompts/splinely-author.md) into another LLM and add
your scene requirements. The prompt sends the model to `splinely-cli guide` first:
a short workflow with tested recipes, coordinate rules and the usual mistakes.
Agents then build with commands (not hand-written JSON), run `check` (lint with
runnable fixes), look at `render` previews and export. An LLM without terminal
access can return the commands for you to run; it must not claim it tested them.

Why results stay good:

- **Forgiving input:** `--output` defaults to the input; aliases such as `--cx`,
  `--r`, `--color`, `--node/--nodes`; `node update FILE ID`.
- **Self-correcting errors:** JSON errors carry a `hint` – closest IDs for
  typos, the valid flags for unknown ones, the usage line, the next command.
- **No silent no-ops:** a new keyframe track starts from the current value,
  `keyframe` warns when its clip never plays, `check` finds hidden/off-canvas
  shapes, unreadable text, dead clips and states.
- **Atomic multi-step work:** `batch` applies all steps or none.

## Local setup — no download required

From this installed repository:

```sh
export TMPDIR="$PWD/.work-tmp"
mkdir -p "$TMPDIR"
# Use the existing binary; rebuild locally if absent or stale.
cargo build --offline --locked -p splinely-cli
CLI=target/debug/splinely-cli
"$CLI" guide
"$CLI" --help
"$CLI" schema > "$TMPDIR/splinely-schema.json"
"$CLI" capabilities > "$TMPDIR/splinely-capabilities.json"
"$CLI" new --output "$TMPDIR/project.sply" --width 800 --height 450 --background white
```

Use an already installed `splinely-cli` on trusted PATH instead if appropriate;
check its help/schema because installed versions may differ. Do not invent a
release URL, fetch code or install dependencies as an authoring step. Builds/tests
use `--offline --locked`; if cached dependencies are missing, report the blocker
rather than downloading or changing the lockfile.

## Feature checklist

The returned schema is the authority for field names/defaults/templates; actual
`validate` is the authority for acceptance. It is a format guide, not formal JSON
Schema. All canonical document fields are writable as JSON or with `apply`.

| Feature | Authoring route |
| --- | --- |
| Canvas/name/schema version | `new`, JSON, `apply` |
| Rect/circle/text/path/image and local geometry | `node add/update/delete/duplicate/list`, JSON/`apply`, `import-svg` (arbitrary SVG with a loss report; `--allow-local-images` to embed image files next to the SVG) |
| Clip paths, masks, filters (blur, drop shadow, colour matrix, blend, composite, merge), stroke dashes/caps/joins, embedded PNG/JPEG/WebP images | `import-svg`, JSON/`apply` (`mattes`, `effects`, `strokeStyle`, `imageAssets`; see docs/sply-format.md#effects-and-images); matte members are normal nodes, so clips can animate |
| Transforms, RGBA fill/stroke, opacity/stroke width, linear/radial gradients | `node update` (colours as hex, CSS name or rgb(); `--gradient`), JSON/`apply` |
| Align, distribute, flip, move, scale, rotate, group, stacking order, boolean union/difference/intersection/exclusion | `arrange …` (authored pose, same logic as the editor) |
| Polygon, star, line | `node add --kind polygon\|star\|line` (stored as paths) |
| Gradient and path-data (morph) animation | `keyframe --property gradient --gradient …`, `arrange morph --target b[,c…]` (also between shapes with different holes, e.g. O → B → I), `keyframe --property d --path …` |
| Clips: duration, autoplay, loop, easing | `clip list/add/update/delete`, `keyframe --autoplay --loop --easing` |
| Interactions (click/hover/keys → play, stop, set, switch state) | `on --event … --target … --play/--stop/--set/--to` |
| Lint with fixes; atomic multi-step edits | `check [--strict]`, `batch --steps` |
| Back-to-front order, visible/locked, originalKind | `layer`, conversion, JSON; locking is editor metadata |
| Path point/handle insertion/editing | `path-insert`, `path-handle`; M/L/Q/C/Z only |
| Bone hierarchy/binding/local animation | `bone`, `rig-demo`, JSON/`apply` |
| IK chains (n bones, pole, limits, pin) | `bone ik add/pin/pose/list/remove`; `ikConstraints` via JSON/`apply` |
| Mesh skinning (weighted path points) | `bone skin/weights/weight/paint/unskin`; `node.skin` via JSON/`apply` |
| Move/scale/rotate/flip/align a whole rigged figure | `arrange … --nodes <every shape of the figure>` moves bones and keys with it |
| Numeric and colour tracks; linear/step/ease/cubicBezier | `keyframe --value/--by/--color --easing`, JSON/`apply` |
| Override/weighted clips and blendClip actions | `blend-clip`, JSON/`apply`; independent sampling via context |
| Blend trees (nested 1D/2D, additive, masked layers, sync groups) | `blend-tree blend1d/set/weights/list/remove`; root node JSON per BLENDING_SPEC.md; tree clips must not be autoplay |
| Behavior scripts (portable logic, no JS) | `behavior set/check/run`; prefer them over `customJs`: they run in the browser, natively and in the editor preview |
| Older/foreign files | `migrate FILE` shows what changes; `--keep-unknown` keeps unknown members inert; `limits` shows every quota |
| Compiled native plugins | `native-plugin inspect/trust/run`; only on the user's explicit request, never on your own |
| Parallel state machines, states, guards, overrides, events, every action | `on` for events/actions/states; guards, overrides and other actions via JSON/`apply` |
| Scalar typed variables | JSON/`apply` |
| Embedded audio assets/cues/playAudio | JSON/`apply` |
| customJs/rawSvg | Preserved JSON; rawSvg inert; JS runs only with explicit trusted export |
| Trusted native plugin source | `plugin new`; source-only, editor-only, not a project field |
| Drop-in plugin tools (declarative behaviors) | `plugin validate|apply|list`; project data only, runs on every runtime |
| Plugin runtime hooks (browser) | `export --plugin DIR --trusted-js`; user approval required, not a sandbox (docs/plugins.md) |
| Seeded/deterministic starter scenes | `random-figures`, `water-drop`, `rig-demo`, `new --demo` |
| Validation, inspection, independent clocks/weights, SVG | `validate`, `inspect`, `evaluate --context`, `export` |
| Visual self-check | `render --time S --output shot.png` (static PNG), `render --output anim.gif` (animated GIF); no scripts |
| Look without seeing images | `inspect F --ascii [--crop]` (shapes back to front with colour words, world bounds, layout sentences, ASCII picture, animation summary), `inspect F --node ID`, `--detail full` |

## Review and verify

1. Give the LLM the prompt, requested features and local discovery outputs.
2. Prefer commands (or `batch`); write JSON only for features without commands,
   to a new file, then `validate`. Do not overwrite a good
   project with an unvalidated draft. `apply` validates before atomic replacement;
   arrays replace entirely, so retain all unrelated array entries/references.
3. `check` and fix all warnings; `render` previews and inspect them (if you cannot
   view images, use `inspect --ascii`: read `scene.summary`, `layout` and `ascii`); `inspect`,
   then `evaluate` representative times and contexts. Explicit context
   states/clip times/weights are snapshots; transitions/actions/fades are not run.
4. Export without trust flags first. Review authored JavaScript before explicitly
   choosing `--trusted-js`.
5. Browser-test interactive SVG directly or via `<object>`, not `<img>`. Audio
   requires a user gesture.
   Core evaluation cannot establish browser playback, audible output or trust.

```sh
"$CLI" apply "$TMPDIR/project.json" --patch authored.patch.json --output "$TMPDIR/project.json"
"$CLI" validate "$TMPDIR/project.json"
"$CLI" inspect "$TMPDIR/project.json"
"$CLI" evaluate "$TMPDIR/project.json" --time 0.5
# Optional context JSON uses states, clips:[{clipId,time}], clipWeights, overrides.
"$CLI" export "$TMPDIR/project.json" --output "$TMPDIR/project.svg"
TMPDIR="$PWD/.work-tmp" cargo test --offline --locked -p splinely-cli
```

Outputs are JSON (help/version excepted); errors are JSON stderr with nonzero
exit. `--output -` emits project JSON, but SVG export wraps its string in JSON.
See [CLI.md](CLI.md) for commands/protocol and [BLENDING_SPEC.md](BLENDING_SPEC.md)
for weighted ordering and runtime fade semantics.

## Looking at a file without seeing images

`splinely-cli inspect F --ascii` describes the picture as text: `scene.nodes`
(back to front, `looksLike` e.g. "white ellipse", world `bounds` [x,y,w,h],
`center`, `inside`, `visiblePercent`), `layout` sentences (inside / overlaps /
hidden behind / left of / mirrored pairs), an `ascii` grid with a letter per
shape and `legend`, and `animation` (clips, keyframes, interactions, followers,
bones). `--crop` zooms the grid to the drawn shapes, `--cols N` sets its width,
`--node ID` focuses one shape, `--detail full` lists everything.
