#!/usr/bin/env python3
"""
Gemini Prompt -> `.bscene` -> CPU Render helper for `nullcast` (zero third-party pip deps).

AI is used strictly for prompting/authoring compact `.bscene` text recipes referencing built-in
and `assets_bank/` pixel stamps; all rendering runs 100% locally on CPU via `nullcast`.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

SYSTEM_RULES = """You write ONLY valid `.bscene` text scripts for the `nullcast` v0.9.0 engine.
Output ONLY the raw `.bscene` script wrapped in one ```bscene ... ``` block (no prose).

Pipeline selection:
- DEFAULT FOR PHOTOREALISTIC STILL IMAGES (`*.png`): use `pipeline pathtrace`:
  pipeline pathtrace
  render { width 1280 height 720 samples 24 max_bounces 4 max_steps 180 max_dist 140.0 aperture 0.015 focus_dist 8.0 exposure 1.20 adaptive_tol 0.015 denoise true }
  atmosphere { bloom_threshold 1.25 bloom_strength 0.30 }
  camera { pos x y z target x y z fov 48 }
  light { dir x y z color r g b sky_top "#hex" sky_horizon "#hex" fog_color "#hex" fog_density 0.008 sun_size 0.036 cloud_coverage 0.35 cloud_density 0.72 god_rays 0.25 sky_exposure 1.15 }
  Shapes: sphere, box (round), capsule (a/b/radius), cylinder, cone, torus (major/minor), round_cone (r1/r2/height), plane (y), terrain (y/height/freq/octaves/snow_height/seed/bump_amp/bump_scale), water_plane (y/wave_amp/wave_freq/seed/absorption/ior/transmission/roughness).
  Materials: built-in `material "marble_veined"|"wood_oak"|"cobble_wet"|"concrete_rough"|"brick_aged"`, or explicit `color`, `metallic`, `roughness`, `ior`, `transmission`, `clearcoat`, `absorption`, `wetness`, `bump_amp`, `bump_scale`, `emissive r g b`, `pattern solid|checker|fbm|grid|rings|marble|wood|rock|brick|sand|water`, `rot`, `repeat`, `op union|smooth_union k|subtract|smooth_subtract k`.

- FOR PIXEL-ART STAMPS, LAYERED 2D SCENES, OR LOOPING GIFS (`*.gif`): use `pipeline color`:
  pipeline color
  scene_preset custom
  render { width 160 height 90 fps 30 duration 6.0 loop true }
  atmosphere { bloom_threshold 0.60 bloom_strength 0.95 haze_strength 0.14 }
  `stamp <name> { tag <solid|foliage|wood|grass|water|foam|snow|firefly|stone|sky> map "." transparent map "a" "#hex" row "..a.." }`
  Ordered `layer` blocks (`x`/`y` in `0.0..=1.0`): `sky`, `ridge`, `ground`, `pattern`, `shape2d`, `sprite`, `water_mirror`, `particles`, `sdf3d`.

Validation notes:
- Quote all `#hex` strings like `"#0b192c"` (unquoted `#` starts a comment).
- Keep the camera clearly outside solid primitives in `pipeline pathtrace`.
"""


def find_nullcast_bin(explicit: str | None) -> str:
    if explicit:
        return explicit
    for cand in ("./target/release/nullcast", "./target/debug/nullcast", "nullcast"):
        if cand == "nullcast" or Path(cand).is_file():
            return cand
    return "./target/release/nullcast"


def query_asset_catalog(bin_path: str, asset_dir: str | None) -> str:
    cmd = [bin_path, "assets", "list"]
    if asset_dir:
        cmd.extend(["--asset-dir", asset_dir])
    try:
        res = subprocess.run(cmd, check=True, capture_output=True, text=True, timeout=10)
        return res.stdout.strip()
    except (OSError, subprocess.CalledProcessError) as exc:
        return f"(Could not query `{bin_path} assets list`: {exc})"


def build_full_prompt(user_prompt: str, catalog: str, want_gif: bool = False) -> str:
    target_hint = (
        "Target output is an animated looping `.gif` -> prefer `pipeline color` with AssetBank sprites/layers."
        if want_gif
        else "Target output is a high-detail HD `.png` still -> prefer `pipeline pathtrace` with realistic PBR materials, sky/clouds, and lighting unless stylized 2D pixel art is requested."
    )
    return (
        f"{SYSTEM_RULES}\n"
        f"{target_hint}\n\n"
        f"Available Global AssetBank Sprites (for pipeline color) & PBR Materials (`marble_veined`, `wood_oak`, `cobble_wet`, `concrete_rough`, `brick_aged` for pipeline pathtrace):\n{catalog}\n\n"
        f"Create a clean, visually vivid `.bscene` for:\n{user_prompt.strip()}\n"
    )


def call_gemini(api_key: str, model: str, prompt_text: str) -> str:
    url = (
        f"https://generativelanguage.googleapis.com/v1beta/models/"
        f"{model}:generateContent?key={api_key}"
    )
    payload = {
        "contents": [{"parts": [{"text": prompt_text}]}],
        "generationConfig": {"temperature": 0.4, "maxOutputTokens": 2048},
    }
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=45) as resp:
            body = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as exc:
        err_body = exc.read().decode("utf-8", errors="replace")
        raise RuntimeError(f"Gemini HTTP {exc.code}: {err_body}") from exc

    try:
        parts = body["candidates"][0]["content"]["parts"]
        return "\n".join(p.get("text", "") for p in parts).strip()
    except (KeyError, IndexError) as exc:
        raise RuntimeError(f"Unexpected Gemini response: {json.dumps(body)[:400]}") from exc


def extract_bscene(raw: str) -> str:
    m = re.search(r"```(?:bscene|text)?\s*\n(.*?)```", raw, flags=re.DOTALL | re.IGNORECASE)
    return (m.group(1) if m else raw).strip() + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Prompt Gemini to generate a .bscene recipe and render it locally on CPU via nullcast."
    )
    ap.add_argument("prompt", help="Scene idea, e.g. 'autumn mountain shrine at dusk'")
    ap.add_argument("-o", "--out", default="gemini_render.png", help="Output .png or .gif path")
    ap.add_argument("--scene-out", default="", help="Optional path to save the generated .bscene")
    ap.add_argument("--model", default="gemini-2.5-flash", help="Gemini model id")
    ap.add_argument("--width", type=int, default=1280, help="Output render width")
    ap.add_argument("--height", type=int, default=720, help="Output render height")
    ap.add_argument("--samples", type=int, default=None, help="Path-trace spp override (for pipeline pathtrace)")
    ap.add_argument("--exposure", type=float, default=None, help="Exposure multiplier override (for pipeline pathtrace)")
    ap.add_argument("--time", type=float, default=1.0, help="Still PNG render time in seconds")
    ap.add_argument("--scale", type=int, default=1, help="Export integer scale 1|2|3")
    ap.add_argument("--asset-dir", default="assets_bank", help="Asset directory for nullcast")
    ap.add_argument("--bin", default=None, help="Path to nullcast binary")
    ap.add_argument(
        "--show-prompt",
        action="store_true",
        help="Print the complete one-shot prompt (for pasting into Gemini Web) and exit",
    )
    args = ap.parse_args()

    bin_path = find_nullcast_bin(args.bin)
    asset_dir = args.asset_dir if Path(args.asset_dir).is_dir() else None
    catalog = query_asset_catalog(bin_path, asset_dir)
    full_prompt = build_full_prompt(
        args.prompt, catalog, want_gif=args.out.lower().endswith(".gif")
    )

    if args.show_prompt:
        print(full_prompt)
        return 0

    api_key = os.environ.get("GEMINI_API_KEY", "").strip()
    if not api_key:
        print(
            "GEMINI_API_KEY is not set.\n"
            "Run with --show-prompt to print the exact prompt for Gemini Web (`gemini.google.com`),\n"
            "or export GEMINI_API_KEY=... and re-run.",
            file=sys.stderr,
        )
        return 2

    scene_path = Path(args.scene_out) if args.scene_out else Path(args.out).with_suffix(".bscene")
    raw = call_gemini(api_key, args.model, full_prompt)
    bscene = extract_bscene(raw)
    scene_path.write_text(bscene, encoding="utf-8")

    cmd = [
        bin_path,
        "export",
        str(scene_path),
        "-o",
        args.out,
        "--width",
        str(args.width),
        "--height",
        str(args.height),
        "--scale",
        str(args.scale),
    ]
    if args.samples is not None:
        cmd.extend(["--samples", str(args.samples)])
    if args.exposure is not None:
        cmd.extend(["--exposure", str(args.exposure)])
    if args.out.lower().endswith(".gif"):
        cmd.append("--loop")
    else:
        cmd.extend(["--time", str(args.time)])
    if asset_dir:
        cmd.extend(["--asset-dir", asset_dir])

    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        # One automatic repair pass feeding exact nullcast parser error back to Gemini.
        repair_prompt = (
            f"{full_prompt}\n"
            f"Your previous `.bscene` failed validation with error:\n{res.stderr.strip()}\n\n"
            f"Previous `.bscene`:\n```bscene\n{bscene}```\n"
            f"Fix ONLY the invalid field/syntax and output the corrected `.bscene`."
        )
        bscene = extract_bscene(call_gemini(api_key, args.model, repair_prompt))
        scene_path.write_text(bscene, encoding="utf-8")
        res = subprocess.run(cmd, capture_output=True, text=True)
        if res.returncode != 0:
            print(res.stderr, file=sys.stderr)
            return res.returncode

    print(f"saved scene -> {scene_path}")
    print(res.stdout.strip())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
