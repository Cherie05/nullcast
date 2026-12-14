use std::f32::consts::{PI, TAU};

use crate::accel::SceneAccel;
use crate::assets::{AssetBank, PbrMaterialPack};
use crate::color::{fbm_2d, fbm_3d, ColorFrame, MaterialTag, Rgb};
use crate::denoise::denoise_atrous;
use crate::dsl::SceneSpec;
use crate::math::{splitmix64, Vec3};
use crate::post::{add_dual_radius_bloom_hdr, tonemap_aces_and_grade, PostBuffers};
use crate::render::{build_frame_plan, estimate_normal, eval_surface_pattern, FrameEvalContext, FrameRenderPlan};
use crate::sdf::{ColorSdfHit, CompiledPrim};

/// Lightweight per-pixel G-buffer stored alongside the accumulated frame for denoising.
#[derive(Debug, Clone, Default)]
pub struct GuideBuffers {
    pub albedo_u8: Vec<[u8; 3]>,
    pub normal_i8: Vec<[i8; 3]>,
    pub depth: Vec<f32>,
}

impl GuideBuffers {
    pub fn ensure_size(&mut self, pixels: usize) {
        if self.albedo_u8.len() != pixels {
            self.albedo_u8.resize(pixels, [0, 0, 0]);
        }
        if self.normal_i8.len() != pixels {
            self.normal_i8.resize(pixels, [0, 127, 0]);
        }
        if self.depth.len() != pixels {
            self.depth.resize(pixels, 0.0);
        }
    }
}

/// Reusable zero-churn scratch state for `pipeline pathtrace` still renders.
#[derive(Debug, Clone)]
pub struct PathtraceScratch {
    pub frame: ColorFrame,
    pub guides: GuideBuffers,
    pub post: PostBuffers,
}

impl PathtraceScratch {
    pub fn new(width: u32, height: u32) -> Self {
        let pixels = (width as usize) * (height as usize);
        let mut guides = GuideBuffers::default();
        guides.ensure_size(pixels);
        Self {
            frame: ColorFrame::new(width, height),
            guides,
            post: PostBuffers::default(),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.frame.resize(width, height);
        self.guides
            .ensure_size((width as usize) * (height as usize));
    }
}

/// Optional PBR texture sampler callback returned for material lookups (Phase 4).
#[derive(Debug, Clone, Copy)]
pub struct TriplanarSample {
    pub albedo: Rgb,
    pub normal_world: Vec3,
    pub roughness: f32,
}

#[derive(Debug, Clone, Copy)]
struct EmissiveLight {
    center: Vec3,
    radius: f32,
    emissive: Rgb,
}

#[inline]
fn rng_next_u64(state: &mut u64) -> u64 {
    let out = splitmix64(*state);
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    out
}

#[inline]
fn rng_unit_f32(state: &mut u64) -> f32 {
    let u = rng_next_u64(state);
    ((u >> 40) as f32) * (1.0 / 16_777_216.0)
}

/// Deterministic Halton sequence value in `[0, 1)` shifted by a Cranley-Patterson hash offset.
#[inline]
fn halton_shifted(index: u32, base: u32, shift: f32) -> f32 {
    let mut f = 1.0f32;
    let mut r = 0.0f32;
    let mut i = index;
    while i > 0 {
        f /= base as f32;
        r += f * ((i % base) as f32);
        i /= base;
    }
    (r + shift).fract()
}

/// Duff et al. branchless orthonormal basis (`(tangent, bitangent)` given unit `n`).
#[inline]
fn build_onb(n: Vec3) -> (Vec3, Vec3) {
    let sign = if n.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (sign + n.z);
    let b = n.x * n.y * a;
    let t = Vec3::new(1.0 + sign * n.x * n.x * a, sign * b, -sign * n.x);
    let bt = Vec3::new(b, sign + n.y * n.y * a, -n.y);
    (t, bt)
}

/// Map `u1, u2 in [0, 1)` to concentric unit disc point for thin-lens DoF.
#[inline]
fn concentric_disk(u1: f32, u2: f32) -> (f32, f32) {
    let sx = 2.0 * u1 - 1.0;
    let sy = 2.0 * u2 - 1.0;
    if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
        return (0.0, 0.0);
    }
    let (r, theta) = if sx.abs() > sy.abs() {
        (sx, (PI * 0.25) * (sy / sx))
    } else {
        (sy, (PI * 0.5) - (PI * 0.25) * (sx / sy))
    };
    (r * theta.cos(), r * theta.sin())
}

#[inline]
fn sample_cosine_hemisphere(n: Vec3, u1: f32, u2: f32) -> Vec3 {
    let r = u1.clamp(0.0, 1.0).sqrt();
    let phi = TAU * u2;
    let x = r * phi.cos();
    let y = r * phi.sin();
    let z = (1.0 - u1).clamp(0.0, 1.0).sqrt();
    let (t, b) = build_onb(n);
    t.scale(x).add(b.scale(y)).add(n.scale(z)).normalize()
}

#[inline]
fn sample_ggx_half(n: Vec3, roughness: f32, u1: f32, u2: f32) -> Vec3 {
    let a = (roughness * roughness).clamp(0.001, 1.0);
    let a2 = a * a;
    let cos_theta = ((1.0 - u1) / (1.0 + (a2 - 1.0) * u1)).max(0.0).sqrt();
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let phi = TAU * u2;
    let (t, b) = build_onb(n);
    t.scale(sin_theta * phi.cos())
        .add(b.scale(sin_theta * phi.sin()))
        .add(n.scale(cos_theta))
        .normalize()
}

#[inline]
fn fresnel_schlick(cos_theta: f32, f0: Rgb) -> Rgb {
    let m = (1.0 - cos_theta.clamp(0.0, 1.0)).powi(5);
    Rgb::new(
        f0.r + (1.0 - f0.r) * m,
        f0.g + (1.0 - f0.g) * m,
        f0.b + (1.0 - f0.b) * m,
    )
}

#[inline]
fn fresnel_dielectric(cos_theta: f32, ior_ratio: f32) -> f32 {
    let r0_root = (1.0 - ior_ratio) / (1.0 + ior_ratio);
    let r0 = r0_root * r0_root;
    let m = (1.0 - cos_theta.clamp(0.0, 1.0)).powi(5);
    (r0 + (1.0 - r0) * m).clamp(0.0, 1.0)
}

#[inline]
fn smith_g1(ndotx: f32, a2: f32) -> f32 {
    let c = ndotx.max(1e-4);
    (2.0 * c) / (c + (a2 + (1.0 - a2) * c * c).max(1e-6).sqrt())
}

#[inline]
fn ggx_ndf(ndoth: f32, a2: f32) -> f32 {
    let d = ndoth * ndoth * (a2 - 1.0) + 1.0;
    a2 / (PI * d * d).max(1e-6)
}

#[inline]
fn eval_brdf_direct(
    n: Vec3,
    wo: Vec3,
    wi: Vec3,
    albedo: Rgb,
    roughness: f32,
    metallic: f32,
    clearcoat: f32,
) -> Rgb {
    let ndotl = n.dot(wi);
    let ndotv = n.dot(wo);
    if ndotl <= 0.0 || ndotv <= 0.0 {
        return Rgb::BLACK;
    }
    let h = wo.add(wi).normalize();
    let ndoth = n.dot(h).max(0.0);
    let vdoth = wo.dot(h).max(0.0);

    let f0 = Rgb::splat(0.04).lerp(albedo, metallic);
    let f = fresnel_schlick(vdoth, f0);

    let a = (roughness * roughness).clamp(0.002, 1.0);
    let a2 = a * a;
    let d = ggx_ndf(ndoth, a2);
    let g = smith_g1(ndotv, a2) * smith_g1(ndotl, a2);
    let spec = f.scale((d * g) / (4.0 * ndotv * ndotl).max(1e-4));

    let kd = Rgb::new(1.0 - f.r, 1.0 - f.g, 1.0 - f.b).scale(1.0 - metallic);
    let diffuse = (albedo * kd).scale(1.0 / PI);

    let mut out = (diffuse + spec).scale(ndotl);
    if clearcoat > 1e-3 {
        let cc_a2 = 0.08 * 0.08;
        let cc_d = ggx_ndf(ndoth, cc_a2);
        let cc_g = smith_g1(ndotv, cc_a2) * smith_g1(ndotl, cc_a2);
        let cc_f = fresnel_dielectric(vdoth, 1.5);
        let cc_spec = (cc_d * cc_g * cc_f) / (4.0 * ndotv * ndotl).max(1e-4);
        out = out + Rgb::splat(cc_spec * clearcoat * 0.35 * ndotl);
    }
    out
}

#[inline]
fn reflect_vec(i: Vec3, n: Vec3) -> Vec3 {
    i.sub(n.scale(2.0 * i.dot(n))).normalize()
}

#[inline]
fn refract_vec(i: Vec3, n: Vec3, eta: f32) -> Option<Vec3> {
    let cos_i = -i.dot(n);
    let k = 1.0 - eta * eta * (1.0 - cos_i * cos_i);
    if k < 0.0 {
        None
    } else {
        Some(i.scale(eta).add(n.scale(eta * cos_i - k.sqrt())).normalize())
    }
}

/// Sphere trace along `ro + t * rd` with signed distance scaling (`+1.0` exterior, `-1.0` inside dielectric).
#[allow(clippy::too_many_arguments)]
fn trace_sdf_signed(
    accel: &SceneAccel,
    ro: Vec3,
    rd: Vec3,
    max_steps: u32,
    max_dist: f32,
    pixel_cone: f32,
    sign: f32,
    skip_water: bool,
    anim: crate::sdf::AnimTime,
) -> Option<f32> {
    let mut t = 0.0f32;
    let mut step_scale = if sign > 0.0 && accel.unbounded_pre.is_empty() {
        1.15
    } else {
        0.95
    };
    let mut prev_r = 0.0f32;
    let mut prev_step = 0.0f32;

    for _ in 0..max_steps {
        if t > max_dist {
            return None;
        }
        let p = ro.add(rd.scale(t));
        let r = accel.eval_filtered(p, anim, skip_water).dist * sign;
        if step_scale > 1.0 && prev_step > 0.0 && (r + prev_r) < prev_step {
            t -= prev_step - prev_r;
            step_scale = 1.0;
            prev_r = 0.0;
            prev_step = 0.0;
            continue;
        }
        let eps = (0.0008 + pixel_cone * t * 0.25).min(0.02);
        if r <= eps {
            return Some((t + r.min(0.0)).max(0.0));
        }
        let hinted = if sign > 0.0 {
            accel.ray_march_hint(p, rd, r)
        } else {
            r
        };
        let step = if hinted > r { hinted } else { r * step_scale };
        prev_r = r;
        prev_step = step;
        t += step.max(0.0005);
    }
    None
}

/// Soft visibility check against an optional target distance `dist_limit` (1.0 = visible, 0.0 = occluded).
fn trace_visibility(
    accel: &SceneAccel,
    ro: Vec3,
    rd: Vec3,
    dist_limit: f32,
    max_steps: u32,
    anim: crate::sdf::AnimTime,
) -> f32 {
    let mut t = 0.02f32;
    for _ in 0..max_steps.min(80) {
        if t >= dist_limit {
            return 1.0;
        }
        let p = ro.add(rd.scale(t));
        let d = accel.eval_filtered(p, anim, true).dist;
        if d < 0.0025 {
            let hit = accel.eval_color_filtered(p, anim, true);
            return hit.transmission * 0.68;
        }
        let hinted = accel.ray_march_hint(p, rd, d);
        t += hinted.max(d).clamp(0.010, (dist_limit - t).max(0.010));
    }
    1.0
}

fn collect_emissive_lights(spec: &SceneSpec) -> Vec<EmissiveLight> {
    let mut lights = Vec::new();
    for prim_spec in &spec.primitives {
        if prim_spec.emissive.max_component() <= 0.15 {
            continue;
        }
        let compiled = CompiledPrim::compile(prim_spec);
        if let Some(aabb) = compiled.world_aabb() {
            let extent = aabb.max.sub(aabb.min).length() * 0.35;
            lights.push(EmissiveLight {
                center: aabb.centroid(),
                radius: extent.max(0.08),
                emissive: prim_spec.emissive,
            });
        }
    }
    lights
}

/// Perturb geometric surface normal via deterministic 3D FBM gradients (`bump_amp` > 0).
#[inline]
fn apply_procedural_bump(n: Vec3, p: Vec3, scale: f32, amp: f32) -> Vec3 {
    if amp <= 1e-4 {
        return n;
    }
    let e = 0.025 / scale.max(0.1);
    let q = p.scale(scale);
    let c = fbm_3d(q.x, q.y, q.z, 3, 4129);
    let gx = (fbm_3d(q.x + e * scale, q.y, q.z, 3, 4129) - c) / e;
    let gy = (fbm_3d(q.x, q.y + e * scale, q.z, 3, 4129) - c) / e;
    let gz = (fbm_3d(q.x, q.y, q.z + e * scale, 3, 4129) - c) / e;
    let grad = Vec3::new(gx, gy, gz);
    // Project gradient onto tangent plane of `n` cleanly.
    let tangent_grad = grad.sub(n.scale(grad.dot(n)));
    n.sub(tangent_grad.scale(amp * 0.35)).normalize()
}

/// Evaluate Rayleigh/Mie physical sky atmosphere for ray direction `rd`.
pub(crate) fn eval_physical_sky(spec: &SceneSpec, rd: Vec3) -> Rgb {
    let l = &spec.light;
    let up = rd.y.clamp(0.0, 1.0);
    let sun_dir = l.dir.normalize();
    let sun_dot = rd.dot(sun_dir).clamp(-1.0, 1.0);

    // Rayleigh zenith-to-horizon scatter tinted by scene light colors
    let base_sky = l.sky_horizon.lerp(l.sky_top, up.powf(0.55));
    // Mie golden forward scattering near solar direction
    let sun_elev = sun_dir.y.clamp(-0.2, 1.0);
    let warm_tint = Rgb::new(1.0, 0.62, 0.32).lerp(l.color, (sun_elev * 1.4).clamp(0.0, 1.0));
    let mie = ((sun_dot * 0.5 + 0.5).powi(8) * 0.38 + sun_dot.max(0.0).powi(48) * 1.35)
        * (1.0 - 0.5 * up);

    let mut sky = base_sky.scale(l.sky_exposure) + warm_tint.scale(mie * l.sky_exposure);

    // Volumetric horizon glow & sun disc
    let cos_sun = (1.0 - l.sun_size * l.sun_size * 0.5).clamp(0.95, 0.99999);
    if sun_dot > cos_sun {
        let limb = ((sun_dot - cos_sun) / (1.0 - cos_sun)).clamp(0.0, 1.0).sqrt();
        sky = sky + l.color.scale(14.0 * limb * l.sky_exposure);
    }

    // Optional volumetric cloud slab projected/marched along upper hemisphere rays
    if l.cloud_coverage > 0.01 && rd.y > 0.03 {
        let t_cloud = 18.0 / rd.y.max(0.06);
        let cp = rd.scale(t_cloud.min(180.0));
        let n_lo = fbm_2d(cp.x * 0.045, cp.z * 0.045, 4, 701);
        let n_hi = fbm_2d(cp.x * 0.14 + 3.1, cp.z * 0.14 - 2.2, 3, 919);
        let cloud_field = (0.72 * n_lo + 0.28 * n_hi - (1.0 - l.cloud_coverage))
            / l.cloud_coverage.max(0.1);
        let density = (cloud_field * l.cloud_density).clamp(0.0, 1.0);
        if density > 0.005 {
            // Sun self-shadowing across cloud ridge toward sun_dir
            let sp = cp.add(sun_dir.scale(2.8));
            let s_val = fbm_2d(sp.x * 0.045, sp.z * 0.045, 3, 701);
            let light_trans = (1.0 - (s_val - n_lo) * 3.2).clamp(0.28, 1.0);
            let cloud_col = l.sky_top.scale(0.65)
                + warm_tint.scale(0.85 * light_trans * (1.0 + 0.6 * sun_dot.max(0.0)));
            let horizon_fade = ((rd.y - 0.03) / 0.18).clamp(0.0, 1.0);
            sky = sky.lerp(cloud_col.scale(l.sky_exposure), density * horizon_fade);
        }
    }

    sky
}

/// Sample a tileable `PbrMaterialPack` onto world-space surface point `p` using triplanar UV blending.
#[inline]
fn sample_triplanar(pack: &PbrMaterialPack, p: Vec3, n: Vec3) -> TriplanarSample {
    let sc = pack.uv_scale * 0.5;
    let bx = n.x.abs().powi(4);
    let by = n.y.abs().powi(4);
    let bz = n.z.abs().powi(4);
    let bsum = (bx + by + bz).max(1e-5);
    let (wx, wy, wz) = (bx / bsum, by / bsum, bz / bsum);

    let cx = pack.albedo.sample_albedo(p.z * sc, p.y * sc);
    let cy = pack.albedo.sample_albedo(p.x * sc, p.z * sc);
    let cz = pack.albedo.sample_albedo(p.x * sc, p.y * sc);
    let albedo = cx.scale(wx) + cy.scale(wy) + cz.scale(wz);

    let roughness = if let Some(ref r_tex) = pack.roughness {
        r_tex.sample_roughness(p.z * sc, p.y * sc) * wx
            + r_tex.sample_roughness(p.x * sc, p.z * sc) * wy
            + r_tex.sample_roughness(p.x * sc, p.y * sc) * wz
    } else {
        0.5
    };

    let normal_world = if let Some(ref n_tex) = pack.normal {
        let tx = n_tex.sample_normal(p.z * sc, p.y * sc);
        let ty = n_tex.sample_normal(p.x * sc, p.z * sc);
        let tz = n_tex.sample_normal(p.x * sc, p.y * sc);
        let sx = Vec3::new(tx[2] * n.x.signum() + n.x, tx[1] + n.y, tx[0] + n.z);
        let sy = Vec3::new(ty[0] + n.x, ty[2] * n.y.signum() + n.y, ty[1] + n.z);
        let sz = Vec3::new(tz[0] + n.x, tz[1] + n.y, tz[2] * n.z.signum() + n.z);
        sx.scale(wx).add(sy.scale(wy)).add(sz.scale(wz)).normalize()
    } else {
        n
    };

    TriplanarSample {
        albedo,
        normal_world,
        roughness,
    }
}

/// Apply natural slope/altitude/water shading overrides onto Terrain/WaterPlane/Triplanar hits cleanly.
fn refine_natural_hit(
    mats: &[Option<&PbrMaterialPack>],
    hit: ColorSdfHit,
    p: Vec3,
    normal: Vec3,
) -> (Rgb, f32, f32, Vec3) {
    let mut albedo = eval_surface_pattern(hit.pattern, hit.color, p);
    let mut rough = hit.roughness;
    let mut metal = hit.metallic;
    let mut n = normal;

    if let Some(Some(pack)) = mats.get(hit.material_id as usize) {
        let tp = sample_triplanar(pack, p, n);
        albedo = tp.albedo * hit.color;
        n = tp.normal_world;
        rough = tp.roughness;
    }

    if hit.snow_height < 1e4 {
        let slope = n.y.clamp(0.0, 1.0);
        let n_detail = fbm_3d(p.x * 0.55, p.y * 0.55, p.z * 0.55, 4, hit.terrain_seed);
        let rock_col = albedo.scale(0.48 + 0.85 * n_detail);
        let grass_col = Rgb::new(0.11, 0.22, 0.09).scale(0.65 + 0.65 * n_detail);
        let snow_col = Rgb::new(0.88, 0.91, 0.96);

        let rock_mix = (1.0 - slope).powf(2.0);
        albedo = grass_col.lerp(rock_col, (rock_mix * 1.45).clamp(0.0, 1.0));
        let snow_mask =
            ((p.y - hit.snow_height + (slope - 0.52) * 2.2 + (n_detail - 0.5) * 1.1) * 1.35)
                .clamp(0.0, 1.0);
        albedo = albedo.lerp(snow_col, snow_mask);
        rough = (0.86 - 0.28 * snow_mask).clamp(0.12, 0.98);
        metal = 0.0;
    }

    // Wetness puddle mask: low-frequency patches turn reflective (`rough -> 0.04`) and deeper albedo.
    if hit.wetness > 1e-3 {
        let puddle_noise = fbm_2d(p.x * 0.65 + 4.1, p.z * 0.65 - 2.3, 3, 503);
        let thresh = 1.0 - hit.wetness * 0.68;
        let puddle = ((puddle_noise - thresh) * 6.5).clamp(0.0, 1.0);
        albedo = albedo.scale(1.0 - 0.42 * puddle * hit.wetness);
        rough = rough * (1.0 - puddle) + 0.035 * puddle;
        // Flatten puddle micro-bump so standing water mirrors smoothly.
        let effective_bump = hit.bump_amp * (1.0 - 0.92 * puddle);
        n = apply_procedural_bump(n, p, hit.bump_scale, effective_bump);
    } else if hit.bump_amp > 1e-4 {
        n = apply_procedural_bump(n, p, hit.bump_scale, hit.bump_amp);
    }

    (albedo, rough, metal, n)
}

#[allow(clippy::too_many_arguments)]
fn trace_path_sample(
    spec: &SceneSpec,
    accel: &SceneAccel,
    mats: &[Option<&PbrMaterialPack>],
    ctx: &FrameEvalContext,
    emissives: &[EmissiveLight],
    ro_init: Vec3,
    rd_init: Vec3,
    pixel_cone: f32,
    rng: &mut u64,
    first_albedo: &mut Rgb,
    first_normal: &mut Vec3,
    first_depth: &mut f32,
) -> Rgb {
    let mut ro = ro_init;
    let mut rd = rd_init;
    let mut throughput = Rgb::WHITE;
    let mut radiance = Rgb::BLACK;
    let mut inside_glass = false;
    let mut in_water = false;
    let mut water_abs = Rgb::new(0.08, 0.04, 0.02);
    let mut guide_written = false;

    let max_diffuse = spec.render.max_bounces.max(1);
    let max_total = max_diffuse + 5;
    let mut diffuse_count = 0u32;
    let max_dist = spec.render.max_dist;
    let max_steps = spec.render.max_steps;
    let sun_dir = spec.light.dir.normalize();
    let sun_cos_max = (1.0 - spec.light.sun_size * spec.light.sun_size * 0.5).clamp(0.95, 0.99999);

    for bounce in 0..max_total {
        let sign = if inside_glass { -1.0 } else { 1.0 };
        let skip_water = in_water;
        let Some(hit_t) = trace_sdf_signed(
            accel,
            ro,
            rd,
            max_steps,
            max_dist,
            pixel_cone,
            sign,
            skip_water,
            ctx.anim,
        ) else {
            let sky = eval_physical_sky(spec, rd);
            radiance = radiance + (throughput * sky);
            if !guide_written {
                *first_albedo = sky.clamp01();
                *first_normal = rd.scale(-1.0);
                *first_depth = max_dist;
            }
            break;
        };

        let hit_p = ro.add(rd.scale(hit_t));
        if inside_glass {
            let atten = ColorSdfHit::FAR.absorption;
            let mat_mid = accel.eval_color_filtered(ro.add(rd.scale(hit_t * 0.5)), ctx.anim, true);
            let absorb = Rgb::new(
                -(mat_mid.absorption.r.max(atten.r * 0.05) * hit_t),
                -(mat_mid.absorption.g.max(atten.g * 0.05) * hit_t),
                -(mat_mid.absorption.b.max(atten.b * 0.05) * hit_t),
            )
            .exp();
            throughput = throughput * absorb;
        } else if in_water {
            let absorb = Rgb::new(
                -(water_abs.r * hit_t * 0.45),
                -(water_abs.g * hit_t * 0.45),
                -(water_abs.b * hit_t * 0.45),
            )
            .exp();
            throughput = throughput * absorb;
            in_water = false;
        }

        let mat = accel.eval_color_filtered(hit_p, ctx.anim, skip_water);
        let geo_n = estimate_normal(accel, hit_p, hit_t, ctx.anim).scale(sign);
        let (albedo, roughness, metallic, n) = if inside_glass {
            (mat.color, mat.roughness, mat.metallic, geo_n)
        } else {
            refine_natural_hit(mats, mat, hit_p, geo_n)
        };

        let is_water_plane = !inside_glass && mat.transmission > 0.5 && mat.ior <= 1.38;
        let is_specular_chain =
            mat.transmission > 0.4 || (metallic > 0.65 && roughness < 0.25);

        let fog_factor = if !inside_glass && !skip_water && spec.light.fog_density > 1e-4 {
            (1.0 - (-spec.light.fog_density * 0.45 * hit_t).exp()).clamp(0.0, 0.90)
        } else {
            0.0
        };

        if !guide_written && (!is_specular_chain || bounce >= 2) {
            *first_albedo = albedo.clamp01();
            *first_normal = n;
            *first_depth = hit_t;
            guide_written = true;
        }

        // Emissive contribution
        if !inside_glass && mat.emissive.max_component() > 1e-4 {
            let em_weight = if bounce == 0 { 1.0 } else { 0.85 };
            radiance = radiance + (throughput * mat.emissive.scale(em_weight));
        }

        // Single-scatter volumetric crepuscular light shafts along bounce-0 rays
        if bounce == 0 && !inside_glass && spec.light.god_rays > 0.02 {
            let ray_reach = hit_t.min(24.0);
            if ray_reach > 0.6 {
                let steps = 4usize;
                let cos_s = rd.dot(sun_dir).clamp(-1.0, 1.0);
                let g = 0.70f32;
                let hg = ((1.0 - g * g)
                    / (4.0 * PI * (1.0 + g * g - 2.0 * g * cos_s).powf(1.5)))
                .clamp(0.02, 2.2);
                let mut vol = Rgb::BLACK;
                let step_sz = ray_reach / (steps as f32);
                for st in 0..steps {
                    let t_s = ((st as f32) + rng_unit_f32(rng)) * step_sz;
                    let vp = ro.add(rd.scale(t_s));
                    let vis = trace_visibility(accel, vp, sun_dir, 28.0, 48, ctx.anim);
                    if vis > 1e-3 {
                        vol = vol + spec.light.color.scale(vis * hg);
                    }
                }
                let ray_atten = (ray_reach / 20.0).clamp(0.0, 1.2);
                radiance = radiance
                    + throughput * vol.scale((spec.light.god_rays * 0.08 * ray_atten) / (steps as f32));
            }
        }

        let wo = rd.scale(-1.0);
        let cos_i = wo.dot(n).max(1e-4);

        // Next-Event Estimation (Sun + Emissive Area Lights) on non-mirror / non-interior hits
        if !inside_glass && mat.transmission < 0.85 {
            // 1. Directional Sun disc NEE
            let u1 = rng_unit_f32(rng);
            let u2 = rng_unit_f32(rng);
            let cos_t = 1.0 - u1 * (1.0 - sun_cos_max);
            let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
            let phi = TAU * u2;
            let (st, sb) = build_onb(sun_dir);
            let l_dir = st
                .scale(sin_t * phi.cos())
                .add(sb.scale(sin_t * phi.sin()))
                .add(sun_dir.scale(cos_t))
                .normalize();
            if n.dot(l_dir) > 0.0 {
                let vis = trace_visibility(
                    accel,
                    hit_p.add(n.scale(0.015)),
                    l_dir,
                    max_dist * 0.45,
                    max_steps,
                    ctx.anim,
                );
                if vis > 1e-3 {
                    let brdf = eval_brdf_direct(
                        n,
                        wo,
                        l_dir,
                        albedo,
                        roughness,
                        metallic,
                        mat.clearcoat,
                    );
                    let sun_col = spec.light.color.scale(vis * (1.0 - mat.transmission));
                    radiance = radiance + (throughput * brdf * sun_col);
                }
            }

            // 2. Stochastic Emissive Object Area Light NEE
            if !emissives.is_empty() {
                let idx = (rng_next_u64(rng) as usize) % emissives.len();
                let em = emissives[idx];
                let jitter = sample_cosine_hemisphere(
                    em.center.sub(hit_p).normalize(),
                    rng_unit_f32(rng),
                    rng_unit_f32(rng),
                )
                .scale(em.radius * 0.55);
                let l_pt = em.center.add(jitter);
                let to_l = l_pt.sub(hit_p);
                let dist_sq = to_l.length_sq().max(0.04);
                let dist = dist_sq.sqrt();
                let l_dir = to_l.scale(1.0 / dist);
                if n.dot(l_dir) > 0.0 && dist > em.radius * 0.6 {
                    let vis = trace_visibility(
                        accel,
                        hit_p.add(n.scale(0.015)),
                        l_dir,
                        (dist - em.radius * 0.7).max(0.05),
                        max_steps,
                        ctx.anim,
                    );
                    if vis > 1e-3 {
                        let brdf = eval_brdf_direct(
                            n,
                            wo,
                            l_dir,
                            albedo,
                            roughness,
                            metallic,
                            mat.clearcoat,
                        );
                        let pdf_inv = emissives.len() as f32;
                        let atten = (em.radius * em.radius * 2.4 / dist_sq).clamp(0.0, 2.5);
                        radiance = radiance
                            + (throughput * brdf * em.emissive.scale(vis * pdf_inv * atten));
                    }
                }
            }
        }

        // Distance aerial perspective mist on bounce 0
        if fog_factor > 1e-4 && bounce == 0 {
            let sky_fog = eval_physical_sky(spec, rd).lerp(spec.light.fog_color, 0.55);
            radiance = radiance.lerp(throughput * sky_fog, fog_factor * 0.55);
            throughput = throughput.scale(1.0 - fog_factor * 0.55);
        }

        // Select next bounce direction (water vs glass dielectric vs GGX specular vs cosine diffuse)
        let u_choice = rng_unit_f32(rng);
        let u1 = rng_unit_f32(rng);
        let u2 = rng_unit_f32(rng);

        if is_water_plane {
            let f_r = fresnel_dielectric(cos_i, mat.ior);
            let sun_ref_w = 0.04 + 0.96 * f_r;
            if u_choice < sun_ref_w {
                let refl = if roughness < 0.06 {
                    reflect_vec(rd, n)
                } else {
                    let h = sample_ggx_half(n, roughness, u1, u2);
                    reflect_vec(rd, h)
                };
                if refl.dot(n) <= 0.0 {
                    break;
                }
                ro = hit_p.add(n.scale(0.015));
                rd = refl;
            } else if let Some(refr) = refract_vec(rd, n, 1.0 / mat.ior.max(1.01)) {
                in_water = true;
                water_abs = mat.absorption;
                ro = hit_p.sub(n.scale(0.025));
                rd = refr;
                throughput = throughput * albedo.lerp(Rgb::WHITE, 0.75);
            } else {
                ro = hit_p.add(n.scale(0.015));
                rd = reflect_vec(rd, n);
            }
        } else if mat.transmission > 0.02 {
            let eta = if inside_glass {
                mat.ior
            } else {
                1.0 / mat.ior.max(1.01)
            };
            let f_r = fresnel_dielectric(cos_i, if inside_glass { 1.0 / mat.ior } else { mat.ior });
            if u_choice < f_r || u_choice > (f_r + mat.transmission * (1.0 - f_r)) {
                let refl = if roughness < 0.06 {
                    reflect_vec(rd, n)
                } else {
                    let h = sample_ggx_half(n, roughness, u1, u2);
                    reflect_vec(rd, h)
                };
                if refl.dot(n) <= 0.0 {
                    break;
                }
                ro = hit_p.add(n.scale(0.015));
                rd = refl;
            } else if let Some(refr) = refract_vec(rd, n, eta) {
                inside_glass = !inside_glass;
                ro = hit_p.sub(n.scale(0.02));
                rd = refr;
                throughput = throughput * albedo.lerp(Rgb::WHITE, 0.75);
            } else {
                ro = hit_p.add(n.scale(0.015));
                rd = reflect_vec(rd, n);
            }
        } else {
            diffuse_count += 1;
            if diffuse_count >= max_diffuse {
                break;
            }
            let f0 = Rgb::splat(0.04).lerp(albedo, metallic);
            let f = fresnel_schlick(cos_i, f0);
            let spec_prob = ((f.luma()).max(metallic * 0.85)).clamp(0.08, 0.95);
            if u_choice < spec_prob {
                let h = sample_ggx_half(n, roughness, u1, u2);
                let next_dir = reflect_vec(rd, h);
                if next_dir.dot(n) <= 0.0 {
                    break;
                }
                let ndotl = n.dot(next_dir).max(1e-4);
                let ndoth = n.dot(h).max(1e-4);
                let vdoth = wo.dot(h).max(1e-4);
                let a = (roughness * roughness).clamp(0.002, 1.0);
                let a2 = a * a;
                let g = smith_g1(cos_i, a2) * smith_g1(ndotl, a2);
                let fh = fresnel_schlick(vdoth, f0);
                let weight =
                    fh.scale(((g * vdoth) / (ndoth * cos_i * spec_prob).max(1e-4)).min(3.5));
                throughput = throughput * weight;
                ro = hit_p.add(n.scale(0.015));
                rd = next_dir;
            } else {
                let next_dir = sample_cosine_hemisphere(n, u1, u2);
                let kd = Rgb::new(1.0 - f.r, 1.0 - f.g, 1.0 - f.b)
                    .scale((1.0 - metallic) / (1.0 - spec_prob).max(0.05));
                throughput = throughput * albedo * kd;
                ro = hit_p.add(n.scale(0.015));
                rd = next_dir;
            }
        }

        if bounce >= 3 && !inside_glass {
            let p_survive = throughput.max_component().clamp(0.08, 0.95);
            if rng_unit_f32(rng) > p_survive {
                break;
            }
            throughput = throughput.scale(1.0 / p_survive);
        }
    }

    Rgb::new(
        if radiance.r.is_finite() { radiance.r.max(0.0) } else { 0.0 },
        if radiance.g.is_finite() { radiance.g.max(0.0) } else { 0.0 },
        if radiance.b.is_finite() { radiance.b.max(0.0) } else { 0.0 },
    )
}

/// Deterministically path-trace a `pipeline pathtrace` scene into `scratch.frame` and G-buffer guides.
pub fn render_pathtrace_into(
    spec: &SceneSpec,
    accel: &SceneAccel,
    frame_idx: u32,
    threads: usize,
    scratch: &mut PathtraceScratch,
) {
    render_pathtrace_with(spec, accel, None, frame_idx, threads, scratch);
}

/// Path-trace with optional `AssetBank` for resolving triplanar `.png` PBR `material` texture packs.
pub fn render_pathtrace_with(
    spec: &SceneSpec,
    accel: &SceneAccel,
    assets: Option<&AssetBank>,
    frame_idx: u32,
    threads: usize,
    scratch: &mut PathtraceScratch,
) {
    scratch.resize(spec.render.width, spec.render.height);
    let w = spec.render.width as usize;
    let h = spec.render.height as usize;
    if w == 0 || h == 0 {
        return;
    }

    let fallback_bank = (assets.is_none() && !accel.material_names.is_empty()).then(AssetBank::builtin);
    let active_bank = assets.or(fallback_bank.as_ref());
    let mats: Vec<Option<&PbrMaterialPack>> = accel
        .material_names
        .iter()
        .map(|name| active_bank.and_then(|b| b.get_material(name)))
        .collect();

    let plan = build_frame_plan(spec, frame_idx);
    let ctx: FrameEvalContext = match plan {
        FrameRenderPlan::Single(c) => c,
        FrameRenderPlan::Dissolve { to, .. } => to,
    };

    let emissives = collect_emissive_lights(spec);
    let max_samples = spec.render.samples.max(1);
    let inv_w = 1.0 / (w as f32);
    let inv_h = 1.0 / (h as f32);
    let cone = (ctx.camera.tan_half_fov * 2.0 * inv_h).max(1e-4);
    let aperture = spec.render.aperture;
    let focus_dist = spec.render.focus_dist.max(0.1);
    let exposure = spec.render.exposure;
    let adaptive_tol = spec.render.adaptive_tol;

    let guides_albedo = &mut scratch.guides.albedo_u8;
    let guides_normal = &mut scratch.guides.normal_i8;
    let guides_depth = &mut scratch.guides.depth;

    let workers = threads.max(1);
    let strip_h = (h / (workers * 2).max(1)).clamp(4, 32);
    let strip_count = h.div_ceil(strip_h);
    let eff_workers = workers.min(strip_count.max(1));

    let rgb_strips: Vec<&mut [[f32; 3]]> = scratch.frame.rgb.chunks_mut(strip_h * w).collect();
    let tag_strips: Vec<&mut [u8]> = scratch.frame.tags.chunks_mut(strip_h * w).collect();
    let alb_strips: Vec<&mut [[u8; 3]]> = guides_albedo.chunks_mut(strip_h * w).collect();
    let nrm_strips: Vec<&mut [[i8; 3]]> = guides_normal.chunks_mut(strip_h * w).collect();
    let dep_strips: Vec<&mut [f32]> = guides_depth.chunks_mut(strip_h * w).collect();

    let mut strips: Vec<_> = rgb_strips
        .into_iter()
        .zip(tag_strips)
        .zip(alb_strips)
        .zip(nrm_strips)
        .zip(dep_strips)
        .enumerate()
        .map(|(idx, ((((r, t), a), n), d))| (idx * strip_h, r, t, a, n, d))
        .collect();

    let chunk_sz = strips.len().div_ceil(eff_workers);
    let chunks: Vec<_> = strips.chunks_mut(chunk_sz).collect();

    std::thread::scope(|s| {
        for chunk in chunks {
            let emissives_ref = &emissives;
            let mats_ref = &mats;
            s.spawn(move || {
                for (y0, s_rgb, s_tag, s_alb, s_nrm, s_dep) in chunk.iter_mut() {
                    let rows = s_rgb.len() / w;
                    for ly in 0..rows {
                        let py = *y0 + ly;
                        let row_off = ly * w;
                        for px in 0..w {
                            let base_seed = (((px as u64).wrapping_mul(73_856_093))
                                ^ ((py as u64).wrapping_mul(19_349_663))
                                ^ ((frame_idx as u64).wrapping_mul(83_492_791)))
                            .wrapping_add(0x517c_c1b7_2722_0a95);
                            let shift_x =
                                (splitmix64(base_seed) & 0xFFFF) as f32 * (1.0 / 65536.0);
                            let shift_y =
                                ((splitmix64(base_seed ^ 0xA5A5_5A5A) >> 16) & 0xFFFF) as f32
                                    * (1.0 / 65536.0);

                            let mut accum = Rgb::BLACK;
                            let mut mean_luma = 0.0f32;
                            let mut m2_luma = 0.0f32;
                            let mut used = 0u32;

                            let mut g_alb = Rgb::BLACK;
                            let mut g_nrm = Vec3::ZERO;
                            let mut g_dep = 0.0f32;

                            for sample_idx in 0..max_samples {
                                let mut rng = splitmix64(
                                    base_seed ^ ((sample_idx as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)),
                                );
                                let jx = halton_shifted(sample_idx + 1, 2, shift_x) - 0.5;
                                let jy = halton_shifted(sample_idx + 1, 3, shift_y) - 0.5;
                                let u_ndc = 2.0 * (((px as f32) + 0.5 + jx) * inv_w) - 1.0;
                                let v_ndc = 1.0 - 2.0 * (((py as f32) + 0.5 + jy) * inv_h);
                                let pinhole_rd = ctx.camera.ray_dir(u_ndc, v_ndc);

                                let (ray_ro, ray_rd) = if aperture > 1e-5 {
                                    let cos_f = pinhole_rd.dot(ctx.camera.forward).max(0.2);
                                    let focal_pt = ctx
                                        .camera
                                        .origin
                                        .add(pinhole_rd.scale(focus_dist / cos_f));
                                    let (dx, dy) =
                                        concentric_disk(rng_unit_f32(&mut rng), rng_unit_f32(&mut rng));
                                    let lens_off = ctx
                                        .camera
                                        .right
                                        .scale(dx * aperture)
                                        .add(ctx.camera.up.scale(dy * aperture));
                                    let new_ro = ctx.camera.origin.add(lens_off);
                                    (new_ro, focal_pt.sub(new_ro).normalize())
                                } else {
                                    (ctx.camera.origin, pinhole_rd)
                                };

                                let mut s_albedo = Rgb::BLACK;
                                let mut s_normal = Vec3::Y;
                                let mut s_depth = 0.0f32;
                                let sample_col = trace_path_sample(
                                    spec,
                                    accel,
                                    mats_ref,
                                    &ctx,
                                    emissives_ref,
                                    ray_ro,
                                    ray_rd,
                                    cone,
                                    &mut rng,
                                    &mut s_albedo,
                                    &mut s_normal,
                                    &mut s_depth,
                                );

                                if sample_idx == 0 {
                                    g_alb = s_albedo;
                                    g_nrm = s_normal;
                                    g_dep = s_depth;
                                }

                                // Soft clamp extreme outlier spikes (> 9.0) before accumulation
                                let clamped_col = Rgb::new(
                                    sample_col.r.min(9.0),
                                    sample_col.g.min(9.0),
                                    sample_col.b.min(9.0),
                                );
                                accum = accum + clamped_col;
                                used += 1;

                                // Welford variance adaptive early exit once clean (min 12 spp)
                                let luma = clamped_col.luma();
                                let delta = luma - mean_luma;
                                mean_luma += delta / (used as f32);
                                let delta2 = luma - mean_luma;
                                m2_luma += delta * delta2;

                                let min_adapt = max_samples.min(12);
                                if used >= min_adapt && adaptive_tol > 1e-5 && used.is_multiple_of(4)
                                {
                                    let var = m2_luma / ((used - 1) as f32);
                                    let std_err = (var / (used as f32)).sqrt();
                                    if std_err < adaptive_tol * (0.25 + mean_luma) {
                                        break;
                                    }
                                }
                            }

                            let avg = accum.scale((1.0 / (used as f32)) * exposure);
                            let idx = row_off + px;
                            s_rgb[idx] = avg.to_arr();
                            s_tag[idx] = if g_dep >= spec.render.max_dist * 0.99 {
                                MaterialTag::Sky as u8
                            } else {
                                MaterialTag::Solid as u8
                            };
                            s_alb[idx] = g_alb.to_srgb_u8();
                            s_nrm[idx] = [
                                (g_nrm.x.clamp(-1.0, 1.0) * 127.0).round() as i8,
                                (g_nrm.y.clamp(-1.0, 1.0) * 127.0).round() as i8,
                                (g_nrm.z.clamp(-1.0, 1.0) * 127.0).round() as i8,
                            ];
                            s_dep[idx] = g_dep;
                        }
                    }
                }
            });
        }
    });

    if spec.render.denoise && spec.render.samples >= 2 {
        denoise_atrous(&mut scratch.frame, &scratch.guides, &mut scratch.post, workers);
    }

    let bloom_strength = (spec.atmosphere.bloom_strength * 0.25).min(0.28);
    if bloom_strength > 1e-4 {
        let thresh = spec.atmosphere.bloom_threshold.max(1.20);
        add_dual_radius_bloom_hdr(
            &mut scratch.frame,
            &mut scratch.post,
            thresh,
            bloom_strength,
            2,
            8,
        );
    }

    tonemap_aces_and_grade(&mut scratch.frame, 0.14, 0.005);
}

/// Compile `SceneAccel` once and path-trace a still frame cleanly into `scratch.frame`.
pub fn render_pathtrace_still(
    spec: &SceneSpec,
    assets: Option<&AssetBank>,
    frame_idx: u32,
    threads: usize,
    scratch: &mut PathtraceScratch,
) {
    let accel = SceneAccel::compile(spec);
    render_pathtrace_with(spec, &accel, assets, frame_idx, threads, scratch);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::parse_scene;

    #[test]
    fn pathtrace_t1_matches_t4_sha256_bit_identically_with_glass_metal_terrain() {
        let src = r##"
            pipeline pathtrace
            render { width 64 height 36 samples 8 max_bounces 4 exposure 1.1 denoise false }
            camera { pos 0 2.4 5.5 target 0 1.0 0 fov 50 }
            light { dir 0.45 0.65 -0.60 cloud_coverage 0.35 }
            terrain { y -0.8 height 2.2 freq 0.14 octaves 4 snow_height 1.2 color "#3e4c3a" bump_amp 0.2 }
            sphere { pos -1.2 1.1 0 radius 0.75 color "#eef8ff" transmission 0.92 ior 1.52 roughness 0.04 absorption "#08302a" }
            torus { pos 1.2 1.0 0 major 0.65 minor 0.22 color "#e6b84c" metallic 0.95 roughness 0.18 }
            box { pos 0 1.4 -1.4 size 0.6 1.2 0.3 emissive 0.4 2.4 3.2 color "#20e0ff" }
        "##;
        let spec = parse_scene(src).expect("parse pathtrace test scene");
        let accel = SceneAccel::compile(&spec);

        let mut s1 = PathtraceScratch::new(64, 36);
        let mut s4 = PathtraceScratch::new(64, 36);
        render_pathtrace_into(&spec, &accel, 0, 1, &mut s1);
        render_pathtrace_into(&spec, &accel, 0, 4, &mut s4);

        assert_eq!(s1.frame.rgb, s4.frame.rgb);
        assert_eq!(s1.frame.sha256_srgb_hex(), s4.frame.sha256_srgb_hex());
        for px in &s1.frame.rgb {
            assert!(px[0].is_finite() && px[1].is_finite() && px[2].is_finite());
            assert!(px[0] >= 0.0 && px[1] >= 0.0 && px[2] >= 0.0);
        }
    }

    #[test]
    fn pathtrace_denoiser_godrays_and_aces_stay_deterministic_t1_t4() {
        let src = r##"
            pipeline pathtrace
            render { width 64 height 48 samples 8 max_bounces 4 exposure 1.25 denoise true }
            camera { pos 0 2.0 6.0 target 0 1.2 0 fov 52 }
            light { dir 0.3 0.55 -0.78 god_rays 0.8 cloud_coverage 0.4 }
            plane { y 0 color "#404550" wetness 0.6 roughness 0.3 bump_amp 0.2 }
            box { pos -1.2 1.5 0 size 1.0 3.0 1.0 color "#656d7a" bump_amp 0.3 }
            sphere { pos 1.1 0.8 0.5 radius 0.8 color "#ffffff" transmission 0.9 ior 1.5 }
        "##;
        let spec = parse_scene(src).expect("parse denoised volumetric test scene");
        let accel = SceneAccel::compile(&spec);

        let mut s1 = PathtraceScratch::new(64, 48);
        let mut s4 = PathtraceScratch::new(64, 48);
        render_pathtrace_into(&spec, &accel, 0, 1, &mut s1);
        render_pathtrace_into(&spec, &accel, 0, 4, &mut s4);

        assert_eq!(s1.frame.rgb, s4.frame.rgb);
        for px in &s1.frame.rgb {
            assert!(px[0].is_finite() && (0.0..=1.0).contains(&px[0]));
            assert!(px[1].is_finite() && (0.0..=1.0).contains(&px[1]));
            assert!(px[2].is_finite() && (0.0..=1.0).contains(&px[2]));
        }
    }

    #[test]
    fn pathtrace_triplanar_pbr_materials_render_deterministically() {
        let src = r##"
            pipeline pathtrace
            render { width 64 height 48 samples 4 max_bounces 3 denoise true }
            camera { pos 0 1.8 4.2 target 0 0.8 0 fov 50 }
            light { dir 0.4 0.7 -0.5 }
            plane { y 0 material "cobble_wet" wetness 0.55 }
            box { pos 0 1.0 0 size 1.6 1.6 1.6 round 0.06 material "brick_aged" }
        "##;
        let spec = parse_scene(src).expect("parse triplanar scene");
        let accel = SceneAccel::compile(&spec);
        let bank = AssetBank::builtin();
        let mut s1 = PathtraceScratch::new(64, 48);
        let mut s4 = PathtraceScratch::new(64, 48);
        render_pathtrace_with(&spec, &accel, Some(&bank), 0, 1, &mut s1);
        render_pathtrace_with(&spec, &accel, Some(&bank), 0, 4, &mut s4);
        assert_eq!(s1.frame.rgb, s4.frame.rgb);
    }

    #[test]
    fn fresnel_dielectric_and_schlick_stay_bounded() {
        for i in 0..=10 {
            let cos_t = i as f32 / 10.0;
            let fd = fresnel_dielectric(cos_t, 1.5);
            assert!((0.0..=1.0).contains(&fd));
            let fs = fresnel_schlick(cos_t, Rgb::splat(0.04));
            assert!((0.04..=1.0).contains(&fs.r));
        }
    }
}
