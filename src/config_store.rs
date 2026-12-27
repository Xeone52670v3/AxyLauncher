use crate::launcher::detect_system_javas;
use crate::models::{LauncherConfig, DEFAULT_FREESM_META_URL};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

const CONFIG_FILENAME: &str = "launcher_config.json";
const CONFIG_BACKUP_FILENAME: &str = "launcher_config.json.bak";
const ACCOUNTS_SECRET_FILENAME: &str = "accounts.secret.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AccountSecret {
    #[serde(default)]
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AccountsSecretStore {
    #[serde(default)]
    tokens: HashMap<String, AccountSecret>,
}

pub fn get_config_dir() -> PathBuf {
    if let Some(proj) = ProjectDirs::from("org", "AxyLauncher", "AxyLauncher") {
        proj.config_dir().to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".axylauncher")
    }
}

pub fn get_data_dir() -> PathBuf {
    if let Some(proj) = ProjectDirs::from("org", "AxyLauncher", "AxyLauncher") {
        proj.data_dir().to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".axylauncher")
    }
}

/// Write `bytes` atomically to `dest` via a `.tmp` sibling file and `sync_all()`.
/// When `keep_backup` is true and `dest` already exists, copies the previous version to `backup_path`.
/// When `restrict_perms` is true on Unix, sets file mode `0o600` before rename.
fn write_file_atomic(
    dest: &Path,
    bytes: &[u8],
    backup_path: Option<&Path>,
    restrict_perms: bool,
) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(
        "{}.tmp.{}",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config"),
        std::process::id()
    );
    let tmp_path = dest.with_file_name(tmp_name);

    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;

        #[cfg(unix)]
        if restrict_perms {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }

        file.write_all(bytes)?;
        file.sync_all()?;
    }

    if let Some(bak) = backup_path {
        if dest.is_file() {
            let _ = std::fs::copy(dest, bak);
        }
    }

    // On Windows, rename fails if target exists; remove or replace gracefully.
    #[cfg(windows)]
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }

    if let Err(e) = std::fs::rename(&tmp_path, dest) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    #[cfg(unix)]
    if restrict_perms {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600));
    }

    #[cfg(not(unix))]
    let _ = restrict_perms;

    Ok(())
}

fn load_secrets(config_dir: &Path) -> AccountsSecretStore {
    let secret_path = config_dir.join(ACCOUNTS_SECRET_FILENAME);
    std::fs::read_to_string(&secret_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<AccountsSecretStore>(&raw).ok())
        .unwrap_or_default()
}

fn hydrate_account_secrets(config_dir: &Path, cfg: &mut LauncherConfig) {
    let store = load_secrets(config_dir);
    for acc in &mut cfg.accounts {
        if let Some(sec) = store.tokens.get(&acc.id) {
            if acc.access_token.is_empty() && !sec.access_token.is_empty() {
                acc.access_token = sec.access_token.clone();
            }
            if acc.refresh_token.is_none() && sec.refresh_token.is_some() {
                acc.refresh_token = sec.refresh_token.clone();
            }
        }
    }
}

fn save_secrets(config_dir: &Path, cfg: &LauncherConfig) {
    let mut store = AccountsSecretStore::default();
    for acc in &cfg.accounts {
        if !acc.access_token.is_empty() || acc.refresh_token.is_some() {
            store.tokens.insert(
                acc.id.clone(),
                AccountSecret {
                    access_token: acc.access_token.clone(),
                    refresh_token: acc.refresh_token.clone(),
                },
            );
        }
    }
    if let Ok(json) = serde_json::to_string_pretty(&store) {
        let secret_path = config_dir.join(ACCOUNTS_SECRET_FILENAME);
        let _ = write_file_atomic(&secret_path, json.as_bytes(), None, true);
    }
}

/// Atomically persist `LauncherConfig` into `config_dir`.
/// Account tokens are stored separately in `accounts.secret.json` with mode `0600` on Unix,
/// and stripped from `launcher_config.json`.
pub fn save_config_to(config_dir: &Path, cfg: &LauncherConfig) {
    let _ = std::fs::create_dir_all(config_dir);
    save_secrets(config_dir, cfg);

    let mut sanitized = cfg.clone();
    for acc in &mut sanitized.accounts {
        acc.access_token.clear();
        acc.refresh_token = None;
    }

    if let Ok(json) = serde_json::to_string_pretty(&sanitized) {
        let cfg_path = config_dir.join(CONFIG_FILENAME);
        let bak_path = config_dir.join(CONFIG_BACKUP_FILENAME);
        let _ = write_file_atomic(&cfg_path, json.as_bytes(), Some(&bak_path), false);
    }
}

fn parse_config_file(path: &Path) -> Option<LauncherConfig> {
    let content = std::fs::read_to_string(path).ok()?;
    let was_legacy_disabled = serde_json::from_str::<serde_json::Value>(&content)
        .ok()
        .and_then(|v| {
            v.get("auth_agent_backend")
                .and_then(|b| b.as_str())
                .map(|s| s == "Disabled")
        })
        .unwrap_or(false);
    let mut cfg = serde_json::from_str::<LauncherConfig>(&content).ok()?;
    if was_legacy_disabled {
        cfg.elyby_skin_mode = 0; // Never
        cfg.auth_agent_backend = crate::models::AuthAgentBackend::AuthlibInjector;
    }
    if cfg.meta_url.trim().is_empty() || cfg.meta_url.contains("prismlauncher") {
        cfg.meta_url = DEFAULT_FREESM_META_URL.to_string();
    }
    for inst in &mut cfg.instances {
        if matches!(inst.group.as_str(), "Импорт" | "Import" | "Imported") {
            inst.group.clear();
        }
        if matches!(
            inst.last_played.as_deref(),
            Some("Мигрировано") | Some("Migrated")
        ) {
            inst.last_played = Some("Готов".to_string());
        }
    }
    Some(cfg)
}

pub fn load_config_from(config_dir: &Path, data_dir: &Path) -> LauncherConfig {
    let cfg_path = config_dir.join(CONFIG_FILENAME);
    if let Some(mut cfg) = parse_config_file(&cfg_path) {
        hydrate_account_secrets(config_dir, &mut cfg);
        return cfg;
    }

    // Automatic recovery from `.bak` if primary config is missing or corrupted.
    let bak_path = config_dir.join(CONFIG_BACKUP_FILENAME);
    if let Some(mut cfg) = parse_config_file(&bak_path) {
        hydrate_account_secrets(config_dir, &mut cfg);
        eprintln!(
            "[AxyLauncher] Primary config {:?} was unreadable; recovered from backup {:?}",
            cfg_path, bak_path
        );
        save_config_to(config_dir, &cfg);
        return cfg;
    }

    // Migrate from ~/.local/share/axylauncher/launcher_config.json to ~/.config/axylauncher/
    let old_data_cfg = data_dir.join(CONFIG_FILENAME);
    if old_data_cfg != cfg_path {
        if let Some(mut cfg) = parse_config_file(&old_data_cfg) {
            hydrate_account_secrets(data_dir, &mut cfg);
            save_config_to(config_dir, &cfg);
            return cfg;
        }
    }

    // Migrate from legacy MineLauncher config/data directories
    if let Some(legacy_proj) = ProjectDirs::from("org", "MineLauncher", "MineLauncher") {
        for legacy_cfg in [
            legacy_proj.config_dir().join(CONFIG_FILENAME),
            legacy_proj.data_dir().join(CONFIG_FILENAME),
        ] {
            if let Some(mut cfg) = parse_config_file(&legacy_cfg) {
                if cfg.data_root_dir.trim().is_empty()
                    && legacy_proj.data_dir().join("instances").is_dir()
                {
                    cfg.data_root_dir = legacy_proj.data_dir().to_string_lossy().to_string();
                }
                save_config_to(config_dir, &cfg);
                return cfg;
            }
        }
    }

    let mut def = LauncherConfig::default();
    if let Some(java) = detect_system_javas().into_iter().next() {
        def.java_path = java;
    }
    def
}

pub fn load_config(data_dir: &PathBuf) -> LauncherConfig {
    load_config_from(&get_config_dir(), data_dir.as_path())
}

pub fn save_config(_data_dir: &PathBuf, cfg: &LauncherConfig) {
    save_config_to(&get_config_dir(), cfg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Account, AccountType};

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "axylauncher_cfg_test_{}_{}",
            label,
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_save_separates_secrets_and_restores_on_load() {
        let dir = make_temp_dir("secrets");
        let mut cfg = LauncherConfig::default();
        cfg.accounts.push(Account {
            id: "acc-1".to_string(),
            username: "Steve".to_string(),
            uuid: "00000000-0000-0000-0000-000000000001".to_string(),
            access_token: "super_secret_access_token_123".to_string(),
            refresh_token: Some("super_secret_refresh_token_456".to_string()),
            account_type: AccountType::Microsoft,
            auth_server_url: None,
            auth_login_url: None,
            auth_refresh_url: None,
            offline_skin_path: None,
            offline_skin_slim: false,
        });

        save_config_to(&dir, &cfg);

        // Main config JSON must not contain raw tokens
        let raw_main = std::fs::read_to_string(dir.join(CONFIG_FILENAME)).unwrap();
        assert!(!raw_main.contains("super_secret_access_token_123"));
        assert!(!raw_main.contains("super_secret_refresh_token_456"));

        // Secret store must exist and have 0600 permissions on Unix
        let secret_path = dir.join(ACCOUNTS_SECRET_FILENAME);
        assert!(secret_path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&secret_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Loading must re-hydrate the tokens transparently
        let loaded = load_config_from(&dir, &dir);
        assert_eq!(loaded.accounts.len(), 1);
        assert_eq!(loaded.accounts[0].access_token, "super_secret_access_token_123");
        assert_eq!(
            loaded.accounts[0].refresh_token.as_deref(),
            Some("super_secret_refresh_token_456")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovers_from_backup_when_primary_config_is_corrupted() {
        let dir = make_temp_dir("backup_recovery");
        let mut cfg = LauncherConfig::default();
        cfg.language = "en".to_string();
        save_config_to(&dir, &cfg);

        // Second save creates .bak from first valid config
        cfg.language = "de".to_string();
        save_config_to(&dir, &cfg);
        assert!(dir.join(CONFIG_BACKUP_FILENAME).is_file());

        // Corrupt primary config
        std::fs::write(dir.join(CONFIG_FILENAME), "{ broken json !!!").unwrap();

        let recovered = load_config_from(&dir, &dir);
        assert_eq!(recovered.language, "en");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_legacy_disabled_auth_agent_backend_to_never() {
        let dir = make_temp_dir("legacy_disabled_patcher");
        let mut cfg = LauncherConfig::default();
        cfg.elyby_skin_mode = 2;
        let mut val = serde_json::to_value(&cfg).unwrap();
        val["auth_agent_backend"] = serde_json::Value::String("Disabled".to_string());
        std::fs::write(
            dir.join(CONFIG_FILENAME),
            serde_json::to_string_pretty(&val).unwrap(),
        )
        .unwrap();

        let loaded = load_config_from(&dir, &dir);
        assert_eq!(loaded.elyby_skin_mode, 0);
        assert_eq!(
            loaded.auth_agent_backend,
            crate::models::AuthAgentBackend::AuthlibInjector
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
