use std::f32::consts::{PI, TAU};

use crate::color::{fbm_2d, Rgb};
use crate::dsl::{BiomeConfig, BiomeKind, CsgOp, PrimitiveSpec, Shape, SurfacePattern};
use crate::math::{
    hash2i, hash_to_signed_f32, hash_to_unit_f32, smooth_max, smooth_min, splitmix64, Aabb, Vec3,
};

/// Result of an SDF evaluation carrying distance and surface albedo in `[0, 1]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SdfHit {
    pub dist: f32,
    pub albedo: f32,
}

impl SdfHit {
    pub const FAR: Self = Self {
        dist: 1e6,
        albedo: 1.0,
    };
}

/// Rich material payload evaluated on color & pathtrace ray hits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorSdfHit {
    pub dist: f32,
    pub color: Rgb,
    pub emissive: Rgb,
    pub roughness: f32,
    pub pattern: SurfacePattern,
    pub metallic: f32,
    pub ior: f32,
    pub transmission: f32,
    pub clearcoat: f32,
    pub absorption: Rgb,
    pub bump_amp: f32,
    pub bump_scale: f32,
    pub wetness: f32,
    pub snow_height: f32,
    pub terrain_seed: u32,
    pub material_id: u16,
}

impl ColorSdfHit {
    pub const FAR: Self = Self {
        dist: 1e6,
        color: Rgb::WHITE,
        emissive: Rgb::BLACK,
        roughness: 0.45,
        pattern: SurfacePattern::Solid,
        metallic: 0.0,
        ior: 1.5,
        transmission: 0.0,
        clearcoat: 0.0,
        absorption: Rgb::new(0.08, 0.04, 0.02),
        bump_amp: 0.0,
        bump_scale: 4.0,
        wetness: 0.0,
        snow_height: 1e6,
        terrain_seed: 1337,
        material_id: u16::MAX,
    };

    #[inline]
    pub fn from_prim(dist: f32, prim: &CompiledPrim) -> Self {
        let (snow_height, terrain_seed) = match prim.shape {
            Shape::Terrain {
                snow_height, seed, ..
            } => (snow_height, seed),
            _ => (1e6, 1337),
        };
        Self {
            dist,
            color: prim.color,
            emissive: prim.emissive,
            roughness: prim.roughness,
            pattern: prim.pattern,
            metallic: prim.metallic,
            ior: prim.ior,
            transmission: prim.transmission,
            clearcoat: prim.clearcoat,
            absorption: prim.absorption,
            bump_amp: prim.bump_amp,
            bump_scale: prim.bump_scale,
            wetness: prim.wetness,
            snow_height,
            terrain_seed,
            material_id: prim.material_id,
        }
    }
}

/// Precompiled primitive with precomputed Euler radians and inverse-normalized plane/shape data.
#[derive(Debug, Clone, Copy)]
pub struct CompiledPrim {
    pub shape: Shape,
    pub pos: Vec3,
    pub rot_rad: Vec3,
    pub has_rot: bool,
    pub op: CsgOp,
    pub repeat: Vec3,
    pub has_repeat: bool,
    pub albedo: f32,
    pub color: Rgb,
    pub emissive: Rgb,
    pub roughness: f32,
    pub pattern: SurfacePattern,
    pub metallic: f32,
    pub ior: f32,
    pub transmission: f32,
    pub clearcoat: f32,
    pub absorption: Rgb,
    pub bump_amp: f32,
    pub bump_scale: f32,
    pub wetness: f32,
    pub material_id: u16,
}

impl CompiledPrim {
    pub fn compile(spec: &PrimitiveSpec) -> Self {
        Self::compile_with_material(spec, u16::MAX)
    }

    pub fn compile_with_material(spec: &PrimitiveSpec, material_id: u16) -> Self {
        let deg_to_rad = PI / 180.0;
        let rot_rad = spec.rot_deg.scale(deg_to_rad);
        let has_rot = rot_rad.length_sq() > 1e-10;
        let has_repeat = spec.repeat.x > 0.0 || spec.repeat.y > 0.0 || spec.repeat.z > 0.0;
        Self {
            shape: spec.shape,
            pos: spec.pos,
            rot_rad,
            has_rot,
            op: spec.op,
            repeat: spec.repeat,
            has_repeat,
            albedo: spec.albedo,
            color: spec.color,
            emissive: spec.emissive,
            roughness: spec.roughness,
            pattern: spec.pattern,
            metallic: spec.metallic,
            ior: spec.ior,
            transmission: spec.transmission,
            clearcoat: spec.clearcoat,
            absorption: spec.absorption,
            bump_amp: spec.bump_amp,
            bump_scale: spec.bump_scale,
            wetness: spec.wetness,
            material_id,
        }
    }

    pub fn is_bounded(&self) -> bool {
        !self.has_repeat
            && !matches!(
                self.shape,
                Shape::Plane { .. } | Shape::Terrain { .. } | Shape::WaterPlane { .. }
            )
    }

    /// Compute a conservative world-space AABB for bounded primitives.
    pub fn world_aabb(&self) -> Option<Aabb> {
        if !self.is_bounded() {
            return None;
        }
        let local = match self.shape {
            Shape::Sphere { radius } => {
                // Sphere is rotationally invariant.
                return Some(Aabb::new(
                    self.pos.sub(Vec3::splat(radius)),
                    self.pos.add(Vec3::splat(radius)),
                ));
            }
            Shape::Box {
                half_extents,
                round,
            } => {
                let ext = half_extents.add(Vec3::splat(round));
                Aabb::new(ext.scale(-1.0), ext)
            }
            Shape::Capsule { a, b, radius } => {
                let lo = a.min(b).sub(Vec3::splat(radius));
                let hi = a.max(b).add(Vec3::splat(radius));
                Aabb::new(lo, hi)
            }
            Shape::Cylinder {
                radius,
                half_height,
            } => Aabb::new(
                Vec3::new(-radius, -half_height, -radius),
                Vec3::new(radius, half_height, radius),
            ),
            Shape::Cone { radius, height } => Aabb::new(
                Vec3::new(-radius, -0.5 * height, -radius),
                Vec3::new(radius, 0.5 * height, radius),
            ),
            Shape::Torus { major, minor } => {
                let r = major + minor;
                Aabb::new(Vec3::new(-r, -minor, -r), Vec3::new(r, minor, r))
            }
            Shape::Ellipsoid { radii } => Aabb::new(radii.scale(-1.0), radii),
            Shape::RoundCone { r1, r2, height } => {
                let r = r1.max(r2);
                let hy = 0.5 * height + r;
                Aabb::new(Vec3::new(-r, -hy, -r), Vec3::new(r, hy, r))
            }
            Shape::Plane { .. } | Shape::Terrain { .. } | Shape::WaterPlane { .. } => return None,
        };

        if !self.has_rot {
            return Some(Aabb::new(
                local.min.add(self.pos),
                local.max.add(self.pos),
            ));
        }

        let mut world = Aabb::EMPTY;
        for sx in [local.min.x, local.max.x] {
            for sy in [local.min.y, local.max.y] {
                for sz in [local.min.z, local.max.z] {
                    let c = Vec3::new(sx, sy, sz)
                        .rotate_euler(self.rot_rad)
                        .add(self.pos);
                    world.min = world.min.min(c);
                    world.max = world.max.max(c);
                }
            }
        }
        Some(world)
    }

    /// Evaluate exact signed distance of this primitive at world point `p`.
    #[inline]
    pub fn eval_dist(&self, p: Vec3) -> f32 {
        if let Shape::Plane { normal, offset } = self.shape {
            if !self.has_rot && !self.has_repeat {
                return p.dot(normal) + offset;
            }
        }

        let mut local = p.sub(self.pos);
        if self.has_repeat {
            if self.repeat.x > 0.0 {
                local.x -= self.repeat.x * (local.x / self.repeat.x).round();
            }
            if self.repeat.y > 0.0 {
                local.y -= self.repeat.y * (local.y / self.repeat.y).round();
            }
            if self.repeat.z > 0.0 {
                local.z -= self.repeat.z * (local.z / self.repeat.z).round();
            }
        }
        if self.has_rot {
            local = local.inv_rotate_euler(self.rot_rad);
        }

        eval_shape(self.shape, local)
    }
}

#[inline]
pub fn eval_shape(shape: Shape, p: Vec3) -> f32 {
    match shape {
        Shape::Sphere { radius } => p.length() - radius,
        Shape::Box {
            half_extents,
            round,
        } => sd_box(p, half_extents) - round,
        Shape::Capsule { a, b, radius } => sd_capsule(p, a, b, radius),
        Shape::Cylinder {
            radius,
            half_height,
        } => sd_cylinder(p, radius, half_height),
        Shape::Cone { radius, height } => sd_cone(p, radius, height),
        Shape::Plane { normal, offset } => p.dot(normal) + offset,
        Shape::Torus { major, minor } => {
            let q = (p.x * p.x + p.z * p.z).sqrt() - major;
            (q * q + p.y * p.y).sqrt() - minor
        }
        Shape::Ellipsoid { radii } => {
            let rx = radii.x.max(1e-4);
            let ry = radii.y.max(1e-4);
            let rz = radii.z.max(1e-4);
            let k0 = Vec3::new(p.x / rx, p.y / ry, p.z / rz).length();
            let k1 = Vec3::new(p.x / (rx * rx), p.y / (ry * ry), p.z / (rz * rz)).length();
            if k1 > 1e-8 {
                k0 * (k0 - 1.0) / k1
            } else {
                -rx.min(ry).min(rz)
            }
        }
        Shape::RoundCone { r1, r2, height } => sd_round_cone(p, r1, r2, height),
        Shape::Terrain {
            height,
            freq,
            octaves,
            snow_height: _,
            seed,
        } => {
            let max_peak = height * 0.70;
            if p.y > max_peak + 0.35 {
                return (p.y - max_peak) * 0.52;
            }
            let h = terrain_height(p.x, p.z, height, freq, octaves, seed);
            (p.y - h) * 0.52
        }
        Shape::WaterPlane {
            y,
            wave_amp,
            wave_freq,
            seed,
        } => {
            let max_wave = y + wave_amp * 0.90;
            if p.y > max_wave + 0.12 {
                return (p.y - max_wave) * 0.72;
            }
            let wy = water_wave_height(p.x, p.z, wave_amp, wave_freq, seed);
            (p.y - (y + wy)) * 0.72
        }
    }
}

#[inline]
pub fn terrain_height(x: f32, z: f32, height: f32, freq: f32, octaves: u32, seed: u32) -> f32 {
    let oct = octaves.clamp(1, 4);
    let n1 = fbm_2d(x * freq, z * freq, oct, seed);
    let ridge =
        1.0 - (fbm_2d(x * freq * 1.45 + 13.7, z * freq * 1.45 - 7.3, 2, seed ^ 0x51a7) * 2.0 - 1.0).abs();
    let blended = 0.56 * n1 + 0.44 * ridge * ridge;
    (blended - 0.32) * height
}

#[inline]
pub fn water_wave_height(x: f32, z: f32, amp: f32, freq: f32, seed: u32) -> f32 {
    if amp <= 1e-6 {
        return 0.0;
    }
    let w1 = (x * freq + z * freq * 0.42).sin();
    let w2 = (z * freq * 1.35 - x * freq * 0.68 + 1.1).sin();
    let chop = fbm_2d(x * freq * 0.75, z * freq * 0.75, 3, seed) - 0.5;
    amp * (0.45 * w1 + 0.30 * w2 + 0.55 * chop)
}

#[inline]
pub fn sd_round_cone(p: Vec3, r1: f32, r2: f32, h: f32) -> f32 {
    let qx = (p.x * p.x + p.z * p.z).sqrt();
    let qy = p.y + 0.5 * h;
    let b = (r1 - r2) / h.max(1e-5);
    if b >= 1.0 {
        return (qx * qx + qy * qy).sqrt() - r1;
    }
    if b <= -1.0 {
        return (qx * qx + (qy - h) * (qy - h)).sqrt() - r2;
    }
    let a = (1.0 - b * b).max(0.0).sqrt();
    let k = qx * (-b) + qy * a;
    if k < 0.0 {
        (qx * qx + qy * qy).sqrt() - r1
    } else if k > a * h {
        (qx * qx + (qy - h) * (qy - h)).sqrt() - r2
    } else {
        qx * a + qy * b - r1
    }
}

#[inline]
pub fn sd_box(p: Vec3, half_extents: Vec3) -> f32 {
    let q = p.abs().sub(half_extents);
    q.max(Vec3::ZERO).length() + q.max_component().min(0.0)
}

#[inline]
pub fn sd_capsule(p: Vec3, a: Vec3, b: Vec3, radius: f32) -> f32 {
    let pa = p.sub(a);
    let ba = b.sub(a);
    let denom = ba.dot(ba);
    let h = if denom > 1e-12 {
        (pa.dot(ba) / denom).clamp(0.0, 1.0)
    } else {
        0.0
    };
    pa.sub(ba.scale(h)).length() - radius
}

#[inline]
pub fn sd_cylinder(p: Vec3, radius: f32, half_height: f32) -> f32 {
    let d_xz = (p.x * p.x + p.z * p.z).sqrt() - radius;
    let d_y = p.y.abs() - half_height;
    let out_xz = d_xz.max(0.0);
    let out_y = d_y.max(0.0);
    (out_xz * out_xz + out_y * out_y).sqrt() + d_xz.max(d_y).min(0.0)
}

/// Exact SDF for a capped upright cone centered vertically on `[-height/2, +height/2]`,
/// tip at `(0, +height/2)` and base disc of `radius` at `y = -height/2`.
#[inline]
pub fn sd_cone(p: Vec3, radius: f32, height: f32) -> f32 {
    let r = (p.x * p.x + p.z * p.z).sqrt();
    let wy = p.y - 0.5 * height; // tip is at wy = 0, base at wy = -height

    // Slant segment from (0, 0) to (radius, -height)
    let slant_len_sq = (radius * radius) + (height * height);
    let t = ((r * radius - wy * height) / slant_len_sq).clamp(0.0, 1.0);
    let ax = r - radius * t;
    let ay = wy + height * t;
    let d_slant_sq = ax * ax + ay * ay;

    // Base disc segment from (0, -height) to (radius, -height)
    let bx = (r - radius).max(0.0);
    let by = wy + height;
    let d_base_sq = bx * bx + by * by;

    let min_sq = d_slant_sq.min(d_base_sq);
    let interior_check = (height * r + radius * wy).max(-wy - height);
    let sign = if interior_check < 0.0 { -1.0 } else { 1.0 };
    sign * min_sq.sqrt()
}

/// Combine an accumulated hit with a primitive distance using its CSG operator.
#[inline]
pub fn apply_csg(acc: SdfHit, prim_dist: f32, prim_albedo: f32, op: CsgOp) -> SdfHit {
    match op {
        CsgOp::Union => {
            if prim_dist < acc.dist {
                SdfHit {
                    dist: prim_dist,
                    albedo: prim_albedo,
                }
            } else {
                acc
            }
        }
        CsgOp::SmoothUnion(k) => {
            let d = smooth_min(acc.dist, prim_dist, k);
            let h = if k > 1e-6 {
                (0.5 + 0.5 * (acc.dist - prim_dist) / k).clamp(0.0, 1.0)
            } else if prim_dist < acc.dist {
                1.0
            } else {
                0.0
            };
            SdfHit {
                dist: d,
                albedo: acc.albedo + (prim_albedo - acc.albedo) * h,
            }
        }
        CsgOp::Subtract => {
            let neg = -prim_dist;
            if neg > acc.dist {
                SdfHit {
                    dist: neg,
                    albedo: acc.albedo,
                }
            } else {
                acc
            }
        }
        CsgOp::SmoothSubtract(k) => {
            let d = smooth_max(acc.dist, -prim_dist, k);
            SdfHit {
                dist: d,
                albedo: acc.albedo,
            }
        }
    }
}

/// Combine a full-color accumulated hit with a primitive hit & material using its CSG operator.
#[inline]
pub fn apply_csg_color(acc: ColorSdfHit, prim_dist: f32, prim: &CompiledPrim) -> ColorSdfHit {
    match prim.op {
        CsgOp::Union => {
            if prim_dist < acc.dist {
                ColorSdfHit::from_prim(prim_dist, prim)
            } else {
                acc
            }
        }
        CsgOp::SmoothUnion(k) => {
            let d = smooth_min(acc.dist, prim_dist, k);
            let h = if k > 1e-6 {
                (0.5 + 0.5 * (acc.dist - prim_dist) / k).clamp(0.0, 1.0)
            } else if prim_dist < acc.dist {
                1.0
            } else {
                0.0
            };
            let (prim_snow, prim_seed) = match prim.shape {
                Shape::Terrain {
                    snow_height, seed, ..
                } => (snow_height, seed),
                _ => (1e6, 1337),
            };
            ColorSdfHit {
                dist: d,
                color: acc.color.lerp(prim.color, h),
                emissive: acc.emissive.lerp(prim.emissive, h),
                roughness: acc.roughness + (prim.roughness - acc.roughness) * h,
                pattern: if h >= 0.5 { prim.pattern } else { acc.pattern },
                metallic: acc.metallic + (prim.metallic - acc.metallic) * h,
                ior: acc.ior + (prim.ior - acc.ior) * h,
                transmission: acc.transmission + (prim.transmission - acc.transmission) * h,
                clearcoat: acc.clearcoat + (prim.clearcoat - acc.clearcoat) * h,
                absorption: acc.absorption.lerp(prim.absorption, h),
                bump_amp: acc.bump_amp + (prim.bump_amp - acc.bump_amp) * h,
                bump_scale: acc.bump_scale + (prim.bump_scale - acc.bump_scale) * h,
                wetness: acc.wetness + (prim.wetness - acc.wetness) * h,
                snow_height: if h >= 0.5 { prim_snow } else { acc.snow_height },
                terrain_seed: if h >= 0.5 {
                    prim_seed
                } else {
                    acc.terrain_seed
                },
                material_id: if h >= 0.5 {
                    prim.material_id
                } else {
                    acc.material_id
                },
            }
        }
        CsgOp::Subtract => {
            let neg = -prim_dist;
            if neg > acc.dist {
                ColorSdfHit { dist: neg, ..acc }
            } else {
                acc
            }
        }
        CsgOp::SmoothSubtract(k) => ColorSdfHit {
            dist: smooth_max(acc.dist, -prim_dist, k),
            ..acc
        },
    }
}

/// Map procedural biome distance & albedo into a rich color/emissive material palette.
#[inline]
pub fn color_hit_for_biome(kind: BiomeKind, hit: SdfHit) -> ColorSdfHit {
    let (color, emissive, roughness, pattern) = match kind {
        BiomeKind::None => (Rgb::splat(hit.albedo), Rgb::BLACK, 0.5, SurfacePattern::Solid),
        BiomeKind::Forest => {
            if hit.albedo < 0.42 {
                (Rgb::new(0.18, 0.10, 0.05), Rgb::BLACK, 0.85, SurfacePattern::Fbm)
            } else if hit.albedo < 0.70 {
                (Rgb::new(0.07, 0.24, 0.07), Rgb::BLACK, 0.80, SurfacePattern::Fbm)
            } else {
                (Rgb::new(0.08, 0.36, 0.14), Rgb::BLACK, 0.65, SurfacePattern::Fbm)
            }
        }
        BiomeKind::Tunnel => {
            if hit.albedo > 0.80 {
                (
                    Rgb::new(0.25, 0.85, 1.0),
                    Rgb::new(0.12, 0.65, 1.05),
                    0.22,
                    SurfacePattern::Grid,
                )
            } else {
                (Rgb::new(0.16, 0.20, 0.28), Rgb::BLACK, 0.55, SurfacePattern::Grid)
            }
        }
        BiomeKind::Rain => {
            if hit.albedo > 0.80 {
                (
                    Rgb::new(0.62, 0.82, 1.05),
                    Rgb::new(0.10, 0.22, 0.45),
                    0.15,
                    SurfacePattern::Solid,
                )
            } else {
                (Rgb::new(0.06, 0.09, 0.14), Rgb::BLACK, 0.18, SurfacePattern::Solid)
            }
        }
        BiomeKind::Monolith => {
            if hit.albedo > 0.72 {
                (Rgb::new(0.20, 0.22, 0.30), Rgb::BLACK, 0.30, SurfacePattern::Fbm)
            } else {
                (Rgb::new(0.56, 0.40, 0.22), Rgb::BLACK, 0.82, SurfacePattern::Fbm)
            }
        }
    };
    ColorSdfHit {
        dist: hit.dist,
        color,
        emissive,
        roughness,
        pattern,
        metallic: 0.0,
        ior: 1.5,
        transmission: 0.0,
        clearcoat: 0.0,
        absorption: ColorSdfHit::FAR.absorption,
        bump_amp: 0.0,
        bump_scale: 4.0,
        wetness: 0.0,
        snow_height: 1e6,
        terrain_seed: 1337,
        material_id: u16::MAX,
    }
}

/// Time/phase context passed into procedural biome evaluation so wind & rain animate seamlessly.
#[derive(Debug, Clone, Copy)]
pub struct AnimTime {
    /// Periodic phase in `[0, 1)` when looping, or fractional cycle count when continuous.
    pub phase: f32,
    /// Elapsed seconds (`frame / fps`).
    pub seconds: f32,
    pub looping: bool,
}

impl AnimTime {
    #[inline]
    pub fn wave(self, cycles_per_loop: i32, freq_hz: f32, offset: f32) -> f32 {
        let angle = if self.looping {
            TAU * (cycles_per_loop as f32) * self.phase + offset
        } else {
            TAU * freq_hz * self.seconds + offset
        };
        angle.sin()
    }
}

/// Evaluate procedural infinite domain-repeated biome fields in O(1) memory with
/// 3x3 neighbor cell checking so there are ZERO seam artifacts at cell boundaries.
pub fn eval_biome(biome: &BiomeConfig, p: Vec3, anim: AnimTime) -> SdfHit {
    match biome.kind {
        BiomeKind::None => SdfHit::FAR,
        BiomeKind::Forest => eval_forest_biome(biome, p, anim),
        BiomeKind::Tunnel => eval_tunnel_biome(biome, p),
        BiomeKind::Rain => eval_rain_biome(biome, p, anim),
        BiomeKind::Monolith => eval_monolith_biome(biome, p),
    }
}

#[inline]
fn forest_path_center_x(z: f32) -> f32 {
    1.7 * (0.14 * z).sin() + 0.75 * (0.065 * z).cos()
}

#[inline]
fn forest_ground_height(biome: &BiomeConfig, x: f32, z: f32) -> f32 {
    let path_dx = x - forest_path_center_x(z);
    let path_groove = 0.14 / (1.0 + 0.45 * path_dx * path_dx);
    let rolling = 0.22 * (0.21 * x).sin() * (0.19 * z).cos()
        + 0.09 * (0.53 * x + 0.41 * z).sin();
    biome.ground_y + rolling - path_groove
}

fn eval_forest_biome(biome: &BiomeConfig, p: Vec3, anim: AnimTime) -> SdfHit {
    let cell = biome.cell_size;
    let ground_y = forest_ground_height(biome, p.x, p.z);
    let d_ground = (p.y - ground_y) * 0.90;
    let path_dx = (p.x - forest_path_center_x(p.z)).abs();
    let ground_albedo = if path_dx < biome.corridor_width * 0.55 {
        0.78
    } else {
        0.52
    };
    let mut best = SdfHit {
        dist: d_ground,
        albedo: ground_albedo,
    };

    // Quick vertical slab prune: trees never exceed `ground_y + 8.8` in height.
    let max_tree_top = biome.ground_y + 8.8;
    if p.y - max_tree_top >= best.dist {
        return best;
    }

    let cx = (p.x / cell).floor() as i32;
    let cz = (p.z / cell).floor() as i32;
    let jitter_limit = cell * 0.24;
    let max_canopy_w = (cell * 0.30).min(1.45);
    let max_lean = (cell * 0.05).min(0.22);
    let max_sway = (biome.wind.abs() * 0.16).min(cell * 0.07);
    let max_tree_reach = max_canopy_w + max_lean + max_sway + 0.32;
    let seed64 = (biome.seed as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);

    // Precompute global wind basis once per eval (zero per-cell trig).
    let (wind_sin, wind_cos) = if biome.wind.abs() > 1e-4 {
        let angle = if anim.looping {
            TAU * anim.phase
        } else {
            TAU * 0.35 * anim.seconds
        };
        angle.sin_cos()
    } else {
        (0.0, 1.0)
    };
    let sway_amp = (biome.wind * 0.16).clamp(-cell * 0.07, cell * 0.07);

    // Pre-prune neighbor rows/columns whose closest possible tree boundary is >= best.dist.
    let cell_reach = jitter_limit + max_tree_reach;
    for dz in -1..=1 {
        let iz = cz + dz;
        let cell_z_lo = (iz as f32 + 0.5) * cell - cell_reach;
        let cell_z_hi = (iz as f32 + 0.5) * cell + cell_reach;
        let dz_min = if p.z < cell_z_lo {
            cell_z_lo - p.z
        } else if p.z > cell_z_hi {
            p.z - cell_z_hi
        } else {
            0.0
        };
        if dz_min >= best.dist {
            continue;
        }

        for dx in -1..=1 {
            let ix = cx + dx;
            let cell_x_lo = (ix as f32 + 0.5) * cell - cell_reach;
            let cell_x_hi = (ix as f32 + 0.5) * cell + cell_reach;
            let dx_min = if p.x < cell_x_lo {
                cell_x_lo - p.x
            } else if p.x > cell_x_hi {
                p.x - cell_x_hi
            } else {
                0.0
            };
            if dx_min >= best.dist {
                continue;
            }

            let key = (((ix as u32) as u64) << 32) | ((iz as u32) as u64);
            let h = splitmix64(key ^ seed64);
            let density_u = ((h & 0xFFFF) as f32) * (1.0 / 65536.0);
            if density_u > biome.density {
                continue;
            }

            let jx = ((((h >> 16) & 0x3FF) as f32) * (2.0 / 1023.0)) - 1.0;
            let jz = ((((h >> 26) & 0x3FF) as f32) * (2.0 / 1023.0)) - 1.0;
            let tx = (ix as f32 + 0.5) * cell + jx * jitter_limit;
            let tz = (iz as f32 + 0.5) * cell + jz * jitter_limit;

            let rx = p.x - tx;
            let rz = p.z - tz;
            let limit = best.dist + max_tree_reach;
            if limit <= 0.0 || (rx * rx + rz * rz) >= limit * limit {
                continue;
            }

            if (tx - forest_path_center_x(tz)).abs() < biome.corridor_width {
                continue;
            }

            let u_h = (((h >> 36) & 0x3FF) as f32) * (1.0 / 1023.0);
            let u_r = (((h >> 46) & 0x3FF) as f32) * (1.0 / 1023.0);
            let s_lx = ((((h >> 56) & 0xF) as f32) * (2.0 / 15.0)) - 1.0;
            let s_lz = ((((h >> 60) & 0xF) as f32) * (2.0 / 15.0)) - 1.0;

            let base_y = biome.ground_y - 0.25;
            let tree_h = 3.8 + u_h * 3.6;
            if p.y - (base_y + tree_h + 0.25) >= best.dist {
                continue;
            }

            let trunk_r = 0.14 + u_r * 0.13;
            let lean_x = s_lx * max_lean;
            let lean_z = s_lz * max_lean;
            let sway = sway_amp * (s_lx * wind_cos + s_lz * wind_sin);

            // Height fraction along tree for unified lean/sway shear (preserves continuous SDF)
            let h_frac = ((p.y - base_y) / tree_h).clamp(0.0, 1.0);
            let qx = rx - (lean_x + sway) * h_frac;
            let qz = rz - (lean_z + 0.5 * sway) * h_frac;
            let r_xz = (qx * qx + qz * qz).sqrt();

            // Trunk capped cylinder (in lower 58% of tree)
            let trunk_h = tree_h * 0.58;
            let trunk_dx = r_xz - trunk_r;
            let trunk_dy = (p.y - (base_y + 0.5 * trunk_h)).abs() - 0.5 * trunk_h;
            let d_trunk = trunk_dx.max(0.0).hypot(trunk_dy.max(0.0)) + trunk_dx.max(trunk_dy).min(0.0);
            if d_trunk < best.dist {
                best = SdfHit {
                    dist: d_trunk,
                    albedo: 0.34,
                };
            }

            // Conifer canopy cone (upper 70% of tree) computed directly from shared `r_xz`!
            let canopy_w = (cell * 0.30).min(0.90 + u_h * 0.55);
            let crown_h = tree_h * 0.72;
            let crown_top_y = base_y + tree_h;
            let wy = p.y - crown_top_y; // 0 at tip, -crown_h at base
            let slant_len_sq = canopy_w * canopy_w + crown_h * crown_h;
            let t = ((r_xz * canopy_w - wy * crown_h) / slant_len_sq).clamp(0.0, 1.0);
            let ax = r_xz - canopy_w * t;
            let ay = wy + crown_h * t;
            let bx = (r_xz - canopy_w).max(0.0);
            let by = wy + crown_h;
            let d_canopy_mag = (ax * ax + ay * ay).min(bx * bx + by * by).sqrt();
            let d_canopy = if (crown_h * r_xz + canopy_w * wy).max(-wy - crown_h) < 0.0 {
                -d_canopy_mag
            } else {
                d_canopy_mag
            };
            // Subtle tiered conifer bough notch (branchless triangle wave — zero trig).
            let tier_pos = (p.y - base_y) * 0.85 + u_r;
            let tier_tri = (tier_pos - tier_pos.floor() - 0.5).abs() - 0.25;
            let d_crown = (d_canopy + 0.16 * tier_tri) * 0.90;
            if d_crown < best.dist {
                best = SdfHit {
                    dist: d_crown,
                    albedo: 0.86,
                };
            }
        }
    }

    best
}

fn eval_tunnel_biome(biome: &BiomeConfig, p: Vec3) -> SdfHit {
    let period = biome.cell_size.max(2.0);
    let cz = (p.z / period).floor() as i32;
    let half_w = biome.corridor_width;
    let ceil_y = biome.ground_y + half_w * 1.45;
    let mid_y = 0.5 * (biome.ground_y + ceil_y);
    let half_h = 0.5 * (ceil_y - biome.ground_y);

    // Outer solid enclosing the tunnel void: negative interior of corridor channel.
    let inner_box = sd_box(
        Vec3::new(p.x, p.y - mid_y, 0.0),
        Vec3::new(half_w, half_h, 1e4),
    );
    let wall_albedo = if p.y < biome.ground_y + 0.08 {
        0.55
    } else {
        0.42
    };
    let mut best = SdfHit {
        dist: -inner_box,
        albedo: wall_albedo,
    };

    // Repeating floor curb / track rails along Z for strong perspective cues.
    let rail_l = sd_box(
        Vec3::new(p.x + half_w * 0.58, p.y - (biome.ground_y + 0.08), 0.0),
        Vec3::new(0.11, 0.08, 1e4),
    );
    let rail_r = sd_box(
        Vec3::new(p.x - half_w * 0.58, p.y - (biome.ground_y + 0.08), 0.0),
        Vec3::new(0.11, 0.08, 1e4),
    );
    let d_rails = rail_l.min(rail_r);
    if d_rails < best.dist {
        best = SdfHit {
            dist: d_rails,
            albedo: 0.92,
        };
    }

    // Check 3 neighbor Z-slices so rib bevels & cutouts stay 100% seam-free.
    for dz in -1..=1 {
        let iz = cz + dz;
        let z_center = (iz as f32 + 0.5) * period;
        let lz = p.z - z_center;
        if lz.abs() - (period * 0.6) >= best.dist {
            continue;
        }

        // Brutalist arch rib frame
        let rib_outer = sd_box(
            Vec3::new(p.x, p.y - mid_y, lz),
            Vec3::new(half_w + 0.4, half_h + 0.4, 0.36),
        );
        let rib_cutout = sd_box(
            Vec3::new(p.x, p.y - (mid_y - 0.12), lz),
            Vec3::new(half_w - 0.38, half_h - 0.30, 0.65),
        );
        let d_rib = rib_outer.max(-rib_cutout);
        if d_rib < best.dist {
            best = SdfHit {
                dist: d_rib,
                albedo: 0.95,
            };
        }

        // Overhead skylight slot carved into the ceiling between ribs (every slice)
        let sky_cut = sd_box(
            Vec3::new(p.x, p.y - (ceil_y + 0.25), lz - period * 0.45),
            Vec3::new(half_w * 0.42, 0.55, period * 0.16),
        );
        best.dist = smooth_max(best.dist, -sky_cut, 0.08);
    }

    best
}

fn eval_rain_biome(biome: &BiomeConfig, p: Vec3, anim: AnimTime) -> SdfHit {
    // Rippling dark wet ground plane
    let r_origin = (p.x * p.x + p.z * p.z).sqrt();
    let ripple_phase = if anim.looping {
        TAU * 2.0 * anim.phase
    } else {
        TAU * 0.75 * anim.seconds
    };
    let ripple = 0.025 * (r_origin * 2.8 - ripple_phase).sin() / (1.0 + 0.12 * r_origin * r_origin);
    let d_ground = p.y - (biome.ground_y + ripple);
    let mut best = SdfHit {
        dist: d_ground,
        albedo: 0.42,
    };

    // Infinite 3D rain streak lattice scrolling downward cleanly by integer cell periods per loop!
    let rx = 2.6f32;
    let ry = 3.2f32;
    let rz = 2.6f32;
    let fall_offset = if anim.looping {
        anim.phase * ry * 4.0
    } else {
        anim.seconds * 3.2
    };
    let wind_shear = biome.wind * 0.18;
    let ps = Vec3::new(p.x - wind_shear * p.y, p.y + fall_offset, p.z);

    let cx = (ps.x / rx).floor() as i32;
    let cy = (ps.y / ry).floor() as i32;
    let cz = (ps.z / rz).floor() as i32;

    let jx_lim = rx * 0.22;
    let jy_lim = ry * 0.16;
    let jz_lim = rz * 0.22;
    let reach_xz = jx_lim + (wind_shear * 0.25).abs() + 0.04;
    let reach_y = jy_lim + 0.36;
    let seed64 = (biome.seed as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);

    for dz in -1..=1 {
        let iz = cz + dz;
        let z_lo = (iz as f32 + 0.5) * rz - reach_xz;
        let z_hi = (iz as f32 + 0.5) * rz + reach_xz;
        let dz_min = if ps.z < z_lo {
            z_lo - ps.z
        } else if ps.z > z_hi {
            ps.z - z_hi
        } else {
            0.0
        };
        if dz_min >= best.dist {
            continue;
        }

        for dx in -1..=1 {
            let ix = cx + dx;
            let x_lo = (ix as f32 + 0.5) * rx - reach_xz;
            let x_hi = (ix as f32 + 0.5) * rx + reach_xz;
            let dx_min = if ps.x < x_lo {
                x_lo - ps.x
            } else if ps.x > x_hi {
                ps.x - x_hi
            } else {
                0.0
            };
            if dx_min >= best.dist {
                continue;
            }

            let col_key = (((ix as u32) as u64) << 32) | ((iz as u32) as u64);
            let h_col = splitmix64(col_key ^ seed64);
            if ((h_col & 0xFFFF) as f32) * (1.0 / 65536.0) > biome.density {
                continue;
            }

            for dy in -1..=1 {
                let iy = cy + dy;
                let y_lo = (iy as f32 + 0.5) * ry - reach_y;
                let y_hi = (iy as f32 + 0.5) * ry + reach_y;
                let dy_min = if ps.y < y_lo {
                    y_lo - ps.y
                } else if ps.y > y_hi {
                    ps.y - y_hi
                } else {
                    0.0
                };
                if dy_min >= best.dist {
                    continue;
                }

                let h = splitmix64(h_col ^ ((iy as u32 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)));
                let u0 = ((((h & 0x3FF) as f32) * (2.0 / 1023.0)) - 1.0) * jx_lim;
                let u1 = (((((h >> 10) & 0x3FF) as f32) * (2.0 / 1023.0)) - 1.0) * jy_lim;
                let u2 = (((((h >> 20) & 0x3FF) as f32) * (2.0 / 1023.0)) - 1.0) * jz_lim;

                let ox = (ix as f32 + 0.5) * rx + u0;
                let oy = (iy as f32 + 0.5) * ry + u1;
                let oz = (iz as f32 + 0.5) * rz + u2;

                let q = Vec3::new(ps.x - ox, ps.y - oy, ps.z - oz);
                let bound = best.dist + 0.36;
                if bound <= 0.0 || q.length_sq() >= bound * bound {
                    continue;
                }
                let d_drop = sd_capsule(
                    q,
                    Vec3::new(-wind_shear * 0.25, -0.36, 0.0),
                    Vec3::new(wind_shear * 0.25, 0.36, 0.0),
                    0.042,
                );
                if d_drop < best.dist {
                    best = SdfHit {
                        dist: d_drop,
                        albedo: 1.0,
                    };
                }
            }
        }
    }

    best
}

fn eval_monolith_biome(biome: &BiomeConfig, p: Vec3) -> SdfHit {
    // Wind-carved desert plain
    let dune = 0.06 * (0.45 * p.x + 0.22 * p.z).sin();
    let d_ground = (p.y - (biome.ground_y + dune)) * 0.94;
    let mut best = SdfHit {
        dist: d_ground,
        albedo: 0.62,
    };

    // Distant perimeter monolith pillars leaving center radius < 7.5 clear for hero sculpture.
    let cell = biome.cell_size.max(5.0);
    let cx = (p.x / cell).floor() as i32;
    let cz = (p.z / cell).floor() as i32;
    for dz in -1..=1 {
        for dx in -1..=1 {
            let ix = cx + dx;
            let iz = cz + dz;
            let h = hash2i(ix, iz, biome.seed);
            if hash_to_unit_f32(h) > biome.density * 0.45 {
                continue;
            }
            let px = (ix as f32 + 0.5) * cell + hash_to_signed_f32(h.rotate_left(5)) * cell * 0.22;
            let pz = (iz as f32 + 0.5) * cell + hash_to_signed_f32(h.rotate_left(11)) * cell * 0.22;
            if (px * px + pz * pz).sqrt() < 7.5 {
                continue;
            }
            let h_col = 2.4 + hash_to_unit_f32(h.rotate_left(19)) * 4.5;
            let w_col = 0.35 + hash_to_unit_f32(h.rotate_left(23)) * 0.35;
            let q = Vec3::new(p.x - px, p.y - (biome.ground_y + 0.5 * h_col), p.z - pz);
            let d_pillar = sd_box(q, Vec3::new(w_col, 0.5 * h_col, w_col));
            if d_pillar < best.dist {
                best = SdfHit {
                    dist: d_pillar,
                    albedo: 0.85,
                };
            }
        }
    }

    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytic_primitives_match_known_distances() {
        assert!((eval_shape(Shape::Sphere { radius: 2.0 }, Vec3::new(3.0, 0.0, 0.0)) - 1.0).abs() < 1e-6);
        assert!((eval_shape(Shape::Sphere { radius: 2.0 }, Vec3::ZERO) + 2.0).abs() < 1e-6);

        let b = Shape::Box {
            half_extents: Vec3::new(1.0, 2.0, 3.0),
            round: 0.0,
        };
        assert!((eval_shape(b, Vec3::new(0.0, 0.0, 0.0)) + 1.0).abs() < 1e-6);
        assert!((eval_shape(b, Vec3::new(2.0, 0.0, 0.0)) - 1.0).abs() < 1e-6);

        let c = Shape::Cone {
            radius: 1.0,
            height: 2.0,
        };
        // Tip at (0, +1, 0), base at y = -1.
        assert!((eval_shape(c, Vec3::new(0.0, 2.0, 0.0)) - 1.0).abs() < 1e-5);
        assert!((eval_shape(c, Vec3::new(0.0, -2.5, 0.0)) - 1.5).abs() < 1e-5);
        assert!(eval_shape(c, Vec3::new(0.0, -0.2, 0.0)) < 0.0);
    }

    #[test]
    fn infinite_biomes_have_zero_seams_at_cell_boundaries() {
        let anim = AnimTime {
            phase: 0.25,
            seconds: 1.0,
            looping: true,
        };
        let forest = BiomeConfig {
            kind: BiomeKind::Forest,
            seed: 1337,
            density: 1.0,
            wind: 0.5,
            cell_size: 4.0,
            corridor_width: 1.0,
            ground_y: 0.0,
        };
        let tunnel = BiomeConfig {
            kind: BiomeKind::Tunnel,
            seed: 42,
            density: 1.0,
            wind: 0.0,
            cell_size: 4.0,
            corridor_width: 2.5,
            ground_y: 0.0,
        };
        let rain = BiomeConfig {
            kind: BiomeKind::Rain,
            seed: 99,
            density: 1.0,
            wind: 0.4,
            cell_size: 2.6,
            corridor_width: 2.0,
            ground_y: 0.0,
        };

        let eps = 1e-3f32;
        for biome in [&forest, &tunnel, &rain] {
            for i in -20..=20 {
                // Sample right across cell boundaries along x and z and y.
                let b_x = (i as f32) * biome.cell_size;
                let p_minus = Vec3::new(b_x - eps, 1.5, 3.2);
                let p_plus = Vec3::new(b_x + eps, 1.5, 3.2);
                let d1 = eval_biome(biome, p_minus, anim).dist;
                let d2 = eval_biome(biome, p_plus, anim).dist;
                assert!(
                    (d1 - d2).abs() <= 2.5 * eps + 1e-4,
                    "x-boundary seam detected in {:?} at x={}: d1={} d2={}",
                    biome.kind,
                    b_x,
                    d1,
                    d2
                );

                let b_z = (i as f32) * biome.cell_size;
                let pz_minus = Vec3::new(2.7, 1.5, b_z - eps);
                let pz_plus = Vec3::new(2.7, 1.5, b_z + eps);
                let dz1 = eval_biome(biome, pz_minus, anim).dist;
                let dz2 = eval_biome(biome, pz_plus, anim).dist;
                assert!(
                    (dz1 - dz2).abs() <= 2.5 * eps + 1e-4,
                    "z-boundary seam detected in {:?} at z={}: d1={} d2={}",
                    biome.kind,
                    b_z,
                    dz1,
                    dz2
                );
            }
        }
    }
}
