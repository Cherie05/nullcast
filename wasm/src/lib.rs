#![deny(unsafe_code)]

use std::sync::Mutex;

use nullcast::accel::SceneAccel;
use nullcast::assets::AssetBank;
use nullcast::color::Rgb;
use nullcast::dsl::{parse_scene, PipelineKind, SceneSpec};
use nullcast::layers::{render_color_frame_with, ColorRenderScratch};
use nullcast::pathtrace::{render_pathtrace_with, PathtraceScratch};
use nullcast::render::{render_temporal_frame, TemporalState, TILE_W};

const MAX_WASM_SCENE_BYTES: usize = 256 * 1024;

struct LoadedScene {
    spec: SceneSpec,
    accel: Option<SceneAccel>,
    temporal: Option<TemporalState>,
    color_scratch: Option<ColorRenderScratch>,
    pathtrace_scratch: Option<PathtraceScratch>,
    last_frame: Option<u32>,
}

struct WasmEngine {
    input_buf: Vec<u8>,
    scene: Option<LoadedScene>,
    assets: AssetBank,
    rgba_buf: Vec<u8>,
    error_buf: Vec<u8>,
}

impl Default for WasmEngine {
    fn default() -> Self {
        Self {
            input_buf: Vec::new(),
            scene: None,
            assets: AssetBank::builtin(),
            rgba_buf: Vec::new(),
            error_buf: Vec::new(),
        }
    }
}

static ENGINE: Mutex<Option<WasmEngine>> = Mutex::new(None);

fn with_engine<R>(f: impl FnOnce(&mut WasmEngine) -> R) -> R {
    let mut guard = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let eng = guard.get_or_insert_with(WasmEngine::default);
    f(eng)
}

fn set_error(eng: &mut WasmEngine, msg: &str) {
    eng.error_buf.clear();
    eng.error_buf.extend_from_slice(msg.as_bytes());
}

/// Reserve/resize the WASM input staging buffer and return its guest linear-memory pointer.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_alloc_input(len: u32) -> *mut u8 {
    let n = len as usize;
    if n == 0 || n > MAX_WASM_SCENE_BYTES {
        return std::ptr::null_mut();
    }
    with_engine(|eng| {
        eng.input_buf.resize(n, 0);
        eng.input_buf.as_mut_ptr()
    })
}

/// Parse the `.bscene` UTF-8 text previously written into `nc_alloc_input(len)`.
/// Returns `1` on success, `0` on parse/validation error (query `nc_last_error_ptr/len`).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_parse_scene(len: u32) -> i32 {
    with_engine(|eng| {
        let n = len as usize;
        if n > eng.input_buf.len() || n > MAX_WASM_SCENE_BYTES {
            set_error(eng, "scene buffer length out of range");
            return 0;
        }
        let Ok(src) = std::str::from_utf8(&eng.input_buf[..n]) else {
            set_error(eng, "scene text is not valid UTF-8");
            return 0;
        };
        match parse_scene(src) {
            Ok(spec) => {
                let w = spec.render.width;
                let h = spec.render.height;
                let (accel, temporal, color_scratch, pathtrace_scratch) = match spec.render.pipeline {
                    PipelineKind::Color => (None, None, Some(ColorRenderScratch::new(w, h)), None),
                    PipelineKind::Pathtrace => (
                        Some(SceneAccel::compile(&spec)),
                        None,
                        None,
                        Some(PathtraceScratch::new(w, h)),
                    ),
                    PipelineKind::OneBit => (
                        Some(SceneAccel::compile(&spec)),
                        Some(TemporalState::new(w, h)),
                        None,
                        None,
                    ),
                };
                let rgba_len = (w as usize) * (h as usize) * 4;
                eng.rgba_buf.resize(rgba_len, 0);
                eng.scene = Some(LoadedScene {
                    spec,
                    accel,
                    temporal,
                    color_scratch,
                    pathtrace_scratch,
                    last_frame: None,
                });
                eng.error_buf.clear();
                1
            }
            Err(err) => {
                set_error(eng, &err.to_string());
                0
            }
        }
    })
}

fn render_loaded_rgba(eng: &mut WasmEngine, frame: u32) -> i32 {
    let assets = &eng.assets;
    let Some(loaded) = eng.scene.as_mut() else {
        set_error(eng, "no scene loaded");
        return 0;
    };
    let fc = loaded.spec.frame_count().max(1);
    let idx = frame % fc;
    let w = loaded.spec.render.width as usize;
    let h = loaded.spec.render.height as usize;

    eng.rgba_buf.resize(w * h * 4, 255);

    if loaded.spec.render.pipeline == PipelineKind::Pathtrace {
        let accel = loaded
            .accel
            .get_or_insert_with(|| SceneAccel::compile(&loaded.spec));
        let scratch = loaded
            .pathtrace_scratch
            .get_or_insert_with(|| PathtraceScratch::new(w as u32, h as u32));
        let mut preview_spec = loaded.spec.clone();
        preview_spec.render.samples = preview_spec.render.samples.min(4);
        render_pathtrace_with(&preview_spec, accel, Some(assets), idx, 1, scratch);
        for (px_dst, &lin) in eng
            .rgba_buf
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(scratch.frame.rgb.iter())
        {
            let [sr, sg, sb] = Rgb::from_arr(lin).to_srgb_u8();
            px_dst[0] = sr;
            px_dst[1] = sg;
            px_dst[2] = sb;
            px_dst[3] = 255;
        }
        loaded.last_frame = Some(idx);
        return 1;
    }

    if loaded.spec.render.pipeline.is_rgb_pipeline() {
        let scratch = loaded
            .color_scratch
            .get_or_insert_with(|| ColorRenderScratch::new(w as u32, h as u32));
        render_color_frame_with(&loaded.spec, idx, 1, scratch, &|id| assets.get_sprite(id));
        for (px_dst, &lin) in eng
            .rgba_buf
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(scratch.frame.rgb.iter())
        {
            let [sr, sg, sb] = Rgb::from_arr(lin).to_srgb_u8();
            px_dst[0] = sr;
            px_dst[1] = sg;
            px_dst[2] = sb;
            px_dst[3] = 255;
        }
        loaded.last_frame = Some(idx);
        return 1;
    }

    let sequential = loaded.last_frame.is_some_and(|lf| {
        idx == lf.wrapping_add(1)
            || (lf + 1 == fc && idx == 0 && loaded.spec.render.looping)
    });
    let accel = loaded
        .accel
        .get_or_insert_with(|| SceneAccel::compile(&loaded.spec));
    let temporal = loaded
        .temporal
        .get_or_insert_with(|| TemporalState::new(w as u32, h as u32));
    if loaded.last_frame.is_some() && !sequential {
        *temporal = TemporalState::new(w as u32, h as u32);
    }

    let cam = render_temporal_frame(&loaded.spec, accel, idx, 1, temporal);
    let stride_words = w / TILE_W;

    for y in 0..h {
        for tx in 0..stride_words {
            let word = temporal.curr_bits[y * stride_words + tx];
            for lx in 0..TILE_W {
                let on = ((word >> (63 - lx)) & 1) != 0;
                let off = (y * w + tx * TILE_W + lx) * 4;
                if on {
                    eng.rgba_buf[off] = 245;
                    eng.rgba_buf[off + 1] = 245;
                    eng.rgba_buf[off + 2] = 242;
                } else {
                    eng.rgba_buf[off] = 17;
                    eng.rgba_buf[off + 1] = 17;
                    eng.rgba_buf[off + 2] = 17;
                }
                eng.rgba_buf[off + 3] = 255;
            }
        }
    }

    temporal.advance(cam);
    loaded.last_frame = Some(idx);
    1
}

/// Render frame `frame` (wrapped cleanly mod `frame_count`) into RGBA pixels (`1bit` or `color`).
/// Returns `1` on success, `0` if no valid scene is loaded.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_render_frame(frame: u32) -> i32 {
    with_engine(|eng| render_loaded_rgba(eng, frame))
}

/// Render frame `frame` into the truecolor/1-bit RGBA staging buffer (`w * h * 4` bytes).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_render_rgba_frame(frame: u32) -> i32 {
    with_engine(|eng| render_loaded_rgba(eng, frame))
}

/// Returns active pipeline kind: `0` for `1bit` (or unloaded), `1` for `color`.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_pipeline_kind() -> u32 {
    with_engine(|eng| match eng.scene.as_ref() {
        Some(s) if s.spec.render.pipeline.is_rgb_pipeline() => 1,
        _ => 0,
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_width() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.render.width))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_height() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.render.height))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_fps() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.render.fps))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_frame_count() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.frame_count()))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_get_frame_ptr() -> *const u8 {
    with_engine(|eng| eng.rgba_buf.as_ptr())
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_get_frame_len() -> u32 {
    with_engine(|eng| eng.rgba_buf.len() as u32)
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_last_error_ptr() -> *const u8 {
    with_engine(|eng| eng.error_buf.as_ptr())
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn nc_last_error_len() -> u32 {
    with_engine(|eng| eng.error_buf.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes WASM ABI tests since `nc_*` FFI entrypoints share the process-global `ENGINE`.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock_and_reset() -> std::sync::MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        with_engine(|eng| *eng = WasmEngine::default());
        guard
    }

    fn load_test_scene(src: &str) -> i32 {
        let bytes = src.as_bytes();
        with_engine(|eng| {
            eng.input_buf.clear();
            eng.input_buf.extend_from_slice(bytes);
        });
        nc_parse_scene(bytes.len() as u32)
    }

    #[test]
    fn wasm_abi_parses_renders_and_reports_errors() {
        let _guard = lock_and_reset();
        assert_eq!(nc_alloc_input(0), std::ptr::null_mut());
        assert_eq!(load_test_scene("render { width 100 height 10 }"), 0);
        assert!(nc_last_error_len() > 0);

        let valid = "\
render { width 64 height 16 fps 30 duration 2 loop true }
camera { path static pos 0 1 4 target 0 1 0 fov 60 }
sphere { pos 0 1 0 radius 0.9 }
";
        assert_eq!(load_test_scene(valid), 1);
        assert_eq!(nc_last_error_len(), 0);
        assert_eq!(nc_width(), 64);
        assert_eq!(nc_height(), 16);
        assert_eq!(nc_fps(), 30);
        assert_eq!(nc_frame_count(), 60);

        assert_eq!(nc_render_frame(0), 1);
        assert_eq!(nc_get_frame_len(), 64 * 16 * 4);
        assert!(!nc_get_frame_ptr().is_null());

        with_engine(|eng| {
            let has_dark = eng.rgba_buf.as_chunks::<4>().0.iter().any(|px| px[0] == 17);
            let has_bright = eng.rgba_buf.as_chunks::<4>().0.iter().any(|px| px[0] == 245);
            assert!(has_dark && has_bright, "expected crisp 1-bit contrast in RGBA output");
        });
    }

    #[test]
    fn wasm_abi_renders_color_lakeside_and_waterfall_rgba_frames() {
        let _guard = lock_and_reset();
        for preset in ["lakeside_seasons", "weather_waterfall", "christmas_tree"] {
            let src = format!(
                "\
pipeline color
scene_preset {preset}
render {{ width 160 height 90 fps 30 duration 2 loop true }}
atmosphere {{ seed 2026 wind 0.6 }}
"
            );
            assert_eq!(load_test_scene(&src), 1, "parse failed for {preset}");
            assert_eq!(nc_pipeline_kind(), 1);
            assert_eq!(nc_width(), 160);
            assert_eq!(nc_height(), 90);
            assert_eq!(nc_render_rgba_frame(12), 1);
            assert_eq!(nc_get_frame_len(), 160 * 90 * 4);
            with_engine(|eng| {
                let has_color = eng
                    .rgba_buf
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| px[0] != px[1] || px[1] != px[2]);
                assert!(has_color, "expected non-monochrome truecolor RGBA for {preset}");
            });
        }

        // Verify custom composable 2D layers + color 3D SDF pipeline in WASM.
        let custom_src = r##"
            pipeline color
            render { width 96 height 54 fps 30 duration 2 loop true }
            camera { path static pos 0 1.4 4 target 0 0.8 0 fov 55 }
            layer sky { top "#040814" horizon "#1e3a6e" stars 0.6 }
            layer sdf3d { bg_transparent true opacity 1.0 }
            sphere { pos 0 0.9 0 radius 0.7 color "#ff3366" emissive 0.4 0.1 0.2 }
        "##;
        assert_eq!(load_test_scene(custom_src), 1);
        assert_eq!(nc_pipeline_kind(), 1);
        assert_eq!(nc_render_rgba_frame(4), 1);
        assert_eq!(nc_get_frame_len(), 96 * 54 * 4);
        with_engine(|eng| {
            let has_vivid = eng
                .rgba_buf
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[0] > 180 && px[2] > 60);
            assert!(has_vivid, "expected color 3D SDF sphere rendered into WASM RGBA");
        });
    }
}
