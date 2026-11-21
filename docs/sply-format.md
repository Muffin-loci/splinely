# Splinely authored project files (`.sply`)

`.sply` is the **single, self-contained authored Splinely Project**. A `.sply`
file is written as **compact binary** by default: a lossless structural encoding
of the canonical Project JSON model (`schemaVersion: 1`). It is not a second
schema, not a ZIP archive and has no sidecar files. The byte-level layout is
specified in [sply-binary-format.md](sply-binary-format.md).

`.splinely.json` and `.json` stay **readable canonical JSON text**, and legacy
JSON-text `.sply` files written by older versions still open everywhere.
Exported SVG is a presentation artifact, not an authored Project and not an input
to `convert`.

## Binary by default, JSON on request

| Situation | Encoding |
|---|---|
| File name ends in `.sply` (any case): CLI edits/creators, `convert`, editor *Save* | binary |
| `.splinely.json`, `.json`, any other extension | JSON text |
| `convert --format binary` / `--format json` | forced, whatever the extension |
| CLI stdout (`example`, `cat`, `convert … --output -`, `--output -`) | always JSON (made for LLM workflows; binary on stdout is refused) |
| SVG export | project embedded as base64 binary by default; `--embed json` keeps the legacy readable text |

**Loading never depends on the extension.** Every host sniffs the first eight
bytes: `89 53 50 4C 59 0D 0A 1A` (`\x89SPLY\r\n\x1a`) means binary, anything else
is parsed as strict UTF-8 JSON. Renaming a JSON project to `.sply` (or the other
way round) works; re-saving then writes the encoding the *new* extension implies
(a legacy JSON `.sply` is migrated to binary on its next save). CLI commands also
accept either encoding on stdin (`-`).

Why binary: no text parsing, interned strings, raw audio bytes instead of base64
text, packed arrays and a CRC; projects are smaller and load faster. JSON remains
the diffable, hand-editable and LLM-friendly form.

## Contents and fidelity

The Project stores geometry and styling, layers, transforms, animations and
blend settings, states and actions, bones and bindings, variables, embedded
audio and cues, `customJs`, `rawSvg`, and, for SVG imports, `svgImport`. No adjacent files are required. This does
**not** mean a `.sply` file renders or executes itself: a compatible host must
load it, or the CLI must export an SVG for a script-capable browser host.
Embedded audio playback still depends on host support and user gestures.

Binary and JSON describe the same value tree (integer vs float token kinds are
kept), so `convert` round trips in both directions are lossless. Saving
canonicalizes: omitted default fields are materialized, and original whitespace,
key order, number spelling and SVG source formatting are not guaranteed. `rawSvg`
remains metadata, not injected geometry. `svgImport` (optional, omitted when absent) holds
`sourceHash` and `documentHash` (`fnv1a64:` + 16 hex digits) taken at SVG import so that tools can tell
whether `rawSvg` or the nodes changed afterwards; see [svg-import.md](svg-import.md). Loading and conversion never execute
`customJs`; browser export requires an explicit `--trusted-js`. No native plugin
is loaded from this format.

## Strictness and limits

Both encodings go through the same strict typed loading and `validate()`:
unknown typed fields, duplicate members (also nested), integer tokens outside the
signed/unsigned 64-bit range, lossy integer-to-model-float conversions,
unsupported schema versions and invalid references/constraints fail. Missing
model defaults remain allowed. Loading never silently drops unknown authored
data; the only data loading removes is data of features that were deliberately
retired (see *Migrations*), and `splinely-cli migrate` reports even that.

Binary files are additionally checked structurally before any project rule
(magic, version, size, CRC-32C, string table, UTF-8, tags, varints, floats,
nesting depth, counts, left-over bytes; see the format spec). Hostile input
yields a typed error (CLI code `invalid_binary`), never a panic.

Encoded input and output are limited to **64 MiB** (`MAX_PROJECT_FILE_BYTES`) for
both encodings, files and CLI stdin. Reads stop after at most limit + 1 bytes;
writes go through a bounded writer. This is a byte limit, not an execution
sandbox or a bound on every model allocation. CLI patch and context inputs use
the same limit and must be JSON text. Exported SVG is not subject to the
project-file limit.

## Migrations

Every historical format change is one pure step function
(`splinely_document::migration::STEPS`, `Value → Value` plus a change log),
applied in order. Schema 1 grew additively, so files carry no revision number:
each step detects its own input and is idempotent. A future `schemaVersion`
bump adds a chained `SCHEMA_STEPS` entry `N → N+1` (the engine and its tests
already exercise such a chain); files with a newer `schemaVersion` are refused
with an "update Splinely" message.

| Step | Since | Repairs | Change |
|---|---|---|---|
| `forma-script-global` | 0.2.0 | Forma 0.1 | Warning only: `customJs` uses the old `forma`/`FormaRuntime` global. Code is never rewritten. |
| `speech-removed` | 0.3.0 | Forma 0.1, Splinely 0.2 | Drops `speechCues` and `speak` actions (lossy unless `--keep-unknown`). |
| `explicit-defaults` | 0.5.0 | hand-written 0.3–0.5 | Drops optional members written with their default (`[]`, `null`, `0`). |

Normal loading runs these steps silently and still rejects unknown members.
`splinely-cli migrate INPUT [--output FILE] [--keep-unknown]` runs them with a
JSON report (`detectedRevision`, `applied[].changes[]` with JSON pointers and
`lossy`, `warnings`, `preservedUnknown`). With `--keep-unknown`, members this
version does not know (for example from a newer Splinely) and retired data are
moved into `project.preserved` (JSON pointer → value) instead of failing.
`preserved` is **inert**: never rendered, executed or interpreted by any host,
limited to 256 entries / 1 MiB / depth 32, and its pointers can go stale after
edits. Unknown enum variants (e.g. a new node kind) cannot be kept and still
fail. Golden files: `crates/splinely_document/tests/migration_golden/` (real
Forma 0.1 examples from the repository history plus hand-written cases).

## Resource quotas

One table, `splinely_document::LIMITS` (`splinely-cli limits` prints it),
bounds every collection and size. `Project::validate` checks it first, in time
linear in the document and before any per-item work, so loading (both
encodings), every CLI/editor edit and the native runtime enforce it; the
browser runtime's `normalize()` mirrors the same numbers (a Rust test compares
them). Errors read `resource quota exceeded: KEY ACTUAL > LIMIT (where)`, CLI
code `quota_exceeded`.

| Key | Limit | Key | Limit |
|---|---|---|---|
| nodes | 100 000 | states / transitions | 10 000 / 50 000 |
| bones / boneDepth | 100 000 / 128 | actions / overrides | 100 000 / 200 000 |
| groups / groupDepth | 100 000 / 32 | variables | 10 000 |
| clips / tracks | 10 000 / 200 000 | blendSpaces / blendTrees | 1 000 / 1 000 |
| keyframesPerTrack / keyframes | 100 000 / 1 000 000 | blendTreeNodes / blendTreeDepth / blendTreeMasks | 1 024 / 32 / 1 024 masked layers in all trees |
| pathPointsPerPath / pathPoints | 1 000 000 / 8 000 000 coordinates | behaviors / behaviorSourceBytes | 256 / 64 KiB |
| audioAssets / audioCues | 256 / 10 000 | audioAssetBytes / audioBytes | 32 / 48 MiB base64 |
| embeddedImages / embeddedImageBytes | 32 / 8 MiB (`data:image/` in `rawSvg`) | textBytes / nameBytes | 64 KiB / 4 KiB |
| customJsBytes / rawSvgBytes | 4 / 16 MiB | nestingDepth | 64 (= `SPLY_MAX_DEPTH`) |
| evaluationWorkPerFrame | 2 000 000 track samples | followers | 10 000 |
| ikConstraints / ikChain | 256 / 32 bones | skinBones / skinWeights | 32 per path / 4 000 000 in all skins |
| mattes / matteMembers / matteDepth | 4 096 / 4 096 / 16 | filterPrimitives / dashes | 16 / 64 |
| imageAssets / imageAssetBytes / imageBytes | 64 / 8 / 32 MiB decoded | imageEdge / imagePixels | 8 192 px / 16 Mi px |

`evaluationWorkPerFrame` is the static worst case (every clip track plus every
blend-tree leaf's tracks); the browser runtime also counts tree samples per
frame. Behavior scripts have their own step budgets (`docs/behaviors.md`).
Quotas bound memory and work of hostile files; they are not an OS memory/CPU
sandbox. Tests: `crates/splinely_document/tests/quotas.rs` (every class of
limit, deep JSON, quota through the binary encoding, 1500 deterministic
byte-level mutations of a real example in both encodings without a panic),
`runtime/tests/blend-trees.test.cjs` (browser side).

## Atomic saves

The parent directory must already exist. Saving validates, exclusively creates a
private temporary file in the destination directory, writes the bounded bytes,
syncs and closes it, then atomically renames it over the destination. A failure
before commit leaves the old destination unchanged and cleans up the temporary
file on ordinary error paths; in-place edits and conversion are therefore safe.
A process crash may leave a temporary file. No directory sync, multi-writer
locking, permission preservation or power-loss durability is promised, and a
failed stdout acknowledgement after commit does not undo a saved file. Callers
must serialize competing edits.

## Shared document API

Exported by `splinely_document` (`DocumentError` implements `Display` and
`std::error::Error`):

```rust
pub const MAX_PROJECT_FILE_BYTES: u64 = 64 * 1024 * 1024;

impl Project {
    pub fn load_file(path: impl AsRef<Path>) -> Result<Self, DocumentError>;             // sniffs binary / JSON
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, DocumentError>;                      // sniffs binary / JSON
    pub fn is_binary(bytes: &[u8]) -> bool;
    pub fn save_file(&self, path: impl AsRef<Path>) -> Result<(), DocumentError>;        // JSON text
    pub fn save_file_binary(&self, path: impl AsRef<Path>) -> Result<(), DocumentError>; // binary .sply
    pub fn to_binary(&self) -> Result<Vec<u8>, DocumentError>;
    pub fn to_svg_embed(&self, runtime: &str, embed: EmbedFormat) -> Result<String, DocumentError>;
}
pub enum EmbedFormat { Json, Binary }
```

Hosts use `save_file_binary` for `.sply` and `save_file` otherwise (the CLI and
the editor do this by extension). These synchronous methods do not handle
dialogs, autosave policy, history, rendering, evaluation or trust. `-` is a
literal path at this API boundary; stdin/stdout belongs to the CLI. The editor
and the native viewer open both encodings through this loader; the editor writes
`.sply` as binary and other extensions as JSON (its crash-recovery autosave stays
JSON and is sniffed on load).

## CLI workflow

```sh
splinely-cli new --demo --output scene.sply          # binary
splinely-cli new --demo --output scene.splinely.json # JSON text
splinely-cli node add scene.sply --kind rect --output scene.sply   # in place, stays binary
splinely-cli validate scene.sply                     # also: cat scene.sply | splinely-cli validate -
splinely-cli export scene.sply --output scene.svg    # binary embedding (default)
splinely-cli export scene.sply --output scene.svg --embed json   # legacy readable embedding
```

### `convert`, `cat`, `inspect`

```sh
splinely-cli convert scene.sply --output scene.json                  # binary -> JSON (by extension)
splinely-cli convert scene.json --output scene.sply                  # JSON -> binary
splinely-cli convert scene.json --output scene.dat --format binary   # force the encoding
splinely-cli cat scene.sply                                          # canonical JSON of any project file
splinely-cli inspect scene.sply                                      # summary + file report
```

* `convert INPUT --output PATH [--format json|binary]` validates and
  canonicalizes. Without `--format` the extension decides (`.sply` = binary, else
  JSON). It supports in-place replacement and input `-`; `--output -` prints JSON
  and rejects `--format binary`.
* `cat FILE` prints the project as canonical JSON on stdout, whatever its stored
  encoding; `-` reads stdin.
* `inspect FILE` keeps its project summary and adds `file` and `stats`:
  `file.format` (`binary`/`json`), `bytes`, `schemaVersion`,
  `equivalent.jsonBytes` / `equivalent.binaryBytes` (the size of the same project
  in each encoding), and for binary files `formatVersion`, `stringCount`,
  `sections` (`header`, `stringOffsets`, `strings`, `body` byte sizes), `crc32c`
  and `crcOk` (always `true` for a file that was reported at all: a CRC
  mismatch is a decode failure, so `inspect` errors with `invalid_binary` instead
  of printing `crcOk: false`); `stats` counts nodes, bones, clips, tracks, keyframes, state
  machines, audio assets/cues and followers. A damaged or hostile file produces
  the usual JSON error (code `invalid_binary` for structural problems, or the
  project error such as `unknown_field`) and changes nothing.

Outputs remain explicit: no inferred export path or automatic overwrite of a
sibling file. See [CLI.md](../CLI.md) for all commands and export limits.

## SVG embedding

`<metadata id="splinely-project" data-encoding="sply-base64">BASE64…</metadata>`
holds the base64 of the whole binary file. Without `data-encoding` the content is
legacy JSON text. The JS runtime reads both. Use `--embed json` when the SVG must
stay greppable or a consumer predates binary embedding.

## Effects and images

Optional, omitted when empty (older files load unchanged; older Splinely versions reject files that use them
as `unknown_field`):

| Field | Content |
|---|---|
| `mattes[]` | `{id, kind: "clip" \| "luminance" \| "alpha", nodes: [nodeId…], region?: [x,y,w,h], clip?: matteId}`. Member nodes are ordinary, animatable nodes drawn **only** inside the matte (SVG `<clipPath>`/`<mask>`), in scene coordinates. A node belongs to at most one matte; clip members are shapes/text without effects; `region` (masks only) defaults to the canvas grown by its size on every side. |
| `nodes[].effects`, `groups[].effects` | `{clip?, mask?, filter?: [primitive…], filterRegion?: [x,y,w,h], opacity?, blend?}` — applied in SVG order filter → clip → mask → opacity → `mix-blend-mode`. `opacity` is for groups (whole-group layer opacity); nodes keep `style.opacity`. Groups with effects change rendering; plain groups still do not. |
| filter primitive | `{type, in?, result?, srgb?, …}` with `type` `gaussianBlur {stdDevX, stdDevY}`, `offset {dx, dy}`, `dropShadow {dx, dy, stdDevX, stdDevY, color}`, `flood {color}`, `colorMatrix {values[20]}`, `saturate {value}`, `hueRotate {degrees}`, `luminanceToAlpha`, `opacity {value}`, `blend {in2, mode}`, `composite {in2, operator, k?}`, `merge {inputs}`. `in`/`in2` name `SourceGraphic`, `SourceAlpha` or an earlier `result`; empty = previous result. |
| `nodes[].strokeStyle` | `{lineCap: butt\|round\|square, lineJoin: miter\|round\|bevel, miterLimit?, dashArray?, dashOffset?}` |
| `imageAssets[]` | `{id, name, mimeType: image/png\|image/jpeg\|image/webp, width, height, dataBase64}` — stored as raw bytes in binary `.sply` (like audio). |
| node kind `image` | `{type: "image", x, y, width, height, assetId}`: the picture stretched into the box; `width`/`height` are animatable. |

Validation (hostile-file hardening): ≤ 4096 mattes, ≤ 4096 members each, matte references acyclic and at most 16 deep;
≤ 16 filter primitives, blur ≤ 1000, colour channels 0..1, result names ID-like (XML-safe); ≤ 64 dashes; ≤ 64 image assets,
≤ 8 MiB each and ≤ 32 MiB together, ≤ 8192 px per edge and ≤ 16 Mpx, canonical base64, MIME from the list, declared size equal to
the picture. Every asset is checked structurally **and fully decoded** once per process (cached by content hash), so a file whose
image does not decode is refused on load.

Exports write mattes as `<clipPath>`/`<mask>` in a leading `<defs>`, node effects as a wrapper
`<g data-splinely-effects>`, group effects on the group's `<g>`, images as `<image href="data:…;base64,…">` (each node embeds its
asset). The browser runtime animates matte members like any node (their elements keep their ids), the inline mount keeps exactly
these elements/attributes, PNG/GIF export and the editor's native preview draw them through resvg, and the native runtime returns
evaluated nodes with their effects plus `RenderSvg` (`Runtime::frame_svg`) for hosts that draw with an SVG renderer.
