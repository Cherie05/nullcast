use std::f32::consts::TAU;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::accel::SceneAccel;
use crate::dsl::{BiomeKind, CameraPath, SceneSpec};
use crate::math::{clamp_f32, loop_cos, loop_phase, loop_sin, CameraBasis, Vec3};
use crate::sdf::{AnimTime, SdfHit};

pub const TILE_W: usize = 64;
pub const TILE_H: usize = 32;
pub const TILE_PIXELS: usize = TILE_W * TILE_H;

/// Reusable per-tile scratch buffer (`16 KB`, L1-cache resident).
pub struct TileScratch {
    pub luma: [f32; TILE_PIXELS],
    pub depth: [f32; TILE_PIXELS],
}

impl Default for TileScratch {
    fn default() -> Self {
        Self {
            luma: [0.0; TILE_PIXELS],
            depth: [0.0; TILE_PIXELS],
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameEvalContext {
    pub frame: u32,
    pub frame_count: u32,
    pub anim: AnimTime,
    pub camera: CameraBasis,
}

#[inline]
fn forest_path_x(z: f32) -> f32 {
    1.7 * (0.14 * z).sin() + 0.75 * (0.065 * z).cos()
}

/// Evaluate camera basis and animation time for `frame` deterministically.
pub fn build_frame_context(spec: &SceneSpec, frame: u32) -> FrameEvalContext {
    let frame_count = spec.frame_count();
    let effective_frame = if spec.render.looping {
        frame % frame_count
    } else {
        frame
    };
    let phase = loop_phase(effective_frame, frame_count);
    let seconds = (effective_frame as f32) / (spec.render.fps as f32);
    let anim = AnimTime {
        phase,
        seconds,
        looping: spec.render.looping,
    };

    let cam = &spec.camera;
    let (origin, target) = match cam.path {
        CameraPath::Static => (cam.pos, cam.target),
        CameraPath::Walk => {
            if spec.render.looping {
                // Smooth periodic figure-8 / breathing walk around `cam.pos` when looped.
                let dx = cam.sway * 0.45 * loop_sin(phase, 1);
                let dz = cam.speed * 0.35 * loop_cos(phase, 1);
                let dy = cam.bob * loop_sin(phase, 2).abs();
                let origin = Vec3::new(cam.pos.x + dx, cam.pos.y + dy, cam.pos.z + dz);
                let tgt = Vec3::new(
                    cam.target.x + dx * 0.7,
                    cam.target.y + dy * 0.5,
                    cam.target.z + dz * 0.5,
                );
                (origin, tgt)
            } else {
                let z = cam.pos.z - cam.speed * seconds;
                let base_x = if spec.biome.kind == BiomeKind::Forest {
                    forest_path_x(z)
                } else {
                    cam.pos.x
                };
                let sway_x = cam.sway * 0.28 * (seconds * 0.85).sin();
                let bob_y = cam.bob * (seconds * 5.2).sin().abs();
                let origin = Vec3::new(base_x + sway_x, cam.pos.y + bob_y, z);

                let look_z = z - 4.8;
                let look_x = if spec.biome.kind == BiomeKind::Forest {
                    forest_path_x(look_z)
                } else {
                    cam.target.x
                };
                let look_y =
                    (cam.target.y + (cam.pos.y - 1.6)).max(0.4) + 0.3 * cam.bob * (seconds * 2.6).cos();
                (origin, Vec3::new(look_x, look_y, look_z))
            }
        }
        CameraPath::Orbit => {
            let rel_x = cam.pos.x - cam.target.x;
            let rel_z = cam.pos.z - cam.target.z;
            let base_r = cam.radius.max((rel_x * rel_x + rel_z * rel_z).sqrt()).max(1.0);
            let start_angle = rel_x.atan2(rel_z);
            let angle = if spec.render.looping {
                start_angle + TAU * phase
            } else {
                start_angle + cam.speed * 0.42 * seconds
            };
            let bob_y = if spec.render.looping {
                cam.bob * loop_sin(phase, 2)
            } else {
                cam.bob * (seconds * 1.8).sin()
            };
            let origin = Vec3::new(
                cam.target.x + base_r * angle.sin(),
                cam.pos.y + bob_y,
                cam.target.z + base_r * angle.cos(),
            );
            (origin, cam.target)
        }
        CameraPath::Tunnel => {
            let cell = spec.biome.cell_size.max(2.0);
            let z = if spec.render.looping {
                let cells_per_loop = ((cam.speed * spec.render.duration) / cell)
                    .round()
                    .max(1.0);
                cam.pos.z - phase * cells_per_loop * cell
            } else {
                cam.pos.z - cam.speed * seconds
            };
            let sway_x = if spec.render.looping {
                cam.sway * 0.25 * loop_sin(phase, 1)
            } else {
                cam.sway * 0.25 * (seconds * 1.2).sin()
            };
            let bob_y = if spec.render.looping {
                cam.bob * loop_cos(phase, 2)
            } else {
                cam.bob * (seconds * 2.4).cos()
            };
            let origin = Vec3::new(cam.pos.x + sway_x, cam.pos.y + bob_y, z);
            let tgt = Vec3::new(cam.target.x + sway_x * 0.35, cam.target.y, z - 6.0);
            (origin, tgt)
        }
    };

    let camera = CameraBasis::from_look_at(
        origin,
        target,
        Vec3::Y,
        cam.fov,
        spec.render.width,
        spec.render.height,
    );

    FrameEvalContext {
        frame: effective_frame,
        frame_count,
        anim,
        camera,
    }
}

/// Over-relaxed sphere tracing with safe step-back fallback and pixel-cone early exit.
/// Returns `Some((hit_distance, hit_albedo))` or `None` on sky miss.
#[inline]
fn sphere_trace(
    accel: &SceneAccel,
    ro: Vec3,
    rd: Vec3,
    max_steps: u32,
    max_dist: f32,
    pixel_cone: f32,
    anim: AnimTime,
) -> Option<(f32, f32)> {
    let mut t = 0.0f32;
    let mut omega = 1.2f32;
    let mut prev_radius = 0.0f32;
    let mut step_len = 0.0f32;

    for _ in 0..max_steps {
        if t > max_dist {
            return None;
        }
        let p = ro.add(rd.scale(t));
        let hit: SdfHit = accel.eval(p, anim);
        let r = hit.dist;

        // Detect over-relaxation overshooting and fall back safely to standard 1.0 stepping.
        if omega > 1.0 && step_len > 0.0 && (r + prev_radius) < step_len {
            t -= step_len - prev_radius;
            omega = 1.0;
            step_len = 0.0;
            prev_radius = 0.0;
            continue;
        }

        let cone_eps = (0.0014 + pixel_cone * t * 0.35).min(0.045);
        if r <= cone_eps {
            let refined_t = (t + r.min(0.0)).max(0.0);
            return Some((refined_t, hit.albedo));
        }

        let hinted = accel.ray_march_hint(p, rd, r);
        let step = if hinted > r { hinted } else { r * omega };
        prev_radius = r;
        step_len = step;
        t += step;
    }

    None
}

/// Tetrahedron 4-tap SDF gradient normal.
#[inline]
fn estimate_normal(accel: &SceneAccel, p: Vec3, hit_t: f32, anim: AnimTime) -> Vec3 {
    let e = (0.0012 + 0.0007 * hit_t).min(0.02);
    let k0 = Vec3::new(1.0, -1.0, -1.0);
    let k1 = Vec3::new(-1.0, -1.0, 1.0);
    let k2 = Vec3::new(-1.0, 1.0, -1.0);
    let k3 = Vec3::new(1.0, 1.0, 1.0);

    let d0 = accel.eval(p.add(k0.scale(e)), anim).dist;
    let d1 = accel.eval(p.add(k1.scale(e)), anim).dist;
    let d2 = accel.eval(p.add(k2.scale(e)), anim).dist;
    let d3 = accel.eval(p.add(k3.scale(e)), anim).dist;

    k0.scale(d0)
        .add(k1.scale(d1))
        .add(k2.scale(d2))
        .add(k3.scale(d3))
        .normalize()
}

/// Analytical soft penumbra shadow marching.
#[inline]
fn soft_shadow(
    accel: &SceneAccel,
    ro: Vec3,
    light_dir: Vec3,
    softness: f32,
    anim: AnimTime,
) -> f32 {
    let mut res = 1.0f32;
    let mut t = 0.08f32;
    for _ in 0..10 {
        let d = accel.eval(ro.add(light_dir.scale(t)), anim).dist;
        if d < 0.004 {
            return 0.0;
        }
        res = res.min((softness * d) / t);
        if res < 0.04 {
            return 0.0;
        }
        t += d.clamp(0.06, 2.2);
        if t > 14.0 {
            break;
        }
    }
    clamp_f32(res, 0.0, 1.0)
}

/// 3-tap deterministic normal ambient occlusion.
#[inline]
fn ambient_occlusion(accel: &SceneAccel, p: Vec3, n: Vec3, strength: f32, anim: AnimTime) -> f32 {
    let taps = [(0.12f32, 0.50f32), (0.35, 0.32), (0.75, 0.18)];
    let mut occ = 0.0f32;
    for (dist, weight) in taps {
        let sd = accel.eval(p.add(n.scale(dist)), anim).dist;
        occ += weight * (dist - sd).max(0.0);
    }
    clamp_f32(1.0 - occ * strength * 1.4, 0.12, 1.0)
}

/// Render a `64 x rows` strip starting at `(tx * 64, y0)` into `scratch`.
pub fn render_tile_rows(
    spec: &SceneSpec,
    accel: &SceneAccel,
    ctx: &FrameEvalContext,
    tx: usize,
    y0: usize,
    tile_rows: usize,
    scratch: &mut TileScratch,
) {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let x0 = tx * TILE_W;
    let rows = tile_rows.min(h.saturating_sub(y0)).min(TILE_H);

    let inv_w = 1.0 / (w as f32);
    let inv_h = 1.0 / (h as f32);
    let pixel_cone = (ctx.camera.tan_half_fov * 2.0 * inv_h).max(1e-4);

    let light = &spec.light;
    let effective_max_dist = if light.fog_density > 1e-3 {
        spec.render.max_dist.min(2.55 / light.fog_density).max(6.0)
    } else {
        spec.render.max_dist
    };
    let fog_color = clamp_f32(light.fog_bias, 0.0, 1.0);
    let bright_mist = light.fog_bias >= 0.45;

    for ly in 0..rows {
        let py = y0 + ly;
        let v_ndc = 1.0 - 2.0 * ((py as f32 + 0.5) * inv_h);
        let row_off = ly * TILE_W;

        for lx in 0..TILE_W {
            let px = x0 + lx;
            let u_ndc = 2.0 * ((px as f32 + 0.5) * inv_w) - 1.0;
            let rd = ctx.camera.ray_dir(u_ndc, v_ndc);

            let (luma, depth) = match sphere_trace(
                accel,
                ctx.camera.origin,
                rd,
                spec.render.max_steps,
                effective_max_dist,
                pixel_cone,
                ctx.anim,
            ) {
                Some((hit_t, albedo)) => {
                    let fog_factor = 1.0 - (-light.fog_density * hit_t).exp();
                    if fog_factor > 0.90 {
                        let contrasted =
                            clamp_f32((fog_color - 0.5) * light.contrast + 0.5, 0.0, 1.0);
                        (contrasted, hit_t)
                    } else {
                        let hit_p = ctx.camera.origin.add(rd.scale(hit_t));
                        let normal = estimate_normal(accel, hit_p, hit_t, ctx.anim);
                        let ndotl = normal.dot(light.dir).max(0.0);
                        let shadow = if ndotl > 0.01 && fog_factor < 0.78 {
                            let shadow_ro =
                                hit_p.add(normal.scale(0.02 + pixel_cone * hit_t * 0.4));
                            soft_shadow(
                                accel,
                                shadow_ro,
                                light.dir,
                                light.shadow_softness,
                                ctx.anim,
                            )
                        } else {
                            1.0
                        };
                        let ao = if fog_factor < 0.80 {
                            ambient_occlusion(accel, hit_p, normal, light.ao_strength, ctx.anim)
                        } else {
                            1.0
                        };

                        let sky_fill = 0.5 + 0.5 * normal.y;
                        let rim = (1.0 - normal.dot(rd.scale(-1.0)).max(0.0)).powi(2);

                        let direct = 0.80 * ndotl * shadow + 0.20 * sky_fill;
                        let surface = albedo
                            * (light.ambient + (1.0 - light.ambient) * direct)
                            * ao
                            + 0.10 * rim;

                        let fogged = surface + (fog_color - surface) * fog_factor;
                        let contrasted =
                            clamp_f32((fogged - 0.5) * light.contrast + 0.5, 0.0, 1.0);
                        (contrasted, hit_t)
                    }
                }
                None => {
                    let up = rd.y.clamp(0.0, 1.0);
                    let sky = if bright_mist {
                        clamp_f32(fog_color - 0.24 * up, 0.0, 1.0)
                    } else {
                        clamp_f32(fog_color * 1.25 - 0.10 * up, 0.0, 1.0)
                    };
                    (sky, spec.render.max_dist)
                }
            };

            scratch.luma[row_off + lx] = luma;
            scratch.depth[row_off + lx] = depth;
        }
    }
}

/// Render a full `64 x 32` (or clipped bottom-edge) tile into `scratch`.
#[inline]
pub fn render_tile(
    spec: &SceneSpec,
    accel: &SceneAccel,
    ctx: &FrameEvalContext,
    tx: usize,
    ty: usize,
    scratch: &mut TileScratch,
) {
    let h = spec.render.height as usize;
    let y0 = ty * TILE_H;
    let rows = (h - y0).min(TILE_H);
    render_tile_rows(spec, accel, ctx, tx, y0, rows, scratch);
}

type DiagBandPair<'a> = (usize, &'a mut [f32], &'a mut [f32]);
type PackedTileBatch = (usize, usize, usize, [u64; TILE_H]);

/// Render full luma and depth buffers for a single diagnostic frame (`inspect` / tests only).
/// Multi-threaded deterministically using fixed band assignments or atomic tile band claims.
pub fn render_diagnostic_frame(
    spec: &SceneSpec,
    accel: &SceneAccel,
    frame: u32,
    threads: usize,
) -> (Vec<f32>, Vec<f32>) {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let tile_cols = w / TILE_W;
    let tile_rows = h.div_ceil(TILE_H);
    let ctx = build_frame_context(spec, frame);

    let mut luma_out = vec![0.0f32; w * h];
    let mut depth_out = vec![spec.render.max_dist; w * h];

    let workers = threads.max(1).min(tile_rows.max(1));
    if workers <= 1 {
        let mut scratch = TileScratch::default();
        for ty in 0..tile_rows {
            let y0 = ty * TILE_H;
            let rows = (h - y0).min(TILE_H);
            for tx in 0..tile_cols {
                render_tile(spec, accel, &ctx, tx, ty, &mut scratch);
                let x0 = tx * TILE_W;
                for ly in 0..rows {
                    let dst_off = (y0 + ly) * w + x0;
                    let src_off = ly * TILE_W;
                    luma_out[dst_off..dst_off + TILE_W]
                        .copy_from_slice(&scratch.luma[src_off..src_off + TILE_W]);
                    depth_out[dst_off..dst_off + TILE_W]
                        .copy_from_slice(&scratch.depth[src_off..src_off + TILE_W]);
                }
            }
        }
    } else {
        let band_stride = TILE_H * w;
        let mut luma_bands: Vec<&mut [f32]> = luma_out.chunks_mut(band_stride).collect();
        let mut depth_bands: Vec<&mut [f32]> = depth_out.chunks_mut(band_stride).collect();

        let mut pairs: Vec<DiagBandPair<'_>> = luma_bands
            .drain(..)
            .zip(depth_bands.drain(..))
            .enumerate()
            .map(|(ty, (l, d))| (ty, l, d))
            .collect();

        let band_slices: Vec<&mut [DiagBandPair<'_>]> =
            pairs.chunks_mut(tile_rows.div_ceil(workers)).collect();

        std::thread::scope(|s| {
            for chunk in band_slices {
                s.spawn(move || {
                    let mut scratch = TileScratch::default();
                    for (ty, l_band, d_band) in chunk.iter_mut() {
                        let y0 = *ty * TILE_H;
                        let rows = (h - y0).min(TILE_H);
                        for tx in 0..tile_cols {
                            render_tile(spec, accel, &ctx, tx, *ty, &mut scratch);
                            let x0 = tx * TILE_W;
                            for ly in 0..rows {
                                let dst_off = ly * w + x0;
                                let src_off = ly * TILE_W;
                                l_band[dst_off..dst_off + TILE_W]
                                    .copy_from_slice(&scratch.luma[src_off..src_off + TILE_W]);
                                d_band[dst_off..dst_off + TILE_W]
                                    .copy_from_slice(&scratch.depth[src_off..src_off + TILE_W]);
                            }
                        }
                    }
                });
            }
        });
    }

    (luma_out, depth_out)
}

/// Render a full streaming frame directly into packed 1-bit `curr_bits` using
/// a user-supplied tile quantizer closure (used in Phase 4+ by `bake` and `live`).
pub fn render_packed_frame_with<F>(
    spec: &SceneSpec,
    accel: &SceneAccel,
    frame: u32,
    threads: usize,
    prev_bits: &[u64],
    curr_bits: &mut [u64],
    quantize_tile: F,
) where
    F: Fn(&SceneSpec, usize, usize, usize, usize, &[f32; TILE_PIXELS], &[u64], &mut [u64]) + Sync,
{
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let stride_words = w / TILE_W;
    let tile_cols = stride_words;
    let tile_rows = h.div_ceil(TILE_H);
    let ctx = build_frame_context(spec, frame);

    let workers = threads.max(1);
    if workers <= 1 {
        let mut scratch = TileScratch::default();
        for ty in 0..tile_rows {
            let y0 = ty * TILE_H;
            let rows = (h - y0).min(TILE_H);
            let band_word_start = y0 * stride_words;
            let band_word_end = (y0 + rows) * stride_words;
            let prev_band = &prev_bits[band_word_start..band_word_end];
            let curr_band = &mut curr_bits[band_word_start..band_word_end];

            for tx in 0..tile_cols {
                render_tile_rows(spec, accel, &ctx, tx, y0, rows, &mut scratch);
                quantize_tile(
                    spec,
                    tx,
                    y0,
                    rows,
                    stride_words,
                    &scratch.luma,
                    prev_band,
                    curr_band,
                );
            }
        }
        return;
    }

    // Subdivide strip height on small resolutions so all workers stay evenly busy.
    let strip_h = if tile_cols * tile_rows < workers * 3 {
        8
    } else {
        TILE_H
    };
    let strip_rows = h.div_ceil(strip_h);
    let num_jobs = tile_cols * strip_rows;
    let eff_workers = workers.min(num_jobs.max(1));

    let next_job = AtomicUsize::new(0);
    let quant_ref = &quantize_tile;
    let mut job_results: Vec<Vec<PackedTileBatch>> = Vec::with_capacity(eff_workers);

    std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(eff_workers);
        for _ in 0..eff_workers {
            handles.push(s.spawn(|| {
                let mut scratch = TileScratch::default();
                let mut local_tiles = Vec::with_capacity(num_jobs.div_ceil(eff_workers) + 1);
                let mut prev_tile = [0u64; TILE_H];
                let mut curr_tile = [0u64; TILE_H];

                loop {
                    let job_idx = next_job.fetch_add(1, Ordering::Relaxed);
                    if job_idx >= num_jobs {
                        break;
                    }
                    let sy = job_idx / tile_cols;
                    let tx = job_idx % tile_cols;
                    let y0 = sy * strip_h;
                    let rows = (h - y0).min(strip_h);

                    render_tile_rows(spec, accel, &ctx, tx, y0, rows, &mut scratch);

                    for ly in 0..rows {
                        prev_tile[ly] = prev_bits[(y0 + ly) * stride_words + tx];
                    }
                    quant_ref(
                        spec,
                        0,
                        y0,
                        rows,
                        1,
                        &scratch.luma,
                        &prev_tile[..rows],
                        &mut curr_tile[..rows],
                    );
                    local_tiles.push((tx, y0, rows, curr_tile));
                }
                local_tiles
            }));
        }
        for handle in handles {
            job_results.push(handle.join().expect("render worker panicked"));
        }
    });

    for batch in job_results {
        for (tx, y0, rows, words) in batch {
            for ly in 0..rows {
                curr_bits[(y0 + ly) * stride_words + tx] = words[ly];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::parse_scene;

    #[test]
    fn loop_frame_0_equals_frame_n_bit_for_bit() {
        let src = r#"
            render { width 64 height 32 fps 30 duration 2 loop true }
            camera { path orbit pos 0 2 5 target 0 1 0 fov 55 }
            biome { kind tunnel seed 7 cell_size 4.0 corridor_width 2.2 }
        "#;
        let spec = parse_scene(src).unwrap();
        let accel = SceneAccel::compile(&spec);
        let n = spec.frame_count();
        let (l0, d0) = render_diagnostic_frame(&spec, &accel, 0, 1);
        let (ln, dn) = render_diagnostic_frame(&spec, &accel, n, 1);
        assert_eq!(l0.len(), 64 * 32);
        for i in 0..l0.len() {
            assert_eq!(l0[i].to_bits(), ln[i].to_bits());
            assert_eq!(d0[i].to_bits(), dn[i].to_bits());
        }
    }

    #[test]
    fn tunnel_loop_wraps_seamlessly() {
        let src = r#"
            render { width 64 height 32 fps 30 duration 4 loop true }
            camera { path tunnel pos 0 1.3 0 target 0 1.2 -5 speed 3.0 bob 0.05 sway 0.2 }
            biome { kind tunnel seed 11 cell_size 4.0 corridor_width 2.4 }
        "#;
        let spec = parse_scene(src).unwrap();
        let accel = SceneAccel::compile(&spec);
        let n = spec.frame_count();
        // Frame n-1 should be smoothly close to frame 0, and frame n == frame 0 identically.
        let (l0, _) = render_diagnostic_frame(&spec, &accel, 0, 1);
        let (ln, _) = render_diagnostic_frame(&spec, &accel, n, 1);
        let (l_prev, _) = render_diagnostic_frame(&spec, &accel, n - 1, 1);
        assert_eq!(l0, ln);
        let max_step_diff = l0
            .iter()
            .zip(l_prev.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_step_diff < 0.65, "unexpected wrap jump: {max_step_diff}");
    }

    #[test]
    fn multithreaded_render_matches_single_threaded_bit_identically() {
        let src = r#"
            render { width 128 height 64 fps 30 duration 2 }
            camera { path walk pos 0 1.6 0 target 0 1.4 -5 speed 1.5 }
            biome { kind forest seed 42 density 0.85 }
        "#;
        let spec = parse_scene(src).unwrap();
        let accel = SceneAccel::compile(&spec);
        let (l1, d1) = render_diagnostic_frame(&spec, &accel, 5, 1);
        let (l4, d4) = render_diagnostic_frame(&spec, &accel, 5, 4);
        assert_eq!(
            l1.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            l4.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
        assert_eq!(
            d1.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            d4.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
    }
}
