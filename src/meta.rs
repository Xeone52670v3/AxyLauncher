use crate::models::*;
use anyhow::{anyhow, Context, Result};
use futures::stream::{self, StreamExt};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

fn resolve_image_ext(bytes: &[u8], content_type: Option<&str>, url: &str) -> Option<&'static str> {
    if let Some(ext) = crate::instance_icons::detect_image_ext(bytes) {
        return Some(ext);
    }
    if let Some(ct) = content_type {
        let mime = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        match mime.as_str() {
            "image/png" => return Some("png"),
            "image/jpeg" | "image/jpg" => return Some("jpg"),
            "image/webp" => return Some("webp"),
            "image/gif" => return Some("gif"),
            "image/svg+xml" | "image/svg" => return Some("svg"),
            "image/bmp" | "image/x-ms-bmp" => return Some("bmp"),
            "image/x-icon" | "image/vnd.microsoft.icon" => return Some("ico"),
            _ => {}
        }
    }
    let path_part = url.split('?').next().unwrap_or(url).split('#').next().unwrap_or(url);
    let ext = path_part.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("png"),
        "jpg" | "jpeg" => Some("jpg"),
        "webp" => Some("webp"),
        "gif" => Some("gif"),
        "svg" => Some("svg"),
        "bmp" => Some("bmp"),
        "ico" => Some("ico"),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct ModDownloadPlan {
    pub filename: String,
    pub url: String,
    pub required_deps: Vec<(Option<String>, Option<String>)>,
    pub incompatible_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CatalogFilter {
    pub sort_key: String,        // "relevance", "downloads", "follows", "updated", "newest", "popularity"
    pub mc_version: String,      // "" or "Все" = any
    pub loaders: Vec<String>,    // e.g. ["fabric", "quilt"] or ["iris"]
    pub category_ids: Vec<String>, // Modrinth slugs or CurseForge numeric category IDs
    pub client_side: bool,
    pub server_side: bool,
    pub open_source: bool,
}

#[derive(Debug, Clone)]
pub struct AssetVersionInfo {
    pub id: String,
    pub name: String,
    pub version_number: String,
    pub mc_versions: String,
    pub loaders: String,
    pub release_type: String,
    pub date: String,
    pub filename: String,
    pub download_url: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AssetUpdateCandidate {
    pub old_filename: String,
    pub display_name: String,
    pub provider: String,
    pub project_id: String,
    pub current_version: String,
    pub new_version: String,
    pub new_version_id: String,
    pub new_filename: String,
    pub download_url: String,
    pub was_disabled: bool,
    pub release_type: String,
}

#[derive(Debug, Clone)]
pub struct AssetUpdateCheckReport {
    pub updates: Vec<AssetUpdateCandidate>,
    pub up_to_date: usize,
    pub unrecognized: usize,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct IdentifiedAsset {
    pub provider: String,
    pub project_id: String,
    pub title: String,
    pub current_version_id: String,
    pub current_version_number: String,
}

#[derive(Debug, Clone)]
pub struct HorizonVersionCatalog {
    pub releases: Vec<HorizonRelease>,
    pub mc_versions: Vec<String>,
    pub tags_by_mc: std::collections::HashMap<String, Vec<String>>,
}

pub struct MetaClient {
    http: reqwest::Client,
    prism_base: String,
    labymod_base: String,
    optifine_base: String,
    horizon_repo: String,
    curseforge_key: String,
    horizon_cache: tokio::sync::RwLock<Option<HorizonVersionCatalog>>,
}

impl MetaClient {
    pub fn from_config(cfg: &LauncherConfig) -> Result<Self> {
        let ua = if cfg.custom_user_agent.trim().is_empty() {
            "AxyLauncher/1.0 (FreesmLauncher-Rust; Horizon-Enabled)".to_string()
        } else {
            cfg.custom_user_agent.trim().to_string()
        };
        let mut builder = reqwest::Client::builder()
            .user_agent(ua)
            .timeout(Duration::from_secs(cfg.network_timeout_secs.clamp(10, 300)));

        // proxy_mode: 0=None, 1=System (default reqwest), 2=HTTP, 3=SOCKS5
        if cfg.proxy_mode == 0 && !cfg.proxy_enabled {
            builder = builder.no_proxy();
        } else if (cfg.proxy_mode == 2 || cfg.proxy_mode == 3 || cfg.proxy_enabled)
            && !cfg.proxy_host.trim().is_empty()
        {
            let scheme = if cfg.proxy_mode == 3 || cfg.proxy_type.eq_ignore_ascii_case("SOCKS5") {
                "socks5h"
            } else {
                "http"
            };
            let proxy_url = format!("{}://{}:{}", scheme, cfg.proxy_host.trim(), cfg.proxy_port);
            if let Ok(mut proxy) = reqwest::Proxy::all(&proxy_url) {
                if !cfg.proxy_user.trim().is_empty() {
                    proxy = proxy.basic_auth(cfg.proxy_user.trim(), &cfg.proxy_pass);
                }
                builder = builder.proxy(proxy);
            }
        }

        let http = builder.build()?;
        let base_meta = if cfg.meta_url.trim().is_empty() {
            DEFAULT_FREESM_META_URL
        } else {
            cfg.meta_url.trim()
        };
        Ok(Self {
            http,
            prism_base: base_meta.trim_end_matches('/').to_string(),
            labymod_base: cfg.labymod_repo_url.trim_end_matches('/').to_string(),
            optifine_base: cfg.optifine_repo_url.trim_end_matches('/').to_string(),
            horizon_repo: cfg.horizon_repo_url.trim_end_matches('/').to_string(),
            curseforge_key: cfg.curseforge_api_key.clone(),
            horizon_cache: tokio::sync::RwLock::new(None),
        })
    }

    #[allow(dead_code)]
    pub fn new(
        prism_base: &str,
        labymod_base: &str,
        optifine_base: &str,
        horizon_repo: &str,
        curseforge_key: &str,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent("AxyLauncher/1.0 (FreesmLauncher-Rust; Horizon-Enabled)")
            .timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            prism_base: prism_base.trim_end_matches('/').to_string(),
            labymod_base: labymod_base.trim_end_matches('/').to_string(),
            optifine_base: optifine_base.trim_end_matches('/').to_string(),
            horizon_repo: horizon_repo.trim_end_matches('/').to_string(),
            curseforge_key: curseforge_key.to_string(),
            horizon_cache: tokio::sync::RwLock::new(None),
        })
    }

    pub fn curseforge_key(&self) -> &str {
        &self.curseforge_key
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub async fn fetch_prism_index(&self, uid: &str) -> Result<PrismIndex> {
        let primary_url = format!("{}/{}/index.json", self.prism_base, uid);
        if let Ok(resp) = self.http.get(&primary_url).send().await {
            if resp.status().is_success() {
                if let Ok(idx) = resp.json::<PrismIndex>().await {
                    return Ok(idx);
                }
            }
        }
        // Fallback to Prism Meta mirror if Freesm Meta is unreachable
        let fallback_url = format!("https://meta.prismlauncher.org/v1/{}/index.json", uid);
        let resp = self
            .http
            .get(&fallback_url)
            .send()
            .await
            .with_context(|| format!("Ошибка подключения к репозиторию метаданных: {}", primary_url))?
            .error_for_status()?;
        Ok(resp.json::<PrismIndex>().await?)
    }

    pub async fn fetch_prism_package(
        &self,
        uid: &str,
        version: &str,
    ) -> Result<PrismComponentPackage> {
        let primary_url = format!("{}/{}/{}.json", self.prism_base, uid, version);
        if let Ok(resp) = self.http.get(&primary_url).send().await {
            if resp.status().is_success() {
                if let Ok(pkg) = resp.json::<PrismComponentPackage>().await {
                    return Ok(pkg);
                }
            }
        }
        let fallback_url = format!("https://meta.prismlauncher.org/v1/{}/{}.json", uid, version);
        let resp = self
            .http
            .get(&fallback_url)
            .send()
            .await
            .with_context(|| format!("Ошибка загрузки пакета метаданных: {}", primary_url))?
            .error_for_status()?;
        Ok(resp.json::<PrismComponentPackage>().await?)
    }

    pub async fn fetch_minecraft_versions(&self, include_snapshots: bool) -> Result<Vec<String>> {
        let idx = self.fetch_prism_index("net.minecraft").await?;
        let versions = idx
            .versions
            .into_iter()
            .filter(|v| {
                if include_snapshots {
                    true
                } else {
                    v.r#type.as_deref() == Some("release")
                }
            })
            .map(|v| v.version)
            .collect();
        Ok(versions)
    }

    pub async fn fetch_loader_versions(
        &self,
        loader: &LoaderType,
        mc_version: &str,
    ) -> Result<Vec<String>> {
        match loader {
            LoaderType::Vanilla => Ok(vec!["Vanilla".to_string()]),
            LoaderType::Fabric => {
                let intermediary = self.fetch_prism_index("net.fabricmc.intermediary").await?;
                if !intermediary.versions.iter().any(|v| v.version == mc_version) {
                    return Ok(vec![]);
                }
                let uid = loader.prism_uid().unwrap();
                let idx = self.fetch_prism_index(uid).await?;
                Ok(idx.versions.into_iter().map(|v| v.version).collect())
            }
            LoaderType::Quilt => {
                let supported = if let Ok(hashed) = self.fetch_prism_index("org.quiltmc.hashed").await {
                    hashed.versions.iter().any(|v| v.version == mc_version)
                } else if let Ok(intermediary) = self.fetch_prism_index("net.fabricmc.intermediary").await {
                    intermediary.versions.iter().any(|v| v.version == mc_version)
                } else {
                    false
                };
                if !supported {
                    return Ok(vec![]);
                }
                let uid = loader.prism_uid().unwrap();
                let idx = self.fetch_prism_index(uid).await?;
                Ok(idx.versions.into_iter().map(|v| v.version).collect())
            }
            LoaderType::Forge | LoaderType::NeoForge | LoaderType::LiteLoader => {
                let uid = loader.prism_uid().unwrap();
                let idx = self.fetch_prism_index(uid).await?;
                let filtered: Vec<String> = idx
                    .versions
                    .into_iter()
                    .filter(|v| {
                        v.requires.iter().any(|req| {
                            req.uid == "net.minecraft"
                                && req.equals.as_deref() == Some(mc_version)
                        })
                    })
                    .map(|v| v.version)
                    .collect();
                Ok(filtered)
            }
            LoaderType::LabyMod => {
                let manifest = self.fetch_labymod_manifest().await?;
                let mut res = Vec::new();
                for v in &manifest.minecraft_versions {
                    if v.version == mc_version || v.tag == mc_version {
                        res.push(format!(
                            "LabyMod {} ({})",
                            manifest.labymod_version, manifest.commit_reference
                        ));
                    }
                }
                Ok(res)
            }
            LoaderType::OptiFine => {
                let versions = self.fetch_optifine_versions(mc_version).await?;
                Ok(versions.into_iter().map(|v| v.full_version()).collect())
            }
            LoaderType::Horizon => {
                if let Ok(cat) = self.fetch_horizon_catalog().await {
                    let mut tags = if mc_version.is_empty() || mc_version == "latest" {
                        let mut all: Vec<String> = cat
                            .releases
                            .iter()
                            .map(|r| r.tag_name.clone())
                            .collect();
                        if !all.iter().any(|t| t == "latest") {
                            all.insert(0, "latest".to_string());
                        }
                        all
                    } else if let Some(list) = cat.tags_by_mc.get(mc_version) {
                        list.clone()
                    } else {
                        cat.releases
                            .iter()
                            .map(|r| r.tag_name.clone())
                            .collect()
                    };
                    if tags.is_empty() {
                        tags.push("latest".to_string());
                    }
                    return Ok(tags);
                }
                Ok(vec!["latest".to_string()])
            }
        }
    }

    fn is_horizon_game_asset(a: &HorizonReleaseAsset) -> bool {
        let n = a.name.to_lowercase();
        n.starts_with("horizon-")
            && !n.starts_with("horizon-launcher-")
            && !n.starts_with("horizon-server-")
            && !n.starts_with("horizon-source-")
    }

    fn is_horizon_game_release(r: &HorizonRelease) -> bool {
        !r.tag_name.starts_with("launcher@")
            && !r.tag_name.starts_with("sdk-")
            && !r.tag_name.starts_with("mod-index-")
            && r.assets.iter().any(Self::is_horizon_game_asset)
    }

    /// Fetch Horizon (Minecraft on Rust — `horizon-rust/horizon`) GitHub releases across pages 1..=3
    /// so both recent `nightly*` builds and older `v0.2.x` builds are included.
    pub async fn fetch_horizon_releases(&self) -> Result<Vec<HorizonRelease>> {
        let mut all_releases: Vec<HorizonRelease> = Vec::new();
        for page in 1..=3u32 {
            let url = if self.horizon_repo.contains("per_page=") {
                if page == 1 {
                    self.horizon_repo.clone()
                } else {
                    break;
                }
            } else if self.horizon_repo.contains('?') {
                format!("{}&per_page=100&page={}", self.horizon_repo, page)
            } else {
                format!("{}?per_page=100&page={}", self.horizon_repo, page)
            };
            let resp = self
                .http
                .get(&url)
                .header("Accept", "application/vnd.github+json")
                .send()
                .await
                .with_context(|| {
                    format!(
                        "Ошибка подключения к репозиторию Horizon (Rust): {}",
                        self.horizon_repo
                    )
                })?
                .error_for_status()?;
            let batch = resp.json::<Vec<HorizonRelease>>().await?;
            let count = batch.len();
            all_releases.extend(batch);
            if count < 100 {
                break;
            }
        }
        Ok(all_releases)
    }

    /// Build & cache a catalog mapping Minecraft versions (from `sdk.json` `build.game`, e.g. `26.4.1`, `26.3`,
    /// plus `0.2.x (Legacy)` for older pre-nightly builds) to Horizon release tags.
    pub async fn fetch_horizon_catalog(&self) -> Result<HorizonVersionCatalog> {
        if let Some(cached) = self.horizon_cache.read().await.clone() {
            return Ok(cached);
        }

        let raw = self.fetch_horizon_releases().await?;
        let mut game_releases: Vec<HorizonRelease> = raw
            .iter()
            .filter(|r| Self::is_horizon_game_release(r))
            .cloned()
            .collect();
        if game_releases.is_empty() {
            game_releases = raw
                .into_iter()
                .filter(|r| !r.tag_name.trim().is_empty() && !r.assets.is_empty())
                .collect();
        }

        // Concurrently fetch `sdk.json` for releases that include it to detect exact MC version (`build.game`)
        let http = self.http.clone();
        let sdk_jobs: Vec<(usize, String)> = game_releases
            .iter()
            .enumerate()
            .filter_map(|(idx, r)| {
                r.assets
                    .iter()
                    .find(|a| a.name == "sdk.json")
                    .map(|a| (idx, a.browser_download_url.clone()))
            })
            .collect();

        let sdk_results: Vec<(usize, Option<String>)> = stream::iter(sdk_jobs)
            .map(|(idx, url)| {
                let http = http.clone();
                async move {
                    let game = match http.get(&url).send().await {
                        Ok(resp) if resp.status().is_success() => resp
                            .json::<serde_json::Value>()
                            .await
                            .ok()
                            .and_then(|v| v["build"]["game"].as_str().map(|s| s.trim().to_string()))
                            .filter(|s| !s.is_empty()),
                        _ => None,
                    };
                    (idx, game)
                }
            })
            .buffer_unordered(8)
            .collect()
            .await;

        let mut idx_to_game: std::collections::HashMap<usize, String> =
            std::collections::HashMap::new();
        for (idx, g_opt) in sdk_results {
            if let Some(g) = g_opt {
                idx_to_game.insert(idx, g);
            }
        }

        let mut mc_versions: Vec<String> = Vec::new();
        let mut tags_by_mc: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();

        for (idx, r) in game_releases.iter().enumerate() {
            let bucket = idx_to_game
                .get(&idx)
                .cloned()
                .unwrap_or_else(|| "0.2.x (Legacy)".to_string());
            if !mc_versions.contains(&bucket) {
                mc_versions.push(bucket.clone());
            }
            let entry = tags_by_mc.entry(bucket).or_default();
            if !entry.contains(&r.tag_name) {
                entry.push(r.tag_name.clone());
            }
        }

        // Keep concrete MC versions first (newest first, e.g. 26.4.1, 26.3), then 0.2.x (Legacy), then latest
        mc_versions.sort_by(|a, b| {
            let a_leg = a.contains("Legacy");
            let b_leg = b.contains("Legacy");
            match (a_leg, b_leg) {
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                _ => {
                    let va = crate::updater::parse_ver_tuple(a);
                    let vb = crate::updater::parse_ver_tuple(b);
                    vb.cmp(&va)
                }
            }
        });
        if !mc_versions.iter().any(|v| v == "latest") {
            mc_versions.push("latest".to_string());
        }

        let catalog = HorizonVersionCatalog {
            releases: game_releases,
            mc_versions,
            tags_by_mc,
        };
        *self.horizon_cache.write().await = Some(catalog.clone());
        Ok(catalog)
    }

    pub async fn fetch_horizon_mc_versions(&self) -> Vec<String> {
        match self.fetch_horizon_catalog().await {
            Ok(cat) if !cat.mc_versions.is_empty() => cat.mc_versions,
            _ => vec!["26.4.1".to_string(), "26.3".to_string(), "latest".to_string()],
        }
    }

    /// Resolve OS- and arch-appropriate Horizon game client asset for a given tag (or latest)
    pub async fn fetch_horizon_linux_asset(
        &self,
        wanted_tag: &str,
    ) -> Result<(String, HorizonReleaseAsset)> {
        let releases = match self.fetch_horizon_catalog().await {
            Ok(cat) if !cat.releases.is_empty() => cat.releases,
            _ => self.fetch_horizon_releases().await?,
        };
        let is_game_asset = Self::is_horizon_game_asset;
        let chosen = if wanted_tag.is_empty() || wanted_tag == "latest" {
            releases
                .iter()
                .find(|r| {
                    !r.tag_name.starts_with("launcher@")
                        && !r.tag_name.starts_with("sdk-")
                        && !r.tag_name.starts_with("mod-index-")
                        && r.assets.iter().any(is_game_asset)
                })
                .or_else(|| releases.iter().find(|r| !r.assets.is_empty()))
                .or_else(|| releases.first())
        } else {
            releases
                .iter()
                .find(|r| r.tag_name == wanted_tag)
                .or_else(|| releases.first())
        }
        .ok_or_else(|| anyhow!("В репозитории Horizon не найдено релизов"))?;

        let is_arm64 = cfg!(target_arch = "aarch64");
        let asset = if cfg!(target_os = "windows") {
            chosen
                .assets
                .iter()
                .find(|a| {
                    let n = a.name.to_lowercase();
                    is_game_asset(a)
                        && n.contains("windows")
                        && if is_arm64 {
                            n.contains("arm64") || n.contains("aarch64")
                        } else {
                            n.contains("x64") || n.contains("x86_64")
                        }
                })
                .or_else(|| {
                    chosen
                        .assets
                        .iter()
                        .find(|a| is_game_asset(a) && a.name.to_lowercase().contains("windows"))
                })
        } else if cfg!(target_os = "macos") {
            chosen
                .assets
                .iter()
                .find(|a| {
                    let n = a.name.to_lowercase();
                    is_game_asset(a)
                        && n.contains("macos")
                        && if is_arm64 {
                            n.contains("arm64") || n.contains("aarch64")
                        } else {
                            n.contains("x64") || n.contains("x86_64")
                        }
                })
                .or_else(|| {
                    chosen
                        .assets
                        .iter()
                        .find(|a| is_game_asset(a) && a.name.to_lowercase().contains("macos"))
                })
        } else {
            // Linux: prefer glibc client tar.gz, then musl, then AppImage, avoiding launcher/server/source
            chosen
                .assets
                .iter()
                .find(|a| {
                    let n = a.name.to_lowercase();
                    is_game_asset(a)
                        && n.contains("linux")
                        && !n.contains("musl")
                        && !n.contains("arm64")
                        && !n.contains("aarch64")
                })
                .or_else(|| {
                    chosen
                        .assets
                        .iter()
                        .find(|a| is_game_asset(a) && a.name.to_lowercase().contains("linux"))
                })
                .or_else(|| {
                    chosen.assets.iter().find(|a| {
                        let n = a.name.to_lowercase();
                        n.ends_with(".appimage") && !n.contains("arm64") && !n.contains("aarch64")
                    })
                })
        }
        .or_else(|| chosen.assets.first())
        .cloned()
        .ok_or_else(|| {
            anyhow!(
                "В релизе Horizon {} отсутствуют подходящие файлы клиента",
                chosen.tag_name
            )
        })?;

        Ok((chosen.tag_name.clone(), asset))
    }

    pub async fn fetch_labymod_manifest(&self) -> Result<LabyModLatestManifest> {
        let url = format!("{}/api/v1/manifest/production/latest.json", self.labymod_base);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .with_context(|| format!("Ошибка подключения к репозиторию LabyMod: {}", url))?
            .error_for_status()?;
        Ok(resp.json::<LabyModLatestManifest>().await?)
    }

    pub async fn fetch_labymod_libraries(&self) -> Result<LabyModLibrariesManifest> {
        let url = format!("{}/api/v1/libraries/production.json", self.labymod_base);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .with_context(|| format!("Ошибка загрузки библиотек LabyMod: {}", url))?
            .error_for_status()?;
        Ok(resp.json::<LabyModLibrariesManifest>().await?)
    }

    pub async fn fetch_labymod_version_manifest(
        &self,
        url: &str,
    ) -> Result<MojangStyleVersionJson> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("Ошибка загрузки манифеста версии LabyMod: {}", url))?
            .error_for_status()?;
        Ok(resp.json::<MojangStyleVersionJson>().await?)
    }

    pub async fn fetch_optifine_versions(
        &self,
        mc_version: &str,
    ) -> Result<Vec<OptiFineVersionEntry>> {
        let url = format!("{}/versionList", self.optifine_base);
        match self.http.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => {
                let all: Vec<OptiFineVersionEntry> = resp.json().await?;
                let mut filtered: Vec<OptiFineVersionEntry> = all
                    .into_iter()
                    .filter(|e| e.mcversion == mc_version)
                    .collect();
                filtered.reverse();
                return Ok(filtered);
            }
            _ => {}
        }

        let html = self
            .http
            .get("https://optifine.net/downloads")
            .send()
            .await?
            .text()
            .await?;
        let re = regex::Regex::new(r"OptiFine_([0-9.]+)_([A-Z_]+)_([A-Z0-9_]+)\.jar")?;
        let mut list = Vec::new();
        for cap in re.captures_iter(&html) {
            let mcv = cap[1].to_string();
            if mcv == mc_version {
                list.push(OptiFineVersionEntry {
                    mcversion: mcv,
                    of_type: cap[2].to_string(),
                    patch: cap[3].to_string(),
                    filename: cap[0].to_string(),
                    forge: None,
                });
            }
        }
        Ok(list)
    }

    pub fn optifine_download_url(&self, mc_version: &str, of_type: &str, patch: &str) -> String {
        format!(
            "{}/{}/{}/{}",
            self.optifine_base, mc_version, of_type, patch
        )
    }

    // ========================================================================
    // PRISM / FREESMLAUNCHER EXTERNAL MOD & MODPACK SOURCES
    // 1. Modrinth (Modpacks, Mods, ResourcePacks, Shaders)
    // 2. CurseForge (Modpacks & Mods)
    // 3. FTB (Feed The Beast Public Modpacks API)
    // 4. Technic Platform (Technic Search API)
    // 5. ATLauncher (ATLauncher Public Packs Repo)
    // ========================================================================

    async fn search_ftb_modpacks(&self, query: &str) -> Result<Vec<ExternalPackItem>> {
        let search_term = if query.trim().is_empty() {
            "FTB"
        } else {
            query.trim()
        };
        let url = format!(
            "https://api.modpacks.ch/public/modpack/search/15?term={}",
            urlencoding_simple(search_term)
        );
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .context("Ошибка подключения к репозиторию FTB (api.modpacks.ch)")?;
        let json: serde_json::Value = resp.json().await?;
        let pack_ids: Vec<i64> = json["packs"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_i64())
                    .take(10)
                    .collect()
            })
            .unwrap_or_default();

        let mut results = Vec::new();
        for pid in pack_ids {
            let detail_url = format!("https://api.modpacks.ch/public/modpack/{}", pid);
            if let Ok(r) = self.http.get(&detail_url).send().await {
                if let Ok(d) = r.json::<serde_json::Value>().await {
                    let title = d["name"].as_str().unwrap_or("FTB Modpack").to_string();
                    let desc = d["synopsis"]
                        .as_str()
                        .or_else(|| d["description"].as_str())
                        .unwrap_or("Официальный модпак Feed The Beast")
                        .to_string();
                    let installs = d["installs"].as_u64().unwrap_or(0);
                    let author = d["authors"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|a| a["name"].as_str())
                        .unwrap_or("FTB Team")
                        .to_string();
                    let mc_ver = d["tags"]
                        .as_array()
                        .and_then(|tags| {
                            tags.iter()
                                .filter_map(|t| t["name"].as_str())
                                .find(|n| n.starts_with("1."))
                        })
                        .unwrap_or("1.20.1")
                        .to_string();

                    let art_url = d["art"]
                        .as_array()
                        .and_then(|arr| {
                            arr.iter()
                                .find(|a| a["type"].as_str() == Some("square"))
                                .or_else(|| arr.first())
                                .and_then(|a| a["url"].as_str())
                        })
                        .unwrap_or("")
                        .to_string();

                    results.push(ExternalPackItem {
                        id: pid.to_string(),
                        provider: "FTB".to_string(),
                        title,
                        author,
                        description: desc,
                        downloads: format!("{}", installs),
                        mc_version: mc_ver,
                        loader: "Forge".to_string(),
                        download_url: None,
                        icon_url: art_url,
                    });
                }
            }
        }
        Ok(results)
    }

    async fn search_technic_modpacks(&self, query: &str) -> Result<Vec<ExternalPackItem>> {
        let search_term = if query.trim().is_empty() {
            "Tekkit"
        } else {
            query.trim()
        };
        let url = format!(
            "https://api.technicpack.net/search?q={}&build=999",
            urlencoding_simple(search_term)
        );
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .context("Ошибка подключения к репозиторию Technic Platform")?;
        let json: serde_json::Value = resp.json().await?;
        let mut results = Vec::new();
        if let Some(packs) = json["modpacks"].as_array() {
            for p in packs.iter().take(20) {
                let slug = p["slug"].as_str().unwrap_or("").to_string();
                let name = p["name"].as_str().unwrap_or(&slug).to_string();
                let icon_url = p["iconUrl"]
                    .as_str()
                    .or_else(|| p["icon"]["url"].as_str())
                    .unwrap_or("")
                    .to_string();
                results.push(ExternalPackItem {
                    id: slug.clone(),
                    provider: "Technic".to_string(),
                    title: name,
                    author: "Technic Pack".to_string(),
                    description: format!("Модпак Technic Platform (slug: {})", slug),
                    downloads: "Technic".to_string(),
                    mc_version: "1.20.1".to_string(),
                    loader: "Forge".to_string(),
                    download_url: None,
                    icon_url,
                });
            }
        }
        Ok(results)
    }

    async fn search_atlauncher_modpacks(&self, query: &str) -> Result<Vec<ExternalPackItem>> {
        let url = "https://download.nodecdn.net/containers/atl/launcher/json/packsnew.json";
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .context("Ошибка подключения к репозиторию ATLauncher")?;
        let json: serde_json::Value = resp.json().await?;
        let q_lower = query.trim().to_lowercase();
        let mut results = Vec::new();
        if let Some(arr) = json.as_array() {
            for p in arr {
                if p["type"].as_str() == Some("private") {
                    continue;
                }
                let name = p["name"].as_str().unwrap_or("").to_string();
                let desc = p["description"].as_str().unwrap_or("").to_string();
                if !q_lower.is_empty()
                    && !name.to_lowercase().contains(&q_lower)
                    && !desc.to_lowercase().contains(&q_lower)
                {
                    continue;
                }
                let id = p["id"].as_i64().unwrap_or(0).to_string();
                let mc_ver = p["versions"]
                    .as_array()
                    .and_then(|v| v.first())
                    .and_then(|v| v["minecraft"].as_str())
                    .unwrap_or("1.20.1")
                    .to_string();

                let safe_name: String = name
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_lowercase();
                let icon_url = if safe_name.is_empty() {
                    String::new()
                } else {
                    format!(
                        "https://download.nodecdn.net/containers/atl/launcher/images/{}.png",
                        safe_name
                    )
                };

                results.push(ExternalPackItem {
                    id,
                    provider: "ATLauncher".to_string(),
                    title: name,
                    author: "ATLauncher".to_string(),
                    description: desc,
                    downloads: "ATLauncher".to_string(),
                    mc_version: mc_ver,
                    loader: "Forge".to_string(),
                    download_url: None,
                    icon_url,
                });
                if results.len() >= 25 {
                    break;
                }
            }
        }
        Ok(results)
    }

    pub async fn fetch_modrinth_download(
        &self,
        project_id: &str,
        mc_version: &str,
        loader: &LoaderType,
    ) -> Result<(String, String)> {
        let plan = self
            .fetch_modrinth_download_with_deps(project_id, mc_version, loader)
            .await?;
        Ok((plan.filename, plan.url))
    }

    pub async fn fetch_modrinth_download_with_deps(
        &self,
        project_id: &str,
        mc_version: &str,
        loader: &LoaderType,
    ) -> Result<ModDownloadPlan> {
        let url = format!("https://api.modrinth.com/v2/project/{}/version", project_id);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .context("Ошибка получения версий проекта с Modrinth")?
            .error_for_status()?;
        let versions: Vec<ModrinthVersion> = resp.json().await?;

        let target_loader = match loader {
            LoaderType::Fabric => "fabric",
            LoaderType::Forge => "forge",
            LoaderType::NeoForge => "neoforge",
            LoaderType::Quilt => "quilt",
            _ => "",
        };

        let chosen = versions
            .iter()
            .find(|v| {
                let mc_ok = mc_version.is_empty() || v.game_versions.iter().any(|gv| gv == mc_version);
                let loader_ok = target_loader.is_empty()
                    || v.loaders
                        .iter()
                        .any(|l| l.eq_ignore_ascii_case(target_loader));
                mc_ok && loader_ok
            })
            .or_else(|| {
                versions
                    .iter()
                    .find(|v| v.game_versions.iter().any(|gv| gv == mc_version))
            })
            .or_else(|| versions.first())
            .context("На Modrinth не найдено файлов для этого проекта")?;

        let file = chosen
            .files
            .iter()
            .find(|f| f.primary)
            .or_else(|| chosen.files.first())
            .context("У версии проекта отсутствуют файлы")?;

        let mut required_deps = Vec::new();
        let mut incompatible_ids = Vec::new();
        for dep in &chosen.dependencies {
            match dep.dependency_type.as_str() {
                "required" => {
                    if dep.project_id.is_some() || dep.version_id.is_some() {
                        required_deps.push((dep.project_id.clone(), dep.version_id.clone()));
                    }
                }
                "incompatible" => {
                    if let Some(ref pid) = dep.project_id {
                        incompatible_ids.push(pid.clone());
                    }
                }
                _ => {}
            }
        }

        Ok(ModDownloadPlan {
            filename: file.filename.clone(),
            url: file.url.clone(),
            required_deps,
            incompatible_ids,
        })
    }

    pub async fn fetch_modrinth_version_by_id(&self, version_id: &str) -> Result<(String, String)> {
        let url = format!("https://api.modrinth.com/v2/version/{}", version_id);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .context("Ошибка получения версии зависимости с Modrinth")?
            .error_for_status()?;
        let ver: ModrinthVersion = resp.json().await?;
        let file = ver
            .files
            .iter()
            .find(|f| f.primary)
            .or_else(|| ver.files.first())
            .context("У версии зависимости отсутствуют файлы")?;
        Ok((file.filename.clone(), file.url.clone()))
    }

    /// Download official modpack artwork from Modrinth / CurseForge / FTB / Technic / ATLauncher
    /// and save into `save_dir` as `pack_<inst_id>.<ext>`.
    pub async fn fetch_external_modpack_icon(
        &self,
        provider: ExternalProvider,
        pack_id: &str,
        pack_title: &str,
        save_path_no_ext: &Path,
    ) -> Option<std::path::PathBuf> {
        let icon_url: Option<String> = match provider {
            ExternalProvider::Modrinth => {
                let url = format!("https://api.modrinth.com/v2/project/{}", pack_id);
                let json: serde_json::Value = self.http.get(&url).send().await.ok()?.json().await.ok()?;
                json["icon_url"].as_str().filter(|s| !s.is_empty()).map(String::from)
            }
            ExternalProvider::CurseForge => {
                let key = self.curseforge_key.trim();
                let url = format!("https://api.curseforge.com/v1/mods/{}", pack_id);
                let mut req = self.http.get(&url);
                if !key.is_empty() {
                    req = req.header("x-api-key", key);
                }
                let json: serde_json::Value = req.send().await.ok()?.json().await.ok()?;
                json["data"]["logo"]["url"]
                    .as_str()
                    .or_else(|| json["data"]["logo"]["thumbnailUrl"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
            }
            ExternalProvider::Ftb => {
                let url = format!(
                    "https://api.feed-the-beast.com/v1/modpacks/public/modpack/{}",
                    pack_id
                );
                let json: serde_json::Value = self.http.get(&url).send().await.ok()?.json().await.ok()?;
                json["art"].as_array().and_then(|arr| {
                    arr.iter()
                        .find(|a| a["type"].as_str() == Some("square"))
                        .or_else(|| arr.first())
                        .and_then(|a| a["url"].as_str())
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                })
            }
            ExternalProvider::Technic => {
                let url = format!("https://api.technicpack.net/modpack/{}?build=999", pack_id);
                let json: serde_json::Value = self.http.get(&url).send().await.ok()?.json().await.ok()?;
                json["icon"]["url"]
                    .as_str()
                    .or_else(|| json["logo"]["url"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
            }
            ExternalProvider::AtLauncher => {
                let safe_name: String = pack_title
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_lowercase();
                if safe_name.is_empty() {
                    None
                } else {
                    Some(format!(
                        "https://download.nodecdn.net/containers/atl/launcher/images/{}.png",
                        safe_name
                    ))
                }
            }
        };

        let icon_url = icon_url?;
        let resp = self.http.get(&icon_url).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = resp.bytes().await.ok()?;
        let ext = resolve_image_ext(&bytes, content_type.as_deref(), &icon_url)?;
        let final_path = save_path_no_ext.with_extension(ext);
        if let Some(parent) = final_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&final_path, &bytes).ok()?;
        Some(final_path)
    }

    /// Download and install a Modpack from an external provider (Modrinth .mrpack, Technic, FTB, ATLauncher, CurseForge)
    /// or from a local/remote `.mrpack` / `.zip` file, creating a ready-to-play `Instance`!
    pub async fn install_external_modpack<FLog>(
        &self,
        provider: ExternalProvider,
        pack_id: &str,
        fallback_title: &str,
        fallback_mc: &str,
        custom_group: &str,
        instances_dir: &Path,
        log_cb: FLog,
    ) -> Result<Instance>
    where
        FLog: Fn(String) + Send + Sync + 'static,
    {
        let _ = tokio::fs::create_dir_all(instances_dir).await;
        let inst_id = dir_name_from_string(fallback_title, instances_dir, None);
        let instance_mc_dir = instances_dir.join(&inst_id).join(".minecraft");
        tokio::fs::create_dir_all(&instance_mc_dir).await?;

        match provider {
            ExternalProvider::Modrinth => {
                log_cb(format!(
                    "[Modrinth Modpack] Fetching latest version of '{}' ({})...",
                    fallback_title, pack_id
                ));
                let (ver_id, ver_name, mrpack_url) = match self
                    .fetch_project_versions("Modrinth", pack_id, None)
                    .await
                {
                    Ok(vers) if !vers.is_empty() && !vers[0].download_url.is_empty() => {
                        let v = &vers[0];
                        (v.id.clone(), v.name.clone(), v.download_url.clone())
                    }
                    _ => {
                        let (_filename, url) = self
                            .fetch_modrinth_download(pack_id, "", &LoaderType::Vanilla)
                            .await?;
                        (String::new(), String::new(), url)
                    }
                };
                log_cb(format!("[Modrinth Modpack] Downloading archive {}...", mrpack_url));
                let bytes = self
                    .http
                    .get(&mrpack_url)
                    .send()
                    .await?
                    .error_for_status()?
                    .bytes()
                    .await?;

                let tmp_mrpack = instances_dir.join(&inst_id).join("pack.mrpack");
                tokio::fs::write(&tmp_mrpack, &bytes).await?;

                let mut inst = self.extract_and_install_mrpack(
                    &tmp_mrpack,
                    &inst_id,
                    fallback_title,
                    custom_group,
                    &instance_mc_dir,
                    log_cb,
                )
                .await?;
                inst.modpack_provider = "Modrinth".to_string();
                inst.modpack_id = pack_id.to_string();
                inst.modpack_version_id = ver_id;
                inst.modpack_version_name = ver_name;
                inst.last_played = Some("Готов".to_string());
                Ok(inst)
            }
            ExternalProvider::Technic => {
                log_cb(format!(
                    "[Technic Modpack] Fetching Technic metadata '{}'...",
                    pack_id
                ));
                let url = format!(
                    "https://api.technicpack.net/modpack/{}?build=999",
                    urlencoding_simple(pack_id)
                );
                let resp = self.http.get(&url).send().await?;
                let json: serde_json::Value = resp.json().await?;
                let pack_title = json["displayName"]
                    .as_str()
                    .unwrap_or(fallback_title)
                    .to_string();
                let mc_ver = json["minecraft"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(fallback_mc)
                    .to_string();

                if let Some(zip_url) = json["url"].as_str().filter(|s| !s.is_empty()) {
                    log_cb(format!(
                        "[Technic Modpack] Downloading modpack archive {}...",
                        zip_url
                    ));
                    if let Ok(r) = self.http.get(zip_url).send().await {
                        if let Ok(bytes) = r.bytes().await {
                            let tmp_zip =
                                instances_dir.join(&inst_id).join("technic.zip");
                            let _ = tokio::fs::write(&tmp_zip, &bytes).await;
                            let _ = extract_generic_zip(&tmp_zip, &instance_mc_dir);
                        }
                    }
                }

                let mut inst = Instance::new_default(
                    inst_id,
                    pack_title,
                    custom_group.to_string(),
                    mc_ver,
                    LoaderType::Forge,
                    "latest".to_string(),
                    false,
                    None,
                    "Готов",
                );
                inst.modpack_provider = "Technic".to_string();
                inst.modpack_id = pack_id.to_string();
                Ok(inst)
            }
            ExternalProvider::Ftb | ExternalProvider::CurseForge | ExternalProvider::AtLauncher => {
                log_cb(format!(
                    "[{} Modpack] Creating & configuring modpack profile '{}' (MC {})...",
                    provider.as_str(),
                    fallback_title,
                    fallback_mc
                ));

                let mut ftb_ver_id = String::new();
                let mut ftb_ver_name = String::new();
                // If FTB, fetch the manifest file list from api.modpacks.ch and download mods!
                if provider == ExternalProvider::Ftb {
                    let detail_url = format!("https://api.modpacks.ch/public/modpack/{}", pack_id);
                    if let Ok(r) = self.http.get(&detail_url).send().await {
                        if let Ok(d) = r.json::<serde_json::Value>().await {
                            if let Some( latest_ver ) = d["versions"].as_array().and_then(|a| a.last()) {
                                if let Some(vid) = latest_ver["id"].as_i64() {
                                    ftb_ver_id = vid.to_string();
                                    ftb_ver_name = latest_ver["name"].as_str().unwrap_or(&ftb_ver_id).to_string();
                                    let ver_url = format!(
                                        "https://api.modpacks.ch/public/modpack/{}/{}",
                                        pack_id, vid
                                    );
                                    if let Ok(vr) = self.http.get(&ver_url).send().await {
                                        if let Ok(vj) = vr.json::<serde_json::Value>().await {
                                            if let Some(files) = vj["files"].as_array() {
                                                log_cb(format!(
                                                    "[FTB Modpack] Found {} manifest files (downloading core mods)...",
                                                    files.len()
                                                ));
                                                let mut tasks = Vec::new();
                                                for f in files.iter().take(60) {
                                                    let path_str = f["path"].as_str().unwrap_or("./");
                                                    let name_str = f["name"].as_str().unwrap_or("");
                                                    let url_str = f["url"].as_str().unwrap_or("");
                                                    if !name_str.is_empty() && !url_str.is_empty() {
                                                        let clean_p = path_str.trim_start_matches("./").trim_start_matches('/');
                                                        let combined = if clean_p.is_empty() {
                                                            name_str.to_string()
                                                        } else {
                                                            format!("{}/{}", clean_p.trim_end_matches('/'), name_str)
                                                        };
                                                        if let Some(dest) = safe_join_under(&instance_mc_dir, &combined) {
                                                            tasks.push((url_str.to_string(), dest));
                                                        }
                                                    }
                                                }
                                                self.download_modpack_files(tasks).await;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let mut inst = Instance::new_default(
                    inst_id,
                    fallback_title.to_string(),
                    custom_group.to_string(),
                    if fallback_mc.is_empty() {
                        "1.20.1".to_string()
                    } else {
                        fallback_mc.to_string()
                    },
                    LoaderType::Forge,
                    "latest".to_string(),
                    false,
                    None,
                    "Готов",
                );
                inst.modpack_provider = provider.as_str().to_string();
                inst.modpack_id = pack_id.to_string();
                inst.modpack_version_id = ftb_ver_id;
                inst.modpack_version_name = ftb_ver_name;
                Ok(inst)
            }
        }
    }

    /// Import a local or remote `.mrpack` / `.zip` archive directly
    pub async fn import_modpack_from_path_or_url<FLog>(
        &self,
        path_or_url: &str,
        custom_name: &str,
        custom_group: &str,
        instances_dir: &Path,
        log_cb: FLog,
    ) -> Result<Instance>
    where
        FLog: Fn(String) + Send + Sync + 'static,
    {
        let clean = path_or_url.trim();
        if clean.is_empty() {
            return Err(anyhow!("Укажите путь к файлу (.mrpack / .zip) или прямую URL-ссылку"));
        }

        let _ = tokio::fs::create_dir_all(instances_dir).await;
        let seed_name = if !custom_name.trim().is_empty() {
            custom_name.trim().to_string()
        } else {
            Path::new(clean)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Imported Pack")
                .to_string()
        };
        let inst_id = dir_name_from_string(&seed_name, instances_dir, None);
        let instance_mc_dir = instances_dir.join(&inst_id).join(".minecraft");
        tokio::fs::create_dir_all(&instance_mc_dir).await?;

        let archive_path = if clean.starts_with("http://") || clean.starts_with("https://") {
            log_cb(format!("[Import] Downloading modpack archive from URL: {}...", clean));
            let bytes = self
                .http
                .get(clean)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?;
            let tmp = instances_dir
                .join(&inst_id)
                .join("imported_pack.mrpack");
            tokio::fs::write(&tmp, &bytes).await?;
            tmp
        } else {
            let p = Path::new(clean).to_path_buf();
            if !p.exists() {
                return Err(anyhow!("Файл не найден: {}", clean));
            }
            p
        };

        self.extract_and_install_mrpack(
            &archive_path,
            &inst_id,
            custom_name,
            custom_group,
            &instance_mc_dir,
            log_cb,
        )
        .await
    }

    async fn extract_and_install_mrpack<FLog>(
        &self,
        archive_path: &Path,
        inst_id: &str,
        fallback_title: &str,
        custom_group: &str,
        instance_mc_dir: &Path,
        log_cb: FLog,
    ) -> Result<Instance>
    where
        FLog: Fn(String) + Send + Sync + 'static,
    {
        let mut mc_version = "1.21.1".to_string();
        let mut loader = LoaderType::Fabric;
        let mut loader_version = "latest".to_string();
        let mut pack_name = fallback_title.to_string();
        let mut file_downloads: Vec<(String, std::path::PathBuf)> = Vec::new();

        {
            let file = std::fs::File::open(archive_path)?;
            let mut zip = zip::ZipArchive::new(file)?;

            // Check if `modrinth.index.json` exists (.mrpack format)
            if let Ok(mut idx_entry) = zip.by_name("modrinth.index.json") {
                let mut json_str = String::new();
                idx_entry.read_to_string(&mut json_str)?;
                if let Ok(mr_idx) = serde_json::from_str::<MrpackIndexJson>(&json_str) {
                    if !mr_idx.name.trim().is_empty() && (pack_name.is_empty() || pack_name == "Новая сборка") {
                        pack_name = mr_idx.name.clone();
                    }
                    if let Some(mcv) = mr_idx.dependencies.get("minecraft") {
                        mc_version = mcv.clone();
                    }
                    if let Some(fv) = mr_idx.dependencies.get("fabric-loader") {
                        loader = LoaderType::Fabric;
                        loader_version = fv.clone();
                    } else if let Some(qv) = mr_idx.dependencies.get("quilt-loader") {
                        loader = LoaderType::Quilt;
                        loader_version = qv.clone();
                    } else if let Some(nfv) = mr_idx.dependencies.get("neoforge") {
                        loader = LoaderType::NeoForge;
                        loader_version = nfv.clone();
                    } else if let Some(fgv) = mr_idx.dependencies.get("forge") {
                        loader = LoaderType::Forge;
                        loader_version = fgv.clone();
                    }

                    for f in mr_idx.files {
                        if let Some(url) = f.downloads.first() {
                            if let Some(dest) = safe_join_under(instance_mc_dir, &f.path) {
                                file_downloads.push((url.clone(), dest));
                            }
                        }
                    }
                }
            }

            // Extract `overrides/` or `client-overrides/` or top-level files
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i)?;
                if entry.is_dir() {
                    continue;
                }
                let name = entry.name().to_string();
                let rel = if let Some(stripped) = name.strip_prefix("overrides/") {
                    Some(stripped)
                } else if let Some(stripped) = name.strip_prefix("client-overrides/") {
                    Some(stripped)
                } else if name != "modrinth.index.json" && name != "manifest.json" {
                    Some(name.as_str())
                } else {
                    None
                };

                if let Some(rel_path) = rel.filter(|s| !s.is_empty()) {
                    let Some(out_path) = safe_join_under(instance_mc_dir, rel_path) else {
                        continue;
                    };
                    if let Some(parent) = out_path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Ok(mut out_file) = std::fs::File::create(&out_path) {
                        let _ = std::io::copy(&mut entry, &mut out_file);
                    }
                }
            }
        }

        if !file_downloads.is_empty() {
            log_cb(format!(
                "[Modpack] Downloading {} mods & assets for '{}' (MC {} | {} {})...",
                file_downloads.len(),
                pack_name,
                mc_version,
                loader.as_str(),
                loader_version
            ));
            self.download_modpack_files(file_downloads).await;
        }

        Ok(Instance::new_default(
            inst_id.to_string(),
            if pack_name.trim().is_empty() {
                format!("Pack {}", mc_version)
            } else {
                pack_name
            },
            custom_group.trim().to_string(),
            mc_version,
            loader,
            loader_version,
            false,
            None,
            "Готов",
        ))
    }

    /// Fetch the primary file `(filename, download_url)` for a specific Modrinth version_id or CurseForge file_id.
    pub async fn fetch_specific_version_download(
        &self,
        provider: &str,
        project_id: &str,
        version_id: &str,
    ) -> Result<(String, String)> {
        if provider.eq_ignore_ascii_case("CurseForge") {
            let url = format!(
                "https://api.curseforge.com/v1/mods/{}/files/{}",
                project_id, version_id
            );
            let resp = self
                .http
                .get(&url)
                .header("x-api-key", &self.curseforge_key)
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(anyhow!("CurseForge file lookup HTTP {}", resp.status()));
            }
            let json: serde_json::Value = resp.json().await?;
            let data = &json["data"];
            let filename = data["fileName"]
                .as_str()
                .unwrap_or("file.jar")
                .to_string();
            let dl_url = data["downloadUrl"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .ok_or_else(|| anyhow!("CurseForge blocked direct download for this file"))?;
            return Ok((filename, dl_url));
        }

        let url = format!("https://api.modrinth.com/v2/version/{}", version_id);
        let resp = self.http.get(&url).send().await?;
        if !resp.status().is_success() {
            return Err(anyhow!("Modrinth version lookup HTTP {}", resp.status()));
        }
        let v: serde_json::Value = resp.json().await?;
        let files = v["files"]
            .as_array()
            .ok_or_else(|| anyhow!("No files in Modrinth version {}", version_id))?;
        let chosen = files
            .iter()
            .find(|f| f["primary"].as_bool().unwrap_or(false))
            .or_else(|| files.first())
            .ok_or_else(|| anyhow!("Empty file list in Modrinth version {}", version_id))?;
        let filename = chosen["filename"]
            .as_str()
            .unwrap_or("asset.jar")
            .to_string();
        let dl_url = chosen["url"]
            .as_str()
            .ok_or_else(|| anyhow!("Missing download URL in Modrinth version"))?
            .to_string();
        Ok((filename, dl_url))
    }

    /// Update or rollback an existing modpack instance to a specific version_id while preserving `saves/`.
    pub async fn apply_modpack_version_to_dir<FLog>(
        &self,
        provider: &str,
        pack_id: &str,
        version_id: &str,
        inst_id: &str,
        inst_name: &str,
        inst_group: &str,
        instance_mc_dir: &Path,
        log_cb: FLog,
    ) -> Result<Option<(String, LoaderType, String)>>
    where
        FLog: Fn(String) + Send + Sync + 'static,
    {
        // Clear old mods before applying new modpack version (preserves saves/, screenshots/, options.txt)
        let mods_dir = instance_mc_dir.join("mods");
        if mods_dir.is_dir() {
            let _ = tokio::fs::remove_dir_all(&mods_dir).await;
            let _ = tokio::fs::create_dir_all(&mods_dir).await;
        }

        if provider.eq_ignore_ascii_case("FTB") {
            let ver_url = format!(
                "https://api.modpacks.ch/public/modpack/{}/{}",
                pack_id, version_id
            );
            let resp = self.http.get(&ver_url).send().await?;
            let vj: serde_json::Value = resp.json().await?;
            if let Some(files) = vj["files"].as_array() {
                log_cb(format!(
                    "[FTB Modpack] Downloading {} files for version {}...",
                    files.len(),
                    version_id
                ));
                let mut tasks = Vec::new();
                for f in files.iter().take(120) {
                    let path_str = f["path"].as_str().unwrap_or("./");
                    let name_str = f["name"].as_str().unwrap_or("");
                    let url_str = f["url"].as_str().unwrap_or("");
                    if !name_str.is_empty() && !url_str.is_empty() {
                        let clean_p = path_str.trim_start_matches("./").trim_start_matches('/');
                        let combined = if clean_p.is_empty() {
                            name_str.to_string()
                        } else {
                            format!("{}/{}", clean_p.trim_end_matches('/'), name_str)
                        };
                        if let Some(dest) = safe_join_under(instance_mc_dir, &combined) {
                            tasks.push((url_str.to_string(), dest));
                        }
                    }
                }
                self.download_modpack_files(tasks).await;
            }
            return Ok(None);
        }

        let (filename, dl_url) = self
            .fetch_specific_version_download(provider, pack_id, version_id)
            .await?;
        log_cb(format!(
            "[Modpack] Downloading version archive {}...",
            filename
        ));
        let mut req = self.http.get(&dl_url);
        if provider.eq_ignore_ascii_case("CurseForge") && !self.curseforge_key.is_empty() {
            req = req.header("x-api-key", &self.curseforge_key);
        }
        let bytes = req.send().await?.error_for_status()?.bytes().await?;
        let safe_archive_name = Path::new(&filename)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .unwrap_or("modpack_version.mrpack");
        let tmp_archive = instance_mc_dir
            .parent()
            .unwrap_or(instance_mc_dir)
            .join(safe_archive_name);
        tokio::fs::write(&tmp_archive, &bytes).await?;

        let parsed = self
            .extract_and_install_mrpack(
                &tmp_archive,
                inst_id,
                inst_name,
                inst_group,
                instance_mc_dir,
                log_cb,
            )
            .await?;
        let _ = tokio::fs::remove_file(&tmp_archive).await;
        Ok(Some((
            parsed.mc_version,
            parsed.loader,
            parsed.loader_version,
        )))
    }

    pub async fn search_external_asset(
        &self,
        provider: ExternalProvider,
        kind: AssetKind,
        query: &str,
        mc_version: Option<&str>,
        loader: Option<&LoaderType>,
    ) -> Result<Vec<ExternalPackItem>> {
        match provider {
            ExternalProvider::Modrinth => {
                self.search_modrinth_by_type(query, kind.modrinth_type(), mc_version, loader)
                    .await
            }
            ExternalProvider::CurseForge => {
                self.search_curseforge_by_class(query, kind.curseforge_class_id(), mc_version)
                    .await
            }
            ExternalProvider::Ftb => self.search_ftb_modpacks(query).await,
            ExternalProvider::Technic => self.search_technic_modpacks(query).await,
            ExternalProvider::AtLauncher => self.search_atlauncher_modpacks(query).await,
        }
    }

    pub async fn search_curseforge_by_class(
        &self,
        query: &str,
        class_id: &str,
        mc_version: Option<&str>,
    ) -> Result<Vec<ExternalPackItem>> {
        let mut req = self
            .http
            .get("https://api.curseforge.com/v1/mods/search")
            .header("x-api-key", &self.curseforge_key)
            .header("Accept", "application/json")
            .query(&[
                ("gameId", "432"),
                ("classId", class_id),
                ("pageSize", "24"),
                ("sortField", "2"),
                ("sortOrder", "desc"),
            ]);
        let clean_q = query.trim();
        if !clean_q.is_empty() {
            req = req.query(&[("searchFilter", clean_q)]);
        }
        if class_id != "4471" && class_id != "17" {
            if let Some(v) = mc_version.filter(|s| !s.is_empty()) {
                req = req.query(&[("gameVersion", v)]);
            }
        }

        if let Ok(resp) = req.send().await {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<serde_json::Value>().await {
                    if let Some(arr) = json["data"].as_array() {
                        let mut out = Vec::new();
                        for item in arr {
                            let id = item["id"].as_i64().unwrap_or(0).to_string();
                            let title = item["name"].as_str().unwrap_or("CurseForge").to_string();
                            let summary = item["summary"].as_str().unwrap_or("").to_string();
                            let downloads = item["downloadCount"].as_u64().unwrap_or(0);
                            let author = item["authors"]
                                .as_array()
                                .and_then(|a| a.first())
                                .and_then(|a| a["name"].as_str())
                                .unwrap_or("CurseForge")
                                .to_string();
                            let latest_file = item["latestFiles"].as_array().and_then(|a| a.last());
                            let dl_url = latest_file
                                .and_then(|f| f["downloadUrl"].as_str())
                                .map(|s| s.to_string());
                            let mc_ver = latest_file
                                .and_then(|f| f["gameVersions"].as_array())
                                .and_then(|gv| {
                                    gv.iter()
                                        .filter_map(|v| v.as_str())
                                        .find(|v| v.starts_with("1."))
                                })
                                .unwrap_or("1.20.1")
                                .to_string();

                            let icon_url = item["logo"]["thumbnailUrl"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .or_else(|| item["logo"]["url"].as_str().filter(|s| !s.is_empty()))
                                .or_else(|| {
                                    item["screenshots"]
                                        .as_array()
                                        .and_then(|arr| arr.first())
                                        .and_then(|s| {
                                            s["thumbnailUrl"]
                                                .as_str()
                                                .filter(|u| !u.is_empty())
                                                .or_else(|| s["url"].as_str().filter(|u| !u.is_empty()))
                                        })
                                })
                                .unwrap_or("")
                                .to_string();

                            out.push(ExternalPackItem {
                                id,
                                provider: "CurseForge".to_string(),
                                title,
                                author,
                                description: summary,
                                downloads: format!("{}", downloads),
                                mc_version: mc_ver,
                                loader: "CurseForge".to_string(),
                                download_url: dl_url,
                                icon_url,
                            });
                        }
                        if !out.is_empty() {
                            return Ok(out);
                        }
                    }
                }
            }
        }

        let fallback_type = match class_id {
            "4471" => "modpack",
            "12" => "resourcepack",
            "6552" => "shader",
            "6945" | "17" => "datapack",
            _ => "mod",
        };
        let mut fallback = self
            .search_modrinth_by_type(query, fallback_type, mc_version, None)
            .await?;
        for item in &mut fallback {
            item.provider = "Modrinth (Mirror)".to_string();
        }
        Ok(fallback)
    }

    pub async fn search_modrinth_by_type(
        &self,
        query: &str,
        project_type: &str,
        mc_version: Option<&str>,
        loader: Option<&LoaderType>,
    ) -> Result<Vec<ExternalPackItem>> {
        let mut facets = vec![format!("[\"project_type:{}\"]", project_type)];
        if project_type != "modpack" {
            if let Some(v) = mc_version.filter(|s| !s.is_empty()) {
                facets.push(format!("[\"versions:{}\"]", v));
            }
            if project_type == "mod" {
                if let Some(l) = loader {
                    let l_str = match l {
                        LoaderType::Fabric => Some("fabric"),
                        LoaderType::Forge => Some("forge"),
                        LoaderType::NeoForge => Some("neoforge"),
                        LoaderType::Quilt => Some("quilt"),
                        LoaderType::LiteLoader => Some("liteloader"),
                        _ => None,
                    };
                    if let Some(ls) = l_str {
                        facets.push(format!("[\"categories:{}\"]", ls));
                    }
                }
            }
        }
        let facets_param = format!("[{}]", facets.join(","));
        let resp = self
            .http
            .get("https://api.modrinth.com/v2/search")
            .query(&[("query", query), ("limit", "25"), ("facets", &facets_param)])
            .send()
            .await
            .context("Ошибка запроса к Modrinth API")?
            .error_for_status()?;
        let data = resp.json::<ModrinthSearchResponse>().await?;

        let items = data
            .hits
            .into_iter()
            .map(|h| {
                let detected_mc = h
                    .versions
                    .iter()
                    .rev()
                    .find(|v| v.starts_with("1."))
                    .or_else(|| h.versions.last())
                    .cloned()
                    .unwrap_or_else(|| "1.21.1".to_string());
                let detected_loader = if h.categories.iter().any(|c| c == "neoforge") {
                    "NeoForge"
                } else if h.categories.iter().any(|c| c == "forge") {
                    "Forge"
                } else if h.categories.iter().any(|c| c == "quilt") {
                    "Quilt"
                } else {
                    "Fabric"
                };
                ExternalPackItem {
                    id: h.project_id,
                    provider: "Modrinth".to_string(),
                    title: h.title,
                    author: h.author,
                    description: h.description,
                    downloads: format!("{}", h.downloads),
                    mc_version: detected_mc,
                    loader: detected_loader.to_string(),
                    download_url: None,
                    icon_url: h.icon_url.unwrap_or_default(),
                }
            })
            .collect();
        Ok(items)
    }

    /// Search Modrinth with full FreesmLauncher-style filters (sort, MC version, loader, category, side, open-source)
    pub async fn search_modrinth_filtered(
        &self,
        query: &str,
        project_type: &str,
        filter: &CatalogFilter,
    ) -> Result<Vec<ExternalPackItem>> {
        let mut facets = vec![format!("[\"project_type:{}\"]", project_type)];
        let mc_clean = filter.mc_version.trim();
        if !mc_clean.is_empty() && mc_clean != "Все" && mc_clean != "All" {
            facets.push(format!("[\"versions:{}\"]", mc_clean));
        }
        if !filter.loaders.is_empty() {
            let parts: Vec<String> = filter
                .loaders
                .iter()
                .map(|l| format!("\"categories:{}\"", l.trim().to_ascii_lowercase()))
                .collect();
            facets.push(format!("[{}]", parts.join(",")));
        }
        for cat in &filter.category_ids {
            let c = cat.trim().to_ascii_lowercase();
            // Skip numeric CurseForge category IDs if somehow passed to Modrinth
            if !c.is_empty() && !c.chars().all(|ch| ch.is_ascii_digit()) {
                facets.push(format!("[\"categories:{}\"]", c));
            }
        }
        if filter.client_side && !filter.server_side {
            facets.push("[\"client_side:required\",\"client_side:optional\"]".to_string());
        } else if filter.server_side && !filter.client_side {
            facets.push("[\"server_side:required\",\"server_side:optional\"]".to_string());
        }
        if filter.open_source {
            facets.push("[\"open_source:true\"]".to_string());
        }

        let index_str = match filter.sort_key.as_str() {
            "downloads" => "downloads",
            "updated" => "updated",
            "newest" => "newest",
            "follows" => "follows",
            _ => "relevance",
        };
        let facets_param = format!("[{}]", facets.join(","));
        let resp = self
            .http
            .get("https://api.modrinth.com/v2/search")
            .query(&[
                ("query", query),
                ("limit", "25"),
                ("index", index_str),
                ("facets", &facets_param),
            ])
            .send()
            .await
            .context("Modrinth API search error")?
            .error_for_status()?;
        let data = resp.json::<ModrinthSearchResponse>().await?;

        let items = data
            .hits
            .into_iter()
            .map(|h| {
                let detected_mc = h
                    .versions
                    .iter()
                    .rev()
                    .find(|v| v.starts_with("1."))
                    .or_else(|| h.versions.last())
                    .cloned()
                    .unwrap_or_else(|| "1.21.1".to_string());
                let detected_loader = if h.categories.iter().any(|c| c == "neoforge") {
                    "NeoForge"
                } else if h.categories.iter().any(|c| c == "forge") {
                    "Forge"
                } else if h.categories.iter().any(|c| c == "quilt") {
                    "Quilt"
                } else {
                    "Fabric"
                };
                ExternalPackItem {
                    id: h.project_id,
                    provider: "Modrinth".to_string(),
                    title: h.title,
                    author: h.author,
                    description: h.description,
                    downloads: format!("{}", h.downloads),
                    mc_version: detected_mc,
                    loader: detected_loader.to_string(),
                    download_url: None,
                    icon_url: h.icon_url.unwrap_or_default(),
                }
            })
            .collect();
        Ok(items)
    }

    /// Search CurseForge with FreesmLauncher-style filters
    pub async fn search_curseforge_filtered(
        &self,
        query: &str,
        class_id: u32,
        filter: &CatalogFilter,
    ) -> Result<Vec<ExternalPackItem>> {
        let key = self.curseforge_key.trim();
        let mc_clean = filter.mc_version.trim();
        let mc_opt = if !mc_clean.is_empty() && mc_clean != "Все" && mc_clean != "All" {
            Some(mc_clean)
        } else {
            None
        };
        if !key.is_empty() {
            let mut params: Vec<(&str, String)> = vec![
                ("gameId", "432".to_string()),
                ("classId", class_id.to_string()),
                ("pageSize", "25".to_string()),
            ];
            let sort_field = match filter.sort_key.as_str() {
                "downloads" => "6",  // TotalDownloads
                "updated" => "3",    // LastUpdated
                "newest" => "11",    // ReleasedDate
                "relevance" => "1",  // Featured
                _ => "2",            // Popularity
            };
            params.push(("sortField", sort_field.to_string()));
            params.push(("sortOrder", "desc".to_string()));
            if !query.trim().is_empty() {
                params.push(("searchFilter", query.trim().to_string()));
            }
            if let Some(v) = mc_opt {
                params.push(("gameVersion", v.to_string()));
            }
            let ld_type = filter
                .loaders
                .first()
                .and_then(|l| match l.trim().to_ascii_lowercase().as_str() {
                    "forge" => Some("1"),
                    "fabric" => Some("4"),
                    "quilt" => Some("5"),
                    "neoforge" => Some("6"),
                    _ => None,
                });
            if let Some(lt) = ld_type {
                params.push(("modLoaderType", lt.to_string()));
            }
            let cf_cats: Vec<String> = filter
                .category_ids
                .iter()
                .filter_map(|c| {
                    let trimmed = c.trim();
                    if trimmed.chars().all(|ch| ch.is_ascii_digit()) && !trimmed.is_empty() {
                        Some(trimmed.to_string())
                    } else {
                        // Map Modrinth slug to CurseForge category ID when searching "Оба"
                        match (class_id, trimmed) {
                            (6, "adventure") => Some("422".to_string()),
                            (6, "technology") => Some("423".to_string()),
                            (6, "magic") => Some("419".to_string()),
                            (6, "library") => Some("421".to_string()),
                            (6, "storage") => Some("420".to_string()),
                            (6, "food") => Some("436".to_string()),
                            (6, "mobs") => Some("414".to_string()),
                            (6, "worldgen") => Some("406".to_string()),
                            (6, "decoration") => Some("424".to_string()),
                            (6, "equipment") => Some("434".to_string()),
                            (6, "utility") => Some("435".to_string()),
                            (6, "optimization") => Some("467".to_string()),
                            (4471, "adventure") => Some("4475".to_string()),
                            (4471, "technology") => Some("4472".to_string()),
                            (4471, "magic") => Some("4473".to_string()),
                            (4471, "quests") => Some("4478".to_string()),
                            (4471, "challenging") => Some("4479".to_string()),
                            (4471, "lightweight") => Some("4481".to_string()),
                            (4471, "combat") => Some("4483".to_string()),
                            (4471, "multiplayer") => Some("4484".to_string()),
                            (12, "vanilla-like") => Some("403".to_string()),
                            (12, "modded") => Some("4465".to_string()),
                            (6552, "realistic") => Some("6553".to_string()),
                            (6552, "fantasy") => Some("6554".to_string()),
                            (6552, "vanilla-like") => Some("6555".to_string()),
                            (6945, "adventure") => Some("6946".to_string()),
                            (6945, "magic") => Some("6948".to_string()),
                            (6945, "technology") => Some("6949".to_string()),
                            (6945, "utility") => Some("6950".to_string()),
                            (6945, "worldgen") => Some("6951".to_string()),
                            _ => None,
                        }
                    }
                })
                .collect();
            if cf_cats.len() == 1 {
                params.push(("categoryId", cf_cats[0].clone()));
            } else if cf_cats.len() > 1 {
                params.push(("categoryIds", format!("[{}]", cf_cats.join(","))));
            }
            if let Ok(resp) = self
                .http
                .get("https://api.curseforge.com/v1/mods/search")
                .header("x-api-key", key)
                .query(&params)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(json) = resp.json::<serde_json::Value>().await {
                        if let Some(arr) = json["data"].as_array() {
                            let mut out = Vec::new();
                            for item in arr {
                                let id = item["id"].as_i64().unwrap_or(0).to_string();
                                let title = item["name"].as_str().unwrap_or("").to_string();
                                let summary = item["summary"].as_str().unwrap_or("").to_string();
                                let downloads = item["downloadCount"].as_u64().unwrap_or(0);
                                let author = item["authors"]
                                    .as_array()
                                    .and_then(|a| a.first())
                                    .and_then(|a| a["name"].as_str())
                                    .unwrap_or("CurseForge")
                                    .to_string();
                                let mc_ver = item["latestFiles"]
                                    .as_array()
                                    .and_then(|f| f.first())
                                    .and_then(|f| f["gameVersions"].as_array())
                                    .and_then(|gv| {
                                        gv.iter()
                                            .filter_map(|v| v.as_str())
                                            .find(|v| v.starts_with("1."))
                                    })
                                    .unwrap_or("1.20.1")
                                    .to_string();
                                let icon_url = item["logo"]["thumbnailUrl"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .or_else(|| item["logo"]["url"].as_str().filter(|s| !s.is_empty()))
                                    .or_else(|| {
                                        item["screenshots"]
                                            .as_array()
                                            .and_then(|arr| arr.first())
                                            .and_then(|s| {
                                                s["thumbnailUrl"]
                                                    .as_str()
                                                    .filter(|u| !u.is_empty())
                                                    .or_else(|| s["url"].as_str().filter(|u| !u.is_empty()))
                                            })
                                    })
                                    .unwrap_or("")
                                    .to_string();
                                out.push(ExternalPackItem {
                                    id,
                                    provider: "CurseForge".to_string(),
                                    title,
                                    author,
                                    description: summary,
                                    downloads: format!("{}", downloads),
                                    mc_version: mc_ver,
                                    loader: "CurseForge".to_string(),
                                    download_url: None,
                                    icon_url,
                                });
                            }
                            if !out.is_empty() {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        }
        self.search_curseforge_by_class(query, &class_id.to_string(), mc_opt).await
    }

    /// Fetch available versions for any Modrinth / CurseForge / FTB project (mods, modpacks, resourcepacks, shaders, datapacks, worlds)
    pub async fn fetch_project_versions(
        &self,
        provider: &str,
        project_id: &str,
        mc_version_filter: Option<&str>,
    ) -> Result<Vec<AssetVersionInfo>> {
        if provider == "CurseForge" {
            let key = self.curseforge_key.trim();
            if key.is_empty() {
                return Err(anyhow!("CurseForge API key is required"));
            }
            let url = format!("https://api.curseforge.com/v1/mods/{}/files", project_id);
            let mut params: Vec<(&str, String)> = vec![("pageSize", "40".to_string())];
            if let Some(mc) = mc_version_filter.filter(|s| !s.is_empty() && *s != "Все" && *s != "All") {
                params.push(("gameVersion", mc.to_string()));
            }
            let resp = self
                .http
                .get(&url)
                .header("x-api-key", key)
                .query(&params)
                .send()
                .await?
                .error_for_status()?;
            let json: serde_json::Value = resp.json().await?;
            let mut out = Vec::new();
            if let Some(arr) = json["data"].as_array() {
                for f in arr {
                    let id = f["id"].as_i64().unwrap_or(0).to_string();
                    let name = f["displayName"]
                        .as_str()
                        .or_else(|| f["fileName"].as_str())
                        .unwrap_or("File")
                        .to_string();
                    let fname = f["fileName"].as_str().unwrap_or("file.jar").to_string();
                    let dl_url = f["downloadUrl"].as_str().unwrap_or("").to_string();
                    if dl_url.is_empty() {
                        continue;
                    }
                    let gv: Vec<String> = f["gameVersions"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mc_vers: Vec<String> = gv.iter().filter(|v| v.starts_with("1.") || v.starts_with("2")).cloned().collect();
                    let loaders: Vec<String> = gv.iter().filter(|v| !v.starts_with("1.") && !v.starts_with("2")).cloned().collect();
                    let rtype = match f["releaseType"].as_i64().unwrap_or(1) {
                        2 => "Beta",
                        3 => "Alpha",
                        _ => "Release",
                    };
                    let date = f["fileDate"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(10)
                        .collect();
                    out.push(AssetVersionInfo {
                        id,
                        name: name.clone(),
                        version_number: name,
                        mc_versions: mc_vers.join(", "),
                        loaders: loaders.join(", "),
                        release_type: rtype.to_string(),
                        date,
                        filename: fname,
                        download_url: dl_url,
                    });
                }
            }
            return Ok(out);
        }

        if provider == "FTB" {
            let url = format!("https://api.modpacks.ch/public/modpack/{}", project_id);
            let json: serde_json::Value = self.http.get(&url).send().await?.error_for_status()?.json().await?;
            let mut out = Vec::new();
            if let Some(vers) = json["versions"].as_array() {
                for v in vers.iter().rev().take(30) {
                    let id = v["id"].as_i64().unwrap_or(0).to_string();
                    let name = v["name"].as_str().unwrap_or(&id).to_string();
                    let rtype = v["type"].as_str().unwrap_or("Release").to_string();
                    out.push(AssetVersionInfo {
                        id: id.clone(),
                        name: name.clone(),
                        version_number: name,
                        mc_versions: String::new(),
                        loaders: "FTB".to_string(),
                        release_type: rtype,
                        date: String::new(),
                        filename: format!("ftb-{}-{}.json", project_id, id),
                        download_url: format!("https://api.modpacks.ch/public/modpack/{}/{}", project_id, id),
                    });
                }
            }
            return Ok(out);
        }

        // Default: Modrinth
        let url = format!("https://api.modrinth.com/v2/project/{}/version", project_id);
        let resp = self.http.get(&url).send().await?.error_for_status()?;
        let json: serde_json::Value = resp.json().await?;
        let mut out = Vec::new();
        if let Some(arr) = json.as_array() {
            for v in arr.iter().take(50) {
                let id = v["id"].as_str().unwrap_or("").to_string();
                let name = v["name"].as_str().unwrap_or("").to_string();
                let ver_num = v["version_number"].as_str().unwrap_or(&name).to_string();
                let gv: Vec<String> = v["game_versions"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                if let Some(mc) = mc_version_filter.filter(|s| !s.is_empty() && *s != "Все" && *s != "All") {
                    if !gv.is_empty() && !gv.iter().any(|x| x == mc) {
                        continue;
                    }
                }
                let loaders: Vec<String> = v["loaders"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let rtype = match v["version_type"].as_str().unwrap_or("release") {
                    "beta" => "Beta",
                    "alpha" => "Alpha",
                    _ => "Release",
                };
                let date = v["date_published"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(10)
                    .collect();
                let file_obj = v["files"]
                    .as_array()
                    .and_then(|fs| fs.iter().find(|f| f["primary"].as_bool() == Some(true)).or_else(|| fs.first()));
                let (fname, dl_url) = match file_obj {
                    Some(f) => (
                        f["filename"].as_str().unwrap_or("file.jar").to_string(),
                        f["url"].as_str().unwrap_or("").to_string(),
                    ),
                    None => continue,
                };
                if dl_url.is_empty() {
                    continue;
                }
                out.push(AssetVersionInfo {
                    id,
                    name: if name.is_empty() { ver_num.clone() } else { name },
                    version_number: ver_num,
                    mc_versions: gv.into_iter().take(4).collect::<Vec<_>>().join(", "),
                    loaders: loaders.join(", "),
                    release_type: rtype.to_string(),
                    date,
                    filename: fname,
                    download_url: dl_url,
                });
            }
        }
        Ok(out)
    }

    /// Download and cache a catalog/news thumbnail image by SHA-1 hash of URL
    pub async fn download_cached_icon(&self, url: &str, cache_dir: &Path) -> Option<std::path::PathBuf> {
        let u = url.trim();
        if u.is_empty() || (!u.starts_with("http://") && !u.starts_with("https://")) {
            return None;
        }
        use sha1::{Digest, Sha1};
        let mut hasher = Sha1::new();
        hasher.update(u.as_bytes());
        let hash = hex::encode(hasher.finalize());
        for ext in ["png", "jpg", "webp", "gif", "svg", "bmp", "ico"] {
            let p = cache_dir.join(format!("{}.{}", hash, ext));
            if p.is_file() {
                return Some(p);
            }
        }
        for attempt in 0..2 {
            let resp = match self.http.get(u).send().await {
                Ok(r) if r.status().is_success() => r,
                _ if attempt == 0 => {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    continue;
                }
                _ => return None,
            };
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let bytes = match resp.bytes().await {
                Ok(b) if !b.is_empty() => b,
                _ if attempt == 0 => {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    continue;
                }
                _ => return None,
            };
            let ext = resolve_image_ext(&bytes, content_type.as_deref(), u)?;
            let _ = std::fs::create_dir_all(cache_dir);
            let final_path = cache_dir.join(format!("{}.{}", hash, ext));
            std::fs::write(&final_path, &bytes).ok()?;
            return Some(final_path);
        }
        None
    }

    pub async fn fetch_mojang_news(&self) -> Result<Vec<NewsItem>> {
        let resp = self
            .http
            .get("https://launchercontent.mojang.com/v2/news.json")
            .send()
            .await
            .context("Ошибка загрузки новостей Mojang")?
            .error_for_status()?;
        let json: serde_json::Value = resp.json().await?;
        let mut items = Vec::new();
        if let Some(entries) = json["entries"].as_array() {
            for e in entries.iter().take(20) {
                let title = e["title"].as_str().unwrap_or("").trim().to_string();
                if title.is_empty() {
                    continue;
                }
                let summary = e["text"].as_str().unwrap_or("").trim().to_string();
                let date = e["date"].as_str().unwrap_or("").trim().to_string();
                let link = e["readMoreLink"].as_str().unwrap_or("").trim().to_string();
                let raw_img = e["newsPageImage"]["url"]
                    .as_str()
                    .or_else(|| e["playPageImage"]["url"].as_str())
                    .unwrap_or("")
                    .trim();
                let image_url = if raw_img.starts_with("http://") || raw_img.starts_with("https://") {
                    raw_img.to_string()
                } else if raw_img.starts_with('/') {
                    format!("https://launchercontent.mojang.com{}", raw_img)
                } else {
                    String::new()
                };
                items.push(NewsItem {
                    title,
                    summary,
                    date,
                    source: "Mojang".to_string(),
                    url: link,
                    image_url,
                });
            }
        }
        Ok(items)
    }

    pub async fn fetch_github_releases_news(
        &self,
        repo: &str,
        lang: &str,
    ) -> Result<Vec<NewsItem>> {
        let url = format!(
            "https://api.github.com/repos/{}/releases?per_page=100",
            repo.trim()
        );
        let resp = self
            .http
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", format!("AxyLauncher/{}", env!("CARGO_PKG_VERSION")))
            .send()
            .await
            .context("Не удалось загрузить релизы с GitHub")?
            .error_for_status()?;
        let arr: Vec<serde_json::Value> = resp.json().await?;
        let mut items = Vec::new();
        for rel in arr {
            if rel["draft"].as_bool().unwrap_or(false) {
                continue;
            }
            let tag = rel["tag_name"].as_str().unwrap_or("").trim().to_string();
            let title = rel["name"]
                .as_str()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if tag.is_empty() {
                        "AxyLauncher Release".to_string()
                    } else {
                        format!("AxyLauncher {}", tag)
                    }
                });
            let date = rel["published_at"]
                .as_str()
                .unwrap_or("")
                .split('T')
                .next()
                .unwrap_or("")
                .to_string();
            let link = rel["html_url"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();
            let raw_body = rel["body"].as_str().unwrap_or("");
            let summary = format_release_body_for_lang(raw_body, lang);
            items.push(NewsItem {
                title,
                summary,
                date,
                url: link,
                image_url: String::new(),
                source: if tag.is_empty() {
                    "AxyLauncher".to_string()
                } else {
                    tag
                },
            });
        }
        Ok(items)
    }

    pub async fn fetch_custom_news(&self, url: &str) -> Result<Vec<NewsItem>> {
        let u = url.trim();
        if u.is_empty() {
            return Ok(Vec::new());
        }
        let resp = self
            .http
            .get(u)
            .send()
            .await
            .with_context(|| format!("Ошибка загрузки новостей с {}", u))?
            .error_for_status()?;
        let text = resp.text().await?;
        let mut items = Vec::new();
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            let arr = json
                .as_array()
                .or_else(|| json["entries"].as_array())
                .or_else(|| json["items"].as_array())
                .or_else(|| json["news"].as_array());
            if let Some(list) = arr {
                for e in list.iter().take(20) {
                    let title = e["title"].as_str().unwrap_or("").trim().to_string();
                    if title.is_empty() {
                        continue;
                    }
                    let summary = e["summary"]
                        .as_str()
                        .or_else(|| e["text"].as_str())
                        .or_else(|| e["description"].as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let date = e["date"]
                        .as_str()
                        .or_else(|| e["published"].as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let link = e["url"]
                        .as_str()
                        .or_else(|| e["link"].as_str())
                        .or_else(|| e["readMoreLink"].as_str())
                        .unwrap_or(u)
                        .trim()
                        .to_string();
                    let image_url = e["image_url"]
                        .as_str()
                        .or_else(|| e["image"].as_str())
                        .or_else(|| e["thumbnail"].as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let source = e["source"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("Лаунчер")
                        .to_string();
                    items.push(NewsItem {
                        title,
                        summary,
                        date,
                        source,
                        url: link,
                        image_url,
                    });
                }
            }
            return Ok(items);
        }
        // Simple RSS/Atom <item> fallback
        let re_item = regex::Regex::new(r"(?s)<item>(.*?)</item>")?;
        let re_title = regex::Regex::new(r"(?s)<title>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</title>")?;
        let re_link = regex::Regex::new(r"(?s)<link>(.*?)</link>")?;
        let re_desc = regex::Regex::new(r"(?s)<description>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</description>")?;
        let re_date = regex::Regex::new(r"(?s)<pubDate>(.*?)</pubDate>")?;
        for cap in re_item.captures_iter(&text).take(20) {
            let block = &cap[1];
            let title = re_title
                .captures(block)
                .map(|c| c[1].trim().to_string())
                .unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            let summary = re_desc
                .captures(block)
                .map(|c| c[1].trim().to_string())
                .unwrap_or_default();
            let link = re_link
                .captures(block)
                .map(|c| c[1].trim().to_string())
                .unwrap_or_else(|| u.to_string());
            let date = re_date
                .captures(block)
                .map(|c| c[1].trim().to_string())
                .unwrap_or_default();
            items.push(NewsItem {
                title,
                summary,
                date,
                source: "Лаунчер".to_string(),
                url: link,
                image_url: String::new(),
            });
        }
        Ok(items)
    }

    pub async fn fetch_curseforge_download(
        &self,
        mod_id: &str,
        mc_version: &str,
    ) -> Result<(String, String)> {
        let plan = self
            .fetch_curseforge_download_with_deps(mod_id, mc_version)
            .await?;
        Ok((plan.filename, plan.url))
    }

    pub async fn fetch_curseforge_download_with_deps(
        &self,
        mod_id: &str,
        mc_version: &str,
    ) -> Result<ModDownloadPlan> {
        let url = format!("https://api.curseforge.com/v1/mods/{}/files", mod_id);
        let mut req = self
            .http
            .get(&url)
            .header("x-api-key", &self.curseforge_key)
            .header("Accept", "application/json")
            .query(&[("pageSize", "20")]);
        if !mc_version.is_empty() {
            req = req.query(&[("gameVersion", mc_version)]);
        }
        let resp = req
            .send()
            .await
            .context("Ошибка получения файлов с CurseForge")?
            .error_for_status()?;
        let json: serde_json::Value = resp.json().await?;
        let arr = json["data"]
            .as_array()
            .ok_or_else(|| anyhow!("CurseForge не вернул список файлов"))?;
        let chosen = arr
            .iter()
            .find(|f| f["downloadUrl"].as_str().map(|s| !s.is_empty()).unwrap_or(false))
            .ok_or_else(|| anyhow!("У проекта CurseForge нет прямой ссылки для скачивания"))?;
        let fname = chosen["fileName"]
            .as_str()
            .unwrap_or("mod.jar")
            .to_string();
        let dl = chosen["downloadUrl"]
            .as_str()
            .unwrap_or("")
            .to_string();

        let mut required_deps = Vec::new();
        let mut incompatible_ids = Vec::new();
        if let Some(deps) = chosen["dependencies"].as_array() {
            for dep in deps {
                let rel_type = dep["relationType"].as_u64().unwrap_or(0);
                if let Some(dep_mod_id) = dep["modId"].as_u64() {
                    let dep_id_str = dep_mod_id.to_string();
                    if rel_type == 3 {
                        // RequiredDependency
                        required_deps.push((Some(dep_id_str), None));
                    } else if rel_type == 5 {
                        // Incompatible
                        incompatible_ids.push(dep_id_str);
                    }
                }
            }
        }

        Ok(ModDownloadPlan {
            filename: fname,
            url: dl,
            required_deps,
            incompatible_ids,
        })
    }

    /// Upload launcher/game log to mclo.gs (Prism/Freesm "Upload Log" feature)
    pub async fn update_instance_mods(
        &self,
        mods_dir: &Path,
        mc_version: &str,
        loader: &LoaderType,
        log_cb: impl Fn(String),
    ) -> Result<usize> {
        let loader_slug = match loader {
            LoaderType::Fabric => "fabric",
            LoaderType::Forge => "forge",
            LoaderType::NeoForge => "neoforge",
            LoaderType::Quilt => "quilt",
            _ => return Ok(0),
        };
        if !mods_dir.is_dir() {
            return Ok(0);
        }

        use sha1::{Digest, Sha1};
        let mut hash_to_path: std::collections::HashMap<String, std::path::PathBuf> =
            std::collections::HashMap::new();
        if let Ok(entries) = std::fs::read_dir(mods_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !fname.ends_with(".jar") {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&p) {
                    let digest = Sha1::digest(&bytes);
                    let sha = hex::encode(digest);
                    hash_to_path.insert(sha, p);
                }
            }
        }

        if hash_to_path.is_empty() {
            return Ok(0);
        }

        let hashes: Vec<String> = hash_to_path.keys().cloned().collect();
        let body = serde_json::json!({
            "hashes": hashes,
            "algorithm": "sha1",
            "loaders": [loader_slug],
            "game_versions": [mc_version]
        });

        let resp = self
            .http
            .post("https://api.modrinth.com/v2/version_files/update")
            .json(&body)
            .send()
            .await
            .context("Не удалось запросить обновления модов на Modrinth")?
            .error_for_status()?;

        let map: serde_json::Value = resp.json().await?;
        let Some(obj) = map.as_object() else {
            return Ok(0);
        };

        let mut updated = 0usize;
        for (old_hash, ver_obj) in obj {
            let Some(old_path) = hash_to_path.get(old_hash) else {
                continue;
            };
            let Some(files) = ver_obj["files"].as_array() else {
                continue;
            };
            let chosen = files
                .iter()
                .find(|f| f["primary"].as_bool() == Some(true))
                .or_else(|| files.first());
            let Some(file_obj) = chosen else {
                continue;
            };
            let new_sha = file_obj["hashes"]["sha1"].as_str().unwrap_or("");
            if new_sha.is_empty() || new_sha.eq_ignore_ascii_case(old_hash) {
                continue;
            }
            let Some(dl_url) = file_obj["url"].as_str() else {
                continue;
            };
            let Some(new_fname) = file_obj["filename"].as_str() else {
                continue;
            };
            if let Ok(resp_file) = self.http.get(dl_url).send().await {
                if resp_file.status().is_success() {
                    if let Ok(bytes) = resp_file.bytes().await {
                        let Some(new_path) = safe_join_under(mods_dir, new_fname) else {
                            continue;
                        };
                        if tokio::fs::write(&new_path, &bytes).await.is_ok() {
                            if &new_path != old_path {
                                let _ = tokio::fs::remove_file(old_path).await;
                            }
                            let old_name = old_path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("mod.jar");
                            log_cb(format!("[Mods] Updated: {} -> {}", old_name, new_fname));
                            updated += 1;
                        }
                    }
                }
            }
        }
        Ok(updated)
    }

    /// Update installed Resource Packs, Shader Packs, or Data Packs via Modrinth SHA-1 API.
    pub async fn update_instance_assets(
        &self,
        dir: &Path,
        sub: &str,
        mc_version: &str,
        loader: &LoaderType,
        log_cb: impl Fn(String),
    ) -> Result<usize> {
        if sub == "mods" {
            return self.update_instance_mods(dir, mc_version, loader, log_cb).await;
        }
        if !dir.is_dir() {
            return Ok(0);
        }

        let loaders: Vec<&str> = match sub {
            "resourcepacks" => vec!["minecraft"],
            "shaderpacks" => vec!["iris", "optifine", "canvas"],
            "datapacks" => vec!["datapack"],
            _ => return Ok(0),
        };
        let tag = match sub {
            "resourcepacks" => "ResourcePacks",
            "shaderpacks" => "Shaders",
            "datapacks" => "DataPacks",
            _ => "Assets",
        };

        use sha1::{Digest, Sha1};
        let mut hash_to_path: std::collections::HashMap<String, std::path::PathBuf> =
            std::collections::HashMap::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !fname.ends_with(".zip") && !fname.ends_with(".jar") {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&p) {
                    let sha = hex::encode(Sha1::digest(&bytes));
                    hash_to_path.insert(sha, p);
                }
            }
        }

        if hash_to_path.is_empty() {
            return Ok(0);
        }

        let hashes: Vec<String> = hash_to_path.keys().cloned().collect();
        let body = serde_json::json!({
            "hashes": hashes,
            "algorithm": "sha1",
            "loaders": loaders,
            "game_versions": [mc_version]
        });

        let resp = self
            .http
            .post("https://api.modrinth.com/v2/version_files/update")
            .json(&body)
            .send()
            .await
            .context("Failed to query Modrinth asset updates")?
            .error_for_status()?;

        let map: serde_json::Value = resp.json().await?;
        let Some(obj) = map.as_object() else {
            return Ok(0);
        };

        let mut updated = 0usize;
        for (old_hash, ver_obj) in obj {
            let Some(old_path) = hash_to_path.get(old_hash) else {
                continue;
            };
            let Some(files) = ver_obj["files"].as_array() else {
                continue;
            };
            let chosen = files
                .iter()
                .find(|f| f["primary"].as_bool() == Some(true))
                .or_else(|| files.first());
            let Some(file_obj) = chosen else {
                continue;
            };
            let new_sha = file_obj["hashes"]["sha1"].as_str().unwrap_or("");
            if new_sha.is_empty() || new_sha.eq_ignore_ascii_case(old_hash) {
                continue;
            }
            let Some(dl_url) = file_obj["url"].as_str() else {
                continue;
            };
            let Some(new_fname) = file_obj["filename"].as_str() else {
                continue;
            };
            if let Ok(resp_file) = self.http.get(dl_url).send().await {
                if resp_file.status().is_success() {
                    if let Ok(bytes) = resp_file.bytes().await {
                        let Some(new_path) = safe_join_under(dir, new_fname) else {
                            continue;
                        };
                        if tokio::fs::write(&new_path, &bytes).await.is_ok() {
                            if &new_path != old_path {
                                let _ = tokio::fs::remove_file(old_path).await;
                            }
                            let old_name = old_path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("pack.zip");
                            log_cb(format!("[{}] Updated: {} -> {}", tag, old_name, new_fname));
                            updated += 1;
                        }
                    }
                }
            }
        }
        Ok(updated)
    }

    /// Check for updates across Mods, Resource Packs, Shaders, or Data Packs (Freesm/Prism-style review)
    /// via Modrinth SHA-1 batch API + CurseForge MurmurHash2 fingerprint fallback.
    pub async fn check_asset_updates(
        &self,
        dir: &Path,
        sub: &str,
        mc_version: &str,
        loader: &LoaderType,
    ) -> Result<AssetUpdateCheckReport> {
        if !dir.is_dir() {
            return Ok(AssetUpdateCheckReport {
                updates: Vec::new(),
                up_to_date: 0,
                unrecognized: 0,
            });
        }

        let loaders: Vec<&str> = match sub {
            "mods" => match loader {
                LoaderType::Fabric => vec!["fabric"],
                LoaderType::Forge => vec!["forge"],
                LoaderType::NeoForge => vec!["neoforge"],
                LoaderType::Quilt => vec!["quilt", "fabric"],
                _ => vec!["fabric"],
            },
            "resourcepacks" => vec!["minecraft"],
            "shaderpacks" => vec!["iris", "optifine", "canvas"],
            "datapacks" => vec!["datapack"],
            _ => return Ok(AssetUpdateCheckReport {
                updates: Vec::new(),
                up_to_date: 0,
                unrecognized: 0,
            }),
        };

        use sha1::{Digest, Sha1};
        struct LocalEntry {
            filename: String,
            display_fallback: String,
            sha1: String,
            cf_fp: u32,
            was_disabled: bool,
        }

        let mut entries: Vec<LocalEntry> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if fname.starts_with('.') {
                    continue;
                }
                let lower = fname.to_lowercase();
                let was_disabled = lower.ends_with(".disabled");
                let base_lower = if was_disabled {
                    lower.trim_end_matches(".disabled")
                } else {
                    lower.as_str()
                };
                let valid_ext = if sub == "mods" {
                    base_lower.ends_with(".jar")
                } else {
                    base_lower.ends_with(".zip") || base_lower.ends_with(".jar")
                };
                if !valid_ext {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&p) {
                    let sha = hex::encode(Sha1::digest(&bytes));
                    let fp = Self::curseforge_fingerprint(&bytes);
                    let display_fallback = fname
                        .trim_end_matches(".disabled")
                        .trim_end_matches(".jar")
                        .trim_end_matches(".zip")
                        .to_string();
                    entries.push(LocalEntry {
                        filename: fname.to_string(),
                        display_fallback,
                        sha1: sha,
                        cf_fp: fp,
                        was_disabled,
                    });
                }
            }
        }

        if entries.is_empty() {
            return Ok(AssetUpdateCheckReport {
                updates: Vec::new(),
                up_to_date: 0,
                unrecognized: 0,
            });
        }

        let mut updates: Vec<AssetUpdateCandidate> = Vec::new();
        let mut up_to_date = 0usize;
        let mut matched_filenames: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        // 1. Modrinth batch lookup (current versions + latest updates)
        let all_hashes: Vec<String> = entries.iter().map(|e| e.sha1.clone()).collect();
        let current_map: serde_json::Map<String, serde_json::Value> = match self
            .http
            .post("https://api.modrinth.com/v2/version_files")
            .json(&serde_json::json!({
                "hashes": all_hashes,
                "algorithm": "sha1"
            }))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default(),
            _ => serde_json::Map::new(),
        };

        let update_map: serde_json::Map<String, serde_json::Value> = match self
            .http
            .post("https://api.modrinth.com/v2/version_files/update")
            .json(&serde_json::json!({
                "hashes": all_hashes,
                "algorithm": "sha1",
                "loaders": loaders,
                "game_versions": [mc_version]
            }))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default(),
            _ => serde_json::Map::new(),
        };

        // Batch-resolve Modrinth project titles
        let mut mr_project_ids: Vec<String> = Vec::new();
        for val in current_map.values().chain(update_map.values()) {
            if let Some(pid) = val["project_id"].as_str() {
                if !mr_project_ids.iter().any(|x| x == pid) {
                    mr_project_ids.push(pid.to_string());
                }
            }
        }
        let mut mr_titles: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        if !mr_project_ids.is_empty() {
            if let Ok(ids_json) = serde_json::to_string(&mr_project_ids) {
                if let Ok(resp) = self
                    .http
                    .get("https://api.modrinth.com/v2/projects")
                    .query(&[("ids", ids_json)])
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(arr) = resp.json::<Vec<serde_json::Value>>().await {
                            for p in arr {
                                if let (Some(id), Some(title)) =
                                    (p["id"].as_str(), p["title"].as_str())
                                {
                                    mr_titles.insert(id.to_string(), title.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }

        for entry in &entries {
            let cur_obj = current_map.get(&entry.sha1);
            let upd_obj = update_map.get(&entry.sha1);
            if cur_obj.is_none() && upd_obj.is_none() {
                continue;
            }
            matched_filenames.insert(entry.filename.clone());

            let Some(ver_obj) = upd_obj else {
                up_to_date += 1;
                continue;
            };
            let Some(files) = ver_obj["files"].as_array() else {
                up_to_date += 1;
                continue;
            };
            let chosen = files
                .iter()
                .find(|f| f["primary"].as_bool() == Some(true))
                .or_else(|| files.first());
            let Some(file_obj) = chosen else {
                up_to_date += 1;
                continue;
            };
            let new_sha = file_obj["hashes"]["sha1"].as_str().unwrap_or("");
            if new_sha.is_empty() || new_sha.eq_ignore_ascii_case(&entry.sha1) {
                up_to_date += 1;
                continue;
            }
            let Some(dl_url) = file_obj["url"].as_str() else {
                up_to_date += 1;
                continue;
            };
            let Some(new_fname) = file_obj["filename"].as_str() else {
                up_to_date += 1;
                continue;
            };
            let pid = ver_obj["project_id"]
                .as_str()
                .or_else(|| cur_obj.and_then(|c| c["project_id"].as_str()))
                .unwrap_or("")
                .to_string();
            let title = mr_titles
                .get(&pid)
                .cloned()
                .unwrap_or_else(|| entry.display_fallback.clone());
            let cur_ver = cur_obj
                .and_then(|c| c["version_number"].as_str())
                .unwrap_or("?")
                .to_string();
            let new_ver = ver_obj["version_number"]
                .as_str()
                .or_else(|| ver_obj["name"].as_str())
                .unwrap_or(new_fname)
                .to_string();
            let new_vid = ver_obj["id"].as_str().unwrap_or("").to_string();
            let rtype = match ver_obj["version_type"].as_str().unwrap_or("release") {
                "beta" => "Beta",
                "alpha" => "Alpha",
                _ => "Release",
            }
            .to_string();

            updates.push(AssetUpdateCandidate {
                old_filename: entry.filename.clone(),
                display_name: title,
                provider: "Modrinth".to_string(),
                project_id: pid,
                current_version: cur_ver,
                new_version: new_ver,
                new_version_id: new_vid,
                new_filename: new_fname.to_string(),
                download_url: dl_url.to_string(),
                was_disabled: entry.was_disabled,
                release_type: rtype,
            });
        }

        // 2. CurseForge fingerprint fallback for unrecognized files
        let cf_key = self.curseforge_key.trim();
        if !cf_key.is_empty() {
            let remaining: Vec<&LocalEntry> = entries
                .iter()
                .filter(|e| !matched_filenames.contains(&e.filename))
                .collect();
            if !remaining.is_empty() {
                let fps: Vec<u32> = remaining.iter().map(|e| e.cf_fp).collect();
                if let Ok(resp) = self
                    .http
                    .post("https://api.curseforge.com/v1/fingerprints/432")
                    .header("x-api-key", cf_key)
                    .json(&serde_json::json!({ "fingerprints": fps }))
                    .send()
                    .await
                {
                    if resp.status().is_success() {
                        if let Ok(json) = resp.json::<serde_json::Value>().await {
                            if let Some(exact) = json["data"]["exactMatches"].as_array() {
                                let mut fp_to_match: std::collections::HashMap<
                                    u32,
                                    (i64, i64, String),
                                > = std::collections::HashMap::new();
                                let mut mod_ids: Vec<i64> = Vec::new();
                                for m in exact {
                                    let mod_id = m["id"].as_i64().unwrap_or(0);
                                    let file_id = m["file"]["id"].as_i64().unwrap_or(0);
                                    let fp = m["file"]["fileFingerprint"].as_u64().unwrap_or(0) as u32;
                                    let cur_name = m["file"]["displayName"]
                                        .as_str()
                                        .or_else(|| m["file"]["fileName"].as_str())
                                        .unwrap_or("?")
                                        .to_string();
                                    if mod_id > 0 && fp > 0 {
                                        fp_to_match.insert(fp, (mod_id, file_id, cur_name));
                                        if !mod_ids.contains(&mod_id) {
                                            mod_ids.push(mod_id);
                                        }
                                    }
                                }
                                let mut cf_titles: std::collections::HashMap<i64, String> =
                                    std::collections::HashMap::new();
                                if !mod_ids.is_empty() {
                                    if let Ok(mr) = self
                                        .http
                                        .post("https://api.curseforge.com/v1/mods")
                                        .header("x-api-key", cf_key)
                                        .json(&serde_json::json!({ "modIds": mod_ids }))
                                        .send()
                                        .await
                                    {
                                        if mr.status().is_success() {
                                            if let Ok(mj) = mr.json::<serde_json::Value>().await {
                                                if let Some(arr) = mj["data"].as_array() {
                                                    for mo in arr {
                                                        if let (Some(id), Some(name)) =
                                                            (mo["id"].as_i64(), mo["name"].as_str())
                                                        {
                                                            cf_titles.insert(id, name.to_string());
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }

                                let cf_loader_type = if sub == "mods" {
                                    match loader {
                                        LoaderType::Forge => Some("1"),
                                        LoaderType::Fabric => Some("4"),
                                        LoaderType::Quilt => Some("5"),
                                        LoaderType::NeoForge => Some("6"),
                                        _ => None,
                                    }
                                } else {
                                    None
                                };

                                for entry in remaining {
                                    let Some((mod_id, cur_file_id, cur_ver)) =
                                        fp_to_match.get(&entry.cf_fp)
                                    else {
                                        continue;
                                    };
                                    matched_filenames.insert(entry.filename.clone());
                                    let url = format!(
                                        "https://api.curseforge.com/v1/mods/{}/files",
                                        mod_id
                                    );
                                    let mut params: Vec<(&str, String)> = vec![
                                        ("gameVersion", mc_version.to_string()),
                                        ("pageSize", "10".to_string()),
                                    ];
                                    if let Some(lt) = cf_loader_type {
                                        params.push(("modLoaderType", lt.to_string()));
                                    }
                                    let Ok(fr) = self
                                        .http
                                        .get(&url)
                                        .header("x-api-key", cf_key)
                                        .query(&params)
                                        .send()
                                        .await
                                    else {
                                        up_to_date += 1;
                                        continue;
                                    };
                                    if !fr.status().is_success() {
                                        up_to_date += 1;
                                        continue;
                                    }
                                    let Ok(fj) = fr.json::<serde_json::Value>().await else {
                                        up_to_date += 1;
                                        continue;
                                    };
                                    let latest = fj["data"]
                                        .as_array()
                                        .and_then(|a| {
                                            a.iter().find(|f| {
                                                f["downloadUrl"]
                                                    .as_str()
                                                    .map(|s| !s.is_empty())
                                                    .unwrap_or(false)
                                            })
                                        });
                                    let Some(lf) = latest else {
                                        up_to_date += 1;
                                        continue;
                                    };
                                    let new_fid = lf["id"].as_i64().unwrap_or(0);
                                    if new_fid == 0 || new_fid == *cur_file_id {
                                        up_to_date += 1;
                                        continue;
                                    }
                                    let new_fname = lf["fileName"]
                                        .as_str()
                                        .unwrap_or("file.jar")
                                        .to_string();
                                    let dl_url = lf["downloadUrl"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_string();
                                    let new_ver = lf["displayName"]
                                        .as_str()
                                        .unwrap_or(&new_fname)
                                        .to_string();
                                    let rtype = match lf["releaseType"].as_i64().unwrap_or(1) {
                                        2 => "Beta",
                                        3 => "Alpha",
                                        _ => "Release",
                                    }
                                    .to_string();
                                    let title = cf_titles
                                        .get(mod_id)
                                        .cloned()
                                        .unwrap_or_else(|| entry.display_fallback.clone());

                                    updates.push(AssetUpdateCandidate {
                                        old_filename: entry.filename.clone(),
                                        display_name: title,
                                        provider: "CurseForge".to_string(),
                                        project_id: mod_id.to_string(),
                                        current_version: cur_ver.clone(),
                                        new_version: new_ver,
                                        new_version_id: new_fid.to_string(),
                                        new_filename: new_fname,
                                        download_url: dl_url,
                                        was_disabled: entry.was_disabled,
                                        release_type: rtype,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        updates.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        });
        let unrecognized = entries.len().saturating_sub(matched_filenames.len());

        Ok(AssetUpdateCheckReport {
            updates,
            up_to_date,
            unrecognized,
        })
    }

    /// Download and apply selected update candidates (preserving `.disabled` state and safe paths).
    pub async fn apply_selected_asset_updates(
        &self,
        dir: &Path,
        items: &[AssetUpdateCandidate],
        log_cb: impl Fn(String),
    ) -> Result<usize> {
        let mut updated = 0usize;
        for item in items {
            let mut req = self.http.get(&item.download_url);
            if item.provider == "CurseForge" && !self.curseforge_key.trim().is_empty() {
                req = req.header("x-api-key", self.curseforge_key.trim());
            }
            let Ok(resp) = req.send().await else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(bytes) = resp.bytes().await else {
                continue;
            };
            let target_fname = if item.was_disabled && !item.new_filename.ends_with(".disabled") {
                format!("{}.disabled", item.new_filename)
            } else {
                item.new_filename.clone()
            };
            let Some(new_path) = safe_join_under(dir, &target_fname) else {
                continue;
            };
            if tokio::fs::write(&new_path, &bytes).await.is_ok() {
                if let Some(old_path) = safe_join_under(dir, &item.old_filename) {
                    if old_path != new_path && old_path.is_file() {
                        let _ = tokio::fs::remove_file(&old_path).await;
                    }
                }
                log_cb(format!(
                    "[Update] {} ({}): {} -> {}",
                    item.display_name, item.provider, item.current_version, item.new_version
                ));
                updated += 1;
            }
        }
        Ok(updated)
    }

    /// Identify an installed Mod / ResourcePack / Shader / DataPack file on Modrinth or CurseForge
    /// so the user can view all versions and rollback / switch versions (Freesm/Prism-style).
    pub async fn identify_installed_asset(&self, file_path: &Path) -> Result<IdentifiedAsset> {
        let bytes = tokio::fs::read(file_path)
            .await
            .context("Failed to read installed asset file")?;
        use sha1::{Digest, Sha1};
        let sha1 = hex::encode(Sha1::digest(&bytes));

        // 1. Try Modrinth by SHA-1
        let mr_url = format!(
            "https://api.modrinth.com/v2/version_file/{}?algorithm=sha1",
            sha1
        );
        if let Ok(resp) = self.http.get(&mr_url).send().await {
            if resp.status().is_success() {
                if let Ok(ver) = resp.json::<serde_json::Value>().await {
                    if let Some(pid) = ver["project_id"].as_str() {
                        let cur_vid = ver["id"].as_str().unwrap_or("").to_string();
                        let cur_vnum = ver["version_number"]
                            .as_str()
                            .or_else(|| ver["name"].as_str())
                            .unwrap_or("")
                            .to_string();
                        let title = match self
                            .http
                            .get(format!("https://api.modrinth.com/v2/project/{}", pid))
                            .send()
                            .await
                        {
                            Ok(r) if r.status().is_success() => r
                                .json::<serde_json::Value>()
                                .await
                                .ok()
                                .and_then(|j| j["title"].as_str().map(String::from))
                                .unwrap_or_else(|| pid.to_string()),
                            _ => pid.to_string(),
                        };
                        return Ok(IdentifiedAsset {
                            provider: "Modrinth".to_string(),
                            project_id: pid.to_string(),
                            title,
                            current_version_id: cur_vid,
                            current_version_number: cur_vnum,
                        });
                    }
                }
            }
        }

        // 2. Try CurseForge by MurmurHash2 fingerprint
        let cf_key = self.curseforge_key.trim();
        if !cf_key.is_empty() {
            let fp = Self::curseforge_fingerprint(&bytes);
            if let Ok(resp) = self
                .http
                .post("https://api.curseforge.com/v1/fingerprints/432")
                .header("x-api-key", cf_key)
                .json(&serde_json::json!({ "fingerprints": [fp] }))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(json) = resp.json::<serde_json::Value>().await {
                        if let Some(m) = json["data"]["exactMatches"]
                            .as_array()
                            .and_then(|a| a.first())
                        {
                            let mod_id = m["id"].as_i64().unwrap_or(0);
                            if mod_id > 0 {
                                let cur_fid = m["file"]["id"].as_i64().unwrap_or(0).to_string();
                                let cur_vnum = m["file"]["displayName"]
                                    .as_str()
                                    .or_else(|| m["file"]["fileName"].as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let title = match self
                                    .http
                                    .get(format!("https://api.curseforge.com/v1/mods/{}", mod_id))
                                    .header("x-api-key", cf_key)
                                    .send()
                                    .await
                                {
                                    Ok(r) if r.status().is_success() => r
                                        .json::<serde_json::Value>()
                                        .await
                                        .ok()
                                        .and_then(|j| j["data"]["name"].as_str().map(String::from))
                                        .unwrap_or_else(|| format!("CurseForge #{}", mod_id)),
                                    _ => format!("CurseForge #{}", mod_id),
                                };
                                return Ok(IdentifiedAsset {
                                    provider: "CurseForge".to_string(),
                                    project_id: mod_id.to_string(),
                                    title,
                                    current_version_id: cur_fid,
                                    current_version_number: cur_vnum,
                                });
                            }
                        }
                    }
                }
            }
        }

        Err(anyhow!(
            "{}",
            crate::i18n::translate_current(
                "Файл не найден на Modrinth / CurseForge (локальный или изменённый файл)"
            )
        ))
    }

    /// Batch-fetch missing Modrinth project icons by SHA-1 file hashes and cache them as `<sha1>.png`.
    pub async fn fetch_modrinth_icons_by_hashes(
        &self,
        hashes: &[String],
        cache_dir: &Path,
    ) -> usize {
        if hashes.is_empty() {
            return 0;
        }
        let body = serde_json::json!({
            "hashes": hashes,
            "algorithm": "sha1"
        });
        let Ok(resp) = self
            .http
            .post("https://api.modrinth.com/v2/version_files")
            .json(&body)
            .send()
            .await
        else {
            return 0;
        };
        if !resp.status().is_success() {
            return 0;
        }
        let Ok(map) = resp.json::<serde_json::Value>().await else {
            return 0;
        };
        let Some(obj) = map.as_object() else {
            return 0;
        };

        let mut hash_to_pid: Vec<(String, String)> = Vec::new();
        let mut unique_pids: Vec<String> = Vec::new();
        for (h, ver) in obj {
            if let Some(pid) = ver["project_id"].as_str() {
                hash_to_pid.push((h.clone(), pid.to_string()));
                if !unique_pids.iter().any(|x| x == pid) {
                    unique_pids.push(pid.to_string());
                }
            }
        }
        if unique_pids.is_empty() {
            return 0;
        }

        let ids_json = serde_json::to_string(&unique_pids).unwrap_or_else(|_| "[]".to_string());
        let Ok(p_resp) = self
            .http
            .get("https://api.modrinth.com/v2/projects")
            .query(&[("ids", ids_json)])
            .send()
            .await
        else {
            return 0;
        };
        if !p_resp.status().is_success() {
            return 0;
        }
        let Ok(projects) = p_resp.json::<Vec<serde_json::Value>>().await else {
            return 0;
        };

        let mut pid_to_icon: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for p in projects {
            if let (Some(pid), Some(icon_url)) = (p["id"].as_str(), p["icon_url"].as_str()) {
                if !icon_url.trim().is_empty() {
                    pid_to_icon.insert(pid.to_string(), icon_url.to_string());
                }
            }
        }
        if pid_to_icon.is_empty() {
            return 0;
        }

        let _ = tokio::fs::create_dir_all(cache_dir).await;
        let mut downloaded_by_url: std::collections::HashMap<String, Vec<u8>> =
            std::collections::HashMap::new();
        let mut saved = 0usize;
        for (sha, pid) in hash_to_pid {
            let Some(url) = pid_to_icon.get(&pid) else {
                continue;
            };
            let dest = cache_dir.join(format!("{}.png", sha));
            if dest.is_file() {
                continue;
            }
            let bytes_opt = if let Some(b) = downloaded_by_url.get(url) {
                Some(b.clone())
            } else if let Ok(r) = self.http.get(url).send().await {
                if r.status().is_success() {
                    r.bytes().await.ok().map(|b| {
                        let v = b.to_vec();
                        downloaded_by_url.insert(url.clone(), v.clone());
                        v
                    })
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(bytes) = bytes_opt {
                if tokio::fs::write(&dest, &bytes).await.is_ok() {
                    saved += 1;
                }
            }
        }
        saved
    }

    /// Compute CurseForge MurmurHash2 (seed = 1) over file bytes ignoring ASCII whitespace
    /// (`\t`, `\n`, `\r`, `' '`), matching CurseForge's `/v1/fingerprints/432` specification.
    pub fn curseforge_fingerprint(bytes: &[u8]) -> u32 {
        let mut filtered: Vec<u8> = Vec::with_capacity(bytes.len());
        for &b in bytes {
            if b != 9 && b != 10 && b != 13 && b != 32 {
                filtered.push(b);
            }
        }
        const M: u32 = 0x5bd1_e995;
        const R: u32 = 24;
        let len = filtered.len() as u32;
        let mut h: u32 = 1 ^ len;
        let mut chunks = filtered.chunks_exact(4);
        for chunk in &mut chunks {
            let mut k = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            k = k.wrapping_mul(M);
            k ^= k >> R;
            k = k.wrapping_mul(M);
            h = h.wrapping_mul(M);
            h ^= k;
        }
        let rem = chunks.remainder();
        match rem.len() {
            3 => {
                h ^= (rem[2] as u32) << 16;
                h ^= (rem[1] as u32) << 8;
                h ^= rem[0] as u32;
                h = h.wrapping_mul(M);
            }
            2 => {
                h ^= (rem[1] as u32) << 8;
                h ^= rem[0] as u32;
                h = h.wrapping_mul(M);
            }
            1 => {
                h ^= rem[0] as u32;
                h = h.wrapping_mul(M);
            }
            _ => {}
        }
        h ^= h >> 13;
        h = h.wrapping_mul(M);
        h ^= h >> 15;
        h
    }

    /// Batch-fetch missing CurseForge project icons by file fingerprints and cache them as `<sha1>.png`.
    pub async fn fetch_curseforge_icons_for_files(
        &self,
        items: &[(String, std::path::PathBuf)],
        cache_dir: &Path,
    ) -> usize {
        let api_key = self.curseforge_key();
        if api_key.trim().is_empty() || items.is_empty() {
            return 0;
        }
        let mut fp_to_sha: std::collections::HashMap<u32, String> =
            std::collections::HashMap::new();
        let mut fingerprints: Vec<u32> = Vec::new();
        for (sha, path) in items {
            if cache_dir.join(format!("{}.png", sha)).is_file() {
                continue;
            }
            if let Ok(bytes) = tokio::fs::read(path).await {
                let fp = Self::curseforge_fingerprint(&bytes);
                if fp_to_sha.insert(fp, sha.clone()).is_none() {
                    fingerprints.push(fp);
                }
            }
        }
        if fingerprints.is_empty() {
            return 0;
        }

        let body = serde_json::json!({ "fingerprints": fingerprints });
        let Ok(resp) = self
            .http
            .post("https://api.curseforge.com/v1/fingerprints/432")
            .header("x-api-key", api_key)
            .json(&body)
            .send()
            .await
        else {
            return 0;
        };
        if !resp.status().is_success() {
            return 0;
        }
        let Ok(json) = resp.json::<serde_json::Value>().await else {
            return 0;
        };
        let Some(exact) = json["data"]["exactMatches"].as_array() else {
            return 0;
        };

        let mut sha_to_mod_id: Vec<(String, u64)> = Vec::new();
        let mut mod_ids: Vec<u64> = Vec::new();
        for m in exact {
            let fp = m["file"]["fileFingerprint"].as_u64().unwrap_or(0) as u32;
            let mod_id = m["id"].as_u64().unwrap_or(0);
            if mod_id == 0 {
                continue;
            }
            if let Some(sha) = fp_to_sha.get(&fp) {
                sha_to_mod_id.push((sha.clone(), mod_id));
                if !mod_ids.contains(&mod_id) {
                    mod_ids.push(mod_id);
                }
            }
        }
        if mod_ids.is_empty() {
            return 0;
        }

        let mods_body = serde_json::json!({ "modIds": mod_ids });
        let Ok(m_resp) = self
            .http
            .post("https://api.curseforge.com/v1/mods")
            .header("x-api-key", api_key)
            .json(&mods_body)
            .send()
            .await
        else {
            return 0;
        };
        if !m_resp.status().is_success() {
            return 0;
        }
        let Ok(m_json) = m_resp.json::<serde_json::Value>().await else {
            return 0;
        };
        let Some(data_arr) = m_json["data"].as_array() else {
            return 0;
        };

        let mut mod_to_icon: std::collections::HashMap<u64, String> =
            std::collections::HashMap::new();
        for item in data_arr {
            let id = item["id"].as_u64().unwrap_or(0);
            let url = item["logo"]["thumbnailUrl"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| item["logo"]["url"].as_str().filter(|s| !s.trim().is_empty()));
            if let Some(u) = url {
                if id != 0 {
                    mod_to_icon.insert(id, u.to_string());
                }
            }
        }
        if mod_to_icon.is_empty() {
            return 0;
        }

        let _ = tokio::fs::create_dir_all(cache_dir).await;
        let mut downloaded_by_url: std::collections::HashMap<String, Vec<u8>> =
            std::collections::HashMap::new();
        let mut saved = 0usize;
        for (sha, mid) in sha_to_mod_id {
            let Some(url) = mod_to_icon.get(&mid) else {
                continue;
            };
            let dest = cache_dir.join(format!("{}.png", sha));
            if dest.is_file() {
                continue;
            }
            let bytes_opt = if let Some(b) = downloaded_by_url.get(url) {
                Some(b.clone())
            } else if let Ok(r) = self.http.get(url).send().await {
                if r.status().is_success() {
                    r.bytes().await.ok().map(|b| {
                        let v = b.to_vec();
                        downloaded_by_url.insert(url.clone(), v.clone());
                        v
                    })
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(bytes) = bytes_opt {
                if tokio::fs::write(&dest, &bytes).await.is_ok() {
                    saved += 1;
                }
            }
        }
        saved
    }

    pub async fn upload_log(
        &self,
        content: &str,
        service_type: &str,
        custom_base_url: &str,
    ) -> Result<String> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("Журнал пуст"));
        }
        let custom = custom_base_url.trim().trim_end_matches('/');
        match service_type {
            "0x0.st" => {
                let base = if custom.is_empty() {
                    "https://0x0.st"
                } else {
                    custom
                };
                let boundary = "----AxyLauncherPasteBoundary7MA4YWxkTrZu0gW";
                let mut body = Vec::new();
                body.extend_from_slice(
                    format!(
                        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"axylauncher.log\"\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n"
                    )
                    .as_bytes(),
                );
                body.extend_from_slice(trimmed.as_bytes());
                body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
                let resp = self
                    .http
                    .post(base)
                    .header(
                        "Content-Type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(body)
                    .send()
                    .await
                    .with_context(|| format!("Не удалось отправить лог на {}", base))?
                    .error_for_status()?;
                let url = resp.text().await?.trim().to_string();
                if url.starts_with("http") {
                    Ok(url)
                } else {
                    Err(anyhow!("Неожиданный ответ 0x0.st: {}", url))
                }
            }
            "paste.gg" => {
                let base = if custom.is_empty() {
                    "https://api.paste.gg/v1/pastes"
                } else {
                    custom
                };
                let body = serde_json::json!({
                    "name": "AxyLauncher Log",
                    "visibility": "unlisted",
                    "files": [{
                        "name": "latest.log",
                        "content": { "format": "text", "value": trimmed }
                    }]
                });
                let resp = self
                    .http
                    .post(base)
                    .json(&body)
                    .send()
                    .await
                    .context("Не удалось отправить лог на paste.gg")?
                    .error_for_status()?;
                let json: serde_json::Value = resp.json().await?;
                if let Some(id) = json["result"]["id"].as_str() {
                    Ok(format!("https://paste.gg/p/anonymous/{}", id))
                } else {
                    Err(anyhow!("paste.gg вернул ошибку"))
                }
            }
            "hastebin" => {
                let base = if custom.is_empty() {
                    "https://hastebin.com"
                } else {
                    custom
                };
                let resp = self
                    .http
                    .post(format!("{}/documents", base))
                    .body(trimmed.to_string())
                    .send()
                    .await
                    .with_context(|| format!("Не удалось отправить лог на {}", base))?
                    .error_for_status()?;
                let json: serde_json::Value = resp.json().await?;
                if let Some(key) = json["key"].as_str() {
                    Ok(format!("{}/{}", base, key))
                } else {
                    Err(anyhow!("hastebin не вернул ключ документа"))
                }
            }
            "paste.ee" => {
                let base = if custom.is_empty() {
                    "https://api.paste.ee/v1/pastes"
                } else {
                    custom
                };
                let body = serde_json::json!({
                    "description": "AxyLauncher Log",
                    "sections": [{ "name": "latest.log", "contents": trimmed }]
                });
                let resp = self
                    .http
                    .post(base)
                    .json(&body)
                    .send()
                    .await
                    .context("Не удалось отправить лог на paste.ee")?
                    .error_for_status()?;
                let json: serde_json::Value = resp.json().await?;
                if let Some(link) = json["link"].as_str() {
                    Ok(link.to_string())
                } else {
                    Err(anyhow!("paste.ee вернул ошибку"))
                }
            }
            _ => {
                let endpoint = if custom.is_empty() {
                    "https://api.mclo.gs/1/log".to_string()
                } else {
                    format!("{}/1/log", custom)
                };
                let resp = self
                    .http
                    .post(&endpoint)
                    .form(&[("content", trimmed)])
                    .send()
                    .await
                    .context("Не удалось отправить лог на mclo.gs")?
                    .error_for_status()?;
                let json: serde_json::Value = resp.json().await?;
                if json["success"].as_bool() == Some(true) {
                    if let Some(url) = json["url"].as_str() {
                        return Ok(url.to_string());
                    }
                }
                Err(anyhow!(
                    "mclo.gs вернул ошибку: {}",
                    json["error"].as_str().unwrap_or("неизвестно")
                ))
            }
        }
    }

    async fn download_modpack_files(&self, files: Vec<(String, std::path::PathBuf)>) {
        let http = self.http.clone();
        let _: Vec<()> = stream::iter(files)
            .map(|(url, dest)| {
                let http = http.clone();
                async move {
                    if let Some(parent) = dest.parent() {
                        let _ = tokio::fs::create_dir_all(parent).await;
                    }
                    if let Ok(resp) = http.get(&url).send().await {
                        if let Ok(bytes) = resp.bytes().await {
                            let _ = tokio::fs::write(&dest, &bytes).await;
                        }
                    }
                }
            })
            .buffer_unordered(12)
            .collect()
            .await;
    }
}

/// Safely join an untrusted relative path (from a ZIP archive or modpack manifest)
/// underneath `base_dir`, rejecting Zip Slip / path traversal (`..`, backslashes,
/// absolute paths, Windows drive prefixes, NUL bytes, and symlink escapes).
pub fn safe_join_under(base_dir: &Path, raw_rel: &str) -> Option<std::path::PathBuf> {
    if raw_rel.is_empty() || raw_rel.contains('\0') {
        return None;
    }
    let normalized = raw_rel.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    // Reject Windows drive-letter prefixes like `C:...` even when running on Unix
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }

    let mut rel_clean = std::path::PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            std::path::Component::Normal(part) => {
                let s = part.to_str()?;
                if s.is_empty() || s == "." || s == ".." || s.contains(':') {
                    return None;
                }
                rel_clean.push(part);
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => return None,
        }
    }
    if rel_clean.as_os_str().is_empty() {
        return None;
    }

    let candidate = base_dir.join(&rel_clean);
    if let Ok(canon_base) = std::fs::canonicalize(base_dir) {
        // Walk up to the deepest existing ancestor and verify it stays inside `canon_base`
        let mut check = candidate.as_path();
        while !check.exists() {
            match check.parent() {
                Some(p) => check = p,
                None => return None,
            }
        }
        let canon_ancestor = std::fs::canonicalize(check).ok()?;
        if !canon_ancestor.starts_with(&canon_base) {
            return None;
        }
    }
    Some(candidate)
}

pub fn extract_generic_zip(zip_path: &Path, dest_dir: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(file)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let Some(out_path) = safe_join_under(dest_dir, entry.name()) else {
            continue;
        };
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }
    Ok(())
}

fn urlencoding_simple(input: &str) -> String {
    let mut out = String::new();
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Export an instance to Prism/Freesm/MultiMC `.zip` (default), CurseForge `.zip`, or Modrinth `.mrpack`
pub fn export_instance_archive(
    instances_dir: &Path,
    exports_dir: &Path,
    inst: &Instance,
    format: ExportFormat,
) -> Result<std::path::PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(exports_dir)?;
    let safe_name: String = inst
        .name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base_name = if safe_name.trim().is_empty() {
        "instance".to_string()
    } else {
        safe_name
    };

    let out_path = match format {
        ExportFormat::PrismZip => exports_dir.join(format!("{}.zip", base_name)),
        ExportFormat::CurseForgeZip => exports_dir.join(format!("{}-curseforge.zip", base_name)),
        ExportFormat::ModrinthMrpack => exports_dir.join(format!("{}.mrpack", base_name)),
    };

    let file = std::fs::File::create(&out_path)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let mc_dir = instances_dir
        .join(&inst.id)
        .join(".minecraft");

    match format {
        ExportFormat::PrismZip => {
            // Standard PrismLauncher / FreesmLauncher / MultiMC instance archive:
            // instance.cfg + mmc-pack.json + .minecraft/
            let mut cfg_lines = vec![
                "InstanceType=OneSix".to_string(),
                format!("name={}", inst.name),
                "iconKey=default".to_string(),
            ];
            if !inst.notes.trim().is_empty() {
                cfg_lines.push(format!(
                    "notes={}",
                    inst.notes.replace('\n', "\\n").replace('\r', "")
                ));
            }
            if inst.override_memory {
                cfg_lines.push("OverrideMemory=true".to_string());
                if let Some(min_m) = inst.custom_min_memory_mb {
                    cfg_lines.push(format!("MinMemAlloc={}", min_m));
                }
                if let Some(max_m) = inst.custom_max_memory_mb {
                    cfg_lines.push(format!("MaxMemAlloc={}", max_m));
                }
            }
            if inst.override_jvm_args {
                cfg_lines.push("OverrideJavaArgs=true".to_string());
                if let Some(args) = &inst.custom_jvm_args {
                    cfg_lines.push(format!("JvmArgs={}", args));
                }
            }
            if inst.override_window {
                cfg_lines.push("OverrideWindow=true".to_string());
                if let Some(w) = inst.custom_window_width {
                    cfg_lines.push(format!("MinecraftWinWidth={}", w));
                }
                if let Some(h) = inst.custom_window_height {
                    cfg_lines.push(format!("MinecraftWinHeight={}", h));
                }
                if inst.custom_start_maximized {
                    cfg_lines.push("LaunchMaximized=true".to_string());
                }
            }
            let cfg_content = cfg_lines.join("\n") + "\n";
            zip.start_file("instance.cfg", opts)?;
            zip.write_all(cfg_content.as_bytes())?;

            let mut components = vec![serde_json::json!({
                "cachedName": "Minecraft",
                "important": true,
                "uid": "net.minecraft",
                "version": inst.mc_version
            })];
            if let Some(uid) = inst.loader.prism_uid() {
                if uid != "net.minecraft" && !inst.loader_version.trim().is_empty() {
                    components.push(serde_json::json!({
                        "cachedName": inst.loader.as_str(),
                        "uid": uid,
                        "version": inst.loader_version
                    }));
                }
            }
            let mmc_pack = serde_json::json!({
                "components": components,
                "formatVersion": 1
            });
            zip.start_file("mmc-pack.json", opts)?;
            zip.write_all(serde_json::to_string_pretty(&mmc_pack)?.as_bytes())?;

            if mc_dir.exists() {
                add_dir_to_zip(&mut zip, &mc_dir, &mc_dir, ".minecraft", opts)?;
            }
        }
        ExportFormat::CurseForgeZip => {
            // Standard CurseForge modpack zip: manifest.json + overrides/
            let mut mod_loaders = Vec::new();
            let loader_id = match inst.loader {
                LoaderType::Fabric => Some(format!("fabric-{}", inst.loader_version)),
                LoaderType::Forge => Some(format!("forge-{}", inst.loader_version)),
                LoaderType::NeoForge => Some(format!("neoforge-{}", inst.loader_version)),
                LoaderType::Quilt => Some(format!("quilt-{}", inst.loader_version)),
                _ => None,
            };
            if let Some(lid) = loader_id {
                mod_loaders.push(serde_json::json!({
                    "id": lid,
                    "primary": true
                }));
            }
            let manifest = serde_json::json!({
                "minecraft": {
                    "version": inst.mc_version,
                    "modLoaders": mod_loaders
                },
                "manifestType": "minecraftModpack",
                "manifestVersion": 1,
                "name": inst.name,
                "version": "1.0.0",
                "author": "AxyLauncher",
                "files": [],
                "overrides": "overrides"
            });
            zip.start_file("manifest.json", opts)?;
            zip.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;

            if mc_dir.exists() {
                add_dir_to_zip(&mut zip, &mc_dir, &mc_dir, "overrides", opts)?;
            }
        }
        ExportFormat::ModrinthMrpack => {
            // Standard Modrinth .mrpack: modrinth.index.json + overrides/
            let mut deps = serde_json::Map::new();
            deps.insert(
                "minecraft".to_string(),
                serde_json::Value::String(inst.mc_version.clone()),
            );
            match inst.loader {
                LoaderType::Fabric => {
                    deps.insert(
                        "fabric-loader".to_string(),
                        serde_json::Value::String(inst.loader_version.clone()),
                    );
                }
                LoaderType::Quilt => {
                    deps.insert(
                        "quilt-loader".to_string(),
                        serde_json::Value::String(inst.loader_version.clone()),
                    );
                }
                LoaderType::NeoForge => {
                    deps.insert(
                        "neoforge".to_string(),
                        serde_json::Value::String(inst.loader_version.clone()),
                    );
                }
                LoaderType::Forge => {
                    deps.insert(
                        "forge".to_string(),
                        serde_json::Value::String(inst.loader_version.clone()),
                    );
                }
                _ => {}
            }
            let idx = serde_json::json!({
                "formatVersion": 1,
                "game": "minecraft",
                "versionId": "1.0.0",
                "name": inst.name,
                "summary": inst.notes,
                "files": [],
                "dependencies": deps
            });
            zip.start_file("modrinth.index.json", opts)?;
            zip.write_all(serde_json::to_string_pretty(&idx)?.as_bytes())?;

            if mc_dir.exists() {
                add_dir_to_zip(&mut zip, &mc_dir, &mc_dir, "overrides", opts)?;
            }
        }
    }

    zip.finish()?;
    Ok(out_path)
}

pub fn add_dir_to_zip(
    zip: &mut zip::ZipWriter<std::fs::File>,
    root: &Path,
    dir: &Path,
    prefix: &str,
    opts: zip::write::SimpleFileOptions,
) -> Result<()> {
    let entries = std::fs::read_dir(dir)?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name_os = entry.file_name();
        let name_str = name_os.to_string_lossy();
        // Skip huge transient folders
        if name_str == "logs" || name_str == "crash-reports" || name_str == ".fabric" {
            continue;
        }
        if path.is_dir() {
            add_dir_to_zip(zip, root, &path, prefix, opts)?;
        } else if path.is_file() {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let zip_name = if prefix.is_empty() {
                rel_str
            } else {
                format!("{}/{}", prefix, rel_str)
            };
            zip.start_file(zip_name, opts)?;
            let mut f = std::fs::File::open(&path)?;
            std::io::copy(&mut f, zip)?;
        }
    }
    Ok(())
}

/// Migrate / Import existing instances from PrismLauncher, FreesmLauncher, MultiMC, or PineconeMC!
pub fn import_prism_freesm_instances(
    source_root: Option<&str>,
    dest_instances_dir: &Path,
) -> Result<Vec<Instance>> {
    let mut candidate_dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(custom) = source_root.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let p = std::path::PathBuf::from(custom);
        if p.join("instances").is_dir() {
            candidate_dirs.push(p.join("instances"));
        } else if p.is_dir() {
            candidate_dirs.push(p);
        }
    } else if let Some(home) = directories::BaseDirs::new().map(|d| d.data_local_dir().to_path_buf())
    {
        for name in [
            "FreesmLauncher",
            "PrismLauncher",
            "MultiMC",
            "PineconeMC",
            "PolyMC",
        ] {
            let d = home.join(name).join("instances");
            if d.is_dir() {
                candidate_dirs.push(d);
            }
        }
    }

    if candidate_dirs.is_empty() {
        return Err(anyhow!(
            "Не найдены папки сборок FreesmLauncher / PrismLauncher / MultiMC. Укажите путь вручную."
        ));
    }

    let mut imported = Vec::new();
    for insts_dir in candidate_dirs {
        let Ok(entries) = std::fs::read_dir(&insts_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !folder.is_dir() {
                continue;
            }
            let cfg_file = folder.join("instance.cfg");
            let pack_file = folder.join("mmc-pack.json");
            if !cfg_file.exists() && !pack_file.exists() {
                continue;
            }

            let mut name = folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Imported")
                .to_string();
            let mut notes = String::new();
            if let Ok(cfg_text) = std::fs::read_to_string(&cfg_file) {
                for line in cfg_text.lines() {
                    if let Some(v) = line.strip_prefix("name=") {
                        if !v.trim().is_empty() {
                            name = v.trim().to_string();
                        }
                    } else if let Some(v) = line.strip_prefix("notes=") {
                        notes = v.trim().to_string();
                    }
                }
            }

            let mut mc_ver = "1.21.1".to_string();
            let mut loader = LoaderType::Vanilla;
            let mut loader_ver = "Vanilla".to_string();
            if let Ok(pack_text) = std::fs::read_to_string(&pack_file) {
                if let Ok(pack_json) = serde_json::from_str::<serde_json::Value>(&pack_text) {
                    if let Some(comps) = pack_json["components"].as_array() {
                        for c in comps {
                            let uid = c["uid"].as_str().unwrap_or("");
                            let ver = c["version"].as_str().unwrap_or("").to_string();
                            match uid {
                                "net.minecraft" => mc_ver = ver,
                                "net.fabricmc.fabric-loader" => {
                                    loader = LoaderType::Fabric;
                                    loader_ver = ver;
                                }
                                "net.minecraftforge" => {
                                    loader = LoaderType::Forge;
                                    loader_ver = ver;
                                }
                                "net.neoforged" => {
                                    loader = LoaderType::NeoForge;
                                    loader_ver = ver;
                                }
                                "org.quiltmc.quilt-loader" => {
                                    loader = LoaderType::Quilt;
                                    loader_ver = ver;
                                }
                                "com.mumfrey.liteloader" => {
                                    loader = LoaderType::LiteLoader;
                                    loader_ver = ver;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }

            let _ = std::fs::create_dir_all(dest_instances_dir);
            let new_id = dir_name_from_string(&name, dest_instances_dir, None);
            let dest_mc = dest_instances_dir.join(&new_id).join(".minecraft");
            let _ = std::fs::create_dir_all(&dest_mc);
            let src_mc = if folder.join(".minecraft").is_dir() {
                folder.join(".minecraft")
            } else {
                folder.join("minecraft")
            };
            if src_mc.is_dir() {
                let _ = copy_dir_recursive(&src_mc, &dest_mc);
            }

            let mut inst = Instance::new_default(
                new_id,
                name,
                String::new(),
                mc_ver,
                loader,
                loader_ver,
                false,
                None,
                "Готов",
            );
            inst.notes = notes;
            imported.push(inst);
        }
    }

    if imported.is_empty() {
        return Err(anyhow!(
            "В найденных папках не обнаружено сборок с instance.cfg / mmc-pack.json"
        ));
    }
    Ok(imported)
}

/// Extract the localized (RU/EN) section from a bilingual GitHub Release body and strip Markdown syntax.
pub fn format_release_body_for_lang(body: &str, lang: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let want_ru = lang.eq_ignore_ascii_case("ru")
        || lang.eq_ignore_ascii_case("uk")
        || lang.contains("Русский")
        || lang.contains("Українська");

    // Split on horizontal rule `---` separating English (top) and Russian (bottom)
    let section = if let Some((en_part, ru_part)) = trimmed
        .split_once("\n---\n")
        .or_else(|| trimmed.split_once("\r\n---\r\n"))
    {
        if want_ru && !ru_part.trim().is_empty() {
            ru_part
        } else {
            en_part
        }
    } else {
        trimmed
    };

    let mut out_lines = Vec::new();
    for raw_line in section.lines() {
        let l = raw_line.trim();
        if l.is_empty() || l == "---" {
            continue;
        }
        // Skip duplicate top-level "## AxyLauncher vX.Y.Z" heading (already shown as card title)
        if l.starts_with("## ") && l.to_lowercase().contains("axylauncher") {
            continue;
        }
        let clean = l
            .trim_start_matches("### ")
            .trim_start_matches("## ")
            .trim_start_matches("# ")
            .replace("**", "")
            .replace('`', "");
        let formatted = if let Some(rest) = clean.strip_prefix("- ") {
            format!("• {}", rest.trim())
        } else if let Some(rest) = clean.strip_prefix("* ") {
            format!("• {}", rest.trim())
        } else {
            clean
        };
        if !formatted.is_empty() {
            out_lines.push(formatted);
        }
    }
    out_lines.join("\n")
}

/// Extract a downloaded world `.zip` archive cleanly into `.minecraft/saves/<world_name>/`
pub fn extract_world_zip(zip_path: &Path, saves_dir: &Path, fallback_name: &str) -> Result<String> {
    std::fs::create_dir_all(saves_dir)?;
    let file = std::fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(file)?;

    // Check if zip already has a single top-level directory containing level.dat
    let mut level_dat_prefix: Option<String> = None;
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index(i) {
            let n = entry.name();
            if n == "level.dat" {
                level_dat_prefix = Some(String::new());
                break;
            } else if let Some(prefix) = n.strip_suffix("/level.dat") {
                level_dat_prefix = Some(format!("{}/", prefix));
                break;
            }
        }
    }

    let safe_world: String = fallback_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let world_dir_name = if safe_world.trim().is_empty() {
        "Downloaded_World".to_string()
    } else {
        safe_world.trim().to_string()
    };

    let target_root = saves_dir.join(&world_dir_name);
    std::fs::create_dir_all(&target_root)?;

    let prefix = level_dat_prefix.unwrap_or_default();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let rel = if !prefix.is_empty() {
            match name.strip_prefix(&prefix) {
                Some(r) => r,
                None => continue,
            }
        } else {
            name.as_str()
        };
        let Some(out_path) = safe_join_under(&target_root, rel) else {
            continue;
        };
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out_file)?;
    }
    Ok(world_dir_name)
}

/// PrismLauncher / FreesmLauncher `FS::DirNameFromString`:
/// converts an instance display name into a clean, collision-free folder name inside `instances/`.
pub fn dir_name_from_string(
    name: &str,
    instances_dir: &Path,
    ignore_existing: Option<&str>,
) -> String {
    let mut cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned = cleaned.trim().trim_end_matches('.').trim().to_string();

    let upper = cleaned.to_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "" | "."
            | ".."
            | "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    let base = if is_reserved {
        "Instance".to_string()
    } else {
        cleaned
    };

    let mut candidate = base.clone();
    let mut suffix = 1usize;
    loop {
        let is_self = ignore_existing
            .map(|ig| ig == candidate.as_str())
            .unwrap_or(false);
        if is_self || !instances_dir.join(&candidate).exists() {
            return candidate;
        }
        candidate = format!("{} {}", base, suffix);
        suffix += 1;
    }
}

/// Rename an instance's physical directory on disk (`<instances_dir>/<old_id>` -> `<instances_dir>/<new_dir>`).
pub fn rename_instance_folder(instances_dir: &Path, old_id: &str, new_name: &str) -> Result<String> {
    std::fs::create_dir_all(instances_dir)?;
    let new_dir = dir_name_from_string(new_name, instances_dir, Some(old_id));
    if new_dir == old_id {
        return Ok(old_id.to_string());
    }
    let old_path = instances_dir.join(old_id);
    let new_path = instances_dir.join(&new_dir);
    if old_path.exists() {
        if let Err(_) = std::fs::rename(&old_path, &new_path) {
            copy_dir_recursive(&old_path, &new_path)?;
            let _ = std::fs::remove_dir_all(&old_path);
        }
    } else {
        std::fs::create_dir_all(new_path.join(".minecraft"))?;
    }
    Ok(new_dir)
}

/// Write a Prism/Freesm-compatible `instance.cfg` inside `<instances_dir>/<inst.id>/instance.cfg`
pub fn write_instance_cfg(instances_dir: &Path, inst: &Instance) {
    let inst_root = instances_dir.join(&inst.id);
    if std::fs::create_dir_all(&inst_root).is_ok() {
        let mut lines = vec![
            "InstanceType=OneSix".to_string(),
            format!("name={}", inst.name),
            "iconKey=default".to_string(),
        ];
        if !inst.notes.trim().is_empty() {
            lines.push(format!(
                "notes={}",
                inst.notes.replace('\n', "\\n").replace('\r', "")
            ));
        }
        let _ = std::fs::write(inst_root.join("instance.cfg"), lines.join("\n") + "\n");
    }
}

pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)?.flatten() {
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else if p.is_file() {
            let _ = std::fs::copy(&p, &target);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_under_blocks_zip_slip_and_traversal() {
        let tmp = std::env::temp_dir().join(format!(
            "axylauncher_zipslip_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp);

        // Malicious traversal / absolute / Windows drive / NUL paths must all be rejected
        for evil in [
            "../evil.exe",
            "../../Startup/evil.bat",
            "..\\..\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\evil.bat",
            "mods/../../outside.jar",
            "/etc/cron.d/pwn",
            "\\Windows\\System32\\evil.dll",
            "C:\\Users\\Public\\evil.exe",
            "D:/evil.bat",
            "mods/bad\0name.jar",
            "",
            ".",
            "..",
        ] {
            assert!(
                safe_join_under(&tmp, evil).is_none(),
                "Expected path traversal '{}' to be rejected",
                evil
            );
        }

        // Legitimate nested paths must succeed and stay inside `tmp`
        let ok1 = safe_join_under(&tmp, "mods/sodium-fabric.jar").unwrap();
        assert_eq!(ok1, tmp.join("mods").join("sodium-fabric.jar"));
        let ok2 = safe_join_under(&tmp, "./config/iris.properties").unwrap();
        assert_eq!(ok2, tmp.join("config").join("iris.properties"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn extract_generic_zip_skips_zip_slip_entries() {
        let tmp = std::env::temp_dir().join(format!(
            "axylauncher_extract_zipslip_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let dest = tmp.join("mc");
        std::fs::create_dir_all(&dest).unwrap();

        let zip_path = tmp.join("malicious.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("../escaped.txt", opts).unwrap();
            std::io::Write::write_all(&mut w, b"pwned").unwrap();
            w.start_file("mods/safe.jar", opts).unwrap();
            std::io::Write::write_all(&mut w, b"ok").unwrap();
            w.finish().unwrap();
        }

        extract_generic_zip(&zip_path, &dest).unwrap();
        assert!(!tmp.join("escaped.txt").exists(), "Zip slip file must NOT be written outside dest");
        assert!(dest.join("mods/safe.jar").is_file(), "Safe mod file should be extracted");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
