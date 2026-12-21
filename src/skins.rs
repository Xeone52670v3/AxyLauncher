#![allow(dead_code)]
use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};
use std::path::{Path, PathBuf};

// ============================================================================
// DYNAMIC MATERIAL DESIGN 3 COLOR PALETTE GENERATOR (CUSTOM ACCENT COLOR)
// ============================================================================

#[derive(Debug, Clone, Copy)]
pub struct DynamicM3Palette {
    pub dark_bg: Color,
    pub dark_surface_low: Color,
    pub dark_surface: Color,
    pub dark_surface_high: Color,
    pub dark_surface_highest: Color,
    pub dark_primary: Color,
    pub dark_on_primary: Color,
    pub dark_primary_container: Color,
    pub dark_on_primary_container: Color,
    pub dark_secondary_container: Color,
    pub dark_on_secondary_container: Color,
    pub dark_outline_variant: Color,

    pub light_bg: Color,
    pub light_surface_low: Color,
    pub light_surface: Color,
    pub light_surface_high: Color,
    pub light_surface_highest: Color,
    pub light_primary: Color,
    pub light_primary_container: Color,
    pub light_on_primary_container: Color,
    pub light_secondary_container: Color,
    pub light_outline_variant: Color,
}

pub fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        let r = u8::from_str_radix(&clean[0..2], 16).ok()?;
        let g = u8::from_str_radix(&clean[2..4], 16).ok()?;
        let b = u8::from_str_radix(&clean[4..6], 16).ok()?;
        Some((r, g, b))
    } else if clean.len() == 3 {
        let r = u8::from_str_radix(&clean[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&clean[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&clean[2..3], 16).ok()? * 17;
        Some((r, g, b))
    } else {
        None
    }
}

pub fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{:02X}{:02X}{:02X}", r, g, b)
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) * 0.5;
    if (max - min).abs() < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() < 1e-6 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < 1e-6 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

fn hsl_to_color(h: f32, s: f32, l: f32) -> Color {
    let h = h.rem_euclid(1.0);
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let (r, g, b) = if s < 1e-6 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        let hue2rgb = |mut t: f32| -> f32 {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                return p + (q - p) * 6.0 * t;
            }
            if t < 0.5 {
                return q;
            }
            if t < 2.0 / 3.0 {
                return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
            }
            p
        };
        (
            hue2rgb(h + 1.0 / 3.0),
            hue2rgb(h),
            hue2rgb(h - 1.0 / 3.0),
        )
    };
    Color::from_rgb_u8(
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

/// Generate a complete harmonious Material Design 3 Dark + Light palette from any hex color!
pub fn generate_m3_palette_from_hex(hex: &str) -> DynamicM3Palette {
    let (r, g, b) = parse_hex_rgb(hex).unwrap_or((139, 124, 246));
    let (h, s, _l) = rgb_to_hsl(r, g, b);
    let sat_surf = (s * 0.28).min(0.22);
    let sat_prim = if s < 0.08 { 0.05 } else { s.clamp(0.35, 0.88) };

    DynamicM3Palette {
        dark_bg: hsl_to_color(h, sat_surf, 0.065),
        dark_surface_low: hsl_to_color(h, sat_surf, 0.098),
        dark_surface: hsl_to_color(h, sat_surf, 0.128),
        dark_surface_high: hsl_to_color(h, sat_surf * 1.1, 0.175),
        dark_surface_highest: hsl_to_color(h, sat_surf * 1.15, 0.225),
        dark_primary: hsl_to_color(h, sat_prim, 0.78),
        dark_on_primary: hsl_to_color(h, (sat_prim * 0.9).min(0.85), 0.16),
        dark_primary_container: hsl_to_color(h, (sat_prim * 0.72).min(0.75), 0.30),
        dark_on_primary_container: hsl_to_color(h, (sat_prim * 0.9).min(0.95), 0.91),
        dark_secondary_container: hsl_to_color(h, (sat_surf * 1.35).min(0.32), 0.27),
        dark_on_secondary_container: hsl_to_color(h, sat_surf * 1.4, 0.89),
        dark_outline_variant: hsl_to_color(h, sat_surf * 1.1, 0.24),

        light_bg: hsl_to_color(h, sat_surf * 0.8, 0.965),
        light_surface_low: hsl_to_color(h, sat_surf * 0.95, 0.935),
        light_surface: Color::from_rgb_u8(255, 255, 255),
        light_surface_high: hsl_to_color(h, sat_surf * 1.05, 0.895),
        light_surface_highest: hsl_to_color(h, sat_surf * 1.1, 0.855),
        light_primary: hsl_to_color(h, sat_prim, 0.41),
        light_primary_container: hsl_to_color(h, (sat_prim * 0.85).min(0.90), 0.88),
        light_on_primary_container: hsl_to_color(h, sat_prim, 0.14),
        light_secondary_container: hsl_to_color(h, sat_surf * 1.25, 0.88),
        light_outline_variant: hsl_to_color(h, sat_surf, 0.80),
    }
}

// ============================================================================
// MINECRAFT SERVICES SKIN & CAPE API (MICROSOFT ACCOUNTS)
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct McProfileSkin {
    pub id: String,
    pub state: String,
    pub url: String,
    #[serde(default)]
    pub variant: String, // "CLASSIC" or "SLIM"
}

#[derive(Debug, Clone, Deserialize)]
pub struct McProfileCape {
    pub id: String,
    pub state: String,
    pub url: String,
    #[serde(default)]
    pub alias: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct McSkinCapeProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub skins: Vec<McProfileSkin>,
    #[serde(default)]
    pub capes: Vec<McProfileCape>,
}

pub async fn fetch_mc_profile_skins_capes(
    http: &reqwest::Client,
    access_token: &str,
) -> Result<McSkinCapeProfile> {
    let resp = http
        .get("https://api.minecraftservices.com/minecraft/profile")
        .bearer_auth(access_token)
        .send()
        .await
        .context("Ошибка подключения к Minecraft Services")?;
    if !resp.status().is_success() {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "Не удалось получить профиль скинов/плащей (HTTP {}): {}",
            code,
            body
        ));
    }
    resp.json::<McSkinCapeProfile>()
        .await
        .context("Ошибка разбора ответа профиля Minecraft")
}

/// Upload a PNG skin to Microsoft/Mojang account (`POST /minecraft/profile/skins`, raw multipart/form-data)
pub async fn upload_mc_skin(
    http: &reqwest::Client,
    access_token: &str,
    slim: bool,
    png_bytes: &[u8],
) -> Result<()> {
    let variant = if slim { "slim" } else { "classic" };
    let boundary = "----AxyLauncherSkinUploadBoundary7MA4YWxkTrZu0gW";
    let mut body: Vec<u8> = Vec::with_capacity(png_bytes.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(png_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let resp = http
        .post("https://api.minecraftservices.com/minecraft/profile/skins")
        .bearer_auth(access_token)
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .context("Ошибка отправки скина в Minecraft Services")?;

    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Ошибка загрузки скина (HTTP {}): {}", code, txt));
    }
    Ok(())
}

/// Reset active skin back to default Steve/Alex (`DELETE /minecraft/profile/skins/active`)
pub async fn reset_mc_skin(http: &reqwest::Client, access_token: &str) -> Result<()> {
    let resp = http
        .delete("https://api.minecraftservices.com/minecraft/profile/skins/active")
        .bearer_auth(access_token)
        .send()
        .await
        .context("Ошибка сброса скина")?;
    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Не удалось сбросить скин (HTTP {}): {}", code, txt));
    }
    Ok(())
}

/// Equip or hide a cape (`PUT` or `DELETE /minecraft/profile/capes/active`)
pub async fn set_mc_cape(
    http: &reqwest::Client,
    access_token: &str,
    cape_id: Option<&str>,
) -> Result<()> {
    let resp = match cape_id {
        Some(id) if !id.is_empty() => http
            .put("https://api.minecraftservices.com/minecraft/profile/capes/active")
            .bearer_auth(access_token)
            .json(&serde_json::json!({ "capeId": id }))
            .send()
            .await
            .context("Ошибка установки плаща")?,
        _ => http
            .delete("https://api.minecraftservices.com/minecraft/profile/capes/active")
            .bearer_auth(access_token)
            .send()
            .await
            .context("Ошибка скрытия плаща")?,
    };
    if !resp.status().is_success() {
        let code = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "Не удалось обновить плащ (HTTP {}): {}",
            code,
            txt
        ));
    }
    Ok(())
}

/// Import skin PNG from a direct URL into `skins/`
pub async fn import_skin_from_url(
    http: &reqwest::Client,
    url: &str,
    skins_dir: &Path,
    preferred_name: Option<&str>,
) -> Result<PathBuf> {
    tokio::fs::create_dir_all(skins_dir).await?;
    let bytes = http
        .get(url.trim())
        .send()
        .await
        .context("Не удалось скачать скин по URL")?
        .error_for_status()?
        .bytes()
        .await?;
    if bytes.len() < 8 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(anyhow!("Файл по ссылке не является корректным PNG-изображением"));
    }
    let raw_name = preferred_name.unwrap_or_else(|| {
        url.trim()
            .rsplit('/')
            .next()
            .and_then(|s| s.split('?').next())
            .unwrap_or("imported_skin")
    });
    let stem = raw_name.trim_end_matches(".png");
    let safe: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let fname = if safe.is_empty() {
        "imported_skin.png".to_string()
    } else {
        format!("{}.png", safe)
    };
    let dest = skins_dir.join(fname);
    tokio::fs::write(&dest, &bytes).await?;
    Ok(dest)
}

/// Import skin PNG by Minecraft username via Mojang Profile + SessionServer API
pub async fn import_skin_from_username(
    http: &reqwest::Client,
    username: &str,
    skins_dir: &Path,
) -> Result<PathBuf> {
    let clean = username.trim();
    if clean.is_empty() {
        return Err(anyhow!("Введите никнейм игрока"));
    }
    let prof_url = format!(
        "https://api.mojang.com/users/profiles/minecraft/{}",
        clean
    );
    let prof_resp = http
        .get(&prof_url)
        .send()
        .await
        .context("Ошибка запроса к Mojang API")?;
    if !prof_resp.status().is_success() {
        return Err(anyhow!("Игрок «{}» не найден в Mojang", clean));
    }
    let prof_json: serde_json::Value = prof_resp.json().await?;
    let uuid = prof_json["id"]
        .as_str()
        .ok_or_else(|| anyhow!("Mojang не вернул UUID игрока"))?;

    let sess_url = format!(
        "https://sessionserver.mojang.com/session/minecraft/profile/{}",
        uuid
    );
    let sess_json: serde_json::Value = http
        .get(&sess_url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let val_b64 = sess_json["properties"]
        .as_array()
        .and_then(|arr| arr.iter().find(|p| p["name"].as_str() == Some("textures")))
        .and_then(|p| p["value"].as_str())
        .ok_or_else(|| anyhow!("У игрока «{}» не найдены текстуры скина", clean))?;

    let decoded = base64_decode(val_b64).ok_or_else(|| anyhow!("Ошибка декодирования текстур"))?;
    let tex_json: serde_json::Value = serde_json::from_slice(&decoded)?;
    let skin_url = tex_json["textures"]["SKIN"]["url"]
        .as_str()
        .ok_or_else(|| anyhow!("У игрока «{}» установлен стандартный скин без URL", clean))?;

    import_skin_from_url(http, skin_url, skins_dir, Some(clean)).await
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut val = 0u32;
    let mut bits = 0i32;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        val = (val << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((val >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

// ============================================================================
// PURE-RUST NEAREST-NEIGHBOR SKIN & CAPE/ELYTRA 2D COMPOSITOR (SLINT IMAGE)
// ============================================================================

fn blit_rect(
    src: &SharedPixelBuffer<Rgba8Pixel>,
    dst: &mut SharedPixelBuffer<Rgba8Pixel>,
    sx: u32,
    sy: u32,
    sw: u32,
    sh: u32,
    dx: u32,
    dy: u32,
    flip_x: bool,
    scale: u32,
    alpha_blend: bool,
) {
    let src_w = src.width();
    let src_h = src.height();
    let dst_w = dst.width();
    let dst_h = dst.height();
    let src_px = src.as_slice();
    let dst_px = dst.make_mut_slice();

    for y in 0..sh {
        let py = sy + y;
        if py >= src_h {
            continue;
        }
        for x in 0..sw {
            let px = sx + if flip_x { sw - 1 - x } else { x };
            if px >= src_w {
                continue;
            }
            let sp = src_px[(py * src_w + px) as usize];
            if sp.a == 0 {
                continue;
            }
            for sy_s in 0..scale {
                let oy = (dy + y) * scale + sy_s;
                if oy >= dst_h {
                    continue;
                }
                for sx_s in 0..scale {
                    let ox = (dx + x) * scale + sx_s;
                    if ox >= dst_w {
                        continue;
                    }
                    let idx = (oy * dst_w + ox) as usize;
                    if !alpha_blend || sp.a == 255 {
                        dst_px[idx] = sp;
                    } else {
                        let dp = dst_px[idx];
                        let a = sp.a as u32;
                        let inv = 255 - a;
                        dst_px[idx] = Rgba8Pixel::new(
                            ((sp.r as u32 * a + dp.r as u32 * inv) / 255) as u8,
                            ((sp.g as u32 * a + dp.g as u32 * inv) / 255) as u8,
                            ((sp.b as u32 * a + dp.b as u32 * inv) / 255) as u8,
                            (a + (dp.a as u32 * inv) / 255).min(255) as u8,
                        );
                    }
                }
            }
        }
    }
}

/// Render crisp Front + Back 2D Minecraft skin preview directly from a 64x64 or 64x32 PNG!
pub fn render_skin_front_back(png_path: &Path, slim: bool, scale: u32) -> Option<Image> {
    let raw_img = Image::load_from_path(png_path).ok()?;
    let src = raw_img.to_rgba8()?;
    let modern = src.height() >= 64;
    let arm_w = if slim && modern { 3 } else { 4 };
    let arm_x_l = 4 - arm_w; // right-align left side of front view against torso

    // Canvas: 16px front + 4px gap + 16px back = 36 x 32 logical pixels
    let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(36 * scale, 32 * scale);

    // === FRONT (x offset = 0) ===
    // Head + Hat
    blit_rect(&src, &mut dst, 8, 8, 8, 8, 4, 0, false, scale, false);
    blit_rect(&src, &mut dst, 40, 8, 8, 8, 4, 0, false, scale, true);
    // Torso + Jacket
    blit_rect(&src, &mut dst, 20, 20, 8, 12, 4, 8, false, scale, false);
    if modern {
        blit_rect(&src, &mut dst, 20, 36, 8, 12, 4, 8, false, scale, true);
    }
    // Right Arm (viewer's left) + Sleeve
    blit_rect(&src, &mut dst, 44, 20, arm_w, 12, arm_x_l, 8, false, scale, false);
    if modern {
        blit_rect(&src, &mut dst, 44, 36, arm_w, 12, arm_x_l, 8, false, scale, true);
    }
    // Left Arm (viewer's right) + Sleeve
    if modern {
        blit_rect(&src, &mut dst, 36, 52, arm_w, 12, 12, 8, false, scale, false);
        blit_rect(&src, &mut dst, 52, 52, arm_w, 12, 12, 8, false, scale, true);
    } else {
        blit_rect(&src, &mut dst, 44, 20, 4, 12, 12, 8, true, scale, false);
    }
    // Right Leg (viewer's left) + Pant
    blit_rect(&src, &mut dst, 4, 20, 4, 12, 4, 20, false, scale, false);
    if modern {
        blit_rect(&src, &mut dst, 4, 36, 4, 12, 4, 20, false, scale, true);
    }
    // Left Leg (viewer's right) + Pant
    if modern {
        blit_rect(&src, &mut dst, 20, 52, 4, 12, 8, 20, false, scale, false);
        blit_rect(&src, &mut dst, 4, 52, 4, 12, 8, 20, false, scale, true);
    } else {
        blit_rect(&src, &mut dst, 4, 20, 4, 12, 8, 20, true, scale, false);
    }

    // === BACK (x offset = 20) ===
    let bx = 20;
    // Head back + Hat back
    blit_rect(&src, &mut dst, 24, 8, 8, 8, bx + 4, 0, false, scale, false);
    blit_rect(&src, &mut dst, 56, 8, 8, 8, bx + 4, 0, false, scale, true);
    // Torso back + Jacket back
    blit_rect(&src, &mut dst, 32, 20, 8, 12, bx + 4, 8, false, scale, false);
    if modern {
        blit_rect(&src, &mut dst, 32, 36, 8, 12, bx + 4, 8, false, scale, true);
    }
    // Left Arm back (viewer's left)
    if modern {
        let la_back_x = if slim { 43 } else { 44 };
        blit_rect(&src, &mut dst, la_back_x, 52, arm_w, 12, bx + arm_x_l, 8, false, scale, false);
        blit_rect(&src, &mut dst, la_back_x + 16, 52, arm_w, 12, bx + arm_x_l, 8, false, scale, true);
    } else {
        blit_rect(&src, &mut dst, 52, 20, 4, 12, bx, 8, true, scale, false);
    }
    // Right Arm back (viewer's right)
    let ra_back_x = if slim && modern { 51 } else { 52 };
    blit_rect(&src, &mut dst, ra_back_x, 20, arm_w, 12, bx + 12, 8, false, scale, false);
    if modern {
        blit_rect(&src, &mut dst, ra_back_x, 36, arm_w, 12, bx + 12, 8, false, scale, true);
    }
    // Left Leg back (viewer's left)
    if modern {
        blit_rect(&src, &mut dst, 28, 52, 4, 12, bx + 4, 20, false, scale, false);
        blit_rect(&src, &mut dst, 12, 52, 4, 12, bx + 4, 20, false, scale, true);
    } else {
        blit_rect(&src, &mut dst, 12, 20, 4, 12, bx + 4, 20, true, scale, false);
    }
    // Right Leg back (viewer's right)
    blit_rect(&src, &mut dst, 12, 20, 4, 12, bx + 8, 20, false, scale, false);
    if modern {
        blit_rect(&src, &mut dst, 12, 36, 4, 12, bx + 8, 20, false, scale, true);
    }

    Some(Image::from_rgba8(dst))
}

/// Render crisp Cape (10x16) OR Elytra wings (22x20) preview from a standard 64x32 Minecraft cape PNG!
pub fn render_cape_or_elytra(png_path: &Path, preview_elytra: bool, scale: u32) -> Option<Image> {
    let raw_img = Image::load_from_path(png_path).ok()?;
    let src = raw_img.to_rgba8()?;
    let factor = (src.width() / 64).max(1);
    if preview_elytra {
        let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(22 * factor * scale, 20 * factor * scale);
        // Left wing from (22, 2, 10, 20) + mirrored Right wing
        blit_rect(
            &src,
            &mut dst,
            22 * factor,
            2 * factor,
            10 * factor,
            20 * factor,
            0,
            0,
            false,
            scale,
            false,
        );
        blit_rect(
            &src,
            &mut dst,
            22 * factor,
            2 * factor,
            10 * factor,
            20 * factor,
            12 * factor,
            0,
            true,
            scale,
            false,
        );
        Some(Image::from_rgba8(dst))
    } else {
        let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(10 * factor * scale, 16 * factor * scale);
        blit_rect(
            &src,
            &mut dst,
            1 * factor,
            1 * factor,
            10 * factor,
            16 * factor,
            0,
            0,
            false,
            scale,
            false,
        );
        Some(Image::from_rgba8(dst))
    }
}

/// Synthesize a crisp placeholder Minecraft character preview (used before any PNG is loaded or in tests)
pub fn render_placeholder_skin(slim: bool, scale: u32) -> Image {
    let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(36 * scale, 32 * scale);
    let fill = |buf: &mut SharedPixelBuffer<Rgba8Pixel>,
                x: u32,
                y: u32,
                w: u32,
                h: u32,
                c: Rgba8Pixel| {
        let bw = buf.width();
        let px = buf.make_mut_slice();
        for yy in (y * scale)..((y + h) * scale) {
            for xx in (x * scale)..((x + w) * scale) {
                px[(yy * bw + xx) as usize] = c;
            }
        }
    };
    let arm_w = if slim { 3 } else { 4 };
    let ax = 4 - arm_w;
    let hair = Rgba8Pixel::new(34, 30, 44, 255);
    let accent = Rgba8Pixel::new(118, 88, 198, 255);
    let face = Rgba8Pixel::new(235, 206, 194, 255);
    let coat = Rgba8Pixel::new(40, 38, 52, 255);
    let pants = Rgba8Pixel::new(28, 28, 38, 255);
    let shoes = Rgba8Pixel::new(230, 232, 240, 255);

    // Front
    fill(&mut dst, 4, 0, 8, 8, hair);
    fill(&mut dst, 5, 4, 6, 3, face);
    fill(&mut dst, 4, 8, 8, 12, coat);
    fill(&mut dst, 5, 11, 6, 2, accent);
    fill(&mut dst, ax, 8, arm_w, 12, coat);
    fill(&mut dst, 12, 8, arm_w, 12, coat);
    fill(&mut dst, 4, 20, 8, 10, pants);
    fill(&mut dst, 4, 30, 4, 2, shoes);
    fill(&mut dst, 8, 30, 4, 2, shoes);

    // Back
    let bx = 20;
    fill(&mut dst, bx + 4, 0, 8, 8, hair);
    fill(&mut dst, bx + 5, 5, 6, 2, accent);
    fill(&mut dst, bx + 4, 8, 8, 12, coat);
    fill(&mut dst, bx + ax, 8, arm_w, 12, coat);
    fill(&mut dst, bx + 12, 8, arm_w, 12, coat);
    fill(&mut dst, bx + 4, 20, 8, 10, pants);
    fill(&mut dst, bx + 4, 30, 4, 2, shoes);
    fill(&mut dst, bx + 8, 30, 4, 2, shoes);
    Image::from_rgba8(dst)
}

/// Synthesize a crisp placeholder cape/elytra preview (used in headless tests or when cape PNG is unavailable)
pub fn render_placeholder_cape(preview_elytra: bool) -> Image {
    let scale = 12u32;
    if preview_elytra {
        let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(22 * scale, 20 * scale);
        let bw = dst.width();
        let px = dst.make_mut_slice();
        let wing = Rgba8Pixel::new(98, 102, 126, 255);
        let trim = Rgba8Pixel::new(150, 130, 220, 255);
        for y in 0..20 {
            for x in 0..22 {
                if x == 10 || x == 11 {
                    continue;
                }
                let c = if y < 2 || y > 17 || x == 0 || x == 21 {
                    trim
                } else {
                    wing
                };
                for yy in (y * scale)..((y + 1) * scale) {
                    for xx in (x * scale)..((x + 1) * scale) {
                        px[(yy * bw + xx) as usize] = c;
                    }
                }
            }
        }
        Image::from_rgba8(dst)
    } else {
        let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(10 * scale, 16 * scale);
        let bw = dst.width();
        let px = dst.make_mut_slice();
        let bg = Rgba8Pixel::new(36, 36, 40, 255);
        let teal = Rgba8Pixel::new(26, 152, 156, 255);
        let magenta = Rgba8Pixel::new(196, 36, 86, 255);
        let white = Rgba8Pixel::new(242, 244, 248, 255);
        for y in 0..16 {
            for x in 0..10 {
                let c = if x == 0 {
                    teal
                } else if x == 9 {
                    magenta
                } else if (y == 5 || y == 6) && (x == 2 || x == 3) {
                    teal
                } else if (y == 5 || y == 6) && (x == 6 || x == 7) {
                    magenta
                } else if (y == 7 || y == 8) && (x == 4 || x == 5) {
                    white
                } else if (y == 9 || y == 10) && (x == 3 || x == 6) {
                    white
                } else {
                    bg
                };
                for yy in (y * scale)..((y + 1) * scale) {
                    for xx in (x * scale)..((x + 1) * scale) {
                        px[(yy * bw + xx) as usize] = c;
                    }
                }
            }
        }
        Image::from_rgba8(dst)
    }
}

// ============================================================================
// PURE-RUST 3D MINECRAFT SKIN RENDERER (XMCL / skinview3d style)
// ============================================================================

#[derive(Clone, Copy)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

impl Vec3 {
    fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn normalize(self) -> Self {
        let len = (self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        if len > 1e-6 {
            Self::new(self.x / len, self.y / len, self.z / len)
        } else {
            Self::new(0.0, 0.0, 1.0)
        }
    }
}

#[derive(Clone, Copy)]
struct Vert {
    pos: Vec3,
    u: f32,
    v: f32,
}

#[derive(Clone, Copy)]
struct Tri {
    verts: [Vert; 3],
    double_sided: bool,
}

fn rotate_point(p: Vec3, cy: f32, sy: f32, cp: f32, sp: f32) -> Vec3 {
    // Center around model midpoint (0, 16, 0)
    let x = p.x;
    let y = p.y - 16.0;
    let z = p.z;
    // Rotate around Y (yaw): positive yaw turns +Z (front) toward +X (right on screen)
    let x1 = x * cy + z * sy;
    let z1 = -x * sy + z * cy;
    // Rotate around X (pitch): positive pitch tilts +Y (head) toward camera (+Z) and moves +Z down (-Y)
    let y2 = y * cp - z1 * sp;
    let z2 = y * sp + z1 * cp;
    Vec3::new(x1, y2, z2)
}

fn build_placeholder_skin_rgba() -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]));
    let mut fill = |x0: u32, y0: u32, w: u32, h: u32, c: [u8; 4]| {
        for y in y0..(y0 + h).min(64) {
            for x in x0..(x0 + w).min(64) {
                img.put_pixel(x, y, image::Rgba(c));
            }
        }
    };
    let skin = [214, 174, 144, 255];
    let hair = [62, 42, 30, 255];
    let shirt = [44, 152, 166, 255];
    let pants = [54, 66, 134, 255];
    let shoes = [76, 76, 82, 255];

    // Head (0,0, 8x8x8)
    fill(0, 0, 32, 16, skin);
    fill(8, 0, 8, 8, hair); // top
    fill(8, 8, 8, 2, hair); // front hairline
    fill(0, 8, 8, 3, hair); // right hair
    fill(16, 8, 8, 3, hair); // left hair
    fill(24, 8, 8, 8, hair); // back hair
    // Eyes
    fill(9, 11, 1, 1, [245, 245, 248, 255]);
    fill(10, 11, 1, 1, [66, 98, 178, 255]);
    fill(13, 11, 1, 1, [66, 98, 178, 255]);
    fill(14, 11, 1, 1, [245, 245, 248, 255]);
    // Torso (16,16, 8x12x4)
    fill(16, 16, 24, 16, shirt);
    // Arms (40,16 & 32,48)
    fill(40, 16, 16, 16, skin);
    fill(40, 16, 16, 8, shirt);
    fill(32, 48, 16, 16, skin);
    fill(32, 48, 16, 8, shirt);
    // Legs (0,16 & 16,48)
    fill(0, 16, 16, 16, pants);
    fill(0, 29, 16, 3, shoes);
    fill(16, 48, 16, 16, pants);
    fill(16, 61, 16, 3, shoes);
    img
}

/// Add a standard Minecraft textured cuboid (`u, v, uw, uh, ud` in logical 64x64 or 64x32 skin units).
/// Winding order is counter-clockwise when viewed from OUTSIDE so face normals always point outward.
#[allow(clippy::too_many_arguments)]
fn push_mc_box(
    tris: &mut Vec<Tri>,
    x0: f32,
    y0: f32,
    z0: f32,
    x1: f32,
    y1: f32,
    z1: f32,
    u: f32,
    v: f32,
    uw: f32,
    uh: f32,
    ud: f32,
    logical_w: f32,
    logical_h: f32,
    mirror_x: bool,
    double_sided: bool,
) {
    // p0=top-left, p1=top-right, p2=bottom-right, p3=bottom-left when looking AT the face from outside.
    // CCW winding from outside: (p0, p3, p2) and (p0, p2, p1) -> normal points OUTWARD!
    let mut quad = |p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u0: f32, v0: f32, u1: f32, v1: f32| {
        let (ua, ub) = if mirror_x { (u1, u0) } else { (u0, u1) };
        let va = v0 / logical_h;
        let vb = v1 / logical_h;
        let ua = ua / logical_w;
        let ub = ub / logical_w;
        let a = Vert { pos: p0, u: ua, v: va };
        let b = Vert { pos: p1, u: ub, v: va };
        let c = Vert { pos: p2, u: ub, v: vb };
        let d = Vert { pos: p3, u: ua, v: vb };
        tris.push(Tri {
            verts: [a, d, c],
            double_sided,
        });
        tris.push(Tri {
            verts: [a, c, b],
            double_sided,
        });
    };

    // Front (+Z): (u + d, v + d, w, h)
    quad(
        Vec3::new(x0, y1, z1),
        Vec3::new(x1, y1, z1),
        Vec3::new(x1, y0, z1),
        Vec3::new(x0, y0, z1),
        u + ud,
        v + ud,
        u + ud + uw,
        v + ud + uh,
    );
    // Back (-Z): (u + d + w + d, v + d, w, h)
    quad(
        Vec3::new(x1, y1, z0),
        Vec3::new(x0, y1, z0),
        Vec3::new(x0, y0, z0),
        Vec3::new(x1, y0, z0),
        u + ud + uw + ud,
        v + ud,
        u + ud + uw + ud + uw,
        v + ud + uh,
    );
    // Right (-X, character's right side): (u, v + d, d, h)
    quad(
        Vec3::new(x0, y1, z0),
        Vec3::new(x0, y1, z1),
        Vec3::new(x0, y0, z1),
        Vec3::new(x0, y0, z0),
        u,
        v + ud,
        u + ud,
        v + ud + uh,
    );
    // Left (+X, character's left side): (u + d + w, v + d, d, h)
    quad(
        Vec3::new(x1, y1, z1),
        Vec3::new(x1, y1, z0),
        Vec3::new(x1, y0, z0),
        Vec3::new(x1, y0, z1),
        u + ud + uw,
        v + ud,
        u + ud + uw + ud,
        v + ud + uh,
    );
    // Top (+Y): (u + d, v, w, d)
    quad(
        Vec3::new(x0, y1, z0),
        Vec3::new(x1, y1, z0),
        Vec3::new(x1, y1, z1),
        Vec3::new(x0, y1, z1),
        u + ud,
        v,
        u + ud + uw,
        v + ud,
    );
    // Bottom (-Y): (u + d + w, v, w, d)
    quad(
        Vec3::new(x0, y0, z1),
        Vec3::new(x1, y0, z1),
        Vec3::new(x1, y0, z0),
        Vec3::new(x0, y0, z0),
        u + ud + uw,
        v,
        u + ud + uw + uw,
        v + ud,
    );
}

/// Render an interactive 3D Minecraft skin preview (supports 64x64, legacy 64x32, HD skins, and 2nd-layer 3D textures).
pub fn render_skin_3d(
    png_path: Option<&Path>,
    slim: bool,
    yaw_deg: f32,
    pitch_deg: f32,
    width: u32,
    height: u32,
) -> Image {
    let rgba = png_path
        .and_then(|p| image::open(p).ok())
        .map(|im| im.to_rgba8())
        .filter(|im| im.width() >= 64 && im.height() >= 32)
        .unwrap_or_else(build_placeholder_skin_rgba);

    render_skin_3d_rgba(&rgba, slim, yaw_deg, pitch_deg, width, height)
}

fn render_skin_3d_rgba(
    rgba: &image::RgbaImage,
    slim: bool,
    yaw_deg: f32,
    pitch_deg: f32,
    width: u32,
    height: u32,
) -> Image {
    // Support both standard 64x64 / 64x32 and HD skins (128x128, 256x256, etc.)
    let is_square_modern = rgba.height() >= rgba.width();
    let logical_w = 64.0_f32;
    let logical_h = if is_square_modern { 64.0_f32 } else { 32.0_f32 };
    let tex_w = rgba.width() as f32;
    let tex_h = rgba.height() as f32;
    let arm_w = if slim { 3.0 } else { 4.0 };

    let mut tris: Vec<Tri> = Vec::with_capacity(180);

    // Base body parts (single-sided outward normals)
    push_mc_box(&mut tris, -4.0, 24.0, -4.0, 4.0, 32.0, 4.0, 0.0, 0.0, 8.0, 8.0, 8.0, logical_w, logical_h, false, false); // Head
    push_mc_box(&mut tris, -4.0, 12.0, -2.0, 4.0, 24.0, 2.0, 16.0, 16.0, 8.0, 12.0, 4.0, logical_w, logical_h, false, false); // Torso
    push_mc_box(&mut tris, -4.0 - arm_w, 12.0, -2.0, -4.0, 24.0, 2.0, 40.0, 16.0, arm_w, 12.0, 4.0, logical_w, logical_h, false, false); // Right Arm
    push_mc_box(&mut tris, -4.0, 0.0, -2.0, 0.0, 12.0, 2.0, 0.0, 16.0, 4.0, 12.0, 4.0, logical_w, logical_h, false, false); // Right Leg

    if is_square_modern {
        push_mc_box(&mut tris, 4.0, 12.0, -2.0, 4.0 + arm_w, 24.0, 2.0, 32.0, 48.0, arm_w, 12.0, 4.0, logical_w, logical_h, false, false); // Left Arm
        push_mc_box(&mut tris, 0.0, 0.0, -2.0, 4.0, 12.0, 2.0, 16.0, 48.0, 4.0, 12.0, 4.0, logical_w, logical_h, false, false); // Left Leg
    } else {
        push_mc_box(&mut tris, 4.0, 12.0, -2.0, 4.0 + arm_w, 24.0, 2.0, 40.0, 16.0, arm_w, 12.0, 4.0, logical_w, logical_h, true, false);
        push_mc_box(&mut tris, 0.0, 0.0, -2.0, 4.0, 12.0, 2.0, 0.0, 16.0, 4.0, 12.0, 4.0, logical_w, logical_h, true, false);
    }

    // Outer 2nd layers (double-sided so volumetric hair, hats, headphones, jackets, sleeves look truly 3D!)
    let o_head = 0.5;
    push_mc_box(&mut tris, -4.0 - o_head, 24.0 - o_head, -4.0 - o_head, 4.0 + o_head, 32.0 + o_head, 4.0 + o_head, 32.0, 0.0, 8.0, 8.0, 8.0, logical_w, logical_h, false, true);
    if is_square_modern {
        let o = 0.28;
        push_mc_box(&mut tris, -4.0 - o, 12.0 - o, -2.0 - o, 4.0 + o, 24.0 + o, 2.0 + o, 16.0, 32.0, 8.0, 12.0, 4.0, logical_w, logical_h, false, true);
        push_mc_box(&mut tris, -4.0 - arm_w - o, 12.0 - o, -2.0 - o, -4.0 + o, 24.0 + o, 2.0 + o, 40.0, 32.0, arm_w, 12.0, 4.0, logical_w, logical_h, false, true);
        push_mc_box(&mut tris, 4.0 - o, 12.0 - o, -2.0 - o, 4.0 + arm_w + o, 24.0 + o, 2.0 + o, 48.0, 48.0, arm_w, 12.0, 4.0, logical_w, logical_h, false, true);
        push_mc_box(&mut tris, -4.0 - o, 0.0 - o, -2.0 - o, 0.0 + o, 12.0 + o, 2.0 + o, 0.0, 32.0, 4.0, 12.0, 4.0, logical_w, logical_h, false, true);
        push_mc_box(&mut tris, 0.0 - o, 0.0 - o, -2.0 - o, 4.0 + o, 12.0 + o, 2.0 + o, 0.0, 48.0, 4.0, 12.0, 4.0, logical_w, logical_h, false, true);
    }

    let w = width.max(64);
    let h = height.max(64);
    let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let pixels = dst.make_mut_slice();
    let mut zbuf = vec![f32::INFINITY; (w * h) as usize];

    // Subtle soft ground shadow ellipse
    let sh_cx = w as f32 * 0.5;
    let sh_cy = h as f32 * 0.88;
    let sh_rx = w as f32 * 0.24;
    let sh_ry = h as f32 * 0.05;
    for y in ((sh_cy - sh_ry).max(0.0) as u32)..=((sh_cy + sh_ry).min((h - 1) as f32) as u32) {
        for x in ((sh_cx - sh_rx).max(0.0) as u32)..=((sh_cx + sh_rx).min((w - 1) as f32) as u32) {
            let nx = (x as f32 - sh_cx) / sh_rx;
            let ny = (y as f32 - sh_cy) / sh_ry;
            let d2 = nx * nx + ny * ny;
            if d2 < 1.0 {
                let a = ((1.0 - d2) * 58.0) as u8;
                pixels[(y * w + x) as usize] = Rgba8Pixel::new(0, 0, 0, a);
            }
        }
    }

    let yaw = yaw_deg.to_radians();
    let pitch = pitch_deg.clamp(-60.0, 60.0).to_radians();
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let cam_dist = 56.0_f32;
    let focal = (h as f32) * 1.18;
    let half_w = w as f32 * 0.5;
    let half_h = h as f32 * 0.52;
    let light_dir = Vec3::new(0.35, 0.65, 0.72).normalize();

    let tw_u32 = rgba.width();
    let th_u32 = rgba.height();

    for tri in &tris {
        let p0 = rotate_point(tri.verts[0].pos, cy, sy, cp, sp);
        let p1 = rotate_point(tri.verts[1].pos, cy, sy, cp, sp);
        let p2 = rotate_point(tri.verts[2].pos, cy, sy, cp, sp);

        let mut normal = p1.sub(p0).cross(p2.sub(p0)).normalize();
        let to_cam = Vec3::new(-p0.x, -p0.y, cam_dist - p0.z);
        let facing = normal.dot(to_cam);
        if facing <= 0.0 {
            if tri.double_sided {
                normal = Vec3::new(-normal.x, -normal.y, -normal.z);
            } else {
                continue;
            }
        }

        let shade = (0.76 + 0.28 * normal.dot(light_dir).max(0.0)).min(1.06);

        let inv_z0 = 1.0 / (cam_dist - p0.z).max(1.0);
        let inv_z1 = 1.0 / (cam_dist - p1.z).max(1.0);
        let inv_z2 = 1.0 / (cam_dist - p2.z).max(1.0);

        let sx0 = half_w + p0.x * focal * inv_z0;
        let sy0 = half_h - p0.y * focal * inv_z0;
        let sx1 = half_w + p1.x * focal * inv_z1;
        let sy1 = half_h - p1.y * focal * inv_z1;
        let sx2 = half_w + p2.x * focal * inv_z2;
        let sy2 = half_h - p2.y * focal * inv_z2;

        let min_x = sx0.min(sx1).min(sx2).floor().max(0.0) as i32;
        let max_x = sx0.max(sx1).max(sx2).ceil().min((w - 1) as f32) as i32;
        let min_y = sy0.min(sy1).min(sy2).floor().max(0.0) as i32;
        let max_y = sy0.max(sy1).max(sy2).ceil().min((h - 1) as f32) as i32;

        let denom = (sy1 - sy2) * (sx0 - sx2) + (sx2 - sx1) * (sy0 - sy2);
        if denom.abs() < 1e-5 {
            continue;
        }
        let inv_denom = 1.0 / denom;

        let u0_z = tri.verts[0].u * inv_z0;
        let v0_z = tri.verts[0].v * inv_z0;
        let u1_z = tri.verts[1].u * inv_z1;
        let v1_z = tri.verts[1].v * inv_z1;
        let u2_z = tri.verts[2].u * inv_z2;
        let v2_z = tri.verts[2].v * inv_z2;

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let w0 = ((sy1 - sy2) * (fx - sx2) + (sx2 - sx1) * (fy - sy2)) * inv_denom;
                let w1 = ((sy2 - sy0) * (fx - sx2) + (sx0 - sx2) * (fy - sy2)) * inv_denom;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }

                let inv_z = w0 * inv_z0 + w1 * inv_z1 + w2 * inv_z2;
                let depth = 1.0 / inv_z;
                let idx = (py as u32 * w + px as u32) as usize;
                if depth >= zbuf[idx] {
                    continue;
                }

                let u = ((w0 * u0_z + w1 * u1_z + w2 * u2_z) * depth).clamp(0.0, 0.9999);
                let v = ((w0 * v0_z + w1 * v1_z + w2 * v2_z) * depth).clamp(0.0, 0.9999);
                let tx = (u * tex_w) as u32;
                let ty = (v * tex_h) as u32;
                let spx = rgba.get_pixel(tx.min(tw_u32 - 1), ty.min(th_u32 - 1)).0;
                if spx[3] < 24 {
                    continue;
                }

                zbuf[idx] = depth;
                let r = (spx[0] as f32 * shade).min(255.0) as u8;
                let g = (spx[1] as f32 * shade).min(255.0) as u8;
                let b = (spx[2] as f32 * shade).min(255.0) as u8;
                pixels[idx] = Rgba8Pixel::new(r, g, b, 255);
            }
        }
    }

    Image::from_rgba8(dst)
}

/// Render a crisp Minecraft player head avatar (base face + 2nd-layer hat overlay) from a skin PNG.
pub fn render_skin_head_avatar(png_path: Option<&Path>, size: u32) -> Image {
    let rgba = png_path
        .and_then(|p| image::open(p).ok())
        .map(|im| im.to_rgba8())
        .filter(|im| im.width() >= 64 && im.height() >= 32)
        .unwrap_or_else(build_placeholder_skin_rgba);

    let is_square = rgba.height() >= rgba.width();
    let sx = rgba.width() / 64;
    let sy = if is_square {
        rgba.height() / 64
    } else {
        rgba.height() / 32
    };
    let sx = sx.max(1);
    let sy = sy.max(1);

    let out_sz = size.max(16);
    let mut dst = SharedPixelBuffer::<Rgba8Pixel>::new(out_sz, out_sz);
    let px = dst.make_mut_slice();

    for y in 0..out_sz {
        for x in 0..out_sz {
            let fx = (x * 8 * sx) / out_sz;
            let fy = (y * 8 * sy) / out_sz;
            let base = rgba
                .get_pixel((8 * sx + fx).min(rgba.width() - 1), (8 * sy + fy).min(rgba.height() - 1))
                .0;
            let hat = rgba
                .get_pixel((40 * sx + fx).min(rgba.width() - 1), (8 * sy + fy).min(rgba.height() - 1))
                .0;
            let out = if hat[3] >= 24 {
                let a = hat[3] as f32 / 255.0;
                let inv = 1.0 - a;
                Rgba8Pixel::new(
                    (hat[0] as f32 * a + base[0] as f32 * inv) as u8,
                    (hat[1] as f32 * a + base[1] as f32 * inv) as u8,
                    (hat[2] as f32 * a + base[2] as f32 * inv) as u8,
                    255,
                )
            } else {
                Rgba8Pixel::new(base[0], base[1], base[2], 255)
            };
            px[(y * out_sz + x) as usize] = out;
        }
    }

    Image::from_rgba8(dst)
}

async fn download_skin_from_profile_url(
    http: &reqwest::Client,
    profile_url: &str,
    dest: &Path,
) -> Result<()> {
    let resp = http
        .get(profile_url)
        .send()
        .await?
        .error_for_status()?;
    let json: serde_json::Value = resp.json().await?;
    let props = json["properties"]
        .as_array()
        .ok_or_else(|| anyhow!("No properties in profile"))?;
    let tex_b64 = props
        .iter()
        .find(|p| p["name"].as_str() == Some("textures"))
        .and_then(|p| p["value"].as_str())
        .ok_or_else(|| anyhow!("No textures property"))?;
    let decoded = base64_decode(tex_b64).ok_or_else(|| anyhow!("Invalid base64 textures"))?;
    let tex_json: serde_json::Value = serde_json::from_slice(&decoded)?;
    let skin_url = tex_json["textures"]["SKIN"]["url"]
        .as_str()
        .ok_or_else(|| anyhow!("No SKIN url in textures"))?;
    let bytes = http.get(skin_url).send().await?.error_for_status()?.bytes().await?;
    if let Some(parent) = dest.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    tokio::fs::write(dest, &bytes).await?;
    Ok(())
}

/// Download and cache a player's skin PNG for avatar rendering across ALL account platforms
/// (Microsoft, Ely.by, LittleSkin, Custom Yggdrasil, Offline).
pub async fn fetch_account_avatar_skin(
    http: &reqwest::Client,
    acc: &crate::models::Account,
    dest: &Path,
) -> Result<()> {
    use crate::models::AccountType;
    let uuid_clean = acc.uuid.replace('-', "");
    match acc.account_type {
        AccountType::Microsoft => {
            let url = format!(
                "https://sessionserver.mojang.com/session/minecraft/profile/{}",
                uuid_clean
            );
            download_skin_from_profile_url(http, &url, dest).await
        }
        AccountType::ElyBy => {
            let tex_url = format!("https://skinsystem.ely.by/textures/{}", acc.username.trim());
            if let Ok(resp) = http.get(&tex_url).send().await {
                if let Ok(ok_resp) = resp.error_for_status() {
                    if let Ok(json) = ok_resp.json::<serde_json::Value>().await {
                        if let Some(skin_url) = json["SKIN"]["url"].as_str() {
                            let bytes = http
                                .get(skin_url)
                                .send()
                                .await?
                                .error_for_status()?
                                .bytes()
                                .await?;
                            if let Some(parent) = dest.parent() {
                                let _ = tokio::fs::create_dir_all(parent).await;
                            }
                            tokio::fs::write(dest, &bytes).await?;
                            return Ok(());
                        }
                    }
                }
            }
            let fallback = format!(
                "https://authserver.ely.by/session/minecraft/profile/{}",
                uuid_clean
            );
            download_skin_from_profile_url(http, &fallback, dest).await
        }
        AccountType::LittleSkin | AccountType::CustomYggdrasil => {
            let base = acc
                .auth_server_url
                .as_deref()
                .unwrap_or("https://littleskin.cn/api/yggdrasil")
                .trim_end_matches('/');
            let url = format!("{}/sessionserver/session/minecraft/profile/{}", base, uuid_clean);
            download_skin_from_profile_url(http, &url, dest).await
        }
        AccountType::Offline => {
            if let Some(custom_path) = acc.offline_skin_path.as_deref().filter(|s| !s.trim().is_empty()) {
                let p = Path::new(custom_path);
                if p.is_file() {
                    if let Some(parent) = dest.parent() {
                        let _ = tokio::fs::create_dir_all(parent).await;
                    }
                    if p != dest {
                        tokio::fs::copy(p, dest).await?;
                    }
                    return Ok(());
                }
            }
            // Best-effort lookup by username: Mojang first, then Ely.by
            let mojang_user = format!(
                "https://api.mojang.com/users/profiles/minecraft/{}",
                acc.username.trim()
            );
            if let Ok(resp) = http.get(&mojang_user).send().await {
                if let Ok(ok_resp) = resp.error_for_status() {
                    if let Ok(json) = ok_resp.json::<serde_json::Value>().await {
                        if let Some(id) = json["id"].as_str() {
                            let prof_url = format!(
                                "https://sessionserver.mojang.com/session/minecraft/profile/{}",
                                id
                            );
                            if download_skin_from_profile_url(http, &prof_url, dest)
                                .await
                                .is_ok()
                            {
                                return Ok(());
                            }
                        }
                    }
                }
            }
            let ely_url = format!("https://skinsystem.ely.by/textures/{}", acc.username.trim());
            let resp = http.get(&ely_url).send().await?.error_for_status()?;
            let json: serde_json::Value = resp.json().await?;
            let skin_url = json["SKIN"]["url"]
                .as_str()
                .ok_or_else(|| anyhow!("No skin found for offline user"))?;
            let bytes = http
                .get(skin_url)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?;
            if let Some(parent) = dest.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            tokio::fs::write(dest, &bytes).await?;
            Ok(())
        }
    }
}

/// Synchronize a lightweight local resource pack (`AxyLauncher_OfflineSkin.zip`) inside
/// `<instance_mc_dir>/resourcepacks/` and enable/disable it in `options.txt` so that
/// custom Offline skins are actually visible in Minecraft singleplayer across all versions.
pub fn sync_offline_skin_resourcepack(
    instance_mc_dir: &Path,
    skin_png_path: Option<&Path>,
) -> Result<()> {
    const PACK_FILE: &str = "AxyLauncher_OfflineSkin.zip";
    const PACK_ENTRY: &str = "file/AxyLauncher_OfflineSkin.zip";

    let rp_dir = instance_mc_dir.join("resourcepacks");
    let pack_path = rp_dir.join(PACK_FILE);
    let options_path = instance_mc_dir.join("options.txt");

    let active_skin = skin_png_path.filter(|p| p.is_file());

    if let Some(skin_p) = active_skin {
        let skin_bytes = std::fs::read(skin_p)?;
        std::fs::create_dir_all(&rp_dir)?;

        let file = std::fs::File::create(&pack_path)?;
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        let mcmeta = r#"{
  "pack": {
    "pack_format": 34,
    "supported_formats": [1, 99],
    "description": "AxyLauncher Offline Skin"
  }
}"#;
        zip.start_file("pack.mcmeta", opts)?;
        std::io::Write::write_all(&mut zip, mcmeta.as_bytes())?;

        let legacy_paths = [
            "assets/minecraft/textures/entity/steve.png",
            "assets/minecraft/textures/entity/alex.png",
        ];
        for entry in legacy_paths {
            zip.start_file(entry, opts)?;
            std::io::Write::write_all(&mut zip, &skin_bytes)?;
        }

        let default_names = [
            "steve", "alex", "ari", "efe", "kai", "makena", "noor", "sunny", "zuri",
        ];
        for variant in ["wide", "slim"] {
            for name in default_names {
                let entry = format!(
                    "assets/minecraft/textures/entity/player/{}/{}.png",
                    variant, name
                );
                zip.start_file(entry, opts)?;
                std::io::Write::write_all(&mut zip, &skin_bytes)?;
            }
        }
        zip.finish()?;

        // Enable pack in options.txt
        let mut lines: Vec<String> = if options_path.is_file() {
            std::fs::read_to_string(&options_path)
                .unwrap_or_default()
                .lines()
                .map(|s| s.to_string())
                .collect()
        } else {
            Vec::new()
        };

        let mut found = false;
        for line in &mut lines {
            if let Some(rest) = line.strip_prefix("resourcePacks:") {
                found = true;
                let mut packs: Vec<String> =
                    serde_json::from_str(rest.trim()).unwrap_or_else(|_| vec!["vanilla".to_string()]);
                if !packs.iter().any(|p| p == PACK_ENTRY) {
                    packs.push(PACK_ENTRY.to_string());
                }
                if let Ok(json) = serde_json::to_string(&packs) {
                    *line = format!("resourcePacks:{}", json);
                }
                break;
            }
        }
        if !found {
            lines.push(format!("resourcePacks:[\"vanilla\",\"{}\"]", PACK_ENTRY));
        }
        let mut out = lines.join("\n");
        out.push('\n');
        std::fs::write(&options_path, out)?;
    } else {
        if pack_path.exists() {
            let _ = std::fs::remove_file(&pack_path);
        }
        if options_path.is_file() {
            if let Ok(content) = std::fs::read_to_string(&options_path) {
                if content.contains(PACK_ENTRY) {
                    let mut lines: Vec<String> = content.lines().map(|s| s.to_string()).collect();
                    for line in &mut lines {
                        if let Some(rest) = line.strip_prefix("resourcePacks:") {
                            if let Ok(mut packs) = serde_json::from_str::<Vec<String>>(rest.trim()) {
                                packs.retain(|p| p != PACK_ENTRY);
                                if let Ok(json) = serde_json::to_string(&packs) {
                                    *line = format!("resourcePacks:{}", json);
                                }
                            }
                            break;
                        }
                    }
                    let mut out = lines.join("\n");
                    out.push('\n');
                    let _ = std::fs::write(&options_path, out);
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_3d_skin_for_classic_and_slim() {
        let img_classic = render_skin_3d(None, false, 25.0, 10.0, 128, 128);
        assert_eq!(img_classic.size().width, 128);
        assert_eq!(img_classic.size().height, 128);

        let img_slim = render_skin_3d(None, true, -145.0, -15.0, 128, 128);
        assert_eq!(img_slim.size().width, 128);
        assert_eq!(img_slim.size().height, 128);
    }

    #[test]
    fn front_face_normals_point_outward_and_second_layer_renders() {
        let mut tris = Vec::new();
        push_mc_box(
            &mut tris, -4.0, 24.0, -4.0, 4.0, 32.0, 4.0, 0.0, 0.0, 8.0, 8.0, 8.0, 64.0, 64.0,
            false, false,
        );
        // First triangle is on the Front (+Z) face; its normal must point +Z (outward)!
        let n = tris[0].verts[1]
            .pos
            .sub(tris[0].verts[0].pos)
            .cross(tris[0].verts[2].pos.sub(tris[0].verts[0].pos))
            .normalize();
        assert!(n.z > 0.99, "Front face normal should point +Z, got {:?}", n.z);

        // Build a 128x128 HD skin with bright green on the 2nd-layer Hat front (logical 40..48, 8..16 -> HD 80..96, 16..32)
        let mut hd = image::RgbaImage::from_pixel(128, 128, image::Rgba([0, 0, 0, 0]));
        for y in 16..32 {
            for x in 16..32 {
                hd.put_pixel(x, y, image::Rgba([200, 160, 130, 255])); // base face
            }
            for x in 80..96 {
                hd.put_pixel(x, y, image::Rgba([0, 255, 0, 255])); // 2nd layer hat front
            }
        }
        let img = render_skin_3d_rgba(&hd, false, 0.0, 0.0, 128, 128);
        let buf = img.to_rgba8().unwrap();
        let has_green_hat = buf
            .as_slice()
            .iter()
            .any(|p| p.a == 255 && p.g > 180 && p.r < 40 && p.b < 40);
        assert!(has_green_hat, "2nd-layer 3D hat pixels must be rendered in front of base face");
    }
}
