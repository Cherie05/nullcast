#![forbid(unsafe_code)]

use std::fmt;
use std::io;

pub mod accel;
pub mod assets;
pub mod codec;
pub mod color;
pub mod denoise;
pub mod dsl;
pub mod gif;
pub mod ingest;
pub mod json;
pub mod layers;
pub mod math;
pub mod mcp;
pub mod pathtrace;
pub mod png;
pub mod post;
pub mod present;
pub mod quantize;
pub mod render;
pub mod sdf;

/// Terminal output presentation mode for 1-bit framebuffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentMode {
    /// Pure `0` and `1` glyphs (bright `1`, dim `0`).
    Bin,
    /// Unicode Braille characters (`U+2800..U+28FF`), mapping 2x4 pixel blocks.
    Braille,
    /// Half-block characters (` `, `▀`, `▄`, `█`), mapping 1x2 pixel blocks.
    Half,
    /// Native Sixel 2-color DCS pixel stream (`ESC P ... q ... ESC \`).
    Sixel,
    /// Native Kitty Graphics Protocol chunked 24-bit RGB APC stream.
    Kitty,
    /// Semantic 24-bit truecolor ASCII glyphs (` .:-=+*#%@`, foliage/water/firefly tags).
    AsciiRgb,
}

impl PresentMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "bin" => Ok(Self::Bin),
            "braille" => Ok(Self::Braille),
            "half" => Ok(Self::Half),
            "sixel" => Ok(Self::Sixel),
            "kitty" => Ok(Self::Kitty),
            "ascii-rgb" => Ok(Self::AsciiRgb),
            _ => Err(Error::Cli(format!(
                "invalid --mode '{s}', expected one of: bin, braille, half, sixel, kitty, ascii-rgb"
            ))),
        }
    }
}

/// DEC Mode 2026 synchronized update policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncMode {
    #[default]
    Auto,
    On,
    Off,
}

impl SyncMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "auto" => Ok(Self::Auto),
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            _ => Err(Error::Cli(format!(
                "invalid --sync '{s}', expected one of: auto, on, off"
            ))),
        }
    }
}

/// `.bvid` container version selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodecVersion {
    V1,
    #[default]
    V2,
}

impl CodecVersion {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "v1" | "1" => Ok(Self::V1),
            "v2" | "2" => Ok(Self::V2),
            _ => Err(Error::Cli(format!(
                "invalid --codec '{s}', expected one of: v1, v2"
            ))),
        }
    }
}

/// Unified error type for `nullcast` without external dependencies.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Cli(String),
    Parse { line: usize, message: String },
    Validation(String),
    Codec(String),
    Terminal(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::Cli(msg) => write!(f, "CLI error: {msg}"),
            Self::Parse { line, message } => write!(f, "parse error at line {line}: {message}"),
            Self::Validation(msg) => write!(f, "validation error: {msg}"),
            Self::Codec(msg) => write!(f, "codec error: {msg}"),
            Self::Terminal(msg) => write!(f, "terminal error: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Effective runtime overrides supplied via CLI flags.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CliOverrides {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub loop_flag: Option<bool>,
    pub threads: Option<usize>,
    pub reproject: Option<bool>,
    pub samples: Option<u32>,
    pub exposure: Option<f32>,
}

/// Resolve thread count safely: explicit `--threads N` (clamped >= 1) or
/// `min(available_parallelism, 4)` to preserve workstation responsiveness.
pub fn resolve_thread_count(explicit: Option<usize>) -> usize {
    match explicit {
        Some(n) => n.max(1),
        None => std::thread::available_parallelism()
            .map(|p| p.get().min(4))
            .unwrap_or(2)
            .max(1),
    }
}
