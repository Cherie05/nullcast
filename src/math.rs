use std::f32::consts::{PI, TAU};

/// Deterministic 3D vector (`f32`) for analytic SDFs, raymarching, and camera math.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);
    pub const ONE: Self = Self::new(1.0, 1.0, 1.0);
    pub const X: Self = Self::new(1.0, 0.0, 0.0);
    pub const Y: Self = Self::new(0.0, 1.0, 0.0);
    pub const Z: Self = Self::new(0.0, 0.0, 1.0);

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub const fn splat(v: f32) -> Self {
        Self { x: v, y: v, z: v }
    }

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }

    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, rhs: Self) -> Self {
        Self::new(self.x * rhs.x, self.y * rhs.y, self.z * rhs.z)
    }

    #[inline]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        // Fixed evaluation order for cross-thread determinism.
        (self.x * rhs.x) + (self.y * rhs.y) + (self.z * rhs.z)
    }

    #[inline]
    pub fn cross(self, rhs: Self) -> Self {
        Self::new(
            self.y * rhs.z - self.z * rhs.y,
            self.z * rhs.x - self.x * rhs.z,
            self.x * rhs.y - self.y * rhs.x,
        )
    }

    #[inline]
    pub fn length_sq(self) -> f32 {
        self.dot(self)
    }

    #[inline]
    pub fn length(self) -> f32 {
        self.length_sq().sqrt()
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let len_sq = self.length_sq();
        if len_sq > 1e-12 {
            self.scale(1.0 / len_sq.sqrt())
        } else {
            Self::Y
        }
    }

    #[inline]
    pub fn normalize_or(self, fallback: Self) -> Self {
        let len_sq = self.length_sq();
        if len_sq > 1e-12 {
            self.scale(1.0 / len_sq.sqrt())
        } else {
            fallback
        }
    }

    #[inline]
    pub fn abs(self) -> Self {
        Self::new(self.x.abs(), self.y.abs(), self.z.abs())
    }

    #[inline]
    pub fn min(self, rhs: Self) -> Self {
        Self::new(self.x.min(rhs.x), self.y.min(rhs.y), self.z.min(rhs.z))
    }

    #[inline]
    pub fn max(self, rhs: Self) -> Self {
        Self::new(self.x.max(rhs.x), self.y.max(rhs.y), self.z.max(rhs.z))
    }

    #[inline]
    pub fn max_component(self) -> f32 {
        self.x.max(self.y).max(self.z)
    }

    #[inline]
    pub fn min_component(self) -> f32 {
        self.x.min(self.y).min(self.z)
    }

    #[inline]
    pub fn clamp(self, lo: Self, hi: Self) -> Self {
        Self::new(
            self.x.clamp(lo.x, hi.x),
            self.y.clamp(lo.y, hi.y),
            self.z.clamp(lo.z, hi.z),
        )
    }

    #[inline]
    pub fn lerp(self, rhs: Self, t: f32) -> Self {
        Self::new(
            lerp_f32(self.x, rhs.x, t),
            lerp_f32(self.y, rhs.y, t),
            lerp_f32(self.z, rhs.z, t),
        )
    }

    #[inline]
    pub fn floor(self) -> Self {
        Self::new(self.x.floor(), self.y.floor(), self.z.floor())
    }

    #[inline]
    pub fn component(self, axis: usize) -> f32 {
        match axis {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        }
    }

    #[inline]
    pub fn rotate_x(self, rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self::new(self.x, self.y * c - self.z * s, self.y * s + self.z * c)
    }

    #[inline]
    pub fn rotate_y(self, rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self::new(self.x * c + self.z * s, self.y, -self.x * s + self.z * c)
    }

    #[inline]
    pub fn rotate_z(self, rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self::new(self.x * c - self.y * s, self.x * s + self.y * c, self.z)
    }

    /// Apply inverse XYZ Euler rotation (in radians) to transform a query point into local space.
    #[inline]
    pub fn inv_rotate_euler(self, euler_rad: Self) -> Self {
        self.rotate_z(-euler_rad.z)
            .rotate_y(-euler_rad.y)
            .rotate_x(-euler_rad.x)
    }

    /// Apply forward XYZ Euler rotation (in radians) for transforming bounding box corners.
    #[inline]
    pub fn rotate_euler(self, euler_rad: Self) -> Self {
        self.rotate_x(euler_rad.x)
            .rotate_y(euler_rad.y)
            .rotate_z(euler_rad.z)
    }
}

/// Axis-aligned bounding box used by the flat BVH.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const EMPTY: Self = Self {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    #[inline]
    pub const fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    #[inline]
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    #[inline]
    pub fn expand(self, margin: f32) -> Self {
        let m = Vec3::splat(margin);
        Self {
            min: self.min.sub(m),
            max: self.max.add(m),
        }
    }

    #[inline]
    pub fn centroid(self) -> Vec3 {
        self.min.add(self.max).scale(0.5)
    }

    #[inline]
    pub fn longest_axis(self) -> usize {
        let ext = self.max.sub(self.min);
        if ext.x >= ext.y && ext.x >= ext.z {
            0
        } else if ext.y >= ext.z {
            1
        } else {
            2
        }
    }

    /// Exact Euclidean squared distance from query point `p` to this AABB (`0.0` if inside).
    #[inline]
    pub fn dist_sq_to_point(self, p: Vec3) -> f32 {
        let dx = if p.x < self.min.x {
            self.min.x - p.x
        } else if p.x > self.max.x {
            p.x - self.max.x
        } else {
            0.0
        };
        let dy = if p.y < self.min.y {
            self.min.y - p.y
        } else if p.y > self.max.y {
            p.y - self.max.y
        } else {
            0.0
        };
        let dz = if p.z < self.min.z {
            self.min.z - p.z
        } else if p.z > self.max.z {
            p.z - self.max.z
        } else {
            0.0
        };
        (dx * dx) + (dy * dy) + (dz * dz)
    }
}

/// Orthonormal right-handed camera frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraBasis {
    pub origin: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub tan_half_fov: f32,
    pub aspect: f32,
}

impl CameraBasis {
    pub fn from_look_at(
        origin: Vec3,
        target: Vec3,
        world_up: Vec3,
        fov_deg: f32,
        width: u32,
        height: u32,
    ) -> Self {
        let forward = target.sub(origin).normalize_or(Vec3::new(0.0, 0.0, -1.0));
        let ref_up = if forward.dot(world_up).abs() > 0.995 {
            Vec3::Z
        } else {
            world_up
        };
        let right = forward.cross(ref_up).normalize();
        let up = right.cross(forward).normalize();
        let half_rad = (fov_deg.clamp(1.0, 179.0) * 0.5) * (PI / 180.0);
        let tan_half_fov = half_rad.tan();
        // Compensate gently for terminal character aspect? Keep pure geometric aspect
        // based on pixel dimensions; terminal modes adjust cell aspect at render/present.
        let aspect = (width.max(1) as f32) / (height.max(1) as f32);
        Self {
            origin,
            forward,
            right,
            up,
            tan_half_fov,
            aspect,
        }
    }

    /// Compute normalized world-space ray direction from NDC coordinates `u, v in [-1, 1]`.
    #[inline]
    pub fn ray_dir(&self, u_ndc: f32, v_ndc: f32) -> Vec3 {
        let px = u_ndc * self.aspect * self.tan_half_fov;
        let py = v_ndc * self.tan_half_fov;
        self.forward
            .add(self.right.scale(px))
            .add(self.up.scale(py))
            .normalize()
    }
}

#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub fn clamp_f32(v: f32, lo: f32, hi: f32) -> f32 {
    v.clamp(lo, hi)
}

#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = edge1 - edge0;
    if denom.abs() < 1e-12 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Polynomial smooth minimum (Inigo Quilez-style quadratic blend, written clean-room).
#[inline]
pub fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    if k <= 1e-6 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Smooth maximum derived symmetrically from `smooth_min`.
#[inline]
pub fn smooth_max(a: f32, b: f32, k: f32) -> f32 {
    -smooth_min(-a, -b, k)
}

/// Normalized periodic phase `phi in [0, 1)` for seamless loops.
/// Frames wrap modulo `frame_count` so `frame == 0` and `frame == frame_count` match bit-identically.
#[inline]
pub fn loop_phase(frame: u32, frame_count: u32) -> f32 {
    let n = frame_count.max(1);
    let wrapped = frame % n;
    (wrapped as f32) / (n as f32)
}

/// Evaluate periodic `sin(2*pi * cycles * phi)` where integer `cycles` guarantees exact period 1.
#[inline]
pub fn loop_sin(phase: f32, cycles: i32) -> f32 {
    (TAU * (cycles as f32) * phase).sin()
}

/// Evaluate periodic `cos(2*pi * cycles * phi)` where integer `cycles` guarantees exact period 1.
#[inline]
pub fn loop_cos(phase: f32, cycles: i32) -> f32 {
    (TAU * (cycles as f32) * phase).cos()
}

/// Deterministic 64-bit SplitMix finalizer.
#[inline]
pub fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Deterministic 32-bit PCG-RXS-M-XS-inspired permutation hash.
#[inline]
pub fn pcg_hash32(input: u32) -> u32 {
    let state = input.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let word = ((state >> ((state >> 28).wrapping_add(4))) ^ state).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

/// Deterministic 2D integer cell hash.
#[inline]
pub fn hash2i(x: i32, y: i32, seed: u32) -> u32 {
    let a = pcg_hash32((x as u32) ^ seed.wrapping_mul(0x85eb_ca6b));
    let b = pcg_hash32((y as u32) ^ a.wrapping_mul(0xc2b2_ae35));
    pcg_hash32(a ^ b.rotate_left(13) ^ seed)
}

/// Deterministic 3D integer cell hash.
#[inline]
pub fn hash3i(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    let a = hash2i(x, y, seed);
    pcg_hash32((z as u32) ^ a.rotate_left(17) ^ 0x27d4_eb2f)
}

/// Map a 32-bit hash uniformly into `[0.0, 1.0)`.
#[inline]
pub fn hash_to_unit_f32(h: u32) -> f32 {
    ((h >> 8) as f32) * (1.0 / 16_777_216.0)
}

/// Map a 32-bit hash uniformly into `[-1.0, 1.0)`.
#[inline]
pub fn hash_to_signed_f32(h: u32) -> f32 {
    hash_to_unit_f32(h) * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_basis_is_orthonormal() {
        let cam = CameraBasis::from_look_at(
            Vec3::new(0.0, 2.0, 5.0),
            Vec3::new(1.0, 1.0, -3.0),
            Vec3::Y,
            60.0,
            128,
            64,
        );
        assert!((cam.forward.length() - 1.0).abs() < 1e-5);
        assert!((cam.right.length() - 1.0).abs() < 1e-5);
        assert!((cam.up.length() - 1.0).abs() < 1e-5);
        assert!(cam.forward.dot(cam.right).abs() < 1e-5);
        assert!(cam.forward.dot(cam.up).abs() < 1e-5);
        assert!(cam.right.dot(cam.up).abs() < 1e-5);
    }

    #[test]
    fn loop_phase_wraps_exactly_at_frame_count() {
        let p0 = loop_phase(0, 120);
        let p_end = loop_phase(120, 120);
        assert_eq!(p0.to_bits(), p_end.to_bits());
        assert_eq!(loop_sin(p0, 3).to_bits(), loop_sin(p_end, 3).to_bits());
        assert_eq!(loop_cos(p0, 3).to_bits(), loop_cos(p_end, 3).to_bits());
    }

    #[test]
    fn hashes_are_deterministic_and_bounded() {
        for i in -10..10 {
            let h1 = hash3i(i, i * 3, -i, 42);
            let h2 = hash3i(i, i * 3, -i, 42);
            assert_eq!(h1, h2);
            let u = hash_to_unit_f32(h1);
            assert!((0.0..1.0).contains(&u));
        }
    }

    #[test]
    fn aabb_dist_sq_matches_bounds() {
        let box_bb = Aabb::new(Vec3::new(-1.0, 0.0, -2.0), Vec3::new(1.0, 2.0, 2.0));
        assert_eq!(box_bb.dist_sq_to_point(Vec3::new(0.0, 1.0, 0.0)), 0.0);
        assert!((box_bb.dist_sq_to_point(Vec3::new(4.0, 1.0, 0.0)) - 9.0).abs() < 1e-6);
    }
}
