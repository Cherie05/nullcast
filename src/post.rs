use crate::color::{ColorFrame, Rgb};

/// Tuning parameters for dual-radius separable CPU bloom and atmospheric haze.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostParams {
    pub bloom_threshold: f32,
    pub bloom_strength: f32,
    pub tight_radius: usize,
    pub wide_radius: usize,
    pub haze_strength: f32,
    pub haze_color: Rgb,
}

impl Default for PostParams {
    fn default() -> Self {
        Self {
            bloom_threshold: 0.70,
            bloom_strength: 0.55,
            tight_radius: 2,
            wide_radius: 7,
            haze_strength: 0.14,
            haze_color: Rgb::new(0.28, 0.36, 0.48),
        }
    }
}

/// Pre-allocated scratch buffers for O(1)-memory separable bloom & haze passes.
#[derive(Debug, Clone, Default)]
pub struct PostBuffers {
    pub(crate) tmp: Vec<[f32; 3]>,
    pub(crate) tight: Vec<[f32; 3]>,
    pub(crate) wide: Vec<[f32; 3]>,
}

impl PostBuffers {
    pub fn ensure_size(&mut self, pixels: usize) {
        if self.tight.len() != pixels {
            self.tmp.resize(pixels, [0.0; 3]);
            self.tight.resize(pixels, [0.0; 3]);
            self.wide.resize(pixels, [0.0; 3]);
        }
    }
}

/// Fast O(1)-per-pixel separable sliding-window box blur (`horizontal -> tmp`, `vertical -> dst`).
/// Uses `[f64; 3]` sliding sums to avoid floating-point drift across wide rows.
pub fn box_blur_separable(
    src: &[[f32; 3]],
    w: usize,
    h: usize,
    radius: usize,
    tmp: &mut [[f32; 3]],
    dst: &mut [[f32; 3]],
) {
    let n = w * h;
    if w == 0 || h == 0 || src.len() < n || tmp.len() < n || dst.len() < n {
        return;
    }
    if radius == 0 {
        dst[..n].copy_from_slice(&src[..n]);
        return;
    }

    let win = (radius * 2 + 1) as f64;
    let inv_win = 1.0 / win;

    // Horizontal sliding-window pass: src -> tmp
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out_row = &mut tmp[y * w..(y + 1) * w];

        let mut acc = [0.0f64; 3];
        for offset in -(radius as isize)..=(radius as isize) {
            let sx = offset.clamp(0, (w as isize) - 1) as usize;
            let p = row[sx];
            acc[0] += sanitize_nonneg(p[0]) as f64;
            acc[1] += sanitize_nonneg(p[1]) as f64;
            acc[2] += sanitize_nonneg(p[2]) as f64;
        }
        out_row[0] = [
            (acc[0] * inv_win) as f32,
            (acc[1] * inv_win) as f32,
            (acc[2] * inv_win) as f32,
        ];

        for (x, out_px) in out_row.iter_mut().enumerate().take(w).skip(1) {
            let add_x = (x + radius).min(w - 1);
            let sub_x = x.saturating_sub(radius + 1);
            let pa = row[add_x];
            let ps = row[sub_x];
            acc[0] += sanitize_nonneg(pa[0]) as f64 - sanitize_nonneg(ps[0]) as f64;
            acc[1] += sanitize_nonneg(pa[1]) as f64 - sanitize_nonneg(ps[1]) as f64;
            acc[2] += sanitize_nonneg(pa[2]) as f64 - sanitize_nonneg(ps[2]) as f64;
            *out_px = [
                (acc[0].max(0.0) * inv_win) as f32,
                (acc[1].max(0.0) * inv_win) as f32,
                (acc[2].max(0.0) * inv_win) as f32,
            ];
        }
    }

    // Vertical sliding-window pass: tmp -> dst
    let max_y = h - 1;
    for x in 0..w {
        let mut acc = [0.0f64; 3];
        for offset in -(radius as isize)..=(radius as isize) {
            let sy = offset.clamp(0, max_y as isize) as usize;
            let p = tmp[sy * w + x];
            acc[0] += p[0] as f64;
            acc[1] += p[1] as f64;
            acc[2] += p[2] as f64;
        }
        dst[x] = [
            (acc[0] * inv_win) as f32,
            (acc[1] * inv_win) as f32,
            (acc[2] * inv_win) as f32,
        ];

        for y in 1..h {
            let add_y = (y + radius).min(max_y);
            let sub_y = y.saturating_sub(radius + 1);
            let pa = tmp[add_y * w + x];
            let ps = tmp[sub_y * w + x];
            acc[0] += pa[0] as f64 - ps[0] as f64;
            acc[1] += pa[1] as f64 - ps[1] as f64;
            acc[2] += pa[2] as f64 - ps[2] as f64;
            dst[y * w + x] = [
                (acc[0].max(0.0) * inv_win) as f32,
                (acc[1].max(0.0) * inv_win) as f32,
                (acc[2].max(0.0) * inv_win) as f32,
            ];
        }
    }
}

#[inline]
fn sanitize_nonneg(v: f32) -> f32 {
    if v.is_nan() {
        0.0
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            4.0
        } else {
            0.0
        }
    } else {
        v.max(0.0)
    }
}

/// Apply HDR dual-radius bloom additively onto `frame` without display clamping.
pub fn add_dual_radius_bloom_hdr(
    frame: &mut ColorFrame,
    scratch: &mut PostBuffers,
    threshold: f32,
    strength: f32,
    tight_radius: usize,
    wide_radius: usize,
) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let pixels = w * h;
    if pixels == 0 || frame.rgb.len() < pixels || strength <= 1e-5 {
        return;
    }

    scratch.ensure_size(pixels);
    let thresh = if threshold.is_finite() {
        threshold.clamp(0.0, 6.0)
    } else {
        0.70
    };

    for (dst, &src) in scratch.tight[..pixels]
        .iter_mut()
        .zip(frame.rgb[..pixels].iter())
    {
        *dst = [
            (sanitize_nonneg(src[0]) - thresh).max(0.0),
            (sanitize_nonneg(src[1]) - thresh).max(0.0),
            (sanitize_nonneg(src[2]) - thresh).max(0.0),
        ];
    }

    box_blur_separable(
        &scratch.tight[..pixels],
        w,
        h,
        tight_radius,
        &mut scratch.tmp[..pixels],
        &mut scratch.wide[..pixels],
    );
    box_blur_separable(
        &scratch.wide[..pixels],
        w,
        h,
        tight_radius,
        &mut scratch.tmp[..pixels],
        &mut scratch.tight[..pixels],
    );
    box_blur_separable(
        &scratch.tight[..pixels],
        w,
        h,
        wide_radius,
        &mut scratch.tmp[..pixels],
        &mut scratch.wide[..pixels],
    );

    let w_tight = strength * 0.65;
    let w_wide = strength * 0.45;
    for i in 0..pixels {
        frame.rgb[i][0] = sanitize_nonneg(frame.rgb[i][0])
            + scratch.tight[i][0] * w_tight
            + scratch.wide[i][0] * w_wide;
        frame.rgb[i][1] = sanitize_nonneg(frame.rgb[i][1])
            + scratch.tight[i][1] * w_tight
            + scratch.wide[i][1] * w_wide;
        frame.rgb[i][2] = sanitize_nonneg(frame.rgb[i][2])
            + scratch.tight[i][2] * w_tight
            + scratch.wide[i][2] * w_wide;
    }
}

/// Narkowicz ACES filmic tone curve + optional subtle lens vignette & deterministic sensor micro-grain.
pub fn tonemap_aces_and_grade(frame: &mut ColorFrame, vignette: f32, grain: f32) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let pixels = w * h;
    if pixels == 0 || frame.rgb.len() < pixels {
        return;
    }
    let vig = if vignette.is_finite() {
        vignette.clamp(0.0, 0.75)
    } else {
        0.0
    };
    let gr = if grain.is_finite() {
        grain.clamp(0.0, 0.05)
    } else {
        0.0
    };
    let inv_w = 1.0 / (w.max(1) as f32);
    let inv_h = 1.0 / (h.max(1) as f32);

    #[inline]
    fn aces(x: f32) -> f32 {
        let v = x * 0.6;
        ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0)
    }

    for y in 0..h {
        let ny = (y as f32 + 0.5) * inv_h * 2.0 - 1.0;
        let row_off = y * w;
        for x in 0..w {
            let nx = (x as f32 + 0.5) * inv_w * 2.0 - 1.0;
            let r2 = (nx * nx + ny * ny) * 0.5;
            let v_att = (1.0 - vig * r2).clamp(0.25, 1.0);
            let p = &mut frame.rgb[row_off + x];
            let mut r = aces(sanitize_nonneg(p[0]) * v_att);
            let mut g = aces(sanitize_nonneg(p[1]) * v_att);
            let mut b = aces(sanitize_nonneg(p[2]) * v_att);
            if gr > 1e-6 {
                let hval = crate::math::hash2i(x as i32, y as i32, 0x71e3_9a1b);
                let d = (crate::math::hash_to_signed_f32(hval)) * gr;
                r = (r + d).clamp(0.0, 1.0);
                g = (g + d).clamp(0.0, 1.0);
                b = (b + d).clamp(0.0, 1.0);
            }
            p[0] = r;
            p[1] = g;
            p[2] = b;
        }
    }
}

/// Apply highlight thresholding, 2-pass dual-radius additive bloom, and soft atmospheric haze.
pub fn apply_bloom_and_haze(frame: &mut ColorFrame, scratch: &mut PostBuffers, params: &PostParams) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let pixels = w * h;
    if pixels == 0 || frame.rgb.len() < pixels {
        return;
    }

    add_dual_radius_bloom_hdr(
        frame,
        scratch,
        params.bloom_threshold,
        params.bloom_strength,
        params.tight_radius,
        params.wide_radius,
    );

    let haze_k = if params.haze_strength.is_finite() {
        params.haze_strength.clamp(0.0, 0.95)
    } else {
        0.0
    };
    let hc = params.haze_color;
    for y in 0..h {
        // Subtle atmospheric perspective stronger near horizon/upper layers
        let vy = 1.0 - (y as f32) / (h.max(1) as f32);
        let row_haze = haze_k * (0.35 + 0.65 * (1.0 - (vy - 0.55).abs() * 1.4).clamp(0.0, 1.0));
        let row_off = y * w;
        for x in 0..w {
            let p = &mut frame.rgb[row_off + x];
            let cur = Rgb::new(
                sanitize_nonneg(p[0]).min(4.0),
                sanitize_nonneg(p[1]).min(4.0),
                sanitize_nonneg(p[2]).min(4.0),
            );
            let out = if row_haze > 1e-5 {
                cur.lerp(hc, row_haze)
            } else {
                cur
            };
            // Soft shoulder roll-off above 1.0 so bright glows never hard-clip harshly.
            p[0] = (out.r / (1.0 + out.r * 0.25)).clamp(0.0, 1.0);
            p[1] = (out.g / (1.0 + out.g * 0.25)).clamp(0.0, 1.0);
            p[2] = (out.b / (1.0 + out.b * 0.25)).clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::MaterialTag;

    #[test]
    fn box_blur_preserves_constant_field_and_spreads_impulse_symmetrically() {
        let w = 17usize;
        let h = 15usize;
        let solid = vec![[0.42f32, 0.18, 0.75]; w * h];
        let mut tmp = vec![[0.0f32; 3]; w * h];
        let mut dst = vec![[0.0f32; 3]; w * h];

        box_blur_separable(&solid, w, h, 3, &mut tmp, &mut dst);
        for p in &dst {
            assert!((p[0] - 0.42).abs() < 1e-5);
            assert!((p[1] - 0.18).abs() < 1e-5);
            assert!((p[2] - 0.75).abs() < 1e-5);
        }

        // Single impulse in the interior preserves sum cleanly within clamped interior bounds.
        let mut impulse = vec![[0.0f32; 3]; w * h];
        impulse[(h / 2) * w + (w / 2)] = [1.0, 0.5, 0.25];
        box_blur_separable(&impulse, w, h, 2, &mut tmp, &mut dst);
        let sum_r: f32 = dst.iter().map(|p| p[0]).sum();
        assert!((sum_r - 1.0).abs() < 1e-4, "sum_r={sum_r}");
        assert!(dst[(h / 2) * w + (w / 2) - 1][0] > 0.0);
        assert!(
            (dst[(h / 2) * w + (w / 2) - 1][0] - dst[(h / 2) * w + (w / 2) + 1][0]).abs() < 1e-6
        );
    }

    #[test]
    fn bloom_and_haze_never_emit_nan_and_stay_bounded() {
        let mut frame = ColorFrame::new(64, 32);
        frame.clear(Rgb::new(0.2, 0.3, 0.4), MaterialTag::Sky);
        frame.set_cell(32, 16, Rgb::new(3.5, 2.0, 0.5), MaterialTag::Firefly);
        frame.set_cell(10, 8, Rgb::new(f32::NAN, f32::INFINITY, -0.5), MaterialTag::Water);

        let mut scratch = PostBuffers::default();
        apply_bloom_and_haze(&mut frame, &mut scratch, &PostParams::default());

        for px in &frame.rgb {
            assert!(px[0].is_finite() && (0.0..=1.0).contains(&px[0]));
            assert!(px[1].is_finite() && (0.0..=1.0).contains(&px[1]));
            assert!(px[2].is_finite() && (0.0..=1.0).contains(&px[2]));
        }
        // Adjacent pixel to firefly received bloom halo
        assert!(frame.get_rgb(33, 16).r > frame.get_rgb(2, 2).r);
    }

    #[test]
    fn aces_tonemap_is_monotonic_bounded_and_deterministic() {
        let mut frame = ColorFrame::new(32, 16);
        frame.set_cell(0, 0, Rgb::new(0.2, 0.2, 0.2), MaterialTag::Solid);
        frame.set_cell(1, 0, Rgb::new(2.0, 2.0, 2.0), MaterialTag::Solid);
        frame.set_cell(2, 0, Rgb::new(12.0, 12.0, 12.0), MaterialTag::Solid);
        frame.set_cell(3, 0, Rgb::new(f32::NAN, -1.0, f32::INFINITY), MaterialTag::Solid);

        tonemap_aces_and_grade(&mut frame, 0.14, 0.0);
        let a = frame.get_rgb(0, 0).r;
        let b = frame.get_rgb(1, 0).r;
        let c = frame.get_rgb(2, 0).r;
        assert!(a < b && b < c && c <= 1.0);
        let san = frame.get_rgb(3, 0);
        assert!(san.r.is_finite() && san.g.is_finite() && san.b.is_finite());
    }
}
