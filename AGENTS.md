# Celaryr — AI Agent Guide

Celaryr is a 2D vector animation studio written in Rust with a strictly decoupled, headless-first core. AI agents can create, inspect, validate, visually verify, and export `.clr` animation projects without a display server, GPU, or GUI window.

---

## 1. Headless Architecture

The Cargo workspace separates deterministic animation logic from the desktop GUI:

- **Headless Core Crates (zero GUI/windowing dependencies):**
  - `celaryr-model`: Document tree (`Project`, `Scene`, `Timeline`, `Layer`, `Keyframe`, `DisplayElement`, `Library`, `ColorSwatch`), `.clr` atomic ZIP I/O, and `CommandHistory` undo/redo.
  - `celaryr-vector`: Bézier primitives, stroke stabilization/fitting, brush contour expansion, path deformation, eraser, and spatial indexing.
  - `celaryr-timeline`: Pure, stateless scene evaluation (`evaluate_scene`, `evaluate_onion_skin`), Classic Tween interpolation, nested symbols, and camera tracks.
  - `celaryr-audio`: Audio decoding, resampling, and offline stereo PCM mixing.
  - `celaryr-render`: Unified 2D renderer with deterministic `vello_cpu` (`CpuRenderer`) and optional `wgpu` (`GpuRenderer`).
  - `celaryr-export`: Headless export backends (`SinglePngBackend`, `ImageSequenceAudioBackend`, `FfmpegSidecarBackend`).
- **Headless Agent Interface:**
  - `celaryr-cli`: Dedicated CLI binary + stdio MCP server (`celaryr-cli mcp`) built exclusively on the 6 core crates.
- **Desktop GUI (do not use for headless automation):**
  - `celaryr-app`: `eframe`/`egui`/`wgpu` desktop application.

---

## 2. Coordinate System & Model Conventions

- **Stage coordinates:** Origin `(0, 0)` is **top-left**; `+X` points right, `+Y` points down. Default stage size is `1920 × 1080`.
- **Layer Z-order:** Bottom-to-top painter's order (`layers[0]` is the background; higher indices render on top).
- **Frames:** **0-indexed** (`frame 0` is the first frame). Each keyframe occupies `[start, start + duration)` with `duration >= 1` and non-overlapping spans.
- **Frame rate:** Exact rational `num/den` (e.g., `24/1`, `30000/1001`) for zero-drift audio/video sync.
- **Transforms (`Transform2D`):** Decomposed into `x`, `y`, `pivot_x`, `pivot_y`, `scale_x`, `scale_y`, `skew_x`, `skew_y`, and `rotation` (radians) so Classic Tweens interpolate cleanly without matrix collapse. When animating an object with scale/rotation, author its geometry centered around `(0, 0)` and place it via `transform.x` / `transform.y`.
- **Colors & Swatches:** Hex strings (`"#RRGGBB"` or `"#RRGGBBAA"`) or linked palette references (`"swatch:<name|alias|uuid>"`). Updating a swatch updates every referencing shape automatically.
- **Text limitation:** `DisplayElement::Text` is currently a model placeholder and is not yet rendered by `celaryr-timeline`. Use `add_path` with SVG `d` paths for rendered lettering/shapes.

---

## 3. Quickstart (`celaryr-cli`)

Build once (fast, no GUI crates):

```bash
cargo build -p celaryr-cli
```

Core commands (all emit JSON to `stdout`, structured errors to `stderr`, and non-zero exit codes on failure):

```bash
# 1. Self-discover exact CLI & batch op JSON schema
celaryr-cli schema

# 2. Create a new .clr project
celaryr-cli new project.clr --title "Demo" --width 1280 --height 720 --fps 24 --bg "#13151A"

# 3. Apply a JSON batch of operations (file or stdin with `--stdin`)
celaryr-cli apply project.clr --ops examples/ai_bouncing_ball.json
celaryr-cli apply project.clr --ops ops.json --dry-run
celaryr-cli apply project.clr --stdin < ops.json

# 4. Validate invariants, references, cycles, and numeric sanity
celaryr-cli validate project.clr

# 5. Inspect project tree and evaluated element world bounding boxes at frame N
celaryr-cli inspect project.clr --scene 0 --frame 12 --elements

# 6. Render a single frame (deterministic CPU) with optional coordinate grid / onion skin
celaryr-cli render frame project.clr --frame 12 --out frame_12.png --grid
celaryr-cli render frame project.clr --frame 12 --out frame_12_onion.png --onion-skin

# 7. Render a multi-frame contact sheet to review an entire motion arc in one image
celaryr-cli render sheet project.clr --frames "0,4,8,10,12,14,18,23" --cols 4 --thumb-width 480 --out sheet.png

# 8. Export final media (PNG sequence + WAV, MP4, or WebM)
celaryr-cli export project.clr --format png-seq --out ./out_frames
celaryr-cli export project.clr --format mp4 --out animation.mp4
celaryr-cli export project.clr --format webm --out animation.webm

# 9. Run as a stdio MCP server
celaryr-cli mcp
```

---

## 4. Recommended Iterative AI Workflow

1. **Discover:** Run `celaryr-cli schema` if you need exact parameter names or op shapes.
2. **Author:** Build or edit the scene using `celaryr-cli apply` with `$alias` handles (e.g., `"as": "$hero"`), linked swatches, SVG `d` paths, and Classic Tweens.
3. **Validate:** Run `celaryr-cli validate project.clr` to catch dangling IDs, overlapping keyframes, invalid spans, or `NaN`/`Inf` values.
4. **Measure:** Run `celaryr-cli inspect project.clr --frame N --elements` to verify element world bounding boxes `[min_x, min_y, max_x, max_y]` numerically.
5. **Visually Inspect:** Render key frames with `celaryr-cli render frame --grid` (adds subtle stage border and coordinate ticks) and motion overviews with `celaryr-cli render sheet`. Inspect the resulting PNGs to verify framing, overlap, squash-and-stretch, and timing.
6. **Refine:** Apply targeted `transform_element`, `set_element_style`, `set_tween`, or keyframe adjustments and re-render.
7. **Export:** Export to `png-seq`, `mp4`, or `webm` once visual verification passes.

---

## 5. Step-by-Step: Connecting an AI Agent to Celaryr

AI agents can drive Celaryr through either the **MCP Server** (recommended for interactive multimodal agents) or the **Headless CLI** (for terminal coding agents and shell automation).

### Option A: Connect via MCP Server (`celaryr-cli mcp`)

1. **Build or install `celaryr-cli`:**
   ```bash
   cargo install --path crates/celaryr-cli
   # or build locally without installing:
   cargo build --release -p celaryr-cli
   ```
2. **Add Celaryr to your MCP client config** (Claude Desktop `claude_desktop_config.json`, Cursor `.cursor/mcp.json`, Antigravity `mcp_config.json`, or Codex `mcpServers`):
   ```json
   {
     "mcpServers": {
       "celaryr": {
         "command": "celaryr-cli",
         "args": ["mcp"]
       }
     }
   }
   ```
   Or run directly from a source checkout without installing:
   ```json
   {
     "mcpServers": {
       "celaryr": {
         "command": "cargo",
         "args": ["run", "-q", "--release", "-p", "celaryr-cli", "--", "mcp"],
         "cwd": "/absolute/path/to/celaryr"
       }
     }
   }
   ```
3. **Create & verify animations via MCP tools:**
   - Call `celaryr_schema` to inspect exact op parameters.
   - Call `celaryr_new_project` to create a `.clr` file.
   - Call `celaryr_apply_ops` with a JSON `ops` array using `$alias` handles, SVG `d` paths, swatches, keyframes, and tweens.
   - Call `celaryr_validate` and `celaryr_inspect` (with `frame` + `elements: true`) to verify structure and bounding boxes.
   - Call `celaryr_render_frame` (`grid: true`) or `celaryr_render_contact_sheet` — both return PNGs directly as MCP image content blocks for visual verification.
   - Call `celaryr_export` to produce `png-seq` (+ WAV), `mp4`, or `webm`.

### Option B: Connect via Headless CLI (`celaryr-cli`)

1. **Build `celaryr-cli`:** `cargo build --release -p celaryr-cli`
2. **Create a project:** `celaryr-cli new demo.clr --title "Demo" --width 1280 --height 720 --fps 24`
3. **Author via JSON batch ops:** `celaryr-cli apply demo.clr --ops examples/ai_bouncing_ball.json` (or pipe JSON via `--stdin`)
4. **Validate & measure:** `celaryr-cli validate demo.clr` and `celaryr-cli inspect demo.clr --frame 12 --elements`
5. **Visually inspect:** `celaryr-cli render frame demo.clr --frame 12 --grid --out f12.png` and `celaryr-cli render sheet demo.clr --frames "0,6,12,18,23" --cols 5 --out sheet.png`
6. **Export:** `celaryr-cli export demo.clr --format mp4 --out demo.mp4`

---

## 6. Workspace Hygiene for Agents

- **Always use deterministic CPU rendering** (`celaryr-cli` forces `CpuRenderer` / `prefer_gpu: false`) so results are identical across CI, containers, and local machines without GPU driver variance.
- **Do not launch `celaryr-app` for automation** unless explicitly testing desktop UI behavior.
- **Full reference:** See [docs/headless-ai.md](docs/headless-ai.md) for the complete `celaryr-cli` command, batch op, and MCP tool reference, and [examples/ai_bouncing_ball.json](examples/ai_bouncing_ball.json) for a complete runnable animation script.
