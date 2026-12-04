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
pub const MAX_STEPS_LIMIT: u32 = 160;
pub const MAX_SCENE_FILE_BYTES: usize = 1_048_576;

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

#[derive(Debug, Clone, PartialEq)]
pub struct RenderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration: f32,
    pub looping: bool,
    pub dither: DitherKind,
    pub hysteresis: f32,
    pub max_steps: u32,
    pub max_dist: f32,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            width: 128,
            height: 36,
            fps: 30,
            duration: 4.0,
            looping: false,
            dither: DitherKind::Blue,
            hysteresis: 0.08,
            max_steps: 96,
            max_dist: 72.0,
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
    pub camera: CameraConfig,
    pub light: LightConfig,
    pub biome: BiomeConfig,
    pub primitives: Vec<PrimitiveSpec>,
}

impl SceneSpec {
    pub fn frame_count(&self) -> u32 {
        let frames = (self.render.duration as f64) * (self.render.fps as f64);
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
        self.validate()
    }

    pub fn validate(&self) -> Result<()> {
        let r = &self.render;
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
        if !r.duration.is_finite() || r.duration <= 0.0 {
            return Err(Error::Validation(format!(
                "duration {} must be finite and > 0",
                r.duration
            )));
        }
        let frames_f64 = (r.duration as f64) * (r.fps as f64);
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

        let c = &self.camera;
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

        Ok(())
    }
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
            "true" | "1" | "yes" => Ok(true),
            "false" | "0" | "no" => Ok(false),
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
    let mut render_fov_override: Option<f32> = None;
    let mut camera_fov_set = false;

    while let Some(block_tok) = cur.next() {
        let block_name = block_tok.text.as_str();
        let block_line = block_tok.line;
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

    spec.validate()?;
    Ok(spec)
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
            "path" => {
                let p = cur.next_ident("camera.path")?;
                c.path = match p.text.as_str() {
                    "static" => CameraPath::Static,
                    "walk" => CameraPath::Walk,
                    "orbit" => CameraPath::Orbit,
                    "tunnel" => CameraPath::Tunnel,
                    other => {
                        return Err(Error::Parse {
                            line: p.line,
                            message: format!(
                                "unknown camera path '{other}' (expected static|walk|orbit|tunnel)"
                            ),
                        });
                    }
                };
            }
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
        assert!(validate_output_path(Path::new("/tmp/bitframe_out/a.bvid")).is_ok());
    }
}
