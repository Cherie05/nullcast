use std::f32::consts::TAU;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::accel::SceneAccel;
use crate::color::{fbm_2d, ColorFrame, MaterialTag, Rgb};
use crate::dsl::{BiomeKind, CameraConfig, CameraPath, SceneSpec, SurfacePattern, TransitionKind};
use crate::layers::for_each_frame_row_strip;
use crate::math::{
    clamp_f32, lerp_f32, loop_cos, loop_phase, loop_sin, smoothstep, CameraBasis, Vec3,
};
use crate::quantize::quantize_tile_reprojected;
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

#[derive(Debug, Clone, Copy)]
pub enum FrameRenderPlan {
    Single(FrameEvalContext),
    Dissolve {
        from: FrameEvalContext,
        to: FrameEvalContext,
        alpha: f32,
    },
}

fn eval_camera_rig(
    cam: &CameraConfig,
    spec: &SceneSpec,
    seconds: f32,
    phase: f32,
    duration_secs: f32,
    looping: bool,
) -> CameraBasis {
    let (origin, target) = match cam.path {
        CameraPath::Static => (cam.pos, cam.target),
        CameraPath::Walk => {
            if looping {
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
                let look_y = (cam.target.y + (cam.pos.y - 1.6)).max(0.4)
                    + 0.3 * cam.bob * (seconds * 2.6).cos();
                (origin, Vec3::new(look_x, look_y, look_z))
            }
        }
        CameraPath::Orbit => {
            let rel_x = cam.pos.x - cam.target.x;
            let rel_z = cam.pos.z - cam.target.z;
            let base_r = cam.radius.max((rel_x * rel_x + rel_z * rel_z).sqrt()).max(1.0);
            let start_angle = rel_x.atan2(rel_z);
            let angle = if looping {
                start_angle + TAU * phase
            } else {
                start_angle + cam.speed * 0.42 * seconds
            };
            let bob_y = if looping {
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
            let z = if looping {
                let cells_per_loop = ((cam.speed * duration_secs) / cell).round().max(1.0);
                cam.pos.z - phase * cells_per_loop * cell
            } else {
                cam.pos.z - cam.speed * seconds
            };
            let sway_x = if looping {
                cam.sway * 0.25 * loop_sin(phase, 1)
            } else {
                cam.sway * 0.25 * (seconds * 1.2).sin()
            };
            let bob_y = if looping {
                cam.bob * loop_cos(phase, 2)
            } else {
                cam.bob * (seconds * 2.4).cos()
            };
            let origin = Vec3::new(cam.pos.x + sway_x, cam.pos.y + bob_y, z);
            let tgt = Vec3::new(cam.target.x + sway_x * 0.35, cam.target.y, z - 6.0);
            (origin, tgt)
        }
    };

    CameraBasis::from_look_at(
        origin,
        target,
        Vec3::Y,
        cam.fov,
        spec.render.width,
        spec.render.height,
    )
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

    let camera = eval_camera_rig(
        &spec.camera,
        spec,
        seconds,
        phase,
        spec.render.duration,
        spec.render.looping,
    );

    FrameEvalContext {
        frame: effective_frame,
        frame_count,
        anim,
        camera,
    }
}

/// Resolve active shot (or deterministic dissolve transition between shots) for `frame`.
pub fn build_frame_plan(spec: &SceneSpec, frame: u32) -> FrameRenderPlan {
    if spec.shots.is_empty() {
        return FrameRenderPlan::Single(build_frame_context(spec, frame));
    }

    let frame_count = spec.frame_count();
    let fps = spec.render.fps as f64;
    let effective_frame = if spec.render.looping {
        frame % frame_count
    } else {
        frame.min(frame_count.saturating_sub(1))
    };
    let global_phase = loop_phase(effective_frame, frame_count);
    let global_seconds = (effective_frame as f32) / (spec.render.fps as f32);
    let anim = AnimTime {
        phase: global_phase,
        seconds: global_seconds,
        looping: spec.render.looping,
    };

    let mut cum_sec = 0.0f64;
    let mut prev_start_f = 0u32;
    let mut start_f = 0u32;
    let mut active_idx = spec.shots.len() - 1;

    for (i, shot) in spec.shots.iter().enumerate() {
        cum_sec += shot.duration as f64;
        let end_f = if i + 1 == spec.shots.len() {
            frame_count
        } else {
            ((cum_sec * fps).round() as u32).clamp(start_f, frame_count)
        };
        if effective_frame < end_f || i + 1 == spec.shots.len() {
            active_idx = i;
            break;
        }
        prev_start_f = start_f;
        start_f = end_f;
    }

    let cur_shot = &spec.shots[active_idx];
    let local_f = effective_frame.saturating_sub(start_f);
    let local_sec = (local_f as f32) / (spec.render.fps as f32);
    let shot_frames = ((cur_shot.duration as f64) * fps).round().max(1.0) as u32;
    let local_phase = loop_phase(local_f, shot_frames);
    let to_cam = eval_camera_rig(
        &cur_shot.camera,
        spec,
        local_sec,
        local_phase,
        cur_shot.duration,
        false,
    );
    let to_ctx = FrameEvalContext {
        frame: effective_frame,
        frame_count,
        anim,
        camera: to_cam,
    };

    if active_idx > 0 && cur_shot.transition == TransitionKind::Dissolve {
        let trans_frames = ((cur_shot.transition_secs as f64) * fps).round() as u32;
        if trans_frames > 0 && local_f < trans_frames {
            let prev_shot = &spec.shots[active_idx - 1];
            let prev_local_f = effective_frame.saturating_sub(prev_start_f);
            let prev_sec = (prev_local_f as f32) / (spec.render.fps as f32);
            let prev_total_f = ((prev_shot.duration as f64) * fps).round().max(1.0) as u32;
            let prev_phase = loop_phase(prev_local_f, prev_total_f);
            let from_cam = eval_camera_rig(
                &prev_shot.camera,
                spec,
                prev_sec,
                prev_phase,
                prev_shot.duration,
                false,
            );
            let from_ctx = FrameEvalContext {
                frame: effective_frame,
                frame_count,
                anim,
                camera: from_cam,
            };
            let alpha = smoothstep(0.0, 1.0, (local_f as f32 + 0.5) / (trans_frames as f32));
            return FrameRenderPlan::Dissolve {
                from: from_ctx,
                to: to_ctx,
                alpha,
            };
        }
    }

    FrameRenderPlan::Single(to_ctx)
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
pub(crate) fn estimate_normal(accel: &SceneAccel, p: Vec3, hit_t: f32, anim: AnimTime) -> Vec3 {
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

/// Render a `64 x rows` strip for a `FrameRenderPlan` (blending luma during dissolves).
#[allow(clippy::too_many_arguments)]
pub fn render_plan_tile_rows(
    spec: &SceneSpec,
    accel: &SceneAccel,
    plan: &FrameRenderPlan,
    tx: usize,
    y0: usize,
    tile_rows: usize,
    scratch: &mut TileScratch,
    blend_scratch: &mut TileScratch,
) {
    match plan {
        FrameRenderPlan::Single(ctx) => {
            render_tile_rows(spec, accel, ctx, tx, y0, tile_rows, scratch);
        }
        FrameRenderPlan::Dissolve { from, to, alpha } => {
            render_tile_rows(spec, accel, from, tx, y0, tile_rows, scratch);
            render_tile_rows(spec, accel, to, tx, y0, tile_rows, blend_scratch);
            let h = spec.render.height as usize;
            let rows = tile_rows.min(h.saturating_sub(y0)).min(TILE_H);
            let count = rows * TILE_W;
            for i in 0..count {
                scratch.luma[i] = lerp_f32(scratch.luma[i], blend_scratch.luma[i], *alpha);
                scratch.depth[i] = lerp_f32(scratch.depth[i], blend_scratch.depth[i], *alpha);
            }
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
type TemporalStrip<'a> = (usize, &'a mut [u64], &'a mut [f32]);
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
    let plan = build_frame_plan(spec, frame);

    let mut luma_out = vec![0.0f32; w * h];
    let mut depth_out = vec![spec.render.max_dist; w * h];

    let workers = threads.max(1).min(tile_rows.max(1));
    if workers <= 1 {
        let mut scratch = TileScratch::default();
        let mut blend_scratch = TileScratch::default();
        for ty in 0..tile_rows {
            let y0 = ty * TILE_H;
            let rows = (h - y0).min(TILE_H);
            for tx in 0..tile_cols {
                render_plan_tile_rows(
                    spec,
                    accel,
                    &plan,
                    tx,
                    y0,
                    rows,
                    &mut scratch,
                    &mut blend_scratch,
                );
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
                    let mut blend_scratch = TileScratch::default();
                    for (ty, l_band, d_band) in chunk.iter_mut() {
                        let y0 = *ty * TILE_H;
                        let rows = (h - y0).min(TILE_H);
                        for tx in 0..tile_cols {
                            render_plan_tile_rows(
                                spec,
                                accel,
                                &plan,
                                tx,
                                y0,
                                rows,
                                &mut scratch,
                                &mut blend_scratch,
                            );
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
    let plan = build_frame_plan(spec, frame);

    let workers = threads.max(1);
    if workers <= 1 {
        let mut scratch = TileScratch::default();
        let mut blend_scratch = TileScratch::default();
        for ty in 0..tile_rows {
            let y0 = ty * TILE_H;
            let rows = (h - y0).min(TILE_H);
            let band_word_start = y0 * stride_words;
            let band_word_end = (y0 + rows) * stride_words;
            let prev_band = &prev_bits[band_word_start..band_word_end];
            let curr_band = &mut curr_bits[band_word_start..band_word_end];

            for tx in 0..tile_cols {
                render_plan_tile_rows(
                    spec,
                    accel,
                    &plan,
                    tx,
                    y0,
                    rows,
                    &mut scratch,
                    &mut blend_scratch,
                );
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
                let mut blend_scratch = TileScratch::default();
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

                    render_plan_tile_rows(
                        spec,
                        accel,
                        &plan,
                        tx,
                        y0,
                        rows,
                        &mut scratch,
                        &mut blend_scratch,
                    );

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

/// Reusable temporal bit-buffer + depth history for 3D motion-reprojected hysteresis.
/// Allocates once per resolution; zero heap allocations inside frame loops.
pub struct TemporalState {
    pub width: u32,
    pub height: u32,
    pub prev_bits: Vec<u64>,
    pub curr_bits: Vec<u64>,
    pub prev_depth: Vec<f32>,
    pub curr_depth: Vec<f32>,
    pub prev_camera: Option<CameraBasis>,
    pub has_prev: bool,
}

impl TemporalState {
    pub fn new(width: u32, height: u32) -> Self {
        let w = width as usize;
        let h = height as usize;
        let words = (w / TILE_W) * h;
        let pixels = w * h;
        Self {
            width,
            height,
            prev_bits: vec![0u64; words],
            curr_bits: vec![0u64; words],
            prev_depth: vec![0.0f32; pixels],
            curr_depth: vec![0.0f32; pixels],
            prev_camera: None,
            has_prev: false,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            let w = width as usize;
            let h = height as usize;
            let words = (w / TILE_W) * h;
            let pixels = w * h;
            self.prev_bits.resize(words, 0);
            self.curr_bits.resize(words, 0);
            self.prev_depth.resize(pixels, 0.0);
            self.curr_depth.resize(pixels, 0.0);
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        self.prev_bits.fill(0);
        self.prev_depth.fill(0.0);
        self.prev_camera = None;
        self.has_prev = false;
    }

    #[inline]
    pub fn advance(&mut self, curr_cam: CameraBasis) {
        std::mem::swap(&mut self.prev_bits, &mut self.curr_bits);
        std::mem::swap(&mut self.prev_depth, &mut self.curr_depth);
        self.prev_camera = Some(curr_cam);
        self.has_prev = true;
    }
}

/// Render and quantize `frame` into `state.curr_bits` & `state.curr_depth` using 3D motion
/// reprojection when enabled (`spec.render.reproject`), without advancing `state` yet so the
/// caller can inspect/encode `(&state.curr_bits, &state.prev_bits)` before calling `state.advance`.
pub fn render_temporal_frame(
    spec: &SceneSpec,
    accel: &SceneAccel,
    frame: u32,
    threads: usize,
    state: &mut TemporalState,
) -> CameraBasis {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let stride_words = w / TILE_W;
    let tile_cols = stride_words;
    let plan = build_frame_plan(spec, frame);
    let curr_cam = match &plan {
        FrameRenderPlan::Single(ctx) => ctx.camera,
        FrameRenderPlan::Dissolve { to, .. } => to.camera,
    };
    let prev_cam_opt = match &plan {
        FrameRenderPlan::Single(_) => state.prev_camera,
        // Disable cross-camera reprojection mid-dissolve to avoid ghosting across shots.
        FrameRenderPlan::Dissolve { .. } => None,
    };

    let workers = threads.max(1);
    let has_prev = state.has_prev;
    let prev_bits = &state.prev_bits[..];
    let prev_depth = &state.prev_depth[..];

    if workers <= 1 {
        let mut scratch = TileScratch::default();
        let mut blend_scratch = TileScratch::default();
        let mut tile_words = [0u64; TILE_H];
        let tile_rows = h.div_ceil(TILE_H);
        for ty in 0..tile_rows {
            let y0 = ty * TILE_H;
            let rows = (h - y0).min(TILE_H);
            for tx in 0..tile_cols {
                render_plan_tile_rows(
                    spec,
                    accel,
                    &plan,
                    tx,
                    y0,
                    rows,
                    &mut scratch,
                    &mut blend_scratch,
                );
                quantize_tile_reprojected(
                    spec,
                    &curr_cam,
                    prev_cam_opt.as_ref(),
                    tx,
                    y0,
                    rows,
                    &scratch.luma,
                    &scratch.depth,
                    prev_bits,
                    prev_depth,
                    &mut tile_words[..rows],
                    has_prev,
                );
                let x0 = tx * TILE_W;
                for ly in 0..rows {
                    let py = y0 + ly;
                    state.curr_bits[py * stride_words + tx] = tile_words[ly];
                    state.curr_depth[py * w + x0..py * w + x0 + TILE_W]
                        .copy_from_slice(&scratch.depth[ly * TILE_W..(ly + 1) * TILE_W]);
                }
            }
        }
        return curr_cam;
    }

    let tile_rows = h.div_ceil(TILE_H);
    let strip_h = if tile_rows < workers * 2 { 4 } else { TILE_H };
    let strip_rows = h.div_ceil(strip_h);
    let eff_workers = workers.min(strip_rows.max(1));

    let bit_strips: Vec<&mut [u64]> = state.curr_bits.chunks_mut(strip_h * stride_words).collect();
    let depth_strips: Vec<&mut [f32]> = state.curr_depth.chunks_mut(strip_h * w).collect();
    let mut strips: Vec<TemporalStrip<'_>> = bit_strips
        .into_iter()
        .zip(depth_strips)
        .enumerate()
        .map(|(sy, (b, d))| (sy, b, d))
        .collect();

    let chunk_size = strips.len().div_ceil(eff_workers);
    let chunks: Vec<&mut [TemporalStrip<'_>]> = strips.chunks_mut(chunk_size).collect();

    std::thread::scope(|s| {
        for chunk in chunks {
            s.spawn(move || {
                let mut scratch = TileScratch::default();
                let mut blend_scratch = TileScratch::default();
                let mut tile_words = [0u64; TILE_H];

                for (sy, c_bits, c_depth) in chunk.iter_mut() {
                    let y0 = *sy * strip_h;
                    let rows = (h - y0).min(strip_h);
                    for tx in 0..tile_cols {
                        render_plan_tile_rows(
                            spec,
                            accel,
                            &plan,
                            tx,
                            y0,
                            rows,
                            &mut scratch,
                            &mut blend_scratch,
                        );
                        quantize_tile_reprojected(
                            spec,
                            &curr_cam,
                            prev_cam_opt.as_ref(),
                            tx,
                            y0,
                            rows,
                            &scratch.luma,
                            &scratch.depth,
                            prev_bits,
                            prev_depth,
                            &mut tile_words[..rows],
                            has_prev,
                        );
                        let x0 = tx * TILE_W;
                        for ly in 0..rows {
                            c_bits[ly * stride_words + tx] = tile_words[ly];
                            c_depth[ly * w + x0..ly * w + x0 + TILE_W]
                                .copy_from_slice(&scratch.depth[ly * TILE_W..(ly + 1) * TILE_W]);
                        }
                    }
                }
            });
        }
    });

    curr_cam
}

#[inline]
pub(crate) fn eval_surface_pattern(pat: SurfacePattern, base: Rgb, p: Vec3) -> Rgb {
    match pat {
        SurfacePattern::Solid => base,
        SurfacePattern::Checker => {
            let cx = (p.x * 1.5).floor() as i32;
            let cz = (p.z * 1.5).floor() as i32;
            let cy = (p.y * 1.5).floor() as i32;
            let k = if ((cx + cy + cz) & 1) == 0 { 1.06 } else { 0.42 };
            base.scale(k)
        }
        SurfacePattern::Fbm => {
            let n = fbm_2d(p.x * 1.25 + p.y * 0.4, p.z * 1.25 - p.y * 0.3, 3, 1337);
            base.scale(0.58 + 0.68 * n)
        }
        SurfacePattern::Grid => {
            let gx = (p.x * 1.5).fract().abs();
            let gz = (p.z * 1.5).fract().abs();
            let line = gx < 0.06 || gx > 0.94 || gz < 0.06 || gz > 0.94;
            if line {
                base.scale(1.45)
            } else {
                base.scale(0.55)
            }
        }
        SurfacePattern::Rings => {
            let r = (p.x * p.x + p.z * p.z).sqrt();
            let w = (r * 4.5 + p.y * 1.2).sin() * 0.5 + 0.5;
            base.scale(0.55 + 0.65 * w)
        }
        SurfacePattern::Marble => {
            let warp = fbm_2d(p.x * 1.4, p.z * 1.4 + p.y * 0.7, 4, 211);
            let vein = ((p.x * 3.2 + p.z * 2.1 + warp * 5.2).sin() * 0.5 + 0.5).powf(4.0);
            base.lerp(base.scale(0.35), vein * 0.7)
        }
        SurfacePattern::Wood => {
            let n = fbm_2d(p.x * 2.2, p.z * 0.4 + p.y * 2.2, 3, 419);
            let r = ((p.x * 6.0 + n * 4.0).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            base.scale(0.58 + 0.55 * r)
        }
        SurfacePattern::Rock => {
            let n = fbm_2d(p.x * 2.6 + p.y * 1.7, p.z * 2.6 - p.y * 1.3, 4, 733);
            base.scale(0.48 + 0.85 * n)
        }
        SurfacePattern::Brick => {
            let row = (p.y * 3.0).floor() as i32;
            let shift = if (row & 1) == 0 { 0.0 } else { 0.5 };
            let u = (p.x * 1.5 + p.z * 1.5 + shift).fract().abs();
            let v = (p.y * 3.0).fract().abs();
            if u < 0.08 || v < 0.12 {
                base.scale(0.45)
            } else {
                let jitter = fbm_2d((p.x + p.z).floor(), row as f32, 2, 97);
                base.scale(0.85 + 0.30 * jitter)
            }
        }
        SurfacePattern::Sand => {
            let ripple = (p.x * 7.5 + fbm_2d(p.x * 1.5, p.z * 1.5, 2, 55) * 3.0).sin() * 0.5 + 0.5;
            base.scale(0.78 + 0.32 * ripple)
        }
        SurfacePattern::Water => {
            let foam = fbm_2d(p.x * 2.8, p.z * 2.8, 3, 881);
            base.lerp(Rgb::new(0.85, 0.94, 1.0), (foam - 0.72).max(0.0) * 1.8)
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_color_sdf_ray(
    spec: &SceneSpec,
    accel: &SceneAccel,
    ctx: &FrameEvalContext,
    px: usize,
    py: usize,
    inv_w: f32,
    inv_h: f32,
    pixel_cone: f32,
    effective_max_dist: f32,
) -> Option<Rgb> {
    let light = &spec.light;
    let u_ndc = 2.0 * ((px as f32 + 0.5) * inv_w) - 1.0;
    let v_ndc = 1.0 - 2.0 * ((py as f32 + 0.5) * inv_h);
    let rd = ctx.camera.ray_dir(u_ndc, v_ndc);

    let (hit_t, _) = sphere_trace(
        accel,
        ctx.camera.origin,
        rd,
        spec.render.max_steps,
        effective_max_dist,
        pixel_cone,
        ctx.anim,
    )?;

    let fog_factor = 1.0 - (-light.fog_density * hit_t).exp();
    if fog_factor > 0.94 {
        return Some(light.fog_color);
    }

    let hit_p = ctx.camera.origin.add(rd.scale(hit_t));
    let mat = accel.eval_color(hit_p, ctx.anim);
    let base = eval_surface_pattern(mat.pattern, mat.color, hit_p);

    let normal = estimate_normal(accel, hit_p, hit_t, ctx.anim);
    let ndotl = normal.dot(light.dir).max(0.0);
    let shadow = if ndotl > 0.01 && fog_factor < 0.80 {
        let shadow_ro = hit_p.add(normal.scale(0.02 + pixel_cone * hit_t * 0.4));
        soft_shadow(accel, shadow_ro, light.dir, light.shadow_softness, ctx.anim)
    } else {
        1.0
    };
    let ao = if fog_factor < 0.82 {
        ambient_occlusion(accel, hit_p, normal, light.ao_strength, ctx.anim)
    } else {
        1.0
    };

    let view_dir = rd.scale(-1.0);
    let half_v = light.dir.add(view_dir).normalize();
    let shininess = 8.0 + (1.0 - mat.roughness.clamp(0.02, 1.0)) * 72.0;
    let spec_term = normal.dot(half_v).max(0.0).powf(shininess)
        * (0.55 - 0.45 * mat.roughness.clamp(0.02, 1.0));
    let sky_fill = 0.5 + 0.5 * normal.y;
    let rim = (1.0 - normal.dot(view_dir).max(0.0)).powi(3);

    let direct_lit = light.color.scale(0.85 * ndotl * shadow);
    let ambient_lit = light.sky_horizon.scale(light.ambient * 0.95 + 0.18 * sky_fill);
    let spec_lit = light.color.scale(spec_term * shadow);
    let rim_lit = light.sky_horizon.scale(0.18 * rim);

    let surface = base * (direct_lit + ambient_lit).scale(ao) + spec_lit + rim_lit + mat.emissive;
    let fogged = surface.lerp(light.fog_color, fog_factor);
    Some(Rgb::new(
        fogged.r.max(0.0),
        fogged.g.max(0.0),
        fogged.b.max(0.0),
    ))
}

#[inline]
fn eval_color_sdf_sky(
    spec: &SceneSpec,
    ctx: &FrameEvalContext,
    px: usize,
    py: usize,
    inv_w: f32,
    inv_h: f32,
) -> Rgb {
    let u_ndc = 2.0 * ((px as f32 + 0.5) * inv_w) - 1.0;
    let v_ndc = 1.0 - 2.0 * ((py as f32 + 0.5) * inv_h);
    let rd = ctx.camera.ray_dir(u_ndc, v_ndc);
    let up = rd.y.clamp(0.0, 1.0);
    spec.light.sky_horizon.lerp(spec.light.sky_top, up.powf(0.65))
}

/// Render a full-color 3D SDF frame deterministically across parallel row strips into `out`.
pub fn render_color_sdf_into(
    spec: &SceneSpec,
    accel: &SceneAccel,
    frame: u32,
    threads: usize,
    bg_transparent: bool,
    opacity: f32,
    out: &mut ColorFrame,
) {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    if w == 0 || h == 0 || opacity <= 0.0 {
        return;
    }
    let inv_w = 1.0 / (w as f32);
    let inv_h = 1.0 / (h as f32);
    let plan = build_frame_plan(spec, frame);
    let effective_max_dist = if spec.light.fog_density > 1e-3 {
        spec.render.max_dist.min(2.55 / spec.light.fog_density).max(6.0)
    } else {
        spec.render.max_dist
    };
    let op = opacity.clamp(0.0, 1.0);

    for_each_frame_row_strip(out, 0, h, threads, |y0, strip_rgb, strip_tags| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let py = y0 + ly;
            let row_off = ly * w;
            for px in 0..w {
                let sampled: Option<Rgb> = match &plan {
                    FrameRenderPlan::Single(ctx) => {
                        let cone = (ctx.camera.tan_half_fov * 2.0 * inv_h).max(1e-4);
                        eval_color_sdf_ray(
                            spec,
                            accel,
                            ctx,
                            px,
                            py,
                            inv_w,
                            inv_h,
                            cone,
                            effective_max_dist,
                        )
                    }
                    FrameRenderPlan::Dissolve { from, to, alpha } => {
                        let c0 = (from.camera.tan_half_fov * 2.0 * inv_h).max(1e-4);
                        let c1 = (to.camera.tan_half_fov * 2.0 * inv_h).max(1e-4);
                        let a = eval_color_sdf_ray(
                            spec,
                            accel,
                            from,
                            px,
                            py,
                            inv_w,
                            inv_h,
                            c0,
                            effective_max_dist,
                        );
                        let b = eval_color_sdf_ray(
                            spec,
                            accel,
                            to,
                            px,
                            py,
                            inv_w,
                            inv_h,
                            c1,
                            effective_max_dist,
                        );
                        match (a, b) {
                            (Some(ca), Some(cb)) => Some(ca.lerp(cb, *alpha)),
                            (Some(ca), None) if !bg_transparent => {
                                Some(ca.lerp(eval_color_sdf_sky(spec, to, px, py, inv_w, inv_h), *alpha))
                            }
                            (None, Some(cb)) if !bg_transparent => Some(
                                eval_color_sdf_sky(spec, from, px, py, inv_w, inv_h).lerp(cb, *alpha),
                            ),
                            (Some(ca), None) => Some(ca.scale(1.0 - *alpha)),
                            (None, Some(cb)) => Some(cb.scale(*alpha)),
                            (None, None) => None,
                        }
                    }
                };

                match sampled {
                    Some(col) => {
                        let dst = Rgb::from_arr(strip_rgb[row_off + px]);
                        let blended = if op >= 0.999 { col } else { dst.lerp(col, op) };
                        strip_rgb[row_off + px] = blended.to_arr();
                        if op >= 0.45 {
                            strip_tags[row_off + px] = if col.max_component() > 1.0 {
                                MaterialTag::Firefly as u8
                            } else {
                                MaterialTag::Solid as u8
                            };
                        }
                    }
                    None if !bg_transparent => {
                        let sky = match &plan {
                            FrameRenderPlan::Single(ctx) => {
                                eval_color_sdf_sky(spec, ctx, px, py, inv_w, inv_h)
                            }
                            FrameRenderPlan::Dissolve { from, to, alpha } => {
                                let sa = eval_color_sdf_sky(spec, from, px, py, inv_w, inv_h);
                                let sb = eval_color_sdf_sky(spec, to, px, py, inv_w, inv_h);
                                sa.lerp(sb, *alpha)
                            }
                        };
                        let dst = Rgb::from_arr(strip_rgb[row_off + px]);
                        strip_rgb[row_off + px] =
                            if op >= 0.999 { sky } else { dst.lerp(sky, op) }.to_arr();
                        if op >= 0.45 {
                            strip_tags[row_off + px] = MaterialTag::Sky as u8;
                        }
                    }
                    None => {}
                }
            }
        }
    });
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

    #[test]
    fn multishot_timeline_dissolve_and_cut_alignment() {
        let src = r#"
            render { width 64 height 32 fps 10 }
            biome { kind monolith seed 5 density 0.5 }
            shot s1 { duration 1.0 camera static pos 0 2 6 target 0 1 0 transition cut }
            shot s2 { duration 1.0 camera orbit pos 0 2 5 target 0 1 0 transition dissolve transition_secs 0.5 }
        "#;
        let spec = parse_scene(src).unwrap();
        assert_eq!(spec.frame_count(), 20);
        // Frame 9 is final frame of shot 1 (Single).
        assert!(matches!(build_frame_plan(&spec, 9), FrameRenderPlan::Single(_)));
        // Frames 10..14 are inside 0.5s (=5 frames @ 10fps) dissolve window.
        assert!(matches!(
            build_frame_plan(&spec, 10),
            FrameRenderPlan::Dissolve { .. }
        ));
        assert!(matches!(
            build_frame_plan(&spec, 14),
            FrameRenderPlan::Dissolve { .. }
        ));
        // Frame 15 settles cleanly into Single shot 2.
        assert!(matches!(
            build_frame_plan(&spec, 15),
            FrameRenderPlan::Single(_)
        ));
    }

    #[test]
    fn temporal_reprojection_deterministic_across_threads() {
        let src = r#"
            render { width 128 height 36 fps 30 duration 1.0 reproject on hysteresis 0.08 }
            camera { path orbit pos 0 2.0 6.0 target 0 1.4 0 fov 54 }
            biome { kind monolith seed 9001 density 0.5 }
            box { pos 0 1.5 0 size 1.5 2.5 1.5 }
        "#;
        let spec = parse_scene(src).unwrap();
        let accel = SceneAccel::compile(&spec);

        let mut st1 = TemporalState::new(128, 36);
        let mut st4 = TemporalState::new(128, 36);
        for f in 0..8u32 {
            let c1 = render_temporal_frame(&spec, &accel, f, 1, &mut st1);
            let c4 = render_temporal_frame(&spec, &accel, f, 4, &mut st4);
            assert_eq!(st1.curr_bits, st4.curr_bits, "frame {f} reprojection mismatch");
            st1.advance(c1);
            st4.advance(c4);
        }
    }

    #[test]
    fn color_sdf_3d_renders_rgb_emissive_and_matches_t1_t4() {
        let src = r##"
            pipeline color
            render { width 160 height 90 fps 30 duration 2 loop true }
            camera { path orbit pos 0 2 5 target 0 0.8 0 fov 55 radius 4.2 }
            light { dir 0.5 0.8 -0.3 sky_top "#050b1f" sky_horizon "#1f345c" fog_color "#101c34" }
            plane { y 0 color "#182438" pattern grid roughness 0.25 }
            sphere { pos -0.9 1.0 0 radius 0.75 color "#ff3366" roughness 0.15 }
            box { pos 0.9 1.0 0 size 1.1 1.1 1.1 round 0.1 color "#00e5ff" emissive 0.2 1.2 1.6 }
        "##;
        let spec = parse_scene(src).unwrap();
        let accel = SceneAccel::compile(&spec);
        let mut f1 = ColorFrame::new(160, 90);
        let mut f4 = ColorFrame::new(160, 90);
        render_color_sdf_into(&spec, &accel, 12, 1, false, 1.0, &mut f1);
        render_color_sdf_into(&spec, &accel, 12, 4, false, 1.0, &mut f4);
        assert_eq!(f1.sha256_srgb_hex(), f4.sha256_srgb_hex());
        let has_vivid = f1
            .rgb
            .iter()
            .any(|c| (c[0] - c[2]).abs() > 0.25 || c[1] > 1.0);
        assert!(has_vivid, "expected saturated RGB + HDR emissive 3D pixels");
    }
}
