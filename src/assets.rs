use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::color::{parse_hex_rgba_u8, MaterialTag, SpriteAnchor, SpriteImage};
use crate::dsl::validate_asset_ref;
use crate::ingest::load_netpbm_rgba;
use crate::json::{parse_json, JsonValue};
use crate::png::load_png_rgba;
use crate::{Error, Result};

pub const MAX_BANK_ASSETS: usize = 4096;
pub const MAX_SPRITE_DIM: u32 = 512;

#[derive(Debug, Clone)]
pub struct SpriteEntry {
    pub id: String,
    pub kind: String,
    pub tags: Vec<String>,
    pub anchor: SpriteAnchor,
    pub description: String,
    pub source: String,
    pub sprite: SpriteImage,
}

#[derive(Debug, Clone)]
pub struct PalettePreset {
    pub id: String,
    pub tags: Vec<String>,
    pub description: String,
    pub sky_top: String,
    pub sky_mid: String,
    pub sky_horizon: String,
    pub ground: String,
    pub accent: String,
    pub glow: String,
}

#[derive(Debug, Clone)]
pub struct SceneTemplate {
    pub id: String,
    pub tags: Vec<String>,
    pub description: String,
    pub snippet: String,
}

/// Searchable Global Asset Bank pairing clean-room built-in pixel kits/palettes
/// with optional verified local `manifest.json` packs (`.png`, `.ppm`, `.pgm`, `.stamp`).
#[derive(Debug, Clone, Default)]
pub struct AssetBank {
    pub sprites: Vec<SpriteEntry>,
    index: HashMap<String, usize>,
    pub palettes: Vec<PalettePreset>,
    pub templates: Vec<SceneTemplate>,
    pub loaded_dirs: Vec<PathBuf>,
}

impl AssetBank {
    pub fn builtin() -> Self {
        let mut bank = Self::default();
        bank.populate_builtin_sprites();
        bank.populate_builtin_palettes();
        bank.populate_builtin_templates();
        bank
    }

    /// Resolve an asset directory cleanly: explicit path -> `NULLCAST_ASSETS` env -> `./assets_bank`.
    pub fn load_with_default_dirs(explicit: Option<&Path>) -> Result<Self> {
        let mut bank = Self::builtin();
        if let Some(dir) = explicit {
            bank.load_manifest_dir(dir)?;
            return Ok(bank);
        }
        if let Ok(env_dir) = std::env::var("NULLCAST_ASSETS") {
            let p = PathBuf::from(env_dir);
            if p.is_dir() {
                bank.load_manifest_dir(&p)?;
            }
        }
        let local_bank = Path::new("assets_bank");
        if local_bank.is_dir() && local_bank.join("manifest.json").is_file() {
            bank.load_manifest_dir(local_bank)?;
        }
        Ok(bank)
    }

    pub fn insert_sprite(&mut self, entry: SpriteEntry) -> Result<()> {
        if self.sprites.len() >= MAX_BANK_ASSETS {
            return Err(Error::Validation(format!(
                "asset bank exceeds cap {MAX_BANK_ASSETS}"
            )));
        }
        if let Some(&idx) = self.index.get(&entry.id) {
            self.sprites[idx] = entry;
        } else {
            let idx = self.sprites.len();
            self.index.insert(entry.id.clone(), idx);
            self.sprites.push(entry);
        }
        Ok(())
    }

    pub fn get_sprite(&self, id: &str) -> Option<&SpriteImage> {
        self.index.get(id).map(|&idx| &self.sprites[idx].sprite)
    }

    pub fn search_sprites(
        &self,
        query: Option<&str>,
        tag: Option<&str>,
        limit: usize,
    ) -> Vec<&SpriteEntry> {
        let q = query.unwrap_or("").trim().to_ascii_lowercase();
        let t = tag.unwrap_or("").trim().to_ascii_lowercase();
        self.sprites
            .iter()
            .filter(|e| {
                let tag_ok = t.is_empty()
                    || e.tags.iter().any(|et| et.to_ascii_lowercase().contains(&t));
                let q_ok = q.is_empty()
                    || e.id.to_ascii_lowercase().contains(&q)
                    || e.description.to_ascii_lowercase().contains(&q)
                    || e.tags.iter().any(|et| et.to_ascii_lowercase().contains(&q));
                tag_ok && q_ok
            })
            .take(limit.max(1))
            .collect()
    }

    /// Load & sandbox-validate an external asset pack containing `manifest.json`.
    pub fn load_manifest_dir(&mut self, dir: &Path) -> Result<usize> {
        let canon_root = fs::canonicalize(dir).map_err(|e| {
            Error::Validation(format!("cannot open asset dir '{}': {e}", dir.display()))
        })?;
        let manifest_path = canon_root.join("manifest.json");
        let text = fs::read_to_string(&manifest_path).map_err(|e| {
            Error::Validation(format!(
                "missing or unreadable manifest '{}': {e}",
                manifest_path.display()
            ))
        })?;
        let root_json = parse_json(&text)?;
        let items = match &root_json {
            JsonValue::Array(arr) => arr.as_slice(),
            JsonValue::Object(_) => root_json
                .get("assets")
                .and_then(|v| v.as_array())
                .ok_or_else(|| {
                    Error::Validation("manifest.json object missing 'assets' array".into())
                })?,
            _ => {
                return Err(Error::Validation(
                    "manifest.json root must be an array or object with 'assets'".into(),
                ));
            }
        };

        let mut loaded = 0usize;
        for (i, item) in items.iter().enumerate() {
            let id = item
                .get_str("id")
                .ok_or_else(|| Error::Validation(format!("manifest item #{i} missing 'id'")))?
                .to_string();
            validate_asset_ref(&id)?;

            let rel_file = item
                .get_str("file")
                .ok_or_else(|| Error::Validation(format!("asset '{id}' missing 'file'")))?;
            validate_asset_ref(rel_file)?;

            let candidate = canon_root.join(rel_file);
            let canon_file = fs::canonicalize(&candidate).map_err(|e| {
                Error::Validation(format!(
                    "asset '{id}' file '{}' invalid: {e}",
                    candidate.display()
                ))
            })?;
            if !canon_file.starts_with(&canon_root) {
                return Err(Error::Validation(format!(
                    "asset '{id}' escapes asset directory sandbox"
                )));
            }

            let tag_enum = item
                .get_str("tag")
                .and_then(parse_tag_str)
                .unwrap_or(MaterialTag::Solid);
            let anchor = item
                .get_str("anchor")
                .and_then(parse_anchor_str)
                .unwrap_or(SpriteAnchor::BottomCenter);
            let kind = item.get_str("kind").unwrap_or("sprite").to_string();
            let description = item
                .get_str("description")
                .unwrap_or("External asset sprite")
                .to_string();
            let tags: Vec<String> = item
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();

            let ext = canon_file
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let sprite = match ext.as_str() {
                "png" => {
                    let (w, h, rgba) = load_png_rgba(&canon_file)?;
                    check_sprite_dims(&id, w, h)?;
                    SpriteImage::from_rgba(w, h, rgba, tag_enum).ok_or_else(|| {
                        Error::Validation(format!("invalid RGBA layout in '{id}'"))
                    })?
                }
                "ppm" | "pgm" => {
                    let (w, h, rgba) = load_netpbm_rgba(&canon_file)?;
                    check_sprite_dims(&id, w, h)?;
                    SpriteImage::from_rgba(w, h, rgba, tag_enum).ok_or_else(|| {
                        Error::Validation(format!("invalid Netpbm layout in '{id}'"))
                    })?
                }
                "stamp" | "txt" => {
                    let stamp_src = fs::read_to_string(&canon_file)?;
                    parse_stamp_text(&stamp_src, &id, Some(tag_enum))?
                }
                _ => {
                    return Err(Error::Validation(format!(
                        "unsupported asset extension '.{ext}' for '{id}' (expected png|ppm|pgm|stamp)"
                    )));
                }
            };

            self.insert_sprite(SpriteEntry {
                id,
                kind,
                tags,
                anchor,
                description,
                source: canon_file.display().to_string(),
                sprite,
            })?;
            loaded += 1;
        }

        if !self.loaded_dirs.contains(&canon_root) {
            self.loaded_dirs.push(canon_root);
        }
        Ok(loaded)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_builtin_stamp(
        &mut self,
        id: &str,
        tags: &[&str],
        anchor: SpriteAnchor,
        tag: MaterialTag,
        description: &str,
        palette: &[(char, &str)],
        rows: &[&str],
    ) {
        let mut pal: Vec<(char, [u8; 4])> = vec![('.', [0, 0, 0, 0]), (' ', [0, 0, 0, 0])];
        for &(ch, hex) in palette {
            if let Some(rgba) = parse_hex_rgba_u8(hex) {
                pal.push((ch, rgba));
            }
        }
        let sprite = SpriteImage::from_char_grid(rows, &pal, tag);
        let _ = self.insert_sprite(SpriteEntry {
            id: id.to_string(),
            kind: "stamp".to_string(),
            tags: tags.iter().map(|s| (*s).to_string()).collect(),
            anchor,
            description: description.to_string(),
            source: "builtin".to_string(),
            sprite,
        });
    }

    fn populate_builtin_sprites(&mut self) {
        self.add_builtin_stamp(
            "pine_snow",
            &["nature", "winter", "tree", "christmas", "snow", "forest"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Foliage,
            "Snow-dusted alpine pine tree",
            &[
                ('s', "#e8f4ff"),
                ('l', "#2d8a4e"),
                ('g', "#14532d"),
                ('d', "#0b331b"),
                ('b', "#5c3317"),
            ],
            &[
                "....s....",
                "...sls...",
                "...ggg...",
                "..slgls..",
                "..ggggg..",
                ".slgggls.",
                ".ggggggg.",
                "slgggggls",
                "ggggdgggg",
                "...bbb...",
                "...bbb...",
            ],
        );

        self.add_builtin_stamp(
            "pine_dark",
            &["nature", "forest", "tree", "dark", "night"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Foliage,
            "Deep forest conifer tree",
            &[
                ('l', "#2f855a"),
                ('g', "#164e34"),
                ('d', "#0a291b"),
                ('b', "#4a2810"),
            ],
            &[
                "....l....",
                "...lgl...",
                "...gdg...",
                "..lgggl..",
                "..ggdgg..",
                ".lgggggl.",
                ".gggdggg.",
                "lgggggggl",
                "gggdgdggg",
                "...bbb...",
                "...bbb...",
            ],
        );

        self.add_builtin_stamp(
            "oak_autumn",
            &["nature", "autumn", "tree", "amber", "leaves"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Foliage,
            "Warm autumn deciduous tree",
            &[
                ('y', "#fbbf24"),
                ('o', "#ea580c"),
                ('r', "#9a3412"),
                ('b', "#5c2e14"),
            ],
            &[
                "...yyyyy...",
                "..yyoooyy..",
                ".yoooooooy.",
                "yooooroooyy",
                "rooorroooor",
                ".rrrooorrr.",
                "..rrrrrrr..",
                "....bbb....",
                "....bbb....",
                "...bbbbb...",
            ],
        );

        self.add_builtin_stamp(
            "cottage_cozy",
            &["building", "winter", "cozy", "house", "village", "christmas"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Solid,
            "Cozy snowy cottage with glowing windows & chimney smoke",
            &[
                ('w', "#e2e8f0"),
                ('s', "#f8fafc"),
                ('r', "#991b1b"),
                ('k', "#7f1d1d"),
                ('c', "#64748b"),
                ('b', "#7c4a24"),
                ('y', "#fde047"),
                ('d', "#451a03"),
            ],
            &[
                "..w.......cc.",
                "...w......cc.",
                "..sssssssssc.",
                ".ssrrrrrrrss.",
                "srrrrrrrrrrrs",
                ".bbbbbbbbbbb.",
                ".bbyybbbyybb.",
                ".bbyybbbyybb.",
                ".bbbbdddbbbb.",
                ".bbbbdddbbbb.",
            ],
        );

        self.add_builtin_stamp(
            "lantern_post",
            &["city", "street", "light", "lamp", "glow", "night", "rain"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Firefly,
            "Warm glowing iron street lantern post",
            &[
                ('m', "#334155"),
                ('g', "#fef08a"),
                ('o', "#f59e0b"),
            ],
            &[
                ".mmm.",
                ".ogo.",
                ".ggg.",
                "..m..",
                "..m..",
                "..m..",
                "..m..",
                "..m..",
                "..m..",
                ".mmm.",
            ],
        );

        self.add_builtin_stamp(
            "cyber_tower",
            &["cyberpunk", "city", "scifi", "building", "neon", "night"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Solid,
            "Cyberpunk skyscraper silhouette with cyan/magenta neon lights",
            &[
                ('a', "#f43f5e"),
                ('c', "#22d3ee"),
                ('d', "#1e293b"),
                ('k', "#0f172a"),
                ('y', "#fde047"),
            ],
            &[
                "....a.....",
                "....d.....",
                "...ddd....",
                "..ddddd...",
                ".dcccccd..",
                ".dkkkkdk..",
                ".dkykykd..",
                ".dkkkkdk..",
                "ddckkkccdd",
                "dkkkkkkkkd",
                "dkkykkykkd",
                "dkkkkkkkkd",
                "dckkcckkcd",
                "dkkkkkkkkd",
                "dkkkyykkkd",
                "dddddddddd",
            ],
        );

        self.add_builtin_stamp(
            "neon_sign",
            &["cyberpunk", "neon", "sign", "glow", "street"],
            SpriteAnchor::Center,
            MaterialTag::Firefly,
            "Glowing cyan/magenta cyberpunk street sign",
            &[
                ('m', "#ff2e93"),
                ('c', "#00f5d4"),
                ('d', "#1e1b4b"),
            ],
            &[
                "mmmmmmmmmm",
                "mddddddddm",
                "mdccddccdm",
                "mdcdccdcdm",
                "mddddddddm",
                "mmmmmmmmmm",
            ],
        );

        self.add_builtin_stamp(
            "campfire",
            &["camp", "fire", "glow", "night", "forest", "cozy"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Firefly,
            "Crackling pixel campfire on crossed logs",
            &[
                ('y', "#fef08a"),
                ('o', "#fb923c"),
                ('r', "#ef4444"),
                ('b', "#78350f"),
                ('d', "#451a03"),
            ],
            &[
                "....y....",
                "...yoy...",
                "..yooyy..",
                "..rooor..",
                ".rrooorr.",
                "..bbrbb..",
                ".bbdddbb.",
                "bd.....db",
            ],
        );

        self.add_builtin_stamp(
            "rocket_ship",
            &["space", "scifi", "rocket", "ship", "pixel"],
            SpriteAnchor::Center,
            MaterialTag::Solid,
            "Retro pixel starship with glowing thruster plume",
            &[
                ('r', "#ef4444"),
                ('w', "#f1f5f9"),
                ('s', "#94a3b8"),
                ('c', "#38bdf8"),
                ('y', "#fde047"),
                ('o', "#f97316"),
            ],
            &[
                "....r....",
                "...rrr...",
                "...www...",
                "..wwcww..",
                "..wwcww..",
                "..wwwww..",
                ".swwwwws.",
                "rswwwwwsr",
                "r.sssss.r",
                "...ooy...",
                "...oyo...",
                "....y....",
            ],
        );

        self.add_builtin_stamp(
            "sail_boat",
            &["ocean", "water", "lake", "boat", "summer"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Wood,
            "Wooden sailboat with bright canvas sails",
            &[
                ('w', "#f8fafc"),
                ('s', "#cbd5e1"),
                ('b', "#92400e"),
                ('d', "#5c2e14"),
                ('r', "#ef4444"),
            ],
            &[
                ".....r.....",
                "....ww.....",
                "...wwws....",
                "..wwwwss...",
                ".wwwwwsss..",
                ".....b.....",
                ".bbbbbbbbb.",
                "..ddddddd..",
            ],
        );

        self.add_builtin_stamp(
            "crystal_cyan",
            &["crystal", "magic", "glow", "cave", "fantasy"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Firefly,
            "Glowing cyan mana crystal cluster",
            &[
                ('h', "#ecfeff"),
                ('c', "#22d3ee"),
                ('b', "#0284c7"),
                ('d', "#0c4a6e"),
            ],
            &[
                "....h....",
                "...hch...",
                "...ccb...",
                ".h.ccb.h.",
                "hchbbbhcb",
                "ccbdddccb",
                "cbdddddbc",
                ".dddddd..",
            ],
        );

        self.add_builtin_stamp(
            "cloud_fluffy",
            &["sky", "cloud", "weather", "day"],
            SpriteAnchor::Center,
            MaterialTag::Sky,
            "Soft pixel cloud",
            &[
                ('w', "#f8fafc"),
                ('l', "#e2e8f0"),
                ('s', "#94a3b8"),
            ],
            &[
                "....wwww......",
                "..wwwwwwww....",
                ".wwwwwwlwww...",
                "lwwwwwllllwww.",
                "slllllllllllls",
                ".ssssssssssss.",
            ],
        );

        self.add_builtin_stamp(
            "mushroom_glow",
            &["forest", "magic", "glow", "fantasy", "nature"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Firefly,
            "Bioluminescent forest mushroom",
            &[
                ('c', "#67e8f9"),
                ('b', "#0ea5e9"),
                ('w', "#e0f2fe"),
                ('s', "#cbd5e1"),
            ],
            &[
                "..ccc..",
                ".cwcwc.",
                "bbwbbwb",
                "ccccccc",
                "..sss..",
                "..sss..",
            ],
        );

        self.add_builtin_stamp(
            "pixel_knight",
            &["rpg", "character", "knight", "hero", "pixel"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Solid,
            "Tiny 8-bit armored knight with plume",
            &[
                ('r', "#ef4444"),
                ('s', "#cbd5e1"),
                ('d', "#64748b"),
                ('b', "#334155"),
                ('g', "#fbbf24"),
            ],
            &[
                "...rr...",
                "..rrrr..",
                "..ssss..",
                "..sdds..",
                ".gsssss.",
                "s.ssss.s",
                "..sdds..",
                "..b..b..",
                ".bb..bb.",
            ],
        );

        self.add_builtin_stamp(
            "rock_moss",
            &["nature", "stone", "ground", "forest"],
            SpriteAnchor::BottomCenter,
            MaterialTag::Stone,
            "Moss-covered boulder",
            &[
                ('g', "#22c55e"),
                ('m', "#15803d"),
                ('l', "#64748b"),
                ('d', "#334155"),
            ],
            &[
                "..gggmm..",
                ".gglllmm.",
                "glllllldd",
                "dddddddd.",
            ],
        );

        self.add_builtin_stamp(
            "star_sparkle",
            &["sky", "magic", "glow", "christmas", "star"],
            SpriteAnchor::Center,
            MaterialTag::Firefly,
            "Bright 4-point pixel sparkle star",
            &[('w', "#ffffff"), ('y', "#fde047")],
            &[
                "...y...",
                "...w...",
                ".y.w.y.",
                "ywwwwwy",
                ".y.w.y.",
                "...w...",
                "...y...",
            ],
        );
    }

    fn populate_builtin_palettes(&mut self) {
        let mut add = |id: &str, tags: &[&str], desc: &str, c: [&str; 6]| {
            self.palettes.push(PalettePreset {
                id: id.to_string(),
                tags: tags.iter().map(|s| (*s).to_string()).collect(),
                description: desc.to_string(),
                sky_top: c[0].to_string(),
                sky_mid: c[1].to_string(),
                sky_horizon: c[2].to_string(),
                ground: c[3].to_string(),
                accent: c[4].to_string(),
                glow: c[5].to_string(),
            });
        };
        add(
            "cyberpunk_neon",
            &["cyberpunk", "night", "neon", "rain"],
            "Deep indigo night with cyan & hot-magenta neon highlights",
            ["#050614", "#121038", "#3b175c", "#0b1120", "#00f5d4", "#ff2e93"],
        );
        add(
            "winter_aurora",
            &["winter", "snow", "aurora", "night"],
            "Arctic midnight blue with emerald aurora and snow silver",
            ["#030816", "#0b1b36", "#163554", "#cfe6f8", "#38e89e", "#ffd86b"],
        );
        add(
            "warm_autumn",
            &["autumn", "sunset", "warm", "forest"],
            "Golden amber horizon with burnt sienna foliage",
            ["#1e1945", "#6a2e52", "#f57c2e", "#3a220b", "#fb923c", "#fde047"],
        );
        add(
            "synthwave_sunset",
            &["retro", "synthwave", "80s", "sunset"],
            "Purple-to-hot-pink sunset horizon with chrome cyan",
            ["#0c0620", "#4a1259", "#ff4d6d", "#130b29", "#ffbe0b", "#00f5d4"],
        );
        add(
            "moonlit_forest",
            &["forest", "moonlight", "magic", "night"],
            "Slate forest blues with emerald moss and amber fireflies",
            ["#040c18", "#0c2032", "#1b3a4b", "#0b2416", "#22c55e", "#ffb703"],
        );
        add(
            "pastel_dawn",
            &["pastel", "spring", "calm", "morning"],
            "Soft lavender zenith melting into peach dawn mist",
            ["#2d325a", "#6d5b97", "#f6b29a", "#264638", "#f4a261", "#fff1d0"],
        );
    }

    fn populate_builtin_templates(&mut self) {
        self.templates.push(SceneTemplate {
            id: "cozy_winter_village".into(),
            tags: vec!["winter".into(), "cozy".into(), "pixel".into(), "snow".into()],
            description: "Snowy night pond with aurora, cottages, pines, lamps, reflection & snow".into(),
            snippet: r##"pipeline color
scene_preset custom
render { width 160 height 90 fps 30 duration 6 loop true }
atmosphere { bloom_threshold 0.62 bloom_strength 0.90 haze_strength 0.14 }
layer sky { top "#030816" mid "#0c1e3c" horizon "#1e4068" stars 0.75 aurora 0.55 moon 0.80 0.18 }
layer ridge { y 0.58 amp 0.16 color "#0a1428" ridge_color "#3b6594" }
layer ground { y 0.62 color "#8faec9" rim_color "#e2f0ff" snow 0.9 }
layer sprite { asset pine_snow x 0.16 y 0.62 scale 1.3 anchor bottom_center }
layer sprite { asset cottage_cozy x 0.48 y 0.63 scale 1.4 anchor bottom_center glow 0.35 }
layer sprite { asset lantern_post x 0.33 y 0.63 scale 1.1 anchor bottom_center glow 0.95 }
layer sprite { asset pine_snow x 0.78 y 0.62 scale 1.5 anchor bottom_center }
layer water_mirror { y 0.64 tint "#0b2238" glint 0.55 sun_x 0.80 }
layer particles { kind snow count 110 speed 1.0 wind 0.35 color "#eef6ff" }
"##.into(),
        });

        self.templates.push(SceneTemplate {
            id: "cyberpunk_rain_alley".into(),
            tags: vec!["cyberpunk".into(), "neon".into(), "rain".into(), "city".into()],
            description: "Neon skyline reflected on wet rain-soaked pavement".into(),
            snippet: r##"pipeline color
scene_preset custom
render { width 160 height 90 fps 30 duration 4 loop true }
atmosphere { bloom_threshold 0.58 bloom_strength 1.05 haze_strength 0.16 }
layer sky { top "#050614" mid "#121038" horizon "#3b175c" stars 0.25 }
layer ridge { y 0.56 amp 0.12 color "#090b1a" ridge_color "#281b4b" }
layer sprite { asset cyber_tower x 0.22 y 0.64 scale 1.3 anchor bottom_center glow 0.6 }
layer sprite { asset cyber_tower x 0.72 y 0.64 scale 1.5 anchor bottom_center glow 0.6 flip_x true }
layer sprite { asset neon_sign x 0.48 y 0.42 scale 1.3 anchor center glow 1.2 }
layer sprite { asset lantern_post x 0.38 y 0.64 scale 1.1 anchor bottom_center glow 0.9 }
layer water_mirror { y 0.65 tint "#0c0a24" glint 0.8 sun_x 0.48 ripple_amp 0.015 }
layer particles { kind rain count 140 wind 0.45 speed 2.0 color "#7dd3fc" }
"##.into(),
        });

        self.templates.push(SceneTemplate {
            id: "neon_3d_monolith".into(),
            tags: vec!["3d".into(), "sdf".into(), "neon".into(), "orbit".into()],
            description: "Orbiting camera around glowing 3D SDF shapes over patterned floor".into(),
            snippet: r##"pipeline color
scene_preset custom
render { width 160 height 90 fps 30 duration 6 loop true max_steps 84 }
atmosphere { bloom_threshold 0.62 bloom_strength 0.95 haze_strength 0.12 }
camera { path orbit pos 0 2.1 5.2 target 0 0.9 0 fov 55 radius 4.6 }
light { dir 0.45 0.80 -0.35 fog_density 0.025 sky_top "#05091a" sky_horizon "#1d3158" fog_color "#0e1730" }
plane { y 0 color "#16243a" pattern grid roughness 0.22 }
sphere { pos -1.0 1.05 0 radius 0.75 color "#ff2e6e" roughness 0.18 }
box { pos 1.0 1.05 0 size 1.15 1.15 1.15 round 0.12 color "#00e5ff" emissive 0.1 1.1 1.45 }
"##.into(),
        });
    }
}

fn check_sprite_dims(id: &str, w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 || w > MAX_SPRITE_DIM || h > MAX_SPRITE_DIM {
        return Err(Error::Validation(format!(
            "sprite '{id}' size {w}x{h} exceeds safe ceiling {MAX_SPRITE_DIM}x{MAX_SPRITE_DIM}"
        )));
    }
    Ok(())
}

fn parse_tag_str(s: &str) -> Option<MaterialTag> {
    match s.to_ascii_lowercase().as_str() {
        "sky" => Some(MaterialTag::Sky),
        "foliage" => Some(MaterialTag::Foliage),
        "wood" => Some(MaterialTag::Wood),
        "grass" => Some(MaterialTag::Grass),
        "water" => Some(MaterialTag::Water),
        "foam" => Some(MaterialTag::Foam),
        "rain" => Some(MaterialTag::Rain),
        "snow" => Some(MaterialTag::Snow),
        "firefly" => Some(MaterialTag::Firefly),
        "stone" => Some(MaterialTag::Stone),
        "solid" => Some(MaterialTag::Solid),
        _ => None,
    }
}

fn parse_anchor_str(s: &str) -> Option<SpriteAnchor> {
    match s.to_ascii_lowercase().as_str() {
        "center" => Some(SpriteAnchor::Center),
        "bottom_center" | "bottom" => Some(SpriteAnchor::BottomCenter),
        "top_left" | "topleft" => Some(SpriteAnchor::TopLeft),
        _ => None,
    }
}

/// Parse a standalone `.stamp` text file (`tag`, `map <ch> <#hex|transparent>`, `row <pixels>`).
pub fn parse_stamp_text(src: &str, name: &str, tag_override: Option<MaterialTag>) -> Result<SpriteImage> {
    let mut tag = tag_override.unwrap_or(MaterialTag::Solid);
    let mut palette: Vec<(char, [u8; 4])> = vec![('.', [0, 0, 0, 0]), (' ', [0, 0, 0, 0])];
    let mut rows: Vec<String> = Vec::new();

    for (line_no, raw) in src.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let mut parts = trimmed.splitn(3, char::is_whitespace);
        let cmd = parts.next().unwrap_or("");
        match cmd {
            "tag" => {
                let val = parts.next().unwrap_or("").trim();
                tag = parse_tag_str(val).ok_or_else(|| {
                    Error::Validation(format!("stamp '{name}' line {}: invalid tag '{val}'", line_no + 1))
                })?;
            }
            "map" => {
                let k = parts.next().unwrap_or("").trim().trim_matches('"');
                let v = parts.next().unwrap_or("").trim().trim_matches('"');
                let mut chs = k.chars();
                let ch = chs.next().ok_or_else(|| {
                    Error::Validation(format!("stamp '{name}' line {}: empty key", line_no + 1))
                })?;
                if chs.next().is_some() {
                    return Err(Error::Validation(format!(
                        "stamp '{name}' line {}: map key must be 1 char",
                        line_no + 1
                    )));
                }
                let rgba = if matches!(v, "transparent" | "none" | "clear") {
                    [0, 0, 0, 0]
                } else {
                    parse_hex_rgba_u8(v).ok_or_else(|| {
                        Error::Validation(format!(
                            "stamp '{name}' line {}: invalid color '{v}'",
                            line_no + 1
                        ))
                    })?
                };
                if let Some(slot) = palette.iter_mut().find(|(c, _)| *c == ch) {
                    slot.1 = rgba;
                } else {
                    palette.push((ch, rgba));
                }
            }
            "row" => {
                let r = trimmed[3..].trim().trim_matches('"');
                if r.chars().count() > MAX_SPRITE_DIM as usize || rows.len() >= MAX_SPRITE_DIM as usize {
                    return Err(Error::Validation(format!(
                        "stamp '{name}' exceeds max sprite dimension {MAX_SPRITE_DIM}"
                    )));
                }
                rows.push(r.to_string());
            }
            other => {
                return Err(Error::Validation(format!(
                    "stamp '{name}' line {}: unknown directive '{other}'",
                    line_no + 1
                )));
            }
        }
    }

    if rows.is_empty() {
        return Err(Error::Validation(format!("stamp '{name}' has no rows")));
    }
    let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
    Ok(SpriteImage::from_char_grid(&refs, &palette, tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::{render_color_frame_with, ColorRenderScratch};

    #[test]
    fn builtin_asset_bank_renders_searchable_stamps_and_templates() {
        let bank = AssetBank::builtin();
        assert!(bank.sprites.len() >= 15);
        assert!(bank.palettes.len() >= 6);
        assert!(bank.templates.len() >= 3);

        let cyber = bank.search_sprites(None, Some("cyberpunk"), 10);
        assert!(cyber.iter().any(|e| e.id == "cyber_tower"));

        // Verify a built-in template parses cleanly and renders deterministically using the AssetBank.
        let tpl = bank.templates.iter().find(|t| t.id == "cozy_winter_village").unwrap();
        let spec = crate::dsl::parse_scene(&tpl.snippet).expect("parse template");
        let mut s1 = ColorRenderScratch::new(160, 90);
        let mut s4 = ColorRenderScratch::new(160, 90);
        render_color_frame_with(&spec, 7, 1, &mut s1, &|id| bank.get_sprite(id));
        render_color_frame_with(&spec, 7, 4, &mut s4, &|id| bank.get_sprite(id));
        assert_eq!(s1.frame.sha256_srgb_hex(), s4.frame.sha256_srgb_hex());
    }

    #[test]
    fn external_manifest_loads_png_and_stamp_and_blocks_traversal() {
        let tmp = std::env::temp_dir().join(format!(
            "nullcast_asset_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("sprites")).unwrap();

        fs::write(
            tmp.join("sprites/banner.stamp"),
            "tag solid\nmap r #ff0000\nmap y #fde047\nrow ryr\nrow rrr\n",
        )
        .unwrap();

        // Also create a real 4x4 RGBA PNG sprite inside the temp asset pack!
        let rgba = vec![
            0, 255, 255, 255, 0, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0,
            255, 0, 128, 255, 255, 0, 128, 255, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 0, 255, 255, 255, 0, 255,
            0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 0, 255, 255, 255, 0, 255,
        ];
        crate::png::write_rgba_png(&rgba, 4, 4, 1, &tmp.join("sprites/orb.png")).unwrap();

        fs::write(
            tmp.join("manifest.json"),
            r#"{"assets":[
                {"id":"ext_banner","kind":"stamp","tags":["flag"],"file":"sprites/banner.stamp"},
                {"id":"ext_orb","kind":"sprite","tags":["orb"],"file":"sprites/orb.png"}
            ]}"#,
        )
        .unwrap();

        let mut bank = AssetBank::builtin();
        let count = bank.load_manifest_dir(&tmp).expect("load external bank");
        assert_eq!(count, 2);
        assert_eq!(bank.get_sprite("ext_banner").unwrap().width, 3);
        assert_eq!(bank.get_sprite("ext_orb").unwrap().width, 4);

        // Traversal attempt must be rejected cleanly.
        fs::write(
            tmp.join("manifest.json"),
            r#"[{"id":"evil","file":"../outside.png"}]"#,
        )
        .unwrap();
        assert!(bank.load_manifest_dir(&tmp).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
