use anyhow::{anyhow, Context, Result};
use futures::StreamExt;
use reqwest::Client;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_REPO: &str = "Xeone52670v3/AxyLauncher";

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxPkgManager {
    Pacman,
    Apt,
    Dnf,
    Zypper,
    Rpm,
    Dpkg,
}

impl LinuxPkgManager {
    pub fn asset_ext(&self) -> &'static str {
        match self {
            LinuxPkgManager::Pacman => ".pacman",
            LinuxPkgManager::Apt | LinuxPkgManager::Dpkg => ".deb",
            LinuxPkgManager::Dnf | LinuxPkgManager::Zypper | LinuxPkgManager::Rpm => ".rpm",
        }
    }

    pub fn log_name(&self) -> &'static str {
        match self {
            LinuxPkgManager::Pacman => "pacman",
            LinuxPkgManager::Apt => "apt",
            LinuxPkgManager::Dnf => "dnf",
            LinuxPkgManager::Zypper => "zypper",
            LinuxPkgManager::Rpm => "rpm",
            LinuxPkgManager::Dpkg => "dpkg",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum InstallKind {
    WindowsMsi {
        install_dir: PathBuf,
        exe_path: PathBuf,
    },
    WindowsPortableExe {
        exe_path: PathBuf,
    },
    LinuxAppImage {
        appimage_path: PathBuf,
    },
    LinuxFlatpak,
    LinuxPackageManager {
        pkg_manager: LinuxPkgManager,
        exe_path: PathBuf,
    },
    LinuxSystemPackage,
    MacOsAppBundle {
        app_bundle_path: PathBuf,
    },
    MacOsManual,
}

impl InstallKind {
    pub fn label(&self) -> &'static str {
        match self {
            InstallKind::WindowsMsi { .. } => "Установщик MSI (Windows)",
            InstallKind::WindowsPortableExe { .. } => "Портативный .exe (Windows)",
            InstallKind::LinuxAppImage { .. } => "AppImage (Linux)",
            InstallKind::LinuxFlatpak => "Flatpak (Linux)",
            InstallKind::LinuxPackageManager { .. } | InstallKind::LinuxSystemPackage => {
                "Системный пакет Linux"
            }
            InstallKind::MacOsAppBundle { .. } => "Приложение macOS (.dmg)",
            InstallKind::MacOsManual => "macOS (.dmg)",
        }
    }

    pub fn log_label(&self) -> &'static str {
        match self {
            InstallKind::WindowsMsi { .. } => "MSI Installer (Windows)",
            InstallKind::WindowsPortableExe { .. } => "Portable .exe (Windows)",
            InstallKind::LinuxAppImage { .. } => "AppImage (Linux)",
            InstallKind::LinuxFlatpak => "Flatpak (Linux)",
            InstallKind::LinuxPackageManager { pkg_manager, .. } => match pkg_manager {
                LinuxPkgManager::Pacman => "Linux package (pacman)",
                LinuxPkgManager::Apt => "Linux package (apt/.deb)",
                LinuxPkgManager::Dnf => "Linux package (dnf/.rpm)",
                LinuxPkgManager::Zypper => "Linux package (zypper/.rpm)",
                LinuxPkgManager::Rpm => "Linux package (rpm)",
                LinuxPkgManager::Dpkg => "Linux package (dpkg/.deb)",
            },
            InstallKind::LinuxSystemPackage => "Linux system package",
            InstallKind::MacOsAppBundle { .. } => "macOS App (.dmg)",
            InstallKind::MacOsManual => "macOS (.dmg)",
        }
    }

    pub fn supports_auto_install(&self) -> bool {
        !matches!(self, InstallKind::LinuxSystemPackage)
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseCheckResult {
    pub tag: String,
    pub html_url: String,
    pub is_newer: bool,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub install_kind: InstallKind,
}

pub fn detect_install_kind() -> InstallKind {
    #[allow(unused_variables)]
    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("axylauncher"));

    #[cfg(target_os = "windows")]
    {
        let install_dir = exe_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        if is_windows_msi_install(&exe_path) {
            return InstallKind::WindowsMsi {
                install_dir,
                exe_path,
            };
        }
        return InstallKind::WindowsPortableExe { exe_path };
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(appimage) = std::env::var_os("APPIMAGE") {
            let p = PathBuf::from(appimage);
            if !p.as_os_str().is_empty() {
                return InstallKind::LinuxAppImage { appimage_path: p };
            }
        }
        if std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists() {
            return InstallKind::LinuxFlatpak;
        }
        let is_system_install = exe_path.starts_with("/usr/")
            || exe_path.starts_with("/opt/")
            || exe_path.starts_with("/bin/");
        if is_system_install {
            if let Some(pkg_manager) = detect_linux_pkg_manager() {
                return InstallKind::LinuxPackageManager {
                    pkg_manager,
                    exe_path,
                };
            }
        }
        return InstallKind::LinuxSystemPackage;
    }

    #[cfg(target_os = "macos")]
    {
        for ancestor in exe_path.ancestors() {
            if ancestor
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("app"))
                .unwrap_or(false)
            {
                return InstallKind::MacOsAppBundle {
                    app_bundle_path: ancestor.to_path_buf(),
                };
            }
        }
        return InstallKind::MacOsManual;
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = exe_path;
        InstallKind::LinuxSystemPackage
    }
}

#[cfg(target_os = "windows")]
fn is_windows_msi_install(exe_path: &Path) -> bool {
    if let Ok(out) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Xeone52670v3\AxyLauncher",
            "/v",
            "installed",
        ])
        .output()
    {
        if out.status.success() {
            let s = exe_path.to_string_lossy().to_lowercase();
            if s.contains("\\appdata\\local\\axylauncher\\")
                || s.contains("\\program files\\axylauncher\\")
            {
                return true;
            }
        }
    }
    false
}

pub fn parse_ver_tuple(raw: &str) -> Vec<u64> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next().unwrap_or(clean);
    let mut parts: Vec<u64> = core
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect();
    while parts.len() > 1 && *parts.last().unwrap_or(&0) == 0 {
        parts.pop();
    }
    parts
}

/// Parse `/etc/os-release` contents and classify the Linux distro family (`arch`, `debian`, `suse`, `rpm`).
pub fn parse_os_release_distro_family(content: &str) -> Option<&'static str> {
    let mut id = String::new();
    let mut id_like = String::new();
    for line in content.lines() {
        let line = line.trim();
        if let Some(val) = line.strip_prefix("ID=") {
            id = val.trim_matches(['"', '\'']).to_ascii_lowercase();
        } else if let Some(val) = line.strip_prefix("ID_LIKE=") {
            id_like = val.trim_matches(['"', '\'']).to_ascii_lowercase();
        }
    }

    let tokens = id
        .split_whitespace()
        .chain(id_like.split_whitespace())
        .collect::<Vec<_>>();

    for tok in &tokens {
        match *tok {
            "arch" | "cachyos" | "endeavouros" | "manjaro" | "garuda" | "artix" | "steamos"
            | "blackarch" | "rebornos" | "arcolinux" | "archcraft" => return Some("arch"),
            "debian" | "ubuntu" | "linuxmint" | "pop" | "zorin" | "kali" | "elementary" | "mx"
            | "raspbian" | "neon" | "parrot" | "deepin" | "antix" => return Some("debian"),
            "opensuse" | "opensuse-tumbleweed" | "opensuse-leap" | "opensuse-microos" | "suse"
            | "sles" => return Some("suse"),
            "fedora" | "rhel" | "centos" | "rocky" | "almalinux" | "alma" | "nobara"
            | "bazzite" | "ultramarine" | "oracle" | "ol" | "mageia" | "openmandriva" => {
                return Some("rpm");
            }
            _ => {}
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn command_exists(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let full = dir.join(bin);
                full.is_file()
            })
        })
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
pub fn detect_linux_pkg_manager() -> Option<LinuxPkgManager> {
    let os_rel = std::fs::read_to_string("/etc/os-release")
        .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
        .unwrap_or_default();
    let family = parse_os_release_distro_family(&os_rel);

    match family {
        Some("arch") if command_exists("pacman") => return Some(LinuxPkgManager::Pacman),
        Some("debian") => {
            if command_exists("apt-get") {
                return Some(LinuxPkgManager::Apt);
            }
            if command_exists("dpkg") {
                return Some(LinuxPkgManager::Dpkg);
            }
        }
        Some("suse") => {
            if command_exists("zypper") {
                return Some(LinuxPkgManager::Zypper);
            }
            if command_exists("rpm") {
                return Some(LinuxPkgManager::Rpm);
            }
        }
        Some("rpm") => {
            if command_exists("dnf") {
                return Some(LinuxPkgManager::Dnf);
            }
            if command_exists("rpm") {
                return Some(LinuxPkgManager::Rpm);
            }
        }
        _ => {}
    }

    // Fallback: probe available package managers in PATH
    if command_exists("pacman") {
        Some(LinuxPkgManager::Pacman)
    } else if command_exists("apt-get") {
        Some(LinuxPkgManager::Apt)
    } else if command_exists("dnf") {
        Some(LinuxPkgManager::Dnf)
    } else if command_exists("zypper") {
        Some(LinuxPkgManager::Zypper)
    } else if command_exists("dpkg") {
        Some(LinuxPkgManager::Dpkg)
    } else if command_exists("rpm") {
        Some(LinuxPkgManager::Rpm)
    } else {
        None
    }
}

fn asset_matches_arch(name_low: &str, target_arch: &str) -> bool {
    let is_arm64 = target_arch == "aarch64" || target_arch == "arm64";
    if is_arm64 {
        name_low.contains("aarch64") || name_low.contains("arm64")
    } else {
        name_low.contains("x86_64") || name_low.contains("amd64") || name_low.contains("x64")
    }
}

fn match_asset_for_kind_and_arch(
    assets: &[serde_json::Value],
    kind: &InstallKind,
    target_arch: &str,
) -> Option<(String, String)> {
    let find_ext = |ext: &str| -> Option<(String, String)> {
        let ext_low = ext.to_lowercase();
        let mut fallback: Option<(String, String)> = None;
        for a in assets {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let url = a
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let name_low = name.to_lowercase();
            if !url.is_empty() && name_low.ends_with(&ext_low) {
                if asset_matches_arch(&name_low, target_arch) {
                    return Some((name.to_string(), url.to_string()));
                }
                if fallback.is_none() {
                    fallback = Some((name.to_string(), url.to_string()));
                }
            }
        }
        fallback
    };

    match kind {
        InstallKind::WindowsMsi { .. } => find_ext(".msi").or_else(|| find_ext(".exe")),
        InstallKind::WindowsPortableExe { .. } => find_ext(".exe"),
        InstallKind::LinuxAppImage { .. } => find_ext(".appimage"),
        InstallKind::LinuxFlatpak => find_ext(".flatpak"),
        InstallKind::LinuxPackageManager { pkg_manager, .. } => find_ext(pkg_manager.asset_ext()),
        InstallKind::LinuxSystemPackage => None,
        InstallKind::MacOsAppBundle { .. } | InstallKind::MacOsManual => find_ext(".dmg"),
    }
}

fn match_asset_for_kind(
    assets: &[serde_json::Value],
    kind: &InstallKind,
) -> Option<(String, String)> {
    match_asset_for_kind_and_arch(assets, kind, std::env::consts::ARCH)
}

pub async fn check_latest_release(client: &Client) -> Result<Option<ReleaseCheckResult>> {
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", GITHUB_REPO);
    let repo_releases_url = format!("https://github.com/{}/releases", GITHUB_REPO);

    let resp = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", format!("AxyLauncher/{}", APP_VERSION))
        .send()
        .await
        .context("GitHub API request failed")?;

    if resp.status().as_u16() == 404 {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(anyhow!("GitHub API status {}", resp.status()));
    }

    let json: serde_json::Value = resp.json().await.context("Invalid GitHub JSON")?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or(&repo_releases_url)
        .to_string();
    let assets = json
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let install_kind = detect_install_kind();
    let cur_v = parse_ver_tuple(APP_VERSION);
    let latest_v = parse_ver_tuple(&tag);
    let is_newer = !tag.is_empty() && latest_v > cur_v;
    let matched = match_asset_for_kind(&assets, &install_kind);

    Ok(Some(ReleaseCheckResult {
        tag,
        html_url,
        is_newer,
        asset_name: matched.as_ref().map(|m| m.0.clone()),
        asset_url: matched.as_ref().map(|m| m.1.clone()),
        install_kind,
    }))
}

async fn download_file_with_progress<F>(
    client: &Client,
    url: &str,
    dest: &Path,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let resp = client
        .get(url)
        .header("User-Agent", format!("AxyLauncher/{}", APP_VERSION))
        .send()
        .await
        .context("Download request failed")?;
    if !resp.status().is_success() {
        return Err(anyhow!("Download HTTP status {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(dest)
        .await
        .with_context(|| format!("Failed to create {}", dest.display()))?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let bytes = chunk.context("Download stream error")?;
        file.write_all(&bytes).await?;
        downloaded += bytes.len() as u64;
        if downloaded - last_reported >= 256 * 1024 || (total > 0 && downloaded >= total) {
            last_reported = downloaded;
            on_progress(downloaded, total);
        }
    }
    file.flush().await?;
    Ok(())
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Downloads the update asset and spawns a detached platform-specific updater helper.
/// Returns `Ok(true)` if the caller should immediately exit the current process so the
/// updater can replace the running executable/package and relaunch it.
pub async fn download_and_apply_update<F>(
    client: &Client,
    asset_url: &str,
    asset_name: &str,
    install_kind: &InstallKind,
    on_progress: F,
) -> Result<bool>
where
    F: FnMut(u64, u64),
{
    let safe_name = sanitize_filename(asset_name);
    let pid = std::process::id();

    match install_kind {
        InstallKind::LinuxPackageManager {
            pkg_manager,
            exe_path,
        } => {
            let dest = std::env::temp_dir().join(format!("axylauncher_update_{}", safe_name));
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            spawn_linux_pkg_updater(pid, &dest, *pkg_manager, exe_path)?;
            Ok(true)
        }

        InstallKind::LinuxSystemPackage => {
            Err(anyhow!("System package installation must be updated manually"))
        }

        InstallKind::WindowsMsi {
            install_dir,
            exe_path,
        } => {
            let dest = std::env::temp_dir().join(format!("axylauncher_update_{}", safe_name));
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            spawn_windows_msi_updater(pid, &dest, install_dir, exe_path)?;
            Ok(true)
        }

        InstallKind::WindowsPortableExe { exe_path } => {
            // Prefer staging next to the running portable .exe (same drive -> atomic move),
            // falling back to %TEMP% if the exe directory is read-only.
            let same_dir_dest = exe_path
                .parent()
                .map(|p| p.join(format!(".axylauncher_update_{}.tmp", pid)));
            let dest = match same_dir_dest {
                Some(ref p) if std::fs::OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(p)
                    .is_ok() =>
                {
                    p.clone()
                }
                _ => std::env::temp_dir().join(format!("axylauncher_update_{}_{}", pid, safe_name)),
            };
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            spawn_windows_exe_updater(pid, &dest, exe_path)?;
            Ok(true)
        }

        InstallKind::LinuxAppImage { appimage_path } => {
            let dest = appimage_path
                .parent()
                .map(|p| p.join(format!(".axylauncher_update_{}.tmp", safe_name)))
                .unwrap_or_else(|| std::env::temp_dir().join(format!("axylauncher_update_{}", safe_name)));
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            spawn_linux_appimage_updater(pid, &dest, appimage_path)?;
            Ok(true)
        }

        InstallKind::LinuxFlatpak => {
            // Save under $HOME/.cache so host `flatpak` can read the file outside the sandbox
            let home_cache = std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".cache"))
                .unwrap_or_else(std::env::temp_dir);
            let dest = home_cache.join(format!("axylauncher_update_{}", safe_name));
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            spawn_linux_flatpak_updater(pid, &dest)?;
            Ok(true)
        }

        InstallKind::MacOsAppBundle { app_bundle_path } => {
            let dest = std::env::temp_dir().join(format!("axylauncher_update_{}", safe_name));
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            spawn_macos_dmg_updater(pid, &dest, app_bundle_path)?;
            Ok(true)
        }

        InstallKind::MacOsManual => {
            let dest = std::env::temp_dir().join(format!("axylauncher_update_{}", safe_name));
            download_file_with_progress(client, asset_url, &dest, on_progress).await?;
            let _ = open::that(&dest);
            Ok(false)
        }
    }
}

#[cfg(unix)]
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn spawn_windows_msi_updater(
    pid: u32,
    msi_path: &Path,
    install_dir: &Path,
    exe_path: &Path,
) -> Result<()> {
    let script_path = std::env::temp_dir().join(format!("axylauncher_msi_update_{}.ps1", pid));
    let msi_q = ps_single_quote(&msi_path.to_string_lossy());
    let dir_q = ps_single_quote(&install_dir.to_string_lossy());
    let exe_q = ps_single_quote(&exe_path.to_string_lossy());
    // Write UTF-8 with BOM so PowerShell 5.1 reads Cyrillic/Unicode paths cleanly.
    let script = format!(
        "\u{FEFF}$ErrorActionPreference = 'SilentlyContinue'\r\n\
         Wait-Process -Id {pid} -Timeout 10\r\n\
         Stop-Process -Id {pid} -Force\r\n\
         Start-Sleep -Milliseconds 500\r\n\
         $msi = {msi_q}\r\n\
         $dir = {dir_q}\r\n\
         $exe = {exe_q}\r\n\
         $msiArgs = @('/i', \"`\"$msi`\"\", \"INSTALLFOLDER=`\"$dir`\"\", '/passive', '/norestart')\r\n\
         Start-Process -FilePath 'msiexec.exe' -ArgumentList $msiArgs -Wait\r\n\
         if (Test-Path -LiteralPath $exe) {{\r\n\
             Start-Process -FilePath $exe -WorkingDirectory (Split-Path -Parent $exe)\r\n\
         }}\r\n\
         Remove-Item -LiteralPath $msi -Force\r\n\
         Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force\r\n",
        pid = pid,
        msi_q = msi_q,
        dir_q = dir_q,
        exe_q = exe_q,
    );
    std::fs::write(&script_path, script.as_bytes())?;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .context("Failed to spawn Windows MSI updater")?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = script_path;
    }
    Ok(())
}

fn spawn_windows_exe_updater(pid: u32, new_exe: &Path, target_exe: &Path) -> Result<()> {
    let script_path = std::env::temp_dir().join(format!("axylauncher_exe_update_{}.ps1", pid));
    let src_q = ps_single_quote(&new_exe.to_string_lossy());
    let dst_q = ps_single_quote(&target_exe.to_string_lossy());
    // Write UTF-8 with BOM so Windows PowerShell 5.1 handles Cyrillic/Unicode paths,
    // spaces, cross-drive moves (C:\Temp -> D:\Games), and detached sleep reliably.
    let script = format!(
        "\u{FEFF}$ErrorActionPreference = 'SilentlyContinue'\r\n\
         Wait-Process -Id {pid} -Timeout 10\r\n\
         Stop-Process -Id {pid} -Force\r\n\
         Start-Sleep -Milliseconds 400\r\n\
         $src = {src_q}\r\n\
         $dst = {dst_q}\r\n\
         $replaced = $false\r\n\
         for ($i = 0; $i -lt 30; $i++) {{\r\n\
             try {{\r\n\
                 Move-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop\r\n\
                 $replaced = $true\r\n\
                 break\r\n\
             }} catch {{\r\n\
                 try {{\r\n\
                     Copy-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop\r\n\
                     Remove-Item -LiteralPath $src -Force -ErrorAction SilentlyContinue\r\n\
                     $replaced = $true\r\n\
                     break\r\n\
                 }} catch {{\r\n\
                     Start-Sleep -Milliseconds 400\r\n\
                 }}\r\n\
             }}\r\n\
         }}\r\n\
         if ($replaced -and (Test-Path -LiteralPath $dst)) {{\r\n\
             Start-Process -FilePath $dst -WorkingDirectory (Split-Path -Parent $dst)\r\n\
         }}\r\n\
         Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force\r\n",
        pid = pid,
        src_q = src_q,
        dst_q = dst_q,
    );
    std::fs::write(&script_path, script.as_bytes())?;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .context("Failed to spawn Windows EXE updater")?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = script_path;
    }
    Ok(())
}

fn spawn_linux_appimage_updater(pid: u32, new_file: &Path, target_appimage: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(new_file, std::fs::Permissions::from_mode(0o755));
        let cmd = format!(
            "sleep 1; kill -TERM {pid} 2>/dev/null || true; sleep 1; \
             mv -f {src} {dst}; chmod +x {dst}; \
             nohup {dst} >/dev/null 2>&1 &",
            pid = pid,
            src = shell_quote(&new_file.to_string_lossy()),
            dst = shell_quote(&target_appimage.to_string_lossy()),
        );
        std::process::Command::new("sh")
            .args(["-c", &cmd])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("Failed to spawn AppImage updater")?;
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, new_file, target_appimage);
    }
    Ok(())
}

fn spawn_linux_flatpak_updater(pid: u32, bundle_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let bundle_q = shell_quote(&bundle_path.to_string_lossy());
        let host_cmd = format!(
            "sleep 1; kill -TERM {pid} 2>/dev/null || true; sleep 1; \
             flatpak install --user --or-update -y {bundle}; \
             rm -f {bundle}; \
             nohup flatpak run io.github.xeone52670v3.AxyLauncher >/dev/null 2>&1 &",
            pid = pid,
            bundle = bundle_q,
        );
        // Inside Flatpak sandbox, prefer `flatpak-spawn --host`
        let spawned = std::process::Command::new("flatpak-spawn")
            .args(["--host", "sh", "-c", &host_cmd])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if spawned.is_err() {
            std::process::Command::new("sh")
                .args(["-c", &host_cmd])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .context("Failed to spawn Flatpak updater")?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, bundle_path);
    }
    Ok(())
}

fn spawn_linux_pkg_updater(
    pid: u32,
    pkg_path: &Path,
    pkg_manager: LinuxPkgManager,
    exe_path: &Path,
) -> Result<()> {
    #[cfg(unix)]
    {
        let pkg_q = shell_quote(&pkg_path.to_string_lossy());
        let exe_q = shell_quote(&exe_path.to_string_lossy());
        let install_cmd = match pkg_manager {
            LinuxPkgManager::Pacman => format!("pacman -U --noconfirm {}", pkg_q),
            LinuxPkgManager::Apt => format!("apt-get install -y {}", pkg_q),
            LinuxPkgManager::Dnf => format!("dnf install -y {}", pkg_q),
            LinuxPkgManager::Zypper => {
                format!("zypper --non-interactive install --allow-unsigned-rpm {}", pkg_q)
            }
            LinuxPkgManager::Rpm => format!("rpm -Uvh --replacepkgs {}", pkg_q),
            LinuxPkgManager::Dpkg => format!("dpkg -i {}", pkg_q),
        };
        let install_cmd_q = shell_quote(&install_cmd);

        // Prefer graphical Polkit elevation (`pkexec`), with terminal+sudo fallback if pkexec is unavailable.
        let script = format!(
            "sleep 1; kill -TERM {pid} 2>/dev/null || true; sleep 1; \
             if command -v pkexec >/dev/null 2>&1; then \
               pkexec sh -c {icmd}; \
             elif command -v konsole >/dev/null 2>&1; then \
               konsole -e sudo sh -c {icmd}; \
             elif command -v gnome-terminal >/dev/null 2>&1; then \
               gnome-terminal --wait -- sudo sh -c {icmd}; \
             elif command -v kitty >/dev/null 2>&1; then \
               kitty sudo sh -c {icmd}; \
             elif command -v alacritty >/dev/null 2>&1; then \
               alacritty -e sudo sh -c {icmd}; \
             elif command -v xterm >/dev/null 2>&1; then \
               xterm -e sudo sh -c {icmd}; \
             fi; \
             rm -f {pkg}; \
             if [ -x {exe} ]; then nohup {exe} >/dev/null 2>&1 & \
             elif command -v axylauncher >/dev/null 2>&1; then nohup axylauncher >/dev/null 2>&1 & fi",
            pid = pid,
            icmd = install_cmd_q,
            pkg = pkg_q,
            exe = exe_q,
        );
        std::process::Command::new("sh")
            .args(["-c", &script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .with_context(|| {
                format!(
                    "Failed to spawn Linux {} package updater",
                    pkg_manager.log_name()
                )
            })?;
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, pkg_path, pkg_manager, exe_path);
    }
    Ok(())
}

fn spawn_macos_dmg_updater(pid: u32, dmg_path: &Path, app_bundle_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let dmg_q = shell_quote(&dmg_path.to_string_lossy());
        let app_q = shell_quote(&app_bundle_path.to_string_lossy());
        let cmd = format!(
            "sleep 1; kill -TERM {pid} 2>/dev/null || true; sleep 1; \
             MNT=\"/tmp/axylauncher_dmg_mount_$$\"; mkdir -p \"$MNT\"; \
             hdiutil attach {dmg} -mountpoint \"$MNT\" -nobrowse -quiet && \
             if [ -d \"$MNT/AxyLauncher.app\" ]; then \
               rm -rf {app} && ditto \"$MNT/AxyLauncher.app\" {app}; \
             fi; \
             hdiutil detach \"$MNT\" -quiet || true; rmdir \"$MNT\" 2>/dev/null || true; \
             rm -f {dmg}; \
             open {app}",
            pid = pid,
            dmg = dmg_q,
            app = app_q,
        );
        std::process::Command::new("sh")
            .args(["-c", &cmd])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("Failed to spawn macOS DMG updater")?;
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, dmg_path, app_bundle_path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_linux_distro_families_from_os_release() {
        let cachy = "NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n";
        assert_eq!(parse_os_release_distro_family(cachy), Some("arch"));

        let mint = "NAME=\"Linux Mint\"\nID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
        assert_eq!(parse_os_release_distro_family(mint), Some("debian"));

        let nobara = "NAME=\"Nobara Linux\"\nID=nobara\nID_LIKE=fedora\n";
        assert_eq!(parse_os_release_distro_family(nobara), Some("rpm"));

        let suse = "NAME=\"openSUSE Tumbleweed\"\nID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n";
        assert_eq!(parse_os_release_distro_family(suse), Some("suse"));

        let unknown = "NAME=\"CustomOS\"\nID=customos\n";
        assert_eq!(parse_os_release_distro_family(unknown), None);
    }

    #[test]
    fn matches_linux_pkg_and_arch_assets() {
        let assets = vec![
            serde_json::json!({
                "name": "AxyLauncher-0.4.3-linux-x86_64.pacman",
                "browser_download_url": "https://example.com/x64.pacman"
            }),
            serde_json::json!({
                "name": "AxyLauncher-0.4.3-linux-aarch64.pacman",
                "browser_download_url": "https://example.com/arm64.pacman"
            }),
            serde_json::json!({
                "name": "AxyLauncher-0.4.3-linux-amd64.deb",
                "browser_download_url": "https://example.com/amd64.deb"
            }),
            serde_json::json!({
                "name": "AxyLauncher-0.4.3-linux-arm64.deb",
                "browser_download_url": "https://example.com/arm64.deb"
            }),
            serde_json::json!({
                "name": "AxyLauncher-macos-arm64.dmg",
                "browser_download_url": "https://example.com/macos-arm64.dmg"
            }),
            serde_json::json!({
                "name": "AxyLauncher-macos-x86_64.dmg",
                "browser_download_url": "https://example.com/macos-x86_64.dmg"
            }),
        ];

        let arch_kind = InstallKind::LinuxPackageManager {
            pkg_manager: LinuxPkgManager::Pacman,
            exe_path: PathBuf::from("/usr/bin/axylauncher"),
        };
        assert_eq!(
            match_asset_for_kind_and_arch(&assets, &arch_kind, "x86_64").map(|m| m.0),
            Some("AxyLauncher-0.4.3-linux-x86_64.pacman".to_string())
        );
        assert_eq!(
            match_asset_for_kind_and_arch(&assets, &arch_kind, "aarch64").map(|m| m.0),
            Some("AxyLauncher-0.4.3-linux-aarch64.pacman".to_string())
        );

        let deb_kind = InstallKind::LinuxPackageManager {
            pkg_manager: LinuxPkgManager::Apt,
            exe_path: PathBuf::from("/usr/bin/axylauncher"),
        };
        assert_eq!(
            match_asset_for_kind_and_arch(&assets, &deb_kind, "x86_64").map(|m| m.0),
            Some("AxyLauncher-0.4.3-linux-amd64.deb".to_string())
        );
        assert_eq!(
            match_asset_for_kind_and_arch(&assets, &deb_kind, "aarch64").map(|m| m.0),
            Some("AxyLauncher-0.4.3-linux-arm64.deb".to_string())
        );

        let mac_kind = InstallKind::MacOsManual;
        assert_eq!(
            match_asset_for_kind_and_arch(&assets, &mac_kind, "aarch64").map(|m| m.0),
            Some("AxyLauncher-macos-arm64.dmg".to_string())
        );
        assert_eq!(
            match_asset_for_kind_and_arch(&assets, &mac_kind, "x86_64").map(|m| m.0),
            Some("AxyLauncher-macos-x86_64.dmg".to_string())
        );

        assert_eq!(
            ps_single_quote(r"D:\Игры\User's Folder\AxyLauncher.exe"),
            r"'D:\Игры\User''s Folder\AxyLauncher.exe'"
        );
    }
}
