use crate::meta::add_dir_to_zip;
use crate::nbt::{parse_nbt, write_nbt, NbtTag};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct WorldInfo {
    pub folder_name: String,
    pub display_name: String,
    pub detail: String,
    pub backup_count: usize,
    pub icon_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEntry {
    pub name: String,
    pub ip: String,
    pub icon_b64: Option<String>,
    pub accept_textures: Option<bool>,
}

fn dir_size_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total = total.saturating_add(dir_size_bytes(&p));
            } else if let Ok(meta) = entry.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{} B", bytes)
    }
}

fn parse_level_dat_summary(world_dir: &Path) -> (Option<String>, Option<String>, Option<String>) {
    let level_dat = world_dir.join("level.dat");
    let Ok(bytes) = std::fs::read(&level_dat) else {
        return (None, None, None);
    };
    let Ok((_, root)) = parse_nbt(&bytes) else {
        return (None, None, None);
    };
    let Some(data) = root.as_compound().and_then(|m| m.get("Data")).and_then(|d| d.as_compound())
    else {
        return (None, None, None);
    };

    let level_name = data
        .get("LevelName")
        .and_then(|t| t.as_str())
        .map(|s| s.to_string());

    let hardcore = data.get("hardcore").and_then(|t| t.as_byte()).unwrap_or(0) != 0;
    let game_mode = if hardcore {
        Some("Hardcore".to_string())
    } else {
        data.get("GameType").and_then(|t| t.as_i32()).map(|gt| {
            match gt {
                0 => "Survival",
                1 => "Creative",
                2 => "Adventure",
                3 => "Spectator",
                _ => "Unknown",
            }
            .to_string()
        })
    };

    let mc_ver = data
        .get("Version")
        .and_then(|v| v.as_compound())
        .and_then(|vm| vm.get("Name"))
        .and_then(|n| n.as_str())
        .map(|s| s.to_string());

    (level_name, game_mode, mc_ver)
}

pub fn world_backups_dir(instance_dir: &Path) -> PathBuf {
    instance_dir.join("backups").join("worlds")
}

pub fn list_world_backups(instance_dir: &Path, world_folder: &str) -> Vec<PathBuf> {
    let dir = world_backups_dir(instance_dir);
    let prefix = format!("{}_", world_folder);
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with(&prefix) && name.ends_with(".zip") {
                    out.push(p);
                }
            }
        }
    }
    // Sort newest first by filename timestamp
    out.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    out
}

pub fn scan_worlds(instance_dir: &Path) -> Vec<WorldInfo> {
    let saves_dir = instance_dir.join("saves");
    let mut worlds = Vec::new();
    let Ok(entries) = std::fs::read_dir(&saves_dir) else {
        return worlds;
    };

    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let folder_name = entry.file_name().to_string_lossy().to_string();
        if folder_name.ends_with(".pre_restore") {
            continue;
        }
        let (level_name, game_mode, mc_ver) = parse_level_dat_summary(&p);
        let display_name = level_name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| folder_name.clone());

        let size_str = format_size(dir_size_bytes(&p));
        let backups = list_world_backups(instance_dir, &folder_name).len();
        let dp_count = std::fs::read_dir(p.join("datapacks"))
            .map(|rd| rd.flatten().count())
            .unwrap_or(0);

        let mut parts = Vec::new();
        if let Some(gm) = game_mode {
            parts.push(gm);
        }
        if let Some(ver) = mc_ver {
            parts.push(ver);
        }
        parts.push(size_str);
        if dp_count > 0 {
            parts.push(format!("{} DP", dp_count));
        }
        if backups > 0 {
            parts.push(format!("{} backup(s)", backups));
        }

        let icon = p.join("icon.png");
        worlds.push(WorldInfo {
            folder_name,
            display_name,
            detail: parts.join(" · "),
            backup_count: backups,
            icon_path: icon.is_file().then_some(icon),
        });
    }

    worlds.sort_by(|a, b| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()));
    worlds
}

/// Create a timestamped `.zip` backup of `saves/<world_folder>` under `<instance>/backups/worlds/`.
pub fn backup_world(instance_dir: &Path, world_folder: &str) -> Result<PathBuf> {
    let world_dir = instance_dir.join("saves").join(world_folder);
    if !world_dir.is_dir() {
        bail!("World folder '{}' not found", world_folder);
    }
    let backups_dir = world_backups_dir(instance_dir);
    std::fs::create_dir_all(&backups_dir)?;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let zip_path = backups_dir.join(format!("{}_{}.zip", world_folder, ts));
    let file = std::fs::File::create(&zip_path)?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    add_dir_to_zip(&mut zip, &world_dir, &world_dir, "", opts)?;
    zip.finish()?;
    Ok(zip_path)
}

/// Restore the most recent `.zip` backup for `world_folder`, preserving a `.pre_restore` safety copy during extraction.
pub fn restore_latest_world_backup(instance_dir: &Path, world_folder: &str) -> Result<String> {
    let backups = list_world_backups(instance_dir, world_folder);
    let Some(latest) = backups.first() else {
        bail!("No backups found for world '{}'", world_folder);
    };
    let saves_dir = instance_dir.join("saves");
    let world_dir = saves_dir.join(world_folder);
    let staging = saves_dir.join(format!("{}.pre_restore", world_folder));

    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    if world_dir.exists() {
        std::fs::rename(&world_dir, &staging)?;
    }

    let extract_res: Result<()> = (|| {
        std::fs::create_dir_all(&world_dir)?;
        let file = std::fs::File::open(latest)?;
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let out_path = world_dir.join(rel);
            if entry.is_dir() {
                std::fs::create_dir_all(&out_path)?;
            } else {
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut out_f = std::fs::File::create(&out_path)?;
                std::io::copy(&mut entry, &mut out_f)?;
            }
        }
        Ok(())
    })();

    match extract_res {
        Ok(()) => {
            if staging.exists() {
                let _ = std::fs::remove_dir_all(&staging);
            }
            Ok(latest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("backup.zip")
                .to_string())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&world_dir);
            if staging.exists() {
                let _ = std::fs::rename(&staging, &world_dir);
            }
            Err(e)
        }
    }
}

/// Read `<instance>/servers.dat` NBT into a list of `ServerEntry`.
pub fn load_servers_dat(instance_dir: &Path) -> Vec<ServerEntry> {
    let path = instance_dir.join("servers.dat");
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let Ok((_, root)) = parse_nbt(&bytes) else {
        return Vec::new();
    };
    let Some(list) = root
        .as_compound()
        .and_then(|m| m.get("servers"))
        .and_then(|t| t.as_list())
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in list {
        if let Some(comp) = item.as_compound() {
            let ip = comp
                .get("ip")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if ip.is_empty() {
                continue;
            }
            let name = comp
                .get("name")
                .and_then(|t| t.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| ip.clone());
            let icon_b64 = comp
                .get("icon")
                .and_then(|t| t.as_str())
                .map(|s| s.to_string());
            let accept_textures = comp
                .get("acceptTextures")
                .and_then(|t| t.as_byte())
                .map(|b| b != 0);
            out.push(ServerEntry {
                name,
                ip,
                icon_b64,
                accept_textures,
            });
        }
    }
    out
}

/// Atomically persist `servers` back into `<instance>/servers.dat`.
pub fn save_servers_dat(instance_dir: &Path, servers: &[ServerEntry]) -> Result<()> {
    std::fs::create_dir_all(instance_dir)?;
    let items: Vec<NbtTag> = servers
        .iter()
        .map(|s| {
            let mut m = BTreeMap::new();
            m.insert("name".to_string(), NbtTag::String(s.name.clone()));
            m.insert("ip".to_string(), NbtTag::String(s.ip.clone()));
            if let Some(icon) = &s.icon_b64 {
                m.insert("icon".to_string(), NbtTag::String(icon.clone()));
            }
            if let Some(acc) = s.accept_textures {
                m.insert(
                    "acceptTextures".to_string(),
                    NbtTag::Byte(if acc { 1 } else { 0 }),
                );
            }
            NbtTag::Compound(m)
        })
        .collect();

    let mut root = BTreeMap::new();
    root.insert("servers".to_string(), NbtTag::List(10, items));
    let bytes = write_nbt("", &NbtTag::Compound(root));

    let dest = instance_dir.join("servers.dat");
    let tmp = instance_dir.join("servers.dat.tmp");
    std::fs::write(&tmp, &bytes).context("Failed to write temporary servers.dat")?;
    #[cfg(windows)]
    if dest.exists() {
        let _ = std::fs::remove_file(&dest);
    }
    std::fs::rename(&tmp, &dest).context("Failed to rename servers.dat")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_instance_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "axylauncher_worlds_test_{}_{}",
            label,
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn servers_dat_round_trip() {
        let dir = temp_instance_dir("servers");
        let list = vec![
            ServerEntry {
                name: "My SMP".to_string(),
                ip: "play.example.org:25565".to_string(),
                icon_b64: None,
                accept_textures: Some(true),
            },
            ServerEntry {
                name: "Localhost".to_string(),
                ip: "127.0.0.1".to_string(),
                icon_b64: None,
                accept_textures: None,
            },
        ];
        save_servers_dat(&dir, &list).unwrap();
        let loaded = load_servers_dat(&dir);
        assert_eq!(loaded, list);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_and_restore_world_round_trip() {
        let dir = temp_instance_dir("world_backup");
        let world = dir.join("saves").join("MyWorld");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.txt"), b"original world state").unwrap();

        let zip_path = backup_world(&dir, "MyWorld").unwrap();
        assert!(zip_path.is_file());
        assert_eq!(list_world_backups(&dir, "MyWorld").len(), 1);

        // Mutate world and restore
        std::fs::write(world.join("level.txt"), b"corrupted").unwrap();
        restore_latest_world_backup(&dir, "MyWorld").unwrap();
        let restored = std::fs::read_to_string(world.join("level.txt")).unwrap();
        assert_eq!(restored, "original world state");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
