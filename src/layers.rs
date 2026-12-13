use std::f32::consts::{PI, TAU};

use crate::accel::SceneAccel;
use crate::color::{
    fbm_2d, sample_ramp, season_weights, BlendMode, BlitOpts, ColorFrame, ColorStop, MaterialTag,
    Rgb, SpriteImage,
};
use crate::dsl::{
    AtmospherePalette, BiomeKind, ColorPreset, GroundLayer, LayerParticleKind, LayerSpec,
    ParticlesLayer, PatternKind, PatternLayer, RidgeLayer, SceneSpec, Shape2dKind, Shape2dLayer,
    SkyLayer,
};
use crate::math::{hash2i, hash_to_signed_f32, hash_to_unit_f32, loop_phase, smoothstep};
use crate::post::{apply_bloom_and_haze, PostBuffers, PostParams};
use crate::render::render_color_sdf_into;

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
fn parallel_water_reflection_ex(
    frame: &mut ColorFrame,
    water_y: usize,
    threads: usize,
    phase: f32,
    sun_nx: f32,
    sun_col: Rgb,
    water_tint: Rgb,
    spec_strength: f32,
    darken: f32,
    ripple_scale: f32,
    ripple_freq: f32,
    speed_cycles: f32,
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
    let cyc = speed_cycles.round().max(1.0);
    let wave_phase = TAU * 2.0 * cyc * phase;

    let process_strip = |y_rel_start: usize, strip_rgb: &mut [[f32; 3]], strip_tags: &mut [u8]| {
        let rows = strip_rgb.len() / w;
        for lr in 0..rows {
            let y_rel = y_rel_start + lr;
            let depth = ((y_rel as f32) + 0.5) / (water_rows as f32);
            let src_yf = (water_y as f32 - 1.0)
                - (y_rel as f32) * (water_y as f32 / water_rows as f32) * 0.92;
            let sy = (src_yf.round() as isize).clamp(0, (water_y as isize) - 1) as usize;

            let freq = ripple_freq + depth * 18.0;
            let disp_px = (1.6 + depth * 3.8)
                * ripple_scale
                * ((depth * freq - wave_phase).sin()
                    + 0.45 * (depth * 41.0 + wave_phase * 2.0).cos());
            let row_tint_k = 0.26 + depth * 0.34;
            let row_off = lr * w;
            let src_row_off = sy * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let shimmer = ((nx * 45.0 - wave_phase).sin() * 0.5 + 0.5) * 0.6 * ripple_scale;
                let sx = ((x as f32 + disp_px + shimmer).round() as isize)
                    .clamp(0, (w as isize) - 1) as usize;
                let refl = Rgb::from_arr(upper_rgb[src_row_off + sx]).scale(darken);
                let mut col = refl.lerp(water_tint, row_tint_k);
                let mut tag = MaterialTag::Water;

                let dx_sun = (nx - sun_nx).abs();
                let glint_band = (0.014 + depth * 0.075).max(0.01);
                if dx_sun < glint_band {
                    let center_falloff = 1.0 - smoothstep(0.0, glint_band, dx_sun);
                    let ripple_gate = ((depth * 110.0 - wave_phase * 2.0).sin() * 0.5 + 0.5)
                        * ((nx * 90.0 + depth * 18.0 + wave_phase).cos() * 0.5 + 0.5);
                    let glint = center_falloff * ripple_gate * spec_strength;
                    if glint > 0.22 {
                        col = col + sun_col.scale(glint * 0.82);
                        if glint > 0.50 {
                            tag = MaterialTag::Foam;
                        }
                    }
                }

                if y_rel == 0 {
                    let rim = 0.30 + 0.25 * (nx * 40.0 + wave_phase).sin().abs();
                    col = col.lerp(Rgb::new(0.82, 0.90, 0.96), rim);
                    tag = MaterialTag::Foam;
                } else if y_rel == 1 && (nx * 32.0 - wave_phase).sin() > 0.6 {
                    col = col.lerp(Rgb::new(0.65, 0.78, 0.88), 0.32);
                }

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
    parallel_water_reflection_ex(
        frame,
        water_y,
        threads,
        phase,
        sun_nx,
        sun_col,
        water_tint,
        spec_strength,
        0.72,
        1.0,
        22.0,
        2.0,
    );
}

fn tree_sway_cx(ny: f32, phase: f32, wind: f32) -> f32 {
    let hf_tree = ((0.685 - ny) / 0.555).clamp(0.0, 1.0);
    0.50 + wind * 0.0045 * (TAU * phase).sin() * hf_tree * hf_tree
}

#[inline]
fn tree_tier_half_width(tier: usize, lt: f32) -> f32 {
    let base = 0.044 + (tier as f32) * 0.036;
    base * (0.28 + 0.72 * lt.max(0.0).powf(0.86))
}

#[inline]
fn tree_envelope_hw(ny: f32) -> f32 {
    let mut best = 0.012f32;
    for tier in 0..6usize {
        let t_top = 0.130 + (tier as f32) * 0.075;
        let t_bot = 0.224 + (tier as f32) * 0.092;
        if ny >= t_top && ny <= t_bot {
            let lt = ((ny - t_top) / (t_bot - t_top)).clamp(0.0, 1.0);
            best = best.max(tree_tier_half_width(tier, lt));
        }
    }
    best
}

/// Exact distance from center `(dx, dy)` in isotropic screen units to a 5-pointed star boundary.
/// Returns normalized radial ratio `< 1.0` inside the star (`outer_r` is outer tip radius).
#[inline]
fn star5_dist_ratio(dx: f32, dy: f32, outer_r: f32, inner_ratio: f32) -> f32 {
    let r = (dx * dx + dy * dy).sqrt();
    if r <= 1e-6 || outer_r <= 1e-6 {
        return 0.0;
    }
    let sector = TAU / 5.0;
    let half_s = sector * 0.5;
    let mut a = dx.atan2(-dy).rem_euclid(sector);
    if a > half_s {
        a = sector - a;
    }
    // Line segment from outer vertex `(0, outer_r)` to valley `(inner_r * sin(half_s), inner_r * cos(half_s))`
    let inner_r = outer_r * inner_ratio;
    let vx = inner_r * half_s.sin();
    let vy = inner_r * half_s.cos();
    let ex = vx;
    let ey = vy - outer_r;
    // Ray direction from origin: `(sin(a), cos(a))`
    let rx = a.sin();
    let ry = a.cos();
    let denom = rx * ey - ry * ex;
    let bound_r = if denom.abs() > 1e-6 {
        (-outer_r * ex / denom).max(inner_r * 0.5)
    } else {
        outer_r
    };
    r / bound_r
}

/// Paint a crisp radial ornament or flare dot scaled cleanly in visual coordinates.
#[allow(clippy::too_many_arguments)]
fn draw_visual_disc(
    frame: &mut ColorFrame,
    cx_n: f32,
    cy_n: f32,
    rad_v: f32,
    visual_aspect: f32,
    col: Rgb,
    tag: Option<MaterialTag>,
    additive: bool,
) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let wf = w as f32;
    let hf = h as f32;
    let rx_cells = (rad_v / visual_aspect.max(0.25)) * wf;
    let ry_cells = rad_v * hf;

    let min_x = ((cx_n * wf - rx_cells - 1.0).floor() as isize).clamp(0, (w as isize) - 1);
    let max_x = ((cx_n * wf + rx_cells + 1.0).ceil() as isize).clamp(0, (w as isize) - 1);
    let min_y = ((cy_n * hf - ry_cells - 1.0).floor() as isize).clamp(0, (h as isize) - 1);
    let max_y = ((cy_n * hf + ry_cells + 1.0).ceil() as isize).clamp(0, (h as isize) - 1);

    for py in min_y..=max_y {
        let ny = ((py as f32) + 0.5) / hf;
        let dy = ny - cy_n;
        for px in min_x..=max_x {
            let nx = ((px as f32) + 0.5) / wf;
            let dx = (nx - cx_n) * visual_aspect;
            let d = (dx * dx + dy * dy).sqrt();
            if d <= rad_v {
                let k = (1.0 - d / rad_v).clamp(0.0, 1.0);
                if additive {
                    let is_core = d < rad_v * 0.24;
                    let w_k = if is_core { 1.35 } else { k * k * 0.42 };
                    frame.add_cell(
                        px as usize,
                        py as usize,
                        col.scale(w_k),
                        if is_core { tag } else { None },
                    );
                } else {
                    let alpha = smoothstep(rad_v, rad_v * 0.35, d);
                    frame.blend_cell(
                        px as usize,
                        py as usize,
                        col,
                        alpha,
                        tag.unwrap_or(MaterialTag::Solid),
                    );
                }
            }
        }
    }
}

/// Draw a shaded rectangular gift box with satin cross-ribbon in normalized screen coords.
#[allow(clippy::too_many_arguments)]
fn draw_gift_box(
    frame: &mut ColorFrame,
    cx_n: f32,
    bottom_ny: f32,
    width_n: f32,
    height_n: f32,
    box_col: Rgb,
    ribbon_col: Rgb,
    shadow_tint: Rgb,
) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let wf = w as f32;
    let hf = h as f32;
    let x0_n = cx_n - width_n * 0.5;
    let x1_n = cx_n + width_n * 0.5;
    let y0_n = bottom_ny - height_n;

    let min_x = ((x0_n * wf).floor() as isize).clamp(0, (w as isize) - 1);
    let max_x = ((x1_n * wf).floor() as isize).clamp(0, (w as isize) - 1);
    let min_y = ((y0_n * hf).floor() as isize).clamp(0, (h as isize) - 1);
    let max_y = ((bottom_ny * hf).floor() as isize).clamp(0, (h as isize) - 1);

    for py in min_y..=max_y {
        let ny = ((py as f32) + 0.5) / hf;
        let v = ((ny - y0_n) / height_n.max(1e-4)).clamp(0.0, 1.0);
        for px in min_x..=max_x {
            let nx = ((px as f32) + 0.5) / wf;
            let u = ((nx - x0_n) / width_n.max(1e-4)).clamp(0.0, 1.0);
            let is_v_rib = (u - 0.5).abs() < 0.14;
            let is_h_rib = (v - 0.38).abs() < 0.13;
            let is_lid = v < 0.22;
            let shade = if is_lid {
                1.08 - u * 0.18
            } else {
                0.70 + (1.0 - v) * 0.22 + (1.0 - u) * 0.15
            };
            let base = if is_v_rib || is_h_rib {
                ribbon_col.scale(shade * 1.15)
            } else {
                box_col.scale(shade).lerp(shadow_tint, v * 0.18)
            };
            frame.set_cell(px as usize, py as usize, base, MaterialTag::Solid);
        }
    }

    // Delicate ribbon loops & center knot above box lid
    let bow_y = ((y0_n - height_n * 0.14) * hf).floor() as isize;
    let cx_px = (cx_n * wf).round() as isize;
    let bow_dx = ((width_n * 0.22 * wf).round() as isize).max(1);
    for by in (bow_y.clamp(0, (h as isize) - 1))..=(min_y) {
        for bx in (cx_px - bow_dx).max(0)..=(cx_px + bow_dx).min((w as isize) - 1) {
            let rel = ((bx - cx_px).abs() as f32) / (bow_dx as f32);
            if rel > 0.28 || by == min_y {
                frame.set_cell(
                    bx as usize,
                    by as usize,
                    ribbon_col.scale(1.22),
                    MaterialTag::Solid,
                );
            }
        }
    }
    // Crisp dark contact shadow right under gift box base on white snow
    if (max_y + 1) < (h as isize) {
        let sy = (max_y + 1) as usize;
        for px in min_x..=max_x {
            frame.blend_cell(px as usize, sy, shadow_tint.scale(0.35), 0.55, MaterialTag::Snow);
        }
    }
}

fn render_christmas_tree(
    spec: &SceneSpec,
    phase: f32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
) {
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    let wf = w as f32;
    let hf = h as f32;
    // Detect half-aspect monospace terminal grids (e.g., 160x45) vs square-pixel buffers (160x90, 1280x720).
    let visual_aspect = if w > h.saturating_mul(2) {
        (wf * 0.5) / hf.max(1.0)
    } else {
        wf / hf.max(1.0)
    };
    let water_level = spec.atmosphere.water_level.clamp(0.68, 0.85);
    let water_y = ((hf * water_level).round() as usize).clamp(4, h.saturating_sub(4));
    let seed = spec.atmosphere.seed ^ 0x1225;
    let wind = spec.atmosphere.wind;
    let snow_amt = spec.atmosphere.snow.max(0.25);

    let sky_top = Rgb::new(0.010, 0.020, 0.058);
    let sky_mid = Rgb::new(0.024, 0.058, 0.140);
    let sky_horizon = Rgb::new(0.068, 0.155, 0.275);
    let aurora_green = Rgb::new(0.06, 0.72, 0.48);
    let aurora_violet = Rgb::new(0.26, 0.22, 0.68);
    let star_ny = 0.112;
    let star_pulse = 0.86 + 0.24 * (TAU * 2.0 * phase).sin();
    let star_core_col = Rgb::new(2.20, 1.70, 0.52).scale(star_pulse);
    let moon_nx = 0.16;
    let moon_ny = 0.17;
    let moon_core = Rgb::new(1.38, 1.56, 1.84);
    let moon_halo = Rgb::new(0.22, 0.42, 0.72);

    let needle_deep = Rgb::new(0.002, 0.018, 0.009);
    let needle_mid = Rgb::new(0.014, 0.145, 0.052);
    let needle_lit = Rgb::new(0.068, 0.30, 0.115);
    let snow_bright = Rgb::new(0.62, 0.76, 0.94);
    let snow_shadow = Rgb::new(0.14, 0.24, 0.40);

    // Stage 1 (Parallel): Night sky, aurora curtains, moon, star topper silhouette, distant ridges, pine bough tiers, snow bank
    let upper_len = water_y * w;
    let (upper_rgb, _) = scratch.frame.rgb.split_at_mut(upper_len);
    let (upper_tags, _) = scratch.frame.tags.split_at_mut(upper_len);
    let workers = threads.clamp(1, water_y.max(1));
    let chunk_rows = water_y.div_ceil(workers);
    let aurora_wave = TAU * phase;

    let sky_stops = [
        ColorStop::new(0.0, sky_top),
        ColorStop::new(0.55, sky_mid),
        ColorStop::new(1.0, sky_horizon),
    ];

    let render_upper_strip = |y_start: usize, strip_rgb: &mut [[f32; 3]], strip_tags: &mut [u8]| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = y_start + ly;
            let ny = (y as f32 + 0.5) / hf;
            let sky_t = (ny / water_level).clamp(0.0, 1.0);
            let base_sky = sample_ramp(&sky_stops, sky_t);
            let row_off = ly * w;

            // Sway center for tree at this row
            let tcx = tree_sway_cx(ny, phase, wind);

            for x in 0..w {
                let nx = (x as f32 + 0.5) / wf;
                let mut col = base_sky;
                let mut tag = MaterialTag::Sky;

                // Northern aurora ribbons undulating gently across upper winter sky
                if ny < 0.56 {
                    let ribbon_y = 0.21
                        + 0.06 * (nx * 4.2 + aurora_wave).sin()
                        + 0.04 * (nx * 9.0 - aurora_wave).cos();
                    let band = (-(ny - ribbon_y).abs() * 14.0).exp();
                    let curtain = 0.5
                        + 0.5
                            * (nx * 20.0
                                + 3.0 * fbm_2d(nx * 5.0, ny * 4.0, 2, seed ^ 0xA01)
                                + aurora_wave)
                                .sin();
                    let height_fade = smoothstep(0.02, 0.16, ny) * (1.0 - smoothstep(0.32, 0.56, ny));
                    let a_strength = band * (0.35 + 0.65 * curtain) * height_fade * 0.52;
                    let a_col = aurora_green.lerp(aurora_violet, smoothstep(0.15, 0.42, ny));
                    col = col + a_col.scale(a_strength);
                    if a_strength > 0.16 && (x + y).is_multiple_of(2) {
                        tag = MaterialTag::Water;
                    }
                }

                // Crescent winter moon + soft cool halo on upper left
                let mdx = (nx - moon_nx) * visual_aspect;
                let mdy = ny - moon_ny;
                let md = (mdx * mdx + mdy * mdy).sqrt();
                col = col + moon_halo.scale((-md * 5.5).exp() * 0.55);
                if md < 0.046 {
                    let disc = 1.0 - smoothstep(0.032, 0.046, md);
                    // Subtle shadowed upper-right circle creates crisp winter crescent
                    let c_dx = mdx - 0.017;
                    let c_dy = mdy + 0.008;
                    let cd = (c_dx * c_dx + c_dy * c_dy).sqrt();
                    let crescent = smoothstep(0.028, 0.040, cd);
                    col = col.lerp(moon_core, disc * crescent * 0.94);
                }

                // Soft warm celestial glow halo behind hero tree & topper
                let hdx = (nx - tcx) * visual_aspect;
                let hdy = (ny - 0.42) * 0.82;
                let hd = (hdx * hdx + hdy * hdy).sqrt();
                col = col + Rgb::new(0.24, 0.16, 0.06).scale((-hd * 3.8).exp() * 0.45);

                // Distant snowy alpine mountain silhouette (soft frost rim, zero hard stripe)
                let far_y = 0.585
                    - 0.105 * fbm_2d(nx * 3.4 + 0.9, 1.3, 3, seed ^ 0x110)
                    - 0.075 * ((nx - 0.5).abs() * 1.35).min(1.0);
                if ny >= far_y {
                    let depth = ny - far_y;
                    let shade = smoothstep(0.0, 0.14, depth);
                    let frost_n = fbm_2d(nx * 14.0, ny * 18.0, 2, seed ^ 0x115);
                    col = Rgb::new(0.038, 0.078, 0.145).lerp(Rgb::new(0.014, 0.030, 0.068), shade);
                    let crest = (1.0 - smoothstep(0.0, 0.026, depth)) * smoothstep(0.35, 0.78, frost_n);
                    if crest > 0.02 {
                        col = col.lerp(Rgb::new(0.42, 0.58, 0.80), crest * 0.65);
                        tag = MaterialTag::Snow;
                    } else {
                        tag = MaterialTag::Stone;
                    }
                }

                // Flanking irregular dark evergreen treeline along left & right horizon (organic clusters, no outline rim)
                if (nx - 0.5).abs() > 0.10 {
                    let gx = nx * 28.0;
                    let cell = gx.floor() as i32;
                    let lx = (gx - (cell as f32)) - 0.5;
                    let h_t = 0.022 + 0.058 * hash_to_unit_f32(hash2i(cell, 55, seed));
                    let jx = 0.24 * hash_to_signed_f32(hash2i(cell, 56, seed));
                    let half_c = 0.38 + 0.18 * hash_to_unit_f32(hash2i(cell, 57, seed));
                    let tree_prof = (1.0 - ((lx - jx).abs() / half_c)).clamp(0.0, 1.0);
                    let bough_n = fbm_2d(nx * 52.0, ny * 48.0, 3, seed ^ 0x224);
                    let tier_notch = 0.78 + 0.22 * bough_n;
                    let mid_pine_y = 0.675 - h_t * tree_prof.powf(0.75) * tier_notch;
                    if ny >= mid_pine_y {
                        col = Rgb::new(0.008, 0.022, 0.036).lerp(Rgb::new(0.014, 0.038, 0.054), bough_n * 0.5);
                        tag = MaterialTag::Foliage;
                    }
                }

                // Snowy foreground bank clearing (`ny` from `~0.665` down to `water_level`)
                let bank_y = water_level - 0.082 - 0.016 * (nx * 8.0).sin();
                if ny >= bank_y {
                    let undulate = 0.5 + 0.5 * fbm_2d(nx * 10.0, ny * 18.0, 2, seed ^ 0x330);
                    let warm_bounce = (-(nx - 0.5).abs() * 5.2).exp() * 0.58;
                    let snow_base = snow_shadow.lerp(snow_bright, 0.38 + 0.52 * undulate);
                    let mut bank_col = snow_base + Rgb::new(0.45, 0.28, 0.09).scale(warm_bounce);
                    // Smooth dusk/ice taper cleanly toward frozen lake edge (eliminates hard shoreline bar)
                    let edge_t = smoothstep(water_level - 0.028, water_level, ny);
                    bank_col = bank_col.lerp(Rgb::new(0.035, 0.085, 0.175), edge_t * 0.90);
                    col = bank_col;
                    tag = if undulate > 0.72 && edge_t < 0.35 {
                        MaterialTag::Snow
                    } else {
                        MaterialTag::Solid
                    };
                }

                // Cedar tree trunk beneath lower pine bough (x centered at swaying tcx)
                let trunk_hw = 0.022 + 0.010 * ((ny - 0.62) / 0.085).clamp(0.0, 1.0);
                if (0.62..=0.705).contains(&ny) && (nx - tcx).abs() <= trunk_hw {
                    let bark_u = (nx - tcx) / trunk_hw;
                    let grain = fbm_2d(nx * 45.0, ny * 24.0, 2, seed ^ 0x440);
                    let warm_rim = (1.0 - bark_u.abs()) * 0.5 + 0.5;
                    col = Rgb::new(0.05, 0.028, 0.014)
                        .lerp(Rgb::new(0.18, 0.10, 0.05), grain * warm_rim);
                    tag = MaterialTag::Wood;
                }

                // Hero 6-tier architectural evergreen Christmas tree (`ny` in `0.130..=0.688`)
                if (0.128..=0.688).contains(&ny) {
                    let mut hit_tier: Option<(usize, f32, f32, f32)> = None;
                    for tier in 0..6usize {
                        let t_top = 0.130 + (tier as f32) * 0.075;
                        let t_bot = 0.224 + (tier as f32) * 0.092;
                        if ny < t_top || ny > t_bot {
                            continue;
                        }
                        let lt = ((ny - t_top) / (t_bot - t_top)).clamp(0.0, 1.0);
                        let dx = nx - tcx;
                        let dx_abs = dx.abs();
                        let max_hw = tree_tier_half_width(tier, lt);
                        let needle_n = fbm_2d(nx * 34.0, ny * 34.0, 3, seed ^ 0x550);
                        let edge_hw = max_hw * (0.93 + 0.14 * (needle_n - 0.5));
                        if dx_abs <= edge_hw {
                            let u = (dx_abs / edge_hw.max(1e-4)).clamp(0.0, 1.0);
                            // Scalloped curved bough tips at bottom of each tier
                            let bough_wave = (u * (4.0 + (tier as f32) * 0.7) * PI).cos().abs();
                            let drop_cut = 1.0 - 0.11 * (1.0 - bough_wave) * (0.4 + 0.6 * needle_n);
                            if lt <= drop_cut {
                                hit_tier = Some((tier, lt, dx_abs / edge_hw.max(1e-4), needle_n));
                            }
                        }
                    }

                    if let Some((tier, lt, u, needle_n)) = hit_tier {
                        let tier_shadow = smoothstep(0.0, 0.38, lt);
                        let fine_n = fbm_2d(nx * 68.0, ny * 68.0, 2, seed ^ 0x557);
                        let needle_tex =
                            ((nx - tcx).abs() * 88.0 - ny * 46.0).sin() * 0.5 + 0.5;
                        let light_radial = (-(u * u) * 1.8).exp();
                        let side_moon = if nx < tcx { 0.22 * u } else { 0.0 };
                        let mut p_col = needle_deep.lerp(
                            needle_mid,
                            (0.18 + 0.58 * tier_shadow + 0.24 * needle_n)
                                * (0.50 + 0.30 * needle_tex + 0.20 * fine_n),
                        );
                        p_col = p_col.lerp(needle_lit, light_radial * 0.34 + side_moon);
                        // Warm inner glow & golden tree core warmth
                        p_col = p_col
                            + Rgb::new(0.10, 0.055, 0.012)
                                .scale(light_radial * (0.4 + 0.6 * (tier as f32 / 5.0)));

                        // Frost & light snow clinging cleanly to upper/outer branch tips
                        let is_snow_tip = u > 0.68 && lt > 0.55 && needle_n > 0.48;
                        if is_snow_tip {
                            let snow_k =
                                smoothstep(0.68, 0.96, u) * smoothstep(0.48, 0.74, needle_n);
                            p_col = p_col.lerp(snow_bright.scale(0.95), snow_k * 0.80);
                            tag = if snow_k > 0.45 {
                                MaterialTag::Snow
                            } else {
                                MaterialTag::Grass
                            };
                        } else {
                            // Grass tag renders authentic conifer needles `/ \ | ;` in `--mode ascii-rgb`,
                            // mixed with Foliage `* #` near warm core needles.
                            tag = if light_radial > 0.52 || needle_tex > 0.65 {
                                MaterialTag::Foliage
                            } else {
                                MaterialTag::Grass
                            };
                        }
                        col = p_col;
                    }
                }

                // Radiant 5-pointed star topper + smooth zero-cut halo + cross flare (`(s_cx, star_ny)`)
                let s_cx = tree_sway_cx(star_ny, phase, wind);
                let sdx = (nx - s_cx) * visual_aspect;
                let sdy = ny - star_ny;
                let star_d = (sdx * sdx + sdy * sdy).sqrt();
                if star_d < 0.17 {
                    let edge_fade = 1.0 - smoothstep(0.03, 0.17, star_d);
                    let halo = (-star_d * 20.0).exp() * 0.78 * edge_fade * star_pulse;
                    // Thin crisp cross + diagonal flare beams fading cleanly to 0
                    let beam_h = (-sdy.abs() * 150.0).exp() * (-sdx.abs() * 20.0).exp();
                    let beam_v = (-sdx.abs() * 150.0).exp() * (-sdy.abs() * 20.0).exp();
                    let flare = (beam_h + beam_v) * 0.85 * edge_fade * star_pulse;
                    col = col + Rgb::new(1.30, 0.90, 0.24).scale(halo + flare);

                    let ratio = star5_dist_ratio(sdx, sdy, 0.036, 0.42);
                    if ratio <= 1.05 {
                        let edge = 1.0 - smoothstep(0.84, 1.05, ratio);
                        let center = 1.0 - ratio.min(1.0);
                        let s_col =
                            star_core_col.lerp(Rgb::new(2.5, 2.35, 1.65), center * 0.75);
                        col = col.lerp(s_col, edge);
                        tag = MaterialTag::Firefly;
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

    // Stage 2 (Sequential Fixed-Order Rich Details): Sky stars, wrapped gifts, golden garlands, multi-color ornaments + radial lights
    // 2a. Crisp twinkling stars in night sky (outside tree cone & above horizon)
    for i in 0..56usize {
        let h0 = hash2i(i as i32, 111, seed);
        let h1 = hash2i(i as i32, 222, seed);
        let sx = 0.03 + 0.94 * hash_to_unit_f32(h0);
        let sy = 0.03 + (water_level - 0.22) * hash_to_unit_f32(h1);
        // Keep stars cleanly in sky behind/away from pine tree body
        let tree_env = 0.06 + ((sy - 0.13) / 0.55).clamp(0.0, 1.0) * 0.24;
        if sy > 0.13 && (sx - 0.50).abs() < tree_env {
            continue;
        }
        let freq = ((i % 3) + 1) as f32;
        let pulse = 0.35 + 0.65 * ((TAU * freq * phase + (i as f32) * 1.1).sin() * 0.5 + 0.5);
        let s_col = Rgb::new(0.85, 0.96, 1.25).lerp(Rgb::new(1.35, 1.18, 0.85), hash_to_unit_f32(h0 ^ h1));
        draw_visual_disc(
            &mut scratch.frame,
            sx,
            sy,
            0.0042 + 0.0022 * pulse,
            visual_aspect,
            s_col.scale(pulse * 1.1),
            Some(MaterialTag::Firefly),
            true,
        );
    }

    // 2b. Wrapped gift boxes nestled around the snowy base of the trunk
    let gift_base_y = 0.715;
    draw_gift_box(
        &mut scratch.frame,
        0.415,
        gift_base_y,
        0.044,
        0.046,
        Rgb::new(0.76, 0.11, 0.14),
        Rgb::new(1.15, 0.86, 0.24),
        snow_shadow,
    );
    draw_gift_box(
        &mut scratch.frame,
        0.456,
        gift_base_y + 0.010,
        0.034,
        0.036,
        Rgb::new(0.10, 0.26, 0.68),
        Rgb::new(0.86, 0.92, 1.05),
        snow_shadow,
    );
    draw_gift_box(
        &mut scratch.frame,
        0.548,
        gift_base_y + 0.008,
        0.046,
        0.044,
        Rgb::new(0.08, 0.50, 0.24),
        Rgb::new(1.18, 0.88, 0.24),
        snow_shadow,
    );
    draw_gift_box(
        &mut scratch.frame,
        0.588,
        gift_base_y,
        0.032,
        0.034,
        Rgb::new(0.95, 0.64, 0.16),
        Rgb::new(0.85, 0.12, 0.18),
        snow_shadow,
    );

    // 2c. 4 Graceful continuous gold-satin garlands curving strictly within the cone envelope
    let stroke_scale = (hf / 90.0).clamp(0.48, 8.0);
    let garland_steps = ((42.0 * stroke_scale).round() as usize).clamp(32, 260);
    for g in 0..4usize {
        let gf = g as f32;
        let y_left = 0.225 + gf * 0.104;
        let y_right = y_left + 0.044;
        let hw_l = tree_envelope_hw(y_left) * 0.84;
        let hw_r = tree_envelope_hw(y_right) * 0.86;
        let cx_l = tree_sway_cx(y_left, phase, wind);
        let cx_r = tree_sway_cx(y_right, phase, wind);
        let cx_m = tree_sway_cx((y_left + y_right) * 0.5 + 0.032, phase, wind);

        let (p0, p2) = if g % 2 == 0 {
            ((cx_l - hw_l, y_left), (cx_r + hw_r, y_right))
        } else {
            ((cx_l + hw_l, y_left), (cx_r - hw_r, y_right))
        };
        let p1 = (cx_m, (y_left + y_right) * 0.5 + 0.040);
        let g_pulse = 0.90 + 0.18 * (TAU * 2.0 * phase + gf * 1.3).sin();
        draw_bezier_stroke(
            &mut scratch.frame,
            (p0.0 * wf, p0.1 * hf),
            (p1.0 * wf, p1.1 * hf),
            (p2.0 * wf, p2.1 * hf),
            0.52 * stroke_scale,
            0.60 * stroke_scale,
            Rgb::new(0.85, 0.56, 0.14).scale(g_pulse),
            Rgb::new(1.42, 1.06, 0.34).scale(g_pulse),
            MaterialTag::Solid,
            garland_steps,
        );
    }

    // 2d. 54 Multi-colored twinkling ornaments & warm fairy bulbs casting additive radial glow
    let bulb_palette = [
        Rgb::new(2.05, 0.24, 0.20), // Ruby
        Rgb::new(2.15, 1.48, 0.26), // Warm Gold
        Rgb::new(0.32, 1.58, 2.15), // Ice Cyan
        Rgb::new(0.30, 1.92, 0.62), // Emerald Glow
        Rgb::new(1.92, 0.42, 1.15), // Holiday Magenta
    ];
    let bulb_count = 54usize;
    for i in 0..bulb_count {
        let f = (i as f32 + 0.5) / (bulb_count as f32);
        let by = 0.175 + f.sqrt() * 0.485;
        let hw = tree_envelope_hw(by) * 0.78;
        let h0 = hash2i(i as i32, 409, seed);
        let span = ((i as f32) * 2.39996).sin();
        let bx = tree_sway_cx(by, phase, wind) + span * hw;
        let base_col = bulb_palette[i % bulb_palette.len()];
        let cycles = if i % 2 == 0 { 3.0 } else { 2.0 };
        let twinkle =
            0.48 + 0.58 * ((TAU * cycles * phase + hash_to_unit_f32(h0) * TAU).sin() * 0.5 + 0.5);

        // Soft radial light spill onto neighboring pine needles
        draw_visual_disc(
            &mut scratch.frame,
            bx,
            by,
            0.030,
            visual_aspect,
            base_col.scale(twinkle * 0.60),
            None,
            true,
        );
        // Crisp bright glowing bulb core + subtle white highlight speck
        draw_visual_disc(
            &mut scratch.frame,
            bx,
            by,
            0.0082,
            visual_aspect,
            base_col.scale(twinkle * 1.45),
            Some(MaterialTag::Firefly),
            true,
        );
    }

    // Stage 3 (Parallel): Planar mirror reflection on the frozen moonlit winter pond
    parallel_water_reflection(
        &mut scratch.frame,
        water_y,
        threads,
        phase,
        0.50,
        Rgb::new(1.35, 1.05, 0.42),
        Rgb::new(0.025, 0.080, 0.165),
        0.52,
    );
    // Soften the bright horizon rows at water_y..water_y+3 so snowy shore meets dark ice reflection seamlessly
    let ice_edge = Rgb::new(0.032, 0.082, 0.165);
    for (row_off, alpha) in [(0usize, 0.88f32), (1, 0.72), (2, 0.42), (3, 0.18)] {
        let ry = water_y + row_off;
        if ry < h {
            for x in 0..w {
                scratch
                    .frame
                    .blend_cell(x, ry, ice_edge, alpha, MaterialTag::Water);
            }
        }
    }

    // Stage 4 (Sequential Phase-Looping Volumetric Snowfall)
    let snow_count = ((150.0 * snow_amt) as usize).clamp(48, 280);
    for i in 0..snow_count {
        let h0 = hash2i(i as i32, 701, seed);
        let h1 = hash2i(i as i32, 702, seed);
        let t0 = hash_to_unit_f32(h0);
        let speed_mul = if i % 5 == 0 { 2.0 } else { 1.0 };
        let age = (phase * speed_mul - t0).rem_euclid(1.0);
        let drift = wind * 0.10 * age + 0.016 * (TAU * phase + t0 * TAU).sin();
        let sx = (hash_to_unit_f32(h1) + drift).rem_euclid(1.0);
        let sy = age * 0.99;
        let is_foreground = i % 5 == 0;
        let rad = if is_foreground { 0.0058 } else { 0.0038 };
        let brightness = if is_foreground { 1.25 } else { 0.92 };
        draw_visual_disc(
            &mut scratch.frame,
            sx,
            sy,
            rad,
            visual_aspect,
            Rgb::new(1.08, 1.18, 1.32).scale(brightness),
            Some(MaterialTag::Snow),
            false,
        );
    }

    // Stage 5: Scale-aware dual-radius Gaussian bloom & gentle arctic night haze
    let scale_y = (hf / 90.0).clamp(0.5, 8.0);
    let post = PostParams {
        bloom_threshold: spec.atmosphere.bloom_threshold.min(0.66),
        bloom_strength: spec.atmosphere.bloom_strength.max(0.95),
        tight_radius: ((2.0 * scale_y).round() as usize).clamp(1, 14),
        wide_radius: ((7.0 * scale_y).round() as usize).clamp(4, 38),
        haze_strength: spec.atmosphere.haze_strength.clamp(0.0, 0.08),
        haze_color: Rgb::new(0.025, 0.055, 0.12),
    };
    apply_bloom_and_haze(&mut scratch.frame, &mut scratch.post, &post);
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

#[inline]
fn blend_rgb(dst: Rgb, src: Rgb, alpha: f32, blend: BlendMode) -> Rgb {
    let a = alpha.clamp(0.0, 1.0);
    match blend {
        BlendMode::Normal => dst.lerp(src, a),
        BlendMode::Add => dst + src.scale(a),
        BlendMode::Multiply => dst.lerp(dst * src, a),
        BlendMode::Screen => {
            let s = Rgb::new(
                1.0 - (1.0 - dst.r.clamp(0.0, 1.0)) * (1.0 - src.r.clamp(0.0, 1.0)),
                1.0 - (1.0 - dst.g.clamp(0.0, 1.0)) * (1.0 - src.g.clamp(0.0, 1.0)),
                1.0 - (1.0 - dst.b.clamp(0.0, 1.0)) * (1.0 - src.b.clamp(0.0, 1.0)),
            );
            dst.lerp(s, a)
        }
    }
}

/// Partition rows `[y_start..y_end)` across worker threads deterministically using disjoint slices.
pub(crate) fn for_each_frame_row_strip<F>(
    frame: &mut ColorFrame,
    y_start: usize,
    y_end: usize,
    threads: usize,
    f: F,
) where
    F: Fn(usize, &mut [[f32; 3]], &mut [u8]) + Sync,
{
    let w = frame.w as usize;
    let h = frame.h as usize;
    let ys = y_start.min(h);
    let ye = y_end.min(h);
    if w == 0 || ys >= ye {
        return;
    }
    let rows = ye - ys;
    let start_elem = ys * w;
    let end_elem = ye * w;
    let rgb_slice = &mut frame.rgb[start_elem..end_elem];
    let tag_slice = &mut frame.tags[start_elem..end_elem];

    let workers = threads.clamp(1, rows.max(1));
    if workers <= 1 {
        f(ys, rgb_slice, tag_slice);
        return;
    }

    let chunk_rows = rows.div_ceil(workers);
    let chunk_elems = chunk_rows * w;
    std::thread::scope(|scope| {
        for (idx, (rc, tc)) in rgb_slice
            .chunks_mut(chunk_elems)
            .zip(tag_slice.chunks_mut(chunk_elems))
            .enumerate()
        {
            let row_base = ys + idx * chunk_rows;
            let f_ref = &f;
            scope.spawn(move || f_ref(row_base, rc, tc));
        }
    });
}

fn render_layer_sky(frame: &mut ColorFrame, l: &SkyLayer, phase: f32, threads: usize) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let aspect = (w as f32) / (h as f32).max(1.0) * 0.52;
    let op = l.opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }

    for_each_frame_row_strip(frame, 0, h, threads, |y0, strip_rgb, strip_tags| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = y0 + ly;
            let ny = (y as f32 + 0.5) / (h as f32);
            let grad = if ny < 0.5 {
                l.top.lerp(l.mid, ny * 2.0)
            } else {
                l.mid.lerp(l.horizon, (ny - 0.5) * 2.0)
            };
            let row_off = ly * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let mut col = grad;

                if l.stars > 0.0 && ny < 0.78 {
                    let sx_i = (nx * 160.0).floor() as i32;
                    let sy_i = (ny * 90.0).floor() as i32;
                    let cx_cell = (nx * 160.0).fract() - 0.5;
                    let cy_cell = (ny * 90.0).fract() - 0.5;
                    if cx_cell.abs() < 0.36 && cy_cell.abs() < 0.36 {
                        let sh = hash_to_unit_f32(hash2i(sx_i, sy_i, l.seed));
                        let thresh = 1.0 - (0.045 * l.stars.clamp(0.0, 1.5));
                        if sh > thresh {
                            let tw_p = hash_to_unit_f32(hash2i(sx_i, sy_i, l.seed ^ 0x5A)) * TAU;
                            let twinkle = 0.55 + 0.45 * (phase * TAU * 3.0 + tw_p).sin();
                            let fade = (1.0 - ny / 0.78).max(0.0);
                            col = col + Rgb::new(0.88, 0.94, 1.08).scale(twinkle * fade);
                        }
                    }
                }

                if l.aurora > 0.0 && ny < 0.56 {
                    let wave = (nx * 5.0 + phase * TAU).sin() * 0.06
                        + (fbm_2d(nx * 4.0, (phase * 2.0).sin() * 0.5 + 1.2, 2, l.seed ^ 0xA1)
                            - 0.5)
                            * 0.10;
                    let dy_a = (ny - (0.20 + wave)).abs();
                    let band = (1.0 - smoothstep(0.0, 0.16, dy_a))
                        * (0.45 + 0.55 * (nx * 14.0 - phase * TAU * 2.0).sin().abs());
                    col = col + l.aurora_color.scale(band * l.aurora);
                }

                if let Some([sx, sy]) = l.sun {
                    let dx = (nx - sx) * aspect;
                    let dy = ny - sy;
                    let d = (dx * dx + dy * dy).sqrt();
                    col = col + l.sun_color.scale((-d * (4.0 / l.sun_size.max(0.02))).exp() * 0.48);
                    if d < l.sun_size {
                        let disc = 1.0 - smoothstep(l.sun_size * 0.55, l.sun_size, d);
                        col = col.lerp(l.sun_color, disc);
                    }
                }

                if let Some([mx, my]) = l.moon {
                    let dx = (nx - mx) * aspect;
                    let dy = ny - my;
                    let d = (dx * dx + dy * dy).sqrt();
                    col = col + l.moon_color.scale((-d * 7.0).exp() * 0.35);
                    if d < l.moon_size {
                        let outer = 1.0 - smoothstep(l.moon_size * 0.72, l.moon_size, d);
                        let shadow = if l.moon_crescent > 0.0 {
                            let cdx = dx - l.moon_size * 0.34;
                            let cdy = dy + l.moon_size * 0.14;
                            let cd = (cdx * cdx + cdy * cdy).sqrt();
                            smoothstep(l.moon_size * 0.58, l.moon_size * 0.85, cd)
                                .max(1.0 - l.moon_crescent)
                        } else {
                            1.0
                        };
                        col = col.lerp(l.moon_color, outer * shadow);
                    }
                }

                let dst = Rgb::from_arr(strip_rgb[row_off + x]);
                strip_rgb[row_off + x] = dst.lerp(col, op).to_arr();
                strip_tags[row_off + x] = MaterialTag::Sky as u8;
            }
        }
    });
}

fn render_layer_ridge(frame: &mut ColorFrame, l: &RidgeLayer, phase: f32, threads: usize) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let op = l.opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }
    let y_start = ((l.y - l.amp.abs() - 0.18).clamp(0.0, 1.0) * (h as f32)).floor() as usize;
    let scroll = (l.scroll * phase * 2.0).sin() * 0.35 + l.scroll * phase;

    for_each_frame_row_strip(frame, y_start, h, threads, |y0, strip_rgb, strip_tags| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = y0 + ly;
            let ny = (y as f32 + 0.5) / (h as f32);
            let row_off = ly * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let px = nx * l.freq + scroll;
                let n0 = fbm_2d(px, 1.7, 3, l.seed);
                let n1 = ((px * 2.5).sin() * 0.5 + 0.5) * l.detail;
                let crest = l.y - l.amp * (0.25 + n0 * 0.75) - l.amp * 0.25 * n1;
                if ny >= crest {
                    let depth = ((ny - crest) / (1.0 - crest).max(0.05)).clamp(0.0, 1.0);
                    let rim = 1.0 - smoothstep(0.0, 0.045, ny - crest);
                    let col = l.color.lerp(l.ridge_color, (rim * 0.85 + (1.0 - depth) * l.fog).min(1.0));
                    let dst = Rgb::from_arr(strip_rgb[row_off + x]);
                    strip_rgb[row_off + x] = dst.lerp(col, op).to_arr();
                    if op >= 0.45 {
                        strip_tags[row_off + x] = MaterialTag::Stone as u8;
                    }
                }
            }
        }
    });
}

fn render_layer_ground(frame: &mut ColorFrame, l: &GroundLayer, phase: f32, threads: usize) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let op = l.opacity.clamp(0.0, 1.0);
    if op <= 0.0 {
        return;
    }
    let y_start = ((l.y - 0.12).clamp(0.0, 1.0) * (h as f32)).floor() as usize;
    let wind_wave = phase * TAU * 2.0;

    for_each_frame_row_strip(frame, y_start, h, threads, |y0, strip_rgb, strip_tags| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = y0 + ly;
            let ny = (y as f32 + 0.5) / (h as f32);
            let row_off = ly * w;

            for x in 0..w {
                let nx = (x as f32 + 0.5) / (w as f32);
                let contour = l.y + 0.025 * (nx * 4.5).sin() + 0.02 * (fbm_2d(nx * 5.0, 2.3, 2, l.seed) - 0.5);
                if ny < contour - 0.03 {
                    continue;
                }
                let sway = (nx * 18.0 - wind_wave).sin() * l.wind;
                let blade = ((nx * 90.0 + sway * 2.2).sin() * 0.5 + 0.5)
                    * ((ny * 44.0).cos() * 0.5 + 0.5);
                let in_grass_tuft = l.grass > 0.05 && ny >= contour - 0.025 * l.grass && blade > 0.50;
                if ny >= contour || in_grass_tuft {
                    let depth = ((ny - contour) / (1.0 - contour).max(0.05)).clamp(0.0, 1.0);
                    let mut col = l.rim_color.lerp(l.color, smoothstep(0.0, 0.35, depth));
                    let mut tag = MaterialTag::Solid;
                    if l.grass > 0.05 && (in_grass_tuft || depth < 0.55) {
                        col = col.lerp(l.grass_color, (blade * l.grass).clamp(0.0, 1.0));
                        tag = MaterialTag::Grass;
                    }
                    if l.snow > 0.0 {
                        let snow_n = fbm_2d(nx * 12.0, ny * 12.0, 2, l.seed ^ 0x99);
                        let snow_k = ((1.0 - depth * 0.45) * l.snow * (0.6 + 0.4 * snow_n)).clamp(0.0, 1.0);
                        col = col.lerp(Rgb::new(0.88, 0.94, 1.05), snow_k);
                        if snow_k > 0.45 {
                            tag = MaterialTag::Snow;
                        }
                    }
                    let dst = Rgb::from_arr(strip_rgb[row_off + x]);
                    strip_rgb[row_off + x] = dst.lerp(col, op).to_arr();
                    if op >= 0.45 {
                        strip_tags[row_off + x] = tag as u8;
                    }
                }
            }
        }
    });
}

fn eval_pattern_value(l: &PatternLayer, u: f32, v: f32, phase: f32) -> (f32, MaterialTag) {
    let sc = l.scale.max(0.5);
    let cyc = l.speed.round();
    let ang = phase * TAU * cyc;
    match l.kind {
        PatternKind::Checker => {
            let ix = ((u * sc + phase * cyc * 2.0).floor() as i32).rem_euclid(2);
            let iy = ((v * sc).floor() as i32).rem_euclid(2);
            (if (ix ^ iy) == 0 { 0.0 } else { 1.0 }, MaterialTag::Solid)
        }
        PatternKind::Brick => {
            let row = (v * sc).floor();
            let shift = if (row as i32).rem_euclid(2) == 1 { 0.5 } else { 0.0 };
            let bx = (u * sc * 0.6 + shift).fract();
            let by = (v * sc).fract();
            let mortar = bx < 0.06 || by < 0.10;
            (if mortar { 0.0 } else { 0.85 }, MaterialTag::Stone)
        }
        PatternKind::Wood => {
            let grain = ((v * sc * 2.4 + 1.8 * fbm_2d(u * sc * 0.5, v * sc * 2.0, 3, l.seed)).sin()
                * 0.5
                + 0.5)
                .clamp(0.0, 1.0);
            (grain, MaterialTag::Wood)
        }
        PatternKind::Water => {
            let wv = ((u * sc * 3.0 + ang).sin() * (v * sc * 4.0 - ang).cos()) * 0.5 + 0.5;
            let n = fbm_2d(u * sc, v * sc + (ang.sin() * 0.35), 2, l.seed);
            ((0.55 * wv + 0.45 * n).clamp(0.0, 1.0), MaterialTag::Water)
        }
        PatternKind::Clouds => {
            let drift_x = ang.cos() * 0.65;
            let drift_y = ang.sin() * 0.35;
            let d = fbm_2d(u * sc + drift_x, v * sc + drift_y, 4, l.seed);
            (smoothstep(0.32, 0.78, d), MaterialTag::Sky)
        }
        PatternKind::Nebula => {
            let warp = fbm_2d(u * sc * 0.8 + ang.cos() * 0.25, v * sc * 0.8 + ang.sin() * 0.25, 3, l.seed);
            let val = fbm_2d(u * sc + warp * 1.4, v * sc - warp * 1.1, 4, l.seed ^ 0x77);
            (smoothstep(0.22, 0.86, val), MaterialTag::Sky)
        }
        PatternKind::Circuit => {
            let gx = (u * sc * 2.0).fract();
            let gy = (v * sc * 2.0).fract();
            let ix = (u * sc * 2.0).floor() as i32;
            let iy = (v * sc * 2.0).floor() as i32;
            let cell_h = hash_to_unit_f32(hash2i(ix, iy, l.seed));
            let line = gx < 0.08 || gy < 0.08;
            let pulse = 0.55 + 0.45 * (ang + cell_h * TAU).sin();
            (if line { pulse } else { 0.0 }, MaterialTag::Solid)
        }
        PatternKind::Waves => {
            let bands = (((u * sc + v * sc * 0.5) * TAU * 0.5 - ang).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            (bands, MaterialTag::Water)
        }
        PatternKind::Plasma => {
            let a = (u * sc * 2.0 + ang).sin();
            let b = (v * sc * 2.0 - ang).cos();
            let c = ((u + v) * sc * 1.6 + ang).sin();
            let val = ((a + b + c) / 3.0) * 0.5 + 0.5;
            (val.clamp(0.0, 1.0), MaterialTag::Firefly)
        }
    }
}

fn render_layer_pattern(frame: &mut ColorFrame, l: &PatternLayer, phase: f32, threads: usize) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let op = l.opacity.clamp(0.0, 1.0);
    if op <= 0.0 || l.w <= 0.0 || l.h <= 0.0 {
        return;
    }
    let y0 = (l.y.clamp(0.0, 1.0) * (h as f32)).floor() as usize;
    let y1 = ((l.y + l.h).clamp(0.0, 1.0) * (h as f32)).ceil() as usize;
    let x0 = (l.x.clamp(0.0, 1.0) * (w as f32)).floor() as usize;
    let x1 = ((l.x + l.w).clamp(0.0, 1.0) * (w as f32)).ceil() as usize;
    let gain = 1.0 + l.glow.max(0.0);

    for_each_frame_row_strip(frame, y0, y1, threads, |row_base, strip_rgb, strip_tags| {
        let rows = strip_rgb.len() / w;
        for ly in 0..rows {
            let y = row_base + ly;
            let ny = (y as f32 + 0.5) / (h as f32);
            let v = ((ny - l.y) / l.h.max(1e-4)).clamp(0.0, 1.0);
            let row_off = ly * w;
            for x in x0..x1 {
                let nx = (x as f32 + 0.5) / (w as f32);
                let u = ((nx - l.x) / l.w.max(1e-4)).clamp(0.0, 1.0);
                let (t, tag) = eval_pattern_value(l, u, v, phase);
                let col = l.color_a.lerp(l.color_b, t).scale(gain);
                let dst = Rgb::from_arr(strip_rgb[row_off + x]);
                strip_rgb[row_off + x] = blend_rgb(dst, col, op, l.blend).to_arr();
                if op >= 0.45 && matches!(l.blend, BlendMode::Normal) {
                    strip_tags[row_off + x] = tag as u8;
                }
            }
        }
    });
}

fn render_layer_shape2d(frame: &mut ColorFrame, l: &Shape2dLayer, phase: f32) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let op = l.opacity.clamp(0.0, 1.0);
    if op <= 0.0 || l.rx <= 0.0 || l.ry <= 0.0 {
        return;
    }
    let sx_off = l.sway_amp * (TAU * l.sway_freq.round().max(1.0) * phase + l.phase_offset).sin();
    let sy_off = l.bob_amp * (TAU * l.bob_freq.round().max(1.0) * phase + l.phase_offset).cos();
    let cx = l.x + sx_off;
    let cy = l.y + sy_off;
    let gain = 1.0 + l.glow.max(0.0);
    let col = l.color.scale(gain);
    let pad = 1.0 + l.softness.max(0.05) + if l.kind == Shape2dKind::GlowDisc { 1.5 } else { 0.2 };
    let x0 = ((cx - l.rx * pad) * (w as f32)).floor().max(0.0) as usize;
    let x1 = ((cx + l.rx * pad) * (w as f32)).ceil().min(w as f32) as usize;
    let y0 = ((cy - l.ry * pad) * (h as f32)).floor().max(0.0) as usize;
    let y1 = ((cy + l.ry * pad) * (h as f32)).ceil().min(h as f32) as usize;

    for y in y0..y1 {
        let ny = (y as f32 + 0.5) / (h as f32);
        let dy = (ny - cy) / l.ry;
        for x in x0..x1 {
            let nx = (x as f32 + 0.5) / (w as f32);
            let dx = (nx - cx) / l.rx;
            let cov = match l.kind {
                Shape2dKind::Disc => {
                    let d = (dx * dx + dy * dy).sqrt();
                    1.0 - smoothstep((1.0 - l.softness.clamp(0.02, 0.98)).max(0.0), 1.0, d)
                }
                Shape2dKind::GlowDisc => {
                    let d = (dx * dx + dy * dy).sqrt();
                    (-d * d * (2.6 / (0.25 + l.softness))).exp()
                }
                Shape2dKind::Rect => {
                    let m = dx.abs().max(dy.abs());
                    1.0 - smoothstep((1.0 - l.softness.clamp(0.01, 0.95)).max(0.0), 1.0, m)
                }
                Shape2dKind::Ring => {
                    let d = (dx * dx + dy * dy).sqrt();
                    let ring_d = (d - 0.82).abs();
                    let half_w = l.thickness.clamp(0.02, 0.5);
                    1.0 - smoothstep(half_w * 0.4, half_w, ring_d)
                }
            };
            if cov > 0.002 {
                let dst = frame.get_rgb(x, y);
                let out = blend_rgb(dst, col, op * cov, l.blend);
                frame.set_cell(x, y, out, frame.get_tag(x, y));
            }
        }
    }
}

fn render_layer_particles(frame: &mut ColorFrame, l: &ParticlesLayer, phase: f32) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let count = l.count.min(1024);
    let gain = 1.0 + l.glow.max(0.0);
    let col = l.color.scale(gain);
    let aspect = (w as f32) / (h as f32).max(1.0) * 0.56;
    let y_span = (l.y_max - l.y_min).max(0.08);
    let cyc = l.speed.round().max(1.0);

    for i in 0..count {
        let h0 = hash_to_unit_f32(hash2i(i as i32, 11, l.seed));
        let h1 = hash_to_unit_f32(hash2i(i as i32, 29, l.seed));
        let h2 = hash_to_unit_f32(hash2i(i as i32, 47, l.seed));
        let h3 = hash_to_unit_f32(hash2i(i as i32, 71, l.seed));

        match l.kind {
            LayerParticleKind::Snow | LayerParticleKind::Leaves => {
                let fall = (phase * cyc + h1).rem_euclid(1.0);
                let py_n = l.y_min + fall * y_span;
                let px_n = (h0 + l.wind * 0.12 * fall + 0.02 * (phase * TAU * cyc + h2 * TAU).sin())
                    .rem_euclid(1.0);
                let rad = (0.0055 + 0.005 * h3) * l.size;
                let tag = if l.kind == LayerParticleKind::Snow {
                    MaterialTag::Snow
                } else {
                    MaterialTag::Foliage
                };
                draw_visual_disc(frame, px_n, py_n, rad, aspect, col, Some(tag), false);
            }
            LayerParticleKind::Rain => {
                let fall = (phase * cyc * 2.0 + h1).rem_euclid(1.0);
                let py_n = l.y_min + fall * y_span;
                let px_n = (h0 + l.wind * 0.18 * fall).rem_euclid(1.0);
                let x = (px_n * (w as f32)) as isize;
                let y = (py_n * (h as f32)) as isize;
                let len = (2.0 * l.size).round().clamp(1.0, 5.0) as isize;
                for s in 0..len {
                    let rx = x - ((l.wind * s as f32).round() as isize);
                    let ry = y + s;
                    if rx >= 0 && rx < (w as isize) && ry >= 0 && ry < (h as isize) {
                        frame.blend_cell(rx as usize, ry as usize, col, 0.72, MaterialTag::Rain);
                    }
                }
            }
            LayerParticleKind::Fireflies | LayerParticleKind::Sparks => {
                let cx_n = (h0 + 0.035 * (phase * TAU * cyc + h2 * TAU).sin()).rem_euclid(1.0);
                let cy_n = if l.kind == LayerParticleKind::Sparks {
                    l.y_max - ((phase * cyc + h1).rem_euclid(1.0)) * y_span
                } else {
                    l.y_min + h1 * y_span + 0.025 * (phase * TAU * cyc + h3 * TAU).cos()
                };
                let pulse = (0.35 + 0.65 * (phase * TAU * cyc * 2.0 + h2 * TAU).sin().max(0.0)).powi(2);
                let rad = (0.012 + 0.014 * h3) * l.size;
                draw_visual_disc(
                    frame,
                    cx_n,
                    cy_n,
                    rad,
                    aspect,
                    col.scale(pulse),
                    Some(MaterialTag::Firefly),
                    true,
                );
            }
        }
    }
}

fn resolve_stamp_inline<'a>(spec: &'a SceneSpec, name: &str) -> Option<&'a SpriteImage> {
    spec.stamps
        .iter()
        .find(|s| s.name == name)
        .map(|s| &s.sprite)
}

fn render_custom_layers<'a, F>(
    spec: &SceneSpec,
    frame_idx: u32,
    phase: f32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
    resolve_sprite: &F,
) where
    F: Fn(&str) -> Option<&'a SpriteImage> + Sync,
{
    scratch.frame.clear(Rgb::BLACK, MaterialTag::Sky);
    let w = spec.render.width as usize;
    let has_3d = !spec.primitives.is_empty() || spec.biome.kind != BiomeKind::None;
    let accel = has_3d.then(|| SceneAccel::compile(spec));
    let mut rendered_3d = false;

    for layer in &spec.layers {
        match layer {
            LayerSpec::Sky(sky) => render_layer_sky(&mut scratch.frame, sky, phase, threads),
            LayerSpec::Ridge(ridge) => render_layer_ridge(&mut scratch.frame, ridge, phase, threads),
            LayerSpec::Ground(ground) => {
                render_layer_ground(&mut scratch.frame, ground, phase, threads)
            }
            LayerSpec::Pattern(pat) => render_layer_pattern(&mut scratch.frame, pat, phase, threads),
            LayerSpec::Shape2d(sh) => render_layer_shape2d(&mut scratch.frame, sh, phase),
            LayerSpec::Sprite(sp) => {
                let sprite_ref =
                    resolve_stamp_inline(spec, &sp.asset).or_else(|| resolve_sprite(&sp.asset));
                if let Some(sprite) = sprite_ref {
                    let sx_off = sp.sway_amp
                        * (TAU * sp.sway_freq.round().max(1.0) * phase + sp.phase_offset).sin();
                    let sy_off = sp.bob_amp
                        * (TAU * sp.bob_freq.round().max(1.0) * phase + sp.phase_offset).cos();
                    scratch.frame.blit_sprite(
                        sprite,
                        BlitOpts {
                            x: sp.x + sx_off,
                            y: sp.y + sy_off,
                            scale: sp.scale,
                            raw_pixels: sp.raw_pixels,
                            anchor: sp.anchor,
                            flip_x: sp.flip_x,
                            flip_y: sp.flip_y,
                            tint: sp.tint,
                            opacity: sp.opacity,
                            blend: sp.blend,
                            glow: sp.glow,
                            epx: sp.epx,
                            tag_override: None,
                        },
                    );
                }
            }
            LayerSpec::WaterMirror(wm) => {
                let water_y = ((spec.render.height as f32) * wm.y).round() as usize;
                let water_y = water_y.clamp(2, spec.render.height.saturating_sub(2) as usize);
                let ripple_scale = wm.ripple_amp / 0.012;
                let glint_col = Rgb::new(1.35, 1.45, 1.55);
                let _ = w;
                parallel_water_reflection_ex(
                    &mut scratch.frame,
                    water_y,
                    threads,
                    phase,
                    wm.sun_x,
                    glint_col,
                    wm.tint,
                    wm.glint,
                    wm.darken,
                    ripple_scale,
                    wm.ripple_freq,
                    wm.speed,
                );
            }
            LayerSpec::Particles(pt) => render_layer_particles(&mut scratch.frame, pt, phase),
            LayerSpec::Sdf3d(s) => {
                if let Some(ac) = accel.as_ref() {
                    render_color_sdf_into(
                        spec,
                        ac,
                        frame_idx,
                        threads,
                        s.bg_transparent,
                        s.opacity,
                        &mut scratch.frame,
                    );
                    rendered_3d = true;
                }
            }
        }
    }

    if !rendered_3d {
        if let Some(ac) = accel.as_ref() {
            render_color_sdf_into(
                spec,
                ac,
                frame_idx,
                threads,
                !spec.layers.is_empty(),
                1.0,
                &mut scratch.frame,
            );
        }
    }

    let post = PostParams {
        bloom_threshold: spec.atmosphere.bloom_threshold,
        bloom_strength: spec.atmosphere.bloom_strength,
        tight_radius: 2,
        wide_radius: 7,
        haze_strength: spec.atmosphere.haze_strength,
        haze_color: Rgb::new(0.10, 0.14, 0.22),
    };
    apply_bloom_and_haze(&mut scratch.frame, &mut scratch.post, &post);
}

/// Deterministically render frame `frame_idx` of a `pipeline color` `.bscene` into `scratch.frame`,
/// using `resolve_sprite` for external / AssetBank sprites referenced by `layer sprite`.
pub fn render_color_frame_with<'a, F>(
    spec: &SceneSpec,
    frame_idx: u32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
    resolve_sprite: &F,
) where
    F: Fn(&str) -> Option<&'a SpriteImage> + Sync,
{
    scratch.frame.resize(spec.render.width, spec.render.height);
    let fc = spec.frame_count().max(1);
    let phase = loop_phase(frame_idx % fc, fc);
    let workers = threads.max(1);

    match spec.scene_preset {
        ColorPreset::LakesideSeasons => render_lakeside_seasons(spec, phase, workers, scratch),
        ColorPreset::WeatherWaterfall => render_weather_waterfall(spec, phase, workers, scratch),
        ColorPreset::ChristmasTree => render_christmas_tree(spec, phase, workers, scratch),
        ColorPreset::Custom => {
            render_custom_layers(spec, frame_idx, phase, workers, scratch, resolve_sprite)
        }
    }
}

/// Deterministically render frame `frame_idx` of a `pipeline color` `.bscene` into `scratch.frame`.
pub fn render_color_frame(
    spec: &SceneSpec,
    frame_idx: u32,
    threads: usize,
    scratch: &mut ColorRenderScratch,
) {
    render_color_frame_with(spec, frame_idx, threads, scratch, &|_| None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::parse_scene;

    #[test]
    fn color_frames_are_bit_identical_between_t1_and_t4_for_both_presets() {
        for preset in ["lakeside_seasons", "weather_waterfall", "christmas_tree"] {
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
    fn custom_composable_layers_and_stamps_are_deterministic_and_loop() {
        let src = r##"
            pipeline color
            render { width 160 height 90 fps 30 duration 2.0 loop true }
            stamp ship {
                tag solid
                map "." transparent
                map "w" "#d8e2ec"
                map "b" "#3b82f6"
                map "f" "#ff7b00"
                row "..w.."
                row ".wbw."
                row "wwbww"
                row ".f.f."
            }
            layer sky { top "#060b1c" mid "#102042" horizon "#48265c" stars 0.6 aurora 0.45 moon 0.78 0.2 }
            layer ridge { y 0.62 amp 0.14 color "#0d1324" ridge_color "#354b6e" }
            layer ground { y 0.66 grass 0.6 grass_color "#1f6f3b" }
            layer pattern { kind nebula opacity 0.25 blend add scale 4.0 }
            layer sprite { asset ship x 0.5 y 0.44 scale 2.0 bob_amp 0.03 glow 0.6 epx true }
            layer shape2d { kind glow_disc x 0.5 y 0.45 rx 0.08 ry 0.08 color "#ff8822" blend add opacity 0.5 }
            layer water_mirror { y 0.68 glint 0.6 sun_x 0.78 }
            layer particles { kind sparks count 24 glow 1.1 }
        "##;
        let spec = parse_scene(src).unwrap();
        let mut s1 = ColorRenderScratch::new(160, 90);
        let mut s4 = ColorRenderScratch::new(160, 90);

        for f in [0u32, 15, 30, 60] {
            render_color_frame(&spec, f, 1, &mut s1);
            render_color_frame(&spec, f, 4, &mut s4);
            assert_eq!(
                s1.frame.sha256_srgb_hex(),
                s4.frame.sha256_srgb_hex(),
                "custom frame {f} differed between -t 1 and -t 4"
            );
        }
        render_color_frame(&spec, 0, 2, &mut s1);
        render_color_frame(&spec, 60, 2, &mut s4);
        assert_eq!(s1.frame.sha256_srgb_hex(), s4.frame.sha256_srgb_hex());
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
