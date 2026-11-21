# SVG import

`splinely-cli import-svg` and the editor's **Datei → SVG importieren** turn an SVG into editable
nodes. Arbitrary files are imported: what the document can express becomes nodes, groups, clip
paths, masks, filters and images; what it cannot is **approximated or dropped and always reported**.
Nothing is dropped silently. Only hostile or broken input (size and nesting limits, `<use>`
expansion bombs, unsafe DTDs, malformed XML) cancels the whole import. It is not a lossless round trip:
see [Approximated](#approximated) and [Not supported](#not-supported).

## Report

Every import produces a structured report (`ImportReport` in `splinely_document`):

| Field | Meaning |
|---|---|
| `imported`, `approximated`, `dropped`, `rejected` | exact totals |
| `diagnostics[]` | `status` (`imported` \| `approximated` \| `dropped` \| `rejected`), `code`, `element`, `id`, `attribute`, `message`, `count` |
| `truncated` | the list was capped at 5000 entries (totals stay exact); repeated losses are merged into one entry with `count` |

* **imported** – became a node/group/matte/filter/image (`code`: `node`, `group`, `clip`, `mask`, `filter`, `image-raster`, `image-svg`, `image-local`, `css-stylesheet`).
* **approximated** – kept, but not exactly (e.g. `text-anchor`, `gradient-*`, `pattern-rasterized`, `stroke-outlined`, `filter-transform`).
* **dropped** – has no equivalent and was left out (metadata, editor attributes, scripts, animation, `foreignObject`, unsupported filter primitives, remote images …).
* **rejected** – the import was cancelled; nothing was created.

CLI:

```sh
splinely-cli import-svg drawing.svg --output drawing.sply            # JSON result contains "report"
splinely-cli import-svg drawing.svg --output drawing.sply --strict   # fail (nothing written) if anything is approximated/dropped
splinely-cli import-svg drawing.svg --output - --report report.json  # project on stdout, report to a file (`-` = stderr)
splinely-cli import-svg drawing.svg --output drawing.sply --allow-local-images  # embed <image> files next to the SVG
```

A refused import exits with `error.code: "unsupported_svg"` and the same report as `error.importReport`
(`--strict` uses `svg_import_lossy`). The editor opens an **import report** window after every import
(also after a refusal; the project then stays unchanged). When the file references local image files,
the window offers **Lokale Bilder erlauben und neu importieren** (consent for this import only). The
per-entry `message` is English technical text from the document crate; everything around it is translated.
Rust: `Project::from_svg_report(source)` never reads files; `Project::from_svg_report_with(source,
&SvgImportOptions { base_dir, allow_local_files })` may.

## Supported

* Shapes `path rect circle ellipse line polyline polygon`, `g` (id → group, nested), `defs`, `symbol`, `use`
  (same-document `#id`), `switch`, `a` (link dropped, content kept), nested `<svg>` with `viewBox`/`preserveAspectRatio`
  (clipped to its viewport), `transform` everywhere (baked into path geometry; text and images keep rotation/scale as node transform).
* **Stylesheets:** `<style>` (type `text/css`) is folded into inline styles before anything else: type, class, ID, universal and
  attribute selectors, descendant/child/sibling combinators and `:first-child` (simplecss), by specificity, inline `style` wins.
  At-rules (`@import`, `@media`, `@font-face`) are skipped and never fetch anything; `!important` is ignored (`css-important`).
* **Paint:** solid fill/stroke, opacity, `fill-rule`, gradients (see below), **stroke caps, joins, miter limit and dashes**
  (`Node::stroke_style`), `paint-order: stroke` (a stroke shape under the fill shape), group opacity over several shapes
  (`Group::effects.opacity`), `mix-blend-mode` (`effects.blend`).
* **Clip paths** (`clipPath`, `clipPathUnits`, `clip-rule`, clip on clip) → a clip **matte** whose members are editable, animatable
  nodes drawn only inside the matte; **masks** (`mask`, `maskUnits`, `maskContentUnits`, `mask-type: alpha`) → a luminance/alpha matte
  with a region. One `<clipPath>` used by several elements under the same transform becomes one matte.
* **Filters** → `effects.filter`, a primitive chain in scene units: `feGaussianBlur`, `feOffset`, `feDropShadow`, `feFlood`,
  `feColorMatrix` (`matrix`, `saturate`, `hueRotate`, `luminanceToAlpha`; an alpha-only matrix becomes `opacity`), `feBlend`,
  `feComposite` (incl. `arithmetic`), `feMerge`, `in`/`in2`/`result` graphs, `color-interpolation-filters`, CSS filter functions
  that usvg resolves to these primitives. Filter regions are kept in scene units.
* **Markers** become paths (usvg expands them); **text** `<text>`/`<tspan>` → `text` nodes as before
  (one node per `<text>`; a tspan with its own position starts a new node).
* **Gradients** `linearGradient`/`radialGradient` with stops, units, `gradientTransform`, `href` inheritance, mapped onto the
  model's bounding-box gradient (see [Approximated](#approximated)).
* **Images:** `data:` URIs and – with consent – local files: PNG, JPEG and WebP become **image nodes** with an embedded image asset
  (`Project::image_assets`, deduplicated); placement follows `x/y/width/height/preserveAspectRatio` (slice adds a clip of the box).
  Every picture is checked structurally (signature, chunks/CRCs, markers, dimensions) **and fully decoded** before it is kept.
  `image/svg+xml` is imported as a group of vector nodes clipped to its box (nesting depth 1).
* **DOCTYPE:** allowed when its entities are short internal text (no `%` parameter entities, no `SYSTEM`/`PUBLIC`, no references
  inside values, ≤ 64 entities, bounded expansion); reported as `doctype`.
* Inkscape/Figma-style files: `sodipodi:`/`inkscape:` attributes and editor elements are reported as dropped.

## Approximated

* Text width is **estimated** (0.6 × font size per character) – used for `text-anchor` and selection boxes; per-glyph lists use the
  first value; tspan style differences merge into the text; skew in a text or image transform is dropped (`text-skew`, `image-skew`).
* Gradients: the model's linear gradient is a fixed vector through the box centre, radial gradients are centred with radius ½;
  other geometry, focal points, `reflect`/`repeat` and > 16 stops are mapped and reported (`gradient-*`); stroke gradients use the first stop.
* **Patterns** are rendered (resvg, ≤ 1024 px, ≤ 4× scale) into an embedded PNG image node (`pattern-rasterized`).
* A stroke under a **nonuniform or skewed transform** becomes a filled outline (`stroke-outlined`): looks the same, is no longer a stroke.
* Filters under skewed/nonuniform transforms use the average scale (`filter-transform`); primitive subregions become the filter
  region (`filter-subregion`); only the first of several filters is kept (`filter-chain`).
* Rotated/skewed mask regions become their bounding box (`mask-region`); a mask on a mask is ignored (`mask-nested`); clipping,
  masks or filters *inside* a clip path are ignored (`clip-nested-effects`); group effects inside a mask are applied per shape (`mask-group-effects`).
* Duplicate ids: references use the first element (`duplicate-id`); a path with a syntax error is drawn up to the error (`path-error`).

## Not supported (dropped and reported)

* Filter primitives `feTurbulence`, `feComponentTransfer`, lighting, `feConvolveMatrix`, `feDisplacementMap`, `feMorphology`,
  `feImage`, `feTile`: the whole filter is left out, the content is drawn unfiltered (`filter-unsupported`).
* Fonts: `font-family`, weight, style, letter-spacing, decoration, `textPath`, vertical text (model has `font-size` only).
* `<script>`, event attributes, animation elements (`animate`, `set` …), `foreignObject`, mesh gradients, hatches, `vector-effect`.
* **External resources never load:** `http(s):` and other remote image URLs (`image-external`), other files in `<use href>` or
  `url(file#x)` (`reference-external`, `url-unsupported`). Local `<image>` files are read **only with the user's consent**
  (`--allow-local-images`, editor button), only regular files **inside the SVG's own directory** (canonicalised; `..` escapes and
  symlinks out of it are refused), sniffed by content, size-capped and fully decoded; without consent they are dropped as
  `image-local-consent`. GIF and animated WebP are not supported.

## Coverage

`python3 scripts/svg-corpus.py [OUT] [CLI] --baseline OLD_CLI` imports every installed SVG below the usual system icon, help and
wallpaper directories (sorted, evenly sampled to `--limit`, default 400) and compares the original and the re-exported import
pixel by pixel with an independent renderer (librsvg via ImageMagick, 128×128 over white, “match” = mean difference < 1 %).
On the development machine (Fedora, 400 files):

| | imported | without losses | pixel match |
|---|---|---|---|
| before (0.5.5 importer) | 238 / 400 (59.5 %) | 196 | 232 (58.0 %) |
| now | 398 / 400 (99.5 %) | 220 | 384 (96.0 %) |

The two remaining refusals contain no visible geometry; the mismatches are mostly gradient-geometry approximations.

## Limits (hostile input)

| Limit | Value | Reject code |
|---|---|---|
| source size | 4 MiB | `limit-source` |
| XML nodes / elements / depth | 30 000 / 10 000 / 128 | `svg-malformed` / `limit-elements` / `limit-depth` |
| `<use>` expansion (billion laughs) / chain depth | 50 000 elements / 256 | `limit-expansion` / `limit-use-depth`, cycles `use-cycle` |
| DTD entities / value / expansion | 64 / 4096 bytes / 8 MiB, no `%`, `SYSTEM`, `PUBLIC` or nested references | `dtd-entity` / `limit-entities` |
| stylesheets | 512 KiB, 4096 rules | `limit-css` |
| gradients / stops per gradient / stops total / href chain | 512 / 256 / 4096 / 64 | `limit-gradients` / `limit-stops` / `limit-gradient-chain` |
| clip paths + masks | 2048 | `limit-mattes` |
| text chars / segments | 65 536 / 256 | `text-limit` |
| images / bytes each / bytes total | 32 / 8 MiB / 24 MiB (count and source size reject; a single bad image is dropped) | `limit-images` / `image-too-large` |
| image pixels | ≤ 8192 per edge, ≤ 16 Mpx (decoded RGBA < 64 MiB) | `image-too-large` (dropped) |
| nested SVG images | 8, each ≤ 512 KiB, depth 1 | `limit-nested-svgs` |
| imported nodes | 20 000 | `limit-nodes` |

The expansion size of `<use>` trees is computed (memoised) *before* usvg sees the file, so exponential chains are refused cheaply.
The document format has its own caps for mattes, filters and image assets (see [sply-format.md](sply-format.md#effects-and-images)).

## Source text vs. visual editing (conflict indicator)

The app's "source text" is `Project.rawSvg` (editor tab *Erweitert → SVG-Quelltext*): it is preserved and XML-checked but never
re-imported, and visual edits never rewrite it. After an import both sides therefore can drift apart silently. `import-svg` now stores
a baseline in the optional project field `svgImport` (`sourceHash`, `documentHash`, both `fnv1a64:<16 hex>`; the document hash covers
size, groups and nodes, **not** animation). `Project::source_sync()` compares it:

| State (`inspect` → `svgSourceSync`) | Meaning |
|---|---|
| `inSync` | unchanged since import |
| `visualEdited` | nodes changed → the stored source text is stale |
| `sourceEdited` | source text changed → the drawing does not show it |
| `both` | both changed |
| `noBaseline` | not imported from SVG (or older project) |

The editor shows a warning in the status bar and the SVG-source tab, with a button to accept the current state as the new
baseline. The hashes are change detectors, not integrity protection; the check compares source text with nodes only.

## Round trip

Imported gradients, text, clip paths, masks, filters and images export through the normal SVG exporter; re-importing that export
draws the same picture (pixel comparisons in `crates/splinely_document/tests/svg_effects.rs`, stops/text in `svg_import_report.rs`).
Geometry is baked into paths, so structure (original element types, `<use>`, ids of non-groups) is not preserved.
