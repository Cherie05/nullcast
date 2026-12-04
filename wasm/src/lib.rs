#![deny(unsafe_code)]

use std::sync::Mutex;

use bitframe::accel::SceneAccel;
use bitframe::dsl::{parse_scene, SceneSpec};
use bitframe::render::{render_temporal_frame, TemporalState, TILE_W};

const MAX_WASM_SCENE_BYTES: usize = 256 * 1024;

struct LoadedScene {
    spec: SceneSpec,
    accel: SceneAccel,
    temporal: TemporalState,
    last_frame: Option<u32>,
}

#[derive(Default)]
struct WasmEngine {
    input_buf: Vec<u8>,
    scene: Option<LoadedScene>,
    rgba_buf: Vec<u8>,
    error_buf: Vec<u8>,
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
pub extern "C" fn bf_alloc_input(len: u32) -> *mut u8 {
    let n = len as usize;
    if n == 0 || n > MAX_WASM_SCENE_BYTES {
        return std::ptr::null_mut();
    }
    with_engine(|eng| {
        eng.input_buf.resize(n, 0);
        eng.input_buf.as_mut_ptr()
    })
}

/// Parse the `.bscene` UTF-8 text previously written into `bf_alloc_input(len)`.
/// Returns `1` on success, `0` on parse/validation error (query `bf_last_error_ptr/len`).
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_parse_scene(len: u32) -> i32 {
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
                let accel = SceneAccel::compile(&spec);
                let temporal = TemporalState::new(w, h);
                let rgba_len = (w as usize) * (h as usize) * 4;
                eng.rgba_buf.resize(rgba_len, 0);
                eng.scene = Some(LoadedScene {
                    spec,
                    accel,
                    temporal,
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

/// Render frame `frame` (wrapped cleanly mod `frame_count`) into RGBA pixels (`1`/`0` bitplane).
/// Returns `1` on success, `0` if no valid scene is loaded.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_render_frame(frame: u32) -> i32 {
    with_engine(|eng| {
        let Some(loaded) = eng.scene.as_mut() else {
            set_error(eng, "no scene loaded");
            return 0;
        };
        let fc = loaded.spec.frame_count().max(1);
        let idx = frame % fc;
        let w = loaded.spec.render.width as usize;
        let h = loaded.spec.render.height as usize;

        let sequential = loaded.last_frame.is_some_and(|lf| {
            idx == lf.wrapping_add(1)
                || (lf + 1 == fc && idx == 0 && loaded.spec.render.looping)
        });
        if loaded.last_frame.is_some() && !sequential {
            loaded.temporal = TemporalState::new(w as u32, h as u32);
        }

        let cam = render_temporal_frame(&loaded.spec, &loaded.accel, idx, 1, &mut loaded.temporal);
        let stride_words = w / TILE_W;
        eng.rgba_buf.resize(w * h * 4, 255);

        for y in 0..h {
            for tx in 0..stride_words {
                let word = loaded.temporal.curr_bits[y * stride_words + tx];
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

        loaded.temporal.advance(cam);
        loaded.last_frame = Some(idx);
        1
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_width() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.render.width))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_height() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.render.height))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_fps() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.render.fps))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_frame_count() -> u32 {
    with_engine(|eng| eng.scene.as_ref().map_or(0, |s| s.spec.frame_count()))
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_get_frame_ptr() -> *const u8 {
    with_engine(|eng| eng.rgba_buf.as_ptr())
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_get_frame_len() -> u32 {
    with_engine(|eng| eng.rgba_buf.len() as u32)
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_last_error_ptr() -> *const u8 {
    with_engine(|eng| eng.error_buf.as_ptr())
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "C" fn bf_last_error_len() -> u32 {
    with_engine(|eng| eng.error_buf.len() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load_test_scene(src: &str) -> i32 {
        let bytes = src.as_bytes();
        with_engine(|eng| {
            eng.input_buf.clear();
            eng.input_buf.extend_from_slice(bytes);
        });
        bf_parse_scene(bytes.len() as u32)
    }

    #[test]
    fn wasm_abi_parses_renders_and_reports_errors() {
        assert_eq!(bf_alloc_input(0), std::ptr::null_mut());
        assert_eq!(load_test_scene("render { width 100 height 10 }"), 0);
        assert!(bf_last_error_len() > 0);

        let valid = "\
render { width 64 height 16 fps 30 duration 2 loop true }
camera { path static pos 0 1 4 target 0 1 0 fov 60 }
sphere { pos 0 1 0 radius 0.9 }
";
        assert_eq!(load_test_scene(valid), 1);
        assert_eq!(bf_last_error_len(), 0);
        assert_eq!(bf_width(), 64);
        assert_eq!(bf_height(), 16);
        assert_eq!(bf_fps(), 30);
        assert_eq!(bf_frame_count(), 60);

        assert_eq!(bf_render_frame(0), 1);
        assert_eq!(bf_get_frame_len(), 64 * 16 * 4);
        assert!(!bf_get_frame_ptr().is_null());

        with_engine(|eng| {
            let has_dark = eng.rgba_buf.as_chunks::<4>().0.iter().any(|px| px[0] == 17);
            let has_bright = eng.rgba_buf.as_chunks::<4>().0.iter().any(|px| px[0] == 245);
            assert!(has_dark && has_bright, "expected crisp 1-bit contrast in RGBA output");
        });
    }
}
