use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use std::f32::consts::TAU;

use crate::color::{parse_hex_rgba_u8, srgb_u8_to_linear, MaterialTag, Rgb, SpriteAnchor, SpriteImage};
use crate::dsl::validate_asset_ref;
use crate::ingest::load_netpbm_rgba;
use crate::json::{parse_json, JsonValue};
use crate::math::{hash2i, hash_to_unit_f32};
use crate::png::load_png_rgba;
use crate::{Error, Result};

pub const MAX_BANK_ASSETS: usize = 4096;
pub const MAX_SPRITE_DIM: u32 = 512;
pub const MAX_TEXTURE_DIM: u32 = 1024;

/// Tileable linear-sampled RGBA texture used for PBR triplanar mapping.
#[derive(Debug, Clone)]
pub struct PbrTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
}

impl PbrTexture {
    pub fn from_rgba(width: u32, height: u32, bytes: &[u8]) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        if width == 0 || height == 0 || bytes.len() != pixels.checked_mul(4)? {
            return None;
        }
        let mut rgba = Vec::with_capacity(pixels);
        let (chunks, _) = bytes.as_chunks::<4>();
        for &px in chunks {
            rgba.push(px);
        }
        Some(Self {
            width,
            height,
            rgba,
        })
    }

    #[inline]
    fn sample_bilinear_raw(&self, u: f32, v: f32) -> [f32; 4] {
        let w = self.width as i32;
        let h = self.height as i32;
        let fu = u.rem_euclid(1.0) * (w as f32) - 0.5;
        let fv = v.rem_euclid(1.0) * (h as f32) - 0.5;
        let x0 = fu.floor() as i32;
        let y0 = fv.floor() as i32;
        let tx = fu - (x0 as f32);
        let ty = fv - (y0 as f32);

        let sx0 = x0.rem_euclid(w) as usize;
        let sx1 = (x0 + 1).rem_euclid(w) as usize;
        let sy0 = y0.rem_euclid(h) as usize;
        let sy1 = (y0 + 1).rem_euclid(h) as usize;
        let stride = self.width as usize;

        let p00 = self.rgba[sy0 * stride + sx0];
        let p10 = self.rgba[sy0 * stride + sx1];
        let p01 = self.rgba[sy1 * stride + sx0];
        let p11 = self.rgba[sy1 * stride + sx1];

        let mut out = [0.0f32; 4];
        for c in 0..4 {
            let a = (p00[c] as f32) + ((p10[c] as f32) - (p00[c] as f32)) * tx;
            let b = (p01[c] as f32) + ((p11[c] as f32) - (p01[c] as f32)) * tx;
            out[c] = (a + (b - a) * ty) * (1.0 / 255.0);
        }
        out
    }

    /// Bilinear wrap sample decoded cleanly from sRGB into linear `Rgb`.
    #[inline]
    pub fn sample_albedo(&self, u: f32, v: f32) -> Rgb {
        let [r, g, b, _] = self.sample_bilinear_raw(u, v);
        Rgb::new(
            srgb_u8_to_linear((r * 255.0).clamp(0.0, 255.0) as u8),
            srgb_u8_to_linear((g * 255.0).clamp(0.0, 255.0) as u8),
            srgb_u8_to_linear((b * 255.0).clamp(0.0, 255.0) as u8),
        )
    }

    /// Bilinear tangent-space normal decoded from `[0, 255]` into normalized `[-1, 1]` vector.
    #[inline]
    pub fn sample_normal(&self, u: f32, v: f32) -> [f32; 3] {
        let [r, g, b, _] = self.sample_bilinear_raw(u, v);
        let nx = r * 2.0 - 1.0;
        let ny = g * 2.0 - 1.0;
        let nz = (b * 2.0 - 1.0).max(0.05);
        let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-5);
        [nx / len, ny / len, nz / len]
    }

    /// Bilinear roughness scalar clamped to `[0.04, 1.0]`.
    #[inline]
    pub fn sample_roughness(&self, u: f32, v: f32) -> f32 {
        let [r, g, b, _] = self.sample_bilinear_raw(u, v);
        ((r + g + b) * (1.0 / 3.0)).clamp(0.04, 1.0)
    }
}

/// Complete PBR material texture pack (`albedo`, optional tangent `normal`, optional `roughness`).
#[derive(Debug, Clone)]
pub struct PbrMaterialPack {
    pub id: String,
    pub tags: Vec<String>,
    pub description: String,
    pub source: String,
    pub uv_scale: f32,
    pub albedo: PbrTexture,
    pub normal: Option<PbrTexture>,
    pub roughness: Option<PbrTexture>,
}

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
    pub materials: Vec<PbrMaterialPack>,
    mat_index: HashMap<String, usize>,
    pub palettes: Vec<PalettePreset>,
    pub templates: Vec<SceneTemplate>,
    pub loaded_dirs: Vec<PathBuf>,
}

impl AssetBank {
    pub fn builtin() -> Self {
        let mut bank = Self::default();
        bank.populate_builtin_sprites();
        bank.populate_builtin_materials();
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

    pub fn insert_material(&mut self, pack: PbrMaterialPack) -> Result<()> {
        if self.materials.len() >= MAX_BANK_ASSETS {
            return Err(Error::Validation(format!(
                "material bank exceeds cap {MAX_BANK_ASSETS}"
            )));
        }
        if let Some(&idx) = self.mat_index.get(&pack.id) {
            self.materials[idx] = pack;
        } else {
            let idx = self.materials.len();
            self.mat_index.insert(pack.id.clone(), idx);
            self.materials.push(pack);
        }
        Ok(())
    }

    pub fn get_material(&self, id: &str) -> Option<&PbrMaterialPack> {
        self.mat_index.get(id).map(|&idx| &self.materials[idx])
    }

    pub fn search_materials(
        &self,
        query: Option<&str>,
        tag: Option<&str>,
        limit: usize,
    ) -> Vec<&PbrMaterialPack> {
        let q = query.unwrap_or("").trim().to_ascii_lowercase();
        let t = tag.unwrap_or("").trim().to_ascii_lowercase();
        self.materials
            .iter()
            .filter(|m| {
                let tag_ok = t.is_empty()
                    || m.tags.iter().any(|mt| mt.to_ascii_lowercase().contains(&t));
                let q_ok = q.is_empty()
                    || m.id.to_ascii_lowercase().contains(&q)
                    || m.description.to_ascii_lowercase().contains(&q)
                    || m.tags.iter().any(|mt| mt.to_ascii_lowercase().contains(&q));
                tag_ok && q_ok
            })
            .take(limit.max(1))
            .collect()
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

        if let Some(mat_items) = root_json.get("materials").and_then(|v| v.as_array()) {
            for (i, item) in mat_items.iter().enumerate() {
                let id = item
                    .get_str("id")
                    .ok_or_else(|| Error::Validation(format!("material #{i} missing 'id'")))?
                    .to_string();
                validate_asset_ref(&id)?;
                let albedo_rel = item
                    .get_str("albedo")
                    .ok_or_else(|| Error::Validation(format!("material '{id}' missing 'albedo'")))?;
                let albedo = load_sandboxed_png_tex(&canon_root, &id, albedo_rel)?;
                let normal = if let Some(n_rel) = item.get_str("normal") {
                    Some(load_sandboxed_png_tex(&canon_root, &id, n_rel)?)
                } else {
                    None
                };
                let roughness = if let Some(r_rel) = item.get_str("roughness") {
                    Some(load_sandboxed_png_tex(&canon_root, &id, r_rel)?)
                } else {
                    None
                };
                let uv_scale = item
                    .get("uv_scale")
                    .and_then(|v| v.as_f64())
                    .map(|v| (v as f32).clamp(0.05, 64.0))
                    .unwrap_or(1.0);
                let description = item
                    .get_str("description")
                    .unwrap_or("External PBR material pack")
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
                let source = item.get_str("albedo").unwrap_or("").to_string();
                self.insert_material(PbrMaterialPack {
                    id,
                    tags,
                    description,
                    source,
                    uv_scale,
                    albedo,
                    normal,
                    roughness,
                })?;
                loaded += 1;
            }
        }

        if !self.loaded_dirs.contains(&canon_root) {
            self.loaded_dirs.push(canon_root);
        }
        Ok(loaded)
    }

    fn populate_builtin_materials(&mut self) {
        self.add_builtin_material(
            "concrete_rough",
            &["concrete", "stone", "architecture", "wall", "pbr"],
            "Weathered poured concrete with aggregate pores and normal pits",
            0.55,
            MatKind::Concrete,
        );
        self.add_builtin_material(
            "wood_oak",
            &["wood", "plank", "floor", "timber", "pbr"],
            "Warm planked oak wood boards with bevel seams and wood grain",
            0.65,
            MatKind::WoodOak,
        );
        self.add_builtin_material(
            "cobble_wet",
            &["cobble", "street", "stone", "road", "pbr"],
            "Dark granite cobblestones with recessed mortar joints",
            0.85,
            MatKind::Cobble,
        );
        self.add_builtin_material(
            "marble_veined",
            &["marble", "stone", "luxury", "floor", "pbr"],
            "Polished cream Carrara marble with slate mineral veins",
            0.45,
            MatKind::Marble,
        );
        self.add_builtin_material(
            "brick_aged",
            &["brick", "wall", "alley", "architecture", "pbr"],
            "Running-bond burnt brick masonry with pale mortar relief",
            0.75,
            MatKind::Brick,
        );
    }

    fn add_builtin_material(
        &mut self,
        id: &str,
        tags: &[&str],
        description: &str,
        uv_scale: f32,
        kind: MatKind,
    ) {
        const N: usize = 128;
        let mut hmap = vec![0.0f32; N * N];
        let mut alb_bytes = vec![0u8; N * N * 4];
        let mut rgh_bytes = vec![0u8; N * N * 4];
        let mut nrm_bytes = vec![0u8; N * N * 4];

        for y in 0..N {
            let v = (y as f32) / (N as f32);
            for x in 0..N {
                let u = (x as f32) / (N as f32);
                let n1 = tile_noise(u, v, 4, 101);
                let n2 = tile_noise(u, v, 8, 307);
                let n3 = tile_noise(u, v, 16, 709);
                let n4 = tile_noise(u, v, 32, 907);
                let fbm = 0.40 * n1 + 0.30 * n2 + 0.20 * n3 + 0.10 * n4;

                let (col, hval, rough) = match kind {
                    MatKind::Concrete => {
                        let base = 0.56 + 0.11 * fbm;
                        let spec_grain = 0.04 * (n4 - 0.5);
                        (
                            [base + spec_grain, base + spec_grain, (base + spec_grain) * 0.96],
                            0.4 * n2 + 0.4 * n3 + 0.2 * n4,
                            0.68 + 0.16 * (1.0 - fbm),
                        )
                    }
                    MatKind::WoodOak => {
                        let plank = (v * 4.0).floor();
                        let pv = (v * 4.0).fract();
                        let seam = if pv < 0.035 || pv > 0.965 { 0.18 } else { 1.0 };
                        let grain = ((v * 24.0 + n1 * 4.0 + plank * 1.7).sin() * 0.5 + 0.5) * 0.65
                            + 0.35 * n3;
                        let shade = (0.76 + 0.28 * hash_to_unit_f32(hash2i(plank as i32, 3, 91))) * seam;
                        (
                            [(0.48 + 0.20 * grain) * shade, (0.30 + 0.14 * grain) * shade, (0.16 + 0.08 * grain) * shade],
                            grain * 0.35 * seam,
                            0.38 + 0.24 * (1.0 - grain) + 0.45 * (1.0 - seam),
                        )
                    }
                    MatKind::Cobble => {
                        let gx = u * 6.0;
                        let gy = v * 6.0;
                        let row = gy.floor() as i32;
                        let off = if (row & 1) == 0 { 0.0 } else { 0.5 };
                        let fx = (gx + off).fract() - 0.5;
                        let fy = gy.fract() - 0.5;
                        // Smooth rounded squircle cobble pillow (zero sharp diagonal ridges!)
                        let d_rad = (fx * fx * 1.15 + fy * fy * 1.15).sqrt();
                        let t = ((0.46 - d_rad) / 0.28).clamp(0.0, 1.0);
                        let smooth = t * t * (3.0 - 2.0 * t);
                        let stone_h = smooth * (0.82 + 0.18 * n3);
                        let cell_x = (gx + off).floor().rem_euclid(6.0) as i32;
                        let tone = 0.20 + 0.12 * hash_to_unit_f32(hash2i(cell_x, row.rem_euclid(6), 55)) + 0.08 * n4;
                        let mortar = 0.11 + 0.04 * n3;
                        let c = mortar + (tone - mortar) * smooth;
                        ([c * 0.94, c * 0.97, c * 1.06], stone_h * 0.55, 0.85 - 0.46 * smooth)
                    }
                    MatKind::Marble => {
                        let warp = fbm * 4.5;
                        let vein = ((u * 2.0 + v * 3.0 + warp).sin().abs()).powf(0.35);
                        let base = 0.62 + 0.30 * vein;
                        ([base * 0.98, base * 0.96, base * 0.91], vein * 0.25, 0.10 + 0.22 * (1.0 - vein))
                    }
                    MatKind::Brick => {
                        let gy = v * 8.0;
                        let row = gy.floor() as i32;
                        let off = if (row & 1) == 0 { 0.0 } else { 0.5 };
                        let gx = u * 4.0 + off;
                        let fx = gx.fract();
                        let fy = gy.fract();
                        let in_brick = fx > 0.07 && fx < 0.93 && fy > 0.12 && fy < 0.88;
                        let j = hash_to_unit_f32(hash2i((gx.floor() as i32).rem_euclid(4), row.rem_euclid(8), 77));
                        let col = if in_brick {
                            [0.44 + 0.14 * j + 0.08 * n2, 0.16 + 0.07 * n2, 0.11 + 0.05 * n3]
                        } else {
                            [0.54 + 0.10 * n3, 0.52 + 0.10 * n3, 0.49 + 0.10 * n3]
                        };
                        let h = if in_brick { 0.65 + 0.30 * n2 } else { 0.15 + 0.10 * n3 };
                        (col, h, if in_brick { 0.68 + 0.18 * n3 } else { 0.92 })
                    }
                };

                let i = y * N + x;
                hmap[i] = hval;
                let off = i * 4;
                alb_bytes[off] = (col[0].clamp(0.0, 1.0) * 255.0) as u8;
                alb_bytes[off + 1] = (col[1].clamp(0.0, 1.0) * 255.0) as u8;
                alb_bytes[off + 2] = (col[2].clamp(0.0, 1.0) * 255.0) as u8;
                alb_bytes[off + 3] = 255;

                let rv = (rough.clamp(0.04, 1.0) * 255.0) as u8;
                rgh_bytes[off] = rv;
                rgh_bytes[off + 1] = rv;
                rgh_bytes[off + 2] = rv;
                rgh_bytes[off + 3] = 255;
            }
        }

        // Convert heightfield into crisp periodic tangent-space normals.
        for y in 0..N {
            let ym = (y + N - 1) % N;
            let yp = (y + 1) % N;
            for x in 0..N {
                let xm = (x + N - 1) % N;
                let xp = (x + 1) % N;
                let dx = (hmap[y * N + xp] - hmap[y * N + xm]) * 2.2;
                let dy = (hmap[yp * N + x] - hmap[ym * N + x]) * 2.2;
                let nx = -dx;
                let ny = -dy;
                let nz = 1.0f32;
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                let off = (y * N + x) * 4;
                nrm_bytes[off] = (((nx / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                nrm_bytes[off + 1] = (((ny / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                nrm_bytes[off + 2] = (((nz / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
                nrm_bytes[off + 3] = 255;
            }
        }

        let _ = self.insert_material(PbrMaterialPack {
            id: id.to_string(),
            tags: tags.iter().map(|s| (*s).to_string()).collect(),
            description: description.to_string(),
            source: "builtin".to_string(),
            uv_scale,
            albedo: PbrTexture::from_rgba(N as u32, N as u32, &alb_bytes).expect("tex"),
            normal: PbrTexture::from_rgba(N as u32, N as u32, &nrm_bytes),
            roughness: PbrTexture::from_rgba(N as u32, N as u32, &rgh_bytes),
        });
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

fn load_sandboxed_png_tex(canon_root: &Path, id: &str, rel_file: &str) -> Result<PbrTexture> {
    validate_asset_ref(rel_file)?;
    let candidate = canon_root.join(rel_file);
    let canon_file = fs::canonicalize(&candidate).map_err(|e| {
        Error::Validation(format!(
            "material '{id}' file '{}' invalid: {e}",
            candidate.display()
        ))
    })?;
    if !canon_file.starts_with(canon_root) {
        return Err(Error::Validation(format!(
            "material '{id}' escapes asset directory sandbox"
        )));
    }
    let (w, h, rgba) = load_png_rgba(&canon_file)?;
    if w == 0 || h == 0 || w > MAX_TEXTURE_DIM || h > MAX_TEXTURE_DIM {
        return Err(Error::Validation(format!(
            "material '{id}' texture {w}x{h} exceeds ceiling {MAX_TEXTURE_DIM}x{MAX_TEXTURE_DIM}"
        )));
    }
    PbrTexture::from_rgba(w, h, &rgba)
        .ok_or_else(|| Error::Validation(format!("invalid RGBA texture layout in '{id}'")))
}

#[derive(Clone, Copy)]
enum MatKind {
    Concrete,
    WoodOak,
    Cobble,
    Marble,
    Brick,
}

#[inline]
fn tile_noise(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let fx = u.rem_euclid(1.0) * (period as f32);
    let fy = v.rem_euclid(1.0) * (period as f32);
    let ix = fx.floor() as i32;
    let iy = fy.floor() as i32;
    let ux = fx - (ix as f32);
    let uy = fy - (iy as f32);
    let sx = ux * ux * (3.0 - 2.0 * ux);
    let sy = uy * uy * (3.0 - 2.0 * uy);
    let _ = TAU;
    let ix0 = ix.rem_euclid(period);
    let ix1 = (ix + 1).rem_euclid(period);
    let iy0 = iy.rem_euclid(period);
    let iy1 = (iy + 1).rem_euclid(period);
    let v00 = hash_to_unit_f32(hash2i(ix0, iy0, seed));
    let v10 = hash_to_unit_f32(hash2i(ix1, iy0, seed));
    let v01 = hash_to_unit_f32(hash2i(ix0, iy1, seed));
    let v11 = hash_to_unit_f32(hash2i(ix1, iy1, seed));
    let a = v00 + (v10 - v00) * sx;
    let b = v01 + (v11 - v01) * sx;
    a + (b - a) * sy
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

    #[test]
    fn pbr_materials_load_wrap_sample_and_block_traversal() {
        let bank = AssetBank::builtin();
        assert!(bank.materials.len() >= 5);
        let brick = bank.get_material("brick_aged").expect("builtin brick");
        let s0 = brick.albedo.sample_albedo(0.25, 0.25);
        let s1 = brick.albedo.sample_albedo(1.25, -0.75);
        assert!((s0.r - s1.r).abs() < 1e-5 && (s0.g - s1.g).abs() < 1e-5);

        let tmp = std::env::temp_dir().join(format!(
            "nullcast_pbr_mat_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("tex")).unwrap();

        let rgba_a = vec![
            180, 90, 60, 255, 200, 110, 70, 255, 190, 95, 65, 255, 175, 85, 55, 255,
        ];
        let rgba_n = [128u8, 128, 255, 255].repeat(4);
        let rgba_r = [96u8, 96, 96, 255].repeat(4);
        crate::png::write_rgba_png(&rgba_a, 2, 2, 1, &tmp.join("tex/col.png")).unwrap();
        crate::png::write_rgba_png(&rgba_n, 2, 2, 1, &tmp.join("tex/nrm.png")).unwrap();
        crate::png::write_rgba_png(&rgba_r, 2, 2, 1, &tmp.join("tex/rgh.png")).unwrap();

        fs::write(
            tmp.join("manifest.json"),
            r#"{"assets":[], "materials":[
                {"id":"ext_stone","albedo":"tex/col.png","normal":"tex/nrm.png","roughness":"tex/rgh.png","uv_scale":1.5,"tags":["stone"]}
            ]}"#,
        )
        .unwrap();

        let mut loaded_bank = AssetBank::builtin();
        loaded_bank.load_manifest_dir(&tmp).expect("load pbr material");
        let ext = loaded_bank.get_material("ext_stone").expect("ext_stone");
        assert!((ext.uv_scale - 1.5).abs() < 1e-5);
        assert!(ext.normal.is_some() && ext.roughness.is_some());

        // Material path traversal must be blocked cleanly.
        fs::write(
            tmp.join("manifest.json"),
            r#"{"assets":[], "materials":[{"id":"bad","albedo":"../secret.png"}]}"#,
        )
        .unwrap();
        assert!(loaded_bank.load_manifest_dir(&tmp).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }
}
