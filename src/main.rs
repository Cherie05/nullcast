#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use bitframe::accel::SceneAccel;
use bitframe::codec::{
    bake_scene_to_bvid, pack_diagnostic_bayer, sha256_file, write_pbm_p4, BvidReader,
};
use bitframe::dsl::{load_scene_file, validate_output_path};
use bitframe::present::{FramePacer, Presenter, TerminalGuard};
use bitframe::quantize::{quantize_full_frame, quantize_tile_swar};
use bitframe::render::{render_diagnostic_frame, render_packed_frame_with};
use bitframe::{resolve_thread_count, CliOverrides, Error, PresentMode, Result};

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Live {
        scene: PathBuf,
        mode: PresentMode,
        overrides: CliOverrides,
    },
    Bake {
        scene: PathBuf,
        out: PathBuf,
        overrides: CliOverrides,
    },
    Play {
        input: PathBuf,
        mode: PresentMode,
        loop_flag: bool,
    },
    Inspect {
        scene: PathBuf,
        frame: u32,
        out_dir: PathBuf,
    },
    Bench {
        scene: PathBuf,
    },
    Help,
}

fn print_usage() {
    println!(
        "\
bitframe - CPU-only 1-bit procedural SDF scene and streaming video engine

USAGE:
    bitframe live <scene.bscene> [--mode bin|braille|half] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
    bitframe bake <scene.bscene> -o <out.bvid> [--threads|-t N] [--width W] [--height H] [--fps N]
    bitframe play <in.bvid> [--mode bin|braille|half] [--loop]
    bitframe inspect <scene.bscene> --frame F --out-dir <dir>
    bitframe bench <scene.bscene>
"
    );
}

fn parse_u32_arg(flag: &str, val: Option<String>) -> Result<u32> {
    let raw = val.ok_or_else(|| Error::Cli(format!("missing value for {flag}")))?;
    raw.parse::<u32>()
        .map_err(|_| Error::Cli(format!("invalid integer '{raw}' for {flag}")))
}

fn parse_usize_arg(flag: &str, val: Option<String>) -> Result<usize> {
    let raw = val.ok_or_else(|| Error::Cli(format!("missing value for {flag}")))?;
    raw.parse::<usize>()
        .map_err(|_| Error::Cli(format!("invalid integer '{raw}' for {flag}")))
}

fn parse_string_arg(flag: &str, val: Option<String>) -> Result<String> {
    val.ok_or_else(|| Error::Cli(format!("missing value for {flag}")))
}

fn parse_args<I>(mut args: I) -> Result<Command>
where
    I: Iterator<Item = String>,
{
    let Some(sub) = args.next() else {
        return Ok(Command::Help);
    };

    match sub.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "live" => {
            let mut scene: Option<PathBuf> = None;
            let mut mode = PresentMode::Bin;
            let mut overrides = CliOverrides::default();

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--mode" => {
                        let v = parse_string_arg("--mode", args.next())?;
                        mode = PresentMode::parse(&v)?;
                    }
                    "--loop" => overrides.loop_flag = Some(true),
                    "--threads" | "-t" => {
                        overrides.threads = Some(parse_usize_arg(&arg, args.next())?);
                    }
                    "--fps" => overrides.fps = Some(parse_u32_arg("--fps", args.next())?),
                    "--width" => overrides.width = Some(parse_u32_arg("--width", args.next())?),
                    "--height" => overrides.height = Some(parse_u32_arg("--height", args.next())?),
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for live")));
                    }
                    _ => {
                        if scene.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        scene = Some(PathBuf::from(arg));
                    }
                }
            }

            let scene = scene.ok_or_else(|| Error::Cli("live requires <scene.bscene>".into()))?;
            Ok(Command::Live {
                scene,
                mode,
                overrides,
            })
        }
        "bake" => {
            let mut scene: Option<PathBuf> = None;
            let mut out: Option<PathBuf> = None;
            let mut overrides = CliOverrides::default();

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-o" | "--out" => {
                        out = Some(PathBuf::from(parse_string_arg(&arg, args.next())?));
                    }
                    "--threads" | "-t" => {
                        overrides.threads = Some(parse_usize_arg(&arg, args.next())?);
                    }
                    "--fps" => overrides.fps = Some(parse_u32_arg("--fps", args.next())?),
                    "--width" => overrides.width = Some(parse_u32_arg("--width", args.next())?),
                    "--height" => overrides.height = Some(parse_u32_arg("--height", args.next())?),
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for bake")));
                    }
                    _ => {
                        if scene.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        scene = Some(PathBuf::from(arg));
                    }
                }
            }

            let scene = scene.ok_or_else(|| Error::Cli("bake requires <scene.bscene>".into()))?;
            let out = out.ok_or_else(|| Error::Cli("bake requires -o <out.bvid>".into()))?;
            Ok(Command::Bake {
                scene,
                out,
                overrides,
            })
        }
        "play" => {
            let mut input: Option<PathBuf> = None;
            let mut mode = PresentMode::Bin;
            let mut loop_flag = false;

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--mode" => {
                        let v = parse_string_arg("--mode", args.next())?;
                        mode = PresentMode::parse(&v)?;
                    }
                    "--loop" => loop_flag = true,
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for play")));
                    }
                    _ => {
                        if input.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        input = Some(PathBuf::from(arg));
                    }
                }
            }

            let input = input.ok_or_else(|| Error::Cli("play requires <in.bvid>".into()))?;
            Ok(Command::Play {
                input,
                mode,
                loop_flag,
            })
        }
        "inspect" => {
            let mut scene: Option<PathBuf> = None;
            let mut frame: Option<u32> = None;
            let mut out_dir: Option<PathBuf> = None;

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--frame" => frame = Some(parse_u32_arg("--frame", args.next())?),
                    "--out-dir" => {
                        out_dir = Some(PathBuf::from(parse_string_arg("--out-dir", args.next())?));
                    }
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for inspect")));
                    }
                    _ => {
                        if scene.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        scene = Some(PathBuf::from(arg));
                    }
                }
            }

            let scene =
                scene.ok_or_else(|| Error::Cli("inspect requires <scene.bscene>".into()))?;
            let frame = frame.ok_or_else(|| Error::Cli("inspect requires --frame F".into()))?;
            let out_dir =
                out_dir.ok_or_else(|| Error::Cli("inspect requires --out-dir <dir>".into()))?;
            Ok(Command::Inspect {
                scene,
                frame,
                out_dir,
            })
        }
        "bench" => {
            let mut scene: Option<PathBuf> = None;
            for arg in args {
                if arg.starts_with('-') {
                    return Err(Error::Cli(format!("unknown flag '{arg}' for bench")));
                }
                if scene.is_some() {
                    return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                }
                scene = Some(PathBuf::from(arg));
            }
            let scene = scene.ok_or_else(|| Error::Cli("bench requires <scene.bscene>".into()))?;
            Ok(Command::Bench { scene })
        }
        other => Err(Error::Cli(format!("unknown subcommand '{other}'"))),
    }
}

fn install_panic_terminal_restore() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        default_hook(info);
    }));
}

fn spawn_quit_watcher(stop: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("quit-watcher".into())
        .spawn(move || {
            let mut stdin = io::stdin();
            let mut buf = [0u8; 16];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if buf[..n]
                            .iter()
                            .any(|&b| matches!(b, b'q' | b'Q' | 0x03 | 0x1b))
                        {
                            stop.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            }
        });
}

fn run(cmd: Command) -> Result<()> {
    match cmd {
        Command::Help => {
            print_usage();
            Ok(())
        }
        Command::Live {
            scene,
            mode,
            overrides,
        } => {
            let mut spec = load_scene_file(&scene)?;
            spec.apply_overrides(&overrides)?;
            let threads = resolve_thread_count(overrides.threads);
            let accel = SceneAccel::compile(&spec);

            let frame_count = spec.frame_count();
            let frame_words = (spec.render.width as usize / 64) * (spec.render.height as usize);
            let mut prev = vec![0u64; frame_words];
            let mut curr = vec![0u64; frame_words];

            install_panic_terminal_restore();
            let _guard = TerminalGuard::enter()?;
            let mut presenter = Presenter::new(spec.render.width, spec.render.height, mode);
            let mut pacer = FramePacer::new(spec.render.fps);

            let stop = Arc::new(AtomicBool::new(false));
            if spec.render.looping {
                spawn_quit_watcher(Arc::clone(&stop));
            }

            let mut frame = 0u32;
            let mut first = true;
            while !stop.load(Ordering::Relaxed) {
                let has_prev = !first;
                render_packed_frame_with(
                    &spec,
                    &accel,
                    frame,
                    threads,
                    &prev,
                    &mut curr,
                    |s, tx, y0, rows, stride_words, tile_luma, p_band, c_band| {
                        quantize_tile_swar(
                            s,
                            tx,
                            y0,
                            rows,
                            stride_words,
                            tile_luma,
                            p_band,
                            c_band,
                            has_prev,
                        );
                    },
                );
                presenter.present(&curr)?;
                std::mem::swap(&mut prev, &mut curr);
                first = false;
                frame += 1;
                if frame >= frame_count {
                    if spec.render.looping {
                        frame = 0;
                    } else {
                        break;
                    }
                }
                pacer.pace();
            }
            Ok(())
        }
        Command::Bake {
            scene,
            out,
            overrides,
        } => {
            validate_output_path(&out)?;
            let mut spec = load_scene_file(&scene)?;
            spec.apply_overrides(&overrides)?;
            let threads = resolve_thread_count(overrides.threads);
            let t0 = Instant::now();
            let stats = bake_scene_to_bvid(&spec, &out, threads)?;
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            println!(
                "baked {} -> {} ({}x{}, {} frames @ {} fps, {:.2} ms, {} bytes, {:.2}x compression)",
                scene.display(),
                out.display(),
                spec.render.width,
                spec.render.height,
                spec.frame_count(),
                spec.render.fps,
                elapsed_ms,
                stats.total_bytes,
                stats.compression_ratio
            );
            Ok(())
        }
        Command::Play {
            input,
            mode,
            loop_flag,
        } => {
            let mut reader = BvidReader::open(&input)?;
            let header = reader.header;
            let looping = loop_flag;
            let words = header.frame_words();
            let mut prev = vec![0u64; words];
            let mut curr = vec![0u64; words];

            install_panic_terminal_restore();
            let _guard = TerminalGuard::enter()?;
            let mut presenter = Presenter::new(header.width, header.height, mode);
            let mut pacer = FramePacer::new(header.fps);

            let stop = Arc::new(AtomicBool::new(false));
            if looping {
                spawn_quit_watcher(Arc::clone(&stop));
            }

            while !stop.load(Ordering::Relaxed) {
                match reader.next_frame(&mut curr, &prev)? {
                    Some(_) => {
                        presenter.present(&curr)?;
                        std::mem::swap(&mut prev, &mut curr);
                        pacer.pace();
                    }
                    None => {
                        if looping {
                            reader.rewind()?;
                        } else {
                            break;
                        }
                    }
                }
            }
            Ok(())
        }
        Command::Inspect {
            scene,
            frame,
            out_dir,
        } => {
            validate_output_path(&out_dir)?;
            let spec = load_scene_file(&scene)?;
            let accel = SceneAccel::compile(&spec);
            let threads = resolve_thread_count(None);
            let (luma, depth) = render_diagnostic_frame(&spec, &accel, frame, threads);
            let max_d = spec.render.max_dist.max(1e-3);
            let inv_depth: Vec<f32> = depth
                .iter()
                .map(|&d| (1.0 - (d / max_d)).clamp(0.0, 1.0))
                .collect();

            let depth_bits =
                pack_diagnostic_bayer(spec.render.width, spec.render.height, &inv_depth, true);
            let luma_bits =
                pack_diagnostic_bayer(spec.render.width, spec.render.height, &luma, false);
            let dither_bits = quantize_full_frame(&spec, &luma, None);

            write_pbm_p4(
                &out_dir.join("depth.pbm"),
                spec.render.width,
                spec.render.height,
                &depth_bits,
                true,
            )?;
            write_pbm_p4(
                &out_dir.join("luma.pbm"),
                spec.render.width,
                spec.render.height,
                &luma_bits,
                true,
            )?;
            write_pbm_p4(
                &out_dir.join("dither.pbm"),
                spec.render.width,
                spec.render.height,
                &dither_bits,
                true,
            )?;
            println!(
                "wrote depth.pbm, luma.pbm, dither.pbm to {}",
                out_dir.display()
            );
            Ok(())
        }
        Command::Bench { scene } => {
            let spec = load_scene_file(&scene)?;
            let accel = SceneAccel::compile(&spec);
            let threads = resolve_thread_count(None);
            let frame_count = spec.frame_count();
            let sample_frames = frame_count.min(60);
            let frame_words = (spec.render.width as usize / 64) * (spec.render.height as usize);
            let mut prev = vec![0u64; frame_words];
            let mut curr = vec![0u64; frame_words];

            // Measure live render + quantize latency (without stdout blocking)
            let live_t0 = Instant::now();
            for frame in 0..sample_frames {
                let has_prev = frame > 0;
                render_packed_frame_with(
                    &spec,
                    &accel,
                    frame,
                    threads,
                    &prev,
                    &mut curr,
                    |s, tx, y0, rows, stride_words, tile_luma, p_band, c_band| {
                        quantize_tile_swar(
                            s,
                            tx,
                            y0,
                            rows,
                            stride_words,
                            tile_luma,
                            p_band,
                            c_band,
                            has_prev,
                        );
                    },
                );
                std::mem::swap(&mut prev, &mut curr);
            }
            let live_us =
                (live_t0.elapsed().as_secs_f64() * 1_000_000.0) / (sample_frames as f64);

            // Determinism + full bake benchmark in a scoped temp directory
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let tmp_dir = env::temp_dir().join(format!("bitframe_bench_{stamp}"));
            fs::create_dir_all(&tmp_dir)?;
            let out_t1 = tmp_dir.join("t1.bvid");
            let out_t4 = tmp_dir.join("t4.bvid");

            let t1_start = Instant::now();
            let stats1 = bake_scene_to_bvid(&spec, &out_t1, 1);
            let t1_ms = t1_start.elapsed().as_secs_f64() * 1000.0;

            let t4_start = Instant::now();
            let stats4 = bake_scene_to_bvid(&spec, &out_t4, 4);
            let t4_ms = t4_start.elapsed().as_secs_f64() * 1000.0;

            let result = (|| -> Result<()> {
                let _ = stats1?;
                let stats4 = stats4?;
                let sha1 = sha256_file(&out_t1)?;
                let sha4 = sha256_file(&out_t4)?;
                if sha1 != sha4 {
                    return Err(Error::Validation(format!(
                        "determinism check failed: -t 1 sha256 ({sha1}) != -t 4 sha256 ({sha4})"
                    )));
                }
                println!("scene:       {}", scene.display());
                println!(
                    "geometry:    {}x{} @ {} fps ({} frames)",
                    spec.render.width, spec.render.height, spec.render.fps, frame_count
                );
                println!("live_frame:  {:.1} us/frame ({:.1} fps)", live_us, 1_000_000.0 / live_us);
                println!("bake_t1_ms:  {:.2} ms", t1_ms);
                println!("bake_t4_ms:  {:.2} ms", t4_ms);
                println!(
                    "bvid_size:   {} bytes ({:.2}x compression)",
                    stats4.total_bytes, stats4.compression_ratio
                );
                println!("sha256_det:  MATCH ({sha4})");
                Ok(())
            })();

            let _ = fs::remove_dir_all(&tmp_dir);
            result
        }
    }
}

fn main() {
    let result = parse_args(env::args().skip(1)).and_then(run);
    if let Err(err) = result {
        eprintln!("error: {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args<'a>(parts: &'a [&'a str]) -> impl Iterator<Item = String> + 'a {
        parts.iter().map(|s| (*s).to_string())
    }

    #[test]
    fn parses_live_with_flags() {
        let cmd = parse_args(args(&[
            "live",
            "scenes/forest.bscene",
            "--mode",
            "braille",
            "--loop",
            "-t",
            "4",
            "--fps",
            "30",
            "--width",
            "256",
            "--height",
            "144",
        ]))
        .expect("parse live");
        assert!(matches!(
            cmd,
            Command::Live {
                mode: PresentMode::Braille,
                ..
            }
        ));
    }

    #[test]
    fn parses_bake_and_inspect() {
        let bake = parse_args(args(&[
            "bake",
            "a.bscene",
            "-o",
            "out.bvid",
            "--threads",
            "2",
        ]))
        .expect("parse bake");
        assert!(matches!(bake, Command::Bake { .. }));

        let inspect = parse_args(args(&[
            "inspect",
            "a.bscene",
            "--frame",
            "12",
            "--out-dir",
            "diag",
        ]))
        .expect("parse inspect");
        assert!(matches!(inspect, Command::Inspect { frame: 12, .. }));
    }

    #[test]
    fn rejects_missing_required_args() {
        assert!(parse_args(args(&["bake", "a.bscene"])).is_err());
        assert!(parse_args(args(&["inspect", "a.bscene", "--frame", "0"])).is_err());
        assert!(parse_args(args(&["play", "a.bvid", "--mode", "bad"])).is_err());
    }
}
