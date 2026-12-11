use std::fs;
use std::path::{Component, Path};

use crate::math::Vec3;
use crate::{CliOverrides, Error, Result};

pub const MIN_WIDTH: u32 = 64;
pub const MAX_WIDTH: u32 = 2048;
pub const MIN_HEIGHT: u32 = 1;
pub const MAX_HEIGHT: u32 = 2048;
pub const MAX_PIXELS: u64 = 2_000_000;
pub const MAX_FRAMES: u32 = 18_000;
pub const MAX_FPS: u32 = 240;
pub const MAX_PRIMITIVES: usize = 4096;
pub const MAX_SHOTS: usize = 256;
pub const MAX_STEPS_LIMIT: u32 = 160;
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
    Sphere { radius: f32 },
    Box { half_extents: Vec3, round: f32 },
    Capsule { a: Vec3, b: Vec3, radius: f32 },
    Cylinder { radius: f32, half_height: f32 },
    Cone { radius: f32, height: f32 },
    Plane { normal: Vec3, offset: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrimitiveSpec {
    pub shape: Shape,
    pub pos: Vec3,
    pub rot_deg: Vec3,
    pub op: CsgOp,
    pub repeat: Vec3,
    pub albedo: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PipelineKind {
    #[default]
    OneBit,
    Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorPreset {
    #[default]
    LakesideSeasons,
    WeatherWaterfall,
    ChristmasTree,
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
    pub atmosphere: AtmosphereConfig,
    pub camera: CameraConfig,
    pub light: LightConfig,
    pub biome: BiomeConfig,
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
            PipelineKind::Color => {
                if r.width < 16 || r.width > MAX_WIDTH || !r.width.is_multiple_of(2) {
                    return Err(Error::Validation(format!(
                        "color width {} must be even and in [16..={}]",
                        r.width, MAX_WIDTH
                    )));
                }
                if r.height < 16 || r.height > MAX_HEIGHT || !r.height.is_multiple_of(2) {
                    return Err(Error::Validation(format!(
                        "color height {} must be even and in [16..={}]",
                        r.height, MAX_HEIGHT
                    )));
                }
            }
        }
        let pixels = (r.width as u64) * (r.height as u64);
        if pixels > MAX_PIXELS {
            return Err(Error::Validation(format!(
                "pixel count {} exceeds hard cap {}",
                pixels, MAX_PIXELS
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

        Ok(())
    }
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
    {
        return Err(Error::Validation(format!(
            "primitive #{idx} has invalid transform, repeat, or albedo"
        )));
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
        // Strip `#` or `//` comments.
        let mut line = raw_line;
        if let Some(pos) = line.find('#') {
            line = &line[..pos];
        }
        if let Some(pos) = line.find("//") {
            line = &line[..pos];
        }

        let mut cur = String::new();
        for ch in line.chars() {
            match ch {
                '{' | '}' => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                        });
                    }
                    tokens.push(Token {
                        line: line_no,
                        text: ch.to_string(),
                    });
                }
                '=' | ',' | ';' => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                        });
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(Token {
                            line: line_no,
                            text: std::mem::take(&mut cur),
                        });
                    }
                }
                _ => cur.push(ch),
            }
        }
        if !cur.is_empty() {
            tokens.push(Token {
                line: line_no,
                text: cur,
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
                parse_render_block(&mut cur, &mut spec.render, &mut render_fov_override)?;
            }
            "atmosphere" => {
                if seen_atmosphere {
                    return Err(Error::Parse {
                        line: block_line,
                        message: "duplicate 'atmosphere' block".into(),
                    });
                }
                seen_atmosphere = true;
                parse_atmosphere_block(&mut cur, &mut spec.atmosphere, &mut spec.scene_preset)?;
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
            "sphere" | "box" | "capsule" | "cylinder" | "cone" | "plane" => {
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
        other => Err(Error::Parse {
            line: t.line,
            message: format!("unknown pipeline '{other}' (expected 1bit|color)"),
        }),
    }
}

fn parse_preset_token(cur: &mut Cursor<'_>, ctx: &str) -> Result<ColorPreset> {
    let t = cur.next_ident(ctx)?;
    match t.text.as_str() {
        "lakeside_seasons" | "lakeside" => Ok(ColorPreset::LakesideSeasons),
        "weather_waterfall" | "waterfall" => Ok(ColorPreset::WeatherWaterfall),
        "christmas_tree" | "christmas" | "holiday_tree" => Ok(ColorPreset::ChristmasTree),
        other => Err(Error::Parse {
            line: t.line,
            message: format!(
                "unknown scene_preset '{other}' (expected lakeside_seasons|weather_waterfall|christmas_tree)"
            ),
        }),
    }
}

fn parse_atmosphere_block(
    cur: &mut Cursor<'_>,
    a: &mut AtmosphereConfig,
    preset_out: &mut ColorPreset,
) -> Result<()> {
    loop {
        let tok = cur.next_ident("atmosphere field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "preset" | "scene_preset" => *preset_out = parse_preset_token(cur, "atmosphere.preset")?,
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
) -> Result<()> {
    loop {
        let tok = cur.next_ident("render field or '}'")?;
        match tok.text.as_str() {
            "}" => return Ok(()),
            "pipeline" => r.pipeline = parse_pipeline_token(cur, "render.pipeline")?,
            "width" => r.width = cur.next_u32("render.width")?,
            "height" => r.height = cur.next_u32("render.height")?,
            "fps" => r.fps = cur.next_u32("render.fps")?,
            "duration" => r.duration = cur.next_f32("render.duration")?,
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
            "max_steps" => r.max_steps = cur.next_u32("render.max_steps")?,
            "max_dist" => r.max_dist = cur.next_f32("render.max_dist")?,
            "reproject" => r.reproject = cur.next_bool("render.reproject")?,
            "fov" => *fov_out = Some(cur.next_f32("render.fov")?),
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

    let mut radius = 1.0f32;
    let mut half_extents = Vec3::splat(0.5);
    let mut round = 0.0f32;
    let mut height = 2.0f32;
    let mut cap_a: Option<Vec3> = None;
    let mut cap_b: Option<Vec3> = None;
    let mut plane_normal = Vec3::Y;
    let mut plane_offset: Option<f32> = None;
    let mut plane_y: Option<f32> = None;

    loop {
        let tok = cur.next_ident("primitive field or '}'")?;
        match tok.text.as_str() {
            "}" => break,
            "pos" => pos = cur.next_vec3("primitive.pos")?,
            "rot" => rot_deg = cur.next_vec3("primitive.rot")?,
            "repeat" => repeat = cur.next_vec3("primitive.repeat")?,
            "albedo" => albedo = cur.next_f32("primitive.albedo")?,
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
            "radius" if kind != "plane" && kind != "box" => {
                radius = cur.next_f32("primitive.radius")?;
            }
            "size" if kind == "box" => {
                let full = cur.next_vec3("box.size")?;
                half_extents = full.scale(0.5);
            }
            "half_size" if kind == "box" => {
                half_extents = cur.next_vec3("box.half_size")?;
            }
            "round" if kind == "box" => {
                round = cur.next_f32("box.round")?;
            }
            "height" if kind == "capsule" || kind == "cylinder" || kind == "cone" => {
                height = cur.next_f32("primitive.height")?;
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
            "y" if kind == "plane" => {
                plane_y = Some(cur.next_f32("plane.y")?);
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
        _ => unreachable!(),
    };

    Ok(PrimitiveSpec {
        shape,
        pos,
        rot_deg,
        op,
        repeat,
        albedo,
    })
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
        // Pixel cap > 2_000_000 (2048 * 1024 = 2_097_152)
        assert!(spec
            .apply_overrides(&CliOverrides {
                width: Some(2048),
                height: Some(1024),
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
            "render { max_steps 161 }",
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
            "scenes/v0.5/lakeside_seasons_24s.bscene",
            "scenes/v0.5/weather_waterfall_20s.bscene",
            "scenes/v0.5/christmas_tree_12s.bscene",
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
}
