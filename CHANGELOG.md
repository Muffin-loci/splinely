# Changelog

## 0.7.0

Additive schema-1 fields; files without them load, evaluate and save exactly as before. Older players refuse
files that use them (strict loading), so authoring tools keep a fallback (Spry `--ziel alt`).

- **Any-state transitions**: `from: "*"` leaves every state except `to` (events and timers).
- **Comparison guards**: `guard: {variable, equals?, gt?, gte?, lt?, lte?}`; every present condition must
  hold; a present `equals: null` stays a condition.
- **Parameter clips**: `clip.parameter: {variable, min, max, smooth}` - a number variable drives the clip's time;
  `smooth > 0` follows the variable with a critically damped spring (exact steps, identical in Rust and JS), so a
  new value starts from the value on screen. Always active, applied after the ordinary clip stack.
- **Interrupted crossfades** continue from the pose on screen (`StateFade.prior`, chain of at most 4).
- **Native runtime**: `setVariable` emits `variable.change` like the browser runtime; frames list `parameters`.
- **CLI**: `render --input NAME=VALUE --then NAME=VALUE --sequence "a=1;a=2" --frames N [--duration S]` plays the
  file in the native runtime and writes a strip (or one PNG per frame with `%d`).

## 0.6.0

Three feature lines merged into one release. Older files keep loading through
the migration steps (`splinely-cli migrate`).

### Bones and rigs
- Moving, turning or scaling a whole figure moves its skeleton, binds and
  keyframes exactly once (rig-aware arrange; fixes bones staying behind,
  wrong edit pose and grid snapping bending binds).
- n-bone IK chains (`ikConstraints`, up to 32 bones) with poles, mix and
  joint limits; bake and pin from the CLI and the editor.
- Mesh skinning (`node.skin`) with automatic and painted weights; the Rust
  core and the browser runtime compute the same shapes.

### SVG import and morphing
- SVG import covers clip paths, masks, filters, stroke styles, stylesheets and
  embedded raster images (`mattes`, `effects`, `strokeStyle`, `imageAssets`);
  the test corpus goes from 59.5 % to 99.5 %.
- Topology-changing morphs (`morph_chain`), including exact hole matching
  (e.g. O → B → I).

### Format, blend trees and scripting
- Versioned migrations with a report; files from newer versions are refused
  with a clear message.
- One central resource quota table (`splinely-cli limits`) enforced on load,
  on every edit and in both runtimes. It now also bounds IK chains, skins,
  mattes, filters, dashes and embedded images.
- Blend trees: nested 1D/2D blends, additive layers, per-bone/node/group masks
  and sync groups, with a graph view in the editor.
- A small, bounded behavior script language (no loops, network or files) that
  runs the same in the browser, the native runtime and the editor.
- Native plugins load only with a user-supplied checksum and explicit consent.
- Audio cues are scheduled earlier by the reported output latency; the editor
  has a lead slider.

### Fixes
- Skinning and arranging a project that has blend trees, blend spaces or
  behaviors no longer fails with "unknown clip" (the authored pose now drops
  everything that references clips).
- Editor tests use the 1 ms minimum clip duration.

### Tests
- `crates/splinely_document/tests/cross_feature.rs` and
  `runtime/tests/cross-feature.test.cjs`: a blend tree drives an IK leg with a
  skinned strip inside a matte-clipped group, migrated from an older file,
  checked against the quotas and evaluated identically in Rust and JavaScript.
