#![forbid(unsafe_code)]

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nullcast::accel::SceneAccel;
use nullcast::assets::AssetBank;
use nullcast::codec::{
    bake_scene_to_bvid_with, bake_scene_to_writer_with, inspect_bvid_file, inspect_bvid_stream,
    pack_diagnostic_bayer, sha256_file, write_pbm_p4, BvidReader, BvidStreamReader, Sha256,
    BVID_MAGIC,
};
use nullcast::color::ColorFrame;
use nullcast::dsl::{load_scene_file, validate_output_path, DitherKind, PipelineKind, SceneSpec};
use nullcast::gif::{GifColorWriter, GifWriter};
use nullcast::ingest::{
    ingest_dir_to_path_or_stdout, ingest_stream_to_path_or_stdout, ingest_to_color_gif,
    ingest_to_live_color, IngestConfig, IngestFilter,
};
use nullcast::layers::{render_color_frame_with, ColorRenderScratch};
use nullcast::pathtrace::{render_pathtrace_still, render_pathtrace_with, PathtraceScratch};
use nullcast::png::{write_color_frame_png, write_onebit_png};
use nullcast::present::{
    detect_sync_support, restore_stty_if_saved, spawn_input_listener, FramePacer, InputEvent,
    Presenter, RawInputGuard, TerminalGuard,
};
use nullcast::quantize::quantize_full_frame;
use nullcast::render::{render_diagnostic_frame, render_temporal_frame, TemporalState};
use nullcast::{
    resolve_thread_count, CliOverrides, CodecVersion, Error, PresentMode, Result, SyncMode,
};

const SPEEDS: [f64; 4] = [0.25, 0.5, 1.0, 2.0];

#[derive(Debug, PartialEq)]
enum Command {
    Live {
        scene: PathBuf,
        mode: Option<PresentMode>,
        sync: SyncMode,
        overrides: CliOverrides,
        asset_dir: Option<PathBuf>,
    },
    Watch {
        scene: PathBuf,
        mode: Option<PresentMode>,
        sync: SyncMode,
        overrides: CliOverrides,
        asset_dir: Option<PathBuf>,
    },
    Bake {
        scene: PathBuf,
        out: PathBuf,
        codec: CodecVersion,
        overrides: CliOverrides,
    },
    Play {
        input: PathBuf,
        mode: PresentMode,
        sync: SyncMode,
        loop_flag: bool,
    },
    Export {
        input: PathBuf,
        out: PathBuf,
        scale: u32,
        loop_flag: bool,
        threads: Option<usize>,
        frame: Option<u32>,
        time: Option<f32>,
        overrides: CliOverrides,
        asset_dir: Option<PathBuf>,
    },
    Inspect {
        scene: PathBuf,
        frame: u32,
        out_dir: PathBuf,
    },
    InspectBvid {
        input: PathBuf,
    },
    Ingest {
        input: PathBuf,
        out: Option<PathBuf>,
        mode: Option<PresentMode>,
        sync: SyncMode,
        scale: u32,
        config: IngestConfig,
    },
    Bench {
        scene: PathBuf,
        asset_dir: Option<PathBuf>,
        overrides: CliOverrides,
    },
    Assets {
        action: String,
        target: Option<PathBuf>,
        asset_dir: Option<PathBuf>,
        tag: Option<String>,
        query: Option<String>,
    },
    Mcp {
        asset_dir: Option<PathBuf>,
        out_dir: PathBuf,
    },
    Help,
}

fn print_usage() {
    println!(
        "\
nullcast - CPU-only 1-bit SDF & 24-bit truecolor terminal scene engine

USAGE:
    nullcast live <scene.bscene> [--mode bin|braille|half|sixel|kitty|ascii-rgb] [--sync auto|on|off] [--reproject on|off] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
    nullcast watch <scene.bscene> [--mode bin|braille|half|sixel|kitty|ascii-rgb] [--sync auto|on|off] [--reproject on|off] [--loop] [--threads|-t N] [--fps N] [--width W] [--height H]
    nullcast bake <scene.bscene> -o <out.bvid|-> [--codec v2|v1] [--reproject on|off] [--threads|-t N] [--width W] [--height H] [--fps N]
    nullcast play <in.bvid|-> [--mode bin|braille|half|sixel|kitty|ascii-rgb] [--sync auto|on|off] [--loop]
    nullcast ingest <frames_dir|-> [-o <out.bvid|out.gif|-> | --mode ascii-rgb|half|kitty] [--filter none|painterly] [--fps N] [--width W --height H] [--frames N] [--scale 1|2|3] [--sync auto|on|off] [--dither blue|bayer] [--codec v2|v1] [--hysteresis F] [--contrast F] [--raw-gray] [--loop]
    nullcast export <in.bvid|scene.bscene> -o <out.gif|out.png|out.ppm|out.ansi|-> [--scale 1|2|3] [--loop] [--frame N | --time T] [--width W --height H] [--samples N] [--exposure F] [--threads|-t N] [--asset-dir <dir>]
    nullcast assets list [--tag <tag>] [--query <q>] [--asset-dir <dir>]
    nullcast assets verify [<dir>]
    nullcast mcp [--asset-dir <dir>] [--out-dir <dir>]
    nullcast inspect <scene.bscene> --frame F --out-dir <dir>
    nullcast inspect-bvid <in.bvid|->
    nullcast bench <scene.bscene> [--asset-dir <dir>] [--samples N] [--exposure F] [--width W --height H]
"
    );
}

fn parse_f32_arg(flag: &str, val: Option<String>) -> Result<f32> {
    let raw = parse_string_arg(flag, val)?;
    raw.parse::<f32>()
        .map_err(|_| Error::Cli(format!("invalid float '{raw}' for {flag}")))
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

fn parse_bool_flag(flag: &str, val: Option<String>) -> Result<bool> {
    let raw = parse_string_arg(flag, val)?;
    match raw.as_str() {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => Err(Error::Cli(format!(
            "invalid toggle '{raw}' for {flag} (expected on|off)"
        ))),
    }
}

struct LiveLikeArgs {
    scene: PathBuf,
    mode: Option<PresentMode>,
    sync: SyncMode,
    overrides: CliOverrides,
    asset_dir: Option<PathBuf>,
}

fn parse_live_like_args<I>(sub: &str, mut args: I) -> Result<LiveLikeArgs>
where
    I: Iterator<Item = String>,
{
    let mut scene: Option<PathBuf> = None;
    let mut mode: Option<PresentMode> = None;
    let mut sync = SyncMode::Auto;
    let mut overrides = CliOverrides::default();
    let mut asset_dir: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mode" => {
                let v = parse_string_arg("--mode", args.next())?;
                mode = Some(PresentMode::parse(&v)?);
            }
            "--sync" => {
                let v = parse_string_arg("--sync", args.next())?;
                sync = SyncMode::parse(&v)?;
            }
            "--reproject" => {
                overrides.reproject = Some(parse_bool_flag("--reproject", args.next())?);
            }
            "--loop" => overrides.loop_flag = Some(true),
            "--threads" | "-t" => {
                overrides.threads = Some(parse_usize_arg(&arg, args.next())?);
            }
            "--fps" => overrides.fps = Some(parse_u32_arg("--fps", args.next())?),
            "--width" => overrides.width = Some(parse_u32_arg("--width", args.next())?),
            "--height" => overrides.height = Some(parse_u32_arg("--height", args.next())?),
            "--asset-dir" => {
                asset_dir = Some(PathBuf::from(parse_string_arg("--asset-dir", args.next())?));
            }
            _ if arg.starts_with('-') => {
                return Err(Error::Cli(format!("unknown flag '{arg}' for {sub}")));
            }
            _ => {
                if scene.is_some() {
                    return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                }
                scene = Some(PathBuf::from(arg));
            }
        }
    }

    let scene = scene.ok_or_else(|| Error::Cli(format!("{sub} requires <scene.bscene>")))?;
    Ok(LiveLikeArgs {
        scene,
        mode,
        sync,
        overrides,
        asset_dir,
    })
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
            let parsed = parse_live_like_args("live", args)?;
            Ok(Command::Live {
                scene: parsed.scene,
                mode: parsed.mode,
                sync: parsed.sync,
                overrides: parsed.overrides,
                asset_dir: parsed.asset_dir,
            })
        }
        "watch" => {
            let parsed = parse_live_like_args("watch", args)?;
            Ok(Command::Watch {
                scene: parsed.scene,
                mode: parsed.mode,
                sync: parsed.sync,
                overrides: parsed.overrides,
                asset_dir: parsed.asset_dir,
            })
        }
        "bake" => {
            let mut scene: Option<PathBuf> = None;
            let mut out: Option<PathBuf> = None;
            let mut codec = CodecVersion::V2;
            let mut overrides = CliOverrides::default();

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-o" | "--out" => {
                        out = Some(PathBuf::from(parse_string_arg(&arg, args.next())?));
                    }
                    "--codec" => {
                        let v = parse_string_arg("--codec", args.next())?;
                        codec = CodecVersion::parse(&v)?;
                    }
                    "--reproject" => {
                        overrides.reproject = Some(parse_bool_flag("--reproject", args.next())?);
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
            let out = out.ok_or_else(|| Error::Cli("bake requires -o <out.bvid|->".into()))?;
            Ok(Command::Bake {
                scene,
                out,
                codec,
                overrides,
            })
        }
        "play" => {
            let mut input: Option<PathBuf> = None;
            let mut mode = PresentMode::Bin;
            let mut sync = SyncMode::Auto;
            let mut loop_flag = false;

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--mode" => {
                        let v = parse_string_arg("--mode", args.next())?;
                        mode = PresentMode::parse(&v)?;
                    }
                    "--sync" => {
                        let v = parse_string_arg("--sync", args.next())?;
                        sync = SyncMode::parse(&v)?;
                    }
                    "--loop" => loop_flag = true,
                    _ if arg.starts_with('-') && arg != "-" => {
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

            let input = input.ok_or_else(|| Error::Cli("play requires <in.bvid|->".into()))?;
            Ok(Command::Play {
                input,
                mode,
                sync,
                loop_flag,
            })
        }
        "ingest" => {
            let mut input: Option<PathBuf> = None;
            let mut out: Option<PathBuf> = None;
            let mut mode: Option<PresentMode> = None;
            let mut sync = SyncMode::Auto;
            let mut scale = 1u32;
            let mut config = IngestConfig::default();

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-o" | "--out" => {
                        out = Some(PathBuf::from(parse_string_arg(&arg, args.next())?));
                    }
                    "--mode" => {
                        let v = parse_string_arg("--mode", args.next())?;
                        let parsed = PresentMode::parse(&v)?;
                        match parsed {
                            PresentMode::AsciiRgb | PresentMode::Half | PresentMode::Kitty => {
                                mode = Some(parsed);
                            }
                            _ => {
                                return Err(Error::Cli(format!(
                                    "ingest --mode '{v}' must be one of: ascii-rgb|half|kitty"
                                )));
                            }
                        }
                    }
                    "--sync" => {
                        let v = parse_string_arg("--sync", args.next())?;
                        sync = SyncMode::parse(&v)?;
                    }
                    "--scale" => {
                        scale = parse_u32_arg("--scale", args.next())?;
                        if !(1..=3).contains(&scale) {
                            return Err(Error::Cli("--scale must be 1, 2, or 3".into()));
                        }
                    }
                    "--filter" => {
                        let v = parse_string_arg("--filter", args.next())?;
                        config.filter = IngestFilter::parse(&v)?;
                    }
                    "--fps" => config.fps = parse_u32_arg("--fps", args.next())?,
                    "--width" => config.width = Some(parse_u32_arg("--width", args.next())?),
                    "--height" => config.height = Some(parse_u32_arg("--height", args.next())?),
                    "--frames" => config.frames = Some(parse_u32_arg("--frames", args.next())?),
                    "--dither" => {
                        let v = parse_string_arg("--dither", args.next())?;
                        config.dither = match v.as_str() {
                            "blue" => DitherKind::Blue,
                            "bayer" => DitherKind::Bayer,
                            _ => {
                                return Err(Error::Cli(format!(
                                    "unknown dither '{v}' (expected blue|bayer)"
                                )));
                            }
                        };
                    }
                    "--codec" => {
                        let v = parse_string_arg("--codec", args.next())?;
                        config.codec = CodecVersion::parse(&v)?;
                    }
                    "--hysteresis" => {
                        config.hysteresis = parse_f32_arg("--hysteresis", args.next())?;
                    }
                    "--contrast" => {
                        config.contrast = parse_f32_arg("--contrast", args.next())?;
                    }
                    "--raw-gray" => config.raw_gray = true,
                    "--loop" => config.looping = true,
                    _ if arg.starts_with('-') && arg != "-" => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for ingest")));
                    }
                    _ => {
                        if input.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        input = Some(PathBuf::from(arg));
                    }
                }
            }

            let input =
                input.ok_or_else(|| Error::Cli("ingest requires <frames_dir|->".into()))?;
            if out.is_none() && mode.is_none() {
                return Err(Error::Cli(
                    "ingest requires -o <out.bvid|out.gif|-> or --mode <ascii-rgb|half|kitty>"
                        .into(),
                ));
            }
            if out.is_some() && mode.is_some() {
                return Err(Error::Cli(
                    "ingest cannot combine -o <out> and --mode <mode>".into(),
                ));
            }
            let is_gif_out = out
                .as_ref()
                .and_then(|p| p.extension())
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("gif"));
            config.validate_with_mode(mode.is_some() || is_gif_out)?;
            Ok(Command::Ingest {
                input,
                out,
                mode,
                sync,
                scale,
                config,
            })
        }
        "export" => {
            let mut input: Option<PathBuf> = None;
            let mut out: Option<PathBuf> = None;
            let mut scale = 1u32;
            let mut loop_flag = false;
            let mut threads: Option<usize> = None;
            let mut frame: Option<u32> = None;
            let mut time: Option<f32> = None;
            let mut overrides = CliOverrides::default();
            let mut asset_dir: Option<PathBuf> = None;

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "-o" | "--out" => {
                        out = Some(PathBuf::from(parse_string_arg(&arg, args.next())?));
                    }
                    "--scale" => scale = parse_u32_arg("--scale", args.next())?,
                    "--loop" => loop_flag = true,
                    "--threads" | "-t" => {
                        threads = Some(parse_usize_arg(&arg, args.next())?);
                    }
                    "--frame" => frame = Some(parse_u32_arg("--frame", args.next())?),
                    "--time" => time = Some(parse_f32_arg("--time", args.next())?),
                    "--width" => overrides.width = Some(parse_u32_arg("--width", args.next())?),
                    "--height" => overrides.height = Some(parse_u32_arg("--height", args.next())?),
                    "--fps" => overrides.fps = Some(parse_u32_arg("--fps", args.next())?),
                    "--samples" => {
                        overrides.samples = Some(parse_u32_arg("--samples", args.next())?)
                    }
                    "--exposure" => {
                        overrides.exposure = Some(parse_f32_arg("--exposure", args.next())?)
                    }
                    "--asset-dir" => {
                        asset_dir =
                            Some(PathBuf::from(parse_string_arg("--asset-dir", args.next())?));
                    }
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for export")));
                    }
                    _ => {
                        if input.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        input = Some(PathBuf::from(arg));
                    }
                }
            }

            let input =
                input.ok_or_else(|| Error::Cli("export requires <in.bvid|scene.bscene>".into()))?;
            let out =
                out.ok_or_else(|| Error::Cli("export requires -o <out.gif|out.png|...>".into()))?;
            Ok(Command::Export {
                input,
                out,
                scale,
                loop_flag,
                threads,
                frame,
                time,
                overrides,
                asset_dir,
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
        "inspect-bvid" => {
            let mut input: Option<PathBuf> = None;
            for arg in args {
                if arg.starts_with('-') && arg != "-" {
                    return Err(Error::Cli(format!("unknown flag '{arg}' for inspect-bvid")));
                }
                if input.is_some() {
                    return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                }
                input = Some(PathBuf::from(arg));
            }
            let input =
                input.ok_or_else(|| Error::Cli("inspect-bvid requires <in.bvid|->".into()))?;
            Ok(Command::InspectBvid { input })
        }
        "bench" => {
            let mut scene: Option<PathBuf> = None;
            let mut asset_dir: Option<PathBuf> = None;
            let mut overrides = CliOverrides::default();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--asset-dir" => {
                        asset_dir =
                            Some(PathBuf::from(parse_string_arg("--asset-dir", args.next())?));
                    }
                    "--samples" => {
                        overrides.samples = Some(parse_u32_arg("--samples", args.next())?)
                    }
                    "--exposure" => {
                        overrides.exposure = Some(parse_f32_arg("--exposure", args.next())?)
                    }
                    "--width" => overrides.width = Some(parse_u32_arg("--width", args.next())?),
                    "--height" => overrides.height = Some(parse_u32_arg("--height", args.next())?),
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for bench")));
                    }
                    _ => {
                        if scene.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        scene = Some(PathBuf::from(arg));
                    }
                }
            }
            let scene = scene.ok_or_else(|| Error::Cli("bench requires <scene.bscene>".into()))?;
            Ok(Command::Bench {
                scene,
                asset_dir,
                overrides,
            })
        }
        "assets" => {
            let action = args
                .next()
                .ok_or_else(|| Error::Cli("assets requires subcommand (list|verify)".into()))?;
            if !matches!(action.as_str(), "list" | "verify") {
                return Err(Error::Cli(format!(
                    "unknown assets subcommand '{action}' (expected list|verify)"
                )));
            }
            let mut target: Option<PathBuf> = None;
            let mut asset_dir: Option<PathBuf> = None;
            let mut tag: Option<String> = None;
            let mut query: Option<String> = None;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--asset-dir" => {
                        asset_dir =
                            Some(PathBuf::from(parse_string_arg("--asset-dir", args.next())?));
                    }
                    "--tag" => tag = Some(parse_string_arg("--tag", args.next())?),
                    "--query" => query = Some(parse_string_arg("--query", args.next())?),
                    _ if arg.starts_with('-') => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for assets")));
                    }
                    _ => {
                        if target.is_some() {
                            return Err(Error::Cli(format!("unexpected positional arg '{arg}'")));
                        }
                        target = Some(PathBuf::from(arg));
                    }
                }
            }
            Ok(Command::Assets {
                action,
                target,
                asset_dir,
                tag,
                query,
            })
        }
        "mcp" => {
            let mut asset_dir: Option<PathBuf> = None;
            let mut out_dir = PathBuf::from("nullcast_out");
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--asset-dir" => {
                        asset_dir =
                            Some(PathBuf::from(parse_string_arg("--asset-dir", args.next())?));
                    }
                    "--out-dir" => {
                        out_dir = PathBuf::from(parse_string_arg("--out-dir", args.next())?);
                    }
                    _ => {
                        return Err(Error::Cli(format!("unknown flag '{arg}' for mcp")));
                    }
                }
            }
            Ok(Command::Mcp { asset_dir, out_dir })
        }
        other => Err(Error::Cli(format!("unknown subcommand '{other}'"))),
    }
}

fn install_panic_terminal_restore() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_stty_if_saved();
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        default_hook(info);
    }));
}

fn mode_label(mode: PresentMode) -> &'static str {
    match mode {
        PresentMode::Bin => "bin",
        PresentMode::Braille => "braille",
        PresentMode::Half => "half",
        PresentMode::Sixel => "sixel",
        PresentMode::Kitty => "kitty",
        PresentMode::AsciiRgb => "ascii-rgb",
    }
}

fn save_snapshot(frame: u32, width: u32, height: u32, curr: &[u64]) -> Result<String> {
    let name = format!("snapshot_f{frame}.pbm");
    write_pbm_p4(Path::new(&name), width, height, curr, true)?;
    Ok(format!("saved {name}"))
}

fn save_color_snapshot(frame: u32, cf: &ColorFrame) -> Result<String> {
    let name = format!("snapshot_f{frame}.ppm");
    let path = Path::new(&name);
    validate_output_path(path)?;
    let mut file = File::create(path)?;
    writeln!(file, "P6\n{} {}\n255", cf.w, cf.h)?;
    let mut row = Vec::with_capacity((cf.w as usize) * 3);
    for y in 0..(cf.h as usize) {
        row.clear();
        for x in 0..(cf.w as usize) {
            row.extend_from_slice(&cf.get_rgb(x, y).to_srgb_u8());
        }
        file.write_all(&row)?;
    }
    Ok(format!("saved {name}"))
}

struct HotReloader {
    path: PathBuf,
    overrides: CliOverrides,
    last_mtime: Option<SystemTime>,
    last_len: u64,
    last_poll: Instant,
    active_spec: SceneSpec,
    last_error: Option<String>,
}

impl HotReloader {
    fn new(path: PathBuf, overrides: CliOverrides) -> Result<Self> {
        let meta = fs::metadata(&path)?;
        let mut spec = load_scene_file(&path)?;
        spec.apply_overrides(&overrides)?;
        Ok(Self {
            path,
            overrides,
            last_mtime: meta.modified().ok(),
            last_len: meta.len(),
            last_poll: Instant::now(),
            active_spec: spec,
            last_error: None,
        })
    }

    fn poll_now(&mut self) -> bool {
        self.last_poll = Instant::now();
        let Ok(meta) = fs::metadata(&self.path) else {
            return false;
        };
        let mtime = meta.modified().ok();
        let len = meta.len();
        if mtime == self.last_mtime && len == self.last_len {
            return false;
        }
        self.last_mtime = mtime;
        self.last_len = len;

        match load_scene_file(&self.path).and_then(|mut s| {
            s.apply_overrides(&self.overrides)?;
            Ok(s)
        }) {
            Ok(new_spec) => {
                self.active_spec = new_spec;
                self.last_error = None;
                true
            }
            Err(err) => {
                let mut msg = format!("reload error: {err}");
                if msg.len() > 110 {
                    msg.truncate(107);
                    msg.push_str("...");
                }
                self.last_error = Some(msg);
                false
            }
        }
    }

    fn poll_if_due(&mut self) -> bool {
        if self.last_poll.elapsed() >= Duration::from_millis(100) {
            self.poll_now()
        } else {
            false
        }
    }
}

fn is_bvid_input(path: &Path) -> bool {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("bvid"))
    {
        return true;
    }
    let mut magic = [0u8; 4];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == BVID_MAGIC
}

fn run_live_or_watch(
    scene_path: PathBuf,
    explicit_mode: Option<PresentMode>,
    sync_mode: SyncMode,
    overrides: CliOverrides,
    asset_dir: Option<PathBuf>,
    hot_reload: bool,
) -> Result<()> {
    let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
    let mut reloader = HotReloader::new(scene_path, overrides.clone())?;
    let mut spec = reloader.active_spec.clone();
    let threads = resolve_thread_count(overrides.threads);
    let mut is_color = spec.render.pipeline.is_rgb_pipeline();
    let initial_mode = explicit_mode.unwrap_or(if is_color {
        PresentMode::AsciiRgb
    } else {
        PresentMode::Bin
    });

    let mut accel = if !is_color || spec.render.pipeline == PipelineKind::Pathtrace {
        Some(SceneAccel::compile(&spec))
    } else {
        None
    };

    let mut cur_dims = (spec.render.width, spec.render.height);
    let mut temporal = if !is_color {
        Some(TemporalState::new(spec.render.width, spec.render.height))
    } else {
        None
    };
    let mut color_scratch = if is_color {
        Some(ColorRenderScratch::new(
            spec.render.width,
            spec.render.height,
        ))
    } else {
        None
    };
    let mut pt_scratch = if spec.render.pipeline == PipelineKind::Pathtrace {
        Some(PathtraceScratch::new(spec.render.width, spec.render.height))
    } else {
        None
    };

    let sync_enabled = detect_sync_support(sync_mode);
    install_panic_terminal_restore();
    let _term_guard = TerminalGuard::enter_with_kitty(initial_mode == PresentMode::Kitty)?;
    let input_guard = RawInputGuard::enter();
    let is_raw = input_guard.is_active();
    let stop = Arc::new(AtomicBool::new(false));
    let rx = spawn_input_listener(Arc::clone(&stop), is_raw);

    let mut presenter =
        Presenter::new_with_sync(spec.render.width, spec.render.height, initial_mode, sync_enabled);
    let mut pacer = FramePacer::new(spec.render.fps);
    let mut speed_idx = 2usize;
    let mut paused = false;
    let mut frame = 0u32;
    let mut have_frame = false;
    let mut need_render = true;
    let mut need_present = true;
    let mut hud_notice: Option<(String, Instant)> = None;

    while !stop.load(Ordering::Relaxed) {
        while let Ok(ev) = rx.try_recv() {
            match ev {
                InputEvent::TogglePause => {
                    paused = !paused;
                    pacer.reset();
                    need_present = true;
                }
                InputEvent::StepForward => {
                    paused = true;
                    let fc = spec.frame_count();
                    frame = (frame + 1) % fc;
                    need_render = true;
                    need_present = true;
                }
                InputEvent::StepBackward => {
                    paused = true;
                    let fc = spec.frame_count();
                    frame = (frame + fc - 1) % fc;
                    need_render = true;
                    need_present = true;
                }
                InputEvent::CycleMode => {
                    presenter.cycle_mode();
                    need_present = true;
                }
                InputEvent::SpeedDown => {
                    if speed_idx > 0 {
                        speed_idx -= 1;
                        pacer.set_speed(SPEEDS[speed_idx]);
                    }
                    need_present = true;
                }
                InputEvent::SpeedUp => {
                    if speed_idx + 1 < SPEEDS.len() {
                        speed_idx += 1;
                        pacer.set_speed(SPEEDS[speed_idx]);
                    }
                    need_present = true;
                }
                InputEvent::Snapshot => {
                    if have_frame {
                        let msg = if spec.render.pipeline == PipelineKind::Pathtrace {
                            save_color_snapshot(
                                frame,
                                &pt_scratch.as_ref().expect("pathtrace scratch").frame,
                            )?
                        } else if is_color {
                            save_color_snapshot(
                                frame,
                                &color_scratch.as_ref().expect("color scratch").frame,
                            )?
                        } else {
                            save_snapshot(
                                frame,
                                spec.render.width,
                                spec.render.height,
                                &temporal.as_ref().expect("temporal").prev_bits,
                            )?
                        };
                        hud_notice = Some((msg, Instant::now()));
                        need_present = true;
                    }
                }
                InputEvent::Quit => {
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }

        if hot_reload && reloader.poll_if_due() {
            spec = reloader.active_spec.clone();
            is_color = spec.render.pipeline.is_rgb_pipeline();
            accel = if !is_color || spec.render.pipeline == PipelineKind::Pathtrace {
                Some(SceneAccel::compile(&spec))
            } else {
                None
            };
            let new_dims = (spec.render.width, spec.render.height);
            if new_dims != cur_dims {
                cur_dims = new_dims;
                presenter.resize(spec.render.width, spec.render.height);
                have_frame = false;
            }
            if spec.render.pipeline == PipelineKind::Pathtrace {
                let ps = pt_scratch.get_or_insert_with(|| {
                    PathtraceScratch::new(spec.render.width, spec.render.height)
                });
                ps.resize(spec.render.width, spec.render.height);
            } else if is_color {
                let cs = color_scratch.get_or_insert_with(|| {
                    ColorRenderScratch::new(spec.render.width, spec.render.height)
                });
                cs.frame.resize(spec.render.width, spec.render.height);
            } else {
                temporal = Some(TemporalState::new(spec.render.width, spec.render.height));
            }
            let fc = spec.frame_count();
            frame = frame.min(fc.saturating_sub(1));
            pacer = FramePacer::new(spec.render.fps);
            pacer.set_speed(SPEEDS[speed_idx]);
            hud_notice = Some(("reloaded scene".into(), Instant::now()));
            need_render = true;
            need_present = true;
        }

        if let Some((_, ts)) = &hud_notice {
            if ts.elapsed() >= Duration::from_secs(2) {
                hud_notice = None;
                need_present = true;
            }
        }

        if !paused || need_render || need_present {
            if !paused || need_render || !have_frame {
                if spec.render.pipeline == PipelineKind::Pathtrace {
                    let a = accel.as_ref().expect("pathtrace accel");
                    let ps = pt_scratch.as_mut().expect("pathtrace scratch");
                    let mut live_spec = spec.clone();
                    live_spec.render.samples = live_spec.render.samples.min(4);
                    render_pathtrace_with(&live_spec, a, Some(&assets), frame, threads, ps);
                } else if is_color {
                    let cs = color_scratch.as_mut().expect("color scratch");
                    render_color_frame_with(&spec, frame, threads, cs, &|id| assets.get_sprite(id));
                } else {
                    let a = accel.as_ref().expect("1bit accel");
                    let t = temporal.as_mut().expect("1bit temporal");
                    let cam = render_temporal_frame(&spec, a, frame, threads, t);
                    t.advance(cam);
                }
                have_frame = true;
                need_render = false;
            }

            let fc = spec.frame_count();
            let hud_str = if let Some(err) = &reloader.last_error {
                Some(err.clone())
            } else if paused || hud_notice.is_some() || hot_reload || is_raw {
                let state = if paused { "PAUSE" } else { "PLAY" };
                let note = hud_notice
                    .as_ref()
                    .map(|(s, _)| format!(" | {s}"))
                    .unwrap_or_default();
                Some(format!(
                    "[{state}] f={frame}/{fc} {:.2}x {}{note}",
                    SPEEDS[speed_idx],
                    mode_label(presenter.mode())
                ))
            } else {
                None
            };

            if spec.render.pipeline == PipelineKind::Pathtrace {
                let ps = pt_scratch.as_ref().expect("pathtrace scratch");
                presenter.present_color_with_hud(&ps.frame, hud_str.as_deref())?;
            } else if is_color {
                let cs = color_scratch.as_ref().expect("color scratch");
                presenter.present_color_with_hud(&cs.frame, hud_str.as_deref())?;
            } else {
                let t = temporal.as_ref().expect("1bit temporal");
                presenter.present_with_hud(&t.prev_bits, hud_str.as_deref())?;
            }
            need_present = false;

            if !paused {
                frame += 1;
                if frame >= fc {
                    if spec.render.looping || hot_reload {
                        frame = 0;
                    } else {
                        break;
                    }
                }
                pacer.pace();
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    stop.store(true, Ordering::Relaxed);
    Ok(())
}

fn write_scaled_ppm_rgb<W: io::Write>(
    writer: &mut W,
    src_w: u32,
    src_h: u32,
    scale: u32,
    rgb_u8: &[u8],
    scaled_row_buf: &mut Vec<u8>,
) -> Result<()> {
    let w = src_w as usize;
    let h = src_h as usize;
    let s = scale as usize;
    let out_w = w * s;
    let out_h = h * s;
    write!(writer, "P6\n{out_w} {out_h}\n255\n")?;
    scaled_row_buf.resize(out_w * 3, 0);
    for y in 0..h {
        let src_row = &rgb_u8[y * w * 3..(y + 1) * w * 3];
        if s == 1 {
            writer.write_all(src_row)?;
        } else {
            for x in 0..w {
                let px = &src_row[x * 3..x * 3 + 3];
                let dst_base = x * s * 3;
                for sx in 0..s {
                    scaled_row_buf[dst_base + sx * 3..dst_base + sx * 3 + 3].copy_from_slice(px);
                }
            }
            for _ in 0..s {
                writer.write_all(scaled_row_buf)?;
            }
        }
    }
    Ok(())
}

fn fill_onebit_rgb_u8(bits: &[u64], width: u32, height: u32, out_rgb: &mut Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    let stride = w.div_ceil(64);
    out_rgb.resize(w * h * 3, 0);
    for y in 0..h {
        for x in 0..w {
            let on = ((bits[y * stride + (x >> 6)] >> (63 - (x & 63))) & 1) != 0;
            let off = (y * w + x) * 3;
            if on {
                out_rgb[off] = 245;
                out_rgb[off + 1] = 245;
                out_rgb[off + 2] = 242;
            } else {
                out_rgb[off] = 17;
                out_rgb[off + 1] = 17;
                out_rgb[off + 2] = 17;
            }
        }
    }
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
            sync,
            overrides,
            asset_dir,
        } => run_live_or_watch(scene, mode, sync, overrides, asset_dir, false),
        Command::Watch {
            scene,
            mode,
            sync,
            overrides,
            asset_dir,
        } => run_live_or_watch(scene, mode, sync, overrides, asset_dir, true),
        Command::Bake {
            scene,
            out,
            codec,
            overrides,
        } => {
            let to_stdout = out.as_os_str() == "-";
            if !to_stdout {
                validate_output_path(&out)?;
            }
            let mut spec = load_scene_file(&scene)?;
            spec.apply_overrides(&overrides)?;
            let threads = resolve_thread_count(overrides.threads);
            let t0 = Instant::now();
            let stats = if to_stdout {
                let stdout = io::stdout();
                bake_scene_to_writer_with(&spec, stdout.lock(), threads, codec)?
            } else {
                bake_scene_to_bvid_with(&spec, &out, threads, codec)?
            };
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let msg = format!(
                "baked {} -> {} ({}x{}, {} frames @ {} fps, {:.2} ms, {} bytes, {:.2}x compression)",
                scene.display(),
                if to_stdout { "stdout".to_string() } else { out.display().to_string() },
                spec.render.width,
                spec.render.height,
                spec.frame_count(),
                spec.render.fps,
                elapsed_ms,
                stats.total_bytes,
                stats.compression_ratio
            );
            if to_stdout {
                eprintln!("{msg}");
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        Command::Play {
            input,
            mode,
            sync,
            loop_flag,
        } => {
            if input.as_os_str() == "-" {
                if loop_flag {
                    return Err(Error::Cli(
                        "play - cannot --loop a non-seekable stdin stream".into(),
                    ));
                }
                let mut stream = BvidStreamReader::from_reader(io::stdin())?;
                let header = stream.header;
                let words = header.frame_words();
                let mut prev = vec![0u64; words];
                let mut curr = vec![0u64; words];

                let sync_enabled = detect_sync_support(sync);
                install_panic_terminal_restore();
                let _guard = TerminalGuard::enter_with_kitty(mode == PresentMode::Kitty)?;
                let mut presenter =
                    Presenter::new_with_sync(header.width, header.height, mode, sync_enabled);
                let mut pacer = FramePacer::new(header.fps);

                while stream.next_frame(&mut curr, &prev)?.is_some() {
                    presenter.present_with_hud(&curr, None)?;
                    std::mem::swap(&mut prev, &mut curr);
                    pacer.pace();
                }
                return Ok(());
            }

            let mut reader = BvidReader::open(&input)?;
            let header = reader.header;
            let looping = loop_flag;
            let words = header.frame_words();
            let mut prev = vec![0u64; words];
            let mut curr = vec![0u64; words];

            let sync_enabled = detect_sync_support(sync);
            install_panic_terminal_restore();
            let _guard = TerminalGuard::enter_with_kitty(mode == PresentMode::Kitty)?;
            let input_guard = RawInputGuard::enter();
            let is_raw = input_guard.is_active();
            let stop = Arc::new(AtomicBool::new(false));
            let rx = spawn_input_listener(Arc::clone(&stop), is_raw);

            let mut presenter =
                Presenter::new_with_sync(header.width, header.height, mode, sync_enabled);
            let mut pacer = FramePacer::new(header.fps);
            let mut speed_idx = 2usize;
            let mut paused = false;
            let mut cur_frame = 0u32;
            let mut have_frame = false;
            let mut hud_notice: Option<(String, Instant)> = None;
            let mut step_target: Option<u32> = None;

            while !stop.load(Ordering::Relaxed) {
                while let Ok(ev) = rx.try_recv() {
                    match ev {
                        InputEvent::TogglePause => {
                            paused = !paused;
                            pacer.reset();
                        }
                        InputEvent::StepForward => {
                            paused = true;
                            let base = if have_frame { cur_frame } else { 0 };
                            step_target = Some((base + 1) % header.frame_count);
                        }
                        InputEvent::StepBackward => {
                            paused = true;
                            let base = if have_frame { cur_frame } else { 0 };
                            step_target =
                                Some((base + header.frame_count - 1) % header.frame_count);
                        }
                        InputEvent::CycleMode => {
                            presenter.cycle_mode();
                            if have_frame {
                                step_target = Some(cur_frame);
                            }
                        }
                        InputEvent::SpeedDown => {
                            if speed_idx > 0 {
                                speed_idx -= 1;
                                pacer.set_speed(SPEEDS[speed_idx]);
                            }
                        }
                        InputEvent::SpeedUp => {
                            if speed_idx + 1 < SPEEDS.len() {
                                speed_idx += 1;
                                pacer.set_speed(SPEEDS[speed_idx]);
                            }
                        }
                        InputEvent::Snapshot => {
                            if have_frame {
                                let msg =
                                    save_snapshot(cur_frame, header.width, header.height, &curr)?;
                                hud_notice = Some((msg, Instant::now()));
                            }
                        }
                        InputEvent::Quit => {
                            stop.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }

                if let Some((_, ts)) = &hud_notice {
                    if ts.elapsed() >= Duration::from_secs(2) {
                        hud_notice = None;
                    }
                }

                if let Some(tgt) = step_target.take() {
                    reader.seek_frame(tgt, &mut curr, &mut prev)?;
                    cur_frame = tgt;
                    have_frame = true;
                    let note = hud_notice
                        .as_ref()
                        .map(|(s, _)| format!(" | {s}"))
                        .unwrap_or_default();
                    let hud = format!(
                        "[PAUSE] f={}/{} {:.2}x {}{note}",
                        cur_frame,
                        header.frame_count,
                        SPEEDS[speed_idx],
                        mode_label(presenter.mode())
                    );
                    presenter.present_with_hud(&curr, Some(&hud))?;
                    prev.copy_from_slice(&curr);
                } else if !paused {
                    match reader.next_frame(&mut curr, &prev)? {
                        Some(idx) => {
                            cur_frame = idx;
                            have_frame = true;
                            let hud = if is_raw || hud_notice.is_some() {
                                let note = hud_notice
                                    .as_ref()
                                    .map(|(s, _)| format!(" | {s}"))
                                    .unwrap_or_default();
                                Some(format!(
                                    "[PLAY] f={}/{} {:.2}x {}{note}",
                                    cur_frame,
                                    header.frame_count,
                                    SPEEDS[speed_idx],
                                    mode_label(presenter.mode())
                                ))
                            } else {
                                None
                            };
                            presenter.present_with_hud(&curr, hud.as_deref())?;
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
                } else {
                    if have_frame && hud_notice.is_some() {
                        let note = hud_notice
                            .as_ref()
                            .map(|(s, _)| format!(" | {s}"))
                            .unwrap_or_default();
                        let hud = format!(
                            "[PAUSE] f={}/{} {:.2}x {}{note}",
                            cur_frame,
                            header.frame_count,
                            SPEEDS[speed_idx],
                            mode_label(presenter.mode())
                        );
                        presenter.present_with_hud(&prev, Some(&hud))?;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }

            stop.store(true, Ordering::Relaxed);
            Ok(())
        }
        Command::Export {
            input,
            out,
            scale,
            loop_flag,
            threads,
            frame,
            time,
            overrides,
            asset_dir,
        } => {
            let to_stdout = out.as_os_str() == "-";
            if !to_stdout {
                validate_output_path(&out)?;
            }
            if !(1..=3).contains(&scale) {
                return Err(Error::Cli(format!(
                    "export --scale must be 1, 2, or 3 (got {scale})"
                )));
            }
            let is_png = out
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"));
            let is_ppm = to_stdout
                || out
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ppm"));
            let is_ansi = out
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ansi"));
            let t0 = Instant::now();

            if is_png {
                let (out_w, out_h, target_frame) = if is_bvid_input(&input) {
                    let mut reader = BvidReader::open(&input)?;
                    let h = reader.header;
                    let target = if let Some(f) = frame {
                        f.min(h.frame_count.saturating_sub(1))
                    } else if let Some(sec) = time {
                        ((sec.max(0.0) * h.fps as f32).round() as u32)
                            .min(h.frame_count.saturating_sub(1))
                    } else {
                        0
                    };
                    let words = h.frame_words();
                    let mut prev = vec![0u64; words];
                    let mut curr = vec![0u64; words];
                    for idx in 0..=target {
                        if reader.next_frame(&mut curr, &prev)?.is_none() {
                            return Err(Error::Codec(format!(
                                "frame {idx} missing in {}",
                                input.display()
                            )));
                        }
                        if idx < target {
                            std::mem::swap(&mut prev, &mut curr);
                        }
                    }
                    let (ow, oh) = write_onebit_png(&curr, h.width, h.height, scale, &out)?;
                    (ow, oh, target)
                } else {
                    let mut spec = load_scene_file(&input)?;
                    spec.apply_overrides(&overrides)?;
                    let workers = resolve_thread_count(threads);
                    let fc = spec.frame_count();
                    let target = if let Some(f) = frame {
                        f.min(fc.saturating_sub(1))
                    } else if let Some(sec) = time {
                        ((sec.max(0.0) * spec.render.fps as f32).round() as u32)
                            .min(fc.saturating_sub(1))
                    } else {
                        0
                    };
                    let (ow, oh) = if spec.render.pipeline == PipelineKind::Pathtrace {
                        let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                        let mut scratch =
                            PathtraceScratch::new(spec.render.width, spec.render.height);
                        render_pathtrace_still(&spec, Some(&assets), target, workers, &mut scratch);
                        write_color_frame_png(&scratch.frame, &out, scale)?
                    } else if spec.render.pipeline.is_rgb_pipeline() {
                        let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                        let mut scratch =
                            ColorRenderScratch::new(spec.render.width, spec.render.height);
                        render_color_frame_with(&spec, target, workers, &mut scratch, &|id| {
                            assets.get_sprite(id)
                        });
                        write_color_frame_png(&scratch.frame, &out, scale)?
                    } else {
                        let accel = SceneAccel::compile(&spec);
                        let mut temporal =
                            TemporalState::new(spec.render.width, spec.render.height);
                        for f in 0..=target {
                            let cam =
                                render_temporal_frame(&spec, &accel, f, workers, &mut temporal);
                            if f < target {
                                temporal.advance(cam);
                            }
                        }
                        write_onebit_png(
                            &temporal.curr_bits,
                            spec.render.width,
                            spec.render.height,
                            scale,
                            &out,
                        )?
                    };
                    (ow, oh, target)
                };
                let size = fs::metadata(&out)?.len();
                println!(
                    "exported {} -> {} ({}x{}, frame {}, {} bytes in {:.2} ms)",
                    input.display(),
                    out.display(),
                    out_w,
                    out_h,
                    target_frame,
                    size,
                    t0.elapsed().as_secs_f64() * 1000.0
                );
                return Ok(());
            }

            if is_ppm || is_ansi {
                let mut rgb_buf = Vec::new();
                let mut scaled_row_buf = Vec::new();
                let stdout = io::stdout();
                let mut writer: Box<dyn io::Write> = if to_stdout {
                    Box::new(io::BufWriter::with_capacity(256 * 1024, stdout.lock()))
                } else {
                    Box::new(io::BufWriter::with_capacity(256 * 1024, fs::File::create(&out)?))
                };

                let (out_w, out_h, fc) = if is_bvid_input(&input) {
                    let mut reader = BvidReader::open(&input)?;
                    let h = reader.header;
                    let words = h.frame_words();
                    let mut prev = vec![0u64; words];
                    let mut curr = vec![0u64; words];
                    let mut presenter = is_ansi.then(|| {
                        Presenter::new_with_sync(h.width, h.height, PresentMode::Bin, true)
                    });
                    while reader.next_frame(&mut curr, &prev)?.is_some() {
                        if let Some(p) = presenter.as_mut() {
                            writer.write_all(p.encode_frame(&curr))?;
                        } else {
                            fill_onebit_rgb_u8(&curr, h.width, h.height, &mut rgb_buf);
                            write_scaled_ppm_rgb(
                                &mut writer,
                                h.width,
                                h.height,
                                scale,
                                &rgb_buf,
                                &mut scaled_row_buf,
                            )?;
                        }
                        std::mem::swap(&mut prev, &mut curr);
                    }
                    (h.width * scale, h.height * scale, h.frame_count)
                } else {
                    let mut spec = load_scene_file(&input)?;
                    spec.apply_overrides(&overrides)?;
                    let workers = resolve_thread_count(threads);
                    let fc = spec.frame_count();
                    let w = spec.render.width;
                    let h = spec.render.height;

                    if spec.render.pipeline == PipelineKind::Pathtrace {
                        let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                        let mut scratch = PathtraceScratch::new(w, h);
                        let mut presenter = is_ansi.then(|| {
                            Presenter::new_with_sync(w, h, PresentMode::AsciiRgb, true)
                        });
                        rgb_buf.resize((w as usize) * (h as usize) * 3, 0);
                        render_pathtrace_still(&spec, Some(&assets), 0, workers, &mut scratch);
                        if let Some(p) = presenter.as_mut() {
                            writer.write_all(p.encode_color_frame(&scratch.frame))?;
                        } else {
                            for (i, &px) in scratch.frame.rgb.iter().enumerate() {
                                let srgb = nullcast::color::Rgb::from_arr(px).to_srgb_u8();
                                rgb_buf[i * 3..i * 3 + 3].copy_from_slice(&srgb);
                            }
                            write_scaled_ppm_rgb(
                                &mut writer,
                                w,
                                h,
                                scale,
                                &rgb_buf,
                                &mut scaled_row_buf,
                            )?;
                        }
                    } else if spec.render.pipeline.is_rgb_pipeline() {
                        let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                        let mut scratch = ColorRenderScratch::new(w, h);
                        let mut presenter = is_ansi.then(|| {
                            Presenter::new_with_sync(w, h, PresentMode::AsciiRgb, true)
                        });
                        rgb_buf.resize((w as usize) * (h as usize) * 3, 0);
                        for frame in 0..fc {
                            render_color_frame_with(&spec, frame, workers, &mut scratch, &|id| {
                                assets.get_sprite(id)
                            });
                            if let Some(p) = presenter.as_mut() {
                                writer.write_all(p.encode_color_frame(&scratch.frame))?;
                            } else {
                                for (i, &px) in scratch.frame.rgb.iter().enumerate() {
                                    let srgb = nullcast::color::Rgb::from_arr(px).to_srgb_u8();
                                    rgb_buf[i * 3..i * 3 + 3].copy_from_slice(&srgb);
                                }
                                write_scaled_ppm_rgb(
                                    &mut writer,
                                    w,
                                    h,
                                    scale,
                                    &rgb_buf,
                                    &mut scaled_row_buf,
                                )?;
                            }
                        }
                    } else {
                        let accel = SceneAccel::compile(&spec);
                        let mut temporal = TemporalState::new(w, h);
                        let mut presenter = is_ansi.then(|| {
                            Presenter::new_with_sync(w, h, PresentMode::Bin, true)
                        });
                        for frame in 0..fc {
                            let cam =
                                render_temporal_frame(&spec, &accel, frame, workers, &mut temporal);
                            if let Some(p) = presenter.as_mut() {
                                writer.write_all(p.encode_frame(&temporal.curr_bits))?;
                            } else {
                                fill_onebit_rgb_u8(&temporal.curr_bits, w, h, &mut rgb_buf);
                                write_scaled_ppm_rgb(
                                    &mut writer,
                                    w,
                                    h,
                                    scale,
                                    &rgb_buf,
                                    &mut scaled_row_buf,
                                )?;
                            }
                            temporal.advance(cam);
                        }
                    }
                    (w * scale, h * scale, fc)
                };
                writer.flush()?;
                let msg = format!(
                    "exported {} -> {} ({}x{}, {} frames in {:.2} ms)",
                    input.display(),
                    if to_stdout {
                        "stdout".to_string()
                    } else {
                        out.display().to_string()
                    },
                    out_w,
                    out_h,
                    fc,
                    t0.elapsed().as_secs_f64() * 1000.0
                );
                if to_stdout {
                    eprintln!("{msg}");
                } else {
                    println!("{msg}");
                }
                return Ok(());
            }

            if is_bvid_input(&input) {
                let mut reader = BvidReader::open(&input)?;
                let h = reader.header;
                let looping = loop_flag || h.looping();
                let words = h.frame_words();
                let mut prev = vec![0u64; words];
                let mut curr = vec![0u64; words];
                let mut gif = GifWriter::create(&out, h.width, h.height, h.fps, scale, looping)?;
                while reader.next_frame(&mut curr, &prev)?.is_some() {
                    gif.write_frame(&curr, h.width, h.height)?;
                    std::mem::swap(&mut prev, &mut curr);
                }
                gif.finish()?;
                let size = fs::metadata(&out)?.len();
                println!(
                    "exported {} -> {} ({}x{}, {} frames, {} bytes in {:.2} ms)",
                    input.display(),
                    out.display(),
                    h.width * scale,
                    h.height * scale,
                    h.frame_count,
                    size,
                    t0.elapsed().as_secs_f64() * 1000.0
                );
            } else {
                let mut spec = load_scene_file(&input)?;
                spec.apply_overrides(&overrides)?;
                let workers = resolve_thread_count(threads);
                let fc = spec.frame_count();
                let looping = loop_flag || spec.render.looping;

                if spec.render.pipeline.is_rgb_pipeline() {
                    let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                    let mut scratch =
                        ColorRenderScratch::new(spec.render.width, spec.render.height);
                    let mut gif = GifColorWriter::create(
                        &out,
                        spec.render.width,
                        spec.render.height,
                        spec.render.fps,
                        scale,
                        looping,
                    )?;
                    for frame in 0..fc {
                        render_color_frame_with(&spec, frame, workers, &mut scratch, &|id| {
                            assets.get_sprite(id)
                        });
                        gif.write_color_frame(&scratch.frame)?;
                    }
                    gif.finish()?;
                } else {
                    let accel = SceneAccel::compile(&spec);
                    let mut temporal = TemporalState::new(spec.render.width, spec.render.height);
                    let mut gif = GifWriter::create(
                        &out,
                        spec.render.width,
                        spec.render.height,
                        spec.render.fps,
                        scale,
                        looping,
                    )?;
                    for frame in 0..fc {
                        let cam = render_temporal_frame(&spec, &accel, frame, workers, &mut temporal);
                        gif.write_frame(&temporal.curr_bits, spec.render.width, spec.render.height)?;
                        temporal.advance(cam);
                    }
                    gif.finish()?;
                }
                let size = fs::metadata(&out)?.len();
                println!(
                    "exported {} -> {} ({}x{}, {} frames, {} bytes in {:.2} ms)",
                    input.display(),
                    out.display(),
                    spec.render.width * scale,
                    spec.render.height * scale,
                    fc,
                    size,
                    t0.elapsed().as_secs_f64() * 1000.0
                );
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
        Command::InspectBvid { input } => {
            let report = if input.as_os_str() == "-" {
                inspect_bvid_stream(io::stdin())?
            } else {
                inspect_bvid_file(&input)?
            };
            println!("version:     {}", report.header.version);
            println!(
                "geometry:    {}x{} @ {} fps ({} frames, loop={})",
                report.header.width,
                report.header.height,
                report.header.fps,
                report.header.frame_count,
                report.header.looping()
            );
            println!(
                "packets:     I={} P_v1={} P_v2={} RAW={} (interval={}, payload={} bytes)",
                report.keyframe_count,
                report.delta_v1_count,
                report.delta_v2_count,
                report.raw_count,
                report.header.keyframe_interval,
                report.payload_bytes
            );
            println!(
                "seek_table:  {} ({} entries)",
                if report.has_seek_table { "yes" } else { "no" },
                report.seek_entries
            );
            println!("decoded_sha: {}", report.decoded_sha256);
            Ok(())
        }
        Command::Ingest {
            input,
            out,
            mode,
            sync,
            scale,
            config,
        } => {
            let t0 = Instant::now();
            if let Some(live_mode) = mode {
                if input.as_os_str() == "-" {
                    ingest_to_live_color(None, Some(io::stdin()), live_mode, sync, &config)?;
                } else {
                    ingest_to_live_color(
                        Some(&input),
                        None::<io::Empty>,
                        live_mode,
                        sync,
                        &config,
                    )?;
                }
                return Ok(());
            }

            let out = out.expect("validated either out or mode");
            let is_gif_out = out
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("gif"));

            if is_gif_out {
                let (ow, oh, frames, bytes) = if input.as_os_str() == "-" {
                    ingest_to_color_gif(None, Some(io::stdin()), &out, scale, &config)?
                } else {
                    ingest_to_color_gif(Some(&input), None::<io::Empty>, &out, scale, &config)?
                };
                println!(
                    "ingested {} -> {} ({}x{}, {} frames @ {} fps, {} bytes in {:.2} ms)",
                    if input.as_os_str() == "-" {
                        "stdin".to_string()
                    } else {
                        input.display().to_string()
                    },
                    out.display(),
                    ow,
                    oh,
                    frames,
                    config.fps,
                    bytes,
                    t0.elapsed().as_secs_f64() * 1000.0
                );
                return Ok(());
            }

            let to_stdout = out.as_os_str() == "-";
            let stats = if input.as_os_str() == "-" {
                ingest_stream_to_path_or_stdout(io::stdin(), &out, to_stdout, &config)?
            } else {
                ingest_dir_to_path_or_stdout(&input, &out, to_stdout, &config)?
            };
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let msg = format!(
                "ingested {} -> {} ({} frames @ {} fps, {:.2} ms, {} bytes, {:.2}x compression)",
                if input.as_os_str() == "-" {
                    "stdin".to_string()
                } else {
                    input.display().to_string()
                },
                if to_stdout {
                    "stdout".to_string()
                } else {
                    out.display().to_string()
                },
                stats.keyframe_count + stats.delta_count,
                config.fps,
                elapsed_ms,
                stats.total_bytes,
                stats.compression_ratio
            );
            if to_stdout {
                eprintln!("{msg}");
            } else {
                println!("{msg}");
            }
            Ok(())
        }
        Command::Bench {
            scene,
            asset_dir,
            overrides,
        } => {
            let mut spec = load_scene_file(&scene)?;
            spec.apply_overrides(&overrides)?;
            let threads = resolve_thread_count(None);
            let frame_count = spec.frame_count();
            let sample_frames = frame_count.min(60);

            if spec.render.pipeline == PipelineKind::Pathtrace {
                let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                let accel = SceneAccel::compile(&spec);
                let mut scratch = PathtraceScratch::new(spec.render.width, spec.render.height);
                let t1_start = Instant::now();
                render_pathtrace_with(&spec, &accel, Some(&assets), 0, 1, &mut scratch);
                let t1_ms = t1_start.elapsed().as_secs_f64() * 1000.0;
                let sha1 = scratch.frame.sha256_srgb_hex();

                let t4_start = Instant::now();
                render_pathtrace_with(&spec, &accel, Some(&assets), 0, 4, &mut scratch);
                let t4_ms = t4_start.elapsed().as_secs_f64() * 1000.0;
                let sha4 = scratch.frame.sha256_srgb_hex();

                if sha1 != sha4 {
                    return Err(Error::Validation(format!(
                        "pathtrace determinism check failed: -t 1 ({sha1}) != -t 4 ({sha4})"
                    )));
                }

                println!("scene:       {}", scene.display());
                println!(
                    "pipeline:    pathtrace (samples={}, bounces={})",
                    spec.render.samples, spec.render.max_bounces
                );
                println!("geometry:    {}x{} (still PNG)", spec.render.width, spec.render.height);
                println!("render_t1:   {t1_ms:.2} ms");
                println!("render_t4:   {t4_ms:.2} ms");
                println!("sha256_det:  MATCH ({sha4})");
                return Ok(());
            }

            if spec.render.pipeline.is_rgb_pipeline() {
                let assets = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                let mut scratch = ColorRenderScratch::new(spec.render.width, spec.render.height);
                let mut presenter =
                    Presenter::new(spec.render.width, spec.render.height, PresentMode::AsciiRgb);
                let mut ascii_bytes_total = 0u64;

                let live_t0 = Instant::now();
                for frame in 0..sample_frames {
                    render_color_frame_with(&spec, frame, threads, &mut scratch, &|id| {
                        assets.get_sprite(id)
                    });
                    ascii_bytes_total += presenter.encode_color_frame(&scratch.frame).len() as u64;
                }
                let live_us =
                    (live_t0.elapsed().as_secs_f64() * 1_000_000.0) / (sample_frames as f64);
                let avg_ascii_bytes = (ascii_bytes_total as f64) / (sample_frames.max(1) as f64);

                let mut h1 = Sha256::new();
                let t1_start = Instant::now();
                for frame in 0..frame_count {
                    render_color_frame_with(&spec, frame, 1, &mut scratch, &|id| {
                        assets.get_sprite(id)
                    });
                    h1.update(scratch.frame.sha256_srgb_hex().as_bytes());
                }
                let t1_ms = t1_start.elapsed().as_secs_f64() * 1000.0;

                let mut h4 = Sha256::new();
                let t4_start = Instant::now();
                for frame in 0..frame_count {
                    render_color_frame_with(&spec, frame, 4, &mut scratch, &|id| {
                        assets.get_sprite(id)
                    });
                    h4.update(scratch.frame.sha256_srgb_hex().as_bytes());
                }
                let t4_ms = t4_start.elapsed().as_secs_f64() * 1000.0;

                let sha1 = h1.finalize_hex();
                let sha4 = h4.finalize_hex();
                if sha1 != sha4 {
                    return Err(Error::Validation(format!(
                        "color determinism check failed: -t 1 ({sha1}) != -t 4 ({sha4})"
                    )));
                }

                println!("scene:       {}", scene.display());
                println!("pipeline:    color ({:?})", spec.scene_preset);
                println!(
                    "geometry:    {}x{} @ {} fps ({} frames)",
                    spec.render.width, spec.render.height, spec.render.fps, frame_count
                );
                println!(
                    "live_frame:  {:.1} us/frame ({:.1} fps)",
                    live_us,
                    1_000_000.0 / live_us
                );
                println!("ascii_rgb:   {:.0} bytes/frame avg", avg_ascii_bytes);
                println!("render_t1:   {:.2} ms", t1_ms);
                println!("render_t4:   {:.2} ms", t4_ms);
                println!("sha256_det:  MATCH ({sha4})");
                return Ok(());
            }

            let accel = SceneAccel::compile(&spec);
            let total_bits_per_frame = (spec.render.width as u64) * (spec.render.height as u64);
            let mut temporal = TemporalState::new(spec.render.width, spec.render.height);
            let mut changed_bits = 0u64;

            let live_t0 = Instant::now();
            for frame in 0..sample_frames {
                let cam = render_temporal_frame(&spec, &accel, frame, threads, &mut temporal);
                if frame > 0 {
                    changed_bits += temporal
                        .prev_bits
                        .iter()
                        .zip(temporal.curr_bits.iter())
                        .map(|(&a, &b)| (a ^ b).count_ones() as u64)
                        .sum::<u64>();
                }
                temporal.advance(cam);
            }
            let live_us =
                (live_t0.elapsed().as_secs_f64() * 1_000_000.0) / (sample_frames as f64);
            let screen_diff_pct = if sample_frames > 1 && total_bits_per_frame > 0 {
                (changed_bits as f64) * 100.0
                    / ((total_bits_per_frame * (sample_frames as u64 - 1)) as f64)
            } else {
                0.0
            };

            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let tmp_dir = env::temp_dir().join(format!("nullcast_bench_{stamp}"));
            fs::create_dir_all(&tmp_dir)?;
            let out_t1 = tmp_dir.join("t1.bvid");
            let out_t4 = tmp_dir.join("t4.bvid");
            let out_v1 = tmp_dir.join("v1.bvid");

            let t1_start = Instant::now();
            let stats1 = bake_scene_to_bvid_with(&spec, &out_t1, 1, CodecVersion::V2);
            let t1_ms = t1_start.elapsed().as_secs_f64() * 1000.0;

            let t4_start = Instant::now();
            let stats4 = bake_scene_to_bvid_with(&spec, &out_t4, 4, CodecVersion::V2);
            let t4_ms = t4_start.elapsed().as_secs_f64() * 1000.0;

            let stats_v1 = bake_scene_to_bvid_with(&spec, &out_v1, 4, CodecVersion::V1);

            let result = (|| -> Result<()> {
                let _ = stats1?;
                let stats4 = stats4?;
                let stats_v1 = stats_v1?;
                let sha1 = sha256_file(&out_t1)?;
                let sha4 = sha256_file(&out_t4)?;
                if sha1 != sha4 {
                    return Err(Error::Validation(format!(
                        "determinism check failed: -t 1 sha256 ({sha1}) != -t 4 sha256 ({sha4})"
                    )));
                }
                let savings_pct = if stats_v1.total_bytes > 0 {
                    (1.0 - (stats4.total_bytes as f64) / (stats_v1.total_bytes as f64)) * 100.0
                } else {
                    0.0
                };
                println!("scene:       {}", scene.display());
                println!(
                    "geometry:    {}x{} @ {} fps ({} frames)",
                    spec.render.width, spec.render.height, spec.render.fps, frame_count
                );
                println!(
                    "live_frame:  {:.1} us/frame ({:.1} fps)",
                    live_us,
                    1_000_000.0 / live_us
                );
                println!(
                    "reproject:   {} (avg screen delta {:.2}%/frame)",
                    if spec.render.reproject { "on" } else { "off" },
                    screen_diff_pct
                );
                println!("bake_t1_ms:  {:.2} ms", t1_ms);
                println!("bake_t4_ms:  {:.2} ms", t4_ms);
                println!(
                    "bvid_v1:     {} bytes ({:.2}x compression)",
                    stats_v1.total_bytes, stats_v1.compression_ratio
                );
                println!(
                    "bvid_v2:     {} bytes ({:.2}x compression, {:.1}% vs v1)",
                    stats4.total_bytes, stats4.compression_ratio, savings_pct
                );
                println!("sha256_det:  MATCH ({sha4})");
                Ok(())
            })();

            let _ = fs::remove_dir_all(&tmp_dir);
            result
        }
        Command::Assets {
            action,
            target,
            asset_dir,
            tag,
            query,
        } => {
            match action.as_str() {
                "list" => {
                    let bank = AssetBank::load_with_default_dirs(asset_dir.as_deref())?;
                    let hits = bank.search_sprites(query.as_deref(), tag.as_deref(), 200);
                    let mats = bank.search_materials(query.as_deref(), tag.as_deref(), 200);
                    println!(
                        "sprites ({} shown / {} total), materials ({} shown / {} total), palettes ({}), templates ({}):",
                        hits.len(),
                        bank.sprites.len(),
                        mats.len(),
                        bank.materials.len(),
                        bank.palettes.len(),
                        bank.templates.len()
                    );
                    for s in hits {
                        println!(
                            "  {:<18} {:>3}x{:<3} [{:<6}] tags={} — {}",
                            s.id,
                            s.sprite.width,
                            s.sprite.height,
                            s.kind,
                            s.tags.join(","),
                            s.description
                        );
                    }
                    if !mats.is_empty() {
                        println!("pbr materials (triplanar `material \"<id>\"`):");
                        for m in mats {
                            println!(
                                "  {:<18} {:>3}x{:<3} [pbr   ] tags={} — {}",
                                m.id,
                                m.albedo.width,
                                m.albedo.height,
                                m.tags.join(","),
                                m.description
                            );
                        }
                    }
                    Ok(())
                }
                "verify" => {
                    let dir = target
                        .or(asset_dir)
                        .unwrap_or_else(|| PathBuf::from("assets_bank"));
                    let mut bank = AssetBank::builtin();
                    let n = bank.load_manifest_dir(&dir)?;
                    println!("verified asset pack '{}': {} external assets valid", dir.display(), n);
                    Ok(())
                }
                _ => unreachable!(),
            }
        }
        Command::Mcp { asset_dir, out_dir } => {
            validate_output_path(&out_dir)?;
            let cfg = nullcast::mcp::McpConfig { asset_dir, out_dir };
            nullcast::mcp::run_mcp_stdio(&cfg)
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
    fn parses_live_watch_and_export_flags() {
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
                mode: Some(PresentMode::Braille),
                ..
            }
        ));

        let watch = parse_args(args(&["watch", "scenes/forest.bscene", "--mode", "half"]))
            .expect("parse watch");
        assert!(matches!(
            watch,
            Command::Watch {
                mode: Some(PresentMode::Half),
                ..
            }
        ));

        let export = parse_args(args(&[
            "export",
            "scenes/loop_rain_4s.bscene",
            "-o",
            "out.gif",
            "--scale",
            "2",
            "--loop",
        ]))
        .expect("parse export");
        assert!(matches!(
            export,
            Command::Export {
                scale: 2,
                loop_flag: true,
                ..
            }
        ));

        let export_png = parse_args(args(&[
            "export",
            "archive/scenes/v0.5/christmas_tree_12s.bscene",
            "-o",
            "tree.png",
            "--time",
            "2.5",
            "--width",
            "1280",
            "--height",
            "720",
        ]))
        .expect("parse export png");
        assert!(matches!(
            export_png,
            Command::Export {
                frame: None,
                time: Some(_),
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
            "--codec",
            "v1",
            "--reproject",
            "off",
            "--threads",
            "2",
        ]))
        .expect("parse bake");
        assert!(matches!(
            bake,
            Command::Bake {
                codec: CodecVersion::V1,
                overrides: CliOverrides {
                    reproject: Some(false),
                    ..
                },
                ..
            }
        ));

        let live_sixel = parse_args(args(&[
            "live",
            "scenes/forest.bscene",
            "--mode",
            "sixel",
            "--sync",
            "on",
            "--reproject",
            "on",
        ]))
        .expect("parse live sixel");
        assert!(matches!(
            live_sixel,
            Command::Live {
                mode: Some(PresentMode::Sixel),
                sync: SyncMode::On,
                overrides: CliOverrides {
                    reproject: Some(true),
                    ..
                },
                ..
            }
        ));

        let live_ascii = parse_args(args(&[
            "live",
            "scenes/forest.bscene",
            "--mode",
            "ascii-rgb",
            "--width",
            "160",
            "--height",
            "90",
        ]))
        .expect("parse live ascii-rgb");
        assert!(matches!(
            live_ascii,
            Command::Live {
                mode: Some(PresentMode::AsciiRgb),
                overrides: CliOverrides {
                    width: Some(160),
                    height: Some(90),
                    ..
                },
                ..
            }
        ));

        let play_kitty = parse_args(args(&[
            "play",
            "out.bvid",
            "--mode",
            "kitty",
            "--sync",
            "off",
            "--loop",
        ]))
        .expect("parse play kitty");
        assert!(matches!(
            play_kitty,
            Command::Play {
                mode: PresentMode::Kitty,
                sync: SyncMode::Off,
                loop_flag: true,
                ..
            }
        ));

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

        let pipe_bake =
            parse_args(args(&["bake", "a.bscene", "-o", "-"])).expect("parse bake stdout");
        assert!(matches!(pipe_bake, Command::Bake { ref out, .. } if out == Path::new("-")));

        let pipe_play = parse_args(args(&["play", "-", "--mode", "bin"])).expect("parse play stdin");
        assert!(
            matches!(pipe_play, Command::Play { ref input, .. } if input == Path::new("-"))
        );

        let pipe_inspect =
            parse_args(args(&["inspect-bvid", "-"])).expect("parse inspect-bvid stdin");
        assert!(
            matches!(pipe_inspect, Command::InspectBvid { ref input } if input == Path::new("-"))
        );

        let ingest = parse_args(args(&[
            "ingest",
            "-",
            "-o",
            "-",
            "--raw-gray",
            "--width",
            "128",
            "--height",
            "36",
            "--fps",
            "24",
            "--dither",
            "bayer",
            "--codec",
            "v1",
            "--contrast",
            "1.4",
        ]))
        .expect("parse ingest stdin/stdout");
        assert!(matches!(
            ingest,
            Command::Ingest {
                ref input,
                out: Some(ref out),
                config: IngestConfig {
                    fps: 24,
                    width: Some(128),
                    height: Some(36),
                    raw_gray: true,
                    codec: CodecVersion::V1,
                    filter: IngestFilter::None,
                    ..
                },
                ..
            } if input == Path::new("-") && out == Path::new("-")
        ));

        let painterly_live = parse_args(args(&[
            "ingest",
            "-",
            "--filter",
            "painterly",
            "--mode",
            "ascii-rgb",
            "--fps",
            "24",
        ]))
        .expect("parse ingest painterly live");
        assert!(matches!(
            painterly_live,
            Command::Ingest {
                out: None,
                mode: Some(PresentMode::AsciiRgb),
                config: IngestConfig {
                    filter: IngestFilter::Painterly,
                    fps: 24,
                    ..
                },
                ..
            }
        ));

        let painterly_gif = parse_args(args(&[
            "ingest",
            "frames_dir",
            "-o",
            "out.gif",
            "--filter",
            "painterly",
            "--width",
            "160",
            "--height",
            "90",
            "--scale",
            "2",
        ]))
        .expect("parse ingest painterly gif");
        assert!(matches!(
            painterly_gif,
            Command::Ingest {
                out: Some(ref p),
                mode: None,
                scale: 2,
                config: IngestConfig {
                    width: Some(160),
                    height: Some(90),
                    filter: IngestFilter::Painterly,
                    ..
                },
                ..
            } if p == Path::new("out.gif")
        ));
    }

    #[test]
    fn rejects_missing_required_args() {
        assert!(parse_args(args(&["bake", "a.bscene"])).is_err());
        assert!(parse_args(args(&["export", "a.bscene"])).is_err());
        assert!(parse_args(args(&["inspect", "a.bscene", "--frame", "0"])).is_err());
        assert!(parse_args(args(&["play", "a.bvid", "--mode", "bad"])).is_err());
        assert!(parse_args(args(&["ingest", "-", "-o", "out.bvid", "--raw-gray"])).is_err());
        assert!(parse_args(args(&["ingest", "-"])).is_err());
        assert!(parse_args(args(&["ingest", "-", "-o", "out.gif", "--mode", "ascii-rgb"])).is_err());
        assert!(parse_args(args(&["inspect-bvid"])).is_err());
    }

    #[test]
    fn hot_reloader_keeps_previous_valid_scene_on_syntax_error_and_recovers() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("nullcast_hotreload_{stamp}"));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scene.bscene");

        fs::write(&path, "render { width 64 height 32 fps 30 duration 2 }\n").unwrap();
        let mut reloader = HotReloader::new(path.clone(), CliOverrides::default()).unwrap();
        assert_eq!(reloader.active_spec.render.height, 32);
        assert!(reloader.last_error.is_none());

        // Write invalid scene -> keeps height=32, records concise error.
        fs::write(&path, "render { width 64 height 999999 }\n").unwrap();
        assert!(!reloader.poll_now());
        assert_eq!(reloader.active_spec.render.height, 32);
        assert!(reloader.last_error.is_some());

        // Fix scene -> swaps smoothly and clears error.
        fs::write(&path, "render { width 128 height 64 fps 30 duration 2 }\n").unwrap();
        assert!(reloader.poll_now());
        assert_eq!(reloader.active_spec.render.width, 128);
        assert_eq!(reloader.active_spec.render.height, 64);
        assert!(reloader.last_error.is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_assets_and_mcp_subcommands() {
        let al = parse_args(args(&[
            "assets",
            "list",
            "--tag",
            "winter",
            "--query",
            "pine",
            "--asset-dir",
            "assets_bank",
        ]))
        .expect("parse assets list");
        assert!(matches!(
            al,
            Command::Assets {
                ref action,
                tag: Some(_),
                query: Some(_),
                asset_dir: Some(_),
                ..
            } if action == "list"
        ));

        let av = parse_args(args(&["assets", "verify", "assets_bank"]))
            .expect("parse assets verify");
        assert!(matches!(
            av,
            Command::Assets {
                ref action,
                target: Some(_),
                ..
            } if action == "verify"
        ));

        let mcp = parse_args(args(&[
            "mcp",
            "--asset-dir",
            "assets_bank",
            "--out-dir",
            "out_renders",
        ]))
        .expect("parse mcp");
        assert!(matches!(
            mcp,
            Command::Mcp {
                asset_dir: Some(_),
                ref out_dir,
            } if out_dir == Path::new("out_renders")
        ));
    }
}
