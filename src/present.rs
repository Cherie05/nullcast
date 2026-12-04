#[cfg(unix)]
use std::io::IsTerminal;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
#[cfg(unix)]
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{PresentMode, Result, SyncMode};

const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";
const ALT_ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[2J";
const ALT_EXIT: &[u8] = b"\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l";
const KITTY_DELETE_ID1: &[u8] = b"\x1b_Ga=d,d=i,i=1\x1b\\";

#[cfg(unix)]
static SAVED_STTY: Mutex<Option<String>> = Mutex::new(None);

/// Detect whether DEC Mode 2026 synchronized brackets should be emitted.
/// Disables brackets by default inside multiplexers (`tmux`, `screen`, `zellij`, WezTerm mux)
/// to avoid cursor flicker when outer client capabilities differ.
pub fn detect_sync_support(mode: SyncMode) -> bool {
    detect_sync_support_with(mode, |key| std::env::var(key).ok())
}

pub fn detect_sync_support_with<F>(mode: SyncMode, env_get: F) -> bool
where
    F: Fn(&str) -> Option<String>,
{
    match mode {
        SyncMode::On => true,
        SyncMode::Off => false,
        SyncMode::Auto => {
            let in_mux = ["TMUX", "STY", "ZELLIJ", "WEZTERM_UNIX_SOCKET"]
                .iter()
                .any(|k| env_get(k).is_some_and(|v| !v.is_empty()));
            if in_mux {
                return false;
            }
            if env_get("WT_SESSION").is_some_and(|v| !v.is_empty()) {
                return true;
            }
            let term_prog = env_get("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
            let term = env_get("TERM").unwrap_or_default().to_ascii_lowercase();
            const MODERN_HINTS: [&str; 10] = [
                "kitty",
                "ghostty",
                "wezterm",
                "alacritty",
                "foot",
                "contour",
                "iterm",
                "vscode",
                "xterm.js",
                "xterm-ghostty",
            ];
            MODERN_HINTS
                .iter()
                .any(|hint| term_prog.contains(hint) || term.contains(hint))
        }
    }
}

/// Interactive keyboard actions for `live`, `play`, and `watch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    TogglePause,
    StepForward,
    StepBackward,
    CycleMode,
    SpeedDown,
    SpeedUp,
    Snapshot,
    Quit,
}

/// Zero-unsafe RAII guard that configures `stty` raw/non-echo input on Unix TTYs
/// and ALWAYS restores the exact saved `stty -g` state on exit or panic.
pub struct RawInputGuard {
    active: bool,
}

impl RawInputGuard {
    pub fn enter() -> Self {
        #[cfg(unix)]
        {
            if !io::stdin().is_terminal() {
                return Self { active: false };
            }
            let saved = Command::new("stty")
                .arg("-g")
                .stdin(Stdio::inherit())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let Some(saved_state) = saved else {
                return Self { active: false };
            };

            let ok = Command::new("stty")
                .args(["-icanon", "-echo", "min", "0", "time", "0"])
                .stdin(Stdio::inherit())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);

            if ok {
                if let Ok(mut slot) = SAVED_STTY.lock() {
                    *slot = Some(saved_state);
                }
                return Self { active: true };
            }
        }
        Self { active: false }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

pub fn restore_stty_if_saved() {
    #[cfg(unix)]
    if let Ok(mut slot) = SAVED_STTY.lock() {
        if let Some(saved) = slot.take() {
            let _ = Command::new("stty")
                .arg(&saved)
                .stdin(Stdio::inherit())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for RawInputGuard {
    fn drop(&mut self) {
        if self.active {
            restore_stty_if_saved();
            self.active = false;
        }
    }
}

/// Spawn a non-blocking stdin key decoder thread sending `InputEvent`s over an mpsc channel.
pub fn spawn_input_listener(stop: Arc<AtomicBool>, is_raw_tty: bool) -> mpsc::Receiver<InputEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("key-input".into())
        .spawn(move || {
            let mut stdin = io::stdin();
            let mut buf = [0u8; 32];
            while !stop.load(Ordering::Relaxed) {
                match stdin.read(&mut buf) {
                    Ok(0) => {
                        if !is_raw_tty {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Ok(n) => {
                        let mut i = 0usize;
                        while i < n {
                            let b = buf[i];
                            let ev = match b {
                                b' ' => Some(InputEvent::TogglePause),
                                b'.' => Some(InputEvent::StepForward),
                                b',' => Some(InputEvent::StepBackward),
                                b'm' | b'M' => Some(InputEvent::CycleMode),
                                b'[' => Some(InputEvent::SpeedDown),
                                b']' => Some(InputEvent::SpeedUp),
                                b's' | b'S' => Some(InputEvent::Snapshot),
                                b'q' | b'Q' | 0x03 => Some(InputEvent::Quit),
                                0x1b => {
                                    if i + 2 < n && buf[i + 1] == b'[' {
                                        let code = buf[i + 2];
                                        i += 2;
                                        match code {
                                            b'C' => Some(InputEvent::StepForward),
                                            b'D' => Some(InputEvent::StepBackward),
                                            _ => None,
                                        }
                                    } else if i + 1 == n && is_raw_tty {
                                        // Brief check for split ESC [ C / ESC [ D sequence
                                        std::thread::sleep(Duration::from_millis(8));
                                        let mut seq = [0u8; 2];
                                        match stdin.read(&mut seq) {
                                            Ok(2) if seq[0] == b'[' => match seq[1] {
                                                b'C' => Some(InputEvent::StepForward),
                                                b'D' => Some(InputEvent::StepBackward),
                                                _ => None,
                                            },
                                            Ok(1) if seq[0] == b'[' => None,
                                            _ => Some(InputEvent::Quit),
                                        }
                                    } else {
                                        Some(InputEvent::Quit)
                                    }
                                }
                                _ => None,
                            };
                            if let Some(ev) = ev {
                                let is_quit = ev == InputEvent::Quit;
                                if tx.send(ev).is_err() || is_quit {
                                    return;
                                }
                            }
                            i += 1;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
    rx
}

/// RAII terminal guard: enters alternate screen + hides cursor on creation,
/// and ALWAYS restores terminal state (plus optional Kitty image ID=1 cleanup) on exit or panic.
pub struct TerminalGuard {
    active: bool,
    kitty_cleanup: bool,
}

impl TerminalGuard {
    pub fn enter() -> Result<Self> {
        Self::enter_with_kitty(false)
    }

    pub fn enter_with_kitty(kitty_cleanup: bool) -> Result<Self> {
        let mut out = io::stdout().lock();
        out.write_all(ALT_ENTER)?;
        out.flush()?;
        Ok(Self {
            active: true,
            kitty_cleanup,
        })
    }

    /// Construct an inactive guard for headless/buffered testing without touching stdout.
    pub fn headless() -> Self {
        Self {
            active: false,
            kitty_cleanup: false,
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let mut out = io::stdout().lock();
            if self.kitty_cleanup {
                let _ = out.write_all(KITTY_DELETE_ID1);
            }
            let _ = out.write_all(ALT_EXIT);
            let _ = out.flush();
            self.active = false;
        }
    }
}

/// Steady frame rate pacer using monotonic `Instant` with runtime speed multiplier.
pub struct FramePacer {
    base_fps: u32,
    speed: f64,
    frame_period: Duration,
    next_deadline: Instant,
}

impl FramePacer {
    pub fn new(fps: u32) -> Self {
        let base_fps = fps.max(1);
        let secs = 1.0 / (base_fps as f64);
        let frame_period = Duration::from_secs_f64(secs);
        Self {
            base_fps,
            speed: 1.0,
            frame_period,
            next_deadline: Instant::now() + frame_period,
        }
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed.clamp(0.1, 8.0);
        let effective_fps = (self.base_fps as f64) * self.speed;
        self.frame_period = Duration::from_secs_f64(1.0 / effective_fps.max(0.25));
        self.next_deadline = Instant::now() + self.frame_period;
    }

    pub fn reset(&mut self) {
        self.next_deadline = Instant::now() + self.frame_period;
    }

    pub fn pace(&mut self) {
        let now = Instant::now();
        if now < self.next_deadline {
            std::thread::sleep(self.next_deadline - now);
            self.next_deadline += self.frame_period;
        } else if now.duration_since(self.next_deadline) > self.frame_period * 2 {
            // Resync cleanly after stalls rather than bursting catch-up frames.
            self.next_deadline = now + self.frame_period;
        } else {
            self.next_deadline += self.frame_period;
        }
    }
}

/// Zero-allocation terminal presenter supporting `bin`, `braille`, `half`, `sixel`, and `kitty`
/// with multiplexer-aware DEC Mode 2026 brackets and dirty-row XOR diffing.
pub struct Presenter {
    width: usize,
    height: usize,
    stride_words: usize,
    mode: PresentMode,
    sync_enabled: bool,
    prev_bits: Vec<u64>,
    out_buf: Vec<u8>,
    rgb_scratch: Vec<u8>,
    b64_scratch: Vec<u8>,
    has_prev: bool,
    clear_next: bool,
    last_hud_len: usize,
}

impl Presenter {
    pub fn new(width: u32, height: u32, mode: PresentMode) -> Self {
        Self::new_with_sync(width, height, mode, true)
    }

    pub fn new_with_sync(width: u32, height: u32, mode: PresentMode, sync_enabled: bool) -> Self {
        let w = width as usize;
        let h = height as usize;
        let stride_words = w / 64;
        let frame_words = stride_words * h;
        let cap = (w * h * 4).max(16_384);
        let (rgb_cap, b64_cap) = if mode == PresentMode::Kitty {
            let rgb = w * h * 3;
            (rgb, rgb.div_ceil(3) * 4)
        } else {
            (0, 0)
        };
        Self {
            width: w,
            height: h,
            stride_words,
            mode,
            sync_enabled,
            prev_bits: vec![0u64; frame_words],
            out_buf: Vec::with_capacity(cap),
            rgb_scratch: vec![0u8; rgb_cap],
            b64_scratch: Vec::with_capacity(b64_cap),
            has_prev: false,
            clear_next: false,
            last_hud_len: 0,
        }
    }

    pub fn sync_enabled(&self) -> bool {
        self.sync_enabled
    }

    pub fn mode(&self) -> PresentMode {
        self.mode
    }

    pub fn cycle_mode(&mut self) -> PresentMode {
        self.mode = match self.mode {
            PresentMode::Bin => PresentMode::Braille,
            PresentMode::Braille => PresentMode::Half,
            PresentMode::Half | PresentMode::Sixel | PresentMode::Kitty => PresentMode::Bin,
        };
        self.has_prev = false;
        self.clear_next = true;
        self.mode
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width as usize;
        let h = height as usize;
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            self.stride_words = w / 64;
            self.prev_bits.resize(self.stride_words * h, 0);
            if self.mode == PresentMode::Kitty {
                let rgb = w * h * 3;
                self.rgb_scratch.resize(rgb, 0);
                self.b64_scratch.reserve(rgb.div_ceil(3) * 4);
            }
            self.has_prev = false;
            self.clear_next = true;
        }
    }

    #[inline]
    fn get_bit(bits: &[u64], stride_words: usize, x: usize, y: usize) -> bool {
        let word = bits[y * stride_words + (x >> 6)];
        ((word >> (63 - (x & 63))) & 1) != 0
    }

    #[inline]
    fn row_is_dirty(&self, curr: &[u64], y_start: usize, y_end: usize) -> bool {
        if !self.has_prev {
            return true;
        }
        for y in y_start..y_end {
            let base = y * self.stride_words;
            for wx in 0..self.stride_words {
                if (curr[base + wx] ^ self.prev_bits[base + wx]) != 0 {
                    return true;
                }
            }
        }
        false
    }

    /// Encode the current frame into `self.out_buf` wrapped in DEC Mode 2026 synchronized tags,
    /// skipping unchanged terminal rows via XOR diffing, and update `prev_bits`.
    /// Returns the encoded byte slice without heap allocation.
    pub fn encode_frame(&mut self, curr: &[u64]) -> &[u8] {
        self.encode_frame_with_hud(curr, None)
    }

    /// Encode frame plus optional bottom HUD line cleanly (respecting `sync_enabled` DEC 2026).
    pub fn encode_frame_with_hud(&mut self, curr: &[u64], hud: Option<&str>) -> &[u8] {
        debug_assert_eq!(curr.len(), self.prev_bits.len());
        self.out_buf.clear();
        if self.sync_enabled {
            self.out_buf.extend_from_slice(SYNC_BEGIN);
        }
        if self.clear_next {
            self.out_buf.extend_from_slice(b"\x1b[2J");
            self.clear_next = false;
        }

        let term_rows = match self.mode {
            PresentMode::Bin | PresentMode::Half | PresentMode::Braille => {
                let group_h = match self.mode {
                    PresentMode::Bin => 1usize,
                    PresentMode::Half => 2usize,
                    PresentMode::Braille => 4usize,
                    _ => unreachable!(),
                };
                let rows = self.height.div_ceil(group_h);
                for ty in 0..rows {
                    let y0 = ty * group_h;
                    let y1 = (y0 + group_h).min(self.height);
                    if !self.row_is_dirty(curr, y0, y1) {
                        continue;
                    }
                    self.out_buf.extend_from_slice(b"\x1b[");
                    push_usize_ascii(&mut self.out_buf, ty + 1);
                    self.out_buf.extend_from_slice(b";1H");
                    match self.mode {
                        PresentMode::Bin => self.emit_bin_row(curr, y0),
                        PresentMode::Half => self.emit_half_row(curr, y0),
                        PresentMode::Braille => self.emit_braille_row(curr, y0),
                        _ => unreachable!(),
                    }
                }
                rows
            }
            PresentMode::Sixel => {
                if !self.has_prev || curr != self.prev_bits.as_slice() {
                    self.emit_sixel_frame(curr);
                }
                self.height.div_ceil(16) + 1
            }
            PresentMode::Kitty => {
                if !self.has_prev || curr != self.prev_bits.as_slice() {
                    self.emit_kitty_frame(curr);
                }
                self.height.div_ceil(16) + 1
            }
        };

        if let Some(text) = hud {
            self.out_buf.extend_from_slice(b"\x1b[");
            push_usize_ascii(&mut self.out_buf, term_rows + 1);
            self.out_buf.extend_from_slice(b";1H\x1b[2K\x1b[90m");
            self.out_buf.extend_from_slice(text.as_bytes());
            self.out_buf.extend_from_slice(b"\x1b[0m");
            self.last_hud_len = text.len();
        } else if self.last_hud_len > 0 {
            self.out_buf.extend_from_slice(b"\x1b[");
            push_usize_ascii(&mut self.out_buf, term_rows + 1);
            self.out_buf.extend_from_slice(b";1H\x1b[2K");
            self.last_hud_len = 0;
        }

        if self.mode == PresentMode::Bin {
            self.out_buf.extend_from_slice(b"\x1b[0m");
        }
        if self.sync_enabled {
            self.out_buf.extend_from_slice(SYNC_END);
        }

        self.prev_bits.copy_from_slice(curr);
        self.has_prev = true;
        &self.out_buf
    }

    fn emit_sixel_rle(&mut self, ch: u8, count: usize) {
        if count >= 4 {
            self.out_buf.push(b'!');
            push_usize_ascii(&mut self.out_buf, count);
            self.out_buf.push(ch);
        } else {
            for _ in 0..count {
                self.out_buf.push(ch);
            }
        }
    }

    fn emit_sixel_frame(&mut self, curr: &[u64]) {
        self.out_buf.extend_from_slice(b"\x1b[1;1H\x1bP0;1q\"1;1;");
        push_usize_ascii(&mut self.out_buf, self.width);
        self.out_buf.push(b';');
        push_usize_ascii(&mut self.out_buf, self.height);
        self.out_buf
            .extend_from_slice(b"#0;2;0;0;0#1;2;100;100;100");

        let bands = self.height.div_ceil(6);
        for band in 0..bands {
            let y0 = band * 6;
            let valid_rows = (self.height - y0).min(6);
            let valid_mask = (1u8 << valid_rows) - 1;

            // Color #0 (dark pixels)
            self.out_buf.extend_from_slice(b"#0");
            let mut run_ch = 0u8;
            let mut run_len = 0usize;
            for x in 0..self.width {
                let mut m = 0u8;
                for dy in 0..valid_rows {
                    if !Self::get_bit(curr, self.stride_words, x, y0 + dy) {
                        m |= 1u8 << dy;
                    }
                }
                let ch = 0x3F + (m & valid_mask);
                if run_len == 0 {
                    run_ch = ch;
                    run_len = 1;
                } else if ch == run_ch {
                    run_len += 1;
                } else {
                    self.emit_sixel_rle(run_ch, run_len);
                    run_ch = ch;
                    run_len = 1;
                }
            }
            if run_len > 0 {
                self.emit_sixel_rle(run_ch, run_len);
            }

            // Carriage return `$`, then Color #1 (bright pixels)
            self.out_buf.extend_from_slice(b"$#1");
            run_len = 0;
            for x in 0..self.width {
                let mut m = 0u8;
                for dy in 0..valid_rows {
                    if Self::get_bit(curr, self.stride_words, x, y0 + dy) {
                        m |= 1u8 << dy;
                    }
                }
                let ch = 0x3F + (m & valid_mask);
                if run_len == 0 {
                    run_ch = ch;
                    run_len = 1;
                } else if ch == run_ch {
                    run_len += 1;
                } else {
                    self.emit_sixel_rle(run_ch, run_len);
                    run_ch = ch;
                    run_len = 1;
                }
            }
            if run_len > 0 {
                self.emit_sixel_rle(run_ch, run_len);
            }

            if band + 1 < bands {
                self.out_buf.push(b'-');
            }
        }
        self.out_buf.extend_from_slice(b"\x1b\\");
    }

    fn emit_kitty_frame(&mut self, curr: &[u64]) {
        let need_rgb = self.width * self.height * 3;
        if self.rgb_scratch.len() != need_rgb {
            self.rgb_scratch.resize(need_rgb, 0);
        }
        let mut p = 0usize;
        for y in 0..self.height {
            let row_base = y * self.stride_words;
            for wx in 0..self.stride_words {
                let word = curr[row_base + wx];
                for bi in 0..64 {
                    let v = if ((word >> (63 - bi)) & 1) != 0 {
                        0xFFu8
                    } else {
                        0x00u8
                    };
                    self.rgb_scratch[p] = v;
                    self.rgb_scratch[p + 1] = v;
                    self.rgb_scratch[p + 2] = v;
                    p += 3;
                }
            }
        }

        encode_base64(&self.rgb_scratch, &mut self.b64_scratch);
        self.out_buf.extend_from_slice(b"\x1b[1;1H");

        const CHUNK: usize = 4096; // Strictly a multiple of 4 <= 4096
        let total = self.b64_scratch.len();
        let mut off = 0usize;
        let mut first = true;
        while off < total || first {
            let end = (off + CHUNK).min(total);
            let more = u8::from(end < total);
            if first {
                self.out_buf.extend_from_slice(b"\x1b_Ga=T,f=24,s=");
                push_usize_ascii(&mut self.out_buf, self.width);
                self.out_buf.extend_from_slice(b",v=");
                push_usize_ascii(&mut self.out_buf, self.height);
                self.out_buf.extend_from_slice(b",i=1,q=2,m=");
                self.out_buf.push(b'0' + more);
                first = false;
            } else {
                self.out_buf.extend_from_slice(b"\x1b_Gm=");
                self.out_buf.push(b'0' + more);
            }
            self.out_buf.push(b';');
            self.out_buf
                .extend_from_slice(&self.b64_scratch[off..end]);
            self.out_buf.extend_from_slice(b"\x1b\\");
            off = end;
            if total == 0 {
                break;
            }
        }
    }

    fn emit_bin_row(&mut self, curr: &[u64], y: usize) {
        let mut active_style: Option<bool> = None;
        let row_base = y * self.stride_words;
        for wx in 0..self.stride_words {
            let word = curr[row_base + wx];
            for bit_i in 0..64 {
                let bit = ((word >> (63 - bit_i)) & 1) != 0;
                if active_style != Some(bit) {
                    if bit {
                        self.out_buf.extend_from_slice(b"\x1b[97m");
                    } else {
                        self.out_buf.extend_from_slice(b"\x1b[90m");
                    }
                    active_style = Some(bit);
                }
                self.out_buf.push(if bit { b'1' } else { b'0' });
            }
        }
    }

    fn emit_half_row(&mut self, curr: &[u64], y0: usize) {
        let has_bot = y0 + 1 < self.height;
        let mut utf8_buf = [0u8; 4];
        for x in 0..self.width {
            let top = Self::get_bit(curr, self.stride_words, x, y0);
            let bot = has_bot && Self::get_bit(curr, self.stride_words, x, y0 + 1);
            let ch = match (top, bot) {
                (false, false) => ' ',
                (true, false) => '▀',
                (false, true) => '▄',
                (true, true) => '█',
            };
            let s = ch.encode_utf8(&mut utf8_buf);
            self.out_buf.extend_from_slice(s.as_bytes());
        }
    }

    fn emit_braille_row(&mut self, curr: &[u64], y0: usize) {
        // Unicode Braille 2x4 dot mapping:
        // col 0: rows 0..3 => bits 0x01, 0x02, 0x04, 0x40
        // col 1: rows 0..3 => bits 0x08, 0x10, 0x20, 0x80
        const DOT_MAP: [[u32; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
        let mut utf8_buf = [0u8; 4];
        let cols = self.width / 2;
        for cx in 0..cols {
            let x0 = cx * 2;
            let mut mask = 0u32;
            for dy in 0..4 {
                let y = y0 + dy;
                if y >= self.height {
                    break;
                }
                if Self::get_bit(curr, self.stride_words, x0, y) {
                    mask |= DOT_MAP[0][dy];
                }
                if Self::get_bit(curr, self.stride_words, x0 + 1, y) {
                    mask |= DOT_MAP[1][dy];
                }
            }
            let ch = char::from_u32(0x2800 | mask).unwrap_or(' ');
            let s = ch.encode_utf8(&mut utf8_buf);
            self.out_buf.extend_from_slice(s.as_bytes());
        }
    }

    /// Encode and write one synchronized frame atomically to stdout.
    pub fn present(&mut self, curr: &[u64]) -> Result<usize> {
        self.present_with_hud(curr, None)
    }

    pub fn present_with_hud(&mut self, curr: &[u64], hud: Option<&str>) -> Result<usize> {
        let bytes = self.encode_frame_with_hud(curr, hud);
        let len = bytes.len();
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()?;
        Ok(len)
    }

    pub fn reset_diff(&mut self) {
        self.has_prev = false;
    }
}

#[inline]
fn push_usize_ascii(buf: &mut Vec<u8>, mut v: usize) {
    let mut digits = [0u8; 20];
    let mut n = 0usize;
    loop {
        digits[n] = b'0' + ((v % 10) as u8);
        n += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        buf.push(digits[i]);
    }
}

fn encode_base64(src: &[u8], dst: &mut Vec<u8>) {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    dst.clear();
    dst.reserve(src.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i + 3 <= src.len() {
        let v = ((src[i] as u32) << 16) | ((src[i + 1] as u32) << 8) | (src[i + 2] as u32);
        dst.push(TABLE[((v >> 18) & 0x3F) as usize]);
        dst.push(TABLE[((v >> 12) & 0x3F) as usize]);
        dst.push(TABLE[((v >> 6) & 0x3F) as usize]);
        dst.push(TABLE[(v & 0x3F) as usize]);
        i += 3;
    }
    let rem = src.len() - i;
    if rem == 1 {
        let v = (src[i] as u32) << 16;
        dst.push(TABLE[((v >> 18) & 0x3F) as usize]);
        dst.push(TABLE[((v >> 12) & 0x3F) as usize]);
        dst.push(b'=');
        dst.push(b'=');
    } else if rem == 2 {
        let v = ((src[i] as u32) << 16) | ((src[i + 1] as u32) << 8);
        dst.push(TABLE[((v >> 18) & 0x3F) as usize]);
        dst.push(TABLE[((v >> 12) & 0x3F) as usize]);
        dst.push(TABLE[((v >> 6) & 0x3F) as usize]);
        dst.push(b'=');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accel::SceneAccel;
    use crate::dsl::parse_scene;
    use crate::quantize::quantize_tile_swar;
    use crate::render::render_packed_frame_with;

    #[test]
    fn dirty_row_diffing_cuts_stdout_bytes_over_40_percent_on_static_sky() {
        let width = 128u32;
        let height = 36u32;
        let stride = 2usize; // 128 / 64

        for mode in [PresentMode::Bin, PresentMode::Half, PresentMode::Braille] {
            let mut presenter = Presenter::new(width, height, mode);

            let mut frame0 = vec![0u64; stride * (height as usize)];
            // Top 20 rows = static textured sky, bottom 16 rows = animated foreground
            for y in 0..20 {
                frame0[y * stride] = 0xF0F0_0F0F_F0F0_0F0F;
                frame0[y * stride + 1] = 0x0FF0_0FF0_0FF0_0FF0;
            }
            for y in 20..36 {
                frame0[y * stride] = 0xF0F0_0F0F_F0F0_0F0F;
                frame0[y * stride + 1] = 0x0FF0_0FF0_0FF0_0FF0;
            }
            let bytes0 = presenter.encode_frame(&frame0).len();

            // Verify DEC Mode 2026 wrapping
            let raw0 = presenter.out_buf.clone();
            assert!(raw0.starts_with(SYNC_BEGIN));
            assert!(raw0.ends_with(SYNC_END));

            // Frame 1: top 20 rows completely static, bottom 16 rows animate (same density)
            let mut frame1 = frame0.clone();
            for y in 20..36 {
                frame1[y * stride] = frame0[y * stride].rotate_left(3);
                frame1[y * stride + 1] = frame0[y * stride + 1].rotate_left(3);
            }
            let bytes1 = presenter.encode_frame(&frame1).len();
            let reduction = 1.0 - (bytes1 as f64) / (bytes0 as f64);
            assert!(
                reduction >= 0.40,
                "mode {mode:?} expected >= 40% reduction, got {:.1}% ({bytes1} vs {bytes0})",
                reduction * 100.0
            );
        }
    }

    #[test]
    fn real_rendered_static_sky_scene_achieves_over_40_percent_diff_reduction() {
        let spec = parse_scene(
            r#"
            render { width 128 height 36 fps 30 duration 2.0 loop true dither blue hysteresis 0.08 }
            camera { path static pos 0 1.6 6 target 0 1.4 0 fov 54 }
            light { dir 0.4 0.85 -0.3 fog_density 0.05 fog_bias 0.12 ambient 0.18 }
            biome { kind rain seed 99 density 0.85 wind 0.5 }
            box { pos 0 1.0 0 size 1.5 2.0 1.5 round 0.05 }
        "#,
        )
        .unwrap();
        let accel = SceneAccel::compile(&spec);
        let words = 2 * 36;
        let mut prev = vec![0u64; words];
        let mut curr = vec![0u64; words];

        let mut presenter = Presenter::new(128, 36, PresentMode::Bin);
        render_packed_frame_with(
            &spec,
            &accel,
            0,
            2,
            &prev,
            &mut curr,
            |s, tx, y0, rows, sw, luma, pb, cb| {
                quantize_tile_swar(s, tx, y0, rows, sw, luma, pb, cb, false);
            },
        );
        let bytes_f0 = presenter.encode_frame(&curr).len();
        std::mem::swap(&mut prev, &mut curr);

        render_packed_frame_with(
            &spec,
            &accel,
            1,
            2,
            &prev,
            &mut curr,
            |s, tx, y0, rows, sw, luma, pb, cb| {
                quantize_tile_swar(s, tx, y0, rows, sw, luma, pb, cb, true);
            },
        );
        let bytes_f1 = presenter.encode_frame(&curr).len();
        let reduction = 1.0 - (bytes_f1 as f64) / (bytes_f0 as f64);
        assert!(
            reduction >= 0.40,
            "expected >= 40% byte reduction on real static-sky scene, got {:.1}% ({bytes_f1} vs {bytes_f0})",
            reduction * 100.0
        );
    }

    #[test]
    fn braille_and_half_block_mapping_exact() {
        // 64x4 test grid: top-left pixel (0,0)=1, (1,0)=0, (0,1)=1, (1,1)=1
        let mut bits = vec![0u64; 4];
        bits[0] = 1u64 << 63; // (0,0)
        bits[1] = (1u64 << 63) | (1u64 << 62); // (0,1) and (1,1)

        let mut p_braille = Presenter::new(64, 4, PresentMode::Braille);
        let out_b = String::from_utf8(p_braille.encode_frame(&bits).to_vec()).unwrap();
        // Dots: (0,0)->0x01, (0,1)->0x02, (1,1)->0x10 => mask = 0x13 => U+2813 ('⠓')
        let expected_braille = char::from_u32(0x2813).unwrap();
        assert!(out_b.contains(expected_braille));

        let mut p_half = Presenter::new(64, 4, PresentMode::Half);
        let out_h = String::from_utf8(p_half.encode_frame(&bits).to_vec()).unwrap();
        // Top row pair (0,0)=1,(0,1)=1 => '█', (1,0)=0,(1,1)=1 => '▄'
        assert!(out_h.contains("█▄"));
    }

    #[test]
    fn unchanged_frame_emits_only_sync_markers() {
        let mut p = Presenter::new(64, 32, PresentMode::Half);
        let frame = vec![0xFFFF_0000_FFFF_0000u64; 32];
        let _ = p.encode_frame(&frame);
        let bytes = p.encode_frame(&frame);
        assert_eq!(bytes, [SYNC_BEGIN, SYNC_END].concat().as_slice());
    }

    #[test]
    fn multiplexer_env_detection_disables_sync_in_tmux_screen_zellij() {
        assert!(!detect_sync_support_with(SyncMode::Auto, |k| {
            if k == "TMUX" { Some("/tmp/tmux-1000/default,1,0".into()) }
            else if k == "TERM_PROGRAM" { Some("ghostty".into()) }
            else { None }
        }));
        assert!(!detect_sync_support_with(SyncMode::Auto, |k| {
            if k == "STY" { Some("1234.pts".into()) } else { None }
        }));
        assert!(!detect_sync_support_with(SyncMode::Auto, |k| {
            if k == "ZELLIJ" { Some("0".into()) } else { None }
        }));
        assert!(detect_sync_support_with(SyncMode::Auto, |k| {
            if k == "TERM_PROGRAM" { Some("WezTerm".into()) } else { None }
        }));
        assert!(detect_sync_support_with(SyncMode::On, |k| {
            if k == "TMUX" { Some("1".into()) } else { None }
        }));
        assert!(!detect_sync_support_with(SyncMode::Off, |k| {
            if k == "TERM_PROGRAM" { Some("kitty".into()) } else { None }
        }));

        let mut p_nosync = Presenter::new_with_sync(64, 8, PresentMode::Half, false);
        let frame = vec![0u64; 8];
        let encoded = p_nosync.encode_frame(&frame);
        assert!(!encoded.starts_with(SYNC_BEGIN));
        assert!(!encoded.ends_with(SYNC_END));
    }

    #[test]
    fn sixel_framing_emits_valid_dcs_palette_and_bands() {
        let mut p = Presenter::new_with_sync(64, 14, PresentMode::Sixel, false);
        let mut frame = vec![0u64; 14];
        frame[0] = u64::MAX;
        frame[7] = 0xFF00_FF00_FF00_FF00;
        let out = String::from_utf8(p.encode_frame(&frame).to_vec()).unwrap();
        assert!(out.contains("\x1bP0;1q\"1;1;64;14#0;2;0;0;0#1;2;100;100;100"));
        assert!(out.ends_with("\x1b\\"));
        // 14 rows => ceil(14 / 6) = 3 bands => exactly 2 '-' band separators inside DCS body
        let body = out.split("#1;2;100;100;100").nth(1).unwrap();
        assert_eq!(body.matches('-').count(), 2);
    }

    #[test]
    fn kitty_framing_emits_valid_chunked_apc_and_base64_roundtrip() {
        // 64 x 36 = 2,304 pixels => 6,912 RGB bytes => 9,216 base64 bytes => 3 chunks (4096, 4096, 1024)
        let mut p = Presenter::new_with_sync(64, 36, PresentMode::Kitty, false);
        let frame = vec![0xAA55_AA55_AA55_AA55u64; 36];
        let out = String::from_utf8(p.encode_frame(&frame).to_vec()).unwrap();
        assert!(out.contains("\x1b_Ga=T,f=24,s=64,v=36,i=1,q=2,m=1;"));
        assert!(out.contains("\x1b_Gm=1;"));
        assert!(out.contains("\x1b_Gm=0;"));

        // Verify chunk bounds and concatenated base64 length
        let mut b64_len = 0usize;
        for part in out.split("\x1b_G").skip(1) {
            let payload = part.split(';').nth(1).unwrap().trim_end_matches("\x1b\\");
            assert!(payload.len() <= 4096);
            assert_eq!(payload.len() % 4, 0);
            b64_len += payload.len();
        }
        assert_eq!(b64_len, (64 * 36 * 3usize).div_ceil(3) * 4);
    }
}
