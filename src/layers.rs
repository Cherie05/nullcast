use std::f32::consts::TAU;

use crate::color::{
    fbm_2d, sample_ramp, season_weights, ColorFrame, ColorStop, MaterialTag, Rgb,
};
use crate::dsl::{AtmospherePalette, ColorPreset, SceneSpec};
use crate::math::{hash2i, hash_to_signed_f32, hash_to_unit_f32, loop_phase, smoothstep};
use crate::post::{apply_bloom_and_haze, PostBuffers, PostParams};

/// Reusable scratch buffers for zero-allocation color frame rendering.
#[derive(Debug, Default)]
pub struct ColorRenderScratch {
    pub frame: ColorFrame,
    pub post: PostBuffers,
}

impl ColorRenderScratch {
    pub fn new(width: u32, height: u32) -> Self {
        let mut post = PostBuffers::default();
        post.ensure_size((width as usize).saturating_mul(height as usize));
        Self {
            frame: ColorFrame::new(width, height),
            post,
        }
    }
}

impl Default for ColorFrame {
    fn default() -> Self {
        Self::new(160, 90)
    }
}

#[derive(Clone, Copy)]
struct SeasonPalette {
    sky_top: Rgb,
    sky_horizon: Rgb,
    sun_core: Rgb,
    sun_halo: Rgb,
    far_ridge: Rgb,
    mid_ridge: Rgb,
    foliage_dark: Rgb,
    foliage_mid: Rgb,
    foliage_rim: Rgb,
    bank_grass: Rgb,
    water_tint: Rgb,
    haze: Rgb,
}

const SUMMER_PAL: SeasonPalette = SeasonPalette {
    sky_top: Rgb::new(0.08, 0.22, 0.56),
    sky_horizon: Rgb::new(0.46, 0.72, 0.92),
    sun_core: Rgb::new(1.85, 1.55, 0.95),
    sun_halo: Rgb::new(1.05, 0.76, 0.38),
    far_ridge: Rgb::new(0.18, 0.30, 0.46),
    mid_ridge: Rgb::new(0.09, 0.20, 0.22),
    foliage_dark: Rgb::new(0.03, 0.14, 0.05),
    foliage_mid: Rgb::new(0.10, 0.42, 0.12),
    foliage_rim: Rgb::new(0.78, 0.95, 0.26),
    bank_grass: Rgb::new(0.12, 0.44, 0.11),
    water_tint: Rgb::new(0.06, 0.26, 0.40),
    haze: Rgb::new(0.36, 0.54, 0.72),
};

const AUTUMN_PAL: SeasonPalette = SeasonPalette {
    sky_top: Rgb::new(0.16, 0.14, 0.36),
    sky_horizon: Rgb::new(0.95, 0.48, 0.18),
    sun_core: Rgb::new(1.95, 1.30, 0.65),
    sun_halo: Rgb::new(1.18, 0.52, 0.18),
    far_ridge: Rgb::new(0.32, 0.20, 0.28),
    mid_ridge: Rgb::new(0.18, 0.10, 0.11),
    foliage_dark: Rgb::new(0.16, 0.04, 0.02),
    foliage_mid: Rgb::new(0.76, 0.22, 0.04),
    foliage_rim: Rgb::new(1.38, 0.72, 0.12),
    bank_grass: Rgb::new(0.42, 0.26, 0.07),
    water_tint: Rgb::new(0.14, 0.12, 0.22),
    haze: Rgb::new(0.68, 0.40, 0.24),
};

const WINTER_PAL: SeasonPalette = SeasonPalette {
    sky_top: Rgb::new(0.06, 0.11, 0.22),
    sky_horizon: Rgb::new(0.55, 0.68, 0.82),
    sun_core: Rgb::new(1.50, 1.62, 1.78),
    sun_halo: Rgb::new(0.78, 0.88, 1.02),
    far_ridge: Rgb::new(0.28, 0.38, 0.50),
    mid_ridge: Rgb::new(0.16, 0.23, 0.32),
    foliage_dark: Rgb::new(0.10, 0.13, 0.18),
    foliage_mid: Rgb::new(0.36, 0.44, 0.52),
    foliage_rim: Rgb::new(0.98, 1.05, 1.15),
    bank_grass: Rgb::new(0.76, 0.84, 0.92),
    water_tint: Rgb::new(0.08, 0.15, 0.25),
    haze: Rgb::new(0.46, 0.56, 0.68),
};

const SPRING_PAL: SeasonPalette = SeasonPalette {
    sky_top: Rgb::new(0.14, 0.24, 0.52),
    sky_horizon: Rgb::new(0.92, 0.68, 0.66),
    sun_core: Rgb::new(1.85, 1.52, 1.18),
    sun_halo: Rgb::new(1.06, 0.72, 0.56),
    far_ridge: Rgb::new(0.28, 0.28, 0.44),
    mid_ridge: Rgb::new(0.14, 0.20, 0.24),
    foliage_dark: Rgb::new(0.05, 0.18, 0.08),
    foliage_mid: Rgb::new(0.30, 0.62, 0.24),
    foliage_rim: Rgb::new(0.96, 0.88, 0.54),
    bank_grass: Rgb::new(0.22, 0.58, 0.20),
    water_tint: Rgb::new(0.10, 0.26, 0.38),
    haze: Rgb::new(0.56, 0.50, 0.58),
};

#[inline]
fn blend_season_pal(w: [f32; 4]) -> SeasonPalette {
    let pals = [SUMMER_PAL, AUTUMN_PAL, WINTER_PAL, SPRING_PAL];
    let combine = |get: fn(&SeasonPalette) -> Rgb| -> Rgb {
        let mut r = 0.0f32;
        let mut g = 0.0f32;
        let mut b = 0.0f32;
        for i in 0..4 {
            let c = get(&pals[i]);
            r += c.r * w[i];
            g += c.g * w[i];
            b += c.b * w[i];
        }
        Rgb::new(r, g, b)
    };
    SeasonPalette {
        sky_top: combine(|p| p.sky_top),
        sky_horizon: combine(|p| p.sky_horizon),
        sun_core: combine(|p| p.sun_core),
        sun_halo: combine(|p| p.sun_halo),
        far_ridge: combine(|p| p.far_ridge),
        mid_ridge: combine(|p| p.mid_ridge),
        foliage_dark: combine(|p| p.foliage_dark),
        foliage_mid: combine(|p| p.foliage_mid),
        foliage_rim: combine(|p| p.foliage_rim),
        bank_grass: combine(|p| p.bank_grass),
        water_tint: combine(|p| p.water_tint),
        haze: combine(|p| p.haze),
    }
}

fn season_weights_for_spec(spec: &SceneSpec, phase: f32) -> [f32; 4] {
    match spec.atmosphere.palette {
        AtmospherePalette::SummerDusk => [1.0, 0.0, 0.0, 0.0],
        AtmospherePalette::WarmAutumn => [0.0, 1.0, 0.0, 0.0],
        AtmospherePalette::WinterFrost => [0.0, 0.0, 1.0, 0.0],
        _ if spec.atmosphere.season_cycle => season_weights(phase),
        _ => [0.25, 0.55, 0.0, 0.20],
    }
}

/// Draw a quadratic Bezier stroke segment onto `ColorFrame` in deterministic index order.
#[allow(clippy::too_many_arguments)]
fn draw_bezier_stroke(
    frame: &mut ColorFrame,
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    r0: f32,
    r1: f32,
    c0: Rgb,
    c1: Rgb,
    tag: MaterialTag,
    steps: usize,
) {
    let w = frame.w as isize;
    let h = frame.h as isize;
    for s in 0..=steps {
        let t = (s as f32) / (steps.max(1) as f32);
        let it = 1.0 - t;
        let cx = it * it * p0.0 + 2.0 * it * t * p1.0 + t * t * p2.0;
        let cy = it * it * p0.1 + 2.0 * it * t * p1.1 + t * t * p2.1;
        let rad = (r0 + (r1 - r0) * t).max(0.45);
        let col = c0.lerp(c1, t);

        let min_x = ((cx - rad - 0.5).floor() as isize).clamp(0, w - 1);
        let max_x = ((cx + rad + 0.5).ceil() as isize).clamp(0, w - 1);
        let min_y = ((cy - rad - 0.5).floor() as isize).clamp(0, h - 1);
        let max_y = ((cy + rad + 0.5).ceil() as isize).clamp(0, h - 1);

        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let dx = (px as f32) + 0.5 - cx;
                let dy = ((py as f32) + 0.5 - cy) * 1.35; // gentle terminal aspect compensation
                let d = (dx * dx + dy * dy).sqrt();
                if d <= rad + 0.45 {
                    let alpha = 1.0 - smoothstep((rad - 0.35).max(0.0), rad + 0.45, d);
                    frame.blend_cell(px as usize, py as usize, col, alpha, tag);
                }
            }
        }
    }
}

/// Planar mirror + sinusoidal ripple pass executed in parallel over lower water rows,
/// borrowing finished upper rows immutably so zero locks or extra buffers are required.
#[allow(clippy::too_many_arguments)]
fn parallel_water_reflection(
    frame: &mut ColorFrame,
    water_y: usize,
    threads: usize,
    phase: f32,
    sun_nx: f32,
    sun_col: Rgb,
    water_tint: Rgb,
    spec_strength: f32,
) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    if water_y == 0 || water_y >= h {
        return;
    }

    let split_idx = water_y * w;
    let (upper_rgb, lower_rgb) = frame.rgb.split_at_mut(split_idx);
    let (upper_tags, lower_tags) = frame.tags.split_at_mut(split_idx);
    let water_rows = h - water_y;
    let workers = threads.clamp(1, water_rows.max(1));
    let chunk_rows = water_rows.div_ceil(workers);
    let wave_phase = TAU * 4.0 * phase;

    let process_strip = |y_rel_start: usize, strip_rgb: &mut [[f32; 3]], strip_tags: &mut [u8]| {
        let rows = strip_rgb.len() / w;
        for lr in 0..rows {
            let y_rel = y_rel_start + lr;
            let depth = ((y_rel as f32) + 0.5) / (water_rows as f32);
            let src_yf = (water_y as f32 - 1.0) - (y_rel as f32) * (water_y as f32 / water_rows as f32) * 0.92;
            let sy = (src_yf.round() as isize).clamp(0, (water_y as isize) - 1) as usize;

            let ripple_freq = 22.0 + depth * 18.0;
            let disp_px = (1.6 + depth * 3.8)
                * ((depth * ripple_freq - wave_phase).sin()
                    + 0.45 * (depth * 41.0 + wave_phase * 2.0).cos());
            let row_tint_k = 0.26 + depth * 0.34;
            let row_off = lr * w;
            let src_row_off = sy * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let shimmer = ((nx * 45.0 - wave_phase).sin() * 0.5 + 0.5) * 0.6;
                let sx = ((x as f32 + disp_px + shimmer).round() as isize).clamp(0, (w as isize) - 1) as usize;
                let refl = Rgb::from_arr(upper_rgb[src_row_off + sx]).scale(0.72);
                let mut col = refl.lerp(water_tint, row_tint_k);
                let mut tag = MaterialTag::Water;

                // Bright shimmering specular column under sun / waterfall axis
                let dx_sun = (nx - sun_nx).abs();
                let glint_band = (0.015 + depth * 0.085).max(0.01);
                if dx_sun < glint_band {
                    let center_falloff = 1.0 - smoothstep(0.0, glint_band, dx_sun);
                    let ripple_gate = ((depth * 56.0 - wave_phase * 2.0).sin() * 0.5 + 0.5)
                        * ((nx * 90.0 + depth * 18.0 + wave_phase).cos() * 0.5 + 0.5);
                    let glint = center_falloff * ripple_gate * spec_strength;
                    if glint > 0.12 {
                        col = col + sun_col.scale(glint);
                        if glint > 0.45 {
                            tag = MaterialTag::Foam;
                        }
                    }
                }

                // Bright thin horizontal shoreline shimmer line cleanly separating bank & lake
                if y_rel == 0 {
                    let rim = 0.30 + 0.25 * (nx * 40.0 + wave_phase).sin().abs();
                    col = col.lerp(Rgb::new(0.82, 0.90, 0.96), rim);
                    tag = MaterialTag::Foam;
                } else if y_rel == 1 && (nx * 32.0 - wave_phase).sin() > 0.6 {
                    col = col.lerp(Rgb::new(0.65, 0.78, 0.88), 0.32);
                }

                // Keep upper sky tag hint subtle; preserve water identity
                let _ = upper_tags[src_row_off + sx];
                strip_rgb[row_off + x] = col.to_arr();
                strip_tags[row_off + x] = tag as u8;
            }
        }
    };

    if workers <= 1 {
        process_strip(0, lower_rgb, lower_tags);
        return;
    }

    let chunk_elems = chunk_rows * w;
    std::thread::scope(|scope| {
        for (chunk_idx, (rgb_chunk, tag_chunk)) in lower_rgb
            .chunks_mut(chunk_elems)
            .zip(lower_tags.chunks_mut(chunk_elems))
            .enumerate()
        {
            let y_rel_start = chunk_idx * chunk_rows;
            scope.spawn(move || process_strip(y_rel_start, rgb_chunk, tag_chunk));
        }
    });
}

fn render_lakeside_seasons(
    spec: &SceneSpec,
    phase: f32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
) {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let water_y = ((h as f32) * spec.atmosphere.water_level)
        .round()
        .clamp(4.0, (h.saturating_sub(4)) as f32) as usize;
    let seed = spec.atmosphere.seed;
    let wind = spec.atmosphere.wind;

    let sw = season_weights_for_spec(spec, phase);
    let pal = blend_season_pal(sw);
    let sun_nx = 0.72 + 0.05 * (TAU * phase).sin();
    let sun_ny = 0.26 + 0.04 * (TAU * phase).cos();

    // Stage 1 (Parallel): Sky, blazing sun, 2 mountain ridges, overhanging fbm canopy, bank ridge
    let upper_len = water_y * w;
    let (upper_rgb, _) = scratch.frame.rgb.split_at_mut(upper_len);
    let (upper_tags, _) = scratch.frame.tags.split_at_mut(upper_len);
    let workers = threads.clamp(1, water_y.max(1));
    let chunk_rows = water_y.div_ceil(workers);
    let sway_phase = TAU * 2.0 * phase;

    let sky_stops = [
        ColorStop::new(0.0, pal.sky_top),
        ColorStop::new(0.68, pal.sky_top.lerp(pal.sky_horizon, 0.52)),
        ColorStop::new(1.0, pal.sky_horizon),
    ];

    let render_upper_strip = |y_start: usize, strip_rgb: &mut [[f32; 3]], strip_tags: &mut [u8]| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = y_start + ly;
            let ny = (y as f32 + 0.5) / (h as f32);
            let sky_t = (ny / spec.atmosphere.water_level.max(0.1)).clamp(0.0, 1.0);
            let base_sky = sample_ramp(&sky_stops, sky_t);
            let row_off = ly * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let mut col = base_sky;
                let mut tag = MaterialTag::Sky;

                // Soft sunlit sky halo + crisp HDR solar disc (> bloom_threshold)
                let dx_s = (nx - sun_nx) * ((w as f32) / (h as f32) * 0.52);
                let dy_s = ny - sun_ny;
                let dist_s = (dx_s * dx_s + dy_s * dy_s).sqrt();
                let halo = (-dist_s * 6.5).exp() * 0.65;
                col = col + pal.sun_halo.scale(halo);
                if dist_s < 0.055 {
                    let disc = 1.0 - smoothstep(0.028, 0.055, dist_s);
                    col = col.lerp(pal.sun_core, disc);
                }

                // Subtle soft drifting cloud wisps in upper sky
                let cloud_n = fbm_2d(nx * 4.5 + phase * 1.0, ny * 8.0, 3, seed ^ 0xA11C);
                if cloud_n > 0.62 && dist_s > 0.06 {
                    let c_alpha = smoothstep(0.62, 0.85, cloud_n) * (1.0 - sky_t * 0.5) * 0.35;
                    col = col.lerp(pal.sun_halo.scale(0.85), c_alpha);
                }

                // Far misty mountain ridge silhouette
                let far_y = 0.45
                    - 0.14 * fbm_2d(nx * 3.1 + 1.2, 0.5, 3, seed ^ 0x101)
                    - 0.05 * ((nx - 0.5) * 2.2).powi(2);
                if ny >= far_y {
                    col = pal.far_ridge.lerp(pal.sky_horizon, 0.25);
                    if sw[2] > 0.2 && ny - far_y < 0.032 {
                        col = col.lerp(Rgb::new(0.88, 0.94, 1.0), sw[2] * 0.65);
                        tag = MaterialTag::Snow;
                    } else {
                        tag = MaterialTag::Stone;
                    }
                }

                // Mid foreground wooded hillside ridge
                let mid_y = 0.52 - 0.09 * fbm_2d(nx * 4.8 + 4.3, 1.7, 3, seed ^ 0x202);
                if ny >= mid_y {
                    let shade = 0.72 + 0.28 * (1.0 - smoothstep(mid_y, spec.atmosphere.water_level, ny));
                    col = pal.mid_ridge.scale(shade);
                    tag = if sw[2] > 0.35 && ny - mid_y < 0.025 {
                        col = col.lerp(Rgb::new(0.86, 0.92, 0.98), sw[2] * 0.80);
                        MaterialTag::Snow
                    } else {
                        MaterialTag::Grass
                    };
                }

                // Overhanging willow canopy cloud on upper-left quadrant catching sunlight rim
                let canopy_sway = wind * 0.015 * sway_phase.sin() * (ny * 2.2);
                let cx = 0.25 + canopy_sway;
                let cy = 0.21;
                let dx_c = (nx - cx) * 1.05;
                let dy_c = (ny - cy) * 1.45;
                let rad_c = (dx_c * dx_c + dy_c * dy_c).sqrt();
                let leaf_noise = fbm_2d((nx - canopy_sway) * 14.0, ny * 16.0, 4, seed ^ 0xF01);
                let canopy_shape = 0.24 + (leaf_noise - 0.5) * 0.16;
                if rad_c < canopy_shape {
                    let sun_facing = ((nx - cx) * 2.8 + (0.28 - ny) * 1.4).clamp(-1.0, 1.0) * 0.5 + 0.5;
                    let rim_boost = smoothstep(0.55, 0.95, sun_facing) * smoothstep(0.10, 0.26, rad_c);
                    let shade_n = fbm_2d(nx * 24.0, ny * 24.0, 2, seed ^ 0xF02);
                    let mut c_leaf = pal.foliage_dark.lerp(pal.foliage_mid, (0.35 + shade_n * 0.65) * sun_facing);
                    c_leaf = c_leaf.lerp(pal.foliage_rim, rim_boost * 0.90);
                    if sw[2] > 0.3 && ny < cy + 0.04 && shade_n > 0.45 {
                        c_leaf = c_leaf.lerp(Rgb::new(0.95, 1.0, 1.08), sw[2] * 0.78);
                        tag = MaterialTag::Snow;
                    } else {
                        tag = MaterialTag::Foliage;
                    }
                    col = c_leaf;
                }

                // Shoreline grass & foreground bank edge right above water_y
                let shore_h = 0.045 + 0.022 * fbm_2d(nx * 14.0, 9.0, 2, seed ^ 0x303);
                if ny >= spec.atmosphere.water_level - shore_h {
                    let blade = ((nx * 70.0 + wind * 0.4 * sway_phase.sin()).sin() * 0.5 + 0.5) * 0.35;
                    col = pal.bank_grass.scale(0.65 + blade);
                    if ny >= spec.atmosphere.water_level - 0.014 {
                        // Crisp dark shoreline anchor for high contrast against bright water rim
                        col = col.scale(0.32);
                    }
                    tag = if sw[2] > 0.45 {
                        MaterialTag::Snow
                    } else {
                        MaterialTag::Grass
                    };
                }

                strip_rgb[row_off + x] = col.to_arr();
                strip_tags[row_off + x] = tag as u8;
            }
        }
    };

    if workers <= 1 {
        render_upper_strip(0, upper_rgb, upper_tags);
    } else {
        let chunk_elems = chunk_rows * w;
        std::thread::scope(|scope| {
            for (ci, (rc, tc)) in upper_rgb
                .chunks_mut(chunk_elems)
                .zip(upper_tags.chunks_mut(chunk_elems))
                .enumerate()
            {
                let y0 = ci * chunk_rows;
                scope.spawn(move || render_upper_strip(y0, rc, tc));
            }
        });
    }

    // Stage 2 (Sequential Fixed-Order Sparse Geometry): Quadratic Bezier weeping willow & pendulum swing
    let wf = w as f32;
    let hf = h as f32;
    let bark_dark = Rgb::new(0.05, 0.035, 0.025);
    let bark_rim = Rgb::new(0.24, 0.16, 0.10).lerp(pal.sun_halo.scale(0.45), 0.35);
    let sway_dx = wind * wf * 0.018 * (TAU * 2.0 * phase).sin();

    // Sweeping weeping willow trunk from left shoreline up into canopy
    draw_bezier_stroke(
        &mut scratch.frame,
        (wf * 0.09, (water_y as f32) + 0.5),
        (wf * 0.14, hf * 0.38),
        (wf * 0.25 + sway_dx * 0.2, hf * 0.22),
        (wf * 0.024).max(1.8),
        (wf * 0.008).max(0.8),
        bark_dark,
        bark_rim,
        MaterialTag::Wood,
        28,
    );
    // Main arching right limb supporting the swing
    draw_bezier_stroke(
        &mut scratch.frame,
        (wf * 0.17, hf * 0.32),
        (wf * 0.28 + sway_dx * 0.25, hf * 0.20),
        (wf * 0.41 + sway_dx * 0.5, hf * 0.25),
        (wf * 0.013).max(1.1),
        (wf * 0.005).max(0.6),
        bark_dark,
        bark_rim,
        MaterialTag::Wood,
        24,
    );
    // Swinging rope pendulum + seat
    let swing_anchor = (wf * 0.36 + sway_dx * 0.3, hf * 0.23);
    let swing_angle = 0.20 * (TAU * 2.0 * phase).sin();
    let rope_len = hf * 0.23;
    let seat_x = swing_anchor.0 + swing_angle.sin() * rope_len;
    let seat_y = swing_anchor.1 + swing_angle.cos() * rope_len;
    draw_bezier_stroke(
        &mut scratch.frame,
        swing_anchor,
        (0.5 * (swing_anchor.0 + seat_x), 0.5 * (swing_anchor.1 + seat_y)),
        (seat_x, seat_y),
        0.55,
        0.55,
        bark_dark,
        bark_rim,
        MaterialTag::Wood,
        14,
    );
    draw_bezier_stroke(
        &mut scratch.frame,
        (seat_x - wf * 0.016, seat_y),
        (seat_x, seat_y + 0.2),
        (seat_x + wf * 0.016, seat_y),
        0.75,
        0.75,
        bark_dark,
        pal.foliage_rim.scale(0.55),
        MaterialTag::Wood,
        6,
    );

    // 7 delicate drooping Bezier willow vines catching sunlit rim highlights
    for i in 0..7usize {
        let frac = (i as f32) / 6.0;
        let rx = wf * (0.12 + frac * 0.29) + sway_dx * (0.3 + 0.5 * frac);
        let ry = hf * (0.19 + 0.05 * ((i as f32) * 1.3).sin().abs());
        let len = hf * (0.14 + 0.09 * hash_to_unit_f32(hash2i(i as i32, 77, seed)));
        let tip_sway = sway_dx * (0.9 + 0.4 * ((i as f32) * 0.9).cos());
        let strand_col = pal.foliage_mid.lerp(pal.foliage_rim, 0.35 + 0.55 * frac);
        draw_bezier_stroke(
            &mut scratch.frame,
            (rx, ry),
            (rx + tip_sway * 0.4, ry + len * 0.55),
            (rx + tip_sway, ry + len),
            0.7,
            0.45,
            pal.foliage_dark.lerp(strand_col, 0.5),
            strand_col,
            MaterialTag::Foliage,
            12,
        );
    }

    // Stage 3 (Parallel): Planar mirror reflection + ripples + solar specular streaks
    parallel_water_reflection(
        &mut scratch.frame,
        water_y,
        threads,
        phase,
        sun_nx,
        pal.sun_core,
        pal.water_tint,
        0.65,
    );

    // Stage 4 (Sequential Fixed-Order Particles): Falling leaves (autumn), snow (winter), fireflies (summer/spring)
    let leaf_intensity = sw[1];
    let snow_intensity = (sw[2] * spec.atmosphere.snow).clamp(0.0, 1.5);
    let firefly_intensity = (sw[0] + sw[3] * 0.6).clamp(0.0, 1.0);

    if leaf_intensity > 0.15 {
        let count = 72usize;
        for i in 0..count {
            let h0 = hash2i(i as i32, 101, seed);
            let h1 = hash2i(i as i32, 202, seed);
            let t0 = hash_to_unit_f32(h0);
            let age = (phase - t0).rem_euclid(1.0);
            let px = (hash_to_unit_f32(h1) + wind * 0.18 * age + 0.03 * (TAU * 3.0 * age + t0 * 6.0).sin())
                .rem_euclid(1.0)
                * wf;
            let py = (age * (hf * 0.92)).clamp(0.0, hf - 1.0);
            let col = Rgb::new(1.35, 0.55, 0.10).lerp(Rgb::new(1.25, 0.24, 0.08), hash_to_unit_f32(h0.rotate_left(7)));
            scratch.frame.blend_cell(
                px as usize,
                py as usize,
                col,
                leaf_intensity.min(1.0) * 0.92,
                MaterialTag::Foliage,
            );
        }
    }

    if snow_intensity > 0.15 {
        let count = 160usize;
        for i in 0..count {
            let h0 = hash2i(i as i32, 303, seed);
            let h1 = hash2i(i as i32, 404, seed);
            let t0 = hash_to_unit_f32(h0);
            let age = (phase - t0).rem_euclid(1.0);
            let px = (hash_to_unit_f32(h1) + wind * 0.14 * age + 0.015 * (TAU * 4.0 * age + (i as f32)).sin())
                .rem_euclid(1.0)
                * wf;
            let py = (age * hf).clamp(0.0, hf - 1.0);
            scratch.frame.blend_cell(
                px as usize,
                py as usize,
                Rgb::new(1.25, 1.32, 1.42),
                (snow_intensity * 0.85).min(1.0),
                MaterialTag::Snow,
            );
        }
    }

    if firefly_intensity > 0.20 && spec.atmosphere.fireflies > 0 {
        let count = spec.atmosphere.fireflies.min(80) as usize;
        for i in 0..count {
            let h0 = hash2i(i as i32, 505, seed);
            let h1 = hash2i(i as i32, 606, seed);
            let bx = 0.06 + hash_to_unit_f32(h0) * 0.88;
            let by = 0.25 + hash_to_unit_f32(h1) * 0.52;
            let px = ((bx + 0.03 * (TAU * phase + (i as f32) * 1.7).sin()) * wf) as isize;
            let py = ((by + 0.03 * (TAU * 2.0 * phase + (i as f32) * 2.3).cos()) * hf) as isize;
            let pulse = (0.35 + 0.65 * ((TAU * 2.0 * phase + (i as f32) * 1.9).sin() * 0.5 + 0.5))
                * firefly_intensity;
            if px >= 0 && px < (w as isize) && py >= 0 && py < (h as isize) {
                scratch.frame.add_cell(
                    px as usize,
                    py as usize,
                    Rgb::new(1.65, 1.32, 0.42).scale(pulse),
                    Some(MaterialTag::Firefly),
                );
            }
        }
    }

    // Stage 5: Dual-radius separable bloom + seasonal haze
    let post = PostParams {
        bloom_threshold: spec.atmosphere.bloom_threshold,
        bloom_strength: spec.atmosphere.bloom_strength,
        tight_radius: 2,
        wide_radius: 7,
        haze_strength: spec.atmosphere.haze_strength,
        haze_color: pal.haze,
    };
    apply_bloom_and_haze(&mut scratch.frame, &mut scratch.post, &post);
}

fn render_weather_waterfall(
    spec: &SceneSpec,
    phase: f32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
) {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let water_y = ((h as f32) * spec.atmosphere.water_level.max(0.54))
        .round()
        .clamp(4.0, (h.saturating_sub(4)) as f32) as usize;
    let seed = spec.atmosphere.seed ^ 0x99A1;
    let wind = spec.atmosphere.wind;
    let rain_amt = spec.atmosphere.rain;

    let sky_top = Rgb::new(0.02, 0.04, 0.09);
    let sky_horizon = Rgb::new(0.08, 0.16, 0.24);
    let moon_nx = 0.76;
    let moon_ny = 0.19;
    let moon_core = Rgb::new(1.45, 1.65, 1.90);
    let moon_halo = Rgb::new(0.28, 0.48, 0.68);
    let cliff_dark = Rgb::new(0.03, 0.05, 0.07);
    let cliff_wet = Rgb::new(0.14, 0.24, 0.30);
    let foam_bright = Rgb::new(1.18, 1.38, 1.50);
    let water_dark = Rgb::new(0.03, 0.11, 0.17);
    let grass_dark = Rgb::new(0.02, 0.10, 0.06);
    let grass_lit = Rgb::new(0.10, 0.34, 0.18);

    // Stage 1 (Parallel): Moonlit sky, canyon cliffs, central animated waterfall chute, swaying grass banks
    let upper_len = water_y * w;
    let (upper_rgb, _) = scratch.frame.rgb.split_at_mut(upper_len);
    let (upper_tags, _) = scratch.frame.tags.split_at_mut(upper_len);
    let workers = threads.clamp(1, water_y.max(1));
    let chunk_rows = water_y.div_ceil(workers);
    let fall_scroll = phase * 18.0; // exact loop repeat on integer noise/sin phases below!
    let wind_wave = TAU * 2.0 * phase;

    let render_upper_strip = |y_start: usize, strip_rgb: &mut [[f32; 3]], strip_tags: &mut [u8]| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = y_start + ly;
            let ny = (y as f32 + 0.5) / (h as f32);
            let sky_t = (ny / spec.atmosphere.water_level.max(0.1)).clamp(0.0, 1.0);
            let base_sky = sky_top.lerp(sky_horizon, sky_t);
            let row_off = ly * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let mut col = base_sky;
                let mut tag = MaterialTag::Sky;

                // Cool moon disc + atmospheric halo
                let dx_m = (nx - moon_nx) * ((w as f32) / (h as f32) * 0.52);
                let dy_m = ny - moon_ny;
                let dist_m = (dx_m * dx_m + dy_m * dy_m).sqrt();
                col = col + moon_halo.scale((-dist_m * 7.5).exp() * 0.72);
                if dist_m < 0.048 {
                    let disc = 1.0 - smoothstep(0.024, 0.048, dist_m);
                    col = col.lerp(moon_core, disc);
                }

                // Flanking stepped canyon cliffs framing central gorge (`nx` outside `[0.38, 0.62]`)
                let gorge_half = 0.11 + 0.04 * (ny * 3.0).sin() + 0.03 * fbm_2d(nx * 6.0, ny * 6.0, 2, seed);
                let dx_center = (nx - 0.5).abs();
                let cliff_top = 0.24 + 0.08 * fbm_2d(nx * 4.2, 2.1, 3, seed ^ 0xC1) + 0.10 * (1.0 - (dx_center * 1.9).min(1.0));
                if ny >= cliff_top && dx_center >= gorge_half {
                    let rock_n = fbm_2d(nx * 16.0, ny * 18.0, 3, seed ^ 0xC2);
                    // Wet cliff specular highlights facing moon/waterfall edge
                    let edge_spec = smoothstep(0.20, gorge_half, dx_center) * rock_n;
                    col = cliff_dark.lerp(cliff_wet, 0.25 * rock_n + 0.85 * edge_spec);
                    tag = MaterialTag::Stone;
                }

                // Central waterfall chute plunging cleanly down center `0.50`
                let chute_half = 0.075 + 0.022 * ny;
                if ny >= 0.25 && dx_center <= chute_half {
                    let stream_v = ((ny * 12.0 - phase * TAU * 6.0).sin() * 0.5 + 0.5)
                        * ((nx * 90.0 + (ny * 8.0 - phase * TAU * 4.0).cos()).sin() * 0.5 + 0.5);
                    let mist_n = fbm_2d(nx * 24.0, (ny * 16.0 - fall_scroll * 0.125).rem_euclid(16.0), 3, seed ^ 0xF1);
                    let edge_fade = 1.0 - smoothstep(chute_half * 0.55, chute_half, dx_center);
                    let intensity = (0.35 + 0.45 * stream_v + 0.45 * mist_n) * (0.45 + 0.55 * edge_fade);
                    col = water_dark.lerp(foam_bright, intensity.clamp(0.0, 1.35));
                    tag = if intensity > 0.65 {
                        MaterialTag::Foam
                    } else {
                        MaterialTag::Water
                    };
                }

                // Plunge foam mist cauldron right above shoreline at waterfall base
                let splash_dx = (nx - 0.5) / 0.16;
                let splash_dy = (ny - (spec.atmosphere.water_level - 0.02)) / 0.065;
                let splash_r = (splash_dx * splash_dx + splash_dy * splash_dy).sqrt();
                if splash_r < 1.0 {
                    let boil = ((nx * 60.0 + phase * TAU * 5.0).sin() * (ny * 45.0 - phase * TAU * 5.0).cos()) * 0.5 + 0.5;
                    let foam_a = (1.0 - smoothstep(0.25, 1.0, splash_r)) * (0.55 + 0.45 * boil);
                    col = col.lerp(foam_bright, foam_a);
                    tag = MaterialTag::Foam;
                }

                // Embankment swaying grass foreground strips flanking plunge pool
                let bank_y = spec.atmosphere.water_level - 0.095 - 0.045 * ((nx - 0.5).abs() * 2.0).min(1.0);
                if ny >= bank_y && dx_center >= 0.14 {
                    let wave = (nx * 18.0 - wind_wave).sin() * wind;
                    let blade_n = ((nx * 85.0 + wave * 2.5).sin() * 0.5 + 0.5) * ((ny * 42.0).cos() * 0.5 + 0.5);
                    if ny >= bank_y + 0.025 || blade_n > 0.48 {
                        let moon_edge = smoothstep(0.55, 0.95, blade_n);
                        col = grass_dark.lerp(grass_lit, moon_edge * 0.85);
                        tag = MaterialTag::Grass;
                    }
                }

                strip_rgb[row_off + x] = col.to_arr();
                strip_tags[row_off + x] = tag as u8;
            }
        }
    };

    if workers <= 1 {
        render_upper_strip(0, upper_rgb, upper_tags);
    } else {
        let chunk_elems = chunk_rows * w;
        std::thread::scope(|scope| {
            for (ci, (rc, tc)) in upper_rgb
                .chunks_mut(chunk_elems)
                .zip(upper_tags.chunks_mut(chunk_elems))
                .enumerate()
            {
                let y0 = ci * chunk_rows;
                scope.spawn(move || render_upper_strip(y0, rc, tc));
            }
        });
    }

    // Stage 2 (Sequential): Swaying individual Bezier foreground grass stalks along dark banks
    let wf = w as f32;
    let hf = h as f32;
    for i in 0..22usize {
        let side = if i % 2 == 0 { 1.0f32 } else { -1.0 };
        let offset_frac = 0.02 + 0.31 * hash_to_unit_f32(hash2i(i as i32, 19, seed));
        let bx = if side > 0.0 {
            wf * offset_frac
        } else {
            wf * (1.0 - offset_frac)
        };
        let by = (water_y as f32) + 0.2;
        let tall = hf * (0.08 + 0.07 * hash_to_unit_f32(hash2i(i as i32, 23, seed)));
        let gust = wind * wf * 0.022 * ((bx * 0.08 - wind_wave).sin() + 0.4 * (wind_wave * 2.0 + (i as f32)).cos());
        draw_bezier_stroke(
            &mut scratch.frame,
            (bx, by),
            (bx + gust * 0.35, by - tall * 0.55),
            (bx + gust, by - tall),
            0.7,
            0.35,
            grass_dark,
            grass_lit,
            MaterialTag::Grass,
            8,
        );
    }

    // Stage 3 (Parallel): Rippling dark reflection pool + moonlight & central foam stream reflection
    parallel_water_reflection(
        &mut scratch.frame,
        water_y,
        threads,
        phase,
        0.50,
        foam_bright,
        water_dark,
        0.78,
    );

    // Stage 4 (Sequential Phase-Looping Particles): Impact ripple rings, diagonal rain, radial fireflies
    // 4a. Expanding elliptical splash ripples on water pool surface
    for i in 0..14usize {
        let h0 = hash2i(i as i32, 701, seed);
        let h1 = hash2i(i as i32, 702, seed);
        let t0 = hash_to_unit_f32(h0);
        let age = (phase - t0).rem_euclid(1.0);
        let rx0 = wf * (0.12 + 0.76 * hash_to_unit_f32(h1));
        let ry0 = (water_y as f32) + ((h - water_y) as f32) * (0.14 + 0.76 * hash_to_unit_f32(h0.rotate_left(9)));
        let rad = 1.2 + age * (wf * 0.055);
        let fade = (1.0 - age) * (0.65 + 0.35 * rain_amt.min(1.0));
        let pts = 20usize;
        for p in 0..pts {
            let a = TAU * (p as f32) / (pts as f32);
            let px = (rx0 + a.cos() * rad * 1.4).round() as isize;
            let py = (ry0 + a.sin() * rad * 0.42).round() as isize;
            if px >= 0 && px < (w as isize) && py >= (water_y as isize) && py < (h as isize) {
                scratch.frame.blend_cell(
                    px as usize,
                    py as usize,
                    foam_bright.scale(0.85),
                    fade * 0.55,
                    MaterialTag::Foam,
                );
            }
        }
    }

    // 4b. Wind-sheared diagonal rain streaks across the night scene
    if rain_amt > 0.05 {
        let count = ((160.0 * rain_amt) as usize).clamp(16, 360);
        for i in 0..count {
            let h0 = hash2i(i as i32, 801, seed);
            let h1 = hash2i(i as i32, 802, seed);
            let t0 = hash_to_unit_f32(h0);
            let age = (phase - t0).rem_euclid(1.0);
            let rx = (hash_to_unit_f32(h1) + wind * 0.22 * age).rem_euclid(1.0) * wf;
            let ry = (age * (hf * 0.96)).clamp(0.0, hf - 1.0);
            scratch.frame.blend_cell(
                rx as usize,
                ry as usize,
                Rgb::new(0.55, 0.75, 0.92),
                (0.45 * rain_amt).min(0.85),
                MaterialTag::Rain,
            );
        }
    }

    // 4c. Glowing amber fireflies with additive radial point lights illuminating nearby grass & banks
    let ff_count = spec.atmosphere.fireflies.min(96) as usize;
    for i in 0..ff_count {
        let h0 = hash2i(i as i32, 901, seed);
        let h1 = hash2i(i as i32, 902, seed);
        let side_bank = if i % 2 == 0 {
            0.05 + 0.28 * hash_to_unit_f32(h0)
        } else {
            0.67 + 0.28 * hash_to_unit_f32(h0)
        };
        let fy0 = 0.34 + 0.50 * hash_to_unit_f32(h1);
        let drift_x = 0.035 * (TAU * phase + hash_to_signed_f32(h0) * TAU).sin();
        let drift_y = 0.035 * (TAU * 2.0 * phase + hash_to_signed_f32(h1) * TAU).cos();
        let fx = (side_bank + drift_x) * wf;
        let fy = (fy0 + drift_y) * hf;
        let pulse = 0.45 + 0.55 * ((TAU * 3.0 * phase + (i as f32) * 1.4).sin() * 0.5 + 0.5);
        let light_col = Rgb::new(1.55, 1.08, 0.28).scale(pulse);

        // Additive radial point-light glow radius ~4.2 cells around each firefly
        let rad = 4.2f32;
        let min_x = ((fx - rad).floor() as isize).clamp(0, (w as isize) - 1);
        let max_x = ((fx + rad).ceil() as isize).clamp(0, (w as isize) - 1);
        let min_y = ((fy - rad).floor() as isize).clamp(0, (h as isize) - 1);
        let max_y = ((fy + rad).ceil() as isize).clamp(0, (h as isize) - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let dx = (px as f32) + 0.5 - fx;
                let dy = ((py as f32) + 0.5 - fy) * 1.4;
                let d = (dx * dx + dy * dy).sqrt();
                if d <= rad {
                    let atten = (1.0 - d / rad).powi(2);
                    let is_core = d < 0.75;
                    scratch.frame.add_cell(
                        px as usize,
                        py as usize,
                        light_col.scale(if is_core { 1.45 } else { 0.32 * atten }),
                        if is_core {
                            Some(MaterialTag::Firefly)
                        } else {
                            None
                        },
                    );
                }
            }
        }
    }

    // Stage 5: Dual-radius bloom & moody moonlight haze
    let post = PostParams {
        bloom_threshold: spec.atmosphere.bloom_threshold.min(0.65),
        bloom_strength: spec.atmosphere.bloom_strength.max(0.65),
        tight_radius: 2,
        wide_radius: 7,
        haze_strength: spec.atmosphere.haze_strength.max(0.16),
        haze_color: Rgb::new(0.05, 0.11, 0.16),
    };
    apply_bloom_and_haze(&mut scratch.frame, &mut scratch.post, &post);
}

/// Deterministically render frame `frame_idx` of a `pipeline color` `.bscene` into `scratch.frame`.
pub fn render_color_frame(
    spec: &SceneSpec,
    frame_idx: u32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
) {
    scratch.frame.resize(spec.render.width, spec.render.height);
    let fc = spec.frame_count().max(1);
    let phase = loop_phase(frame_idx % fc, fc);
    let workers = threads.max(1);

    match spec.scene_preset {
        ColorPreset::LakesideSeasons => render_lakeside_seasons(spec, phase, workers, scratch),
        ColorPreset::WeatherWaterfall => render_weather_waterfall(spec, phase, workers, scratch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::parse_scene;

    #[test]
    fn color_frames_are_bit_identical_between_t1_and_t4_for_both_presets() {
        for preset in ["lakeside_seasons", "weather_waterfall"] {
            let src = format!(
                "pipeline color\nscene_preset {preset}\nrender {{ width 160 height 90 fps 30 duration 2.0 loop true }}\n"
            );
            let spec = parse_scene(&src).unwrap();
            let mut s1 = ColorRenderScratch::new(160, 90);
            let mut s4 = ColorRenderScratch::new(160, 90);

            for frame in [0u32, 17, 45, 60] {
                render_color_frame(&spec, frame, 1, &mut s1);
                render_color_frame(&spec, frame, 4, &mut s4);
                assert_eq!(
                    s1.frame.sha256_srgb_hex(),
                    s4.frame.sha256_srgb_hex(),
                    "{preset} frame {frame} differed between -t 1 and -t 4"
                );
            }
            // Also verify loop frame 0 == frame 60 exact parity!
            render_color_frame(&spec, 0, 2, &mut s1);
            render_color_frame(&spec, 60, 2, &mut s4);
            assert_eq!(
                s1.frame.sha256_srgb_hex(),
                s4.frame.sha256_srgb_hex(),
                "{preset} loop wrap failed"
            );
        }
    }

    #[test]
    fn lakeside_water_reflection_mirrors_upper_horizon() {
        let src = "pipeline color\nscene_preset lakeside_seasons\nrender { width 160 height 90 fps 30 duration 2.0 loop true }\natmosphere { fireflies 0 }\n";
        let spec = parse_scene(src).unwrap();
        let mut s = ColorRenderScratch::new(160, 90);
        render_color_frame(&spec, 0, 2, &mut s);

        let wy = (90.0f32 * spec.atmosphere.water_level).round() as usize;
        // Below horizon should predominantly have Water/Foam material tags and sunlit shimmer contrast
        let water_cells = s.frame.tags[wy * 160..]
            .iter()
            .filter(|&&t| t == MaterialTag::Water as u8 || t == MaterialTag::Foam as u8)
            .count();
        assert!(water_cells > (90 - wy) * 160 / 2);
    }
}
