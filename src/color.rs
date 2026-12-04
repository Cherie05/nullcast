use crate::codec::Sha256;
use crate::math::{hash2i, hash_to_unit_f32, smoothstep};

/// Linear RGB color triplet used throughout the CPU atmospheric pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Rgb {
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0);

    #[inline]
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    #[inline]
    pub const fn splat(v: f32) -> Self {
        Self { r: v, g: v, b: v }
    }

    #[inline]
    pub const fn from_arr(a: [f32; 3]) -> Self {
        Self::new(a[0], a[1], a[2])
    }

    #[inline]
    pub const fn to_arr(self) -> [f32; 3] {
        [self.r, self.g, self.b]
    }

    #[inline]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.r * s, self.g * s, self.b * s)
    }

    #[inline]
    pub fn clamp01(self) -> Self {
        self.clamp_range(0.0, 1.0)
    }

    #[inline]
    pub fn clamp_range(self, lo: f32, hi: f32) -> Self {
        Self::new(
            self.r.clamp(lo, hi),
            self.g.clamp(lo, hi),
            self.b.clamp(lo, hi),
        )
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let f = t.clamp(0.0, 1.0);
        Self::new(
            self.r + (other.r - self.r) * f,
            self.g + (other.g - self.g) * f,
            self.b + (other.b - self.b) * f,
        )
    }

    #[inline]
    pub fn max_component(self) -> f32 {
        self.r.max(self.g).max(self.b)
    }

    /// Relative BT.709 luminance in `[0.0, +inf)`.
    #[inline]
    pub fn luma(self) -> f32 {
        (0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b).max(0.0)
    }

    /// Approximate perceptual gamma 2.2 encoding to quantized 8-bit sRGB.
    #[inline]
    pub fn to_srgb_u8(self) -> [u8; 3] {
        [
            linear_to_srgb_u8(self.r),
            linear_to_srgb_u8(self.g),
            linear_to_srgb_u8(self.b),
        ]
    }

    #[inline]
    pub fn from_srgb_u8(c: [u8; 3]) -> Self {
        Self::new(
            srgb_u8_to_linear(c[0]),
            srgb_u8_to_linear(c[1]),
            srgb_u8_to_linear(c[2]),
        )
    }
}

impl std::ops::Add for Rgb {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.r + rhs.r, self.g + rhs.g, self.b + rhs.b)
    }
}

impl std::ops::Sub for Rgb {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.r - rhs.r, self.g - rhs.g, self.b - rhs.b)
    }
}

impl std::ops::Mul for Rgb {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self::new(self.r * rhs.r, self.g * rhs.g, self.b * rhs.b)
    }
}

#[inline]
pub fn linear_to_srgb_u8(v: f32) -> u8 {
    let x = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    // Fast piecewise sRGB approximation cleanly matching visual monitors.
    let encoded = if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (encoded.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
pub fn srgb_u8_to_linear(b: u8) -> f32 {
    let x = (b as f32) * (1.0 / 255.0);
    if x <= 0.040_45 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Multi-stop color ramp entry in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorStop {
    pub pos: f32,
    pub color: Rgb,
}

impl ColorStop {
    #[inline]
    pub const fn new(pos: f32, color: Rgb) -> Self {
        Self { pos, color }
    }
}

/// Evaluate a sorted color ramp cleanly with endpoint clamping.
pub fn sample_ramp(stops: &[ColorStop], t: f32) -> Rgb {
    if stops.is_empty() {
        return Rgb::BLACK;
    }
    if stops.len() == 1 || t <= stops[0].pos {
        return stops[0].color;
    }
    let last = stops[stops.len() - 1];
    if t >= last.pos {
        return last.color;
    }
    for win in stops.windows(2) {
        let a = win[0];
        let b = win[1];
        if t <= b.pos {
            let span = (b.pos - a.pos).max(1e-6);
            return a.color.lerp(b.color, (t - a.pos) / span);
        }
    }
    last.color
}

/// Smooth periodic fade-in/fade-out curve across `[start, end]` on a `[0, 1)` loop phase.
pub fn season_pulse(phase: f32, center: f32, half_width: f32) -> f32 {
    let p = phase.rem_euclid(1.0);
    let mut dist = (p - center).abs();
    if dist > 0.5 {
        dist = 1.0 - dist;
    }
    let hw = half_width.max(1e-4);
    1.0 - smoothstep(0.0, hw, dist)
}

/// Deterministic normalized 4-season blend weights (`[summer, autumn, winter, spring]`) summing to 1.
pub fn season_weights(phase: f32) -> [f32; 4] {
    let s = [
        season_pulse(phase, 0.125, 0.25),
        season_pulse(phase, 0.375, 0.25),
        season_pulse(phase, 0.625, 0.25),
        season_pulse(phase, 0.875, 0.25),
    ];
    let sum = s[0] + s[1] + s[2] + s[3];
    if sum <= 1e-6 {
        [1.0, 0.0, 0.0, 0.0]
    } else {
        let inv = 1.0 / sum;
        [s[0] * inv, s[1] * inv, s[2] * inv, s[3] * inv]
    }
}

/// Deterministic 2D smooth value noise in `[0.0, 1.0]` using `hash2i`.
#[inline]
pub fn value_noise_2d(x: f32, y: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - (ix as f32);
    let fy = y - (iy as f32);

    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);

    let v00 = hash_to_unit_f32(hash2i(ix, iy, seed));
    let v10 = hash_to_unit_f32(hash2i(ix + 1, iy, seed));
    let v01 = hash_to_unit_f32(hash2i(ix, iy + 1, seed));
    let v11 = hash_to_unit_f32(hash2i(ix + 1, iy + 1, seed));

    let nx0 = v00 + (v10 - v00) * ux;
    let nx1 = v01 + (v11 - v01) * ux;
    nx0 + (nx1 - nx0) * uy
}

/// Multi-octave deterministic 2D fractal Brownian motion (`fbm`) normalized into `[0.0, 1.0]`.
pub fn fbm_2d(x: f32, y: f32, octaves: u32, seed: u32) -> f32 {
    let oct = octaves.clamp(1, 6);
    let mut amp = 0.5f32;
    let mut freq = 1.0f32;
    let mut sum = 0.0f32;
    let mut norm = 0.0f32;

    for i in 0..oct {
        let n = value_noise_2d(
            x * freq,
            y * freq,
            seed.wrapping_add(i.wrapping_mul(0x9e37_79b9)),
        );
        sum += n * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }

    if norm > 0.0 {
        (sum / norm).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Semantic material identity per color cell driving ASCII glyph selection in `--mode ascii-rgb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum MaterialTag {
    #[default]
    Sky = 0,
    Foliage = 1,
    Wood = 2,
    Grass = 3,
    Water = 4,
    Foam = 5,
    Rain = 6,
    Snow = 7,
    Firefly = 8,
    Stone = 9,
    Solid = 10,
}

impl MaterialTag {
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Sky,
            1 => Self::Foliage,
            2 => Self::Wood,
            3 => Self::Grass,
            4 => Self::Water,
            5 => Self::Foam,
            6 => Self::Rain,
            7 => Self::Snow,
            8 => Self::Firefly,
            9 => Self::Stone,
            _ => Self::Solid,
        }
    }

    /// Pick an ASCII character reflecting both material physics and perceptual luminance.
    #[inline]
    pub fn select_glyph(self, luma: f32, cell_hash: u32) -> char {
        let l = luma.clamp(0.0, 1.0);
        match self {
            Self::Sky => {
                if l < 0.16 {
                    ' '
                } else if l < 0.35 && (cell_hash & 63) == 0 {
                    '.'
                } else if l >= 0.72 {
                    const SUN: [u8; 5] = *b".:+*#";
                    let idx = (((l - 0.72) / 0.28).clamp(0.0, 0.999) * 5.0) as usize;
                    SUN[idx] as char
                } else {
                    ' '
                }
            }
            Self::Foliage => {
                const RAMP: [u8; 8] = *b" .,:;*#@";
                if l < 0.04 {
                    ' '
                } else {
                    let idx = (l * 7.0).clamp(1.0, 7.0) as usize;
                    RAMP[idx] as char
                }
            }
            Self::Wood => {
                const RAMP: [u8; 6] = *b".:|/\\#";
                if l < 0.03 {
                    '.'
                } else {
                    let variant = (cell_hash & 1) as usize;
                    let idx = ((l * 4.9) as usize).min(4);
                    let ch = RAMP[idx] as char;
                    if ch == '/' && variant == 1 {
                        '\\'
                    } else {
                        ch
                    }
                }
            }
            Self::Grass => {
                if l < 0.04 {
                    ' '
                } else {
                    let pick = cell_hash % 5;
                    match (l, pick) {
                        (v, _) if v < 0.15 => ',',
                        (_, 0) => '|',
                        (_, 1) => '/',
                        (_, 2) => '\\',
                        (_, 3) => ';',
                        _ => ':',
                    }
                }
            }
            Self::Water => {
                if l < 0.04 {
                    ' '
                } else if l > 0.76 {
                    '*'
                } else if (cell_hash & 3) == 0 {
                    '~'
                } else {
                    const RAMP: [u8; 5] = *b"~-=~=";
                    let idx = (l * 4.9).clamp(0.0, 4.0) as usize;
                    RAMP[idx] as char
                }
            }
            Self::Foam => {
                const RAMP: [u8; 6] = *b".oO*0@";
                let idx = (l * 5.9).clamp(0.0, 5.0) as usize;
                RAMP[idx] as char
            }
            Self::Rain => match cell_hash % 3 {
                0 => '/',
                1 => '|',
                _ => ':',
            },
            Self::Snow => {
                if l > 0.75 || (cell_hash & 1) == 0 {
                    '*'
                } else if (cell_hash & 2) == 0 {
                    'o'
                } else {
                    '.'
                }
            }
            Self::Firefly => {
                if l > 0.80 {
                    '*'
                } else if l > 0.45 {
                    '+'
                } else {
                    '.'
                }
            }
            Self::Stone => {
                const RAMP: [u8; 8] = *b" .:-=#%@";
                let idx = (l * 7.9).clamp(0.0, 7.0) as usize;
                RAMP[idx] as char
            }
            Self::Solid => {
                const RAMP: [u8; 10] = *b" .:-=+*#%@";
                let idx = (l * 9.9).clamp(0.0, 9.0) as usize;
                RAMP[idx] as char
            }
        }
    }
}

/// Reusable cache-resident RGB + semantic material framebuffer (`160×90` = ~187 KB).
#[derive(Debug, Clone)]
pub struct ColorFrame {
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<[f32; 3]>,
    pub tags: Vec<u8>,
}

impl ColorFrame {
    pub fn new(w: u32, h: u32) -> Self {
        let len = (w as usize).saturating_mul(h as usize);
        Self {
            w,
            h,
            rgb: vec![[0.0; 3]; len],
            tags: vec![MaterialTag::Sky as u8; len],
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if self.w != w || self.h != h {
            self.w = w;
            self.h = h;
            let len = (w as usize).saturating_mul(h as usize);
            self.rgb.resize(len, [0.0; 3]);
            self.tags.resize(len, MaterialTag::Sky as u8);
        }
    }

    pub fn clear(&mut self, color: Rgb, tag: MaterialTag) {
        self.rgb.fill(color.to_arr());
        self.tags.fill(tag as u8);
    }

    #[inline]
    pub fn set_cell(&mut self, x: usize, y: usize, color: Rgb, tag: MaterialTag) {
        if x < (self.w as usize) && y < (self.h as usize) {
            let idx = y * (self.w as usize) + x;
            self.rgb[idx] = color.to_arr();
            self.tags[idx] = tag as u8;
        }
    }

    #[inline]
    pub fn blend_cell(&mut self, x: usize, y: usize, color: Rgb, alpha: f32, tag: MaterialTag) {
        if x < (self.w as usize) && y < (self.h as usize) {
            let idx = y * (self.w as usize) + x;
            let a = alpha.clamp(0.0, 1.0);
            let cur = Rgb::from_arr(self.rgb[idx]);
            self.rgb[idx] = cur.lerp(color, a).to_arr();
            if a >= 0.45 {
                self.tags[idx] = tag as u8;
            }
        }
    }

    #[inline]
    pub fn add_cell(&mut self, x: usize, y: usize, delta: Rgb, tag: Option<MaterialTag>) {
        if x < (self.w as usize) && y < (self.h as usize) {
            let idx = y * (self.w as usize) + x;
            self.rgb[idx][0] = (self.rgb[idx][0] + delta.r).max(0.0);
            self.rgb[idx][1] = (self.rgb[idx][1] + delta.g).max(0.0);
            self.rgb[idx][2] = (self.rgb[idx][2] + delta.b).max(0.0);
            if let Some(t) = tag {
                self.tags[idx] = t as u8;
            }
        }
    }

    #[inline]
    pub fn get_rgb(&self, x: usize, y: usize) -> Rgb {
        if x < (self.w as usize) && y < (self.h as usize) {
            Rgb::from_arr(self.rgb[y * (self.w as usize) + x])
        } else {
            Rgb::BLACK
        }
    }

    #[inline]
    pub fn get_tag(&self, x: usize, y: usize) -> MaterialTag {
        if x < (self.w as usize) && y < (self.h as usize) {
            MaterialTag::from_u8(self.tags[y * (self.w as usize) + x])
        } else {
            MaterialTag::Sky
        }
    }

    /// Compute a deterministic SHA-256 digest over quantized sRGB pixels and semantic tags.
    pub fn sha256_srgb_hex(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(&self.w.to_le_bytes());
        hasher.update(&self.h.to_le_bytes());
        for (&px, &tag) in self.rgb.iter().zip(self.tags.iter()) {
            let srgb = Rgb::from_arr(px).to_srgb_u8();
            hasher.update(&[srgb[0], srgb[1], srgb[2], tag]);
        }
        hasher.finalize_hex()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_ramps_and_season_weights_behave_smoothly() {
        let ramp = [
            ColorStop::new(0.0, Rgb::BLACK),
            ColorStop::new(0.5, Rgb::new(1.0, 0.5, 0.0)),
            ColorStop::new(1.0, Rgb::WHITE),
        ];
        assert_eq!(sample_ramp(&ramp, -1.0), Rgb::BLACK);
        assert_eq!(sample_ramp(&ramp, 2.0), Rgb::WHITE);
        let mid = sample_ramp(&ramp, 0.25);
        assert!((mid.r - 0.5).abs() < 1e-5);
        assert!((mid.g - 0.25).abs() < 1e-5);

        for k in 0..16 {
            let p = (k as f32) / 16.0;
            let w = season_weights(p);
            let sum: f32 = w.iter().sum();
            assert!((sum - 1.0).abs() < 1e-5);
            for v in w {
                assert!((0.0..=1.0).contains(&v));
            }
        }
    }

    #[test]
    fn fbm_noise_is_deterministic_and_bounded() {
        for y in -4..5 {
            for x in -4..5 {
                let fx = (x as f32) * 0.37;
                let fy = (y as f32) * 0.61;
                let a = fbm_2d(fx, fy, 4, 1337);
                let b = fbm_2d(fx, fy, 4, 1337);
                assert_eq!(a.to_bits(), b.to_bits());
                assert!((0.0..=1.0).contains(&a));
            }
        }
    }
}
