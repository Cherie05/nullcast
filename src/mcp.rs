use std::fs::{self, File};
use std::io::{BufRead, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use crate::accel::SceneAccel;
use crate::assets::AssetBank;
use crate::codec::{bake_scene_to_bvid_with, Sha256};
use crate::color::ColorFrame;
use crate::dsl::{parse_scene, LayerSpec, PipelineKind, SceneSpec};
use crate::gif::{GifColorWriter, GifWriter};
use crate::json::{parse_json, JsonValue, MAX_JSON_BYTES};
use crate::layers::{render_color_frame_with, ColorRenderScratch};
use crate::pathtrace::{render_pathtrace_still, PathtraceScratch};
use crate::png::{encode_color_frame_png_bytes, write_color_frame_png};
use crate::present::{encode_base64, Presenter};
use crate::render::{render_temporal_frame, TemporalState};
use crate::{resolve_thread_count, CliOverrides, CodecVersion, Error, PresentMode, Result};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Runtime configuration for the built-in `nullcast mcp` stdio server.
#[derive(Debug, Clone)]
pub struct McpConfig {
    pub asset_dir: Option<PathBuf>,
    pub out_dir: PathBuf,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            asset_dir: None,
            out_dir: PathBuf::from("nullcast_out"),
        }
    }
}

/// Run the zero-dependency JSON-RPC 2.0 MCP server on process stdin/stdout.
pub fn run_mcp_stdio(cfg: &McpConfig) -> Result<()> {
    let assets = AssetBank::load_with_default_dirs(cfg.asset_dir.as_deref())?;
    fs::create_dir_all(&cfg.out_dir)?;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let reader = stdin.lock();
    let mut writer = BufWriter::new(stdout.lock());
    serve_mcp_stream(reader, &mut writer, &assets, &cfg.out_dir)
}

/// Process newline-delimited JSON-RPC 2.0 MCP messages across any `BufRead`/`Write` pair.
pub fn serve_mcp_stream<R: BufRead, W: Write>(
    mut reader: R,
    writer: &mut W,
    assets: &AssetBank,
    out_dir: &Path,
) -> Result<()> {
    let mut scratch = ColorRenderScratch::default();
    let mut b64_buf = Vec::new();
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        if line.len() > MAX_JSON_BYTES {
            let err_resp = jsonrpc_error(None, -32600, "request line exceeds 1 MiB JSON cap");
            writeln!(writer, "{}", err_resp.to_json_string())?;
            writer.flush()?;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req = match parse_json(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = jsonrpc_error(None, -32700, &format!("parse error: {e}"));
                writeln!(writer, "{}", err_resp.to_json_string())?;
                writer.flush()?;
                continue;
            }
        };

        if let Some(resp) = handle_jsonrpc_message(&req, assets, out_dir, &mut scratch, &mut b64_buf) {
            writeln!(writer, "{}", resp.to_json_string())?;
            writer.flush()?;
        }
    }
    Ok(())
}

fn jsonrpc_ok(id: JsonValue, result: JsonValue) -> JsonValue {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::String("2.0".into())),
        ("id", id),
        ("result", result),
    ])
}

fn jsonrpc_error(id: Option<JsonValue>, code: i32, msg: &str) -> JsonValue {
    JsonValue::obj(vec![
        ("jsonrpc", JsonValue::String("2.0".into())),
        ("id", id.unwrap_or(JsonValue::Null)),
        (
            "error",
            JsonValue::obj(vec![
                ("code", JsonValue::Number(code as f64)),
                ("message", JsonValue::String(msg.into())),
            ]),
        ),
    ])
}

fn handle_jsonrpc_message(
    msg: &JsonValue,
    assets: &AssetBank,
    out_dir: &Path,
    scratch: &mut ColorRenderScratch,
    b64_buf: &mut Vec<u8>,
) -> Option<JsonValue> {
    let id_opt = msg.get("id").cloned();
    let method = msg.get_str("method");

    let Some(method) = method else {
        return id_opt.map(|id| jsonrpc_error(Some(id), -32600, "missing JSON-RPC method"));
    };

    // Notifications omit `id`; never emit a reply for notifications.
    let id = id_opt?;

    match method {
        "initialize" => {
            let result = JsonValue::obj(vec![
                ("protocolVersion", JsonValue::String(MCP_PROTOCOL_VERSION.into())),
                (
                    "capabilities",
                    JsonValue::obj(vec![("tools", JsonValue::obj(vec![]))]),
                ),
                (
                    "serverInfo",
                    JsonValue::obj(vec![
                        ("name", JsonValue::String("nullcast".into())),
                        ("version", JsonValue::String(SERVER_VERSION.into())),
                    ]),
                ),
            ]);
            Some(jsonrpc_ok(id, result))
        }
        "ping" => Some(jsonrpc_ok(id, JsonValue::obj(vec![]))),
        "tools/list" => Some(jsonrpc_ok(id, JsonValue::obj(vec![("tools", tool_schemas())]))),
        "tools/call" => {
            let params = msg.get("params");
            let name = params.and_then(|p| p.get_str("name")).unwrap_or("");
            let args = params.and_then(|p| p.get("arguments"));
            match call_tool(name, args, assets, out_dir, scratch, b64_buf) {
                Ok(res) => Some(jsonrpc_ok(id, res)),
                Err(e) => Some(jsonrpc_ok(id, tool_error(&e.to_string()))),
            }
        }
        other => Some(jsonrpc_error(
            Some(id),
            -32601,
            &format!("method not found: {other}"),
        )),
    }
}

fn tool_text(text: impl Into<String>) -> JsonValue {
    JsonValue::obj(vec![(
        "content",
        JsonValue::Array(vec![JsonValue::obj(vec![
            ("type", JsonValue::String("text".into())),
            ("text", JsonValue::String(text.into())),
        ])]),
    )])
}

fn tool_error(msg: &str) -> JsonValue {
    JsonValue::obj(vec![
        (
            "content",
            JsonValue::Array(vec![JsonValue::obj(vec![
                ("type", JsonValue::String("text".into())),
                ("text", JsonValue::String(msg.into())),
            ])]),
        ),
        ("isError", JsonValue::Bool(true)),
    ])
}

fn schema_prop(ty: &str, desc: &str) -> JsonValue {
    JsonValue::obj(vec![
        ("type", JsonValue::String(ty.into())),
        ("description", JsonValue::String(desc.into())),
    ])
}

fn tool_def(name: &str, desc: &str, props: Vec<(&str, JsonValue)>, req: &[&str]) -> JsonValue {
    JsonValue::obj(vec![
        ("name", JsonValue::String(name.into())),
        ("description", JsonValue::String(desc.into())),
        (
            "inputSchema",
            JsonValue::obj(vec![
                ("type", JsonValue::String("object".into())),
                ("properties", JsonValue::obj(props)),
                (
                    "required",
                    JsonValue::Array(req.iter().map(|r| JsonValue::String((*r).into())).collect()),
                ),
            ]),
        ),
    ])
}

fn tool_schemas() -> JsonValue {
    JsonValue::Array(vec![
        tool_def(
            "search_assets",
            "Search the Global Asset Bank (pixel stamps, external PNG/PPM sprites) by keyword or tag before writing .bscene layers.",
            vec![
                ("query", schema_prop("string", "Substring keyword matching id, tags, or description.")),
                ("tag", schema_prop("string", "Filter by category tag (e.g. winter, cyberpunk, neon, forest, fire, space).")),
                ("limit", schema_prop("integer", "Maximum matches to return (default 25).")),
            ],
            &[],
        ),
        tool_def(
            "list_palettes",
            "List curated color palettes and starter scene templates (.bscene recipes) available in the engine.",
            vec![("tag", schema_prop("string", "Optional tag filter for palettes/templates."))],
            &[],
        ),
        tool_def(
            "get_scene_syntax",
            "Get concise nullcast .bscene DSL reference for composable 2D layers, pixel stamps, and full-color 3D SDF scenes.",
            vec![("topic", schema_prop("string", "Section: all | 2d | 3d | stamps (default: all)."))],
            &[],
        ),
        tool_def(
            "render_preview",
            "Compile and render a single frame of .bscene text purely on CPU and return metrics + PNG preview image (and optional ASCII art).",
            vec![
                ("scene_text", schema_prop("string", "Full .bscene script text.")),
                ("time", schema_prop("number", "Timestamp in seconds (overridden by frame if set).")),
                ("frame", schema_prop("integer", "Exact zero-based frame index.")),
                ("width", schema_prop("integer", "Optional width override (even >=16 for color; x64 for 1bit).")),
                ("height", schema_prop("integer", "Optional height override.")),
                ("include_image", schema_prop("boolean", "Include PNG base64 image block (default true).")),
                ("include_ascii", schema_prop("boolean", "Include compact text ASCII preview (default false).")),
                ("threads", schema_prop("integer", "Worker thread count (1..=4).")),
            ],
            &["scene_text"],
        ),
        tool_def(
            "export_scene",
            "Render and save a final .bscene PNG still, looping GIF, .bvid, .ppm, or .ansi file into the configured output directory.",
            vec![
                ("scene_text", schema_prop("string", "Full .bscene script text.")),
                ("out_name", schema_prop("string", "Output filename (no parent '..' traversal), e.g. 'cyber_city.png' or 'tree.gif'.")),
                ("format", schema_prop("string", "png | gif | bvid | ppm | ansi (inferred from out_name if omitted).")),
                ("width", schema_prop("integer", "Optional width override (e.g. 1280 for HD PNG or 320 for smooth GIF).")),
                ("height", schema_prop("integer", "Optional height override (e.g. 720 for HD PNG or 180 for GIF).")),
                ("scale", schema_prop("integer", "Pixel integer scale factor 1|2|3 (default 1).")),
                ("time", schema_prop("number", "Still frame time in seconds for PNG export.")),
                ("frame", schema_prop("integer", "Still frame index for PNG export.")),
                ("loop_anim", schema_prop("boolean", "Force seamless GIF looping (default true).")),
                ("threads", schema_prop("integer", "Worker thread count (default auto <=4).")),
            ],
            &["scene_text", "out_name"],
        ),
    ])
}

fn call_tool(
    name: &str,
    args: Option<&JsonValue>,
    assets: &AssetBank,
    out_dir: &Path,
    scratch: &mut ColorRenderScratch,
    b64_buf: &mut Vec<u8>,
) -> Result<JsonValue> {
    match name {
        "search_assets" => tool_search_assets(args, assets),
        "list_palettes" => tool_list_palettes(args, assets),
        "get_scene_syntax" => Ok(tool_text(build_syntax_guide(
            args.and_then(|a| a.get_str("topic")).unwrap_or("all"),
        ))),
        "render_preview" => tool_render_preview(args, assets, scratch, b64_buf),
        "export_scene" => tool_export_scene(args, assets, out_dir, scratch),
        _ => Err(Error::Cli(format!("unknown MCP tool '{name}'"))),
    }
}

fn tool_search_assets(args: Option<&JsonValue>, assets: &AssetBank) -> Result<JsonValue> {
    let query = args.and_then(|a| a.get_str("query"));
    let tag = args.and_then(|a| a.get_str("tag"));
    let limit = args
        .and_then(|a| a.get_u64("limit"))
        .unwrap_or(25)
        .clamp(1, 200) as usize;
    let hits = assets.search_sprites(query, tag, limit);

    let mats = assets.search_materials(query, tag, limit);
    let mut summary = format!(
        "Found {} matching sprites (bank totals: {} sprites, {} PBR materials, {} palettes, {} templates):\n",
        hits.len(),
        assets.sprites.len(),
        assets.materials.len(),
        assets.palettes.len(),
        assets.templates.len()
    );
    for s in hits {
        let anchor_str = match s.anchor {
            crate::color::SpriteAnchor::Center => "center",
            crate::color::SpriteAnchor::BottomCenter => "bottom_center",
            crate::color::SpriteAnchor::TopLeft => "top_left",
        };
        summary.push_str(&format!(
            "- {} ({}x{}, anchor={}, tags=[{}], src={}): {}\n",
            s.id,
            s.sprite.width,
            s.sprite.height,
            anchor_str,
            s.tags.join(","),
            if s.source == "builtin" { "builtin" } else { "external" },
            s.description
        ));
    }
    if !mats.is_empty() {
        summary.push_str("\nMatching Triplanar PBR Materials (`material \"<id>\"`):\n");
        for m in mats {
            summary.push_str(&format!(
                "- {} ({}x{}, uv_scale={:.2}, tags=[{}]): {}\n",
                m.id,
                m.albedo.width,
                m.albedo.height,
                m.uv_scale,
                m.tags.join(","),
                m.description
            ));
        }
    }
    Ok(tool_text(summary))
}

fn tool_list_palettes(args: Option<&JsonValue>, assets: &AssetBank) -> Result<JsonValue> {
    let tag = args.and_then(|a| a.get_str("tag")).unwrap_or("").to_ascii_lowercase();
    let mut out = String::from("Curated Palettes:\n");
    for p in &assets.palettes {
        if !tag.is_empty() && !p.tags.iter().any(|t| t.to_ascii_lowercase().contains(&tag)) {
            continue;
        }
        out.push_str(&format!(
            "- {}: sky=[{}, {}, {}] ground={} accent={} glow={} — {}\n",
            p.id, p.sky_top, p.sky_mid, p.sky_horizon, p.ground, p.accent, p.glow, p.description
        ));
    }
    out.push_str("\nStarter Scene Templates:\n");
    for t in &assets.templates {
        if !tag.is_empty() && !t.tags.iter().any(|x| x.to_ascii_lowercase().contains(&tag)) {
            continue;
        }
        out.push_str(&format!("\n### {} — {}\n```bscene\n{}```\n", t.id, t.description, t.snippet));
    }
    Ok(tool_text(out))
}

fn build_syntax_guide(topic: &str) -> String {
    let mut s = String::new();
    s.push_str("nullcast .bscene Reference (Pure CPU Rust, Zero External Crates)\n");
    s.push_str("Core header: `pipeline color` + `render { width 160 height 90 fps 30 duration 6 loop true }` + optional `atmosphere { bloom_threshold 0.62 bloom_strength 0.90 haze_strength 0.14 }`.\n");
    s.push_str("Colors accept hex strings `\"#rrggbb\"` or HDR linear floats `r g b` (values > 1.0 trigger glow bloom).\n\n");

    if matches!(topic, "all" | "2d") {
        s.push_str("Composable 2D Layers (`layer <kind> { ... }` back-to-front):\n");
        s.push_str("- `layer sky { top \"#040814\" mid \"#0f1e3d\" horizon \"#3a2254\" stars 0.6 aurora 0.4 sun 0.25 0.30 moon 0.78 0.20 moon_crescent 0.35 }`\n");
        s.push_str("- `layer ridge { y 0.60 amp 0.14 freq 2.8 detail 0.35 color \"#0a1222\" ridge_color \"#325078\" fog 0.2 }`\n");
        s.push_str("- `layer ground { y 0.66 color \"#0a2010\" rim_color \"#286022\" grass 0.6 grass_color \"#227733\" wind 0.5 snow 0.0 }`\n");
        s.push_str("- `layer pattern { kind checker|brick|wood|water|clouds|nebula|circuit|waves|plasma x 0 y 0 w 1 h 1 scale 6 speed 1 color_a \"#111\" color_b \"#2df\" blend add opacity 0.4 glow 0.3 }`\n");
        s.push_str("- `layer shape2d { kind disc|rect|ring|glow_disc x 0.5 y 0.4 rx 0.08 ry 0.08 color \"#ffaa22\" glow 0.8 bob_amp 0.02 blend add }`\n");
        s.push_str("- `layer sprite { asset <id> x 0.5 y 0.64 scale 1.3 anchor bottom_center|center|top_left flip_x false tint \"#ffffff\" glow 0.4 epx true bob_amp 0.01 }`\n");
        s.push_str("- `layer water_mirror { y 0.65 tint \"#0c1e34\" darken 0.72 ripple_amp 0.012 speed 2.0 glint 0.7 sun_x 0.78 }`\n");
        s.push_str("- `layer particles { kind snow|rain|fireflies|leaves|sparks count 80 size 1.0 speed 1.0 wind 0.3 color \"#eef6ff\" glow 0.8 }`\n");
        s.push_str("- `layer sdf3d { bg_transparent true opacity 1.0 }` (composites 3D SDF shapes right here in the layer stack).\n\n");
    }

    if matches!(topic, "all" | "stamps") {
        s.push_str("Inline Custom Pixel Art Stamps (`stamp <name> { ... }`):\n");
        s.push_str("```bscene\nstamp mini_lamp {\n  tag firefly\n  map \".\" transparent\n  map \"m\" \"#334155\"\n  map \"g\" \"#fde047\"\n  row \".g.\"\n  row \".m.\"\n  row \"mmm\"\n}\nlayer sprite { asset mini_lamp x 0.3 y 0.65 scale 1.5 anchor bottom_center glow 0.9 }\n```\n\n");
    }

    if matches!(topic, "all" | "3d" | "pathtrace") {
        s.push_str("Full-Color 3D SDF & Photorealistic Still Path Tracer (`pipeline pathtrace` or `pipeline color`):\n");
        s.push_str("- Still optics (`pipeline pathtrace`): `render { width 1280 height 720 samples 32 max_bounces 4 aperture 0.025 focus_dist 5.0 exposure 1.1 denoise true }`.\n");
        s.push_str("- `camera { path static|walk|orbit|tunnel pos 0 2 5 target 0 1 0 fov 52 }`\n");
        s.push_str("- `light { dir 0.45 0.65 -0.60 color 1.25 1.15 1.02 sky_top \"#0b1d42\" sky_horizon \"#df9152\" sun_size 0.035 cloud_coverage 0.38 cloud_density 0.75 god_rays 0.5 }`\n");
        s.push_str("- Shapes: `sphere`, `box`, `capsule`, `cylinder`, `cone`, `plane`, `torus`, `ellipsoid`, `round_cone`, `terrain`, `water_plane`.\n");
        s.push_str("- PBR Material props: `color \"#hex\"`, `emissive r g b`, `roughness 0.02..1.0`, `metallic 0..1`, `transmission 0..1`, `ior 1.33..1.55`, `clearcoat 0..1`, `absorption \"#hex\"`, `bump_amp 0..2`, `bump_scale 0.1..200`, `wetness 0..1`, `material \"concrete_rough|wood_oak|cobble_wet|marble_veined|brick_aged\"`, `pattern solid|checker|fbm|grid|rings|marble|wood|rock|brick|sand|water`.\n");
    }

    s
}

fn validate_all_sprite_refs(spec: &SceneSpec, assets: &AssetBank) -> Result<()> {
    for layer in &spec.layers {
        if let LayerSpec::Sprite(sp) = layer {
            let found_inline = spec.stamps.iter().any(|st| st.name == sp.asset);
            if !found_inline && assets.get_sprite(&sp.asset).is_none() {
                let suggestions: Vec<&str> = assets
                    .search_sprites(Some(&sp.asset), None, 5)
                    .into_iter()
                    .map(|e| e.id.as_str())
                    .collect();
                let hint = if suggestions.is_empty() {
                    "call `search_assets` to see available asset IDs".to_string()
                } else {
                    format!("did you mean: {}?", suggestions.join(", "))
                };
                return Err(Error::Validation(format!(
                    "unknown sprite asset '{}' ({hint})",
                    sp.asset
                )));
            }
        }
    }
    Ok(())
}

fn resolve_target_frame(spec: &SceneSpec, frame: Option<u32>, time: Option<f32>) -> u32 {
    let fc = spec.frame_count().max(1);
    if let Some(f) = frame {
        f.min(fc - 1)
    } else if let Some(sec) = time {
        ((sec.max(0.0) * (spec.render.fps as f32)).round() as u32).min(fc - 1)
    } else {
        0
    }
}

fn render_single_scene_frame_color(
    spec: &SceneSpec,
    assets: &AssetBank,
    target_frame: u32,
    workers: usize,
    scratch: &mut ColorRenderScratch,
) {
    if spec.render.pipeline == PipelineKind::Pathtrace {
        let mut pt = PathtraceScratch::new(spec.render.width, spec.render.height);
        render_pathtrace_still(spec, Some(assets), target_frame, workers, &mut pt);
        scratch.frame = pt.frame;
    } else if spec.render.pipeline.is_rgb_pipeline() {
        render_color_frame_with(spec, target_frame, workers, scratch, &|id| {
            assets.get_sprite(id)
        });
    } else {
        // Convert 1-bit SDF output cleanly into ColorFrame for unified PNG/ASCII preview & inspection.
        let accel = SceneAccel::compile(spec);
        let w = spec.render.width as usize;
        let h = spec.render.height as usize;
        let mut temporal = TemporalState::new(spec.render.width, spec.render.height);
        for f in 0..=target_frame {
            let cam = render_temporal_frame(spec, &accel, f, workers, &mut temporal);
            if f < target_frame {
                temporal.advance(cam);
            }
        }
        scratch.frame.resize(spec.render.width, spec.render.height);
        let words_per_row = w / 64;
        for y in 0..h {
            for x in 0..w {
                let on = ((temporal.curr_bits[y * words_per_row + (x >> 6)] >> (63 - (x & 63))) & 1)
                    != 0;
                let col = if on {
                    crate::color::Rgb::splat(0.95)
                } else {
                    crate::color::Rgb::splat(0.01)
                };
                scratch
                    .frame
                    .set_cell(x, y, col, crate::color::MaterialTag::Solid);
            }
        }
    }
}

fn format_plain_ascii_thumbnail(frame: &ColorFrame, max_cols: usize) -> String {
    const RAMP: &[u8; 10] = b" .:-=+*#%@";
    let w = frame.w as usize;
    let h = frame.h as usize;
    let step_x = w.div_ceil(max_cols.max(16)).max(1);
    let step_y = (step_x * 2).max(1);
    let mut out = String::new();
    for y in (0..h).step_by(step_y) {
        for x in (0..w).step_by(step_x) {
            let l = frame.get_rgb(x, y).luma().clamp(0.0, 1.0);
            let idx = (l.powf(0.6) * 9.0).round().clamp(0.0, 9.0) as usize;
            out.push(RAMP[idx] as char);
        }
        out.push('\n');
    }
    out
}

fn tool_render_preview(
    args: Option<&JsonValue>,
    assets: &AssetBank,
    scratch: &mut ColorRenderScratch,
    b64_buf: &mut Vec<u8>,
) -> Result<JsonValue> {
    let scene_text = args
        .and_then(|a| a.get_str("scene_text"))
        .ok_or_else(|| Error::Cli("render_preview requires 'scene_text'".into()))?;
    let mut spec = parse_scene(scene_text)?;
    let overrides = CliOverrides {
        width: args.and_then(|a| a.get_u64("width")).map(|v| v as u32),
        height: args.and_then(|a| a.get_u64("height")).map(|v| v as u32),
        threads: args.and_then(|a| a.get_u64("threads")).map(|v| v as usize),
        ..CliOverrides::default()
    };
    spec.apply_overrides(&overrides)?;
    validate_all_sprite_refs(&spec, assets)?;

    let frame = resolve_target_frame(
        &spec,
        args.and_then(|a| a.get_u64("frame")).map(|v| v as u32),
        args.and_then(|a| a.get_f64("time")).map(|v| v as f32),
    );
    let workers = resolve_thread_count(overrides.threads);
    let t0 = Instant::now();
    render_single_scene_frame_color(&spec, assets, frame, workers, scratch);
    let render_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let sha = scratch.frame.sha256_srgb_hex();

    let include_image = args.and_then(|a| a.get_bool("include_image")).unwrap_or(true);
    let include_ascii = args.and_then(|a| a.get_bool("include_ascii")).unwrap_or(false);

    let mut msg = format!(
        "Rendered {}x{} frame {}/{} ({:.2} ms, sha256={}).",
        spec.render.width,
        spec.render.height,
        frame,
        spec.frame_count(),
        render_ms,
        &sha[..16]
    );
    if include_ascii {
        msg.push_str("\n\nASCII thumbnail:\n```text\n");
        msg.push_str(&format_plain_ascii_thumbnail(&scratch.frame, 80));
        msg.push_str("```");
    }

    let mut content = vec![JsonValue::obj(vec![
        ("type", JsonValue::String("text".into())),
        ("text", JsonValue::String(msg)),
    ])];

    if include_image {
        let png_bytes = encode_color_frame_png_bytes(&scratch.frame, 1)?;
        encode_base64(&png_bytes, b64_buf);
        let b64_str = String::from_utf8_lossy(b64_buf).into_owned();
        content.push(JsonValue::obj(vec![
            ("type", JsonValue::String("image".into())),
            ("mimeType", JsonValue::String("image/png".into())),
            ("data", JsonValue::String(b64_str)),
        ]));
    }

    Ok(JsonValue::obj(vec![("content", JsonValue::Array(content))]))
}

fn sanitize_mcp_out_path(out_dir: &Path, out_name: &str) -> Result<PathBuf> {
    if out_name.is_empty() || out_name.contains('\0') {
        return Err(Error::Validation("out_name cannot be empty or contain NUL".into()));
    }
    let rel = Path::new(out_name);
    if rel.is_absolute() {
        return Err(Error::Validation(format!(
            "out_name '{out_name}' must be relative to output dir"
        )));
    }
    for c in rel.components() {
        if matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
            return Err(Error::Validation(format!(
                "path traversal is forbidden in out_name '{out_name}'"
            )));
        }
    }
    fs::create_dir_all(out_dir)?;
    let canon_dir = fs::canonicalize(out_dir)?;
    let dest = canon_dir.join(rel);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
        let canon_parent = fs::canonicalize(parent)?;
        if !canon_parent.starts_with(&canon_dir) {
            return Err(Error::Validation(format!(
                "out_name '{out_name}' escapes sandbox output directory"
            )));
        }
    }
    Ok(dest)
}

fn tool_export_scene(
    args: Option<&JsonValue>,
    assets: &AssetBank,
    out_dir: &Path,
    scratch: &mut ColorRenderScratch,
) -> Result<JsonValue> {
    let scene_text = args
        .and_then(|a| a.get_str("scene_text"))
        .ok_or_else(|| Error::Cli("export_scene requires 'scene_text'".into()))?;
    let out_name = args
        .and_then(|a| a.get_str("out_name"))
        .ok_or_else(|| Error::Cli("export_scene requires 'out_name'".into()))?;
    let dest = sanitize_mcp_out_path(out_dir, out_name)?;

    let ext_format = dest
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "png".into());
    let format = args
        .and_then(|a| a.get_str("format"))
        .unwrap_or(ext_format.as_str())
        .to_ascii_lowercase();

    let scale = args.and_then(|a| a.get_u64("scale")).unwrap_or(1) as u32;
    if !(1..=3).contains(&scale) {
        return Err(Error::Cli(format!("scale must be 1, 2, or 3 (got {scale})")));
    }

    let mut spec = parse_scene(scene_text)?;
    let overrides = CliOverrides {
        width: args.and_then(|a| a.get_u64("width")).map(|v| v as u32),
        height: args.and_then(|a| a.get_u64("height")).map(|v| v as u32),
        threads: args.and_then(|a| a.get_u64("threads")).map(|v| v as usize),
        loop_flag: args.and_then(|a| a.get_bool("loop_anim")),
        ..CliOverrides::default()
    };
    spec.apply_overrides(&overrides)?;
    validate_all_sprite_refs(&spec, assets)?;

    let workers = resolve_thread_count(overrides.threads);
    let t0 = Instant::now();

    match format.as_str() {
        "png" => {
            let target = resolve_target_frame(
                &spec,
                args.and_then(|a| a.get_u64("frame")).map(|v| v as u32),
                args.and_then(|a| a.get_f64("time")).map(|v| v as f32),
            );
            render_single_scene_frame_color(&spec, assets, target, workers, scratch);
            let (ow, oh) = write_color_frame_png(&scratch.frame, &dest, scale)?;
            let bytes = fs::metadata(&dest)?.len();
            let sha = scratch.frame.sha256_srgb_hex();
            Ok(tool_text(format!(
                "Exported PNG -> {} ({ow}x{oh}, frame {target}, {bytes} bytes, sha256={sha}, {:.2} ms)",
                dest.display(),
                t0.elapsed().as_secs_f64() * 1000.0
            )))
        }
        "gif" => {
            let fc = spec.frame_count();
            let looping = args.and_then(|a| a.get_bool("loop_anim")).unwrap_or(true);
            if spec.render.pipeline.is_rgb_pipeline() {
                let mut gif = GifColorWriter::create(
                    &dest,
                    spec.render.width,
                    spec.render.height,
                    spec.render.fps,
                    scale,
                    looping,
                )?;
                for f in 0..fc {
                    render_color_frame_with(&spec, f, workers, scratch, &|id| {
                        assets.get_sprite(id)
                    });
                    gif.write_color_frame(&scratch.frame)?;
                }
                gif.finish()?;
            } else {
                let accel = SceneAccel::compile(&spec);
                let mut temporal = TemporalState::new(spec.render.width, spec.render.height);
                let mut gif = GifWriter::create(
                    &dest,
                    spec.render.width,
                    spec.render.height,
                    spec.render.fps,
                    scale,
                    looping,
                )?;
                for f in 0..fc {
                    let cam = render_temporal_frame(&spec, &accel, f, workers, &mut temporal);
                    gif.write_frame(&temporal.curr_bits, spec.render.width, spec.render.height)?;
                    temporal.advance(cam);
                }
                gif.finish()?;
            }
            let bytes = fs::metadata(&dest)?.len();
            Ok(tool_text(format!(
                "Exported GIF -> {} ({}x{}, {} frames, {} bytes in {:.2} ms)",
                dest.display(),
                spec.render.width * scale,
                spec.render.height * scale,
                fc,
                bytes,
                t0.elapsed().as_secs_f64() * 1000.0
            )))
        }
        "ppm" | "ansi" => {
            let fc = spec.frame_count();
            let mut file = BufWriter::new(File::create(&dest)?);
            let mut hasher = Sha256::new();
            let is_ansi = format == "ansi";
            if spec.render.pipeline.is_rgb_pipeline() {
                let mut presenter = is_ansi.then(|| {
                    Presenter::new_with_sync(
                        spec.render.width,
                        spec.render.height,
                        PresentMode::AsciiRgb,
                        true,
                    )
                });
                let mut rgb = Vec::with_capacity(
                    (spec.render.width as usize) * (spec.render.height as usize) * 3,
                );
                for f in 0..fc {
                    render_color_frame_with(&spec, f, workers, scratch, &|id| {
                        assets.get_sprite(id)
                    });
                    if let Some(p) = presenter.as_mut() {
                        let bytes = p.encode_color_frame(&scratch.frame);
                        hasher.update(bytes);
                        file.write_all(bytes)?;
                    } else {
                        let hdr = format!("P6\n{} {}\n255\n", spec.render.width, spec.render.height);
                        rgb.clear();
                        for &px in &scratch.frame.rgb {
                            rgb.extend_from_slice(&crate::color::Rgb::from_arr(px).to_srgb_u8());
                        }
                        hasher.update(hdr.as_bytes());
                        hasher.update(&rgb);
                        file.write_all(hdr.as_bytes())?;
                        file.write_all(&rgb)?;
                    }
                }
            } else {
                let accel = SceneAccel::compile(&spec);
                let mut temporal = TemporalState::new(spec.render.width, spec.render.height);
                let mut presenter = is_ansi.then(|| {
                    Presenter::new_with_sync(
                        spec.render.width,
                        spec.render.height,
                        PresentMode::Bin,
                        true,
                    )
                });
                let words_per_row = (spec.render.width as usize) / 64;
                let mut rgb = Vec::with_capacity(
                    (spec.render.width as usize) * (spec.render.height as usize) * 3,
                );
                let hdr = format!("P6\n{} {}\n255\n", spec.render.width, spec.render.height);
                for f in 0..fc {
                    let cam = render_temporal_frame(&spec, &accel, f, workers, &mut temporal);
                    if let Some(p) = presenter.as_mut() {
                        let bytes = p.encode_frame(&temporal.curr_bits);
                        hasher.update(bytes);
                        file.write_all(bytes)?;
                    } else {
                        rgb.clear();
                        for y in 0..(spec.render.height as usize) {
                            for x in 0..(spec.render.width as usize) {
                                let on = ((temporal.curr_bits[y * words_per_row + (x >> 6)]
                                    >> (63 - (x & 63)))
                                    & 1)
                                    != 0;
                                let c = if on { 245u8 } else { 17u8 };
                                rgb.extend_from_slice(&[c, c, c]);
                            }
                        }
                        hasher.update(hdr.as_bytes());
                        hasher.update(&rgb);
                        file.write_all(hdr.as_bytes())?;
                        file.write_all(&rgb)?;
                    }
                    temporal.advance(cam);
                }
            }
            file.flush()?;
            let bytes = fs::metadata(&dest)?.len();
            Ok(tool_text(format!(
                "Exported {} -> {} ({} frames, {} bytes, sha256={} in {:.2} ms)",
                format.to_uppercase(),
                dest.display(),
                fc,
                bytes,
                hasher.finalize_hex(),
                t0.elapsed().as_secs_f64() * 1000.0
            )))
        }
        "bvid" => {
            if spec.render.pipeline != PipelineKind::OneBit {
                return Err(Error::Cli(
                    "bvid export requires `pipeline 1bit`; use `png` or `gif` for color scenes".into(),
                ));
            }
            let stats = bake_scene_to_bvid_with(&spec, &dest, workers, CodecVersion::V2)?;
            Ok(tool_text(format!(
                "Exported BVID v2 -> {} ({} bytes, {:.2}x compression in {:.2} ms)",
                dest.display(),
                stats.total_bytes,
                stats.compression_ratio,
                t0.elapsed().as_secs_f64() * 1000.0
            )))
        }
        other => Err(Error::Cli(format!(
            "unsupported export format '{other}' (expected png|gif|ppm|ansi|bvid)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mcp_e2e_flow_searches_assets_previews_png_and_exports_cleanly() {
        let out_dir = std::env::temp_dir().join(format!(
            "nullcast_mcp_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&out_dir);
        let assets = AssetBank::builtin();

        let scene = r##"pipeline color
scene_preset custom
render { width 96 height 54 fps 30 duration 2 loop true }
layer sky { top "#040814" horizon "#1e4068" stars 0.6 aurora 0.5 }
layer ground { y 0.66 snow 0.9 }
layer sprite { asset pine_snow x 0.35 y 0.66 scale 1.2 anchor bottom_center }
layer sprite { asset cottage_cozy x 0.60 y 0.66 scale 1.2 anchor bottom_center glow 0.4 }
layer particles { kind snow count 40 color "#eef6ff" }
"##;

        let reqs = [
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("id", JsonValue::Number(1.0)),
                ("method", JsonValue::String("initialize".into())),
            ])
            .to_json_string(),
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("method", JsonValue::String("notifications/initialized".into())),
            ])
            .to_json_string(),
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("id", JsonValue::Number(2.0)),
                ("method", JsonValue::String("tools/list".into())),
            ])
            .to_json_string(),
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("id", JsonValue::Number(3.0)),
                ("method", JsonValue::String("tools/call".into())),
                (
                    "params",
                    JsonValue::obj(vec![
                        ("name", JsonValue::String("search_assets".into())),
                        (
                            "arguments",
                            JsonValue::obj(vec![("tag", JsonValue::String("winter".into()))]),
                        ),
                    ]),
                ),
            ])
            .to_json_string(),
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("id", JsonValue::Number(4.0)),
                ("method", JsonValue::String("tools/call".into())),
                (
                    "params",
                    JsonValue::obj(vec![
                        ("name", JsonValue::String("render_preview".into())),
                        (
                            "arguments",
                            JsonValue::obj(vec![
                                ("scene_text", JsonValue::String(scene.into())),
                                ("time", JsonValue::Number(0.5)),
                                ("include_ascii", JsonValue::Bool(true)),
                            ]),
                        ),
                    ]),
                ),
            ])
            .to_json_string(),
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("id", JsonValue::Number(5.0)),
                ("method", JsonValue::String("tools/call".into())),
                (
                    "params",
                    JsonValue::obj(vec![
                        ("name", JsonValue::String("export_scene".into())),
                        (
                            "arguments",
                            JsonValue::obj(vec![
                                ("scene_text", JsonValue::String(scene.into())),
                                ("out_name", JsonValue::String("winter_demo.png".into())),
                                ("width", JsonValue::Number(160.0)),
                                ("height", JsonValue::Number(90.0)),
                            ]),
                        ),
                    ]),
                ),
            ])
            .to_json_string(),
            JsonValue::obj(vec![
                ("jsonrpc", JsonValue::String("2.0".into())),
                ("id", JsonValue::Number(6.0)),
                ("method", JsonValue::String("tools/call".into())),
                (
                    "params",
                    JsonValue::obj(vec![
                        ("name", JsonValue::String("export_scene".into())),
                        (
                            "arguments",
                            JsonValue::obj(vec![
                                ("scene_text", JsonValue::String(scene.into())),
                                ("out_name", JsonValue::String("../escape.png".into())),
                            ]),
                        ),
                    ]),
                ),
            ])
            .to_json_string(),
        ];

        let transcript = reqs.join("\n") + "\n";
        let mut out_bytes = Vec::new();
        serve_mcp_stream(
            Cursor::new(transcript.as_bytes()),
            &mut out_bytes,
            &assets,
            &out_dir,
        )
        .expect("serve mcp stream");

        let out_str = String::from_utf8(out_bytes).expect("utf8 mcp responses");
        let lines: Vec<&str> = out_str.lines().collect();
        // Notification had no response, so 6 requests => 6 JSON-RPC responses!
        assert_eq!(lines.len(), 6);

        let r1 = parse_json(lines[0]).unwrap();
        assert_eq!(
            r1.get("result").and_then(|r| r.get_str("protocolVersion")),
            Some(MCP_PROTOCOL_VERSION)
        );

        let r3 = parse_json(lines[2]).unwrap();
        let search_txt = r3
            .get("result")
            .and_then(|r| r.get("content"))
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|t| t.get_str("text"))
            .unwrap();
        assert!(search_txt.contains("pine_snow"));
        assert!(search_txt.contains("cottage_cozy"));

        let r4 = parse_json(lines[3]).unwrap();
        let preview_content = r4
            .get("result")
            .and_then(|r| r.get("content"))
            .and_then(|c| c.as_array())
            .unwrap();
        assert_eq!(preview_content.len(), 2);
        assert_eq!(preview_content[1].get_str("mimeType"), Some("image/png"));
        assert!(!preview_content[1].get_str("data").unwrap().is_empty());

        let r5 = parse_json(lines[4]).unwrap();
        assert_ne!(
            r5.get("result").and_then(|r| r.get_bool("isError")),
            Some(true)
        );
        let exported_png = fs::read(out_dir.join("winter_demo.png")).unwrap();
        let (pw, ph, _) = crate::png::decode_png_rgba(&exported_png).unwrap();
        assert_eq!((pw, ph), (160, 90));

        // Path traversal attempt must return isError=true without creating file outside sandbox.
        let r6 = parse_json(lines[5]).unwrap();
        assert_eq!(
            r6.get("result").and_then(|r| r.get_bool("isError")),
            Some(true)
        );

        let _ = fs::remove_dir_all(&out_dir);
    }
}
