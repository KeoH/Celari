# Celaryr

**Celaryr** is a 2D vector animation studio written in Rust with a strictly decoupled, headless-first architecture. It ships both a **desktop studio application** (`celaryr-app`) for animators and a **headless CLI + MCP server** (`celaryr-cli`) that lets AI agents create, animate, visually inspect, and export `.clr` projects without a display server or GPU.

---

## Features

- **Vector Drawing & Editing:** Pencil (stabilized Bézier), calligraphic Brush, Line, Oval, Rectangle, Paint Bucket, Eraser, Selection with Flash-style direct curve bending, Subselection (anchor/handle editing), and Free Transform.
- **Timeline & Animation:** Bottom-to-top layers, keyframes (`F5`/`F6`/`F7`), Classic Tweens with cubic Bézier easing curves, Onion Skinning, reusable Symbols (`F8`), linked Color Swatches, and Camera tracks.
- **Audio Sync:** Exact rational frame rates (`24/1`, `30000/1001`, etc.), click-free frame scrubbing, waveform peaks, and offline stereo PCM mixing.
- **Export Pipeline:** Single PNG (transparent or opaque), PNG Sequence + lossless WAV master, and MP4 (H.264/AAC) / WebM (VP9/Opus) via FFmpeg sidecar.
- **Headless AI Engine:** Deterministic CPU rendering (`vello_cpu`), atomic JSON batch operations with `$alias` handles, SVG path `d` support, bounding-box inspection, contact-sheet rendering, and a built-in stdio MCP server.

---

## Workspace Layout

| Crate | Purpose |
| :--- | :--- |
| `celaryr-model` | Document tree, `.clr` atomic ZIP I/O, `CommandHistory` undo/redo |
| `celaryr-vector` | Bézier primitives, stroke stabilization, brush expansion, path deformation, eraser |
| `celaryr-timeline` | Stateless scene & onion-skin evaluation, Classic Tweens, nested symbols, camera |
| `celaryr-audio` | Audio decoding (`symphonia`), resampling (`rubato`), real-time & offline mixing |
| `celaryr-render` | Unified 2D renderer (`CpuRenderer` via `vello_cpu` + `GpuRenderer` via `wgpu`) |
| `celaryr-export` | Headless export backends (`SinglePngBackend`, PNG+WAV, FFmpeg MP4/WebM) |
| `celaryr-cli` | Headless CLI binary + stdio MCP server (`celaryr-cli mcp`) — zero GUI dependencies |
| `celaryr-app` | Desktop studio GUI (`eframe`/`egui`/`egui_dock`/`wgpu`) |

---

## Building & Running

### Prerequisites
- **Rust** (Edition 2024 toolchain via [rustup](https://rustup.rs/))
- **FFmpeg** on `PATH` (optional — only required for `mp4` and `webm` video export; PNG and PNG+WAV exports are pure Rust)

### Desktop Studio (`celaryr-app`)

```bash
# Development mode
cargo run -p celaryr-app

# Optimized release mode
cargo run --release -p celaryr-app
```

### Headless CLI (`celaryr-cli`)

```bash
# Build the headless binary (fast — skips GUI crates)
cargo build --release -p celaryr-cli

# Or install `celaryr-cli` onto your PATH (~/.cargo/bin)
cargo install --path crates/celaryr-cli
```

### Run Tests

```bash
cargo test --workspace
```

---

## Connecting an AI Agent to Celaryr

You can connect an AI agent to Celaryr in two ways: via the built-in **MCP server** (recommended for interactive multimodal agents) or directly via the **headless CLI** (ideal for terminal coding agents and scripts).

### Option A: Connect via MCP Server (`celaryr-cli mcp`)

The MCP server runs over `stdio` JSON-RPC and returns rendered frames and contact sheets directly as MCP image content blocks so multimodal models can visually verify and refine their animations.

#### Step 1: Build or install `celaryr-cli`

```bash
cargo install --path crates/celaryr-cli
```

*(If you prefer not to install globally, run `cargo build --release -p celaryr-cli` and use the absolute path `/path/to/celaryr/target/release/celaryr-cli` below.)*

#### Step 2: Add Celaryr to your MCP client configuration

Add the following entry to your MCP client's config file:
- **Claude Desktop:** `claude_desktop_config.json`
- **Cursor:** `.cursor/mcp.json` (project) or `~/.cursor/mcp.json` (global)
- **Antigravity:** MCP server settings (`mcp_config.json`)
- **Codex / other stdio MCP clients:** your `mcpServers` JSON configuration

Using an installed `celaryr-cli` binary:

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

Or using a local release build directly from this repository:

```json
{
  "mcpServers": {
    "celaryr": {
      "command": "/absolute/path/to/celaryr/target/release/celaryr-cli",
      "args": ["mcp"]
    }
  }
}
```

Or running directly through `cargo` (no install step required):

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

#### Step 3: Available MCP Tools & Example Prompt

Once connected, your agent automatically gets access to:
- `celaryr_schema` — Discover all batch operation schemas and parameters
- `celaryr_new_project` — Create a new `.clr` project
- `celaryr_apply_ops` — Apply atomic JSON operations (`$alias` handles, shapes, SVG paths, swatches, keyframes, tweens, symbols, camera, audio/bitmaps)
- `celaryr_validate` — Verify project invariants, references, cycles, and numeric sanity
- `celaryr_inspect` — Inspect scene structure and evaluated world bounding boxes at any frame
- `celaryr_render_frame` — Render a single frame (with optional `--grid` / `--onion-skin`) as an image block
- `celaryr_render_contact_sheet` — Render a multi-frame motion grid as an image block
- `celaryr_export` — Export to PNG sequence + WAV, MP4, or WebM

Try prompting your agent:
> *"Use Celaryr to create a 24-frame 1280×720 animation of a bouncing ball in `demo.clr` with squash-and-stretch and a ground shadow. Validate the project, render a contact sheet so you can visually inspect the motion arc, refine any alignment issues, and export `demo.mp4`."*

---

### Option B: Drive Celaryr via Headless CLI (`celaryr-cli`)

Terminal coding agents (Claude Code, Codex CLI, Antigravity, etc.) can drive `celaryr-cli` directly through shell commands. Most coding agents automatically read [`AGENTS.md`](AGENTS.md) at the repository root.

#### Step 1: Build `celaryr-cli`

```bash
cargo build --release -p celaryr-cli
```

#### Step 2: Create, Animate, Visually Verify, and Export

```bash
# 1. Discover exact CLI & JSON batch op schemas
celaryr-cli schema

# 2. Create a new project
celaryr-cli new bouncing_ball.clr --title "Bouncing Ball" --width 1280 --height 720 --fps 24

# 3. Apply a JSON batch script (from file or stdin with `--stdin`)
celaryr-cli apply bouncing_ball.clr --ops examples/ai_bouncing_ball.json

# 4. Validate invariants, references, cycles, and finite floats
celaryr-cli validate bouncing_ball.clr

# 5. Inspect evaluated element bounding boxes at frame 12 (ground impact)
celaryr-cli inspect bouncing_ball.clr --frame 12 --elements

# 6. Render a frame with coordinate grid + a contact sheet for visual inspection
celaryr-cli render frame bouncing_ball.clr --frame 12 --grid --out frame_12.png
celaryr-cli render sheet bouncing_ball.clr --frames "0,4,8,10,12,14,18,23" --cols 4 --thumb-width 320 --out sheet.png

# 7. Export final media (PNG sequence + WAV, MP4, or WebM)
celaryr-cli export bouncing_ball.clr --format png-seq --out ./out_frames
celaryr-cli export bouncing_ball.clr --format mp4 --out bouncing_ball.mp4
```

Every `.clr` project created by an AI agent can also be opened directly in the desktop studio (`cargo run --release -p celaryr-app`) for manual polishing.

---

## Documentation

- **[AGENTS.md](AGENTS.md)** — Quick-reference guide for AI agents driving Celaryr headlessly.
- **[docs/headless-ai.md](docs/headless-ai.md)** — Full `celaryr-cli` subcommand, JSON batch op, and MCP tool reference + cookbook.
- **[examples/ai_bouncing_ball.json](examples/ai_bouncing_ball.json)** — Complete runnable 24-frame bouncing ball batch script.
- **[apps/docs/](apps/docs/)** — Interactive user documentation site (Astro Starlight; run `make docs` to preview locally).

## License

Dual-licensed under `MIT OR Apache-2.0`.
