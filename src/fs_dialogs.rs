#[cfg(windows)]
mod win_dialogs {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::ptr;

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Bool = i32;
    type Dword = u32;
    type Uint = u32;

    const OFN_PATHMUSTEXIST: Dword = 0x0000_0800;
    const OFN_FILEMUSTEXIST: Dword = 0x0000_1000;
    const OFN_NOCHANGEDIR: Dword = 0x0000_0008;
    const OFN_EXPLORER: Dword = 0x0008_0000;

    const BIF_RETURNONLYFSDIRS: Uint = 0x0000_0001;
    const BIF_NEWDIALOGSTYLE: Uint = 0x0000_0040;
    const BIF_EDITBOX: Uint = 0x0000_0010;
    const COINIT_APARTMENTTHREADED: Dword = 0x2;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: Dword,
        hwnd_owner: Hwnd,
        h_instance: Hinstance,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: Dword,
        n_filter_index: Dword,
        lpstr_file: *mut u16,
        n_max_file: Dword,
        lpstr_file_title: *mut u16,
        n_max_file_title: Dword,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: Dword,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: Dword,
        flags_ex: Dword,
    }

    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: Hwnd,
        pidl_root: *const c_void,
        psz_display_name: *mut u16,
        lpsz_title: *const u16,
        ul_flags: Uint,
        lpfn: *const c_void,
        l_param: isize,
        i_image: i32,
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> Bool;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHBrowseForFolderW(lpbi: *mut BrowseInfoW) -> *mut c_void;
        fn SHGetPathFromIDListW(pidl: *const c_void, psz_path: *mut u16) -> Bool;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: Dword) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(pv: *mut c_void);
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> Hwnd;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn open_file(title: &str, filter_pairs: &[(&str, &str)]) -> Option<String> {
        let mut filter_wide: Vec<u16> = Vec::new();
        for (desc, pat) in filter_pairs {
            filter_wide.extend(desc.encode_utf16());
            filter_wide.push(0);
            filter_wide.extend(pat.encode_utf16());
            filter_wide.push(0);
        }
        filter_wide.push(0);

        let title_wide = to_wide_null(title);
        let mut file_buf = vec![0u16; 32_768];

        unsafe {
            let hr = CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let mut ofn: OpenFileNameW = std::mem::zeroed();
            ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as Dword;
            ofn.hwnd_owner = GetForegroundWindow();
            ofn.lpstr_filter = filter_wide.as_ptr();
            ofn.n_filter_index = 1;
            ofn.lpstr_file = file_buf.as_mut_ptr();
            ofn.n_max_file = file_buf.len() as Dword;
            ofn.lpstr_title = title_wide.as_ptr();
            ofn.flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

            let ok = GetOpenFileNameW(&mut ofn) != 0;
            if hr >= 0 {
                CoUninitialize();
            }
            if !ok {
                return None;
            }
        }

        let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
        if len == 0 {
            return None;
        }
        let path = OsString::from_wide(&file_buf[..len])
            .to_string_lossy()
            .to_string();
        if path.trim().is_empty() {
            None
        } else {
            Some(path)
        }
    }

    pub fn open_files_multi(title: &str, filter_pairs: &[(&str, &str)]) -> Vec<String> {
        let mut filter_wide: Vec<u16> = Vec::new();
        for (desc, pat) in filter_pairs {
            filter_wide.extend(desc.encode_utf16());
            filter_wide.push(0);
            filter_wide.extend(pat.encode_utf16());
            filter_wide.push(0);
        }
        filter_wide.push(0);

        let title_wide = to_wide_null(title);
        let mut file_buf = vec![0u16; 65_536];
        const OFN_ALLOWMULTISELECT: Dword = 0x0000_0200;

        unsafe {
            let hr = CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let mut ofn: OpenFileNameW = std::mem::zeroed();
            ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as Dword;
            ofn.hwnd_owner = GetForegroundWindow();
            ofn.lpstr_filter = filter_wide.as_ptr();
            ofn.n_filter_index = 1;
            ofn.lpstr_file = file_buf.as_mut_ptr();
            ofn.n_max_file = file_buf.len() as Dword;
            ofn.lpstr_title = title_wide.as_ptr();
            ofn.flags = OFN_EXPLORER
                | OFN_ALLOWMULTISELECT
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR;

            let ok = GetOpenFileNameW(&mut ofn) != 0;
            if hr >= 0 {
                CoUninitialize();
            }
            if !ok {
                return Vec::new();
            }
        }

        // Multi-select format: dir\0file1\0file2\0\0 (or single path\0\0)
        let mut parts: Vec<String> = Vec::new();
        let mut start = 0usize;
        while start < file_buf.len() {
            let Some(rel_end) = file_buf[start..].iter().position(|&c| c == 0) else {
                break;
            };
            if rel_end == 0 {
                break;
            }
            let s = OsString::from_wide(&file_buf[start..start + rel_end])
                .to_string_lossy()
                .to_string();
            parts.push(s);
            start += rel_end + 1;
        }
        if parts.is_empty() {
            Vec::new()
        } else if parts.len() == 1 {
            parts
        } else {
            let dir = std::path::PathBuf::from(&parts[0]);
            parts[1..]
                .iter()
                .map(|f| dir.join(f).to_string_lossy().to_string())
                .collect()
        }
    }

    pub fn open_directory(title: &str) -> Option<String> {
        let title_wide = to_wide_null(title);
        let mut display_buf = vec![0u16; 1024];
        let mut path_buf = vec![0u16; 32_768];

        unsafe {
            let hr = CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED);
            let mut bi: BrowseInfoW = std::mem::zeroed();
            bi.hwnd_owner = GetForegroundWindow();
            bi.psz_display_name = display_buf.as_mut_ptr();
            bi.lpsz_title = title_wide.as_ptr();
            bi.ul_flags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_EDITBOX;

            let pidl = SHBrowseForFolderW(&mut bi);
            let mut result = None;
            if !pidl.is_null() {
                if SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) != 0 {
                    let len = path_buf.iter().position(|&c| c == 0).unwrap_or(0);
                    if len > 0 {
                        let s = OsString::from_wide(&path_buf[..len])
                            .to_string_lossy()
                            .to_string();
                        if !s.trim().is_empty() {
                            result = Some(s);
                        }
                    }
                }
                CoTaskMemFree(pidl);
            }
            if hr >= 0 {
                CoUninitialize();
            }
            result
        }
    }
}

pub fn load_slint_image_any(path: &std::path::Path) -> Option<slint::Image> {
    if let Ok(img) = slint::Image::load_from_path(path) {
        return Some(img);
    }
    let dyn_img = image::open(path).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut pixel_buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    pixel_buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
    Some(slint::Image::from_rgba8(pixel_buf))
}

pub fn pick_native_directory(title: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        return win_dialogs::open_directory(title);
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose folder with prompt \"{}\")",
            title.replace('"', "")
        );
        return std::process::Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                &format!("--title={}", title),
            ])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .or_else(|| {
                std::process::Command::new("kdialog")
                    .args(["--getexistingdirectory", "."])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
            })
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

pub fn pick_native_file(title: &str, png_only: bool) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        let filters: &[(&str, &str)] = if png_only {
            &[("PNG Images (*.png)", "*.png"), ("All Files (*.*)", "*.*")]
        } else {
            &[
                ("All Files (*.*)", "*.*"),
                (
                    "Images (*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif)",
                    "*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif",
                ),
            ]
        };
        return win_dialogs::open_file(title, filters);
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose file with prompt \"{}\")",
            title.replace('"', "")
        );
        return std::process::Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let mut z_args = vec![
            "--file-selection".to_string(),
            format!("--title={}", title),
        ];
        if png_only {
            z_args.push("--file-filter=PNG (*.png) | *.png".to_string());
        }
        std::process::Command::new("zenity")
            .args(&z_args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .or_else(|| {
                let mut k_args = vec!["--getopenfilename", "."];
                if png_only {
                    k_args.push("*.png | PNG Skins");
                }
                std::process::Command::new("kdialog")
                    .args(&k_args)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
            })
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

pub fn pick_native_files_multi(title: &str, filter_label: &str, exts: &[&str]) -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        let pat = exts
            .iter()
            .map(|e| format!("*.{}", e.trim_start_matches('.')))
            .collect::<Vec<_>>()
            .join(";");
        let desc = format!("{} ({})", filter_label, pat);
        let filters: &[(&str, &str)] = &[(&desc, &pat), ("All Files (*.*)", "*.*")];
        return win_dialogs::open_files_multi(title, filters);
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "set chosen to choose file with prompt \"{}\" with multiple selections allowed\nset out to \"\"\nrepeat with f in chosen\nset out to out & POSIX path of f & linefeed\nend repeat\nreturn out",
            title.replace('"', "")
        );
        return std::process::Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect()
            })
            .unwrap_or_default();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let pat_space = exts
            .iter()
            .map(|e| format!("*.{}", e.trim_start_matches('.')))
            .collect::<Vec<_>>()
            .join(" ");
        let z_filter = format!("--file-filter={} | {}", filter_label, pat_space);
        let z_args = vec![
            "--file-selection".to_string(),
            "--multiple".to_string(),
            "--separator=\n".to_string(),
            format!("--title={}", title),
            z_filter,
            "--file-filter=All files | *".to_string(),
        ];
        if let Ok(out) = std::process::Command::new("zenity").args(&z_args).output() {
            if out.status.success() {
                return String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
            }
        }
        let k_filter = format!("{} | {}", pat_space, filter_label);
        if let Ok(out) = std::process::Command::new("kdialog")
            .args(["--getopenfilename", "--multiple", "--separate-output", ".", &k_filter])
            .output()
        {
            if out.status.success() {
                return String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
            }
        }
        Vec::new()
    }
}

#[cfg(windows)]
fn detect_windows_system_fonts() -> Vec<String> {
    use std::collections::BTreeSet;
    use std::ffi::c_void;

    const DEFAULT_CHARSET: u8 = 1;

    #[repr(C)]
    struct LogFontW {
        lf_height: i32,
        lf_width: i32,
        lf_escapement: i32,
        lf_orientation: i32,
        lf_weight: i32,
        lf_italic: u8,
        lf_underline: u8,
        lf_strike_out: u8,
        lf_char_set: u8,
        lf_out_precision: u8,
        lf_clip_precision: u8,
        lf_quality: u8,
        lf_pitch_and_family: u8,
        lf_face_name: [u16; 32],
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn EnumFontFamiliesExW(
            hdc: *mut c_void,
            lp_logfont: *mut LogFontW,
            lp_proc: unsafe extern "system" fn(*const LogFontW, *const c_void, u32, isize) -> i32,
            l_param: isize,
            dw_flags: u32,
        ) -> i32;
    }

    unsafe extern "system" fn enum_proc(
        lf: *const LogFontW,
        _tm: *const c_void,
        _font_type: u32,
        l_param: isize,
    ) -> i32 {
        if lf.is_null() || l_param == 0 {
            return 1;
        }
        let set = &mut *(l_param as *mut BTreeSet<String>);
        let face = &(*lf).lf_face_name;
        let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
        let name = String::from_utf16_lossy(&face[..len]).trim().to_string();
        if !name.is_empty() && !name.starts_with('@') && name.len() <= 64 {
            let lower = name.to_ascii_lowercase();
            if !lower.contains("wingdings")
                && !lower.contains("webdings")
                && !lower.contains("symbol")
                && !lower.contains("marlett")
                && !lower.contains("holomdl2")
                && !lower.contains("segoe mdl2")
                && !lower.contains("segoe fluent")
            {
                set.insert(name);
            }
        }
        1
    }

    let mut set = BTreeSet::new();
    unsafe {
        let hdc = GetDC(std::ptr::null_mut());
        if !hdc.is_null() {
            let mut lf: LogFontW = std::mem::zeroed();
            lf.lf_char_set = DEFAULT_CHARSET;
            EnumFontFamiliesExW(
                hdc,
                &mut lf,
                enum_proc,
                &mut set as *mut BTreeSet<String> as isize,
                0,
            );
            ReleaseDC(std::ptr::null_mut(), hdc);
        }
    }
    set.into_iter().collect()
}

pub fn detect_system_fonts() -> Vec<String> {
    use std::collections::BTreeSet;
    let mut set = BTreeSet::new();
    #[cfg(target_os = "windows")]
    {
        for f in detect_windows_system_fonts() {
            set.insert(f);
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = std::process::Command::new("fc-list")
            .args([":", "family"])
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    for part in line.split(',') {
                        let name = part.trim();
                        if !name.is_empty() && name.len() <= 64 {
                            set.insert(name.to_string());
                        }
                    }
                }
            }
        }
    }
    if set.is_empty() {
        for f in [
            "DejaVu Sans",
            "DejaVu Sans Mono",
            "Inter",
            "JetBrains Mono",
            "Liberation Sans",
            "Liberation Mono",
            "Noto Sans",
            "Roboto",
            "Segoe UI",
            "Ubuntu",
            "Consolas",
            "Courier New",
        ] {
            set.insert(f.to_string());
        }
    }
    let mut res = Vec::with_capacity(set.len() + 2);
    res.push("Системный".to_string());
    res.push("monospace".to_string());
    for f in set {
        if f != "Системный" && f != "monospace" {
            res.push(f);
        }
    }
    res
}
