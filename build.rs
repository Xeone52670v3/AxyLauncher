fn main() {
    slint_build::compile("ui/main.slint").expect("Failed to compile Slint UI");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon();
    }
}

fn sample_logo_pixel(u: f32, v: f32) -> [u8; 4] {
    let cx = (u - 0.5).abs();
    let cy = (v - 0.5).abs();

    let sd_rrect = |hx: f32, hy: f32, r: f32| -> f32 {
        let qx = cx - (hx - r);
        let qy = cy - (hy - r);
        let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        out + inside - r
    };

    let d_outer = sd_rrect(0.46, 0.46, 0.21);
    if d_outer > 0.015 {
        return [0, 0, 0, 0];
    }
    let outer_alpha = ((0.012 - d_outer) / 0.024).clamp(0.0, 1.0);

    let t = ((u * 0.55 + v * 0.45) - 0.1).clamp(0.0, 1.0);
    let mut r = 26.0 + (58.0 - 26.0) * (1.0 - t);
    let mut g = 62.0 + (118.0 - 62.0) * (1.0 - t);
    let mut b = 138.0 + (232.0 - 138.0) * (1.0 - t);

    let d_border = sd_rrect(0.365, 0.365, 0.13);
    let d_inner = sd_rrect(0.335, 0.335, 0.105);

    if d_border < 0.01 {
        let w_border = ((0.01 - d_border) / 0.02).clamp(0.0, 1.0);
        r = r * (1.0 - w_border) + 168.0 * w_border;
        g = g * (1.0 - w_border) + 199.0 * w_border;
        b = b * (1.0 - w_border) + 250.0 * w_border;
    }
    if d_inner < 0.01 {
        let w_in = ((0.01 - d_inner) / 0.02).clamp(0.0, 1.0);
        let bg_r = 20.0 + 8.0 * (1.0 - v);
        let bg_g = 24.0 + 10.0 * (1.0 - v);
        let bg_b = 36.0 + 14.0 * (1.0 - v);
        r = r * (1.0 - w_in) + bg_r * w_in;
        g = g * (1.0 - w_in) + bg_g * w_in;
        b = b * (1.0 - w_in) + bg_b * w_in;
    }

    if (0.24..0.76).contains(&u) && (0.24..0.76).contains(&v) {
        let gx = ((u - 0.24) / 0.52 * 8.0).floor() as i32;
        let gy = ((v - 0.24) / 0.52 * 8.0).floor() as i32;
        let is_eye = ((1..=2).contains(&gx) || (5..=6).contains(&gx)) && (1..=2).contains(&gy);
        let is_nose = (3..=4).contains(&gx) && (3..=5).contains(&gy);
        let is_mouth = ((2..=2).contains(&gx) || (5..=5).contains(&gx)) && (4..=6).contains(&gy);

        if is_eye {
            r = 168.0;
            g = 199.0;
            b = 250.0;
        } else if is_nose || is_mouth {
            r = 118.0;
            g = 218.0;
            b = 152.0;
        }
    }

    [
        r.round().clamp(0.0, 255.0) as u8,
        g.round().clamp(0.0, 255.0) as u8,
        b.round().clamp(0.0, 255.0) as u8,
        (outer_alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn render_logo_rgba(size: u32) -> Vec<u8> {
    let sz = size.max(16);
    let mut buf = Vec::with_capacity((sz * sz * 4) as usize);
    for y in 0..sz {
        for x in 0..sz {
            let mut acc = [0u32; 4];
            for sy in [0.25f32, 0.75f32] {
                for sx in [0.25f32, 0.75f32] {
                    let u = (x as f32 + sx) / sz as f32;
                    let v = (y as f32 + sy) / sz as f32;
                    let px = sample_logo_pixel(u, v);
                    acc[0] += px[0] as u32;
                    acc[1] += px[1] as u32;
                    acc[2] += px[2] as u32;
                    acc[3] += px[3] as u32;
                }
            }
            buf.push((acc[0] / 4) as u8);
            buf.push((acc[1] / 4) as u8);
            buf.push((acc[2] / 4) as u8);
            buf.push((acc[3] / 4) as u8);
        }
    }
    buf
}

fn encode_ico_dib_32bpp(sz: u32, rgba: &[u8]) -> Vec<u8> {
    let xor_size = (sz * sz * 4) as usize;
    let and_row_bytes = (((sz + 31) / 32) * 4) as usize;
    let and_size = and_row_bytes * sz as usize;
    let mut out = Vec::with_capacity(40 + xor_size + and_size);

    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(sz as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&((sz * 2) as i32).to_le_bytes()); // biHeight (XOR + AND)
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    out.extend_from_slice(&((xor_size + and_size) as u32).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    // Bottom-up BGRA pixels
    for y in (0..sz as usize).rev() {
        for x in 0..sz as usize {
            let idx = (y * sz as usize + x) * 4;
            out.push(rgba[idx + 2]); // B
            out.push(rgba[idx + 1]); // G
            out.push(rgba[idx]);     // R
            out.push(rgba[idx + 3]); // A
        }
    }

    // Bottom-up 1bpp AND mask (1 = transparent where alpha == 0)
    for y in (0..sz as usize).rev() {
        let mut row = vec![0u8; and_row_bytes];
        for x in 0..sz as usize {
            let alpha = rgba[(y * sz as usize + x) * 4 + 3];
            if alpha < 16 {
                row[x / 8] |= 1 << (7 - (x % 8));
            }
        }
        out.extend_from_slice(&row);
    }

    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw_scanlines = Vec::with_capacity(((width * 4 + 1) * height) as usize);
    let stride = (width * 4) as usize;
    for y in 0..height as usize {
        raw_scanlines.push(0u8);
        let row_start = y * stride;
        raw_scanlines.extend_from_slice(&rgba[row_start..row_start + stride]);
    }
    let mut zlib = Vec::with_capacity(raw_scanlines.len() + 32);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let chunks: Vec<&[u8]> = raw_scanlines.chunks(65_535).collect();
    for (idx, block) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len = block.len() as u16;
        let nlen = !len;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&nlen.to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8);
    ihdr.push(6);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn push_res_entry(res: &mut Vec<u8>, res_type: u16, res_name: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    res.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    res.extend_from_slice(&0xFFFFu16.to_le_bytes());
    res.extend_from_slice(&res_type.to_le_bytes());
    res.extend_from_slice(&0xFFFFu16.to_le_bytes());
    res.extend_from_slice(&res_name.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    res.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags
    res.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    res.extend_from_slice(&0u32.to_le_bytes()); // Version
    res.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    res.extend_from_slice(data);
    while res.len() % 4 != 0 {
        res.push(0);
    }
}

fn embed_windows_icon() {
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
    let sizes: [u32; 5] = [16, 32, 48, 64, 256];
    let mut frames: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());

    for &sz in &sizes {
        let rgba = render_logo_rgba(sz);
        let bytes = if sz >= 256 {
            encode_png_rgba(sz, sz, &rgba)
        } else {
            encode_ico_dib_32bpp(sz, &rgba)
        };
        frames.push((sz, bytes));
    }

    // Build standard 32-bit Windows .res file directly (no rc.exe lookup issues!)
    let mut res = Vec::new();
    // 32-byte empty RES header
    res.extend_from_slice(&0u32.to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes());
    res.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00]);
    res.extend_from_slice(&[0xFF, 0xFF, 0x00, 0x00]);
    res.extend_from_slice(&[0u8; 16]);

    // RT_ICON (3) entries: IDs 1..=N
    for (idx, (_sz, data)) in frames.iter().enumerate() {
        push_res_entry(&mut res, 3, (idx + 1) as u16, data);
    }

    // RT_GROUP_ICON (14) entry: ID 1
    let mut grp = Vec::with_capacity(6 + frames.len() * 14);
    grp.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    grp.extend_from_slice(&1u16.to_le_bytes()); // idType = 1 (ICON)
    grp.extend_from_slice(&(frames.len() as u16).to_le_bytes()); // idCount
    for (idx, (sz, data)) in frames.iter().enumerate() {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        grp.push(dim); // bWidth
        grp.push(dim); // bHeight
        grp.push(0);   // bColorCount
        grp.push(0);   // bReserved
        grp.extend_from_slice(&1u16.to_le_bytes()); // wPlanes
        grp.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        grp.extend_from_slice(&(data.len() as u32).to_le_bytes()); // dwBytesInRes
        grp.extend_from_slice(&((idx + 1) as u16).to_le_bytes()); // nId
    }
    push_res_entry(&mut res, 14, 1, &grp);

    let res_path = out_dir.join("axylauncher_icon.res");
    std::fs::write(&res_path, &res).expect("Failed to write axylauncher_icon.res");

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "gnu" {
        // Also emit .ico + .rc and compile with windres if building with MinGW
        let ico_path = out_dir.join("axylauncher.ico");
        let mut ico = Vec::new();
        ico.extend_from_slice(&0u16.to_le_bytes());
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&(frames.len() as u16).to_le_bytes());
        let mut offset = (6 + frames.len() * 16) as u32;
        for (sz, data) in &frames {
            let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
            ico.push(dim);
            ico.push(dim);
            ico.push(0);
            ico.push(0);
            ico.extend_from_slice(&1u16.to_le_bytes());
            ico.extend_from_slice(&32u16.to_le_bytes());
            ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
            ico.extend_from_slice(&offset.to_le_bytes());
            offset += data.len() as u32;
        }
        for (_sz, data) in &frames {
            ico.extend_from_slice(data);
        }
        let _ = std::fs::write(&ico_path, &ico);
        let rc_path = out_dir.join("axylauncher.rc");
        let _ = std::fs::write(&rc_path, "1 ICON \"axylauncher.ico\"\n");
        let obj_path = out_dir.join("axylauncher_icon.o");
        let status = std::process::Command::new("windres")
            .arg(&rc_path)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&obj_path)
            .status();
        if status.map(|s| s.success()).unwrap_or(false) {
            println!("cargo:rustc-link-arg-bins={}", obj_path.display());
        }
    } else {
        // MSVC link.exe directly links .res files
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}
