use crate::color::{srgb_u8_to_linear, ColorFrame};
use crate::pathtrace::GuideBuffers;
use crate::post::PostBuffers;

/// 5-pass Edge-Avoiding À-Trous Wavelet Denoiser guided by `(albedo, normal, depth)` G-buffers.
/// Reuses `post.tight` and `post.wide` ping-pong buffers with zero per-frame allocations,
/// partitioned deterministically across `threads` so `-t 1` and `-t 4` stay bit-identical.
pub fn denoise_atrous(
    frame: &mut ColorFrame,
    guides: &GuideBuffers,
    post: &mut PostBuffers,
    threads: usize,
) {
    let w = frame.w as usize;
    let h = frame.h as usize;
    let pixels = w * h;
    if pixels == 0
        || frame.rgb.len() < pixels
        || guides.albedo_u8.len() < pixels
        || guides.normal_i8.len() < pixels
        || guides.depth.len() < pixels
    {
        return;
    }

    post.ensure_size(pixels);
    // Pass -1: Normal-guided 3x3 firefly suppression to remove isolated Monte Carlo spikes cleanly.
    {
        let src = &frame.rgb[..pixels];
        let normal = &guides.normal_i8[..pixels];
        let dst = &mut post.tight[..pixels];
        for y in 0..h {
            for x in 0..w {
                let ci = y * w + x;
                let c_rgb = sanitize_rgb(src[ci]);
                let c_luma = 0.2126 * c_rgb[0] + 0.7152 * c_rgb[1] + 0.0722 * c_rgb[2];
                let c_nrm = unpack_normal(normal[ci]);
                let mut sum_n = [0.0f32; 3];
                let mut max_n = 0.0f32;
                let mut cnt = 0.0f32;
                for dy in -1isize..=1 {
                    let sy = ((y as isize) + dy).clamp(0, (h as isize) - 1) as usize;
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let sx = ((x as isize) + dx).clamp(0, (w as isize) - 1) as usize;
                        let qi = sy * w + sx;
                        let q_nrm = unpack_normal(normal[qi]);
                        if c_nrm[0] * q_nrm[0] + c_nrm[1] * q_nrm[1] + c_nrm[2] * q_nrm[2] > 0.80 {
                            let q = sanitize_rgb(src[qi]);
                            let ql = 0.2126 * q[0] + 0.7152 * q[1] + 0.0722 * q[2];
                            max_n = max_n.max(ql);
                            sum_n[0] += q[0];
                            sum_n[1] += q[1];
                            sum_n[2] += q[2];
                            cnt += 1.0;
                        }
                    }
                }
                if cnt >= 3.0 {
                    let mean_luma = (0.2126 * sum_n[0] + 0.7152 * sum_n[1] + 0.0722 * sum_n[2]) / cnt;
                    let limit = (mean_luma * 2.4).max(max_n * 1.15).max(0.25);
                    if c_luma > limit {
                        let s = limit / c_luma.max(1e-5);
                        dst[ci] = [c_rgb[0] * s, c_rgb[1] * s, c_rgb[2] * s];
                        continue;
                    }
                }
                dst[ci] = c_rgb;
            }
        }
    }

    let workers = threads.max(1);
    let strip_h = (h / (workers * 2).max(1)).clamp(8, 64);

    for pass in 0..5usize {
        let step = 1isize << pass;
        let step_f = step as f32;
        let sigma_c2 = 0.35 * (0.60f32.powi(pass as i32));
        let (src_slice, dst_slice): (&[[f32; 3]], &mut [[f32; 3]]) = if (pass & 1) == 0 {
            (&post.tight[..pixels], &mut post.wide[..pixels])
        } else {
            (&post.wide[..pixels], &mut post.tight[..pixels])
        };

        let albedo = &guides.albedo_u8[..pixels];
        let normal = &guides.normal_i8[..pixels];
        let depth = &guides.depth[..pixels];

        let dst_strips: Vec<(usize, &mut [[f32; 3]])> = dst_slice
            .chunks_mut(strip_h * w)
            .enumerate()
            .map(|(i, s)| (i * strip_h, s))
            .collect();
        let chunk_sz = dst_strips.len().div_ceil(workers);
        let mut strips = dst_strips;
        let chunks: Vec<_> = strips.chunks_mut(chunk_sz).collect();

        std::thread::scope(|scope| {
            for chunk in chunks {
                scope.spawn(move || {
                    const K: [f32; 3] = [0.25, 0.50, 0.25];
                    for (y0, out_strip) in chunk.iter_mut() {
                        let rows = out_strip.len() / w;
                        for ly in 0..rows {
                            let y = (*y0 + ly) as isize;
                            let row_out = ly * w;
                            let row_c = (y as usize) * w;
                            for x in 0..w {
                                let ci = row_c + x;
                                let c_rgb = sanitize_rgb(src_slice[ci]);
                                let c_luma =
                                    0.2126 * c_rgb[0] + 0.7152 * c_rgb[1] + 0.0722 * c_rgb[2];
                                let c_nrm = unpack_normal(normal[ci]);
                                let c_dep = sanitize_depth(depth[ci]);
                                let c_alb = [
                                    srgb_u8_to_linear(albedo[ci][0]),
                                    srgb_u8_to_linear(albedo[ci][1]),
                                    srgb_u8_to_linear(albedo[ci][2]),
                                ];
                                let z_denom = (0.04 * c_dep + 0.02) * step_f;

                                let mut sum = [0.0f32; 3];
                                let mut w_sum = 0.0f32;

                                for (ky, dy) in (-1isize..=1).enumerate() {
                                    let sy = (y + dy * step).clamp(0, (h as isize) - 1) as usize;
                                    let srow = sy * w;
                                    let k_y = K[ky];
                                    for (kx, dx) in (-1isize..=1).enumerate() {
                                        let sx =
                                            ((x as isize) + dx * step).clamp(0, (w as isize) - 1)
                                                as usize;
                                        let qi = srow + sx;
                                        let q_rgb = sanitize_rgb(src_slice[qi]);
                                        let q_luma = 0.2126 * q_rgb[0]
                                            + 0.7152 * q_rgb[1]
                                            + 0.0722 * q_rgb[2];
                                        let q_nrm = unpack_normal(normal[qi]);
                                        let q_dep = sanitize_depth(depth[qi]);

                                        // Normal similarity (`dot^32`) blocks bleeding across corners
                                        let ndot = (c_nrm[0] * q_nrm[0]
                                            + c_nrm[1] * q_nrm[1]
                                            + c_nrm[2] * q_nrm[2])
                                            .clamp(0.0, 1.0);
                                        let w_n = ndot.powi(32);

                                        // Depth proximity stops foreground -> background halos
                                        let dz = (c_dep - q_dep).abs();
                                        let w_z = (-dz / z_denom.max(1e-4)).exp();

                                        // Albedo guide preserves crisp texture / snowline edges
                                        let qa0 = srgb_u8_to_linear(albedo[qi][0]) - c_alb[0];
                                        let qa1 = srgb_u8_to_linear(albedo[qi][1]) - c_alb[1];
                                        let qa2 = srgb_u8_to_linear(albedo[qi][2]) - c_alb[2];
                                        let w_a = (-(qa0 * qa0 + qa1 * qa1 + qa2 * qa2) * 14.0).exp();

                                        // Luminance edge guard weighted by pass variance decay
                                        let dl = c_luma - q_luma;
                                        let c_scale = sigma_c2 * (0.25 + c_luma * c_luma).max(0.05);
                                        let w_c = (-(dl * dl) / c_scale).exp();

                                        let weight = (k_y * K[kx]) * w_n * w_z * w_a * w_c;
                                        sum[0] += q_rgb[0] * weight;
                                        sum[1] += q_rgb[1] * weight;
                                        sum[2] += q_rgb[2] * weight;
                                        w_sum += weight;
                                    }
                                }

                                out_strip[row_out + x] = if w_sum > 1e-6 {
                                    let inv = 1.0 / w_sum;
                                    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
                                } else {
                                    c_rgb
                                };
                            }
                        }
                    }
                });
            }
        });
    }

    // 5 passes (indices 0..5): final result resides in `post.wide`.
    frame.rgb[..pixels].copy_from_slice(&post.wide[..pixels]);
}

#[inline]
fn sanitize_rgb(rgb: [f32; 3]) -> [f32; 3] {
    [
        if rgb[0].is_finite() { rgb[0].max(0.0) } else { 0.0 },
        if rgb[1].is_finite() { rgb[1].max(0.0) } else { 0.0 },
        if rgb[2].is_finite() { rgb[2].max(0.0) } else { 0.0 },
    ]
}

#[inline]
fn sanitize_depth(d: f32) -> f32 {
    if d.is_finite() {
        d.max(0.0)
    } else {
        0.0
    }
}

#[inline]
fn unpack_normal(n: [i8; 3]) -> [f32; 3] {
    let x = (n[0] as f32) * (1.0 / 127.0);
    let y = (n[1] as f32) * (1.0 / 127.0);
    let z = (n[2] as f32) * (1.0 / 127.0);
    let len = (x * x + y * y + z * z).sqrt();
    if len > 1e-5 {
        let inv = 1.0 / len;
        [x * inv, y * inv, z * inv]
    } else {
        [0.0, 1.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{MaterialTag, Rgb};

    #[test]
    fn atrous_denoiser_preserves_edges_filters_noise_and_matches_t1_t4() {
        let w = 64u32;
        let h = 48u32;
        let pixels = (w * h) as usize;
        let mut f1 = ColorFrame::new(w, h);
        let mut guides = GuideBuffers::default();
        guides.ensure_size(pixels);

        for y in 0..h as usize {
            for x in 0..w as usize {
                let idx = y * (w as usize) + x;
                let left = x < (w as usize / 2);
                let jitter = if ((x + y) & 1) == 0 { 0.14 } else { -0.14 };
                let base = if left {
                    [0.72 + jitter, 0.28 + jitter * 0.4, 0.16]
                } else {
                    [0.08 + jitter * 0.2, 0.25, 0.78 + jitter * 0.4]
                };
                f1.set_cell(
                    x,
                    y,
                    Rgb::new(base[0], base[1], base[2]),
                    MaterialTag::Solid,
                );
                guides.albedo_u8[idx] = if left { [210, 120, 90] } else { [50, 110, 220] };
                guides.normal_i8[idx] = if left { [0, 127, 0] } else { [127, 0, 0] };
                guides.depth[idx] = if left { 3.0 } else { 18.0 };
            }
        }

        let mut f4 = f1.clone();
        let mut p1 = PostBuffers::default();
        let mut p4 = PostBuffers::default();
        denoise_atrous(&mut f1, &guides, &mut p1, 1);
        denoise_atrous(&mut f4, &guides, &mut p4, 4);

        assert_eq!(f1.rgb, f4.rgb);
        // Left interior became smooth (checkerboard noise dropped cleanly)
        let a = f1.get_rgb(12, 24).r;
        let b = f1.get_rgb(13, 24).r;
        assert!((a - b).abs() < 0.03, "noise was not smoothed: {a} vs {b}");
        // Sharp boundary at x = 31 -> 32 stays sharp cleanly across differing normal/depth/albedo
        let l_edge = f1.get_rgb(31, 24).r;
        let r_edge = f1.get_rgb(32, 24).r;
        assert!(l_edge > 0.50 && r_edge < 0.20, "edge bled: {l_edge} vs {r_edge}");
    }
}
