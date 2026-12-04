#![forbid(unsafe_code)]

use std::fmt;
use std::io;

pub mod accel;
pub mod codec;
pub mod dsl;
pub mod gif;
pub mod math;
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
}

impl PresentMode {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "bin" => Ok(Self::Bin),
            "braille" => Ok(Self::Braille),
            "half" => Ok(Self::Half),
            _ => Err(Error::Cli(format!(
                "invalid --mode '{s}', expected one of: bin, braille, half"
            ))),
        }
    }
}

/// Unified error type for `bitframe` without external dependencies.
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOverrides {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<u32>,
    pub loop_flag: Option<bool>,
    pub threads: Option<usize>,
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
