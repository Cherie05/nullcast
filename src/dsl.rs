use std::fs;
use std::path::{Component, Path};

use crate::color::{parse_hex_rgba_u8, BlendMode, MaterialTag, Rgb, SpriteAnchor, SpriteImage};
use crate::math::Vec3;
use crate::{CliOverrides, Error, Result};

pub const MIN_WIDTH: u32 = 64;
pub const MAX_WIDTH: u32 = 2048;
pub const MIN_HEIGHT: u32 = 1;
pub const MAX_HEIGHT: u32 = 2048;
pub const MAX_PIXELS: u64 = 2_000_000;
pub const MAX_STILL_PIXELS: u64 = 2_500_000;
pub const MAX_FRAMES: u32 = 18_000;
pub const MAX_FPS: u32 = 240;
pub const MAX_PRIMITIVES: usize = 4096;
pub const MAX_SHOTS: usize = 256;
pub const MAX_LAYERS: usize = 128;
pub const MAX_STAMPS: usize = 128;
pub const MAX_STAMP_DIM: usize = 128;
pub const MAX_STEPS_LIMIT: u32 = 384;
pub const MAX_SAMPLES_LIMIT: u32 = 512;
pub const MAX_BOUNCES_LIMIT: u32 = 8;
pub const MAX_SCENE_FILE_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionKind {
    Cut,
    Dissolve,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShotSpec {
    pub name: String,
    pub duration: f32,
    pub camera: CameraConfig,
    pub transition: TransitionKind,
    pub transition_secs: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DitherKind {
    Blue,
    Bayer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraPath {
    Static,
    Walk,
    Orbit,
    Tunnel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiomeKind {
    None,
    Forest,
    Tunnel,
    Rain,
    Monolith,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CsgOp {
    Union,
    SmoothUnion(f32),
    Subtract,
    SmoothSubtract(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Sphere {
        radius: f32,
    },
    Box {
        half_extents: Vec3,
        round: f32,
    },
    Capsule {
        a: Vec3,
        b: Vec3,
        radius: f32,
    },
    Cylinder {
        radius: f32,
        half_height: f32,
    },
    Cone {
        radius: f32,
        height: f32,
    },
    Plane {
        normal: Vec3,
        offset: f32,
    },
    Torus {
        major: f32,
        minor: f32,
    },
    Ellipsoid {
        radii: Vec3,
    },
    RoundCone {
        r1: f32,
        r2: f32,
        height: f32,
    },
    Terrain {
        height: f32,
        freq: f32,
        octaves: u32,
        snow_height: f32,
        seed: u32,
    },
    WaterPlane {
        y: f32,
        wave_amp: f32,
        wave_freq: f32,
        seed: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfacePattern {
    #[default]
    Solid,
    Checker,
    Fbm,
    Grid,
    Rings,
    Marble,
    Wood,
    Rock,
    Brick,
    Sand,
    Water,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrimitiveSpec {
    pub shape: Shape,
    pub pos: Vec3,
    pub rot_deg: Vec3,
    pub op: CsgOp,
    pub repeat: Vec3,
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
    pub material: Option<String>,
}

impl Default for PrimitiveSpec {
    fn default() -> Self {
        Self {
            shape: Shape::Sphere { radius: 1.0 },
            pos: Vec3::ZERO,
            rot_deg: Vec3::ZERO,
            op: CsgOp::Union,
            repeat: Vec3::ZERO,
            albedo: 1.0,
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
            material: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PipelineKind {
    #[default]
    OneBit,
    Color,
    Pathtrace,
}

impl PipelineKind {
    #[inline]
    pub fn is_rgb_pipeline(self) -> bool {
        matches!(self, Self::Color | Self::Pathtrace)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorPreset {
    #[default]
    LakesideSeasons,
    WeatherWaterfall,
    ChristmasTree,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PatternKind {
    #[default]
    Checker,
    Brick,
    Wood,
    Water,
    Clouds,
    Nebula,
    Circuit,
    Waves,
    Plasma,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape2dKind {
    #[default]
    Disc,
    Rect,
    Ring,
    GlowDisc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayerParticleKind {
    #[default]
    Snow,
    Rain,
    Fireflies,
    Leaves,
    Sparks,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedStamp {
    pub name: String,
    pub sprite: SpriteImage,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkyLayer {
    pub top: Rgb,
    pub mid: Rgb,
    pub horizon: Rgb,
    pub stars: f32,
    pub sun: Option<[f32; 2]>,
    pub sun_size: f32,
    pub sun_color: Rgb,
    pub moon: Option<[f32; 2]>,
    pub moon_size: f32,
    pub moon_color: Rgb,
    pub moon_crescent: f32,
    pub aurora: f32,
    pub aurora_color: Rgb,
    pub seed: u32,
    pub opacity: f32,
}

impl Default for SkyLayer {
    fn default() -> Self {
        Self {
            top: Rgb::new(0.02, 0.04, 0.12),
            mid: Rgb::new(0.08, 0.16, 0.34),
            horizon: Rgb::new(0.32, 0.48, 0.68),
            stars: 0.0,
            sun: None,
            sun_size: 0.06,
            sun_color: Rgb::new(1.8, 1.35, 0.75),
            moon: None,
            moon_size: 0.045,
            moon_color: Rgb::new(1.45, 1.62, 1.88),
            moon_crescent: 0.35,
            aurora: 0.0,
            aurora_color: Rgb::new(0.18, 1.35, 0.78),
            seed: 1337,
            opacity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RidgeLayer {
    pub y: f32,
    pub amp: f32,
    pub freq: f32,
    pub detail: f32,
    pub scroll: f32,
    pub color: Rgb,
    pub ridge_color: Rgb,
    pub fog: f32,
    pub seed: u32,
    pub opacity: f32,
}

impl Default for RidgeLayer {
    fn default() -> Self {
        Self {
            y: 0.60,
            amp: 0.14,
            freq: 2.8,
            detail: 0.35,
            scroll: 0.0,
            color: Rgb::new(0.06, 0.10, 0.18),
            ridge_color: Rgb::new(0.24, 0.36, 0.52),
            fog: 0.20,
            seed: 707,
            opacity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroundLayer {
    pub y: f32,
    pub color: Rgb,
    pub rim_color: Rgb,
    pub grass: f32,
    pub grass_color: Rgb,
    pub wind: f32,
    pub snow: f32,
    pub seed: u32,
    pub opacity: f32,
}

impl Default for GroundLayer {
    fn default() -> Self {
        Self {
            y: 0.66,
            color: Rgb::new(0.05, 0.16, 0.07),
            rim_color: Rgb::new(0.28, 0.55, 0.22),
            grass: 0.5,
            grass_color: Rgb::new(0.14, 0.48, 0.16),
            wind: 0.5,
            snow: 0.0,
            seed: 901,
            opacity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatternLayer {
    pub kind: PatternKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub speed: f32,
    pub color_a: Rgb,
    pub color_b: Rgb,
    pub blend: BlendMode,
    pub opacity: f32,
    pub glow: f32,
    pub seed: u32,
}

impl Default for PatternLayer {
    fn default() -> Self {
        Self {
            kind: PatternKind::Checker,
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            scale: 6.0,
            speed: 1.0,
            color_a: Rgb::new(0.06, 0.08, 0.14),
            color_b: Rgb::new(0.22, 0.52, 0.85),
            blend: BlendMode::Normal,
            opacity: 1.0,
            glow: 0.0,
            seed: 42,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shape2dLayer {
    pub kind: Shape2dKind,
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
    pub color: Rgb,
    pub glow: f32,
    pub softness: f32,
    pub thickness: f32,
    pub blend: BlendMode,
    pub opacity: f32,
    pub bob_amp: f32,
    pub bob_freq: f32,
    pub sway_amp: f32,
    pub sway_freq: f32,
    pub phase_offset: f32,
}

impl Default for Shape2dLayer {
    fn default() -> Self {
        Self {
            kind: Shape2dKind::Disc,
            x: 0.5,
            y: 0.5,
            rx: 0.08,
            ry: 0.08,
            color: Rgb::new(1.0, 0.82, 0.42),
            glow: 0.4,
            softness: 0.25,
            thickness: 0.18,
            blend: BlendMode::Normal,
            opacity: 1.0,
            bob_amp: 0.0,
            bob_freq: 1.0,
            sway_amp: 0.0,
            sway_freq: 1.0,
            phase_offset: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpriteLayer {
    pub asset: String,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub raw_pixels: bool,
    pub anchor: SpriteAnchor,
    pub flip_x: bool,
    pub flip_y: bool,
    pub tint: Rgb,
    pub opacity: f32,
    pub glow: f32,
    pub epx: bool,
    pub blend: BlendMode,
    pub bob_amp: f32,
    pub bob_freq: f32,
    pub sway_amp: f32,
    pub sway_freq: f32,
    pub phase_offset: f32,
}

impl Default for SpriteLayer {
    fn default() -> Self {
        Self {
            asset: String::new(),
            x: 0.5,
            y: 0.5,
            scale: 1.0,
            raw_pixels: false,
            anchor: SpriteAnchor::BottomCenter,
            flip_x: false,
            flip_y: false,
            tint: Rgb::WHITE,
            opacity: 1.0,
            glow: 0.0,
            epx: false,
            blend: BlendMode::Normal,
            bob_amp: 0.0,
            bob_freq: 1.0,
            sway_amp: 0.0,
            sway_freq: 1.0,
            phase_offset: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaterMirrorLayer {
    pub y: f32,
    pub tint: Rgb,
    pub darken: f32,
    pub ripple_amp: f32,
    pub ripple_freq: f32,
    pub speed: f32,
    pub glint: f32,
    pub sun_x: f32,
}

impl Default for WaterMirrorLayer {
    fn default() -> Self {
        Self {
            y: 0.64,
            tint: Rgb::new(0.16, 0.34, 0.52),
            darken: 0.72,
            ripple_amp: 0.012,
            ripple_freq: 42.0,
            speed: 2.0,
            glint: 0.65,
            sun_x: 0.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParticlesLayer {
    pub kind: LayerParticleKind,
    pub count: u32,
    pub color: Rgb,
    pub size: f32,
    pub speed: f32,
    pub wind: f32,
    pub glow: f32,
    pub y_min: f32,
    pub y_max: f32,
    pub seed: u32,
}

impl Default for ParticlesLayer {
    fn default() -> Self {
        Self {
            kind: LayerParticleKind::Snow,
            count: 96,
            color: Rgb::new(1.1, 1.15, 1.25),
            size: 1.0,
            speed: 1.0,
            wind: 0.25,
            glow: 0.4,
            y_min: 0.0,
            y_max: 0.95,
            seed: 2026,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sdf3dLayer {
    pub opacity: f32,
    pub bg_transparent: bool,
}

impl Default for Sdf3dLayer {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            bg_transparent: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LayerSpec {
    Sky(SkyLayer),
    Ridge(RidgeLayer),
    Ground(GroundLayer),
    Pattern(PatternLayer),
    Shape2d(Shape2dLayer),
    Sprite(SpriteLayer),
    WaterMirror(WaterMirrorLayer),
    Particles(ParticlesLayer),
    Sdf3d(Sdf3dLayer),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AtmospherePalette {
    #[default]
    Auto,
    WarmAutumn,
    WinterFrost,
    SummerDusk,
    MoonlitStorm,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AtmosphereConfig {
    pub bloom_threshold: f32,
    pub bloom_strength: f32,
    pub haze_strength: f32,
    pub season_cycle: bool,
    pub water_level: f32,
    pub wind: f32,
    pub rain: f32,
    pub snow: f32,
    pub fireflies: u32,
    pub palette: AtmospherePalette,
    pub seed: u32,
}

impl Default for AtmosphereConfig {
    fn default() -> Self {
        Self {
            bloom_threshold: 0.68,
            bloom_strength: 0.62,
            haze_strength: 0.14,
            season_cycle: true,
            water_level: 0.62,
            wind: 0.65,
            rain: 0.70,
            snow: 0.65,
            fireflies: 28,
            palette: AtmospherePalette::Auto,
            seed: 1337,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RenderConfig {
    pub pipeline: PipelineKind,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration: f32,
    pub looping: bool,
    pub dither: DitherKind,
    pub hysteresis: f32,
    pub max_steps: u32,
    pub max_dist: f32,
    pub reproject: bool,
    pub samples: u32,
    pub max_bounces: u32,
    pub aperture: f32,
    pub focus_dist: f32,
    pub exposure: f32,
    pub adaptive_tol: f32,
    pub denoise: bool,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            pipeline: PipelineKind::OneBit,
            width: 128,
            height: 36,
            fps: 30,
            duration: 4.0,
            looping: false,
            dither: DitherKind::Blue,
            hysteresis: 0.08,
            max_steps: 96,
            max_dist: 72.0,
            reproject: true,
            samples: 24,
            max_bounces: 4,
            aperture: 0.0,
            focus_dist: 6.0,
            exposure: 1.0,
            adaptive_tol: 0.015,
            denoise: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CameraConfig {
    pub path: CameraPath,
    pub pos: Vec3,
    pub target: Vec3,
    pub speed: f32,
    pub bob: f32,
    pub fov: f32,
    pub sway: f32,
    pub radius: f32,
}

impl Default for CameraConfig {
    fn default() -> Self {
        Self {
            path: CameraPath::Static,
            pos: Vec3::new(0.0, 1.6, 4.0),
            target: Vec3::new(0.0, 1.2, 0.0),
            speed: 1.5,
            bob: 0.06,
            fov: 58.0,
            sway: 0.25,
            radius: 6.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LightConfig {
    pub dir: Vec3,
    pub fog_density: f32,
    pub fog_bias: f32,
    pub ambient: f32,
    pub shadow_softness: f32,
    pub ao_strength: f32,
    pub contrast: f32,
    pub color: Rgb,
    pub sky_top: Rgb,
    pub sky_horizon: Rgb,
    pub fog_color: Rgb,
    pub sun_size: f32,
    pub cloud_coverage: f32,
    pub cloud_density: f32,
    pub god_rays: f32,
    pub sky_exposure: f32,
}

impl Default for LightConfig {
    fn default() -> Self {
        Self {
            dir: Vec3::new(0.45, 0.78, -0.42).normalize(),
            fog_density: 0.035,
            fog_bias: 0.15,
            ambient: 0.18,
            shadow_softness: 8.0,
            ao_strength: 0.45,
            contrast: 1.15,
            color: Rgb::new(1.25, 1.15, 1.02),
            sky_top: Rgb::new(0.03, 0.06, 0.16),
            sky_horizon: Rgb::new(0.22, 0.34, 0.52),
            fog_color: Rgb::new(0.14, 0.20, 0.30),
            sun_size: 0.035,
            cloud_coverage: 0.0,
            cloud_density: 0.65,
            god_rays: 0.0,
            sky_exposure: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BiomeConfig {
    pub kind: BiomeKind,
    pub seed: u32,
    pub density: f32,
    pub wind: f32,
    pub cell_size: f32,
    pub corridor_width: f32,
    pub ground_y: f32,
}

impl Default for BiomeConfig {
    fn default() -> Self {
        Self {
            kind: BiomeKind::None,
            seed: 1337,
            density: 0.85,
            wind: 0.5,
            cell_size: 4.5,
            corridor_width: 2.6,
            ground_y: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SceneSpec {
    pub render: RenderConfig,
    pub scene_preset: ColorPreset,
    pub explicit_preset: bool,
    pub atmosphere: AtmosphereConfig,
    pub camera: CameraConfig,
    pub light: LightConfig,
    pub biome: BiomeConfig,
    pub stamps: Vec<NamedStamp>,
    pub layers: Vec<LayerSpec>,
    pub primitives: Vec<PrimitiveSpec>,
    pub shots: Vec<ShotSpec>,
}

impl SceneSpec {
    pub fn total_duration(&self) -> f32 {
        if self.shots.is_empty() {
            self.render.duration
        } else {
            self.shots.iter().map(|s| s.duration).sum()
        }
    }

    pub fn frame_count(&self) -> u32 {
        let frames = (self.total_duration() as f64) * (self.render.fps as f64);
        frames.round().clamp(1.0, MAX_FRAMES as f64) as u32
    }

    pub fn apply_overrides(&mut self, overrides: &CliOverrides) -> Result<()> {
        if let Some(w) = overrides.width {
            self.render.width = w;
        }
        if let Some(h) = overrides.height {
            self.render.height = h;
        }
        if let Some(fps) = overrides.fps {
            self.render.fps = fps;
        }
        if let Some(lp) = overrides.loop_flag {
            self.render.looping = lp;
        }
        if let Some(reproj) = overrides.reproject {
            self.render.reproject = reproj;
        }
        if let Some(samples) = overrides.samples {
            self.render.samples = samples;
        }
        if let Some(exposure) = overrides.exposure {
            self.render.exposure = exposure;
        }
        self.validate()
    }

    pub fn validate(&self) -> Result<()> {
        let r = &self.render;
        match r.pipeline {
            PipelineKind::OneBit => {
                if r.width < MIN_WIDTH || r.width > MAX_WIDTH {
                    return Err(Error::Validation(format!(
                        "width {} out of allowed range [{}..={}]",
                        r.width, MIN_WIDTH, MAX_WIDTH
                    )));
                }
                if !r.width.is_multiple_of(64) {
                    return Err(Error::Validation(format!(
                        "width {} must be a multiple of 64 for SWAR bit-packing",
                        r.width
                    )));
                }
                if r.height < MIN_HEIGHT || r.height > MAX_HEIGHT {
                    return Err(Error::Validation(format!(
                        "height {} out of allowed range [{}..={}]",
                        r.height, MIN_HEIGHT, MAX_HEIGHT
                    )));
                }
            }
            PipelineKind::Color | PipelineKind::Pathtrace => {
                if r.width < 16 || r.width > MAX_WIDTH || !r.width.is_multiple_of(2) {
                    return Err(Error::Validation(format!(
                        "rgb width {} must be even and in [16..={}]",
                        r.width, MAX_WIDTH
                    )));
                }
                if r.height < 16 || r.height > MAX_HEIGHT || !r.height.is_multiple_of(2) {
                    return Err(Error::Validation(format!(
                        "rgb height {} must be even and in [16..={}]",
                        r.height, MAX_HEIGHT
                    )));
                }
            }
        }
        let pixel_cap = match r.pipeline {
            PipelineKind::Pathtrace => MAX_STILL_PIXELS,
            PipelineKind::OneBit | PipelineKind::Color => MAX_PIXELS,
        };
        let pixels = (r.width as u64) * (r.height as u64);
        if pixels > pixel_cap {
            return Err(Error::Validation(format!(
                "pixel count {} exceeds hard cap {}",
                pixels, pixel_cap
            )));
        }
        if r.fps == 0 || r.fps > MAX_FPS {
            return Err(Error::Validation(format!(
                "fps {} out of allowed range [1..={}]",
                r.fps, MAX_FPS
            )));
        }
        let total_dur = self.total_duration();
        if !total_dur.is_finite() || total_dur <= 0.0 {
            return Err(Error::Validation(format!(
                "duration {} must be finite and > 0",
                total_dur
            )));
        }
        let frames_f64 = (total_dur as f64) * (r.fps as f64);
        if !frames_f64.is_finite() || frames_f64.round() < 1.0 || frames_f64.round() > MAX_FRAMES as f64 {
            return Err(Error::Validation(format!(
                "total frame count ({:.1}) out of allowed range [1..={}]",
                frames_f64, MAX_FRAMES
            )));
        }
        if !r.hysteresis.is_finite() || r.hysteresis < 0.0 || r.hysteresis > 0.5 {
            return Err(Error::Validation(format!(
                "hysteresis {} out of range [0.0..=0.5]",
                r.hysteresis
            )));
        }
        if r.max_steps == 0 || r.max_steps > MAX_STEPS_LIMIT {
            return Err(Error::Validation(format!(
                "max_steps {} out of allowed range [1..={}]",
                r.max_steps, MAX_STEPS_LIMIT
            )));
        }
        if !r.max_dist.is_finite() || r.max_dist <= 0.5 || r.max_dist > 500.0 {
            return Err(Error::Validation(format!(
                "max_dist {} out of allowed range (0.5..=500.0]",
                r.max_dist
            )));
        }
        if r.samples == 0 || r.samples > MAX_SAMPLES_LIMIT {
            return Err(Error::Validation(format!(
                "samples {} out of allowed range [1..={}]",
                r.samples, MAX_SAMPLES_LIMIT
            )));
        }
        if r.max_bounces == 0 || r.max_bounces > MAX_BOUNCES_LIMIT {
            return Err(Error::Validation(format!(
                "max_bounces {} out of allowed range [1..={}]",
                r.max_bounces, MAX_BOUNCES_LIMIT
            )));
        }
        if !r.aperture.is_finite()
            || !(0.0..=1.5).contains(&r.aperture)
            || !r.focus_dist.is_finite()
            || r.focus_dist <= 0.05
            || !r.exposure.is_finite()
            || !(0.01..=20.0).contains(&r.exposure)
            || !r.adaptive_tol.is_finite()
            || !(0.0..=0.5).contains(&r.adaptive_tol)
        {
            return Err(Error::Validation(
                "render optical/pathtrace parameters invalid".into(),
            ));
        }

        validate_camera(&self.camera)?;

        let l = &self.light;
        if !vec3_finite(l.dir)
            || !l.fog_density.is_finite()
            || l.fog_density < 0.0
            || !l.fog_bias.is_finite()
            || !l.ambient.is_finite()
            || !l.shadow_softness.is_finite()
            || l.shadow_softness <= 0.0
            || !l.ao_strength.is_finite()
            || !l.contrast.is_finite()
            || l.contrast <= 0.0
            || !color_finite(l.color)
            || !color_finite(l.sky_top)
            || !color_finite(l.sky_horizon)
            || !color_finite(l.fog_color)
            || !l.sun_size.is_finite()
            || !(0.002..=0.5).contains(&l.sun_size)
            || !l.cloud_coverage.is_finite()
            || !(0.0..=1.0).contains(&l.cloud_coverage)
            || !l.cloud_density.is_finite()
            || !(0.0..=4.0).contains(&l.cloud_density)
            || !l.god_rays.is_finite()
            || !(0.0..=2.0).contains(&l.god_rays)
            || !l.sky_exposure.is_finite()
            || !(0.05..=8.0).contains(&l.sky_exposure)
        {
            return Err(Error::Validation("light configuration invalid".into()));
        }

        let b = &self.biome;
        if !b.density.is_finite()
            || b.density < 0.0
            || !b.wind.is_finite()
            || !b.cell_size.is_finite()
            || b.cell_size <= 0.25
            || !b.corridor_width.is_finite()
            || b.corridor_width <= 0.2
            || !b.ground_y.is_finite()
        {
            return Err(Error::Validation("biome configuration invalid".into()));
        }

        let a = &self.atmosphere;
        if !a.bloom_threshold.is_finite()
            || !(0.0..=2.0).contains(&a.bloom_threshold)
            || !a.bloom_strength.is_finite()
            || !(0.0..=3.0).contains(&a.bloom_strength)
            || !a.haze_strength.is_finite()
            || !(0.0..=0.95).contains(&a.haze_strength)
            || !a.water_level.is_finite()
            || !(0.15..=0.90).contains(&a.water_level)
            || !a.wind.is_finite()
            || !(0.0..=5.0).contains(&a.wind.abs())
            || !a.rain.is_finite()
            || !(0.0..=2.0).contains(&a.rain)
            || !a.snow.is_finite()
            || !(0.0..=2.0).contains(&a.snow)
            || a.fireflies > 2000
        {
            return Err(Error::Validation("atmosphere configuration invalid".into()));
        }

        if self.primitives.len() > MAX_PRIMITIVES {
            return Err(Error::Validation(format!(
                "primitive count {} exceeds hard cap {}",
                self.primitives.len(),
                MAX_PRIMITIVES
            )));
        }
        for (idx, p) in self.primitives.iter().enumerate() {
            validate_primitive(idx, p)?;
        }

        if self.shots.len() > MAX_SHOTS {
            return Err(Error::Validation(format!(
                "shot count {} exceeds hard cap {}",
                self.shots.len(),
                MAX_SHOTS
            )));
        }
        for (idx, s) in self.shots.iter().enumerate() {
            if !s.duration.is_finite() || s.duration <= 0.0 {
                return Err(Error::Validation(format!(
                    "shot #{idx} ('{}') duration must be > 0",
                    s.name
                )));
            }
            if !s.transition_secs.is_finite()
                || s.transition_secs < 0.0
                || s.transition_secs > s.duration
            {
                return Err(Error::Validation(format!(
                    "shot #{idx} ('{}') transition_secs invalid",
                    s.name
                )));
            }
            validate_camera(&s.camera)?;
        }

        if self.stamps.len() > MAX_STAMPS {
            return Err(Error::Validation(format!(
                "stamp count {} exceeds hard cap {}",
                self.stamps.len(),
                MAX_STAMPS
            )));
        }
        if self.layers.len() > MAX_LAYERS {
            return Err(Error::Validation(format!(
                "layer count {} exceeds hard cap {}",
                self.layers.len(),
                MAX_LAYERS
            )));
        }
        for (idx, layer) in self.layers.iter().enumerate() {
            validate_layer(idx, layer)?;
        }

        Ok(())
    }
}

/// Reject empty refs, NUL bytes, leading `/` or `\`, and `..` parent traversal in asset refs.
pub fn validate_asset_ref(raw: &str) -> Result<()> {
    if raw.is_empty() {
        return Err(Error::Validation("asset reference cannot be empty".into()));
    }
    if raw.contains('\0') {
        return Err(Error::Validation("asset reference contains NUL byte".into()));
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(Error::Validation(format!(
            "absolute asset path '{raw}' is forbidden"
        )));
    }
    for comp in Path::new(raw).components() {
        if matches!(comp, Component::ParentDir) {
            return Err(Error::Validation(format!(
                "path traversal '..' is forbidden in asset ref '{raw}'"
            )));
        }
    }
    Ok(())
}

fn color_finite(c: Rgb) -> bool {
    c.r.is_finite()
        && c.g.is_finite()
        && c.b.is_finite()
        && c.r >= 0.0
        && c.g >= 0.0
        && c.b >= 0.0
}

fn validate_layer(idx: usize, layer: &LayerSpec) -> Result<()> {
    match layer {
        LayerSpec::Sky(s) => {
            if !color_finite(s.top)
                || !color_finite(s.mid)
                || !color_finite(s.horizon)
                || !color_finite(s.sun_color)
                || !color_finite(s.moon_color)
                || !color_finite(s.aurora_color)
                || !s.stars.is_finite()
                || !s.sun_size.is_finite()
                || s.sun_size <= 0.0
                || !s.moon_size.is_finite()
                || s.moon_size <= 0.0
                || !s.aurora.is_finite()
                || !s.opacity.is_finite()
            {
                return Err(Error::Validation(format!("layer #{idx} sky invalid")));
            }
        }
        LayerSpec::Ridge(r) => {
            if !color_finite(r.color)
                || !color_finite(r.ridge_color)
                || !r.y.is_finite()
                || !r.amp.is_finite()
                || !r.freq.is_finite()
                || !r.detail.is_finite()
                || !r.scroll.is_finite()
                || !r.fog.is_finite()
                || !r.opacity.is_finite()
            {
                return Err(Error::Validation(format!("layer #{idx} ridge invalid")));
            }
        }
        LayerSpec::Ground(g) => {
            if !color_finite(g.color)
                || !color_finite(g.rim_color)
                || !color_finite(g.grass_color)
                || !g.y.is_finite()
                || !g.grass.is_finite()
                || !g.wind.is_finite()
                || !g.snow.is_finite()
                || !g.opacity.is_finite()
            {
                return Err(Error::Validation(format!("layer #{idx} ground invalid")));
            }
        }
        LayerSpec::Pattern(p) => {
            if !color_finite(p.color_a)
                || !color_finite(p.color_b)
                || !p.x.is_finite()
                || !p.y.is_finite()
                || !p.w.is_finite()
                || !p.h.is_finite()
                || !p.scale.is_finite()
                || p.scale <= 0.0
                || !p.speed.is_finite()
                || !p.opacity.is_finite()
                || !p.glow.is_finite()
            {
                return Err(Error::Validation(format!("layer #{idx} pattern invalid")));
            }
        }
        LayerSpec::Shape2d(s) => {
            if !color_finite(s.color)
                || !s.x.is_finite()
                || !s.y.is_finite()
                || !s.rx.is_finite()
                || s.rx <= 0.0
                || !s.ry.is_finite()
                || s.ry <= 0.0
                || !s.glow.is_finite()
                || !s.softness.is_finite()
                || !s.thickness.is_finite()
                || !s.opacity.is_finite()
                || !s.bob_amp.is_finite()
                || !s.bob_freq.is_finite()
                || !s.sway_amp.is_finite()
                || !s.sway_freq.is_finite()
                || !s.phase_offset.is_finite()
            {
                return Err(Error::Validation(format!("layer #{idx} shape2d invalid")));
            }
        }
        LayerSpec::Sprite(s) => {
            validate_asset_ref(&s.asset)?;
            if !color_finite(s.tint)
                || !s.x.is_finite()
                || !s.y.is_finite()
                || !s.scale.is_finite()
                || s.scale <= 0.0
                || !s.opacity.is_finite()
                || !s.glow.is_finite()
                || !s.bob_amp.is_finite()
                || !s.bob_freq.is_finite()
                || !s.sway_amp.is_finite()
                || !s.sway_freq.is_finite()
                || !s.phase_offset.is_finite()
            {
                return Err(Error::Validation(format!("layer #{idx} sprite invalid")));
            }
        }
        LayerSpec::WaterMirror(w) => {
            if !color_finite(w.tint)
                || !w.y.is_finite()
                || !(0.1..=0.95).contains(&w.y)
                || !w.darken.is_finite()
                || !w.ripple_amp.is_finite()
                || !w.ripple_freq.is_finite()
                || !w.speed.is_finite()
                || !w.glint.is_finite()
                || !w.sun_x.is_finite()
            {
                return Err(Error::Validation(format!(
                    "layer #{idx} water_mirror invalid"
                )));
            }
        }
        LayerSpec::Particles(p) => {
            if p.count > 1024
                || !color_finite(p.color)
                || !p.size.is_finite()
                || p.size <= 0.0
                || !p.speed.is_finite()
                || !p.wind.is_finite()
                || !p.glow.is_finite()
                || !p.y_min.is_finite()
                || !p.y_max.is_finite()
            {
                return Err(Error::Validation(format!(
                    "layer #{idx} particles invalid"
                )));
            }
        }
        LayerSpec::Sdf3d(s) => {
            if !s.opacity.is_finite() {
                return Err(Error::Validation(format!("layer #{idx} sdf3d invalid")));
            }
        }
    }
    Ok(())
}

fn validate_camera(c: &CameraConfig) -> Result<()> {
    if !vec3_finite(c.pos) || !vec3_finite(c.target) {
        return Err(Error::Validation("camera vectors must be finite".into()));
    }
    if !c.fov.is_finite() || c.fov <= 1.0 || c.fov >= 179.0 {
        return Err(Error::Validation(format!(
            "camera fov {} out of range (1.0..179.0)",
            c.fov
        )));
    }
    if !c.speed.is_finite()
        || !c.bob.is_finite()
        || !c.sway.is_finite()
        || !c.radius.is_finite()
        || c.radius < 0.0
    {
        return Err(Error::Validation("camera numeric parameters invalid".into()));
    }
    Ok(())
}

fn vec3_finite(v: Vec3) -> bool {
    v.x.is_finite() && v.y.is_finite() && v.z.is_finite()
}

fn validate_primitive(idx: usize, p: &PrimitiveSpec) -> Result<()> {
    if !vec3_finite(p.pos)
        || !vec3_finite(p.rot_deg)
        || !vec3_finite(p.repeat)
        || p.repeat.x < 0.0
        || p.repeat.y < 0.0
        || p.repeat.z < 0.0
        || !p.albedo.is_finite()
        || p.albedo < 0.0
        || p.albedo > 1.0
        || !color_finite(p.color)
        || !color_finite(p.emissive)
        || !p.roughness.is_finite()
        || !(0.02..=1.0).contains(&p.roughness)
        || !p.metallic.is_finite()
        || !(0.0..=1.0).contains(&p.metallic)
        || !p.ior.is_finite()
        || !(1.0..=3.0).contains(&p.ior)
        || !p.transmission.is_finite()
        || !(0.0..=1.0).contains(&p.transmission)
        || !p.clearcoat.is_finite()
        || !(0.0..=1.0).contains(&p.clearcoat)
        || !color_finite(p.absorption)
        || !p.bump_amp.is_finite()
        || !(0.0..=2.0).contains(&p.bump_amp)
        || !p.bump_scale.is_finite()
        || !(0.05..=200.0).contains(&p.bump_scale)
        || !p.wetness.is_finite()
        || !(0.0..=1.0).contains(&p.wetness)
    {
        return Err(Error::Validation(format!(
            "primitive #{idx} has invalid transform, repeat, or material"
        )));
    }
    if let Some(mat_ref) = p.material.as_deref() {
        validate_asset_ref(mat_ref)?;
    }
    match p.op {
        CsgOp::Union | CsgOp::Subtract => {}
        CsgOp::SmoothUnion(k) | CsgOp::SmoothSubtract(k) => {
            if !k.is_finite() || k < 0.0 {
                return Err(Error::Validation(format!(
                    "primitive #{idx} smooth CSG radius must be finite and >= 0"
                )));
            }
        }
    }
    match p.shape {
        Shape::Sphere { radius } => {
            if !radius.is_finite() || radius <= 0.0 {
                return Err(Error::Validation(format!(
                    "primitive #{idx} sphere radius must be > 0"
                )));
            }
        }
        Shape::Box {
            half_extents,
            round,
        } => {
            if !vec3_finite(half_extents)
                || half_extents.x <= 0.0
                || half_extents.y <= 0.0
                || half_extents.z <= 0.0
                || !round.is_finite()
                || round < 0.0
            {
                return Err(Error::Validation(format!(
                    "primitive #{idx} box extents must be > 0 and round >= 0"
                )));
            }
        }
        Shape::Capsule { a, b, radius } => {
            if !vec3_finite(a) || !vec3_finite(b) || !radius.is_finite() || radius <= 0.0 {
                return Err(Error::Validation(format!(
                    "primitive #{idx} capsule endpoints/radius invalid"
                )));
            }
        }
        Shape::Cylinder {
            radius,
            half_height,
        } => {
            if !radius.is_finite()
                || radius <= 0.0
                || !half_height.is_finite()
                || half_height <= 0.0
            {
                return Err(Error::Validation(format!(
                    "primitive #{idx} cylinder dimensions must be > 0"
                )));
            }
        }
        Shape::Cone { radius, height } => {
            if !radius.is_finite() || radius <= 0.0 || !height.is_finite() || height <= 0.0 {
                return Err(Error::Validation(format!(
                    "primitive #{idx} cone dimensions must be > 0"
                )));
            }
        }
        Shape::Plane { normal, offset } => {
            if !vec3_finite(normal) || normal.length_sq() < 1e-8 || !offset.is_finite() {
                return Err(Error::Validation(format!(
                    "primitive #{idx} plane normal/offset invalid"
                )));
            }
        }
        Shape::Torus { major, minor } => {
            if !major.is_finite() || major <= 0.0 || !minor.is_finite() || minor <= 0.0 {
                return Err(Error::Validation(format!(
                    "primitive #{idx} torus radii must be > 0"
                )));
            }
        }
        Shape::Ellipsoid { radii } => {
            if !vec3_finite(radii) || radii.x <= 0.0 || radii.y <= 0.0 || radii.z <= 0.0 {
                return Err(Error::Validation(format!(
                    "primitive #{idx} ellipsoid radii must be > 0"
                )));
            }
        }
        Shape::RoundCone { r1, r2, height } => {
            if !r1.is_finite()
                || r1 <= 0.0
                || !r2.is_finite()
                || r2 <= 0.0
                || !height.is_finite()
                || height <= 0.0
            {
                return Err(Error::Validation(format!(
                    "primitive #{idx} round_cone dimensions must be > 0"
                )));
            }
        }
        Shape::Terrain {
            height,
            freq,
            octaves,
            snow_height,
            ..
        } => {
            if !height.is_finite()
                || height <= 0.0
                || !freq.is_finite()
                || freq <= 0.0
                || !(1..=8).contains(&octaves)
                || !snow_height.is_finite()
            {
                return Err(Error::Validation(format!(
                    "primitive #{idx} terrain dimensions invalid"
                )));
            }
        }
        Shape::WaterPlane {
            y,
            wave_amp,
            wave_freq,
            ..
        } => {
            if !y.is_finite()
                || !wave_amp.is_finite()
                || !(0.0..=2.0).contains(&wave_amp)
                || !wave_freq.is_finite()
                || wave_freq <= 0.0
            {
                return Err(Error::Validation(format!(
                    "primitive #{idx} water_plane parameters invalid"
                )));
            }
        }
    }
    Ok(())
}

/// Reject empty paths, NUL bytes, and `..` parent-directory traversal components on output paths.
pub fn validate_output_path(path: &Path) -> Result<()> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.is_empty() {
        return Err(Error::Validation("output path cannot be empty".into()));
    }
    if raw.contains('\0') {
        return Err(Error::Validation("output path contains NUL byte".into()));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(Error::Validation(format!(
                "path traversal '..' is forbidden in output path '{}'",
                path.display()
            )));
        }
    }
    Ok(())
}

pub fn load_scene_file(path: &Path) -> Result<SceneSpec> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_SCENE_FILE_BYTES as u64 {
        return Err(Error::Validation(format!(
            "scene file {} exceeds {} byte cap",
            path.display(),
            MAX_SCENE_FILE_BYTES
        )));
    }
    let text = fs::read_to_string(path)?;
    parse_scene(&text)
}

#[derive(Debug, Clone)]
struct Token {
    line: usize,
    text: String,
    quoted: bool,
}

fn tokenize(src: &str) -> Result<Vec<Token>> {
    if src.len() > MAX_SCENE_FILE_BYTES {
        return Err(Error::Validation(format!(
            "scene source exceeds {} byte cap",
            MAX_SCENE_FILE_BYTES
        )));
    }
    let mut tokens = Vec::new();
    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let mut chars = raw_line.chars().peekable();
        let mut cur = String::new();
        let mut in_quote = false;

        while let Some(ch) = chars.next() {
            if in_quote {
                match ch {
                    '"' => {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                            quoted: true,
                        });
                        in_quote = false;
                    }
                    '\\' => {
                        let esc = chars.next().ok_or_else(|| Error::Parse {
                            line: line_no,
                            message: "trailing escape in quoted string".into(),
                        })?;
                        match esc {
                            'n' => cur.push('\n'),
                            't' => cur.push('\t'),
                            '"' => cur.push('"'),
                            '\\' => cur.push('\\'),
                            other => cur.push(other),
                        }
                    }
                    other => cur.push(other),
                }
                continue;
            }

            if ch == '#' {
                break;
            }
            if ch == '/' && chars.peek() == Some(&'/') {
                break;
            }
            match ch {
                '"' => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                            quoted: false,
                        });
                    }
                    in_quote = true;
                }
                '{' | '}' => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                            quoted: false,
                        });
                    }
                    tokens.push(Token {
                        line: line_no,
                        text: ch.to_string(),
                        quoted: false,
                    });
                }
                '=' | ',' | ';' => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                            quoted: false,
                        });
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                            quoted: false,
                        });
                    }
                }
                _ => cur.push(ch),
            }
        }
        if in_quote {
            return Err(Error::Parse {
                line: line_no,
                message: "unterminated quoted string".into(),
            });
        }
        if !cur.is_empty() {
            tokens.push(Token {
                line: line_no,
                text: cur,
                quoted: false,
            });
        }
    }
    Ok(tokens)
}

struct Cursor<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.pos);
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn current_line(&self) -> usize {
        self.peek()
            .or_else(|| self.tokens.last())
            .map(|t| t.line)
            .unwrap_or(1)
    }

    fn expect(&mut self, expected: &str) -> Result<&'a Token> {
        let line = self.current_line();
        let tok = self.next().ok_or_else(|| Error::Parse {
            line,
            message: format!("expected '{expected}', got EOF"),
        })?;
        if tok.text != expected {
            return Err(Error::Parse {
                line: tok.line,
                message: format!("expected '{expected}', got '{}'", tok.text),
            });
        }
        Ok(tok)
    }

    fn next_ident(&mut self, ctx: &str) -> Result<&'a Token> {
        let line = self.current_line();
        self.next().ok_or_else(|| Error::Parse {
            line,
            message: format!("unexpected EOF while reading {ctx}"),
        })
    }

    fn next_f32(&mut self, ctx: &str) -> Result<f32> {
        let tok = self.next_ident(ctx)?;
        let val = tok.text.parse::<f32>().map_err(|_| Error::Parse {
            line: tok.line,
            message: format!("invalid float '{}' for {ctx}", tok.text),
        })?;
        if !val.is_finite() {
            return Err(Error::Parse {
                line: tok.line,
                message: format!("non-finite float '{}' for {ctx}", tok.text),
            });
        }
        Ok(val)
    }

    fn next_u32(&mut self, ctx: &str) -> Result<u32> {
        let tok = self.next_ident(ctx)?;
        tok.text.parse::<u32>().map_err(|_| Error::Parse {
            line: tok.line,
            message: format!("invalid unsigned integer '{}' for {ctx}", tok.text),
        })
    }

    fn next_bool(&mut self, ctx: &str) -> Result<bool> {
        let tok = self.next_ident(ctx)?;
        match tok.text.as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            other => Err(Error::Parse {
                line: tok.line,
                message: format!("invalid bool '{other}' for {ctx}"),
            }),
        }
    }

    fn next_vec3(&mut self, ctx: &str) -> Result<Vec3> {
        let x = self.next_f32(ctx)?;
        let y = self.next_f32(ctx)?;
        let z = self.next_f32(ctx)?;
        Ok(Vec3::new(x, y, z))
    }

    fn next_vec2(&mut self, ctx: &str) -> Result<[f32; 2]> {
        let x = self.next_f32(ctx)?;
        let y = self.next_f32(ctx)?;
        Ok([x, y])
    }

    fn next_color(&mut self, ctx: &str) -> Result<Rgb> {
        let first = self.next_ident(ctx)?;
        if first.quoted || first.text.starts_with('#') || first.text.starts_with("0x") {
            let trimmed = first.text.strip_prefix("0x").unwrap_or(&first.text);
            return Rgb::from_hex(trimmed).ok_or_else(|| Error::Parse {
                line: first.line,
                message: format!("invalid hex color '{}' for {ctx}", first.text),
            });
        }
        let r = first.text.parse::<f32>().map_err(|_| Error::Parse {
            line: first.line,
            message: format!("invalid color component '{}' for {ctx}", first.text),
        })?;
        let g = self.next_f32(ctx)?;
        let b = self.next_f32(ctx)?;
        if !r.is_finite() || r < 0.0 || g < 0.0 || b < 0.0 {
            return Err(Error::Parse {
                line: first.line,
                message: format!("invalid color values for {ctx}"),
            });
        }
        Ok(Rgb::new(r, g, b))
    }

    fn next_rgba_u8(&mut self, ctx: &str) -> Result<[u8; 4]> {
        let first = self.next_ident(ctx)?;
        if matches!(first.text.as_str(), "transparent" | "none" | "clear") {
            return Ok([0, 0, 0, 0]);
        }
        if first.quoted || first.text.starts_with('#') || first.text.starts_with("0x") {
            let trimmed = first.text.strip_prefix("0x").unwrap_or(&first.text);
            return parse_hex_rgba_u8(trimmed).ok_or_else(|| Error::Parse {
                line: first.line,
                message: format!("invalid hex RGBA '{}' for {ctx}", first.text),
            });
        }
        let r = first.text.parse::<f32>().map_err(|_| Error::Parse {
            line: first.line,
            message: format!("invalid color component '{}' for {ctx}", first.text),
        })?;
        let g = self.next_f32(ctx)?;
        let b = self.next_f32(ctx)?;
        if !r.is_finite() || r < 0.0 || g < 0.0 || b < 0.0 {
            return Err(Error::Parse {
                line: first.line,
                message: format!("invalid negative color component for {ctx}"),
            });
        }
        let s = Rgb::new(r, g, b).to_srgb_u8();
        Ok([s[0], s[1], s[2], 255])
    }
}

struct RawShot {
    name: String,
    duration: Option<f32>,
    path: Option<CameraPath>,
    pos: Option<Vec3>,
    target: Option<Vec3>,
    speed: Option<f32>,
    bob: Option<f32>,
    fov: Option<f32>,
    sway: Option<f32>,
    radius: Option<f32>,
    transition: TransitionKind,
    transition_secs: Option<f32>,
    line: usize,
}

pub fn parse_scene(src: &str) -> Result<SceneSpec> {
    let tokens = tokenize(src)?;
    let mut cur = Cursor {
        tokens: &tokens,
        pos: 0,
    };
    let mut spec = SceneSpec::default();
    let mut seen_render = false;
    let mut seen_camera = false;
    let mut seen_light = false;
    let mut seen_biome = false;
    let mut seen_atmosphere = false;
    let mut render_fov_override: Option<f32> = None;
    let mut render_flags = RenderParseFlags::default();
    let mut camera_fov_set = false;
    let mut raw_shots: Vec<RawShot> = Vec::new();

    while let Some(block_tok) = cur.next() {
        let block_name = block_tok.text.as_str();
        let block_line = block_tok.line;
        if block_name == "pipeline" {
            spec.render.pipeline = parse_pipeline_token(&mut cur, "pipeline")?;
            continue;
        }
        if block_name == "scene_preset" {
            spec.scene_preset = parse_preset_token(&mut cur, "scene_preset")?;
            spec.explicit_preset = true;
            continue;
        }
        if block_name == "stamp" {
            if spec.stamps.len() >= MAX_STAMPS {
                return Err(Error::Validation(format!(
                    "stamp count exceeds hard cap {}",
                    MAX_STAMPS
                )));
            }
            let stamp_name = cur.next_ident("stamp name")?.text.clone();
            cur.expect("{")?;
            spec.stamps.push(parse_stamp_block(&stamp_name, block_line, &mut cur)?);
            continue;
        }
        if block_name == "layer" {
            if spec.layers.len() >= MAX_LAYERS {
                return Err(Error::Validation(format!(
                    "layer count {} exceeds hard cap {}",
                    spec.layers.len(),
                    MAX_LAYERS
                )));
            }
            let layer_kind = cur.next_ident("layer kind")?.text.clone();
            cur.expect("{")?;
            spec.layers
                .push(parse_layer_block(&layer_kind, block_line, &mut cur)?);
            continue;
        }
        if block_name == "shot" {
            if raw_shots.len() >= MAX_SHOTS {
                return Err(Error::Validation(format!(
                    "shot count exceeds hard cap {}",
                    MAX_SHOTS
                )));
            }
            let shot_name = cur.next_ident("shot name")?.text.clone();
            cur.expect("{")?;
            raw_shots.push(parse_shot_block(&shot_name, block_line, &mut cur)?);
            continue;
        }
        cur.expect("{")?;

        match block_name {
            "render" => {
                if seen_render {
                    return Err(Error::Parse {
                        line: block_line,
                        message: "duplicate 'render' block".into(),
                    });
                }
                seen_render = true;
                parse_render_block(
                    &mut cur,
                    &mut spec.render,
                    &mut render_fov_override,
                    &mut render_flags,
                )?;
            }
            "atmosphere" => {
                if seen_atmosphere {
                    return Err(Error::Parse {
                        line: block_line,
                        message: "duplicate 'atmosphere' block".into(),
                    });
                }
                seen_atmosphere = true;
                parse_atmosphere_block(
                    &mut cur,
                    &mut spec.atmosphere,
                    &mut spec.scene_preset,
                    &mut spec.explicit_preset,
                )?;
            }
            "camera" => {
                if seen_camera {
                    return Err(Error::Parse {
                        line: block_line,
                        message: "duplicate 'camera' block".into(),
                    });
                }
                seen_camera = true;
                parse_camera_block(&mut cur, &mut spec.camera, &mut camera_fov_set)?;
            }
            "light" => {
                if seen_light {
                    return Err(Error::Parse {
                        line: block_line,
                        message: "duplicate 'light' block".into(),
                    });
                }
                seen_light = true;
                parse_light_block(&mut cur, &mut spec.light)?;
            }
            "biome" => {
                if seen_biome {
                    return Err(Error::Parse {
                        line: block_line,
                        message: "duplicate 'biome' block".into(),
                    });
                }
                seen_biome = true;
                parse_biome_block(&mut cur, &mut spec.biome)?;
            }
            "sphere"
            | "box"
            | "capsule"
            | "cylinder"
            | "cone"
            | "plane"
            | "torus"
            | "ellipsoid"
            | "round_cone"
            | "terrain"
            | "water_plane" => {
                if spec.primitives.len() >= MAX_PRIMITIVES {
                    return Err(Error::Validation(format!(
                        "primitive count exceeds hard cap {}",
                        MAX_PRIMITIVES
                    )));
                }
                let prim = parse_primitive_block(block_name, &mut cur)?;
                spec.primitives.push(prim);
            }
            other => {
                return Err(Error::Parse {
                    line: block_line,
                    message: format!("unknown block '{other}'"),
                });
            }
        }
    }

    if !camera_fov_set {
        if let Some(fov) = render_fov_override {
            spec.camera.fov = fov;
        }
    }

    if spec.render.pipeline == PipelineKind::Pathtrace {
        if !render_flags.w {
            spec.render.width = 640;
        }
        if !render_flags.h {
            spec.render.height = 360;
        }
        if !render_flags.steps {
            spec.render.max_steps = 180;
        }
        if !render_flags.dist {
            spec.render.max_dist = 140.0;
        }
        if !render_flags.duration {
            spec.render.duration = 1.0 / (spec.render.fps.max(1) as f32);
        }
    }

    if !spec.explicit_preset
        && (spec.render.pipeline == PipelineKind::Pathtrace
            || !spec.layers.is_empty()
            || (spec.render.pipeline.is_rgb_pipeline()
                && (!spec.primitives.is_empty() || spec.biome.kind != BiomeKind::None)))
    {
        spec.scene_preset = ColorPreset::Custom;
    }

    for rs in raw_shots {
        let duration = rs.duration.ok_or_else(|| Error::Parse {
            line: rs.line,
            message: format!("shot '{}' missing required 'duration'", rs.name),
        })?;
        let mut cam = spec.camera.clone();
        if let Some(p) = rs.path {
            cam.path = p;
        }
        if let Some(pos) = rs.pos {
            cam.pos = pos;
        }
        if let Some(target) = rs.target {
            cam.target = target;
        }
        if let Some(speed) = rs.speed {
            cam.speed = speed;
        }
        if let Some(bob) = rs.bob {
            cam.bob = bob;
        }
        if let Some(fov) = rs.fov {
            cam.fov = fov;
        }
        if let Some(sway) = rs.sway {
            cam.sway = sway;
        }
        if let Some(radius) = rs.radius {
            cam.radius = radius;
        }
        let default_trans_secs = match rs.transition {
            TransitionKind::Cut => 0.0,
            TransitionKind::Dissolve => 0.8f32.min(duration * 0.5),
        };
        spec.shots.push(ShotSpec {
            name: rs.name,
            duration,
            camera: cam,
            transition: rs.transition,
            transition_secs: rs.transition_secs.unwrap_or(default_trans_secs),
        });
    }

    spec.validate()?;
    Ok(spec)
}

fn parse_camera_path_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<CameraPath> {
    let p = cur.next_ident(ctx)?;
    match p.text.as_str() {
        "static" => Ok(CameraPath::Static),
        "walk" => Ok(CameraPath::Walk),
        "orbit" => Ok(CameraPath::Orbit),
        "tunnel" => Ok(CameraPath::Tunnel),
        other => Err(Error::Parse {
            line: p.line,
            message: format!("unknown camera path '{other}' (expected static|walk|orbit|tunnel)"),
        }),
    }
}

fn parse_shot_block(name: &str, block_line: usize, cur: &mut Cursor<'_>) -> Result<RawShot> {
    let mut rs = RawShot {
        name: name.to_string(),
        duration: None,
        path: None,
        pos: None,
        target: None,
        speed: None,
        bob: None,
        fov: None,
        sway: None,
        radius: None,
        transition: TransitionKind::Cut,
        transition_secs: None,
        line: block_line,
    };
    loop {
        let tok = cur.next_ident("shot field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(rs),
            "duration" => rs.duration = Some(cur.next_f32("shot.duration")?),
            "camera" | "path" => rs.path = Some(parse_camera_path_token(cur, "shot.camera")?),
            "pos" => rs.pos = Some(cur.next_vec3("shot.pos")?),
            "target" => rs.target = Some(cur.next_vec3("shot.target")?),
            "speed" => rs.speed = Some(cur.next_f32("shot.speed")?),
            "bob" => rs.bob = Some(cur.next_f32("shot.bob")?),
            "fov" => rs.fov = Some(cur.next_f32("shot.fov")?),
            "sway" => rs.sway = Some(cur.next_f32("shot.sway")?),
            "radius" => rs.radius = Some(cur.next_f32("shot.radius")?),
            "transition" => {
                let t = cur.next_ident("shot.transition")?;
                rs.transition = match t.text.as_str() {
                    "cut" => TransitionKind::Cut,
                    "dissolve" => TransitionKind::Dissolve,
                    other => {
                        return Err(Error::Parse {
                            line: t.line,
                            message: format!(
                                "unknown transition '{other}' (expected cut|dissolve)"
                            ),
                        });
                    }
                };
            }
            "transition_secs" => {
                rs.transition_secs = Some(cur.next_f32("shot.transition_secs")?);
            }
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in shot block"),
                });
            }
        }
    }
}

fn parse_pipeline_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<PipelineKind> {
    let t = cur.next_ident(ctx)?;
    match t.text.as_str() {
        "1bit" | "onebit" => Ok(PipelineKind::OneBit),
        "color" | "rgb" => Ok(PipelineKind::Color),
        "pathtrace" | "pbr" | "photo" => Ok(PipelineKind::Pathtrace),
        other => Err(Error::Parse {
            line: t.line,
            message: format!("unknown pipeline '{other}' (expected 1bit|color|pathtrace)"),
        }),
    }
}

#[derive(Default)]
struct RenderParseFlags {
    w: bool,
    h: bool,
    steps: bool,
    dist: bool,
    duration: bool,
}

fn parse_preset_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<ColorPreset> {
    let t = cur.next_ident(ctx)?;
    match t.text.as_str() {
        "lakeside_seasons" | "lakeside" => Ok(ColorPreset::LakesideSeasons),
        "weather_waterfall" | "waterfall" => Ok(ColorPreset::WeatherWaterfall),
        "christmas_tree" | "christmas" | "holiday_tree" => Ok(ColorPreset::ChristmasTree),
        "custom" | "layers" => Ok(ColorPreset::Custom),
        other => Err(Error::Parse {
            line: t.line,
            message: format!(
                "unknown scene_preset '{other}' (expected lakeside_seasons|weather_waterfall|christmas_tree|custom)"
            ),
        }),
    }
}

fn parse_atmosphere_block(
    cur: &mut Cursor<'_>,
    a: &mut AtmosphereConfig,
    preset_out: &mut ColorPreset,
    explicit_preset: &mut bool,
) -> Result<()> {
    loop {
        let tok = cur.next_ident("atmosphere field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "preset" | "scene_preset" => {
                *preset_out = parse_preset_token(cur, "atmosphere.preset")?;
                *explicit_preset = true;
            }
            "bloom_threshold" => a.bloom_threshold = cur.next_f32("atmosphere.bloom_threshold")?,
            "bloom_strength" => a.bloom_strength = cur.next_f32("atmosphere.bloom_strength")?,
            "haze_strength" => a.haze_strength = cur.next_f32("atmosphere.haze_strength")?,
            "season_cycle" => a.season_cycle = cur.next_bool("atmosphere.season_cycle")?,
            "water_level" => a.water_level = cur.next_f32("atmosphere.water_level")?,
            "wind" => a.wind = cur.next_f32("atmosphere.wind")?,
            "rain" => a.rain = cur.next_f32("atmosphere.rain")?,
            "snow" => a.snow = cur.next_f32("atmosphere.snow")?,
            "fireflies" => a.fireflies = cur.next_u32("atmosphere.fireflies")?,
            "seed" => a.seed = cur.next_u32("atmosphere.seed")?,
            "palette" => {
                let p = cur.next_ident("atmosphere.palette")?;
                a.palette = match p.text.as_str() {
                    "auto" => AtmospherePalette::Auto,
                    "warm_autumn" | "autumn" => AtmospherePalette::WarmAutumn,
                    "winter_frost" | "winter" => AtmospherePalette::WinterFrost,
                    "summer_dusk" | "summer" => AtmospherePalette::SummerDusk,
                    "moonlit_storm" | "moonlit" | "storm" => AtmospherePalette::MoonlitStorm,
                    other => {
                        return Err(Error::Parse {
                            line: p.line,
                            message: format!("unknown atmosphere palette '{other}'"),
                        });
                    }
                };
            }
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in atmosphere block"),
                });
            }
        }
    }
}

fn parse_render_block(
    cur: &mut Cursor<'_>,
    r: &mut RenderConfig,
    fov_out: &mut Option<f32>,
    flags: &mut RenderParseFlags,
) -> Result<()> {
    loop {
        let tok = cur.next_ident("render field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "pipeline" => r.pipeline = parse_pipeline_token(cur, "render.pipeline")?,
            "width" => {
                r.width = cur.next_u32("render.width")?;
                flags.w = true;
            }
            "height" => {
                r.height = cur.next_u32("render.height")?;
                flags.h = true;
            }
            "fps" => r.fps = cur.next_u32("render.fps")?,
            "duration" => {
                r.duration = cur.next_f32("render.duration")?;
                flags.duration = true;
            }
            "loop" => r.looping = cur.next_bool("render.loop")?,
            "dither" => {
                let d = cur.next_ident("render.dither")?;
                r.dither = match d.text.as_str() {
                    "blue" => DitherKind::Blue,
                    "bayer" => DitherKind::Bayer,
                    other => {
                        return Err(Error::Parse {
                            line: d.line,
                            message: format!("unknown dither '{other}' (expected blue|bayer)"),
                        });
                    }
                };
            }
            "hysteresis" => r.hysteresis = cur.next_f32("render.hysteresis")?,
            "max_steps" => {
                r.max_steps = cur.next_u32("render.max_steps")?;
                flags.steps = true;
            }
            "max_dist" => {
                r.max_dist = cur.next_f32("render.max_dist")?;
                flags.dist = true;
            }
            "reproject" => r.reproject = cur.next_bool("render.reproject")?,
            "fov" => *fov_out = Some(cur.next_f32("render.fov")?),
            "samples" => r.samples = cur.next_u32("render.samples")?,
            "max_bounces" => r.max_bounces = cur.next_u32("render.max_bounces")?,
            "aperture" => r.aperture = cur.next_f32("render.aperture")?,
            "focus_dist" => r.focus_dist = cur.next_f32("render.focus_dist")?,
            "exposure" => r.exposure = cur.next_f32("render.exposure")?,
            "adaptive_tol" => r.adaptive_tol = cur.next_f32("render.adaptive_tol")?,
            "denoise" => r.denoise = cur.next_bool("render.denoise")?,
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in render block"),
                });
            }
        }
    }
}

fn parse_camera_block(
    cur: &mut Cursor<'_>,
    c: &mut CameraConfig,
    fov_set: &mut bool,
) -> Result<()> {
    loop {
        let tok = cur.next_ident("camera field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "path" => c.path = parse_camera_path_token(cur, "camera.path")?,
            "pos" => c.pos = cur.next_vec3("camera.pos")?,
            "target" => c.target = cur.next_vec3("camera.target")?,
            "speed" => c.speed = cur.next_f32("camera.speed")?,
            "bob" => c.bob = cur.next_f32("camera.bob")?,
            "fov" => {
                c.fov = cur.next_f32("camera.fov")?;
                *fov_set = true;
            }
            "sway" => c.sway = cur.next_f32("camera.sway")?,
            "radius" => c.radius = cur.next_f32("camera.radius")?,
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in camera block"),
                });
            }
        }
    }
}

fn parse_light_block(cur: &mut Cursor<'_>, l: &mut LightConfig) -> Result<()> {
    loop {
        let tok = cur.next_ident("light field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "dir" => {
                let raw = cur.next_vec3("light.dir")?;
                if raw.length_sq() < 1e-8 {
                    return Err(Error::Validation(
                        "light.dir cannot be zero vector".into(),
                    ));
                }
                l.dir = raw.normalize();
            }
            "fog_density" => l.fog_density = cur.next_f32("light.fog_density")?,
            "fog_bias" => l.fog_bias = cur.next_f32("light.fog_bias")?,
            "ambient" => l.ambient = cur.next_f32("light.ambient")?,
            "shadow_softness" => l.shadow_softness = cur.next_f32("light.shadow_softness")?,
            "ao_strength" => l.ao_strength = cur.next_f32("light.ao_strength")?,
            "contrast" => l.contrast = cur.next_f32("light.contrast")?,
            "color" => l.color = cur.next_color("light.color")?,
            "sky_top" => l.sky_top = cur.next_color("light.sky_top")?,
            "sky_horizon" => l.sky_horizon = cur.next_color("light.sky_horizon")?,
            "fog_color" => l.fog_color = cur.next_color("light.fog_color")?,
            "sun_size" => l.sun_size = cur.next_f32("light.sun_size")?,
            "cloud_coverage" => l.cloud_coverage = cur.next_f32("light.cloud_coverage")?,
            "cloud_density" => l.cloud_density = cur.next_f32("light.cloud_density")?,
            "god_rays" => l.god_rays = cur.next_f32("light.god_rays")?,
            "sky_exposure" => l.sky_exposure = cur.next_f32("light.sky_exposure")?,
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in light block"),
                });
            }
        }
    }
}

fn parse_biome_block(cur: &mut Cursor<'_>, b: &mut BiomeConfig) -> Result<()> {
    loop {
        let tok = cur.next_ident("biome field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "kind" => {
                let k = cur.next_ident("biome.kind")?;
                b.kind = match k.text.as_str() {
                    "none" => BiomeKind::None,
                    "forest" => BiomeKind::Forest,
                    "tunnel" => BiomeKind::Tunnel,
                    "rain" => BiomeKind::Rain,
                    "monolith" => BiomeKind::Monolith,
                    other => {
                        return Err(Error::Parse {
                            line: k.line,
                            message: format!(
                                "unknown biome '{other}' (expected none|forest|tunnel|rain|monolith)"
                            ),
                        });
                    }
                };
            }
            "seed" => b.seed = cur.next_u32("biome.seed")?,
            "density" => b.density = cur.next_f32("biome.density")?,
            "wind" => b.wind = cur.next_f32("biome.wind")?,
            "cell_size" => b.cell_size = cur.next_f32("biome.cell_size")?,
            "corridor_width" => b.corridor_width = cur.next_f32("biome.corridor_width")?,
            "ground_y" => b.ground_y = cur.next_f32("biome.ground_y")?,
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in biome block"),
                });
            }
        }
    }
}

fn parse_primitive_block(kind: &str, cur: &mut Cursor<'_>) -> Result<PrimitiveSpec> {
    let mut pos = Vec3::ZERO;
    let mut rot_deg = Vec3::ZERO;
    let mut op = CsgOp::Union;
    let mut repeat = Vec3::ZERO;
    let mut albedo = 1.0f32;
    let mut albedo_set = false;
    let mut color: Option<Rgb> = None;
    let mut emissive = Rgb::BLACK;
    let mut roughness = 0.45f32;
    let mut pattern = SurfacePattern::Solid;
    let mut metallic = 0.0f32;
    let mut ior = 1.5f32;
    let mut transmission = 0.0f32;
    let mut clearcoat = 0.0f32;
    let mut absorption = Rgb::new(0.08, 0.04, 0.02);
    let mut bump_amp = 0.0f32;
    let mut bump_scale = 4.0f32;
    let mut wetness = 0.0f32;
    let mut material: Option<String> = None;

    let mut radius = 1.0f32;
    let mut minor_radius = 0.35f32;
    let mut r2 = 0.25f32;
    let mut half_extents = Vec3::splat(0.5);
    let mut round = 0.0f32;
    let mut height = if kind == "terrain" { 6.0 } else { 2.0 };
    let mut cap_a: Option<Vec3> = None;
    let mut cap_b: Option<Vec3> = None;
    let mut plane_normal = Vec3::Y;
    let mut plane_offset: Option<f32> = None;
    let mut plane_y: Option<f32> = None;
    let mut terrain_freq = 0.08f32;
    let mut terrain_octaves = 5u32;
    let mut snow_height = 3.5f32;
    let mut terrain_seed = 1337u32;
    let mut wave_amp = 0.06f32;
    let mut wave_freq = 1.6f32;

    loop {
        let tok = cur.next_ident("primitive field or '}'")?;
        match tok.text.as_str() {
            "}" => break,
            "pos" => pos = cur.next_vec3("primitive.pos")?,
            "rot" => rot_deg = cur.next_vec3("primitive.rot")?,
            "repeat" => repeat = cur.next_vec3("primitive.repeat")?,
            "albedo" => {
                albedo = cur.next_f32("primitive.albedo")?;
                albedo_set = true;
            }
            "color" => color = Some(cur.next_color("primitive.color")?),
            "emissive" => emissive = cur.next_color("primitive.emissive")?,
            "roughness" => roughness = cur.next_f32("primitive.roughness")?,
            "metallic" => metallic = cur.next_f32("primitive.metallic")?,
            "ior" => ior = cur.next_f32("primitive.ior")?,
            "transmission" => transmission = cur.next_f32("primitive.transmission")?,
            "clearcoat" => clearcoat = cur.next_f32("primitive.clearcoat")?,
            "absorption" => absorption = cur.next_color("primitive.absorption")?,
            "bump_amp" => bump_amp = cur.next_f32("primitive.bump_amp")?,
            "bump_scale" => bump_scale = cur.next_f32("primitive.bump_scale")?,
            "wetness" => wetness = cur.next_f32("primitive.wetness")?,
            "material" => material = Some(cur.next_ident("primitive.material")?.text.clone()),
            "pattern" => {
                let pt = cur.next_ident("primitive.pattern")?;
                pattern = match pt.text.as_str() {
                    "solid" => SurfacePattern::Solid,
                    "checker" => SurfacePattern::Checker,
                    "fbm" => SurfacePattern::Fbm,
                    "grid" => SurfacePattern::Grid,
                    "rings" => SurfacePattern::Rings,
                    "marble" => SurfacePattern::Marble,
                    "wood" => SurfacePattern::Wood,
                    "rock" => SurfacePattern::Rock,
                    "brick" => SurfacePattern::Brick,
                    "sand" => SurfacePattern::Sand,
                    "water" => SurfacePattern::Water,
                    other => {
                        return Err(Error::Parse {
                            line: pt.line,
                            message: format!(
                                "unknown pattern '{other}' (expected solid|checker|fbm|grid|rings|marble|wood|rock|brick|sand|water)"
                            ),
                        });
                    }
                };
            }
            "op" => {
                let op_tok = cur.next_ident("primitive.op")?;
                op = match op_tok.text.as_str() {
                    "union" => CsgOp::Union,
                    "smooth_union" => CsgOp::SmoothUnion(cur.next_f32("op.smooth_union")?),
                    "subtract" => CsgOp::Subtract,
                    "smooth_subtract" => {
                        CsgOp::SmoothSubtract(cur.next_f32("op.smooth_subtract")?)
                    }
                    other => {
                        return Err(Error::Parse {
                            line: op_tok.line,
                            message: format!(
                                "unknown op '{other}' (expected union|smooth_union|subtract|smooth_subtract)"
                            ),
                        });
                    }
                };
            }
            "radius" | "major" if kind != "plane" && kind != "box" && kind != "ellipsoid" => {
                radius = cur.next_f32("primitive.radius")?;
            }
            "minor" | "tube_radius" if kind == "torus" => {
                minor_radius = cur.next_f32("torus.minor")?;
            }
            "r1" if kind == "round_cone" => radius = cur.next_f32("round_cone.r1")?,
            "r2" if kind == "round_cone" => r2 = cur.next_f32("round_cone.r2")?,
            "radii" if kind == "ellipsoid" => half_extents = cur.next_vec3("ellipsoid.radii")?,
            "size" if kind == "box" || kind == "ellipsoid" => {
                let full = cur.next_vec3("shape.size")?;
                half_extents = full.scale(0.5);
            }
            "half_size" if kind == "box" => {
                half_extents = cur.next_vec3("box.half_size")?;
            }
            "round" if kind == "box" => {
                round = cur.next_f32("box.round")?;
            }
            "height"
                if kind == "capsule"
                    || kind == "cylinder"
                    || kind == "cone"
                    || kind == "round_cone"
                    || kind == "terrain" =>
            {
                height = cur.next_f32("primitive.height")?;
            }
            "freq" if kind == "terrain" => terrain_freq = cur.next_f32("terrain.freq")?,
            "octaves" if kind == "terrain" => terrain_octaves = cur.next_u32("terrain.octaves")?,
            "snow_height" if kind == "terrain" => snow_height = cur.next_f32("terrain.snow_height")?,
            "seed" if kind == "terrain" || kind == "water_plane" => {
                terrain_seed = cur.next_u32("primitive.seed")?;
            }
            "wave_amp" if kind == "water_plane" => {
                wave_amp = cur.next_f32("water_plane.wave_amp")?;
            }
            "wave_freq" if kind == "water_plane" => {
                wave_freq = cur.next_f32("water_plane.wave_freq")?;
            }
            "a" if kind == "capsule" => {
                cap_a = Some(cur.next_vec3("capsule.a")?);
            }
            "b" if kind == "capsule" => {
                cap_b = Some(cur.next_vec3("capsule.b")?);
            }
            "normal" if kind == "plane" => {
                let n = cur.next_vec3("plane.normal")?;
                if n.length_sq() < 1e-8 {
                    return Err(Error::Validation(
                        "plane.normal cannot be zero vector".into(),
                    ));
                }
                plane_normal = n.normalize();
            }
            "offset" if kind == "plane" => {
                plane_offset = Some(cur.next_f32("plane.offset")?);
            }
            "y" if kind == "plane" || kind == "terrain" || kind == "water_plane" => {
                plane_y = Some(cur.next_f32("primitive.y")?);
            }
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' for '{kind}' primitive"),
                });
            }
        }
    }

    let shape = match kind {
        "sphere" => Shape::Sphere { radius },
        "box" => Shape::Box {
            half_extents,
            round,
        },
        "capsule" => {
            let a = cap_a.unwrap_or_else(|| Vec3::new(0.0, -0.5 * height, 0.0));
            let b = cap_b.unwrap_or_else(|| Vec3::new(0.0, 0.5 * height, 0.0));
            Shape::Capsule { a, b, radius }
        }
        "cylinder" => Shape::Cylinder {
            radius,
            half_height: height * 0.5,
        },
        "cone" => Shape::Cone { radius, height },
        "plane" => {
            let offset = if let Some(off) = plane_offset {
                off
            } else if let Some(y) = plane_y {
                -y
            } else {
                -plane_normal.dot(pos)
            };
            Shape::Plane {
                normal: plane_normal,
                offset,
            }
        }
        "torus" => Shape::Torus {
            major: radius,
            minor: minor_radius,
        },
        "ellipsoid" => Shape::Ellipsoid {
            radii: half_extents,
        },
        "round_cone" => Shape::RoundCone {
            r1: radius,
            r2,
            height,
        },
        "terrain" => {
            if let Some(y) = plane_y {
                pos.y = y;
            }
            Shape::Terrain {
                height,
                freq: terrain_freq,
                octaves: terrain_octaves,
                snow_height,
                seed: terrain_seed,
            }
        }
        "water_plane" => Shape::WaterPlane {
            y: plane_y.unwrap_or(pos.y),
            wave_amp,
            wave_freq,
            seed: terrain_seed,
        },
        _ => unreachable!(),
    };

    let final_albedo = if !albedo_set {
        if let Some(c) = color {
            c.luma().clamp(0.05, 1.0)
        } else {
            albedo
        }
    } else {
        albedo
    };
    let final_color = color.unwrap_or_else(|| Rgb::splat(final_albedo));

    Ok(PrimitiveSpec {
        shape,
        pos,
        rot_deg,
        op,
        repeat,
        albedo: final_albedo,
        color: final_color,
        emissive,
        roughness,
        pattern,
        metallic,
        ior,
        transmission,
        clearcoat,
        absorption,
        bump_amp,
        bump_scale,
        wetness,
        material,
    })
}

fn parse_material_tag_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<MaterialTag> {
    let t = cur.next_ident(ctx)?;
    match t.text.as_str() {
        "sky" => Ok(MaterialTag::Sky),
        "foliage" => Ok(MaterialTag::Foliage),
        "wood" => Ok(MaterialTag::Wood),
        "grass" => Ok(MaterialTag::Grass),
        "water" => Ok(MaterialTag::Water),
        "foam" => Ok(MaterialTag::Foam),
        "rain" => Ok(MaterialTag::Rain),
        "snow" => Ok(MaterialTag::Snow),
        "firefly" => Ok(MaterialTag::Firefly),
        "stone" => Ok(MaterialTag::Stone),
        "solid" => Ok(MaterialTag::Solid),
        other => Err(Error::Parse {
            line: t.line,
            message: format!("unknown material tag '{other}'"),
        }),
    }
}

fn parse_blend_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<BlendMode> {
    let t = cur.next_ident(ctx)?;
    match t.text.as_str() {
        "normal" => Ok(BlendMode::Normal),
        "add" => Ok(BlendMode::Add),
        "multiply" | "mul" => Ok(BlendMode::Multiply),
        "screen" => Ok(BlendMode::Screen),
        other => Err(Error::Parse {
            line: t.line,
            message: format!("unknown blend mode '{other}' (expected normal|add|multiply|screen)"),
        }),
    }
}

fn parse_anchor_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<SpriteAnchor> {
    let t = cur.next_ident(ctx)?;
    match t.text.as_str() {
        "center" => Ok(SpriteAnchor::Center),
        "bottom_center" | "bottom" => Ok(SpriteAnchor::BottomCenter),
        "top_left" | "topleft" => Ok(SpriteAnchor::TopLeft),
        other => Err(Error::Parse {
            line: t.line,
            message: format!("unknown anchor '{other}' (expected center|bottom_center|top_left)"),
        }),
    }
}

fn parse_stamp_block(name: &str, block_line: usize, cur: &mut Cursor<'_>) -> Result<NamedStamp> {
    if name.is_empty() {
        return Err(Error::Parse {
            line: block_line,
            message: "stamp name cannot be empty".into(),
        });
    }
    let mut tag = MaterialTag::Solid;
    let mut palette: Vec<(char, [u8; 4])> = vec![('.', [0, 0, 0, 0]), (' ', [0, 0, 0, 0])];
    let mut rows: Vec<String> = Vec::new();

    loop {
        let tok = cur.next_ident("stamp field or '}'")?;
        match tok.text.as_str() {
            "}" => break,
            "tag" => tag = parse_material_tag_token(cur, "stamp.tag")?,
            "map" | "char" | "key" => {
                let ktok = cur.next_ident("stamp.map key")?;
                let mut chars = ktok.text.chars();
                let ch = chars.next().ok_or_else(|| Error::Parse {
                    line: ktok.line,
                    message: "stamp map character cannot be empty".into(),
                })?;
                if chars.next().is_some() {
                    return Err(Error::Parse {
                        line: ktok.line,
                        message: format!("stamp map key '{}' must be a single character", ktok.text),
                    });
                }
                let rgba = cur.next_rgba_u8("stamp.map color")?;
                if let Some(slot) = palette.iter_mut().find(|(k, _)| *k == ch) {
                    slot.1 = rgba;
                } else {
                    palette.push((ch, rgba));
                }
            }
            "row" => {
                if rows.len() >= MAX_STAMP_DIM {
                    return Err(Error::Validation(format!(
                        "stamp '{name}' exceeds max height {MAX_STAMP_DIM}"
                    )));
                }
                let rtok = cur.next_ident("stamp.row string")?;
                if rtok.text.chars().count() > MAX_STAMP_DIM {
                    return Err(Error::Validation(format!(
                        "stamp '{name}' row exceeds max width {MAX_STAMP_DIM}"
                    )));
                }
                rows.push(rtok.text.clone());
            }
            other => {
                return Err(Error::Parse {
                    line: tok.line,
                    message: format!("unknown field '{other}' in stamp block"),
                });
            }
        }
    }

    if rows.is_empty() {
        return Err(Error::Parse {
            line: block_line,
            message: format!("stamp '{name}' must define at least one 'row'"),
        });
    }
    let row_refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    let sprite = SpriteImage::from_char_grid(&row_refs, &palette, tag);
    Ok(NamedStamp {
        name: name.to_string(),
        sprite,
    })
}

fn parse_layer_block(kind: &str, block_line: usize, cur: &mut Cursor<'_>) -> Result<LayerSpec> {
    match kind {
        "sky" => {
            let mut l = SkyLayer::default();
            loop {
                let tok = cur.next_ident("sky field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Sky(l)),
                    "top" => l.top = cur.next_color("sky.top")?,
                    "mid" => l.mid = cur.next_color("sky.mid")?,
                    "horizon" | "bottom" => l.horizon = cur.next_color("sky.horizon")?,
                    "stars" => l.stars = cur.next_f32("sky.stars")?,
                    "sun" => l.sun = Some(cur.next_vec2("sky.sun")?),
                    "sun_size" => l.sun_size = cur.next_f32("sky.sun_size")?,
                    "sun_color" => l.sun_color = cur.next_color("sky.sun_color")?,
                    "moon" => l.moon = Some(cur.next_vec2("sky.moon")?),
                    "moon_size" => l.moon_size = cur.next_f32("sky.moon_size")?,
                    "moon_color" => l.moon_color = cur.next_color("sky.moon_color")?,
                    "moon_crescent" => l.moon_crescent = cur.next_f32("sky.moon_crescent")?,
                    "aurora" => l.aurora = cur.next_f32("sky.aurora")?,
                    "aurora_color" => l.aurora_color = cur.next_color("sky.aurora_color")?,
                    "seed" => l.seed = cur.next_u32("sky.seed")?,
                    "opacity" => l.opacity = cur.next_f32("sky.opacity")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer sky"),
                        });
                    }
                }
            }
        }
        "ridge" => {
            let mut l = RidgeLayer::default();
            loop {
                let tok = cur.next_ident("ridge field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Ridge(l)),
                    "y" => l.y = cur.next_f32("ridge.y")?,
                    "amp" => l.amp = cur.next_f32("ridge.amp")?,
                    "freq" => l.freq = cur.next_f32("ridge.freq")?,
                    "detail" => l.detail = cur.next_f32("ridge.detail")?,
                    "scroll" => l.scroll = cur.next_f32("ridge.scroll")?,
                    "color" => l.color = cur.next_color("ridge.color")?,
                    "ridge_color" | "rim" => l.ridge_color = cur.next_color("ridge.ridge_color")?,
                    "fog" => l.fog = cur.next_f32("ridge.fog")?,
                    "seed" => l.seed = cur.next_u32("ridge.seed")?,
                    "opacity" => l.opacity = cur.next_f32("ridge.opacity")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer ridge"),
                        });
                    }
                }
            }
        }
        "ground" => {
            let mut l = GroundLayer::default();
            loop {
                let tok = cur.next_ident("ground field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Ground(l)),
                    "y" => l.y = cur.next_f32("ground.y")?,
                    "color" => l.color = cur.next_color("ground.color")?,
                    "rim_color" | "rim" => l.rim_color = cur.next_color("ground.rim_color")?,
                    "grass" => l.grass = cur.next_f32("ground.grass")?,
                    "grass_color" => l.grass_color = cur.next_color("ground.grass_color")?,
                    "wind" => l.wind = cur.next_f32("ground.wind")?,
                    "snow" => l.snow = cur.next_f32("ground.snow")?,
                    "seed" => l.seed = cur.next_u32("ground.seed")?,
                    "opacity" => l.opacity = cur.next_f32("ground.opacity")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer ground"),
                        });
                    }
                }
            }
        }
        "pattern" => {
            let mut l = PatternLayer::default();
            loop {
                let tok = cur.next_ident("pattern field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Pattern(l)),
                    "kind" => {
                        let k = cur.next_ident("pattern.kind")?;
                        l.kind = match k.text.as_str() {
                            "checker" => PatternKind::Checker,
                            "brick" => PatternKind::Brick,
                            "wood" => PatternKind::Wood,
                            "water" => PatternKind::Water,
                            "clouds" => PatternKind::Clouds,
                            "nebula" => PatternKind::Nebula,
                            "circuit" => PatternKind::Circuit,
                            "waves" => PatternKind::Waves,
                            "plasma" => PatternKind::Plasma,
                            other => {
                                return Err(Error::Parse {
                                    line: k.line,
                                    message: format!("unknown pattern kind '{other}'"),
                                });
                            }
                        };
                    }
                    "x" => l.x = cur.next_f32("pattern.x")?,
                    "y" => l.y = cur.next_f32("pattern.y")?,
                    "w" => l.w = cur.next_f32("pattern.w")?,
                    "h" => l.h = cur.next_f32("pattern.h")?,
                    "scale" => l.scale = cur.next_f32("pattern.scale")?,
                    "speed" => l.speed = cur.next_f32("pattern.speed")?,
                    "color_a" | "a" => l.color_a = cur.next_color("pattern.color_a")?,
                    "color_b" | "b" => l.color_b = cur.next_color("pattern.color_b")?,
                    "blend" => l.blend = parse_blend_token(cur, "pattern.blend")?,
                    "opacity" => l.opacity = cur.next_f32("pattern.opacity")?,
                    "glow" => l.glow = cur.next_f32("pattern.glow")?,
                    "seed" => l.seed = cur.next_u32("pattern.seed")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer pattern"),
                        });
                    }
                }
            }
        }
        "shape2d" => {
            let mut l = Shape2dLayer::default();
            loop {
                let tok = cur.next_ident("shape2d field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Shape2d(l)),
                    "kind" => {
                        let k = cur.next_ident("shape2d.kind")?;
                        l.kind = match k.text.as_str() {
                            "disc" => Shape2dKind::Disc,
                            "rect" => Shape2dKind::Rect,
                            "ring" => Shape2dKind::Ring,
                            "glow_disc" | "glow" => Shape2dKind::GlowDisc,
                            other => {
                                return Err(Error::Parse {
                                    line: k.line,
                                    message: format!("unknown shape2d kind '{other}'"),
                                });
                            }
                        };
                    }
                    "x" => l.x = cur.next_f32("shape2d.x")?,
                    "y" => l.y = cur.next_f32("shape2d.y")?,
                    "rx" | "w" => l.rx = cur.next_f32("shape2d.rx")?,
                    "ry" | "h" => l.ry = cur.next_f32("shape2d.ry")?,
                    "r" => {
                        let rad = cur.next_f32("shape2d.r")?;
                        l.rx = rad;
                        l.ry = rad;
                    }
                    "color" => l.color = cur.next_color("shape2d.color")?,
                    "glow" => l.glow = cur.next_f32("shape2d.glow")?,
                    "softness" => l.softness = cur.next_f32("shape2d.softness")?,
                    "thickness" => l.thickness = cur.next_f32("shape2d.thickness")?,
                    "blend" => l.blend = parse_blend_token(cur, "shape2d.blend")?,
                    "opacity" => l.opacity = cur.next_f32("shape2d.opacity")?,
                    "bob_amp" => l.bob_amp = cur.next_f32("shape2d.bob_amp")?,
                    "bob_freq" => l.bob_freq = cur.next_f32("shape2d.bob_freq")?,
                    "sway_amp" => l.sway_amp = cur.next_f32("shape2d.sway_amp")?,
                    "sway_freq" => l.sway_freq = cur.next_f32("shape2d.sway_freq")?,
                    "phase_offset" => l.phase_offset = cur.next_f32("shape2d.phase_offset")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer shape2d"),
                        });
                    }
                }
            }
        }
        "sprite" => {
            let mut l = SpriteLayer::default();
            loop {
                let tok = cur.next_ident("sprite field or '}'")?;
                match tok.text.as_str() {
                    "}" => {
                        validate_asset_ref(&l.asset)?;
                        return Ok(LayerSpec::Sprite(l));
                    }
                    "asset" | "name" | "id" => {
                        l.asset = cur.next_ident("sprite.asset")?.text.clone();
                    }
                    "x" => l.x = cur.next_f32("sprite.x")?,
                    "y" => l.y = cur.next_f32("sprite.y")?,
                    "scale" => l.scale = cur.next_f32("sprite.scale")?,
                    "raw_pixels" => l.raw_pixels = cur.next_bool("sprite.raw_pixels")?,
                    "anchor" => l.anchor = parse_anchor_token(cur, "sprite.anchor")?,
                    "flip_x" => l.flip_x = cur.next_bool("sprite.flip_x")?,
                    "flip_y" => l.flip_y = cur.next_bool("sprite.flip_y")?,
                    "tint" => l.tint = cur.next_color("sprite.tint")?,
                    "opacity" => l.opacity = cur.next_f32("sprite.opacity")?,
                    "glow" => l.glow = cur.next_f32("sprite.glow")?,
                    "epx" => l.epx = cur.next_bool("sprite.epx")?,
                    "blend" => l.blend = parse_blend_token(cur, "sprite.blend")?,
                    "bob_amp" => l.bob_amp = cur.next_f32("sprite.bob_amp")?,
                    "bob_freq" => l.bob_freq = cur.next_f32("sprite.bob_freq")?,
                    "sway_amp" => l.sway_amp = cur.next_f32("sprite.sway_amp")?,
                    "sway_freq" => l.sway_freq = cur.next_f32("sprite.sway_freq")?,
                    "phase_offset" => l.phase_offset = cur.next_f32("sprite.phase_offset")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer sprite"),
                        });
                    }
                }
            }
        }
        "water_mirror" => {
            let mut l = WaterMirrorLayer::default();
            loop {
                let tok = cur.next_ident("water_mirror field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::WaterMirror(l)),
                    "y" => l.y = cur.next_f32("water_mirror.y")?,
                    "tint" => l.tint = cur.next_color("water_mirror.tint")?,
                    "darken" => l.darken = cur.next_f32("water_mirror.darken")?,
                    "ripple_amp" => l.ripple_amp = cur.next_f32("water_mirror.ripple_amp")?,
                    "ripple_freq" => l.ripple_freq = cur.next_f32("water_mirror.ripple_freq")?,
                    "speed" => l.speed = cur.next_f32("water_mirror.speed")?,
                    "glint" => l.glint = cur.next_f32("water_mirror.glint")?,
                    "sun_x" => l.sun_x = cur.next_f32("water_mirror.sun_x")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer water_mirror"),
                        });
                    }
                }
            }
        }
        "particles" => {
            let mut l = ParticlesLayer::default();
            loop {
                let tok = cur.next_ident("particles field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Particles(l)),
                    "kind" => {
                        let k = cur.next_ident("particles.kind")?;
                        l.kind = match k.text.as_str() {
                            "snow" => LayerParticleKind::Snow,
                            "rain" => LayerParticleKind::Rain,
                            "fireflies" => LayerParticleKind::Fireflies,
                            "leaves" => LayerParticleKind::Leaves,
                            "sparks" => LayerParticleKind::Sparks,
                            other => {
                                return Err(Error::Parse {
                                    line: k.line,
                                    message: format!("unknown particle kind '{other}'"),
                                });
                            }
                        };
                    }
                    "count" => l.count = cur.next_u32("particles.count")?,
                    "color" => l.color = cur.next_color("particles.color")?,
                    "size" => l.size = cur.next_f32("particles.size")?,
                    "speed" => l.speed = cur.next_f32("particles.speed")?,
                    "wind" => l.wind = cur.next_f32("particles.wind")?,
                    "glow" => l.glow = cur.next_f32("particles.glow")?,
                    "y_min" => l.y_min = cur.next_f32("particles.y_min")?,
                    "y_max" => l.y_max = cur.next_f32("particles.y_max")?,
                    "seed" => l.seed = cur.next_u32("particles.seed")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer particles"),
                        });
                    }
                }
            }
        }
        "sdf3d" => {
            let mut l = Sdf3dLayer::default();
            loop {
                let tok = cur.next_ident("sdf3d field or '}'")?;
                match tok.text.as_str() {
                    "}" => return Ok(LayerSpec::Sdf3d(l)),
                    "opacity" => l.opacity = cur.next_f32("sdf3d.opacity")?,
                    "bg_transparent" => l.bg_transparent = cur.next_bool("sdf3d.bg_transparent")?,
                    other => {
                        return Err(Error::Parse {
                            line: tok.line,
                            message: format!("unknown field '{other}' in layer sdf3d"),
                        });
                    }
                }
            }
        }
        other => Err(Error::Parse {
            line: block_line,
            message: format!(
                "unknown layer kind '{other}' (expected sky|ridge|ground|pattern|shape2d|sprite|water_mirror|particles|sdf3d)"
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_scene_and_applies_overrides() {
        let src = r#"
            # test scene
            render {
                width 128
                height 36
                fps 30
                duration 4.0
                loop true
                dither blue
                hysteresis 0.08
                max_steps 96
            }
            camera {
                path orbit
                pos 0 2 6
                target 0 1 0
                fov 60
            }
            light {
                dir 0.3 0.9 -0.2
                fog_density 0.04
                fog_bias 0.1
                ambient 0.2
            }
            biome {
                kind monolith
                seed 77
                density 0.8
                wind 0.1
            }
            box {
                pos 0 1 0
                size 1.2 2.4 1.2
                round 0.05
                op union
            }
            sphere {
                pos 0 1.5 0
                radius 0.7
                op smooth_subtract 0.15
                repeat 6 0 6
            }
        "#;

        let mut spec = parse_scene(src).expect("valid scene");
        assert_eq!(spec.frame_count(), 120);
        assert_eq!(spec.primitives.len(), 2);

        spec.apply_overrides(&CliOverrides {
            width: Some(256),
            height: Some(144),
            fps: Some(60),
            loop_flag: Some(false),
            reproject: None,
            threads: Some(2),
            ..Default::default()
        })
        .expect("valid override");
        assert_eq!(spec.render.width, 256);
        assert_eq!(spec.frame_count(), 240);
    }

    #[test]
    fn rejects_post_override_resource_violations() {
        let mut spec = parse_scene("render { width 128 height 36 fps 30 duration 4 }").unwrap();
        // Width not multiple of 64
        assert!(spec
            .apply_overrides(&CliOverrides {
                width: Some(100),
                ..Default::default()
            })
            .is_err());
        // Pixel cap > 2_500_000 (2048 * 1536 = 3_145_728)
        assert!(spec
            .apply_overrides(&CliOverrides {
                width: Some(2048),
                height: Some(1536),
                ..Default::default()
            })
            .is_err());
        // Frame cap > 18_000 (fps=120, duration=200 => 24000)
        let mut long_spec =
            parse_scene("render { width 64 height 32 fps 60 duration 200 }").unwrap();
        assert!(long_spec
            .apply_overrides(&CliOverrides {
                fps: Some(120),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn rejects_malformed_fuzz_and_ceiling_inputs() {
        let bad_inputs = [
            "render { width 64 ",
            "unknown_block { }",
            "render { width NaN }",
            "render { duration inf }",
            "render { max_steps 385 }",
            "render { width 4096 height 64 }",
            "render { fps 0 }",
            "render { hysteresis -0.1 }",
            "sphere { radius -1.0 }",
            "box { size 0 1 1 }",
            "plane { normal 0 0 0 }",
            "render { width 64 } render { width 64 }",
            "}",
        ];
        for sample in bad_inputs {
            assert!(
                parse_scene(sample).is_err(),
                "expected error for malformed input: {sample}"
            );
        }

        // Primitive cap > 4096
        let mut huge = String::from("render { width 64 height 32 }\n");
        for _ in 0..4097 {
            huge.push_str("sphere { radius 1.0 }\n");
        }
        assert!(parse_scene(&huge).is_err());
    }

    #[test]
    fn rejects_path_traversal_on_outputs() {
        assert!(validate_output_path(Path::new("../escape.bvid")).is_err());
        assert!(validate_output_path(Path::new("dir/../../escape.bvid")).is_err());
        assert!(validate_output_path(Path::new("")).is_err());
        assert!(validate_output_path(Path::new("out/render.bvid")).is_ok());
        assert!(validate_output_path(Path::new("/tmp/nullcast_out/a.bvid")).is_ok());
    }

    #[test]
    fn parses_multishot_timeline_and_validates_bounds() {
        let src = r#"
            render { width 64 height 32 fps 30 }
            camera { path walk pos 0 1.6 0 target 0 1.4 -5 fov 58 }
            shot intro {
                duration 2.5
                camera walk
                speed 1.5
                transition cut
            }
            shot reveal {
                duration 3.5
                camera orbit
                pos 0 2.2 -18
                target 0 1.5 -24
                radius 6.0
                transition dissolve
                transition_secs 1.0
            }
        "#;
        let spec = parse_scene(src).unwrap();
        assert_eq!(spec.shots.len(), 2);
        assert!((spec.total_duration() - 6.0).abs() < 1e-5);
        assert_eq!(spec.frame_count(), 180);
        assert_eq!(spec.shots[1].transition, TransitionKind::Dissolve);

        // Reject shot missing duration or transition_secs > duration
        assert!(parse_scene("render { width 64 height 32 } shot s1 { camera walk }").is_err());
        assert!(parse_scene(
            "render { width 64 height 32 } shot s1 { duration 1.0 transition dissolve transition_secs 2.0 }"
        ).is_err());
    }

    #[test]
    fn canonical_scenes_remain_backward_compatible() {
        for name in [
            "archive/scenes/v0.1/forest_walk_30s.bscene",
            "archive/scenes/v0.1/loop_rain_4s.bscene",
            "archive/scenes/v0.1/loop_tunnel_4s.bscene",
            "archive/scenes/v0.1/monolith_orbit_10s.bscene",
            "archive/scenes/v0.2/forest_short_film_20s.bscene",
            "archive/scenes/v0.4/skyline_colonnade_loop_6s.bscene",
            "archive/scenes/v0.4/citadel_short_film_12s.bscene",
            "archive/scenes/v0.4/kinetic_array_orbit_8s.bscene",
            "archive/scenes/v0.5/lakeside_seasons_24s.bscene",
            "archive/scenes/v0.5/weather_waterfall_20s.bscene",
            "archive/scenes/v0.5/christmas_tree_12s.bscene",
            "archive/scenes/v0.7/cyberpunk_alley_4s.bscene",
            "archive/scenes/v0.7/cozy_village_6s.bscene",
            "archive/scenes/v0.7/neon_3d_orbit_6s.bscene",
            "scenes/v0.9/sunset_fjord_still.bscene",
            "scenes/v0.9/rainy_neon_alley_still.bscene",
            "scenes/v0.9/studio_glass_and_brass_still.bscene",
            "scenes/v0.9/sunlit_atrium_still.bscene",
        ] {
            let spec = load_scene_file(Path::new(name)).expect(name);
            assert!(spec.frame_count() >= 1);
        }
    }

    #[test]
    fn parses_color_pipeline_atmosphere_and_allows_even_160x90() {
        let src = r#"
            pipeline color
            scene_preset weather_waterfall
            render { width 160 height 90 fps 30 duration 4.0 loop true }
            atmosphere {
                bloom_threshold 0.65
                bloom_strength 0.72
                haze_strength 0.18
                water_level 0.60
                wind 0.8
                rain 0.9
                snow 0.0
                fireflies 36
                palette moonlit_storm
            }
        "#;
        let spec = parse_scene(src).expect("parse color scene");
        assert_eq!(spec.render.pipeline, PipelineKind::Color);
        assert_eq!(spec.scene_preset, ColorPreset::WeatherWaterfall);
        assert_eq!(spec.render.width, 160);
        assert_eq!(spec.render.height, 90);
        assert_eq!(spec.atmosphere.fireflies, 36);
        assert_eq!(spec.atmosphere.palette, AtmospherePalette::MoonlitStorm);

        // 1bit still rejects width 160 (not multiple of 64)
        assert!(parse_scene("render { width 160 height 90 }").is_err());
        // color rejects odd width
        assert!(parse_scene("pipeline color\nrender { width 161 height 90 }").is_err());
    }

    #[test]
    fn parses_composable_layers_hex_colors_and_pixel_stamps() {
        let src = r##"
            pipeline color
            render { width 160 height 90 fps 30 duration 4 loop true }
            stamp spark_star {
                tag firefly
                map "." transparent
                map "y" "#ffe066"
                map "o" 1.0 0.4 0.1
                row ".y."
                row "yoy"
                row ".y."
            }
            layer sky {
                top "#060b1e"
                mid "#15284c"
                horizon "#ff7a45"
                stars 0.5
                moon 0.8 0.2
                aurora 0.4
            }
            layer ridge { y 0.60 amp 0.14 color "#121828" ridge_color "#355070" }
            layer ground { y 0.66 grass 0.7 grass_color "#227733" wind 0.6 }
            layer pattern { kind nebula opacity 0.3 blend add scale 4.5 }
            layer sprite {
                asset spark_star
                x 0.5 y 0.4 scale 2.0
                anchor center
                epx true
                glow 0.8
            }
            layer water_mirror { y 0.68 ripple_amp 0.015 speed 2.0 glint 0.8 sun_x 0.8 }
            layer particles { kind fireflies count 24 glow 1.2 }
        "##;
        let spec = parse_scene(src).expect("parse composable scene");
        assert_eq!(spec.scene_preset, ColorPreset::Custom);
        assert_eq!(spec.stamps.len(), 1);
        assert_eq!(spec.stamps[0].sprite.width, 3);
        assert_eq!(spec.stamps[0].sprite.height, 3);
        assert_eq!(spec.layers.len(), 7);

        // Traversal inside sprite asset name is forbidden.
        assert!(parse_scene(
            r#"pipeline color
               render { width 160 height 90 }
               layer sprite { asset "../secret.ppm" }"#
        )
        .is_err());
    }

    #[test]
    fn parses_pathtrace_pipeline_fullhd_optical_and_pbr_primitives() {
        let src = r##"
            pipeline pathtrace
            render {
                width 1920
                height 1080
                samples 32
                max_bounces 5
                aperture 0.04
                focus_dist 7.5
                exposure 1.15
                adaptive_tol 0.01
                denoise true
            }
            camera { pos 0 3.2 8.5 target 0 1.0 0 fov 48 }
            light {
                dir 0.45 0.35 -0.82
                sun_size 0.04
                cloud_coverage 0.45
                cloud_density 0.8
                god_rays 0.5
                sky_exposure 1.2
            }
            terrain { y 0 height 5.5 freq 0.06 octaves 5 snow_height 3.2 seed 99 color "#4a5568" pattern rock bump_amp 0.35 }
            water_plane { y 0.6 wave_amp 0.05 wave_freq 1.8 ior 1.333 transmission 0.85 roughness 0.04 color "#d8f2ff" }
            torus { pos -1.5 1.8 0 major 0.9 minor 0.25 metallic 0.95 roughness 0.12 color "#d4af37" }
            ellipsoid { pos 1.5 1.6 0 radii 0.8 1.2 0.6 transmission 0.92 ior 1.52 absorption "#0a3028" }
            round_cone { pos 0 1.4 -2 r1 0.5 r2 0.2 height 1.4 material "marble_veined" clearcoat 0.5 wetness 0.4 }
        "##;
        let spec = parse_scene(src).expect("parse 1080p pathtrace scene");
        assert_eq!(spec.render.pipeline, PipelineKind::Pathtrace);
        assert_eq!(spec.render.width, 1920);
        assert_eq!(spec.render.height, 1080);
        assert_eq!(spec.render.samples, 32);
        assert_eq!(spec.render.max_bounces, 5);
        assert_eq!(spec.primitives.len(), 5);
        assert_eq!(spec.primitives[4].material.as_deref(), Some("marble_veined"));

        // Reject out-of-range optics and traversal inside material names.
        assert!(parse_scene("pipeline pathtrace render { samples 0 }").is_err());
        assert!(parse_scene("pipeline pathtrace sphere { ior 0.5 }").is_err());
        assert!(parse_scene(r#"pipeline pathtrace sphere { material "../bad.png" }"#).is_err());
    }
}

