#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod auth;
mod cats;
mod config_store;
mod crash_analyzer;
mod discord;
mod fs_dialogs;
mod i18n;
mod icon;
mod instance_icons;
mod launcher;
mod log_buffer;
mod log_sanitizer;
mod meta;
mod models;
mod nbt;
mod single_instance;
mod skins;
mod theme_reveal;
mod titlebar;
mod tray;
mod ui_icons;
mod updater;
mod worlds;

use crate::config_store::{get_config_dir, get_data_dir, load_config, save_config};
use crate::fs_dialogs::{
    detect_system_fonts, load_slint_image_any, pick_native_directory, pick_native_file,
};
use crate::log_buffer::{
    render_filtered_log, sync_log_limits_from_cfg, INST_LOG_UI_FLUSH_PENDING, LOG_MAX_LINES,
    LOG_STOP_ON_OVERFLOW, LOG_UI_FLUSH_PENDING,
};
use crate::single_instance::{SingleInstanceGuard, SingleInstanceOutcome};

use crate::auth::{
    authenticate_yggdrasil, create_offline_account, create_offline_account_with_options,
    fetch_patcher_versions, generate_random_nickname, poll_microsoft_device_flow, random_icon_id,
    refresh_microsoft_account, refresh_yggdrasil_account, start_microsoft_device_flow,
};
use crate::launcher::{copy_png_to_clipboard, detect_system_javas, launch_instance};
use crate::meta::{
    copy_dir_recursive, dir_name_from_string, export_instance_archive, extract_world_zip,
    import_prism_freesm_instances, rename_instance_folder, write_instance_cfg, MetaClient,
};
use crate::models::*;
use crate::skins::{
    fetch_account_avatar_skin, fetch_mc_profile_skins_capes, generate_m3_palette_from_hex,
    import_skin_from_url, import_skin_from_username, parse_hex_rgb, render_cape_or_elytra,
    render_placeholder_cape, render_placeholder_skin, render_skin_3d, render_skin_front_back,
    render_skin_head_avatar, reset_mc_skin, rgb_to_hex, set_mc_cape, upload_mc_skin,
};
use crate::discord::DiscordRpcController;
use crate::icon::{ensure_linux_desktop_icon_integration, render_logo_slint_image};
use crate::instance_icons::{
    instance_icon_image, instance_icon_name, load_custom_icon_image, normalize_icon_id,
    resolve_instance_icon_image, scan_saved_custom_instance_icons, INSTANCE_ICON_COUNT,
};
use crate::tray::TrayController;
use anyhow::Result;
use slint::{Model, ModelRc, SharedString, VecModel};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

slint::include_modules!();

// Native file dialogs, image loader, and font detection moved to `src/fs_dialogs.rs`.

// Config persistence moved to `src/config_store.rs`.

// Log filtering and limit atomics moved to `src/log_buffer.rs`.

fn append_log_to_ui(
    weak: &slint::Weak<MainWindow>,
    log_buf: &Arc<Mutex<Vec<String>>>,
    msg: String,
) {
    use std::sync::atomic::Ordering;
    let max_lines = LOG_MAX_LINES.load(Ordering::Relaxed).max(100);
    let stop_overflow = LOG_STOP_ON_OVERFLOW.load(Ordering::Relaxed);
    let rendered_line = msg.trim_end_matches('\n').to_string();
    let is_game_stream = rendered_line.starts_with("[STDOUT]")
        || rendered_line.starts_with("[STDERR]");
    {
        let mut buf = log_buf.lock().unwrap();
        if stop_overflow && buf.len() >= max_lines {
            return;
        }
        buf.push(rendered_line.clone());
        if !stop_overflow && buf.len() > max_lines {
            let excess = buf.len() - max_lines;
            buf.drain(0..excess);
        }
    }

    // Update bottom status bar only for launcher messages, never for raw game [STDOUT]/[STDERR] spam
    if !is_game_stream {
        let weak_st = weak.clone();
        let status_line = rendered_line.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak_st.upgrade() {
                let lower = status_line.to_lowercase();
                let is_err = lower.contains("ошибка")
                    || lower.contains("error")
                    || lower.contains("exception")
                    || lower.contains("fatal")
                    || lower.contains("⚠");
                ui.set_status_is_error(is_err);
                ui.set_status_text(SharedString::from(status_line));
            }
        });
    }

    // Coalesce console text updates so high-volume Minecraft stdout never starves the UI event loop
    if !LOG_UI_FLUSH_PENDING.swap(true, Ordering::AcqRel) {
        let weak = weak.clone();
        let log_buf = log_buf.clone();
        let _ = slint::invoke_from_event_loop(move || {
            LOG_UI_FLUSH_PENDING.store(false, Ordering::Release);
            if let Some(ui) = weak.upgrade() {
                let filter_idx = ui.get_console_filter_idx();
                let text = {
                    let buf = log_buf.lock().unwrap();
                    render_filtered_log(&buf, filter_idx)
                };
                ui.set_console_log(SharedString::from(text));
            }
        });
    }
}

fn append_instance_log_to_ui(
    weak: &slint::Weak<MainWindow>,
    instance_logs: &Arc<Mutex<std::collections::HashMap<String, Vec<String>>>>,
    config: &Arc<Mutex<LauncherConfig>>,
    inst_id: &str,
    msg: String,
) {
    use std::sync::atomic::Ordering;
    let max_lines = LOG_MAX_LINES.load(Ordering::Relaxed).max(100);
    let stop_overflow = LOG_STOP_ON_OVERFLOW.load(Ordering::Relaxed);
    let rendered_line = msg.trim_end_matches('\n').to_string();
    {
        let mut map = instance_logs.lock().unwrap();
        let buf = map.entry(inst_id.to_string()).or_default();
        if stop_overflow && buf.len() >= max_lines {
            return;
        }
        buf.push(rendered_line);
        if !stop_overflow && buf.len() > max_lines {
            let excess = buf.len() - max_lines;
            buf.drain(0..excess);
        }
    }
    let is_selected = {
        let cfg = config.lock().unwrap();
        cfg.selected_instance_id.as_deref() == Some(inst_id)
    };
    if !is_selected {
        return;
    }
    if !INST_LOG_UI_FLUSH_PENDING.swap(true, Ordering::AcqRel) {
        let weak = weak.clone();
        let instance_logs = instance_logs.clone();
        let inst_id_owned = inst_id.to_string();
        let _ = slint::invoke_from_event_loop(move || {
            INST_LOG_UI_FLUSH_PENDING.store(false, Ordering::Release);
            if let Some(ui) = weak.upgrade() {
                let filter_idx = ui.get_instance_console_filter_idx();
                let text = {
                    let map = instance_logs.lock().unwrap();
                    map.get(&inst_id_owned)
                        .map(|buf| render_filtered_log(buf, filter_idx))
                        .unwrap_or_default()
                };
                ui.set_instance_console_log(SharedString::from(text));
            }
        });
    }
}

fn sync_instance_console_to_ui(
    ui: &MainWindow,
    instance_logs: &Arc<Mutex<std::collections::HashMap<String, Vec<String>>>>,
    inst_id: &str,
) {
    let filter_idx = ui.get_instance_console_filter_idx();
    let text = {
        let map = instance_logs.lock().unwrap();
        map.get(inst_id)
            .map(|buf| render_filtered_log(buf, filter_idx))
            .unwrap_or_default()
    };
    ui.set_instance_console_log(SharedString::from(text));
}

fn make_filter_rows(items: &[(&str, &str)]) -> ModelRc<UiFilterRow> {
    let mut rows = Vec::new();
    for chunk in items.chunks(5) {
        let chips: Vec<UiFilterChip> = chunk
            .iter()
            .map(|(id, label)| UiFilterChip {
                id: (*id).into(),
                label: (*label).into(),
                selected: false,
            })
            .collect();
        rows.push(UiFilterRow {
            chips: ModelRc::from(Rc::new(VecModel::from(chips))),
        });
    }
    ModelRc::from(Rc::new(VecModel::from(rows)))
}

fn apply_catalog_filter_preset(ui: &MainWindow, kind: &str, provider_idx: i32) {
    let is_modpack = kind == "modpack";
    // For modpack: 0=Modrinth, 1=CurseForge, 2=FTB, 3=Technic, 4=ATLauncher
    // For assets:  0=Modrinth, 1=CurseForge, 2=Оба
    let is_cf = provider_idx == 1;
    let is_mr_or_both = provider_idx == 0 || (!is_modpack && provider_idx == 2);

    let sort_opts: Vec<SharedString> = if is_cf {
        vec![
            "Популярность".into(),
            "Загрузки".into(),
            "Обновлено".into(),
            "Новые".into(),
            "Релевантность".into(),
        ]
    } else if is_mr_or_both {
        vec![
            "Релевантность".into(),
            "Загрузки".into(),
            "Подписчики".into(),
            "Обновлено".into(),
            "Новые".into(),
        ]
    } else {
        vec!["Популярность".into()]
    };
    let default_sort = sort_opts.first().cloned().unwrap_or_else(|| "Релевантность".into());
    ui.set_catalog_sort_options(ModelRc::from(Rc::new(VecModel::from(sort_opts))));
    ui.set_catalog_filter_sort(default_sort);
    ui.set_catalog_filter_mc("Все".into());
    ui.set_catalog_filter_open_source(false);
    ui.set_catalog_flt_client(false);
    ui.set_catalog_flt_server(false);

    ui.set_catalog_supports_mc(is_cf || is_mr_or_both);
    ui.set_catalog_supports_os(is_mr_or_both);
    ui.set_catalog_supports_side(is_mr_or_both && (kind == "mod" || kind == "modpack"));

    let loader_items: Vec<(&str, &str)> = if !(is_cf || is_mr_or_both) {
        vec![]
    } else if kind == "mod" || kind == "modpack" {
        vec![
            ("fabric", "Fabric"),
            ("forge", "Forge"),
            ("neoforge", "NeoForge"),
            ("quilt", "Quilt"),
        ]
    } else if kind == "shader" && is_mr_or_both {
        vec![
            ("iris", "Iris"),
            ("optifine", "OptiFine"),
            ("canvas", "Canvas"),
            ("vanilla", "Vanilla"),
        ]
    } else {
        vec![]
    };
    let loader_chips: Vec<UiFilterChip> = loader_items
        .into_iter()
        .map(|(id, label)| UiFilterChip {
            id: id.into(),
            label: label.into(),
            selected: false,
        })
        .collect();
    ui.set_catalog_loader_chips(ModelRc::from(Rc::new(VecModel::from(loader_chips))));

    let cats: &[(&str, &str)] = if is_cf {
        match kind {
            "mod" => &[
                ("422", "Приключения"),
                ("423", "Технологии"),
                ("419", "Магия"),
                ("421", "Библиотеки"),
                ("420", "Хранение"),
                ("436", "Еда"),
                ("414", "Мобы"),
                ("406", "Миры"),
                ("424", "Декор"),
                ("434", "Снаряжение"),
                ("435", "Утилиты"),
                ("409", "Редстоун"),
                ("417", "Карты и инфо"),
                ("467", "Оптимизация"),
            ],
            "modpack" => &[
                ("4475", "Приключения"),
                ("4472", "Технологии"),
                ("4473", "Магия"),
                ("4478", "Квесты"),
                ("4479", "Хардкор"),
                ("4481", "Лёгкие"),
                ("4483", "Бой"),
                ("4484", "Мультиплеер"),
                ("4487", "Skyblock"),
                ("4476", "Исследование"),
                ("4480", "С картой"),
                ("4477", "Мини-игры"),
            ],
            "resourcepack" => &[
                ("393", "16x"),
                ("394", "32x"),
                ("395", "64x"),
                ("396", "128x"),
                ("397", "256x"),
                ("398", "512x+"),
                ("403", "Ванильные"),
                ("400", "Стимпанк"),
                ("401", "Модерн"),
                ("404", "Средневековье"),
                ("405", "Анимированные"),
                ("4465", "Для модов"),
                ("5193", "Шрифты"),
            ],
            "shader" => &[
                ("6553", "Реалистичные"),
                ("6554", "Фэнтези"),
                ("6555", "Ванильные"),
            ],
            "datapack" => &[
                ("6946", "Приключения"),
                ("6948", "Магия"),
                ("6949", "Технологии"),
                ("6950", "Утилиты"),
                ("6951", "Миры"),
                ("6952", "Разное"),
            ],
            "world" => &[
                ("248", "Приключения"),
                ("249", "Творчество"),
                ("250", "Игровые карты"),
                ("251", "С модами"),
                ("252", "Паркур"),
                ("253", "Головоломки"),
                ("254", "Выживание"),
            ],
            _ => &[],
        }
    } else if is_mr_or_both {
        match kind {
            "mod" => &[
                ("optimization", "Оптимизация"),
                ("technology", "Технологии"),
                ("magic", "Магия"),
                ("adventure", "Приключения"),
                ("utility", "Утилиты"),
                ("decoration", "Декор"),
                ("library", "Библиотеки"),
                ("food", "Еда"),
                ("cursed", "Проклятые"),
                ("equipment", "Снаряжение"),
                ("storage", "Хранение"),
                ("mobs", "Мобы"),
                ("worldgen", "Миры"),
                ("economy", "Экономика"),
                ("social", "Социальное"),
                ("minigame", "Мини-игры"),
                ("game-mechanics", "Механики"),
                ("management", "Управление"),
                ("transportation", "Транспорт"),
            ],
            "modpack" => &[
                ("optimization", "Оптимизация"),
                ("technology", "Технологии"),
                ("magic", "Магия"),
                ("adventure", "Приключения"),
                ("quests", "Квесты"),
                ("challenging", "Сложные"),
                ("combat", "Бой"),
                ("lightweight", "Лёгкие"),
                ("multiplayer", "Мультиплеер"),
                ("kitchen-sink", "Сборная солянка"),
            ],
            "resourcepack" => &[
                ("vanilla-like", "Ванильные"),
                ("realistic", "Реалистичные"),
                ("simplistic", "Упрощённые"),
                ("themed", "Тематические"),
                ("tweaks", "Твики"),
                ("decoration", "Декор"),
                ("modded", "Для модов"),
                ("utility", "Утилиты"),
                ("combat", "Бой"),
                ("cursed", "Проклятые"),
            ],
            "shader" => &[
                ("realistic", "Реалистичные"),
                ("semi-realistic", "Полуреалистичные"),
                ("vanilla-like", "Ванильные"),
                ("fantasy", "Фэнтези"),
                ("cartoon", "Мультяшные"),
                ("potato", "Для слабых ПК"),
                ("path-tracing", "Трассировка лучей"),
                ("pbr", "PBR"),
                ("shadows", "Тени"),
                ("reflections", "Отражения"),
                ("atmosphere", "Атмосфера"),
                ("bloom", "Свечение"),
                ("foliage", "Растительность"),
                ("cursed", "Проклятые"),
            ],
            "datapack" => &[
                ("adventure", "Приключения"),
                ("worldgen", "Миры"),
                ("magic", "Магия"),
                ("technology", "Технологии"),
                ("utility", "Утилиты"),
                ("optimization", "Оптимизация"),
                ("decoration", "Декор"),
                ("equipment", "Снаряжение"),
                ("food", "Еда"),
                ("mobs", "Мобы"),
                ("storage", "Хранение"),
                ("economy", "Экономика"),
                ("minigame", "Мини-игры"),
                ("game-mechanics", "Механики"),
                ("cursed", "Проклятые"),
            ],
            _ => &[],
        }
    } else {
        &[]
    };
    ui.set_catalog_category_rows(make_filter_rows(cats));
}

fn read_catalog_filter_from_ui(ui: &MainWindow) -> meta::CatalogFilter {
    let sort_key = match ui.get_catalog_filter_sort().as_str() {
        "Загрузки" => "downloads",
        "Обновлено" => "updated",
        "Новые" => "newest",
        "Подписчики" => "follows",
        "Популярность" => "popularity",
        _ => "relevance",
    }
    .to_string();

    let mc_raw = ui.get_catalog_filter_mc().to_string();
    let mc_version = if mc_raw.trim().is_empty() || mc_raw == "Все" {
        String::new()
    } else {
        mc_raw
    };

    let mut loaders = Vec::new();
    let lmodel = ui.get_catalog_loader_chips();
    for i in 0..lmodel.row_count() {
        if let Some(chip) = lmodel.row_data(i) {
            if chip.selected {
                loaders.push(chip.id.to_string());
            }
        }
    }

    let mut category_ids = Vec::new();
    let rmodel = ui.get_catalog_category_rows();
    for r in 0..rmodel.row_count() {
        if let Some(row) = rmodel.row_data(r) {
            for c in 0..row.chips.row_count() {
                if let Some(chip) = row.chips.row_data(c) {
                    if chip.selected {
                        category_ids.push(chip.id.to_string());
                    }
                }
            }
        }
    }

    meta::CatalogFilter {
        sort_key,
        mc_version,
        loaders,
        category_ids,
        client_side: ui.get_catalog_flt_client(),
        server_side: ui.get_catalog_flt_server(),
        open_source: ui.get_catalog_filter_open_source(),
    }
}

fn open_modpack_download_modal(ui: &MainWindow, title: &str, provider: &str) {
    ui.set_download_modal_title(i18n::translate_current("Загрузка сборки").into());
    ui.set_download_modal_subtitle(format!("{} • {}", title, provider).into());
    ui.set_download_modal_status(
        i18n::translate_current("Скачивание и распаковка модпака...").into(),
    );
    ui.set_download_modal_progress(0.08);
    ui.set_download_modal_done(false);
    ui.set_download_modal_error(false);
    ui.set_show_download_modal(true);
    ui.set_is_busy(true);
    ui.set_launch_progress(0.08);
    ui.set_status_is_error(false);
    ui.set_status_text(format!("Загрузка сборки «{}»...", title).into());
}

async fn finalize_modpack_instance_and_prepare(
    ui_weak: slint::Weak<MainWindow>,
    config: Arc<Mutex<LauncherConfig>>,
    data_dir: PathBuf,
    meta: Arc<MetaClient>,
    log_buf: Arc<Mutex<Vec<String>>>,
    mut inst: Instance,
    provider: ExternalProvider,
    pid: String,
    instances_dir: PathBuf,
    icons_dir: PathBuf,
) {
    let icon_save = icons_dir.join(format!("pack_{}", inst.id));
    if let Some(saved_icon) = meta
        .fetch_external_modpack_icon(provider, &pid, &inst.name, &icon_save)
        .await
    {
        inst.custom_icon_path = saved_icon.to_string_lossy().to_string();
    }
    write_instance_cfg(&instances_dir, &inst);

    let inst_id_done = inst.id.clone();
    let inst_name = inst.name.clone();
    inst.status_state = "incomplete".to_string();
    let inst_clone = inst.clone();
    let cfg_snapshot = {
        let mut cfg = config.lock().unwrap();
        cfg.selected_instance_id = Some(inst.id.clone());
        cfg.instances.push(inst);
        save_config(&data_dir, &cfg);
        let cfg_clone = cfg.clone();
        let w = ui_weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() {
                sync_ui_from_config(&ui, &cfg_clone);
                ui.set_download_modal_progress(0.45);
                ui.set_launch_progress(0.45);
                ui.set_download_modal_status(
                    i18n::translate_current("Подготовка и скачивание файлов Minecraft...").into(),
                );
            }
        });
        cfg.clone()
    };

    let w_log = ui_weak.clone();
    let lb_log = log_buf.clone();
    let w_prog = ui_weak.clone();
    let res = launcher::prepare_instance(
        meta,
        cfg_snapshot,
        inst_clone,
        data_dir.clone(),
        move |line| {
            append_log_to_ui(&w_log, &lb_log, line);
        },
        move |p, msg| {
            let scaled = 0.45 + p.clamp(0.0, 1.0) * 0.55;
            let w = w_prog.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_download_modal_progress(scaled);
                    ui.set_download_modal_status(msg.clone().into());
                    ui.set_launch_progress(scaled);
                    ui.set_status_text(msg.into());
                }
            });
        },
    )
    .await;

    match res {
        Ok(()) => {
            let cfg_clone = {
                let mut cfg = config.lock().unwrap();
                if let Some(slot) = cfg.instances.iter_mut().find(|i| i.id == inst_id_done) {
                    slot.status_state = "ready".to_string();
                }
                save_config(&data_dir, &cfg);
                cfg.clone()
            };
            let w = ui_weak.clone();
            let done_name = inst_name.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    sync_ui_from_config(&ui, &cfg_clone);
                    ui.set_download_modal_progress(1.0);
                    ui.set_download_modal_done(true);
                    ui.set_download_modal_error(false);
                    ui.set_download_modal_status(
                        format!(
                            "Сборка «{}» полностью загружена и готова к запуску!",
                            done_name
                        )
                        .into(),
                    );
                    ui.set_is_busy(false);
                    ui.set_launch_progress(0.0);
                    ui.set_status_is_error(false);
                    ui.set_status_text(
                        format!("Сборка «{}» готова к запуску", done_name).into(),
                    );
                }
            });
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Modpack] Instance '{}' installed and prepared.", inst_name),
            );
        }
        Err(e) => {
            let err_msg = format!("Ошибка загрузки сборки: {}", e);
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Modpack] Failed to download instance: {}", e),
            );
            let w = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_download_modal_error(true);
                    ui.set_download_modal_done(false);
                    ui.set_download_modal_status(err_msg.clone().into());
                    ui.set_is_busy(false);
                    ui.set_launch_progress(0.0);
                    ui.set_status_is_error(true);
                    ui.set_status_text(err_msg.into());
                }
            });
        }
    }
}

fn asset_icons_cache_dir() -> PathBuf {
    get_data_dir().join("cache").join("asset_icons")
}

fn file_sha1_hex(path: &std::path::Path) -> Option<String> {
    use sha1::{Digest, Sha1};
    let bytes = std::fs::read(path).ok()?;
    Some(hex::encode(Sha1::digest(&bytes)))
}

fn decode_icon_bytes_to_slint(bytes: &[u8]) -> Option<slint::Image> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (dyn_img.width(), dyn_img.height());
    let resized = if w > 64 || h > 64 {
        dyn_img.resize_exact(64, 64, image::imageops::FilterType::Triangle)
    } else {
        dyn_img
    };
    let rgba = resized.to_rgba8();
    let (rw, rh) = rgba.dimensions();
    let mut pixel_buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rw, rh);
    pixel_buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
    Some(slint::Image::from_rgba8(pixel_buf))
}

fn extract_icon_from_archive(path: &std::path::Path, is_mod: bool) -> Option<slint::Image> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;

    let mut candidate_paths: Vec<String> = Vec::new();
    if is_mod {
        // 1. Fabric: fabric.mod.json
        if let Ok(mut f) = archive.by_name("fabric.mod.json") {
            let mut s = String::new();
            if f.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                    if let Some(ic) = v["icon"].as_str() {
                        candidate_paths.push(ic.trim_start_matches('/').to_string());
                    } else if let Some(obj) = v["icon"].as_object() {
                        if let Some(best) = obj
                            .iter()
                            .max_by_key(|(k, _)| k.parse::<u32>().unwrap_or(0))
                            .and_then(|(_, val)| val.as_str())
                        {
                            candidate_paths.push(best.trim_start_matches('/').to_string());
                        }
                    }
                }
            }
        }
        // 2. Quilt: quilt.mod.json
        if candidate_paths.is_empty() {
            if let Ok(mut f) = archive.by_name("quilt.mod.json") {
                let mut s = String::new();
                if f.read_to_string(&mut s).is_ok() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                        let ic_val = &v["quilt_loader"]["metadata"]["icon"];
                        if let Some(ic) = ic_val.as_str() {
                            candidate_paths.push(ic.trim_start_matches('/').to_string());
                        } else if let Some(obj) = ic_val.as_object() {
                            if let Some(best) = obj
                                .iter()
                                .max_by_key(|(k, _)| k.parse::<u32>().unwrap_or(0))
                                .and_then(|(_, val)| val.as_str())
                            {
                                candidate_paths.push(best.trim_start_matches('/').to_string());
                            }
                        }
                    }
                }
            }
        }
        // 3. Forge / NeoForge: META-INF/neoforge.mods.toml or META-INF/mods.toml
        if candidate_paths.is_empty() {
            for toml_name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
                if let Ok(mut f) = archive.by_name(toml_name) {
                    let mut s = String::new();
                    if f.read_to_string(&mut s).is_ok() {
                        for line in s.lines() {
                            let trimmed = line.trim();
                            if trimmed.starts_with("logoFile") {
                                if let Some((_, rhs)) = trimmed.split_once('=') {
                                    let val = rhs
                                        .split('#')
                                        .next()
                                        .unwrap_or("")
                                        .trim()
                                        .trim_matches('"')
                                        .trim_matches('\'')
                                        .trim_start_matches('/');
                                    if !val.is_empty() {
                                        candidate_paths.push(val.to_string());
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                if !candidate_paths.is_empty() {
                    break;
                }
            }
        }
        // 4. Legacy Forge: mcmod.info
        if candidate_paths.is_empty() {
            if let Ok(mut f) = archive.by_name("mcmod.info") {
                let mut s = String::new();
                if f.read_to_string(&mut s).is_ok() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                        let first = v.as_array().and_then(|a| a.first()).or_else(|| {
                            v["modList"].as_array().and_then(|a| a.first())
                        });
                        if let Some(ic) = first.and_then(|m| m["logoFile"].as_str()) {
                            let clean = ic.trim_start_matches('/');
                            if !clean.is_empty() {
                                candidate_paths.push(clean.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    for fallback in ["pack.png", "icon.png", "logo.png"] {
        candidate_paths.push(fallback.to_string());
    }

    for cand in candidate_paths {
        if let Ok(mut entry) = archive.by_name(&cand) {
            if entry.size() > 0 && entry.size() <= 4 * 1024 * 1024 {
                let mut buf = Vec::with_capacity(entry.size() as usize);
                if entry.read_to_end(&mut buf).is_ok() {
                    if let Some(img) = decode_icon_bytes_to_slint(&buf) {
                        return Some(img);
                    }
                }
            }
        }
    }
    None
}

fn load_asset_icon(path: &std::path::Path, is_mod: bool) -> Option<slint::Image> {
    if let Some(img) = extract_icon_from_archive(path, is_mod) {
        return Some(img);
    }
    if let Some(sha) = file_sha1_hex(path) {
        let cached = asset_icons_cache_dir().join(format!("{}.png", sha));
        if cached.is_file() {
            if let Ok(bytes) = std::fs::read(&cached) {
                return decode_icon_bytes_to_slint(&bytes);
            }
        }
    }
    None
}

#[derive(Default)]
struct ParsedAssetMeta {
    name: String,
    version: String,
    authors: String,
    description: String,
    homepage: String,
    loader_tag: String,
}

fn strip_mc_formatting(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '§' {
            let _ = chars.next();
            continue;
        }
        if c == '\n' || c == '\r' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn json_text_to_string(v: &serde_json::Value) -> String {
    if let Some(s) = v.as_str() {
        return strip_mc_formatting(s);
    }
    if let Some(arr) = v.as_array() {
        let mut buf = String::new();
        for item in arr {
            buf.push_str(&json_text_to_string(item));
        }
        return buf.trim().to_string();
    }
    if let Some(obj) = v.as_object() {
        let mut buf = obj
            .get("text")
            .and_then(|t| t.as_str())
            .map(strip_mc_formatting)
            .unwrap_or_default();
        if let Some(extra) = obj.get("extra") {
            buf.push_str(&json_text_to_string(extra));
        }
        return buf.trim().to_string();
    }
    String::new()
}

fn extract_toml_field(s: &str, key: &str) -> String {
    let mut in_multiline = false;
    let mut multi_buf = String::new();
    for line in s.lines() {
        let trimmed = line.trim();
        if in_multiline {
            if let Some(end_idx) = trimmed.find("'''").or_else(|| trimmed.find("\"\"\"")) {
                multi_buf.push_str(&trimmed[..end_idx]);
                return multi_buf.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            if !multi_buf.is_empty() {
                multi_buf.push(' ');
            }
            multi_buf.push_str(trimmed);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(rhs) = rest.strip_prefix('=') {
                let rhs = rhs.trim();
                if let Some(after) = rhs.strip_prefix("'''").or_else(|| rhs.strip_prefix("\"\"\"")) {
                    if let Some(end_idx) = after.find("'''").or_else(|| after.find("\"\"\"")) {
                        return after[..end_idx]
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                    }
                    in_multiline = true;
                    multi_buf.push_str(after);
                    continue;
                }
                let val = rhs
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                if !val.is_empty() && !val.starts_with("${") {
                    return val.to_string();
                }
            }
        }
    }
    String::new()
}

fn format_system_time_date(st: std::time::SystemTime) -> String {
    let secs = st
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if secs <= 0 {
        return String::new();
    }
    // Howard Hinnant civil-from-days algorithm (UTC date YYYY-MM-DD)
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{:04}-{:02}-{:02}", year, m, d)
}

fn extract_asset_metadata(path: &std::path::Path, sub: &str) -> ParsedAssetMeta {
    use std::io::Read;
    let mut meta = ParsedAssetMeta::default();

    if path.is_dir() {
        meta.loader_tag = i18n::translate_current("Папка").to_string();
        if matches!(sub, "resourcepacks" | "datapacks") {
            let mcmeta = path.join("pack.mcmeta");
            if let Ok(s) = std::fs::read_to_string(&mcmeta) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                    meta.description = json_text_to_string(&v["pack"]["description"]);
                    if let Some(pf) = v["pack"]["pack_format"].as_i64() {
                        meta.version = format!("Format {}", pf);
                    }
                }
            }
        }
        return meta;
    }

    let Ok(file) = std::fs::File::open(path) else {
        return meta;
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return meta;
    };

    if sub == "mods" {
        // 1. Fabric: fabric.mod.json
        if let Ok(mut f) = archive.by_name("fabric.mod.json") {
            let mut s = String::new();
            if f.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                    meta.loader_tag = "Fabric".to_string();
                    if let Some(n) = v["name"].as_str() {
                        meta.name = n.trim().to_string();
                    }
                    if let Some(ver) = v["version"].as_str() {
                        meta.version = ver.trim().to_string();
                    }
                    if let Some(desc) = v["description"].as_str() {
                        meta.description = strip_mc_formatting(desc);
                    }
                    if let Some(arr) = v["authors"].as_array() {
                        let names: Vec<String> = arr
                            .iter()
                            .filter_map(|a| {
                                a.as_str()
                                    .map(|s| s.to_string())
                                    .or_else(|| a["name"].as_str().map(|s| s.to_string()))
                            })
                            .take(4)
                            .collect();
                        meta.authors = names.join(", ");
                    }
                    if let Some(hp) = v["contact"]["homepage"]
                        .as_str()
                        .or_else(|| v["contact"]["sources"].as_str())
                    {
                        if hp.starts_with("http://") || hp.starts_with("https://") {
                            meta.homepage = hp.to_string();
                        }
                    }
                    return meta;
                }
            }
        }

        // 2. Quilt: quilt.mod.json
        if let Ok(mut f) = archive.by_name("quilt.mod.json") {
            let mut s = String::new();
            if f.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                    meta.loader_tag = "Quilt".to_string();
                    let ql = &v["quilt_loader"];
                    let md = &ql["metadata"];
                    if let Some(n) = md["name"].as_str() {
                        meta.name = n.trim().to_string();
                    }
                    if let Some(ver) = ql["version"].as_str() {
                        meta.version = ver.trim().to_string();
                    }
                    if let Some(desc) = md["description"].as_str() {
                        meta.description = strip_mc_formatting(desc);
                    }
                    if let Some(obj) = md["contributors"].as_object() {
                        let names: Vec<String> = obj.keys().take(4).cloned().collect();
                        meta.authors = names.join(", ");
                    }
                    if let Some(hp) = md["contact"]["homepage"]
                        .as_str()
                        .or_else(|| md["contact"]["sources"].as_str())
                    {
                        if hp.starts_with("http://") || hp.starts_with("https://") {
                            meta.homepage = hp.to_string();
                        }
                    }
                    return meta;
                }
            }
        }

        // 3. NeoForge / Forge: META-INF/neoforge.mods.toml or META-INF/mods.toml
        for (toml_name, tag) in [
            ("META-INF/neoforge.mods.toml", "NeoForge"),
            ("META-INF/mods.toml", "Forge"),
        ] {
            let toml_text = {
                if let Ok(mut f) = archive.by_name(toml_name) {
                    let mut s = String::new();
                    if f.read_to_string(&mut s).is_ok() {
                        Some(s)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(s) = toml_text {
                meta.loader_tag = tag.to_string();
                meta.name = extract_toml_field(&s, "displayName");
                meta.version = extract_toml_field(&s, "version");
                meta.authors = extract_toml_field(&s, "authors");
                meta.description = strip_mc_formatting(&extract_toml_field(&s, "description"));
                let url = extract_toml_field(&s, "displayURL");
                if url.starts_with("http://") || url.starts_with("https://") {
                    meta.homepage = url;
                }
                // Fallback version from META-INF/MANIFEST.MF if ${file.jarVersion}
                if meta.version.is_empty() {
                    if let Ok(mut mf) = archive.by_name("META-INF/MANIFEST.MF") {
                        let mut ms = String::new();
                        if mf.read_to_string(&mut ms).is_ok() {
                            for line in ms.lines() {
                                if let Some(v) = line.strip_prefix("Implementation-Version:") {
                                    let v = v.trim();
                                    if !v.is_empty() {
                                        meta.version = v.to_string();
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                return meta;
            }
        }

        // 4. Legacy Forge: mcmod.info
        if let Ok(mut f) = archive.by_name("mcmod.info") {
            let mut s = String::new();
            if f.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                    let first = v
                        .as_array()
                        .and_then(|a| a.first())
                        .or_else(|| v["modList"].as_array().and_then(|a| a.first()));
                    if let Some(m) = first {
                        meta.loader_tag = "Forge".to_string();
                        if let Some(n) = m["name"].as_str() {
                            meta.name = n.trim().to_string();
                        }
                        if let Some(ver) = m["version"].as_str() {
                            meta.version = ver.trim().to_string();
                        }
                        if let Some(desc) = m["description"].as_str() {
                            meta.description = strip_mc_formatting(desc);
                        }
                        if let Some(arr) = m["authorList"].as_array().or_else(|| m["authors"].as_array()) {
                            let names: Vec<String> = arr
                                .iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .take(4)
                                .collect();
                            meta.authors = names.join(", ");
                        }
                        if let Some(url) = m["url"].as_str() {
                            if url.starts_with("http://") || url.starts_with("https://") {
                                meta.homepage = url.to_string();
                            }
                        }
                        return meta;
                    }
                }
            }
        }
    } else if matches!(sub, "resourcepacks" | "datapacks") {
        meta.loader_tag = "ZIP".to_string();
        if let Ok(mut f) = archive.by_name("pack.mcmeta") {
            let mut s = String::new();
            if f.read_to_string(&mut s).is_ok() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) {
                    meta.description = json_text_to_string(&v["pack"]["description"]);
                    if let Some(pf) = v["pack"]["pack_format"].as_i64() {
                        meta.version = format!("Format {}", pf);
                    }
                }
            }
        }
    } else if sub == "shaderpacks" {
        meta.loader_tag = "ZIP".to_string();
    }

    meta
}

fn dir_size_bytes(path: &std::path::Path) -> u64 {
    if path.is_file() {
        return path.metadata().map(|m| m.len()).unwrap_or(0);
    }
    let mut total = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            } else if p.is_dir() {
                total += dir_size_bytes(&p);
            }
        }
    }
    total
}

fn scan_installed_assets(
    instances_dir: &PathBuf,
    inst_id: &str,
    sub: &str,
    query: &str,
    status_filter: i32,
    sort_mode: &str,
    selected_set: Option<&std::collections::HashSet<String>>,
) -> Vec<UiInstalledAsset> {
    let dir = instances_dir.join(inst_id).join(".minecraft").join(sub);
    let is_mod = sub == "mods";
    let q_lower = query.trim().to_lowercase();
    let mb_unit = i18n::translate_current("МБ");
    let kb_unit = i18n::translate_current("КБ");

    struct RowSort {
        item: UiInstalledAsset,
        size_bytes: u64,
        modified_secs: u64,
    }

    let mut rows: Vec<RowSort> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if fname.starts_with('.') {
                continue;
            }
            let is_dir = path.is_dir();
            if is_mod {
                if !path.is_file() {
                    continue;
                }
                let low = fname.to_lowercase();
                if !low.ends_with(".jar") && !low.ends_with(".jar.disabled") {
                    continue;
                }
            } else if !is_dir {
                if !path.is_file() {
                    continue;
                }
                let low = fname.to_lowercase();
                if !low.ends_with(".zip")
                    && !low.ends_with(".zip.disabled")
                    && !low.ends_with(".jar")
                    && !low.ends_with(".jar.disabled")
                {
                    continue;
                }
            }

            let enabled = !fname.ends_with(".disabled");
            if status_filter == 1 && !enabled {
                continue;
            }
            if status_filter == 2 && enabled {
                continue;
            }

            let parsed = extract_asset_metadata(&path, sub);
            let fallback_name = {
                let mut s = fname.trim_end_matches(".disabled");
                for ext in [".jar", ".JAR", ".zip", ".ZIP"] {
                    if let Some(stripped) = s.strip_suffix(ext) {
                        s = stripped;
                        break;
                    }
                }
                s.to_string()
            };
            let display_name = if !parsed.name.is_empty() {
                parsed.name.clone()
            } else {
                fallback_name
            };

            if !q_lower.is_empty() {
                let hay = format!(
                    "{} {} {} {} {} {}",
                    display_name,
                    fname,
                    parsed.version,
                    parsed.authors,
                    parsed.description,
                    parsed.loader_tag
                )
                .to_lowercase();
                if !hay.contains(&q_lower) {
                    continue;
                }
            }

            let meta_fs = entry.metadata().ok();
            let size_bytes = if is_dir {
                dir_size_bytes(&path)
            } else {
                meta_fs.as_ref().map(|m| m.len()).unwrap_or(0)
            };
            let size_str = if size_bytes >= 1024 * 1024 {
                format!("{:.1} {}", size_bytes as f64 / (1024.0 * 1024.0), mb_unit)
            } else {
                format!("{} {}", (size_bytes / 1024).max(1), kb_unit)
            };
            let (modified_str, modified_secs) = meta_fs
                .as_ref()
                .and_then(|m| m.modified().ok())
                .map(|st| {
                    let secs = st
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    (format_system_time_date(st), secs)
                })
                .unwrap_or_default();

            let icon_opt = if is_dir {
                let p_png = path.join("pack.png");
                if p_png.is_file() {
                    std::fs::read(&p_png)
                        .ok()
                        .and_then(|b| decode_icon_bytes_to_slint(&b))
                } else {
                    None
                }
            } else {
                load_asset_icon(&path, is_mod)
            };
            let has_icon = icon_opt.is_some();
            let selected = selected_set.map(|s| s.contains(fname)).unwrap_or(false);

            rows.push(RowSort {
                item: UiInstalledAsset {
                    filename: fname.into(),
                    display_name: display_name.into(),
                    version: parsed.version.into(),
                    authors: parsed.authors.into(),
                    description: parsed.description.into(),
                    homepage: parsed.homepage.into(),
                    provider: "".into(),
                    loader_tag: parsed.loader_tag.into(),
                    size_str: size_str.into(),
                    modified_str: modified_str.into(),
                    enabled,
                    selected,
                    has_icon,
                    icon: icon_opt.unwrap_or_default(),
                },
                size_bytes,
                modified_secs,
            });
        }
    }

    match sort_mode {
        "По имени (Я-А)" => rows.sort_by(|a, b| {
            b.item
                .display_name
                .to_lowercase()
                .cmp(&a.item.display_name.to_lowercase())
        }),
        "По размеру" => rows.sort_by(|a, b| {
            b.size_bytes.cmp(&a.size_bytes).then_with(|| {
                a.item
                    .display_name
                    .to_lowercase()
                    .cmp(&b.item.display_name.to_lowercase())
            })
        }),
        "По дате" => rows.sort_by(|a, b| {
            b.modified_secs.cmp(&a.modified_secs).then_with(|| {
                a.item
                    .display_name
                    .to_lowercase()
                    .cmp(&b.item.display_name.to_lowercase())
            })
        }),
        "Сначала включённые" => rows.sort_by(|a, b| {
            b.item.enabled.cmp(&a.item.enabled).then_with(|| {
                a.item
                    .display_name
                    .to_lowercase()
                    .cmp(&b.item.display_name.to_lowercase())
            })
        }),
        _ => rows.sort_by(|a, b| {
            a.item
                .display_name
                .to_lowercase()
                .cmp(&b.item.display_name.to_lowercase())
        }),
    }

    rows.into_iter().map(|r| r.item).collect()
}

fn scan_installed_assets_default(
    instances_dir: &PathBuf,
    inst_id: &str,
    sub: &str,
) -> Vec<UiInstalledAsset> {
    scan_installed_assets(instances_dir, inst_id, sub, "", 0, "По имени (А-Я)", None)
}

fn apply_asset_list_to_ui(ui: &MainWindow, sub: &str, list: Vec<UiInstalledAsset>) {
    let checked = list.iter().filter(|i| i.selected).count() as i32;
    let cur_sel = ui.get_asset_sel_filename().to_string();
    let active_sub = match ui.get_edit_subtab() {
        2 => "mods",
        3 => "resourcepacks",
        4 => "shaderpacks",
        5 => "datapacks",
        _ => "",
    };
    if active_sub == sub {
        ui.set_asset_checked_count(checked);
        if !cur_sel.is_empty() {
            if let Some(found) = list.iter().find(|i| i.filename.as_str() == cur_sel) {
                ui.set_asset_sel_name(found.display_name.clone());
                ui.set_asset_sel_version(found.version.clone());
                ui.set_asset_sel_authors(found.authors.clone());
                ui.set_asset_sel_description(found.description.clone());
                ui.set_asset_sel_homepage(found.homepage.clone());
                ui.set_asset_sel_loader(found.loader_tag.clone());
                ui.set_asset_sel_size(found.size_str.clone());
                ui.set_asset_sel_modified(found.modified_str.clone());
                ui.set_asset_sel_enabled(found.enabled);
                ui.set_asset_sel_has_icon(found.has_icon);
                ui.set_asset_sel_icon(found.icon.clone());
            } else {
                ui.set_asset_sel_filename("".into());
            }
        }
    }
    let model = ModelRc::from(Rc::new(VecModel::from(list)));
    match sub {
        "mods" => ui.set_installed_mods(model),
        "resourcepacks" => ui.set_resource_packs(model),
        "shaderpacks" => ui.set_shader_packs(model),
        "datapacks" => ui.set_data_packs(model),
        _ => {}
    }
}

fn scan_installed_mods(instances_dir: &PathBuf, inst_id: &str) -> Vec<UiInstalledAsset> {
    scan_installed_assets_default(instances_dir, inst_id, "mods")
}

fn scan_subfolder_entries(instances_dir: &PathBuf, inst_id: &str, sub: &str) -> Vec<UiSimpleEntry> {
    let dir = instances_dir
        .join(inst_id)
        .join(".minecraft")
        .join(sub);
    let mut list = Vec::new();
    let is_pack_sub = matches!(sub, "resourcepacks" | "shaderpacks" | "datapacks");
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_pack_sub {
                let low = fname.to_lowercase();
                if !low.ends_with(".zip")
                    && !low.ends_with(".zip.disabled")
                    && !low.ends_with(".jar")
                    && !low.ends_with(".jar.disabled")
                {
                    continue;
                }
            }
            let enabled = !fname.ends_with(".disabled");
            let display_name = if is_pack_sub {
                let mut s = fname.trim_end_matches(".disabled");
                for ext in [".zip", ".ZIP", ".jar", ".JAR"] {
                    if let Some(stripped) = s.strip_suffix(ext) {
                        s = stripped;
                        break;
                    }
                }
                s.to_string()
            } else {
                fname.to_string()
            };
            let sz = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let mb_unit = i18n::translate_current("МБ");
            let kb_unit = i18n::translate_current("КБ");
            let sz_str = if sz >= 1024 * 1024 {
                format!("{:.1} {}", sz as f64 / (1024.0 * 1024.0), mb_unit)
            } else {
                format!("{} {}", (sz / 1024).max(1), kb_unit)
            };
            let detail = if is_pack_sub {
                if enabled {
                    format!("{}{}", sz_str, i18n::translate_current(" • Включён"))
                } else {
                    format!("{}{}", sz_str, i18n::translate_current(" • Отключён"))
                }
            } else {
                sz_str
            };
            let icon_opt = if is_pack_sub {
                load_asset_icon(&path, false)
            } else {
                None
            };
            let has_icon = icon_opt.is_some();
            list.push(UiSimpleEntry {
                filename: fname.into(),
                name: display_name.into(),
                detail: detail.into(),
                enabled,
                has_icon,
                icon: icon_opt.unwrap_or_default(),
            });
        }
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

fn default_repo_rows(cfg: &LauncherConfig) -> Vec<UiRepoInfo> {
    let meta_provider = if cfg.meta_url.contains("freesm") {
        "Freesm Meta"
    } else if cfg.meta_url.contains("prism") {
        "Prism Meta"
    } else {
        "Custom Meta"
    };
    vec![
        UiRepoInfo {
            name: "Minecraft & LWJGL3".into(),
            uid: "net.minecraft".into(),
            url: format!("{}/net.minecraft/index.json", cfg.meta_url).into(),
            provider: meta_provider.into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "Fabric & Intermediary".into(),
            uid: "net.fabricmc.fabric-loader".into(),
            url: format!("{}/net.fabricmc.fabric-loader/index.json", cfg.meta_url).into(),
            provider: meta_provider.into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "Minecraft Forge".into(),
            uid: "net.minecraftforge".into(),
            url: format!("{}/net.minecraftforge/index.json", cfg.meta_url).into(),
            provider: meta_provider.into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "NeoForge".into(),
            uid: "net.neoforged".into(),
            url: format!("{}/net.neoforged/index.json", cfg.meta_url).into(),
            provider: meta_provider.into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "Quilt Loader".into(),
            uid: "org.quiltmc.quilt-loader".into(),
            url: format!("{}/org.quiltmc.quilt-loader/index.json", cfg.meta_url).into(),
            provider: meta_provider.into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "LiteLoader".into(),
            uid: "com.mumfrey.liteloader".into(),
            url: format!("{}/com.mumfrey.liteloader/index.json", cfg.meta_url).into(),
            provider: meta_provider.into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "LabyMod 4 Production".into(),
            uid: "net.labymod".into(),
            url: format!(
                "{}/api/v1/manifest/production/latest.json",
                cfg.labymod_repo_url
            )
            .into(),
            provider: "LabyMod".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "OptiFine HD Ultra".into(),
            uid: "optifine.OptiFine".into(),
            url: format!("{}/versionList", cfg.optifine_repo_url).into(),
            provider: "OptiFine".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "Horizon (Minecraft on Rust)".into(),
            uid: "horizon-rust/horizon".into(),
            url: cfg.horizon_repo_url.clone().into(),
            provider: "Horizon".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "unmojang/Loki & authlib-injector".into(),
            uid: "auth-agents".into(),
            url: "https://github.com/unmojang/loki • https://authlib-injector.yushi.moe".into(),
            provider: "Freesm Auth".into(),
            status: cfg.auth_agent_backend.label().into(),
        },
        UiRepoInfo {
            name: "Modrinth API v2".into(),
            uid: "modrinth".into(),
            url: "https://api.modrinth.com/v2".into(),
            provider: "Моды и Модпаки".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "CurseForge Core API".into(),
            uid: "curseforge".into(),
            url: "https://api.curseforge.com/v1".into(),
            provider: "Моды и Модпаки".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "FTB Modpacks Public".into(),
            uid: "ftb".into(),
            url: "https://api.modpacks.ch/public/modpack".into(),
            provider: "Модпаки".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "Technic Platform".into(),
            uid: "technic".into(),
            url: "https://api.technicpack.net".into(),
            provider: "Модпаки".into(),
            status: "Активен".into(),
        },
        UiRepoInfo {
            name: "ATLauncher Packs".into(),
            uid: "atlauncher".into(),
            url: "https://download.nodecdn.net/containers/atl/launcher/json/packsnew.json".into(),
            provider: "Модпаки".into(),
            status: "Активен".into(),
        },
    ]
}

fn build_all_instance_icons(custom_dir: &std::path::Path) -> Vec<UiInstanceIcon> {
    let mut list: Vec<UiInstanceIcon> = (0..INSTANCE_ICON_COUNT)
        .map(|id| UiInstanceIcon {
            id,
            name: instance_icon_name(id).into(),
            image: instance_icon_image(id),
            path: "".into(),
        })
        .collect();
    for (idx, (name, p)) in scan_saved_custom_instance_icons(custom_dir).into_iter().enumerate() {
        if let Some(img) = load_custom_icon_image(&p) {
            list.push(UiInstanceIcon {
                id: INSTANCE_ICON_COUNT + idx as i32,
                name: name.into(),
                image: img,
                path: p.to_string_lossy().to_string().into(),
            });
        }
    }
    list
}

fn resolve_instance_status(inst: &Instance, instances_dir: &std::path::Path) -> (String, i32) {
    match inst.status_state.as_str() {
        "crashed" => (i18n::translate_current("Краш").to_string(), 2),
        "incomplete" => (i18n::translate_current("Недокачано").to_string(), 1),
        _ => {
            let mc_dir = instances_dir.join(&inst.id).join(".minecraft");
            if !mc_dir.is_dir() && inst.total_playtime_minutes == 0 && inst.last_played_ts == 0 {
                (i18n::translate_current("Недокачано").to_string(), 1)
            } else {
                (i18n::translate_current("Готов").to_string(), 0)
            }
        }
    }
}

fn build_filtered_instances(
    cfg: &LauncherConfig,
    search_query: &str,
    group_filter: &str,
    sort_mode: &str,
) -> (Vec<UiInstance>, i32) {
    let q = search_query.trim().to_lowercase();
    let mut filtered: Vec<&Instance> = cfg
        .instances
        .iter()
        .filter(|inst| {
            let grp_ok = group_filter == "Все"
                || group_filter.is_empty()
                || inst.group.eq_ignore_ascii_case(group_filter);
            let q_ok = q.is_empty()
                || inst.name.to_lowercase().contains(&q)
                || inst.mc_version.to_lowercase().contains(&q)
                || inst.loader.as_str().to_lowercase().contains(&q)
                || inst.group.to_lowercase().contains(&q);
            grp_ok && q_ok
        })
        .collect();

    match sort_mode {
        "Свой порядок" => {
            // Preserve user's custom drag-reordered instance order
        }
        "По времени запуска" => {
            filtered.sort_by(|a, b| b.last_played_ts.cmp(&a.last_played_ts));
        }
        "По времени игры" => {
            filtered.sort_by(|a, b| b.total_playtime_minutes.cmp(&a.total_playtime_minutes));
        }
        "По версии MC" => {
            filtered.sort_by(|a, b| b.mc_version.cmp(&a.mc_version));
        }
        _ => {
            filtered.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        }
    }

    let instances_dir = cfg.resolve_instances_dir(&get_data_dir());
    let mut selected_idx = -1i32;
    let ui_instances: Vec<UiInstance> = filtered
        .iter()
        .enumerate()
        .map(|(idx, inst)| {
            if cfg.selected_instance_id.as_deref() == Some(inst.id.as_str()) {
                selected_idx = idx as i32;
            }
            let of_badge = if (inst.optifine_enabled && inst.loader == LoaderType::Forge)
                || inst.loader == LoaderType::OptiFine
            {
                format!(
                    "OptiFine {}",
                    inst.optifine_version.as_deref().unwrap_or("HD_U")
                )
            } else {
                String::new()
            };
            let custom_badge = if inst.has_custom_overrides() {
                "Свои настройки".to_string()
            } else {
                String::new()
            };
            let (status_label, status_kind) = resolve_instance_status(inst, &instances_dir);
            UiInstance {
                id: inst.id.clone().into(),
                name: inst.name.clone().into(),
                group: inst.group.clone().into(),
                mc_version: inst.mc_version.clone().into(),
                loader: inst.loader.as_str().into(),
                loader_version: inst.loader_version.clone().into(),
                icon_id: normalize_icon_id(inst.icon_id),
                icon_image: resolve_instance_icon_image(inst.icon_id, &inst.custom_icon_path),
                optifine_badge: of_badge.into(),
                custom_badge: custom_badge.into(),
                status_badge: status_label.into(),
                status_kind,
                playtime_text: if cfg.show_playtime_instances {
                    inst.playtime_only_label(cfg.always_show_hours).into()
                } else {
                    "".into()
                },
            }
        })
        .collect();

    (ui_instances, selected_idx)
}

fn apply_custom_accent_to_ui(ui: &MainWindow, hex: &str) {
    let pal = generate_m3_palette_from_hex(hex);
    let m3 = ui.global::<M3>();
    m3.set_custom_dark_bg(pal.dark_bg);
    m3.set_custom_dark_surface_low(pal.dark_surface_low);
    m3.set_custom_dark_surface(pal.dark_surface);
    m3.set_custom_dark_surface_high(pal.dark_surface_high);
    m3.set_custom_dark_surface_highest(pal.dark_surface_highest);
    m3.set_custom_dark_primary(pal.dark_primary);
    m3.set_custom_dark_on_primary(pal.dark_on_primary);
    m3.set_custom_dark_primary_container(pal.dark_primary_container);
    m3.set_custom_dark_on_primary_container(pal.dark_on_primary_container);
    m3.set_custom_dark_secondary_container(pal.dark_secondary_container);
    m3.set_custom_dark_on_secondary_container(pal.dark_on_secondary_container);
    m3.set_custom_dark_outline_variant(pal.dark_outline_variant);

    m3.set_custom_light_bg(pal.light_bg);
    m3.set_custom_light_surface_low(pal.light_surface_low);
    m3.set_custom_light_surface(pal.light_surface);
    m3.set_custom_light_surface_high(pal.light_surface_high);
    m3.set_custom_light_surface_highest(pal.light_surface_highest);
    m3.set_custom_light_primary(pal.light_primary);
    m3.set_custom_light_primary_container(pal.light_primary_container);
    m3.set_custom_light_on_primary_container(pal.light_on_primary_container);
    m3.set_custom_light_secondary_container(pal.light_secondary_container);
    m3.set_custom_light_outline_variant(pal.light_outline_variant);

    if let Some((r, g, b)) = parse_hex_rgb(hex) {
        ui.set_custom_accent_preview(slint::Color::from_rgb_u8(r, g, b));
    }
}

fn sync_saved_colors_to_ui(ui: &MainWindow, cfg: &LauncherConfig) {
    let swatches: Vec<UiColorSwatch> = cfg
        .custom_saved_colors
        .iter()
        .filter_map(|hex| {
            parse_hex_rgb(hex).map(|(r, g, b)| UiColorSwatch {
                hex: rgb_to_hex(r, g, b).into(),
                col: slint::Color::from_rgb_u8(r, g, b),
            })
        })
        .collect();
    ui.set_custom_saved_colors(ModelRc::from(Rc::new(VecModel::from(swatches))));
}

fn scan_saved_skins(skins_dir: &std::path::Path, slim: bool) -> Vec<UiSkinEntry> {
    let _ = std::fs::create_dir_all(skins_dir);
    let mut entries = Vec::new();
    if let Ok(rd) = std::fs::read_dir(skins_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.eq_ignore_ascii_case("png"))
                    .unwrap_or(false)
            {
                let name = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("skin")
                    .to_string();
                let thumb = render_skin_front_back(&p, slim, 3)
                    .unwrap_or_else(|| render_placeholder_skin(slim, 3));
                entries.push(UiSkinEntry {
                    name: name.into(),
                    path: p.to_string_lossy().to_string().into(),
                    thumbnail: thumb,
                });
            }
        }
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries
}

fn sync_cat_image(ui: &MainWindow, cfg: &LauncherConfig) {
    if !cfg.enable_cat_pack || cfg.cat_pack_preset <= 0 {
        ui.set_has_cat_image(false);
        return;
    }
    if cfg.cat_pack_preset == 5 {
        if !cfg.cat_pack_custom_path.trim().is_empty() {
            let p = PathBuf::from(cfg.cat_pack_custom_path.trim());
            if let Ok(img) = slint::Image::load_from_path(&p) {
                ui.set_cat_pack_image(img);
                ui.set_has_cat_image(true);
                return;
            }
        }
        ui.set_has_cat_image(false);
        return;
    }
    if let Some(img) = crate::cats::render_cat_preset(cfg.cat_pack_preset) {
        ui.set_cat_pack_image(img);
        ui.set_has_cat_image(true);
    } else {
        ui.set_has_cat_image(false);
    }
}

fn sync_custom_bg_images(ui: &MainWindow, cfg: &LauncherConfig) {
    if !cfg.custom_bg_launcher_path.trim().is_empty() {
        let p = PathBuf::from(cfg.custom_bg_launcher_path.trim());
        if let Some(img) = load_slint_image_any(&p) {
            ui.set_custom_bg_launcher_image(img);
            ui.set_has_launcher_bg_image(true);
        } else {
            ui.set_has_launcher_bg_image(false);
        }
    } else {
        ui.set_has_launcher_bg_image(false);
    }

    if !cfg.custom_bg_instances_path.trim().is_empty() {
        let p = PathBuf::from(cfg.custom_bg_instances_path.trim());
        if let Some(img) = load_slint_image_any(&p) {
            ui.set_custom_bg_instances_image(img);
            ui.set_has_instances_bg_image(true);
        } else {
            ui.set_has_instances_bg_image(false);
        }
    } else {
        ui.set_has_instances_bg_image(false);
    }
}

// System font detection moved to `src/fs_dialogs.rs`.

fn has_unsaved_settings(ui: &MainWindow, cfg: &LauncherConfig) -> bool {
    let m3 = ui.global::<M3>();
    let ui_font_raw = ui.get_setting_ui_font();
    let ui_font = if ui_font_raw.trim().is_empty() || ui_font_raw.trim() == "Системный" {
        ""
    } else {
        ui_font_raw.trim()
    };
    let approx_ne = |a: f32, b: f32| (a - b).abs() > 0.015;

    m3.get_scheme() != cfg.theme_scheme
        || m3.get_light_mode() != cfg.light_theme
        || ui.get_setting_language().as_str() != cfg.language.as_str()
        || ui.get_setting_use_system_locale() != cfg.use_system_locale
        || ui.get_setting_use_lang_formats() != cfg.use_language_for_formats
        || ui.get_setting_date_format().as_str() != cfg.date_format.as_str()
        || ui.get_setting_time_format_12h() != cfg.time_format_12h
        || ui.get_setting_number_format().as_str() != cfg.number_format.as_str()
        || ui.get_setting_data_root_dir().trim() != cfg.data_root_dir.trim()
        || ui.get_setting_instances_dir().trim() != cfg.instances_dir.trim()
        || ui.get_setting_mods_dir().trim() != cfg.mods_dir.trim()
        || ui.get_setting_icons_dir().trim() != cfg.icons_dir.trim()
        || ui.get_setting_java_dir().trim() != cfg.java_dir.trim()
        || ui.get_setting_skins_dir().trim() != cfg.skins_dir.trim()
        || ui.get_setting_assets_dir().trim() != cfg.assets_dir.trim()
        || ui.get_setting_libraries_dir().trim() != cfg.libraries_dir.trim()
        || ui.get_setting_exports_dir().trim() != cfg.exports_dir.trim()
        || ui.get_setting_widget_style().as_str() != cfg.ui_widget_style.as_str()
        || ui.get_setting_icon_theme().as_str() != cfg.icon_theme.as_str()
        || ui_font != cfg.ui_font_family.trim()
        || ui.get_setting_instance_card_size() != cfg.instance_card_size
        || ui.get_setting_wrap_instance_names() != cfg.wrap_instance_names
        || ui.get_setting_lock_toolbars() != cfg.lock_toolbars
        || ui.get_setting_show_status_bar() != cfg.show_status_bar
        || ui.get_setting_sort_mode().as_str() != cfg.instance_sort_mode.as_str()
        || ui.get_setting_folder_rename_mode() != cfg.folder_rename_mode
        || ui.get_setting_ui_animations() != cfg.enable_ui_animations
        || ui.get_setting_wavy_progress() != cfg.wavy_progress_bar
        || ui.get_setting_snow_effect() != cfg.enable_snow_effect
        || ui.get_setting_enable_cat_pack() != cfg.enable_cat_pack
        || ui.get_setting_cat_preset() != cfg.cat_pack_preset
        || approx_ne(ui.get_setting_cat_opacity(), cfg.cat_pack_opacity)
        || ui.get_setting_cat_custom_path().as_str() != cfg.cat_pack_custom_path.as_str()
        || ui.get_setting_cat_scale_mode() != cfg.cat_pack_scale_mode
        || ui.get_setting_enable_custom_bg() != cfg.enable_custom_bg
        || ui.get_setting_custom_bg_mode() != cfg.custom_bg_mode
        || ui.get_setting_bg_launcher_path().as_str() != cfg.custom_bg_launcher_path.as_str()
        || approx_ne(ui.get_setting_bg_launcher_opacity(), cfg.custom_bg_launcher_opacity)
        || ui.get_setting_bg_launcher_scale() != cfg.custom_bg_launcher_scale
        || ui.get_setting_bg_instances_path().as_str() != cfg.custom_bg_instances_path.as_str()
        || approx_ne(ui.get_setting_bg_instances_opacity(), cfg.custom_bg_instances_opacity)
        || ui.get_setting_bg_instances_scale() != cfg.custom_bg_instances_scale
        || ui.global::<M3>().get_hide_panel_bg() != cfg.hide_panel_bg
        || ui.get_setting_show_tray_icon() != cfg.show_tray_icon
        || ui.get_setting_close_action_mode().clamp(0, 2) != cfg.close_action_mode.clamp(0, 2)
        || ui.get_setting_show_news_toolbar() != cfg.show_news_toolbar
        || ui.get_setting_use_native_file_dialog() != cfg.use_native_file_dialog
        || ui.get_setting_discord_rpc_launcher() != cfg.discord_rpc_launcher
        || ui.get_setting_discord_rpc_detailed() != cfg.discord_rpc_detailed
        || ui.get_setting_auto_check_updates() != cfg.auto_check_updates
        || ui.get_setting_show_whats_new() != cfg.show_whats_new_after_update
        || ui.get_setting_update_hours_str().trim().parse::<u32>().ok().map(|v| v.min(720)) != Some(cfg.update_check_interval_hours)
        || ui.get_setting_update_channel().as_str() != cfg.update_channel.as_str()
        || ui.get_setting_keep_mod_meta() != cfg.keep_mod_metadata
        || ui.get_setting_install_deps() != cfg.install_mod_dependencies
        || ui.get_setting_detect_incompat() != cfg.detect_mod_incompatibilities
        || ui.get_setting_check_subfolders_blocked() != cfg.check_subfolders_blocked_mods
        || ui.get_setting_move_blocked_mods() != cfg.move_blocked_mods
        || ui.get_setting_suggest_update_modpack() != cfg.suggest_update_existing_modpack
        || ui.get_setting_auto_update_mods() != cfg.auto_update_mods
        || ui.get_setting_skip_mod_compat_check() != cfg.skip_mod_loader_compat_check
        || ui.get_setting_show_mod_file_sizes() != cfg.show_mod_file_sizes
        || ui.get_setting_log_limit_str().trim().parse::<usize>().ok().map(|v| v.clamp(100, 100_000)) != Some(cfg.log_history_limit)
        || ui.get_setting_stop_log_overflow() != cfg.stop_logging_on_overflow
        || ui.get_setting_console_font().as_str() != cfg.console_font_family.as_str()
        || ui.get_setting_console_font_size_str().trim().parse::<u32>().ok().map(|v| v.clamp(8, 32)) != Some(cfg.console_font_size)
        || ui.get_setting_console_colorize() != cfg.console_colorize_logs
        || ui.get_setting_console_autoscroll() != cfg.console_auto_scroll
        || ui.get_setting_concurrency_str().trim().parse::<usize>().ok().map(|v| v.clamp(1, 32)) != Some(cfg.download_concurrency)
        || ui.get_setting_task_limit_str().trim().parse::<usize>().ok().map(|v| v.clamp(1, 32)) != Some(cfg.concurrent_task_limit)
        || ui.get_setting_retry_limit_str().trim().parse::<usize>().ok().map(|v| v.clamp(0, 15)) != Some(cfg.download_retry_limit)
        || ui.get_setting_timeout_str().trim().parse::<u64>().ok().map(|v| v.clamp(5, 300)) != Some(cfg.network_timeout_secs)
        || ui.get_setting_use_offline_cache() != cfg.use_offline_meta_cache
        || ui.get_setting_win_width_str().trim().parse::<u32>().ok().map(|v| v.max(640)) != Some(cfg.window_width)
        || ui.get_setting_win_height_str().trim().parse::<u32>().ok().map(|v| v.max(480)) != Some(cfg.window_height)
        || ui.get_setting_start_maximized() != cfg.start_maximized
        || ui.get_setting_close_after_launch() != cfg.close_after_launch
        || ui.get_setting_quit_after_game_closed() != cfg.quit_after_game_window_closed
        || ui.get_setting_auto_copy_screenshots() != cfg.auto_copy_screenshots
        || ui.get_setting_allow_multi_instance() != cfg.allow_multi_instance
        || ui.get_setting_shared_mc_config_path().trim() != cfg.shared_mc_config_path.trim()
        || ui.get_setting_show_console_on_launch() != cfg.show_console_on_launch
        || ui.get_setting_show_console_on_error() != cfg.show_console_on_error
        || ui.get_setting_hide_console_on_exit() != cfg.hide_console_on_exit
        || ui.get_setting_enable_global_datapacks() != cfg.enable_global_datapacks
        || ui.get_setting_global_datapacks_path().as_str() != cfg.global_datapacks_path.as_str()
        || ui.get_setting_record_playtime() != cfg.record_playtime
        || ui.get_setting_show_playtime_instances() != cfg.show_playtime_instances
        || ui.get_setting_show_total_playtime() != cfg.show_total_playtime
        || ui.get_setting_always_show_hours() != cfg.always_show_hours
        || ui.get_setting_elyby_skin_mode() != cfg.elyby_skin_mode
        || AuthAgentBackend::from_index(ui.get_setting_auth_backend_idx()) != cfg.auth_agent_backend
        || ui.get_setting_auth_agent_version().as_str() != cfg.auth_agent_version.as_str()
        || ui.get_setting_custom_patcher_path().as_str() != cfg.custom_patcher_path.as_str()
        || ui.get_setting_custom_patcher_args().as_str() != cfg.custom_patcher_args.as_str()
        || ui.get_setting_patcher_prefetch() != cfg.patcher_prefetch_metadata
        || ui.get_setting_discord_rpc_game() != cfg.discord_rpc_game
        || ui.get_setting_legacy_online_fixes() != cfg.legacy_online_fixes
        || ui.get_setting_force_x11() != cfg.force_x11_backend
        || ui.get_setting_disable_hidpi() != cfg.disable_hidpi_scaling
        || ui.get_setting_allow_non_standard_nick() != cfg.allow_non_standard_nick
        || ui.get_setting_use_system_glfw() != cfg.use_system_glfw
        || ui.get_setting_custom_glfw_path().as_str() != cfg.custom_glfw_path.as_str()
        || ui.get_setting_use_system_openal() != cfg.use_system_openal
        || ui.get_setting_custom_openal_path().as_str() != cfg.custom_openal_path.as_str()
        || ui.get_setting_use_discrete_gpu() != cfg.use_discrete_gpu
        || ui.get_setting_enable_gamemode() != cfg.enable_gamemode
        || ui.get_setting_enable_mangohud() != cfg.enable_mangohud
        || ui.get_setting_use_zink() != cfg.use_zink
        || ui.get_setting_auto_detect_java() != cfg.auto_detect_java
        || ui.get_setting_auto_download_java() != cfg.auto_download_java
        || ui.get_setting_skip_java_compat() != cfg.skip_java_compat_checks
        || ui.get_setting_skip_java_prompt() != cfg.skip_java_startup_prompt
        || ui.get_setting_java_path().as_str() != cfg.java_path.as_str()
        || ui.get_setting_min_mem_str().trim().parse::<u32>().ok().map(|v| v.max(8)) != Some(cfg.min_memory_mb)
        || ui.get_setting_max_mem_str().trim().parse::<u32>().ok().map(|v| v.max(8)) != Some(cfg.max_memory_mb)
        || ui.get_setting_permgen_str().trim().parse::<u32>().ok().map(|v| v.max(4)) != Some(cfg.permgen_mb)
        || ui.get_setting_warn_low_mem() != cfg.warn_low_memory
        || ui.get_setting_jvm_args().as_str() != cfg.jvm_args.as_str()
        || ui.get_setting_pre_launch_cmd().as_str() != cfg.pre_launch_cmd.as_str()
        || ui.get_setting_wrapper_cmd().as_str() != cfg.wrapper_cmd.as_str()
        || ui.get_setting_post_exit_cmd().as_str() != cfg.post_exit_cmd.as_str()
        || ui.get_setting_env_vars().as_str() != cfg.env_vars.as_str()
        || ui.get_setting_proxy_mode() != cfg.proxy_mode
        || ui.get_setting_proxy_host().as_str() != cfg.proxy_host.as_str()
        || ui.get_setting_proxy_port_str().trim().parse::<u16>().ok() != Some(cfg.proxy_port)
        || ui.get_setting_proxy_user().as_str() != cfg.proxy_user.as_str()
        || ui.get_setting_proxy_pass().as_str() != cfg.proxy_pass.as_str()
        || ui.get_setting_ext_editor().as_str() != cfg.ext_text_editor.as_str()
        || ui.get_setting_ext_mcedit().as_str() != cfg.ext_mcedit.as_str()
        || ui.get_setting_ext_jprofiler().as_str() != cfg.ext_jprofiler.as_str()
        || ui.get_setting_ext_visualvm().as_str() != cfg.ext_visualvm.as_str()
        || ui.get_setting_paste_type().as_str() != cfg.paste_service_type.as_str()
        || ui.get_setting_paste_url().as_str() != cfg.paste_base_url.as_str()
        || ui.get_setting_meta_url().as_str() != cfg.meta_url.as_str()
        || ui.get_setting_assets_url().as_str() != cfg.assets_server_url.as_str()
        || ui.get_setting_legacy_fml_url().as_str() != cfg.legacy_fml_libs_url.as_str()
        || ui.get_setting_user_agent().as_str() != cfg.custom_user_agent.as_str()
        || ui.get_setting_labymod_url().as_str() != cfg.labymod_repo_url.as_str()
        || ui.get_setting_optifine_url().as_str() != cfg.optifine_repo_url.as_str()
        || ui.get_setting_horizon_url().as_str() != cfg.horizon_repo_url.as_str()
        || ui.get_setting_custom_news_url().trim() != cfg.custom_news_url.trim()
        || ui.get_setting_msa_client_id().trim() != cfg.msa_client_id.trim()
        || ui.get_setting_modrinth_token().trim() != cfg.modrinth_api_token.trim()
        || ui.get_setting_cf_api_key().as_str() != cfg.curseforge_api_key.as_str()
        || ui.get_setting_cf_fallback_modrinth() != cfg.cf_fallback_to_modrinth
        || ui.get_setting_technic_key().trim() != cfg.technic_api_key.trim()
}

static EXPIRED_ACCOUNTS: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

fn expired_accounts_store() -> &'static Mutex<std::collections::HashSet<String>> {
    EXPIRED_ACCOUNTS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn set_account_expired(acc_id: &str, expired: bool) {
    if let Ok(mut set) = expired_accounts_store().lock() {
        if expired {
            set.insert(acc_id.to_string());
        } else {
            set.remove(acc_id);
        }
    }
}

fn is_account_expired(acc_id: &str) -> bool {
    expired_accounts_store()
        .lock()
        .map(|set| set.contains(acc_id))
        .unwrap_or(false)
}

fn is_transient_network_error(err_msg: &str) -> bool {
    let low = err_msg.to_lowercase();
    low.contains("dns error")
        || low.contains("failed to lookup")
        || low.contains("error sending request")
        || low.contains("timed out")
        || low.contains("connection refused")
        || low.contains("network is unreachable")
        || low.contains("temporary failure in name resolution")
}

fn refresh_skin_3d_preview(ui: &MainWindow) {
    let sel = ui.get_selected_skin_path().to_string();
    let p = PathBuf::from(&sel);
    let path_opt = p.is_file().then_some(p.as_path());
    let slim = ui.get_skin_is_slim();
    if ui.get_skin_preview_3d() {
        let yaw = ui.get_skin_3d_yaw();
        let pitch = ui.get_skin_3d_pitch();
        ui.set_skin_preview_image(render_skin_3d(path_opt, slim, yaw, pitch, 240, 240));
    } else {
        let img = path_opt
            .and_then(|pp| render_skin_front_back(pp, slim, 8))
            .unwrap_or_else(|| render_placeholder_skin(slim, 8));
        ui.set_skin_preview_image(img);
    }
}

fn sync_selected_instance_to_ui(ui: &MainWindow, cfg: &LauncherConfig) {
    let sel_id = cfg.selected_instance_id.as_deref();
    let current_list = ui.get_instances();
    let mut selected_idx: i32 = -1;
    if let Some(target_id) = sel_id {
        for idx in 0..current_list.row_count() {
            if let Some(row) = current_list.row_data(idx) {
                if row.id.as_str() == target_id {
                    selected_idx = idx as i32;
                    break;
                }
            }
        }
    }
    ui.set_selected_instance_index(selected_idx);

    if let Some(inst) = cfg
        .instances
        .iter()
        .find(|i| Some(i.id.as_str()) == sel_id)
    {
        ui.set_selected_instance_id(inst.id.clone().into());
        ui.set_selected_instance_name(inst.name.clone().into());
        ui.set_selected_instance_group(inst.group.clone().into());
        ui.set_selected_instance_mc(inst.mc_version.clone().into());
        ui.set_selected_instance_loader(inst.loader.as_str().into());
        ui.set_selected_instance_loader_ver(inst.loader_version.clone().into());
        let norm_ic = normalize_icon_id(inst.icon_id);
        ui.set_selected_instance_icon_id(norm_ic);
        ui.set_selected_instance_icon_image(resolve_instance_icon_image(
            norm_ic,
            &inst.custom_icon_path,
        ));
        let instances_dir = cfg.resolve_instances_dir(&get_data_dir());
        let (st_label, st_kind) = resolve_instance_status(inst, &instances_dir);
        ui.set_selected_instance_status(st_label.into());
        ui.set_selected_instance_status_kind(st_kind);
        ui.set_selected_instance_playtime(inst.playtime_only_label(cfg.always_show_hours).into());
        let of_str = if (inst.optifine_enabled && inst.loader == LoaderType::Forge)
            || inst.loader == LoaderType::OptiFine
        {
            inst.optifine_version
                .clone()
                .unwrap_or_else(|| i18n::translate_current("Включен").to_string())
        } else {
            i18n::translate_current("Выключен").to_string()
        };
        ui.set_selected_instance_optifine(of_str.into());

        let mb_unit = i18n::translate_current("МБ");
        let eff_ram = if inst.loader == LoaderType::Horizon {
            "Native Rust".to_string()
        } else if inst.override_memory {
            format!(
                "{} {} ({})",
                inst.custom_max_memory_mb.unwrap_or(cfg.max_memory_mb),
                mb_unit,
                i18n::translate_current("своя")
            )
        } else {
            format!("{} {}", cfg.max_memory_mb, mb_unit)
        };
        ui.set_selected_instance_effective_ram(eff_ram.into());
    } else {
        ui.set_selected_instance_id("".into());
        ui.set_selected_instance_name("".into());
        ui.set_selected_instance_group("".into());
        ui.set_selected_instance_mc("".into());
        ui.set_selected_instance_loader("".into());
        ui.set_selected_instance_loader_ver("".into());
        ui.set_selected_instance_status("".into());
        ui.set_selected_instance_status_kind(0);
        ui.set_selected_instance_playtime("".into());
        ui.set_selected_instance_optifine(i18n::translate_current("Выключен").into());
        ui.set_selected_instance_effective_ram("".into());
    }
}

fn sync_ui_from_config(ui: &MainWindow, cfg: &LauncherConfig) {
    ui.set_is_linux(cfg!(target_os = "linux"));
    if ui.get_system_font_options().row_count() <= 4 {
        let fonts: Vec<SharedString> = detect_system_fonts()
            .into_iter()
            .map(SharedString::from)
            .collect();
        ui.set_system_font_options(ModelRc::from(Rc::new(VecModel::from(fonts))));
    }
    let data_root = get_data_dir();
    let icons_dir = cfg.resolve_icons_dir(&data_root);
    let packs_dir = cfg.resolve_icon_packs_dir(&data_root);
    let inst_icons_dir = cfg.resolve_instance_icons_dir(&data_root);
    crate::ui_icons::ensure_packs_readme(&packs_dir);
    let pack_opts: Vec<SharedString> = crate::ui_icons::list_icon_theme_options(&packs_dir)
        .into_iter()
        .map(SharedString::from)
        .collect();
    ui.set_icon_theme_options(ModelRc::from(Rc::new(VecModel::from(pack_opts))));
    crate::ui_icons::apply_ui_icon_theme(ui, &cfg.icon_theme, &packs_dir);

    let frame_idx = crate::instance_icons::set_widget_frame_style(&cfg.ui_widget_style) as i32;
    let prev_frame_idx = ui.global::<M3>().get_widget_frame_idx();
    ui.global::<M3>().set_widget_frame_idx(frame_idx);
    ui.global::<M3>().set_animations_enabled(cfg.enable_ui_animations);
    ui.global::<M3>().set_wavy_progress(cfg.wavy_progress_bar);
    let ui_font_eff = if cfg.ui_font_family.trim().is_empty() || cfg.ui_font_family == "Системный" {
        ""
    } else {
        cfg.ui_font_family.trim()
    };
    let prev_ui_font = ui.global::<M3>().get_ui_font().to_string();
    ui.global::<M3>().set_ui_font(ui_font_eff.into());
    if prev_ui_font != ui_font_eff {
        // Force Slint to re-measure all Text elements & parent pill/button layouts with the new font metrics
        let tr = ui.global::<Tr>();
        tr.set_rev(tr.get_rev().wrapping_add(1));
    }
    ui.set_setting_ui_font(
        if ui_font_eff.is_empty() {
            "Системный"
        } else {
            ui_font_eff
        }
        .into(),
    );
    let was_icons_empty = ui.get_instance_icons().row_count() == 0;
    if was_icons_empty || prev_frame_idx != frame_idx {
        ui.set_instance_icons(ModelRc::from(Rc::new(VecModel::from(
            build_all_instance_icons(&inst_icons_dir),
        ))));
        let init_new_ic = if was_icons_empty {
            random_icon_id()
        } else {
            ui.get_new_inst_icon_id()
        };
        ui.set_new_inst_icon_id(init_new_ic);
        let new_custom = ui.get_new_inst_custom_icon_path().to_string();
        ui.set_new_inst_icon_image(resolve_instance_icon_image(init_new_ic, &new_custom));
        let edit_ic = ui.get_edit_inst_icon_id();
        ui.set_edit_inst_icon_image(instance_icon_image(edit_ic));
    }
    apply_custom_accent_to_ui(ui, &cfg.custom_accent_hex);
    ui.set_custom_accent_hex(cfg.custom_accent_hex.clone().into());
    sync_saved_colors_to_ui(ui, cfg);
    ui.global::<M3>().set_scheme(cfg.theme_scheme);
    ui.global::<M3>().set_light_mode(cfg.light_theme);
    let r_scale = match cfg.ui_widget_style.as_str() {
        "Fluent" => 0.45,
        "Компактный" => 0.65,
        _ => 1.0,
    };
    ui.global::<M3>().set_radius_scale(r_scale);
    sync_log_limits_from_cfg(cfg);
    i18n::apply_language(ui, &cfg.language, cfg.use_system_locale);

    // Dynamic group chips
    let mut groups = vec!["Все".to_string()];
    for inst in &cfg.instances {
        let g = inst.group.trim();
        if !g.is_empty() && !groups.iter().any(|x| x.eq_ignore_ascii_case(g)) {
            groups.push(g.to_string());
        }
    }
    let group_models: Vec<SharedString> = groups.into_iter().map(SharedString::from).collect();
    ui.set_instance_groups(ModelRc::from(Rc::new(VecModel::from(group_models))));

    let search_q = ui.get_instance_search_query().to_string();
    let group_f = ui.get_instance_group_filter().to_string();
    let (ui_instances, selected_idx) =
        build_filtered_instances(cfg, &search_q, &group_f, &cfg.instance_sort_mode);

    ui.set_instances(ModelRc::from(Rc::new(VecModel::from(ui_instances))));
    ui.set_selected_instance_index(selected_idx);
    sync_selected_instance_to_ui(ui, cfg);

    let total_mins: u64 = cfg.instances.iter().map(|i| i.total_playtime_minutes).sum();
    let h_unit = i18n::translate_current("ч");
    let m_unit = i18n::translate_current("мин");
    let total_pt = if total_mins == 0 {
        String::new()
    } else if cfg.always_show_hours {
        format!("{:.1} {}", total_mins as f64 / 60.0, h_unit)
    } else if total_mins >= 60 {
        format!("{} {} {} {}", total_mins / 60, h_unit, total_mins % 60, m_unit)
    } else {
        format!("{} {}", total_mins, m_unit)
    };
    ui.set_total_playtime_text(total_pt.into());

    let active_acc_id = cfg
        .selected_account_id
        .clone()
        .or_else(|| cfg.accounts.first().map(|a| a.id.clone()));

    let avatars_dir = cfg.resolve_skins_dir(&get_data_dir()).join("avatars");
    let ui_accounts: Vec<UiAccount> = cfg
        .accounts
        .iter()
        .map(|acc| {
            let is_active = active_acc_id.as_deref() == Some(acc.id.as_str());
            let token_expired =
                acc.account_type != AccountType::Offline && is_account_expired(&acc.id);
            let avatar_path = avatars_dir.join(format!("{}.png", acc.id));
            let avatar_img = render_skin_head_avatar(
                avatar_path.is_file().then_some(avatar_path.as_path()),
                40,
            );
            if is_active {
                ui.set_active_account_name(acc.username.clone().into());
                ui.set_active_account_type(acc.account_type.label().into());
                ui.set_active_account_uuid(acc.uuid.clone().into());
                ui.set_active_account_expired(token_expired);
                ui.set_active_account_avatar(avatar_img.clone());
            }
            UiAccount {
                id: acc.id.clone().into(),
                username: acc.username.clone().into(),
                uuid: acc.uuid.clone().into(),
                account_type: acc.account_type.label().into(),
                server_url: acc
                    .auth_server_url
                    .clone()
                    .unwrap_or_else(|| {
                        if acc.account_type == AccountType::Microsoft {
                            "Microsoft / Xbox Live".to_string()
                        } else {
                            "Offline".to_string()
                        }
                    })
                    .into(),
                active: is_active,
                can_refresh: acc.account_type != AccountType::Offline,
                is_microsoft: acc.account_type == AccountType::Microsoft,
                token_expired,
                avatar: avatar_img,
            }
        })
        .collect();
    if cfg.accounts.is_empty() {
        ui.set_active_account_name(i18n::translate_current("Нет аккаунта").into());
        ui.set_active_account_type("".into());
        ui.set_active_account_uuid("".into());
        ui.set_active_account_expired(false);
        ui.set_active_account_avatar(slint::Image::default());
    }
    let inspected_id = ui.get_inspect_account_id().to_string();
    if !inspected_id.is_empty() {
        if let Some((idx, acc)) = ui_accounts
            .iter()
            .enumerate()
            .find(|(_, a)| a.id.as_str() == inspected_id.as_str())
        {
            ui.set_inspect_account_index(idx as i32);
            ui.set_inspect_account_name(acc.username.clone());
            ui.set_inspect_account_type(acc.account_type.clone());
            ui.set_inspect_account_server(acc.server_url.clone());
            ui.set_inspect_account_uuid(acc.uuid.clone());
            ui.set_inspect_account_active(acc.active);
            ui.set_inspect_account_can_refresh(acc.can_refresh);
            ui.set_inspect_account_is_microsoft(acc.is_microsoft);
            ui.set_inspect_account_expired(acc.token_expired);
            ui.set_inspect_account_avatar(acc.avatar.clone());
        } else {
            ui.set_inspect_account_id("".into());
            ui.set_inspect_account_index(-1);
        }
    }
    ui.set_accounts(ModelRc::from(Rc::new(VecModel::from(ui_accounts))));

    // === ALL FREESMLAUNCHER GLOBAL SETTINGS ===
    let custom_logo_img = ["app_logo.png", "app_logo.jpg", "app_logo.webp", "app_logo.svg"]
        .iter()
        .find_map(|name| load_custom_icon_image(&icons_dir.join(name)));
    if let Some(img) = custom_logo_img {
        ui.set_app_icon(img);
    } else {
        ui.set_app_icon(render_logo_slint_image(128));
    }
    ui.set_is_linux(cfg!(target_os = "linux"));
    // 0: LauncherPage + AppearanceWidget + Folders
    ui.set_setting_language(cfg.language.clone().into());
    ui.set_setting_use_system_locale(cfg.use_system_locale);
    ui.set_setting_use_lang_formats(cfg.use_language_for_formats);
    ui.set_setting_date_format(cfg.date_format.clone().into());
    ui.set_setting_time_format_12h(cfg.time_format_12h);
    ui.set_setting_number_format(cfg.number_format.clone().into());
    ui.set_setting_default_data_root(get_data_dir().to_string_lossy().to_string().into());
    ui.set_setting_data_root_dir(cfg.data_root_dir.clone().into());
    ui.set_setting_instances_dir(cfg.instances_dir.clone().into());
    ui.set_setting_mods_dir(cfg.mods_dir.clone().into());
    ui.set_setting_icons_dir(cfg.icons_dir.clone().into());
    ui.set_setting_java_dir(cfg.java_dir.clone().into());
    ui.set_setting_skins_dir(cfg.skins_dir.clone().into());
    ui.set_setting_assets_dir(cfg.assets_dir.clone().into());
    ui.set_setting_libraries_dir(cfg.libraries_dir.clone().into());
    ui.set_setting_exports_dir(cfg.exports_dir.clone().into());
    ui.set_setting_widget_style(cfg.ui_widget_style.clone().into());
    ui.set_setting_icon_theme(cfg.icon_theme.clone().into());
    ui.set_setting_instance_card_size(cfg.instance_card_size);
    ui.set_setting_wrap_instance_names(cfg.wrap_instance_names);
    ui.set_setting_lock_toolbars(cfg.lock_toolbars);
    ui.set_setting_show_status_bar(cfg.show_status_bar);
    ui.set_setting_sort_mode(cfg.instance_sort_mode.clone().into());
    ui.set_setting_folder_rename_mode(cfg.folder_rename_mode);
    ui.set_setting_ui_animations(cfg.enable_ui_animations);
    ui.set_setting_wavy_progress(cfg.wavy_progress_bar);
    ui.set_setting_snow_effect(cfg.enable_snow_effect);
    ui.set_setting_enable_cat_pack(cfg.enable_cat_pack);
    ui.set_setting_cat_preset(cfg.cat_pack_preset);
    ui.set_setting_cat_opacity(cfg.cat_pack_opacity);
    ui.set_setting_cat_custom_path(cfg.cat_pack_custom_path.clone().into());
    ui.set_setting_cat_scale_mode(cfg.cat_pack_scale_mode);
    sync_cat_image(ui, cfg);
    ui.set_setting_enable_custom_bg(cfg.enable_custom_bg);
    ui.set_setting_custom_bg_mode(cfg.custom_bg_mode);
    ui.set_setting_bg_launcher_path(cfg.custom_bg_launcher_path.clone().into());
    ui.set_setting_bg_launcher_opacity(cfg.custom_bg_launcher_opacity);
    ui.set_setting_bg_launcher_scale(cfg.custom_bg_launcher_scale);
    ui.set_setting_bg_instances_path(cfg.custom_bg_instances_path.clone().into());
    ui.set_setting_bg_instances_opacity(cfg.custom_bg_instances_opacity);
    ui.set_setting_bg_instances_scale(cfg.custom_bg_instances_scale);
    ui.global::<M3>().set_hide_panel_bg(cfg.hide_panel_bg);
    sync_custom_bg_images(ui, cfg);

    ui.set_setting_show_tray_icon(cfg.show_tray_icon);
    ui.set_setting_close_action_mode(cfg.close_action_mode);
    ui.set_setting_show_news_toolbar(cfg.show_news_toolbar);
    ui.set_setting_use_native_file_dialog(cfg.use_native_file_dialog);
    ui.set_setting_discord_rpc_launcher(cfg.discord_rpc_launcher);
    ui.set_setting_discord_rpc_detailed(cfg.discord_rpc_detailed);
    ui.set_settings_has_unsaved(false);
    ui.set_setting_auto_check_updates(cfg.auto_check_updates);
    ui.set_setting_show_whats_new(cfg.show_whats_new_after_update);
    ui.set_setting_update_hours_str(cfg.update_check_interval_hours.to_string().into());
    ui.set_setting_update_channel(cfg.update_channel.clone().into());
    ui.set_setting_keep_mod_meta(cfg.keep_mod_metadata);
    ui.set_setting_install_deps(cfg.install_mod_dependencies);
    ui.set_setting_detect_incompat(cfg.detect_mod_incompatibilities);
    ui.set_setting_check_subfolders_blocked(cfg.check_subfolders_blocked_mods);
    ui.set_setting_move_blocked_mods(cfg.move_blocked_mods);
    ui.set_setting_suggest_update_modpack(cfg.suggest_update_existing_modpack);
    ui.set_setting_auto_update_mods(cfg.auto_update_mods);
    ui.set_setting_skip_mod_compat_check(cfg.skip_mod_loader_compat_check);
    ui.set_setting_show_mod_file_sizes(cfg.show_mod_file_sizes);
    ui.set_setting_log_limit_str(cfg.log_history_limit.to_string().into());
    ui.set_setting_stop_log_overflow(cfg.stop_logging_on_overflow);
    ui.set_setting_console_font(cfg.console_font_family.clone().into());
    ui.set_setting_console_font_size_str(cfg.console_font_size.to_string().into());
    ui.set_console_font_size_px(cfg.console_font_size.clamp(8, 32) as f32);
    ui.set_setting_console_colorize(cfg.console_colorize_logs);
    ui.set_setting_console_autoscroll(cfg.console_auto_scroll);
    ui.set_setting_concurrency_str(cfg.download_concurrency.to_string().into());
    ui.set_setting_task_limit_str(cfg.concurrent_task_limit.to_string().into());
    ui.set_setting_retry_limit_str(cfg.download_retry_limit.to_string().into());
    ui.set_setting_timeout_str(cfg.network_timeout_secs.to_string().into());
    ui.set_setting_use_offline_cache(cfg.use_offline_meta_cache);

    // 1: MinecraftPage / MinecraftSettingsWidget
    ui.set_setting_win_width_str(cfg.window_width.to_string().into());
    ui.set_setting_win_height_str(cfg.window_height.to_string().into());
    ui.set_setting_start_maximized(cfg.start_maximized);
    ui.set_setting_close_after_launch(cfg.close_after_launch);
    ui.set_setting_quit_after_game_closed(cfg.quit_after_game_window_closed);
    ui.set_setting_auto_copy_screenshots(cfg.auto_copy_screenshots);
    ui.set_setting_allow_multi_instance(cfg.allow_multi_instance);
    ui.set_setting_shared_mc_config_path(cfg.shared_mc_config_path.clone().into());
    ui.set_setting_show_console_on_launch(cfg.show_console_on_launch);
    ui.set_setting_show_console_on_error(cfg.show_console_on_error);
    ui.set_setting_hide_console_on_exit(cfg.hide_console_on_exit);
    ui.set_setting_enable_global_datapacks(cfg.enable_global_datapacks);
    ui.set_setting_global_datapacks_path(cfg.global_datapacks_path.clone().into());
    ui.set_setting_record_playtime(cfg.record_playtime);
    ui.set_setting_show_playtime_instances(cfg.show_playtime_instances);
    ui.set_setting_show_total_playtime(cfg.show_total_playtime);
    ui.set_setting_always_show_hours(cfg.always_show_hours);
    ui.set_setting_elyby_skin_mode(cfg.elyby_skin_mode);
    ui.set_setting_auth_backend_idx(cfg.auth_agent_backend.to_index());
    ui.set_setting_auth_agent_version(cfg.auth_agent_version.clone().into());
    ui.set_setting_custom_patcher_path(cfg.custom_patcher_path.clone().into());
    ui.set_setting_custom_patcher_args(cfg.custom_patcher_args.clone().into());
    ui.set_setting_patcher_prefetch(cfg.patcher_prefetch_metadata);
    ui.set_setting_discord_rpc_game(cfg.discord_rpc_game);
    ui.set_setting_legacy_online_fixes(cfg.legacy_online_fixes);
    ui.set_setting_force_x11(cfg.force_x11_backend);
    ui.set_setting_disable_hidpi(cfg.disable_hidpi_scaling);
    ui.set_setting_allow_non_standard_nick(cfg.allow_non_standard_nick);
    ui.set_setting_use_system_glfw(cfg.use_system_glfw);
    ui.set_setting_custom_glfw_path(cfg.custom_glfw_path.clone().into());
    ui.set_setting_use_system_openal(cfg.use_system_openal);
    ui.set_setting_custom_openal_path(cfg.custom_openal_path.clone().into());
    ui.set_setting_use_discrete_gpu(cfg.use_discrete_gpu);
    ui.set_setting_enable_gamemode(cfg.enable_gamemode);
    ui.set_setting_enable_mangohud(cfg.enable_mangohud);
    ui.set_setting_use_zink(cfg.use_zink);

    // 2: JavaPage / JavaSettingsWidget
    ui.set_setting_auto_detect_java(cfg.auto_detect_java);
    ui.set_setting_auto_download_java(cfg.auto_download_java);
    ui.set_setting_skip_java_compat(cfg.skip_java_compat_checks);
    ui.set_setting_skip_java_prompt(cfg.skip_java_startup_prompt);
    ui.set_setting_java_path(cfg.java_path.clone().into());
    ui.set_setting_min_mem_str(cfg.min_memory_mb.to_string().into());
    ui.set_setting_max_mem_str(cfg.max_memory_mb.to_string().into());
    ui.set_setting_permgen_str(cfg.permgen_mb.to_string().into());
    ui.set_setting_warn_low_mem(cfg.warn_low_memory);
    ui.set_setting_jvm_args(cfg.jvm_args.clone().into());

    // 3: Custom Commands & 4: Environment
    ui.set_setting_pre_launch_cmd(cfg.pre_launch_cmd.clone().into());
    ui.set_setting_wrapper_cmd(cfg.wrapper_cmd.clone().into());
    ui.set_setting_post_exit_cmd(cfg.post_exit_cmd.clone().into());
    ui.set_setting_env_vars(cfg.env_vars.clone().into());

    // 5: Proxy & External Tools
    ui.set_setting_proxy_mode(cfg.proxy_mode);
    ui.set_setting_proxy_host(cfg.proxy_host.clone().into());
    ui.set_setting_proxy_port_str(cfg.proxy_port.to_string().into());
    ui.set_setting_proxy_user(cfg.proxy_user.clone().into());
    ui.set_setting_proxy_pass(cfg.proxy_pass.clone().into());
    ui.set_setting_ext_editor(cfg.ext_text_editor.clone().into());
    ui.set_setting_ext_mcedit(cfg.ext_mcedit.clone().into());
    ui.set_setting_ext_jprofiler(cfg.ext_jprofiler.clone().into());
    ui.set_setting_ext_visualvm(cfg.ext_visualvm.clone().into());

    // 6: APIs & Repositories
    ui.set_setting_paste_type(cfg.paste_service_type.clone().into());
    ui.set_setting_paste_url(cfg.paste_base_url.clone().into());
    ui.set_setting_meta_url(cfg.meta_url.clone().into());
    ui.set_setting_assets_url(cfg.assets_server_url.clone().into());
    ui.set_setting_legacy_fml_url(cfg.legacy_fml_libs_url.clone().into());
    ui.set_setting_user_agent(cfg.custom_user_agent.clone().into());
    ui.set_setting_labymod_url(cfg.labymod_repo_url.clone().into());
    ui.set_setting_optifine_url(cfg.optifine_repo_url.clone().into());
    ui.set_setting_horizon_url(cfg.horizon_repo_url.clone().into());
    ui.set_setting_custom_news_url(cfg.custom_news_url.clone().into());
    ui.set_setting_msa_client_id(cfg.msa_client_id.clone().into());
    ui.set_setting_modrinth_token(cfg.modrinth_api_token.clone().into());
    ui.set_cf_key_confirmed(cfg.curseforge_key_confirmed);
    ui.set_setting_cf_api_key(cfg.curseforge_api_key.clone().into());
    ui.set_setting_cf_fallback_modrinth(cfg.cf_fallback_to_modrinth);
    ui.set_setting_technic_key(cfg.technic_api_key.clone().into());
}

fn load_instance_into_editor(ui: &MainWindow, cfg: &LauncherConfig, data_dir: &PathBuf) {
    let Some(inst) = cfg
        .instances
        .iter()
        .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
        .or_else(|| cfg.instances.first())
    else {
        return;
    };

    ui.set_edit_inst_name(inst.name.clone().into());
    ui.set_edit_inst_folder_name(inst.id.clone().into());
    ui.set_edit_inst_group(inst.group.clone().into());
    ui.set_edit_modpack_provider(inst.modpack_provider.clone().into());
    ui.set_edit_modpack_id(inst.modpack_id.clone().into());
    ui.set_edit_modpack_current_ver_id(inst.modpack_version_id.clone().into());
    ui.set_edit_modpack_current_ver_name(inst.modpack_version_name.clone().into());
    ui.set_edit_modpack_update_available(false);
    ui.set_edit_modpack_latest_ver_name("".into());
    ui.set_edit_modpack_latest_ver_id("".into());
    ui.set_edit_modpack_versions(ModelRc::from(Rc::new(VecModel::<UiAssetVersion>::default())));
    ui.set_edit_inst_mc(inst.mc_version.clone().into());
    ui.set_edit_inst_loader_idx(inst.loader.to_index());
    ui.set_edit_inst_loader_ver(inst.loader_version.clone().into());
    let edit_ic = normalize_icon_id(inst.icon_id);
    ui.set_edit_inst_icon_id(edit_ic);
    ui.set_edit_inst_icon_image(resolve_instance_icon_image(edit_ic, &inst.custom_icon_path));
    ui.set_edit_inst_icon_name(
        if !inst.custom_icon_path.trim().is_empty() {
            "Своя иконка".into()
        } else {
            instance_icon_name(edit_ic).into()
        },
    );
    ui.set_edit_inst_optifine(inst.optifine_enabled && inst.loader == LoaderType::Forge);
    ui.set_edit_inst_optifine_ver(inst.optifine_version.clone().unwrap_or_default().into());
    ui.set_edit_use_custom_loader(inst.use_custom_loader);
    ui.set_edit_custom_loader_name(inst.custom_loader_name.clone().into());
    ui.set_edit_custom_loader_path(inst.custom_loader_path.clone().into());
    ui.set_edit_custom_loader_main_class(inst.custom_loader_main_class.clone().into());
    let mut comp_inst = inst.clone();
    comp_inst.ensure_default_components();
    let ui_comps: Vec<UiInstanceComponent> = comp_inst
        .components
        .iter()
        .map(|c| UiInstanceComponent {
            uid: c.uid.clone().into(),
            name: c.name.clone().into(),
            version: c.version.clone().into(),
            kind: c.kind.as_str().into(),
            enabled: c.enabled,
            customized: c.customized,
            file_path: c.file_path.clone().into(),
            extra_args: c.extra_args.clone().into(),
        })
        .collect();
    ui.set_edit_components(ModelRc::from(Rc::new(VecModel::from(ui_comps))));
    ui.set_edit_inst_notes(inst.notes.clone().into());
    ui.set_edit_enable_auto_join(inst.enable_auto_join);
    ui.set_edit_inst_quick_server(inst.quick_play_server.clone().into());
    ui.set_edit_inst_quick_world(inst.quick_play_world.clone().into());

    ui.set_edit_override_account(inst.override_account);
    ui.set_edit_custom_account_id(
        inst.custom_account_id
            .clone()
            .or_else(|| cfg.selected_account_id.clone())
            .unwrap_or_default()
            .into(),
    );
    ui.set_edit_override_elyby(inst.override_elyby);
    ui.set_edit_custom_elyby_mode(inst.custom_elyby_skin_mode);
    ui.set_edit_custom_auth_backend(inst.custom_auth_backend);
    ui.set_edit_custom_auth_version(inst.custom_auth_version.clone().into());
    ui.set_edit_override_discord(inst.override_discord);
    ui.set_edit_custom_discord_rpc(inst.custom_discord_rpc);
    ui.set_edit_override_datapacks(inst.override_datapacks);
    ui.set_edit_custom_datapacks_path(if inst.custom_datapacks_path.is_empty() {
        cfg.global_datapacks_path.clone().into()
    } else {
        inst.custom_datapacks_path.clone().into()
    });
    ui.set_edit_override_playtime(inst.override_playtime);
    ui.set_edit_custom_record_playtime(inst.custom_record_playtime);

    ui.set_edit_override_java(inst.override_java);
    ui.set_edit_custom_java(
        inst.custom_java_path
            .clone()
            .unwrap_or_else(|| cfg.java_path.clone())
            .into(),
    );
    ui.set_edit_custom_skip_java_compat(inst.custom_skip_java_compat);

    ui.set_edit_override_memory(inst.override_memory);
    ui.set_edit_custom_min_mem_str(
        inst.custom_min_memory_mb
            .unwrap_or(cfg.min_memory_mb)
            .to_string()
            .into(),
    );
    ui.set_edit_custom_max_mem_str(
        inst.custom_max_memory_mb
            .unwrap_or(cfg.max_memory_mb)
            .to_string()
            .into(),
    );
    ui.set_edit_custom_permgen_str(
        inst.custom_permgen_mb
            .unwrap_or(cfg.permgen_mb)
            .to_string()
            .into(),
    );

    ui.set_edit_override_jvm(inst.override_jvm_args);
    ui.set_edit_custom_jvm(
        inst.custom_jvm_args
            .clone()
            .unwrap_or_else(|| cfg.jvm_args.clone())
            .into(),
    );

    ui.set_edit_override_window(inst.override_window);
    ui.set_edit_use_shared_config(inst.use_shared_config);
    ui.set_edit_custom_width_str(
        inst.custom_window_width
            .unwrap_or(cfg.window_width)
            .to_string()
            .into(),
    );
    ui.set_edit_custom_height_str(
        inst.custom_window_height
            .unwrap_or(cfg.window_height)
            .to_string()
            .into(),
    );
    ui.set_edit_custom_maximized(inst.custom_start_maximized);
    ui.set_edit_custom_quit_after_close(inst.custom_quit_after_close);
    ui.set_edit_custom_copy_screenshots(inst.custom_copy_screenshots);

    ui.set_edit_override_commands(inst.override_commands);
    ui.set_edit_custom_pre_cmd(
        inst.custom_pre_launch_cmd
            .clone()
            .unwrap_or_else(|| cfg.pre_launch_cmd.clone())
            .into(),
    );
    ui.set_edit_custom_wrapper(
        inst.custom_wrapper_cmd
            .clone()
            .unwrap_or_else(|| cfg.wrapper_cmd.clone())
            .into(),
    );
    ui.set_edit_custom_post_cmd(
        inst.custom_post_exit_cmd
            .clone()
            .unwrap_or_else(|| cfg.post_exit_cmd.clone())
            .into(),
    );

    ui.set_edit_override_env(inst.override_env);
    ui.set_edit_custom_env(
        inst.custom_env_vars
            .clone()
            .unwrap_or_else(|| cfg.env_vars.clone())
            .into(),
    );

    ui.set_edit_override_linux(inst.override_linux_tweaks);
    ui.set_edit_custom_legacy_fixes(inst.custom_legacy_online_fixes);
    ui.set_edit_custom_use_sys_glfw(inst.custom_use_system_glfw);
    ui.set_edit_custom_glfw_path(inst.custom_glfw_path.clone().into());
    ui.set_edit_custom_use_sys_openal(inst.custom_use_system_openal);
    ui.set_edit_custom_openal_path(inst.custom_openal_path.clone().into());
    ui.set_edit_custom_dgpu(inst.custom_use_discrete_gpu);
    ui.set_edit_custom_gamemode(inst.custom_enable_gamemode);
    ui.set_edit_custom_mangohud(inst.custom_enable_mangohud);
    ui.set_edit_custom_zink(inst.custom_use_zink);

    ui.set_edit_override_console(inst.override_console);
    ui.set_edit_custom_show_console_launch(inst.custom_show_console_on_launch);
    ui.set_edit_custom_show_console_error(inst.custom_show_console_on_error);
    ui.set_edit_custom_hide_console_exit(inst.custom_hide_console_on_exit);
    ui.set_edit_custom_close_after_launch(inst.custom_close_after_launch);

    let instances_dir = cfg.resolve_instances_dir(data_dir);
    ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(
        scan_installed_assets_default(&instances_dir, &inst.id, "mods"),
    ))));
    ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(
        scan_installed_assets_default(&instances_dir, &inst.id, "resourcepacks"),
    ))));
    ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(
        scan_installed_assets_default(&instances_dir, &inst.id, "shaderpacks"),
    ))));
    ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(
        scan_installed_assets_default(&instances_dir, &inst.id, "datapacks"),
    ))));
    ui.set_worlds_list(ModelRc::from(Rc::new(VecModel::from(
        build_ui_worlds_list(&instances_dir, &inst.id),
    ))));
    ui.set_servers_list(ModelRc::from(Rc::new(VecModel::from(
        build_ui_servers_list(&instances_dir, &inst.id),
    ))));
    ui.set_screenshots_list(ModelRc::from(Rc::new(VecModel::from(
        scan_subfolder_entries(&instances_dir, &inst.id, "screenshots"),
    ))));
}

fn decode_base64_simple(input: &str) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(input.len() * 3 / 4);
    let mut val = 0u32;
    let mut bits = 0i32;
    for b in input.bytes() {
        let d = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        val = (val << 6) | d;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            buf.push(((val >> bits) & 0xff) as u8);
        }
    }
    Some(buf)
}

fn load_slint_image_from_b64(b64: &str) -> Option<slint::Image> {
    let bytes = decode_base64_simple(b64)?;
    let dyn_img = image::load_from_memory(&bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut pixel_buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
    pixel_buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
    Some(slint::Image::from_rgba8(pixel_buf))
}

fn build_ui_worlds_list(instances_dir: &PathBuf, inst_id: &str) -> Vec<UiWorldEntry> {
    let mc_dir = instances_dir.join(inst_id).join(".minecraft");
    worlds::scan_worlds(&mc_dir)
        .into_iter()
        .map(|w| {
            let icon_opt = w.icon_path.as_deref().and_then(load_slint_image_any);
            let has_icon = icon_opt.is_some();
            UiWorldEntry {
                folder: SharedString::from(w.folder_name),
                name: SharedString::from(w.display_name),
                detail: SharedString::from(w.detail),
                backups: w.backup_count as i32,
                has_icon,
                icon: icon_opt.unwrap_or_default(),
            }
        })
        .collect()
}

fn build_ui_servers_list(instances_dir: &PathBuf, inst_id: &str) -> Vec<UiServerEntry> {
    let mc_dir = instances_dir.join(inst_id).join(".minecraft");
    worlds::load_servers_dat(&mc_dir)
        .into_iter()
        .map(|s| {
            let icon_opt = s.icon_b64.as_deref().and_then(load_slint_image_from_b64);
            let has_icon = icon_opt.is_some();
            UiServerEntry {
                name: SharedString::from(s.name),
                ip: SharedString::from(s.ip),
                has_icon,
                icon: icon_opt.unwrap_or_default(),
            }
        })
        .collect()
}

fn sync_discord_launcher_state(
    discord: &DiscordRpcController,
    cfg: &LauncherConfig,
    launcher_start_ts: u64,
    active_tab: i32,
) {
    let sel_inst = cfg
        .instances
        .iter()
        .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
        .map(|i| (i.name.as_str(), i.mc_version.as_str(), i.loader.as_str()));
    discord.set_launcher_presence(
        cfg.discord_rpc_launcher,
        cfg.discord_rpc_detailed,
        active_tab,
        sel_inst,
        "",
        launcher_start_ts,
    );
}

fn current_meta(meta_holder: &Arc<Mutex<Arc<MetaClient>>>) -> Arc<MetaClient> {
    meta_holder.lock().unwrap().clone()
}

fn main() -> Result<()> {
    env_logger::init();
    let _single_instance_guard = match SingleInstanceGuard::try_acquire_default() {
        SingleInstanceOutcome::Primary(guard) => guard,
        SingleInstanceOutcome::SecondaryNotified => {
            return Ok(());
        }
    };
    ensure_linux_desktop_icon_integration();

    let launcher_start_ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()?,
    );

    let data_dir = get_data_dir();
    let config = Arc::new(Mutex::new(load_config(&data_dir)));
    {
        let cfg_guard = config.lock().unwrap();
        save_config(&data_dir, &cfg_guard);
    }

    let meta_holder: Arc<Mutex<Arc<MetaClient>>> = {
        let cfg_guard = config.lock().unwrap();
        Arc::new(Mutex::new(Arc::new(MetaClient::from_config(&cfg_guard)?)))
    };

    let log_buf: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(vec![
        "[AxyLauncher] Launcher started.".to_string(),
    ]));
    let last_crash_report: Arc<Mutex<Option<(String, crash_analyzer::CrashReport)>>> =
        Arc::new(Mutex::new(None));
    let active_kill_tx: Arc<Mutex<std::collections::HashMap<String, tokio::sync::oneshot::Sender<()>>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));

    let ui = MainWindow::new()?;

    // Browser-style Back / Forward navigation history (mouse side buttons)
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct NavState {
        active_tab: i32,
        settings_subtab: i32,
        mc_inner_tab: i32,
        edit_subtab: i32,
        show_add_account_modal: bool,
    }
    struct NavHistory {
        stack: Vec<NavState>,
        index: usize,
        applying: bool,
    }
    impl NavHistory {
        fn capture(ui: &MainWindow) -> NavState {
            NavState {
                active_tab: ui.get_active_tab(),
                settings_subtab: ui.get_settings_subtab(),
                mc_inner_tab: ui.get_mc_inner_tab(),
                edit_subtab: ui.get_edit_subtab(),
                show_add_account_modal: ui.get_show_add_account_modal(),
            }
        }
        fn new(initial: NavState) -> Self {
            Self {
                stack: vec![initial],
                index: 0,
                applying: false,
            }
        }
        fn push_if_changed(&mut self, state: NavState) {
            if self.applying {
                return;
            }
            if self.stack.get(self.index).copied() == Some(state) {
                return;
            }
            self.stack.truncate(self.index + 1);
            self.stack.push(state);
            if self.stack.len() > 64 {
                self.stack.remove(0);
            }
            self.index = self.stack.len() - 1;
        }
        fn apply(ui: &MainWindow, state: NavState) {
            ui.set_show_folders_menu(false);
            ui.set_show_instance_context_menu(false);
            ui.set_active_tab(state.active_tab);
            ui.set_settings_subtab(state.settings_subtab);
            ui.set_mc_inner_tab(state.mc_inner_tab);
            ui.set_edit_subtab(state.edit_subtab);
            ui.set_show_add_account_modal(state.show_add_account_modal);
        }
        fn go_back(&mut self, ui: &MainWindow) -> bool {
            if self.index == 0 {
                return false;
            }
            self.index -= 1;
            self.applying = true;
            Self::apply(ui, self.stack[self.index]);
            self.applying = false;
            true
        }
        fn go_forward(&mut self, ui: &MainWindow) -> bool {
            if self.index + 1 >= self.stack.len() {
                return false;
            }
            self.index += 1;
            self.applying = true;
            Self::apply(ui, self.stack[self.index]);
            self.applying = false;
            true
        }
    }

    let nav_history = std::rc::Rc::new(std::cell::RefCell::new(NavHistory::new(
        NavHistory::capture(&ui),
    )));
    let _nav_track_timer = slint::Timer::default();
    {
        let ui_weak_nav = ui.as_weak();
        let nav_hist_t = nav_history.clone();
        _nav_track_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(100),
            move || {
                if let Some(ui) = ui_weak_nav.upgrade() {
                    let st = NavHistory::capture(&ui);
                    nav_hist_t.borrow_mut().push_if_changed(st);
                }
            },
        );
    }
    {
        use slint::winit_030::{
            winit::event::{ElementState, MouseButton, WindowEvent},
            EventResult, WinitWindowAccessor,
        };
        let ui_weak_nav = ui.as_weak();
        let nav_hist_ev = nav_history.clone();
        ui.window().on_winit_window_event(move |_winit_win, event| {
            if let WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } = event
            {
                let dir = match button {
                    MouseButton::Back | MouseButton::Other(8) => Some(-1),
                    MouseButton::Forward | MouseButton::Other(9) => Some(1),
                    _ => None,
                };
                if let Some(d) = dir {
                    if let Some(ui) = ui_weak_nav.upgrade() {
                        let mut hist = nav_hist_ev.borrow_mut();
                        let cur = NavHistory::capture(&ui);
                        hist.push_if_changed(cur);
                        let moved = if d < 0 {
                            hist.go_back(&ui)
                        } else {
                            hist.go_forward(&ui)
                        };
                        if moved {
                            return EventResult::PreventDefault;
                        }
                    }
                }
            }
            EventResult::Propagate
        });
    }
    {
        let config_nick = config.clone();
        let data_dir_nick = data_dir.clone();
        ui.on_toggle_allow_non_standard_nick(move |enabled| {
            let mut cfg = config_nick.lock().unwrap();
            cfg.allow_non_standard_nick = enabled;
            save_config(&data_dir_nick, &cfg);
        });
    }
    {
        let ui_weak_focus = ui.as_weak();
        _single_instance_guard.set_on_focus(move || {
            let w = ui_weak_focus.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    let _ = ui.show();
                    ui.window().set_minimized(false);
                }
            });
        });
    }
    ui.global::<Tr>()
        .on_translate(|key, _rev| SharedString::from(i18n::translate_current(key.as_str())));
    {
        let cfg_init = config.lock().unwrap();
        i18n::set_language(&cfg_init.language, cfg_init.use_system_locale);
    }
    {
        let ui_weak_ws = ui.as_weak();
        let config_ws = config.clone();
        let data_dir_ws = data_dir.clone();
        ui.on_apply_widget_style(move |style| {
            if let Some(ui) = ui_weak_ws.upgrade() {
                let mut cfg = config_ws.lock().unwrap();
                cfg.ui_widget_style = style.to_string();
                save_config(&data_dir_ws, &cfg);
                sync_ui_from_config(&ui, &cfg);
            }
        });
    }
    {
        let ui_weak_ic = ui.as_weak();
        let config_ic = config.clone();
        let data_dir_ic = data_dir.clone();
        ui.on_apply_icon_theme(move |theme| {
            if let Some(ui) = ui_weak_ic.upgrade() {
                let mut cfg = config_ic.lock().unwrap();
                cfg.icon_theme = theme.to_string();
                save_config(&data_dir_ic, &cfg);
                let packs_dir = cfg.resolve_icon_packs_dir(&data_dir_ic);
                crate::ui_icons::apply_ui_icon_theme(&ui, &cfg.icon_theme, &packs_dir);
            }
        });
    }
    {
        let ui_weak_uf = ui.as_weak();
        let config_uf = config.clone();
        let data_dir_uf = data_dir.clone();
        ui.on_apply_ui_font(move |font| {
            if let Some(ui) = ui_weak_uf.upgrade() {
                let mut cfg = config_uf.lock().unwrap();
                let f = font.trim();
                cfg.ui_font_family = if f.is_empty() || f == "Системный" {
                    String::new()
                } else {
                    f.to_string()
                };
                save_config(&data_dir_uf, &cfg);
                sync_ui_from_config(&ui, &cfg);
            }
        });
    }
    {
        let ui_weak_cf = ui.as_weak();
        let config_cf = config.clone();
        let data_dir_cf = data_dir.clone();
        ui.on_apply_console_font(move |font| {
            if let Some(ui) = ui_weak_cf.upgrade() {
                let mut cfg = config_cf.lock().unwrap();
                let f = font.trim();
                cfg.console_font_family = if f.is_empty() || f == "Системный" {
                    "monospace".to_string()
                } else {
                    f.to_string()
                };
                save_config(&data_dir_cf, &cfg);
                ui.set_setting_console_font(cfg.console_font_family.clone().into());
            }
        });
    }
    if let Err(e) = slint::set_xdg_app_id(crate::icon::XDG_APP_ID) {
        log_buf
            .lock()
            .unwrap()
            .push(format!("[UI] Failed to set Wayland app_id: {}", e));
    }
    ui.set_app_icon(render_logo_slint_image(128));
    let theme_reveal = theme_reveal::ThemeRevealController::new();
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let reveal = theme_reveal.clone();
        ui.on_toggle_theme_reveal(move |origin_x, origin_y, new_light, persist| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            reveal.trigger(&ui, origin_x, origin_y, new_light);
            if persist {
                let mut cfg = config.lock().unwrap();
                cfg.light_theme = new_light;
                save_config(&data_dir, &cfg);
                ui.set_settings_has_unsaved(has_unsaved_settings(&ui, &cfg));
            } else {
                let cfg = config.lock().unwrap();
                ui.set_settings_has_unsaved(has_unsaved_settings(&ui, &cfg));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_check_settings_dirty(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let cfg = config.lock().unwrap();
                ui.set_settings_has_unsaved(has_unsaved_settings(&ui, &cfg));
            }
        });
    }

    let discord_ctrl = {
        let ui_weak_rpc = ui.as_weak();
        let log_buf_rpc = log_buf.clone();
        DiscordRpcController::spawn(Arc::new(move |connected, status_msg| {
            let w = ui_weak_rpc.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = w.upgrade() {
                    ui.set_discord_rpc_connected(connected);
                    ui.set_discord_rpc_error(!connected && ui.get_setting_discord_rpc_launcher());
                }
            });
            if !status_msg.is_empty() {
                append_log_to_ui(&ui_weak_rpc, &log_buf_rpc, status_msg);
            }
        }))
    };
    let tray_ctrl = {
        let ui_weak_restore = ui.as_weak();
        let show_tray_initial = config.lock().unwrap().show_tray_icon;
        TrayController::new(
            show_tray_initial,
            Arc::new(move || {
                let w = ui_weak_restore.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(win) = w.upgrade() {
                        let _ = win.show();
                    }
                });
            }),
        )
    };
    {
        let ui_weak_lang = ui.as_weak();
        let config_lang = config.clone();
        let data_dir_lang = data_dir.clone();
        let tray_lang = tray_ctrl.clone();
        let discord_lang = discord_ctrl.clone();
        ui.on_apply_language(move |lang| {
            if let Some(ui) = ui_weak_lang.upgrade() {
                let use_sys = ui.get_setting_use_system_locale();
                i18n::apply_language(&ui, lang.as_str(), use_sys);
                let mut cfg = config_lang.lock().unwrap();
                cfg.language = lang.to_string();
                cfg.use_system_locale = use_sys;
                save_config(&data_dir_lang, &cfg);
                tray_lang.refresh_labels();
                sync_discord_launcher_state(&discord_lang, &cfg, launcher_start_ts, ui.get_active_tab());
            }
        });
    }
    let instance_logs: Arc<Mutex<std::collections::HashMap<String, Vec<String>>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));
    {
        let cfg_guard = config.lock().unwrap();
        sync_ui_from_config(&ui, &cfg_guard);
        sync_discord_launcher_state(&discord_ctrl, &cfg_guard, launcher_start_ts, 0);
        let repos = default_repo_rows(&cfg_guard);
        ui.set_repositories(ModelRc::from(Rc::new(VecModel::from(repos))));
        if !cfg_guard.first_run_completed {
            ui.set_show_setup_wizard(true);
        }
    }

    // What's New Changelog Modal (auto-opens once after updating to a new version, scrollable back to v0.1.0)
    {
        let open_whats_new: Arc<dyn Fn() + Send + Sync> = {
            let ui_weak = ui.as_weak();
            let rt = rt.clone();
            let meta_holder = meta_holder.clone();
            let log_buf = log_buf.clone();
            Arc::new(move || {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_whats_new_loading(true);
                    ui.set_show_whats_new_modal(true);
                }
                let ui_weak = ui_weak.clone();
                let meta = current_meta(&meta_holder);
                let log_buf = log_buf.clone();
                let cur_lang = i18n::current_lang();
                rt.spawn(async move {
                    let res = tokio::time::timeout(
                        std::time::Duration::from_secs(18),
                        meta.fetch_github_releases_news(updater::GITHUB_REPO, cur_lang),
                    )
                    .await;
                    let items = match res {
                        Ok(Ok(list)) => list,
                        Ok(Err(e)) => {
                            append_log_to_ui(&ui_weak, &log_buf, format!("[What's New] {}", e));
                            Vec::new()
                        }
                        Err(_) => Vec::new(),
                    };
                    let w = ui_weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            let ui_items: Vec<UiNewsItem> = items
                                .into_iter()
                                .map(|n| UiNewsItem {
                                    title: n.title.into(),
                                    summary: n.summary.into(),
                                    date: n.date.into(),
                                    url: n.url.into(),
                                    source: n.source.into(),
                                    image: slint::Image::default(),
                                })
                                .collect();
                            ui.set_whats_new_items(ModelRc::from(Rc::new(VecModel::from(ui_items))));
                            ui.set_whats_new_loading(false);
                        }
                    });
                });
            })
        };

        {
            let f = open_whats_new.clone();
            ui.on_open_whats_new_modal(move || {
                f();
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_disable_whats_new_popup(move || {
                let mut cfg = config.lock().unwrap();
                cfg.show_whats_new_after_update = false;
                save_config(&data_dir, &cfg);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_setting_show_whats_new(false);
                    ui.set_show_whats_new_modal(false);
                }
            });
        }

        let should_open_whats_new = {
            let mut cfg = config.lock().unwrap();
            let cur_ver = updater::APP_VERSION.to_string();
            let changed = cfg.last_seen_version != cur_ver;
            if changed {
                cfg.last_seen_version = cur_ver;
                save_config(&data_dir, &cfg);
            }
            cfg.first_run_completed && cfg.show_whats_new_after_update && changed
        };
        if should_open_whats_new {
            open_whats_new();
        }
    }

    // Setup Wizard completion
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_complete_setup_wizard(move |scheme, light_mode, nick| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut cfg = config.lock().unwrap();
                cfg.first_run_completed = true;
                cfg.theme_scheme = scheme;
                cfg.light_theme = light_mode;
                cfg.language = ui.get_setting_language().to_string();
                cfg.data_root_dir = ui.get_setting_data_root_dir().trim().to_string();
                if let Ok(min_m) = ui.get_setting_min_mem_str().trim().parse::<u32>() {
                    cfg.min_memory_mb = min_m.max(8);
                }
                if let Ok(max_m) = ui.get_setting_max_mem_str().trim().parse::<u32>() {
                    cfg.max_memory_mb = max_m.max(8);
                }
                if let Ok(w) = ui.get_setting_win_width_str().trim().parse::<u32>() {
                    cfg.window_width = w.max(640);
                }
                if let Ok(h) = ui.get_setting_win_height_str().trim().parse::<u32>() {
                    cfg.window_height = h.max(480);
                }
                let cf_key = ui.get_setting_cf_api_key().trim().to_string();
                if !cf_key.is_empty() {
                    cfg.curseforge_api_key = cf_key;
                    cfg.curseforge_key_confirmed = true;
                }
                let clean_nick = nick.trim();
                if !clean_nick.is_empty() {
                    if let Ok(acc) = create_offline_account(clean_nick, None) {
                        let acc_id = acc.id.clone();
                        cfg.accounts.push(acc);
                        if cfg.selected_account_id.is_none() {
                            cfg.selected_account_id = Some(acc_id);
                        }
                    }
                }
                save_config(&data_dir, &cfg);
                if let Ok(new_meta) = MetaClient::from_config(&cfg) {
                    *meta_holder.lock().unwrap() = Arc::new(new_meta);
                }
                sync_ui_from_config(&ui, &cfg);
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[Setup] Initial setup completed.".to_string(),
            );
        });
    }

    // Random nickname & random icon generators (FreesmLauncher Lavarand-style!)
    {
        let ui_weak = ui.as_weak();
        ui.on_generate_random_nick(move |for_wizard| {
            let nick = generate_random_nickname();
            if let Some(ui) = ui_weak.upgrade() {
                if for_wizard {
                    ui.set_wizard_offline_nick(nick.into());
                } else {
                    ui.set_auth_username(nick.into());
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_randomize_edit_icon(move || {
            let ic = random_icon_id();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_edit_inst_icon_id(ic);
                ui.set_edit_inst_icon_image(instance_icon_image(ic));
                ui.set_edit_inst_icon_name(instance_icon_name(ic).into());
                let mut cfg = config.lock().unwrap();
                let instances_dir = cfg.resolve_instances_dir(&data_dir);
                let target_id = cfg.selected_instance_id.clone();
                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == target_id.as_ref())
                {
                    inst.icon_id = ic;
                    inst.custom_icon_path.clear();
                    write_instance_cfg(&instances_dir, inst);
                    save_config(&data_dir, &cfg);
                    sync_ui_from_config(&ui, &cfg);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_randomize_new_icon(move || {
            let ic = random_icon_id();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_new_inst_icon_id(ic);
                ui.set_new_inst_custom_icon_path("".into());
                ui.set_new_inst_icon_image(instance_icon_image(ic));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_select_instance_icon(move |icon_id, for_new| {
            let ic = normalize_icon_id(icon_id);
            if let Some(ui) = ui_weak.upgrade() {
                if for_new {
                    ui.set_new_inst_icon_id(ic);
                    ui.set_new_inst_custom_icon_path("".into());
                    ui.set_new_inst_icon_image(instance_icon_image(ic));
                } else {
                    ui.set_edit_inst_icon_id(ic);
                    ui.set_edit_inst_icon_image(instance_icon_image(ic));
                    ui.set_edit_inst_icon_name(instance_icon_name(ic).into());
                    let mut cfg = config.lock().unwrap();
                    let instances_dir = cfg.resolve_instances_dir(&data_dir);
                    let target_id = cfg.selected_instance_id.clone();
                    if let Some(inst) = cfg
                        .instances
                        .iter_mut()
                        .find(|i| Some(&i.id) == target_id.as_ref())
                    {
                        inst.icon_id = ic;
                        inst.custom_icon_path.clear();
                        write_instance_cfg(&instances_dir, inst);
                        save_config(&data_dir, &cfg);
                        sync_ui_from_config(&ui, &cfg);
                    }
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_pick_custom_instance_icon(move |for_new| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                if let Some(chosen) = pick_native_file("Выберите иконку сборки (PNG / JPG / WebP)", false) {
                    let src = PathBuf::from(&chosen);
                    let Ok(bytes) = std::fs::read(&src) else {
                        append_log_to_ui(&ui_weak, &log_buf, "[Icons] Failed to read icon file.".to_string());
                        return;
                    };
                    let Some(ext) = crate::instance_icons::detect_image_ext(&bytes) else {
                        append_log_to_ui(&ui_weak, &log_buf, "[Icons] Unsupported image format (PNG/JPG/WebP/SVG).".to_string());
                        return;
                    };
                    let inst_icons_dir = config.lock().unwrap().resolve_instance_icons_dir(&data_dir);
                    let _ = std::fs::create_dir_all(&inst_icons_dir);
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    let dest = inst_icons_dir.join(format!("inst_{}.{}", ts, ext));
                    if let Err(e) = std::fs::write(&dest, &bytes) {
                        append_log_to_ui(&ui_weak, &log_buf, format!("[Icons] Save error: {}", e));
                        return;
                    }
                    let dest_str = dest.to_string_lossy().to_string();
                    let w = ui_weak.clone();
                    let cfg_arc = config.clone();
                    let dd = data_dir.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            ui.set_instance_icons(ModelRc::from(Rc::new(VecModel::from(
                                build_all_instance_icons(&inst_icons_dir),
                            ))));
                            if for_new {
                                ui.set_new_inst_custom_icon_path(dest_str.clone().into());
                                if let Some(im) = load_custom_icon_image(&dest) {
                                    ui.set_new_inst_icon_image(im);
                                }
                            } else {
                                let mut cfg = cfg_arc.lock().unwrap();
                                let instances_dir = cfg.resolve_instances_dir(&dd);
                                let target_id = cfg.selected_instance_id.clone();
                                if let Some(inst) = cfg
                                    .instances
                                    .iter_mut()
                                    .find(|i| Some(&i.id) == target_id.as_ref())
                                {
                                    inst.custom_icon_path = dest_str.clone();
                                    write_instance_cfg(&instances_dir, inst);
                                    save_config(&dd, &cfg);
                                    if let Some(im) = load_custom_icon_image(&dest) {
                                        ui.set_edit_inst_icon_image(im);
                                    }
                                    ui.set_edit_inst_icon_name("Своя иконка".into());
                                    sync_ui_from_config(&ui, &cfg);
                                }
                            }
                        }
                    });
                    append_log_to_ui(&ui_weak, &log_buf, "[Icons] Custom instance icon applied and saved.".to_string());
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_select_custom_instance_icon(move |path_str, for_new| {
            let p = PathBuf::from(path_str.as_str());
            if let Some(ui) = ui_weak.upgrade() {
                if for_new {
                    ui.set_new_inst_custom_icon_path(path_str);
                    if let Some(im) = load_custom_icon_image(&p) {
                        ui.set_new_inst_icon_image(im);
                    }
                } else {
                    let mut cfg = config.lock().unwrap();
                    let instances_dir = cfg.resolve_instances_dir(&data_dir);
                    let target_id = cfg.selected_instance_id.clone();
                    if let Some(inst) = cfg
                        .instances
                        .iter_mut()
                        .find(|i| Some(&i.id) == target_id.as_ref())
                    {
                        inst.custom_icon_path = path_str.to_string();
                        write_instance_cfg(&instances_dir, inst);
                        save_config(&data_dir, &cfg);
                        if let Some(im) = load_custom_icon_image(&p) {
                            ui.set_edit_inst_icon_image(im);
                        }
                        ui.set_edit_inst_icon_name("Своя иконка".into());
                        sync_ui_from_config(&ui, &cfg);
                    }
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_add_custom_icon_pack(move || {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                if let Some(chosen_dir) = pick_native_directory("Выберите папку с паком иконок (PNG/SVG/WebP)") {
                    let packs_dir = config.lock().unwrap().resolve_icon_packs_dir(&data_dir);
                    crate::ui_icons::ensure_packs_readme(&packs_dir);
                    match crate::ui_icons::import_icon_pack_dir(std::path::Path::new(&chosen_dir), &packs_dir) {
                        Ok(pack_name) => {
                            let w = ui_weak.clone();
                            let cfg_arc = config.clone();
                            let dd = data_dir.clone();
                            let pname = pack_name.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    let mut cfg = cfg_arc.lock().unwrap();
                                    cfg.icon_theme = pname;
                                    save_config(&dd, &cfg);
                                    sync_ui_from_config(&ui, &cfg);
                                }
                            });
                            append_log_to_ui(&ui_weak, &log_buf, format!("[Icons] Imported icon pack '{}'.", pack_name));
                        }
                        Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Icons] Pack import error: {}", e)),
                    }
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_pick_custom_app_icon(move || {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                if let Some(chosen) = pick_native_file("Выберите логотип лаунчера (PNG / JPG / WebP)", false) {
                    let src = PathBuf::from(&chosen);
                    let Ok(bytes) = std::fs::read(&src) else { return; };
                    let Some(ext) = crate::instance_icons::detect_image_ext(&bytes) else {
                        append_log_to_ui(&ui_weak, &log_buf, "[Icons] Unsupported image format (PNG/JPG/WebP/SVG).".to_string());
                        return;
                    };
                    let icons_dir = config.lock().unwrap().resolve_icons_dir(&data_dir);
                    let _ = std::fs::create_dir_all(&icons_dir);
                    let dest = icons_dir.join(format!("app_logo_tmp.{}", ext));
                    if std::fs::write(&dest, &bytes).is_ok() {
                        let valid = slint::Image::load_from_path(&dest).is_ok();
                        if !valid {
                            let _ = std::fs::remove_file(&dest);
                            append_log_to_ui(&ui_weak, &log_buf, "[Icons] Failed to decode selected image.".to_string());
                            return;
                        }
                        for old in ["app_logo.png", "app_logo.jpg", "app_logo.webp", "app_logo.svg", "app_logo.gif"] {
                            let _ = std::fs::remove_file(icons_dir.join(old));
                        }
                        let final_dest = icons_dir.join(format!("app_logo.{}", ext));
                        let _ = std::fs::rename(&dest, &final_dest);
                        let w = ui_weak.clone();
                        let cfg_arc = config.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let cfg = cfg_arc.lock().unwrap();
                                sync_ui_from_config(&ui, &cfg);
                            }
                        });
                        append_log_to_ui(&ui_weak, &log_buf, "[Icons] Launcher logo updated.".to_string());
                    }
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_reset_custom_app_icon(move || {
            let icons_dir = config.lock().unwrap().resolve_icons_dir(&data_dir);
            for old in ["app_logo.png", "app_logo.jpg", "app_logo.webp", "app_logo.svg", "app_logo.gif"] {
                let _ = std::fs::remove_file(icons_dir.join(old));
            }
            if let Some(ui) = ui_weak.upgrade() {
                let cfg = config.lock().unwrap();
                sync_ui_from_config(&ui, &cfg);
            }
            append_log_to_ui(&ui_weak, &log_buf, "[Icons] Launcher logo reset to default.".to_string());
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_preview_cat_pack(move |enabled, preset, custom_path| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut tmp = LauncherConfig::default();
                tmp.enable_cat_pack = enabled;
                tmp.cat_pack_preset = preset;
                tmp.cat_pack_custom_path = custom_path.to_string();
                sync_cat_image(&ui, &tmp);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_clear_custom_bg(move |which| {
            let mut cfg = config.lock().unwrap();
            if which == "instances" {
                cfg.custom_bg_instances_path.clear();
            } else {
                cfg.custom_bg_launcher_path.clear();
            }
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                if which == "instances" {
                    ui.set_setting_bg_instances_path("".into());
                    ui.set_has_instances_bg_image(false);
                } else {
                    ui.set_setting_bg_launcher_path("".into());
                    ui.set_has_launcher_bg_image(false);
                }
            }
        });
    }

    // Open external URL (e.g., News article link)
    {
        ui.on_open_url(move |url| {
            let u = url.trim();
            if u.starts_with("http://") || u.starts_with("https://") {
                let _ = open::that(u);
            }
        });
    }

    // Check & auto-install launcher updates via GitHub Releases API (Xeone52670v3/AxyLauncher)
    {
        let install_kind = updater::detect_install_kind();
        ui.set_app_version(updater::APP_VERSION.into());
        ui.set_update_install_kind_label(install_kind.label().into());

        let run_update_check = {
            let ui_weak = ui.as_weak();
            let rt = rt.clone();
            let meta_holder = meta_holder.clone();
            let log_buf = log_buf.clone();
            move |silent: bool| {
                if !silent {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_update_checking(true);
                        ui.set_update_available(false);
                        ui.set_update_can_auto_install(false);
                        ui.set_update_latest_url("".into());
                        ui.set_update_asset_name("".into());
                        ui.set_update_asset_url("".into());
                        ui.set_update_status_key("Проверка...".into());
                        ui.set_update_status_detail("".into());
                    }
                }
                let meta = current_meta(&meta_holder);
                let ui_weak = ui_weak.clone();
                let log_buf = log_buf.clone();
                rt.spawn(async move {
                    let repo_releases_url =
                        format!("https://github.com/{}/releases", updater::GITHUB_REPO);
                    match updater::check_latest_release(meta.http()).await {
                        Ok(None) => {
                            if silent {
                                return;
                            }
                            let key = "Релизов на GitHub пока нет";
                            let detail = format!(" (v{})", updater::APP_VERSION);
                            append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Update] No GitHub releases yet{}", detail),
                            );
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_weak.upgrade() {
                                    ui.set_update_checking(false);
                                    ui.set_update_available(false);
                                    ui.set_update_latest_tag("".into());
                                    ui.set_update_can_auto_install(false);
                                    ui.set_update_latest_url(repo_releases_url.into());
                                    ui.set_update_status_key(key.into());
                                    ui.set_update_status_detail(detail.into());
                                }
                            });
                        }
                        Ok(Some(res)) => {
                            if silent && !res.is_newer {
                                return;
                            }
                            let can_auto = res.is_newer
                                && res.install_kind.supports_auto_install()
                                && res.asset_url.is_some();
                            let (key, log_key, detail): (&'static str, &'static str, String) = if res.is_newer {
                                if !res.install_kind.supports_auto_install() {
                                    (
                                        "Установлено через системный пакет — обновите вручную",
                                        "Installed via system package — update manually",
                                        format!(" ({})", res.tag),
                                    )
                                } else if res.asset_url.is_some() {
                                    (
                                        "Доступно обновление",
                                        "Update available",
                                        format!(": {} (v{})", res.tag, updater::APP_VERSION),
                                    )
                                } else {
                                    (
                                        "Подходящий файл не найден",
                                        "No matching release asset found",
                                        format!(" ({})", res.tag),
                                    )
                                }
                            } else if res.tag.is_empty() {
                                (
                                    "Установлена последняя версия",
                                    "Already up to date",
                                    format!(" (v{})", updater::APP_VERSION),
                                )
                            } else {
                                (
                                    "Установлена последняя версия",
                                    "Already up to date",
                                    format!(" (v{}, GitHub: {})", updater::APP_VERSION, res.tag),
                                )
                            };
                            append_log_to_ui(&ui_weak, &log_buf, format!("[Update] {}{}", log_key, detail));
                            let asset_name = res.asset_name.unwrap_or_default();
                            let asset_url = res.asset_url.unwrap_or_default();
                            let html_url = res.html_url;
                            let latest_tag = res.tag;
                            let is_newer = res.is_newer;
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_weak.upgrade() {
                                    ui.set_update_checking(false);
                                    ui.set_update_available(is_newer);
                                    ui.set_update_latest_tag(if is_newer { latest_tag.into() } else { "".into() });
                                    ui.set_update_can_auto_install(can_auto);
                                    ui.set_update_latest_url(html_url.into());
                                    ui.set_update_asset_name(asset_name.into());
                                    ui.set_update_asset_url(asset_url.into());
                                    ui.set_update_status_key(key.into());
                                    ui.set_update_status_detail(detail.into());
                                }
                            });
                        }
                        Err(e) => {
                            if silent {
                                return;
                            }
                            let key = "Не удалось проверить обновления";
                            let detail = format!(": {}", e);
                            append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Update] Failed to check for updates{}", detail),
                            );
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = ui_weak.upgrade() {
                                    ui.set_update_checking(false);
                                    ui.set_update_available(false);
                                    ui.set_update_latest_tag("".into());
                                    ui.set_update_can_auto_install(false);
                                    ui.set_update_status_key(key.into());
                                    ui.set_update_status_detail(detail.into());
                                }
                            });
                        }
                    }
                });
            }
        };

        {
            let run_manual = run_update_check.clone();
            ui.on_check_launcher_updates(move || {
                run_manual(false);
            });
        }

        // Silent background check on startup if enabled in settings
        if config.lock().unwrap().auto_check_updates {
            run_update_check(true);
        }

        // Silent background avatar download for ALL accounts (Microsoft, Ely.by, LittleSkin, Yggdrasil, Offline)
        {
            let ui_weak_av = ui.as_weak();
            let config_av = config.clone();
            let data_dir_av = data_dir.clone();
            let meta_av = meta_holder.clone();
            rt.spawn(async move {
                let (accounts_list, avatars_dir) = {
                    let cfg = config_av.lock().unwrap();
                    (
                        cfg.accounts.clone(),
                        cfg.resolve_skins_dir(&data_dir_av).join("avatars"),
                    )
                };
                if accounts_list.is_empty() {
                    return;
                }
                let http = current_meta(&meta_av).http().clone();
                let mut any_downloaded = false;
                for acc in accounts_list {
                    let dest = avatars_dir.join(format!("{}.png", acc.id));
                    if fetch_account_avatar_skin(&http, &acc, &dest).await.is_ok() {
                        any_downloaded = true;
                    }
                }
                if any_downloaded {
                    let cfg_clone = config_av.lock().unwrap().clone();
                    let w = ui_weak_av.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            sync_ui_from_config(&ui, &cfg_clone);
                        }
                    });
                }
            });
        }

        // Silent background token refresh for all online accounts on launcher startup
        {
            let ui_weak_tok = ui.as_weak();
            let config_tok = config.clone();
            let data_dir_tok = data_dir.clone();
            let meta_tok = meta_holder.clone();
            let log_buf_tok = log_buf.clone();
            rt.spawn(async move {
                let (accounts_to_refresh, custom_cid) = {
                    let cfg = config_tok.lock().unwrap();
                    let list: Vec<Account> = cfg
                        .accounts
                        .iter()
                        .filter(|a| a.account_type != AccountType::Offline)
                        .cloned()
                        .collect();
                    let cid = if cfg.msa_client_id.trim().is_empty() {
                        None
                    } else {
                        Some(cfg.msa_client_id.clone())
                    };
                    (list, cid)
                };
                if accounts_to_refresh.is_empty() {
                    return;
                }
                let http = current_meta(&meta_tok).http().clone();
                let mut any_changed = false;
                let mut any_ui_update = false;
                for acc in accounts_to_refresh {
                    let res = match acc.account_type {
                        AccountType::Microsoft => {
                            refresh_microsoft_account(&http, &acc, custom_cid.as_deref()).await
                        }
                        AccountType::ElyBy
                        | AccountType::LittleSkin
                        | AccountType::CustomYggdrasil => {
                            refresh_yggdrasil_account(&http, &acc).await
                        }
                        AccountType::Offline => continue,
                    };
                    match res {
                        Ok(updated) => {
                            set_account_expired(&updated.id, false);
                            let uname = updated.username.clone();
                            {
                                let mut cfg = config_tok.lock().unwrap();
                                if let Some(slot) =
                                    cfg.accounts.iter_mut().find(|a| a.id == updated.id)
                                {
                                    *slot = updated;
                                    any_changed = true;
                                }
                            }
                            any_ui_update = true;
                            append_log_to_ui(
                                &ui_weak_tok,
                                &log_buf_tok,
                                format!("[Accounts] Background token refresh OK for '{}'.", uname),
                            );
                        }
                        Err(e) => {
                            let err_str = e.to_string();
                            if !is_transient_network_error(&err_str) {
                                set_account_expired(&acc.id, true);
                                any_ui_update = true;
                                append_log_to_ui(
                                    &ui_weak_tok,
                                    &log_buf_tok,
                                    format!(
                                        "[Accounts] Token expired for '{}': {}",
                                        acc.username, err_str
                                    ),
                                );
                            }
                        }
                    }
                }
                if any_changed {
                    let cfg_guard = config_tok.lock().unwrap();
                    save_config(&data_dir_tok, &cfg_guard);
                }
                if any_ui_update {
                    let cfg_clone = config_tok.lock().unwrap().clone();
                    let w = ui_weak_tok.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            sync_ui_from_config(&ui, &cfg_clone);
                        }
                    });
                }
            });
        }

        // Download and apply update for current platform
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_install_launcher_update(move || {
            let (asset_url, asset_name) = match ui_weak.upgrade() {
                Some(ui) => {
                    let u = ui.get_update_asset_url().to_string();
                    let n = ui.get_update_asset_name().to_string();
                    if u.is_empty() || n.is_empty() {
                        return;
                    }
                    ui.set_update_installing(true);
                    ui.set_update_status_key("Скачивание обновления...".into());
                    ui.set_update_status_detail("".into());
                    (u, n)
                }
                None => return,
            };

            let meta = current_meta(&meta_holder);
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            let kind = updater::detect_install_kind();
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Update] Downloading {} ({})", asset_name, kind.log_label()),
            );

            rt.spawn(async move {
                let ui_prog = ui_weak.clone();
                let res = updater::download_and_apply_update(
                    meta.http(),
                    &asset_url,
                    &asset_name,
                    &kind,
                    move |done, total| {
                        let done_mb = done as f64 / (1024.0 * 1024.0);
                        let detail = if total > 0 {
                            let total_mb = total as f64 / (1024.0 * 1024.0);
                            format!(" ({:.1} / {:.1} MB)", done_mb, total_mb)
                        } else {
                            format!(" ({:.1} MB)", done_mb)
                        };
                        let ui_p = ui_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_p.upgrade() {
                                ui.set_update_status_key("Скачивание обновления...".into());
                                ui.set_update_status_detail(detail.into());
                            }
                        });
                    },
                )
                .await;

                match res {
                    Ok(should_exit) => {
                        let (key, log_msg) = if should_exit {
                            (
                                "Обновление скачано. Запуск установщика и перезапуск...",
                                "Update downloaded. Launching installer and restarting...",
                            )
                        } else {
                            (
                                "Образ обновления открыт. Завершите установку вручную.",
                                "Update image opened. Complete the installation manually.",
                            )
                        };
                        append_log_to_ui(&ui_weak, &log_buf, format!("[Update] {}", log_msg));
                        let ui_done = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_done.upgrade() {
                                ui.set_update_status_key(key.into());
                                ui.set_update_status_detail("".into());
                                if !should_exit {
                                    ui.set_update_installing(false);
                                }
                            }
                        });
                        if should_exit {
                            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                            std::process::exit(0);
                        }
                    }
                    Err(e) => {
                        let key = "Ошибка установки обновления";
                        let detail = format!(": {}", e);
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Update] Failed to install update{}", detail),
                        );
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_update_installing(false);
                                ui.set_update_status_key(key.into());
                                ui.set_update_status_detail(detail.into());
                            }
                        });
                    }
                }
            });
        });
    }
    // Fetch Mojang + Custom Resource News & hydrate thumbnails
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_refresh_news(move |filter_idx| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_news_loading(true);
            }
            let meta = current_meta(&meta_holder);
            let (custom_url, cache_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.custom_news_url.clone(),
                    cfg.resolve_icons_dir(&data_dir).join("news_cache"),
                )
            };
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            let rt_imgs = rt.clone();
            rt.spawn(async move {
                let (mj_res, cu_res) = tokio::join!(
                    async {
                        if filter_idx == 2 {
                            Ok(Vec::new())
                        } else {
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(18),
                                meta.fetch_mojang_news(),
                            )
                            .await
                            {
                                Ok(res) => res,
                                Err(_) => Err(anyhow::anyhow!("Таймаут загрузки новостей Mojang")),
                            }
                        }
                    },
                    async {
                        if filter_idx == 1 {
                            Ok(Vec::new())
                        } else if custom_url.trim().is_empty() {
                            let cur_lang = i18n::current_lang();
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(18),
                                meta.fetch_github_releases_news(updater::GITHUB_REPO, cur_lang),
                            )
                            .await
                            {
                                Ok(res) => res,
                                Err(_) => {
                                    Err(anyhow::anyhow!("Таймаут загрузки релизов AxyLauncher"))
                                }
                            }
                        } else {
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(18),
                                meta.fetch_custom_news(&custom_url),
                            )
                            .await
                            {
                                Ok(res) => res,
                                Err(_) => Err(anyhow::anyhow!("Таймаут загрузки новостей")),
                            }
                        }
                    }
                );

                let mut combined = Vec::new();
                if let Ok(cu) = cu_res {
                    combined.extend(cu);
                } else if let Err(e) = cu_res {
                    append_log_to_ui(&ui_weak, &log_buf, format!("[News] {}", e));
                }
                if let Ok(mj) = mj_res {
                    combined.extend(mj);
                } else if let Err(e) = mj_res {
                    append_log_to_ui(&ui_weak, &log_buf, format!("[Mojang News] {}", e));
                }

                let img_urls: Vec<(usize, String)> = combined
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| !n.image_url.is_empty())
                    .map(|(i, n)| (i, n.image_url.clone()))
                    .collect();

                let w = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        let ui_items: Vec<UiNewsItem> = combined
                            .into_iter()
                            .map(|n| UiNewsItem {
                                title: n.title.into(),
                                summary: n.summary.into(),
                                date: n.date.into(),
                                source: n.source.into(),
                                url: n.url.into(),
                                image: slint::Image::default(),
                            })
                            .collect();
                        ui.set_news_items(ModelRc::from(Rc::new(VecModel::from(ui_items))));
                        ui.set_news_loading(false);
                    }
                });

                let sem = Arc::new(tokio::sync::Semaphore::new(4));
                for (idx, url) in img_urls {
                    let sem_p = sem.clone();
                    let meta_p = meta.clone();
                    let cd = cache_dir.clone();
                    let w_p = ui_weak.clone();
                    rt_imgs.spawn(async move {
                        let Ok(_permit) = sem_p.acquire().await else { return; };
                        if let Some(path) = meta_p.download_cached_icon(&url, &cd).await {
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w_p.upgrade() {
                                    if let Some(img) = load_slint_image_any(&path) {
                                        let model = ui.get_news_items();
                                        if let Some(mut row) = model.row_data(idx) {
                                            row.image = img;
                                            model.set_row_data(idx, row);
                                        }
                                    }
                                }
                            });
                        }
                    });
                }
            });
        });
    }

    // Refresh available skin/auth patcher versions (authlib-injector / unmojang/Loki)
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        ui.on_refresh_patcher_versions(move |backend_idx| {
            let ui_weak = ui_weak.clone();
            let http = current_meta(&meta_holder).http().clone();
            let backend = AuthAgentBackend::from_index(backend_idx);
            rt.spawn(async move {
                let versions = fetch_patcher_versions(&http, backend).await;
                let shared: Vec<SharedString> = versions.into_iter().map(SharedString::from).collect();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_available_patcher_versions(ModelRc::from(Rc::new(VecModel::from(
                            shared,
                        ))));
                    }
                });
            });
        });
    }



    // CurseForge API Key helpers
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_apply_builtin_cf_key(move || {
            let mut cfg = config.lock().unwrap();
            cfg.curseforge_api_key = BUILTIN_CF_KEY.to_string();
            cfg.curseforge_key_confirmed = true;
            save_config(&data_dir, &cfg);
            if let Ok(new_meta) = MetaClient::from_config(&cfg) {
                *meta_holder.lock().unwrap() = Arc::new(new_meta);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_setting_cf_api_key(BUILTIN_CF_KEY.into());
                ui.set_cf_key_confirmed(true);
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[CurseForge] Built-in API key connected.".to_string(),
            );
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_confirm_cf_key(move |key| {
            let mut cfg = config.lock().unwrap();
            let k = key.trim().to_string();
            if !k.is_empty() {
                cfg.curseforge_api_key = k;
            }
            cfg.curseforge_key_confirmed = true;
            save_config(&data_dir, &cfg);
            if let Ok(new_meta) = MetaClient::from_config(&cfg) {
                *meta_holder.lock().unwrap() = Arc::new(new_meta);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_cf_key_confirmed(true);
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[CurseForge] API key saved.".to_string(),
            );
        });
    }

    // 1. Select Instance & Filter/Sort Instances
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let discord_ctrl = discord_ctrl.clone();
        let instance_logs = instance_logs.clone();
        ui.on_select_instance(move |inst_id| {
            let mut cfg = config.lock().unwrap();
            let id_str = inst_id.to_string();
            if id_str.is_empty() {
                cfg.selected_instance_id = None;
            } else if cfg.instances.iter().any(|i| i.id == id_str) {
                cfg.selected_instance_id = Some(id_str.clone());
            }
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_show_export_menu(false);
                sync_selected_instance_to_ui(&ui, &cfg);
                sync_instance_console_to_ui(&ui, &instance_logs, &id_str);
                sync_discord_launcher_state(&discord_ctrl, &cfg, launcher_start_ts, ui.get_active_tab());
            } else {
                sync_discord_launcher_state(&discord_ctrl, &cfg, launcher_start_ts, 0);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_filter_instances(move |query, group, sort_mode| {
            let mut cfg = config.lock().unwrap();
            cfg.instance_sort_mode = sort_mode.to_string();
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                let (ui_instances, sel_idx) = build_filtered_instances(
                    &cfg,
                    query.as_str(),
                    group.as_str(),
                    sort_mode.as_str(),
                );
                ui.set_instances(ModelRc::from(Rc::new(VecModel::from(ui_instances))));
                ui.set_selected_instance_index(sel_idx);
            }
        });
    }

    // 1b. Open Edit Instance (and auto-populate MC / Loader / OptiFine dropdowns!)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let instance_logs = instance_logs.clone();
        let discord_edit = discord_ctrl.clone();
        let rt_icons = rt.clone();
        let meta_icons = meta_holder.clone();
        ui.on_open_edit_instance(move || {
            let (l_idx, mc, snaps, has_modpack, sel_inst_id, insts_dir_c) = {
                let cfg = config.lock().unwrap();
                let Some(ui) = ui_weak.upgrade() else { return; };
                load_instance_into_editor(&ui, &cfg, &data_dir);
                if let Some(sel_id) = cfg.selected_instance_id.as_deref() {
                    sync_instance_console_to_ui(&ui, &instance_logs, sel_id);
                }
                ui.set_edit_subtab(1);
                ui.set_active_tab(5);
                sync_discord_launcher_state(&discord_edit, &cfg, launcher_start_ts, 5);
                (
                    ui.get_edit_inst_loader_idx(),
                    ui.get_edit_inst_mc(),
                    ui.get_include_snapshots(),
                    !ui.get_edit_modpack_id().is_empty(),
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            if let Some(ui) = ui_weak.upgrade() {
                ui.invoke_refresh_edit_versions(l_idx, mc.clone(), snaps);
                if l_idx == 2 {
                    ui.invoke_refresh_optifine_versions(mc);
                }
                if has_modpack {
                    ui.invoke_refresh_instance_modpack_versions();
                }
            }
            // Background Modrinth + CurseForge icon lookup for installed mods/packs/shaders lacking embedded icons
            if let Some(inst_id) = sel_inst_id {
                let meta = current_meta(&meta_icons);
                let w_ic = ui_weak.clone();
                let cache_dir = asset_icons_cache_dir();
                rt_icons.spawn(async move {
                    let mc_dir = insts_dir_c.join(&inst_id).join(".minecraft");
                    let mut missing_items: Vec<(String, PathBuf)> = Vec::new();
                    let mut missing_hashes: Vec<String> = Vec::new();
                    for (sub, is_mod) in [
                        ("mods", true),
                        ("resourcepacks", false),
                        ("shaderpacks", false),
                        ("datapacks", false),
                    ] {
                        let d = mc_dir.join(sub);
                        if let Ok(entries) = std::fs::read_dir(&d) {
                            for entry in entries.flatten() {
                                let p = entry.path();
                                if !p.is_file() {
                                    continue;
                                }
                                let Some(fnm) = p.file_name().and_then(|s| s.to_str()) else {
                                    continue;
                                };
                                let low = fnm.to_lowercase();
                                let valid = if is_mod {
                                    low.ends_with(".jar") || low.ends_with(".jar.disabled")
                                } else {
                                    low.ends_with(".zip")
                                        || low.ends_with(".zip.disabled")
                                        || low.ends_with(".jar")
                                        || low.ends_with(".jar.disabled")
                                };
                                if !valid {
                                    continue;
                                }
                                if extract_icon_from_archive(&p, is_mod).is_some() {
                                    continue;
                                }
                                if let Some(sha) = file_sha1_hex(&p) {
                                    if !cache_dir.join(format!("{}.png", sha)).is_file()
                                        && !missing_hashes.contains(&sha)
                                    {
                                        missing_hashes.push(sha.clone());
                                        missing_items.push((sha, p));
                                    }
                                }
                            }
                        }
                    }
                    if !missing_hashes.is_empty() {
                        let n_mr = meta
                            .fetch_modrinth_icons_by_hashes(&missing_hashes, &cache_dir)
                            .await;
                        let n_cf = meta
                            .fetch_curseforge_icons_for_files(&missing_items, &cache_dir)
                            .await;
                        if n_mr + n_cf > 0 {
                            let insts_ui = insts_dir_c.clone();
                            let id_ui = inst_id.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w_ic.upgrade() {
                                    ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(
                                        scan_installed_assets_default(&insts_ui, &id_ui, "mods"),
                                    ))));
                                    ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(
                                        scan_installed_assets_default(&insts_ui, &id_ui, "resourcepacks"),
                                    ))));
                                    ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(
                                        scan_installed_assets_default(&insts_ui, &id_ui, "shaderpacks"),
                                    ))));
                                    ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(
                                        scan_installed_assets_default(&insts_ui, &id_ui, "datapacks"),
                                    ))));
                                }
                            });
                        }
                    }
                });
            }
        });
    }

    // 1c. Save Per-Instance Settings
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_save_instance_settings(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let mut cfg = config.lock().unwrap();
                let target_id = cfg.selected_instance_id.clone();
                let folder_rename_mode = cfg.folder_rename_mode;
                let instances_dir = cfg.resolve_instances_dir(&data_dir);
                let shared_mc_cfg_path = cfg.resolve_shared_mc_config_path(&data_dir);
                let mut rename_prompt: Option<(String, String, String)> = None;
                let mut renamed_log: Option<String> = None;

                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == target_id.as_ref())
                {
                    let old_name = inst.name.clone();
                    let old_id = inst.id.clone();
                    let name_val = ui.get_edit_inst_name().to_string();
                    if !name_val.trim().is_empty() {
                        inst.name = name_val.trim().to_string();
                    }
                    inst.group = ui.get_edit_inst_group().trim().to_string();
                    let chosen_lv = ui.get_edit_inst_loader_ver().trim().to_string();
                    if chosen_lv.starts_with("Нет сборок") {
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Instance] Cannot save: {}", chosen_lv),
                        );
                        return;
                    }
                    inst.mc_version = ui.get_edit_inst_mc().trim().to_string();
                    inst.loader = LoaderType::from_index(ui.get_edit_inst_loader_idx());
                    inst.loader_version = chosen_lv;
                    inst.icon_id = normalize_icon_id(ui.get_edit_inst_icon_id());
                    let of_v = ui.get_edit_inst_optifine_ver().trim().to_string();
                    inst.optifine_enabled = ui.get_edit_inst_optifine()
                        && inst.loader == LoaderType::Forge
                        && !of_v.starts_with("Нет сборок");
                    inst.optifine_version = if of_v.is_empty() || of_v.starts_with("Нет сборок") {
                        None
                    } else {
                        Some(of_v)
                    };
                    inst.notes = ui.get_edit_inst_notes().to_string();
                    inst.use_custom_loader = ui.get_edit_use_custom_loader();
                    inst.custom_loader_name = ui.get_edit_custom_loader_name().trim().to_string();
                    inst.custom_loader_path = ui.get_edit_custom_loader_path().trim().to_string();
                    inst.custom_loader_main_class = ui.get_edit_custom_loader_main_class().trim().to_string();
                    inst.ensure_default_components();
                    if let Some(mc_c) = inst.components.iter_mut().find(|c| c.kind == ComponentKind::Minecraft) {
                        mc_c.version = inst.mc_version.clone();
                    }
                    if let Some(ld_c) = inst.components.iter_mut().find(|c| c.kind == ComponentKind::Loader) {
                        ld_c.version = inst.loader_version.clone();
                    }
                    inst.enable_auto_join = ui.get_edit_enable_auto_join();
                    inst.quick_play_server = ui.get_edit_inst_quick_server().trim().to_string();
                    inst.quick_play_world = ui.get_edit_inst_quick_world().trim().to_string();

                    inst.override_account = ui.get_edit_override_account();
                    let ca = ui.get_edit_custom_account_id().trim().to_string();
                    inst.custom_account_id = if ca.is_empty() { None } else { Some(ca) };
                    inst.override_elyby = ui.get_edit_override_elyby();
                    inst.custom_elyby_skin_mode = ui.get_edit_custom_elyby_mode();
                    inst.custom_auth_backend = ui.get_edit_custom_auth_backend();
                    inst.custom_auth_version = ui.get_edit_custom_auth_version().to_string();
                    inst.override_discord = ui.get_edit_override_discord();
                    inst.custom_discord_rpc = ui.get_edit_custom_discord_rpc();
                    inst.override_datapacks = ui.get_edit_override_datapacks();
                    inst.custom_datapacks_path = ui.get_edit_custom_datapacks_path().to_string();
                    inst.override_playtime = ui.get_edit_override_playtime();
                    inst.custom_record_playtime = ui.get_edit_custom_record_playtime();

                    inst.override_java = ui.get_edit_override_java();
                    inst.custom_java_path = Some(ui.get_edit_custom_java().to_string());
                    inst.custom_skip_java_compat = ui.get_edit_custom_skip_java_compat();

                    inst.override_memory = ui.get_edit_override_memory();
                    if let Ok(min_m) = ui.get_edit_custom_min_mem_str().trim().parse::<u32>() {
                        inst.custom_min_memory_mb = Some(min_m.max(8));
                    }
                    if let Ok(max_m) = ui.get_edit_custom_max_mem_str().trim().parse::<u32>() {
                        inst.custom_max_memory_mb = Some(max_m.max(8));
                    }
                    if let Ok(pg) = ui.get_edit_custom_permgen_str().trim().parse::<u32>() {
                        inst.custom_permgen_mb = Some(pg.max(4));
                    }

                    inst.override_jvm_args = ui.get_edit_override_jvm();
                    inst.custom_jvm_args = Some(ui.get_edit_custom_jvm().to_string());

                    inst.override_window = ui.get_edit_override_window();
                    inst.use_shared_config = ui.get_edit_use_shared_config();
                    if inst.use_shared_config {
                        let inst_mc_dir = instances_dir.join(&inst.id).join(".minecraft");
                        let _ = launcher::ensure_shared_mc_config_link(&inst_mc_dir, &shared_mc_cfg_path);
                    }
                    if let Ok(w) = ui.get_edit_custom_width_str().trim().parse::<u32>() {
                        inst.custom_window_width = Some(w.max(640));
                    }
                    if let Ok(h) = ui.get_edit_custom_height_str().trim().parse::<u32>() {
                        inst.custom_window_height = Some(h.max(480));
                    }
                    inst.custom_start_maximized = ui.get_edit_custom_maximized();
                    inst.custom_quit_after_close = ui.get_edit_custom_quit_after_close();
                    inst.custom_copy_screenshots = ui.get_edit_custom_copy_screenshots();

                    inst.override_commands = ui.get_edit_override_commands();
                    inst.custom_pre_launch_cmd = Some(ui.get_edit_custom_pre_cmd().to_string());
                    inst.custom_wrapper_cmd = Some(ui.get_edit_custom_wrapper().to_string());
                    inst.custom_post_exit_cmd = Some(ui.get_edit_custom_post_cmd().to_string());

                    inst.override_env = ui.get_edit_override_env();
                    inst.custom_env_vars = Some(ui.get_edit_custom_env().to_string());

                    inst.override_linux_tweaks = ui.get_edit_override_linux();
                    inst.custom_legacy_online_fixes = ui.get_edit_custom_legacy_fixes();
                    inst.custom_use_system_glfw = ui.get_edit_custom_use_sys_glfw();
                    inst.custom_glfw_path = ui.get_edit_custom_glfw_path().to_string();
                    inst.custom_use_system_openal = ui.get_edit_custom_use_sys_openal();
                    inst.custom_openal_path = ui.get_edit_custom_openal_path().to_string();
                    inst.custom_use_discrete_gpu = ui.get_edit_custom_dgpu();
                    inst.custom_enable_gamemode = ui.get_edit_custom_gamemode();
                    inst.custom_enable_mangohud = ui.get_edit_custom_mangohud();
                    inst.custom_use_zink = ui.get_edit_custom_zink();

                    inst.override_console = ui.get_edit_override_console();
                    inst.custom_show_console_on_launch = ui.get_edit_custom_show_console_launch();
                    inst.custom_show_console_on_error = ui.get_edit_custom_show_console_error();
                    inst.custom_hide_console_on_exit = ui.get_edit_custom_hide_console_exit();
                    inst.custom_close_after_launch = ui.get_edit_custom_close_after_launch();

                    let saved_name = inst.name.clone();
                    let desired_dir = dir_name_from_string(&saved_name, &instances_dir, Some(&old_id));

                    // Exact FreesmLauncher / PrismLauncher folder rename behavior:
                    // 0 = Ask, 1 = Always rename, 2 = Never rename
                    if saved_name != old_name && desired_dir != old_id {
                        match folder_rename_mode {
                            1 => {
                                if let Ok(new_id) = rename_instance_folder(&instances_dir, &old_id, &saved_name) {
                                    inst.id = new_id.clone();
                                    ui.set_edit_inst_folder_name(new_id.clone().into());
                                    renamed_log = Some(format!(
                                        "[Instance] Folder renamed: {} -> {}",
                                        old_id, new_id
                                    ));
                                }
                            }
                            0 => {
                                rename_prompt = Some((old_id.clone(), desired_dir, saved_name.clone()));
                            }
                            _ => {}
                        }
                    }

                    let final_id = inst.id.clone();
                    write_instance_cfg(&instances_dir, inst);
                    cfg.selected_instance_id = Some(final_id);
                    save_config(&data_dir, &cfg);
                    sync_ui_from_config(&ui, &cfg);

                    if let Some((old_f, new_f, display_n)) = rename_prompt {
                        ui.set_rename_folder_old(old_f.into());
                        ui.set_rename_folder_new(new_f.into());
                        ui.set_rename_folder_inst_name(display_n.into());
                        ui.set_rename_folder_remember(false);
                        ui.set_show_rename_folder_modal(true);
                    }
                    if let Some(msg) = renamed_log {
                        append_log_to_ui(&ui_weak, &log_buf, msg);
                    }
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Instance] Settings for '{}' saved.", saved_name),
                    );
                }
            }
        });
    }

    // 1c-2. Confirm Rename Folder Modal & Manual Folder Sync (Freesm/Prism feature!)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_confirm_rename_folder(move |do_rename, remember_choice| {
            let mut cfg = config.lock().unwrap();
            if remember_choice {
                cfg.folder_rename_mode = if do_rename { 1 } else { 2 };
            }
            if do_rename {
                let instances_dir = cfg.resolve_instances_dir(&data_dir);
                let target_id = cfg.selected_instance_id.clone();
                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == target_id.as_ref())
                {
                    let old_id = inst.id.clone();
                    let name = inst.name.clone();
                    match rename_instance_folder(&instances_dir, &old_id, &name) {
                        Ok(new_id) => {
                            inst.id = new_id.clone();
                            write_instance_cfg(&instances_dir, inst);
                            cfg.selected_instance_id = Some(new_id.clone());
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_edit_inst_folder_name(new_id.clone().into());
                            }
                            append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!(
                                    "[Instance] Folder renamed: {} -> {}",
                                    old_id, new_id
                                ),
                            );
                        }
                        Err(e) => append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Instance] Failed to rename folder: {}", e),
                        ),
                    }
                }
            }
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_sync_instance_folder_name(move || {
            let mut cfg = config.lock().unwrap();
            let instances_dir = cfg.resolve_instances_dir(&data_dir);
            let target_id = cfg.selected_instance_id.clone();
            if let Some(inst) = cfg
                .instances
                .iter_mut()
                .find(|i| Some(&i.id) == target_id.as_ref())
            {
                let old_id = inst.id.clone();
                let new_name = if let Some(ui) = ui_weak.upgrade() {
                    let typed = ui.get_edit_inst_name().trim().to_string();
                    if !typed.is_empty() {
                        inst.name = typed.clone();
                        typed
                    } else {
                        inst.name.clone()
                    }
                } else {
                    inst.name.clone()
                };
                match rename_instance_folder(&instances_dir, &old_id, &new_name) {
                    Ok(new_id) => {
                        inst.id = new_id.clone();
                        write_instance_cfg(&instances_dir, inst);
                        cfg.selected_instance_id = Some(new_id.clone());
                        save_config(&data_dir, &cfg);
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_edit_inst_folder_name(new_id.clone().into());
                            sync_ui_from_config(&ui, &cfg);
                        }
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!(
                                "[Instance] Folder synchronized: {} -> {}",
                                old_id, new_id
                            ),
                        );
                    }
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Instance] Failed to rename folder: {}", e),
                    ),
                }
            }
        });
    }

    // 1d. Toggle / Delete Installed Mods, Subfolder Assets & Copy Screenshots
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_toggle_installed_mod(move |filename| {
            let cfg = config.lock().unwrap();
            let Some(sel_id) = cfg.selected_instance_id.as_ref() else {
                return;
            };
            let instances_dir = cfg.resolve_instances_dir(&data_dir);
            let mods_dir = instances_dir
                .join(sel_id)
                .join(".minecraft")
                .join("mods");
            let fname = filename.to_string();
            let old_path = mods_dir.join(&fname);
            let new_name = if let Some(stripped) = fname.strip_suffix(".disabled") {
                stripped.to_string()
            } else {
                format!("{}.disabled", fname)
            };
            let _ = std::fs::rename(&old_path, mods_dir.join(&new_name));
            if let Some(ui) = ui_weak.upgrade() {
                if ui.get_asset_sel_filename().as_str() == fname {
                    ui.set_asset_sel_filename(new_name.into());
                }
                let q = ui.get_asset_filter_query().to_string();
                let st = ui.get_asset_status_filter();
                let sort = ui.get_asset_sort_mode().to_string();
                let mods = scan_installed_assets(&instances_dir, sel_id, "mods", &q, st, &sort, None);
                apply_asset_list_to_ui(&ui, "mods", mods);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_delete_installed_mod(move |filename| {
            let cfg = config.lock().unwrap();
            let Some(sel_id) = cfg.selected_instance_id.as_ref() else {
                return;
            };
            let instances_dir = cfg.resolve_instances_dir(&data_dir);
            let mods_dir = instances_dir
                .join(sel_id)
                .join(".minecraft")
                .join("mods");
            let _ = std::fs::remove_file(mods_dir.join(filename.as_str()));
            if let Some(ui) = ui_weak.upgrade() {
                let q = ui.get_asset_filter_query().to_string();
                let st = ui.get_asset_status_filter();
                let sort = ui.get_asset_sort_mode().to_string();
                let mods = scan_installed_assets(&instances_dir, sel_id, "mods", &q, st, &sort, None);
                apply_asset_list_to_ui(&ui, "mods", mods);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_toggle_instance_asset(move |sub, name| {
            let cfg = config.lock().unwrap();
            let Some(sel_id) = cfg.selected_instance_id.as_ref() else {
                return;
            };
            let instances_dir = cfg.resolve_instances_dir(&data_dir);
            let dir = instances_dir
                .join(sel_id)
                .join(".minecraft")
                .join(sub.as_str());
            let fname = name.to_string();
            let new_name = if let Some(stripped) = fname.strip_suffix(".disabled") {
                stripped.to_string()
            } else {
                format!("{}.disabled", fname)
            };
            let _ = std::fs::rename(dir.join(&fname), dir.join(&new_name));
            if let Some(ui) = ui_weak.upgrade() {
                if matches!(sub.as_str(), "mods" | "resourcepacks" | "shaderpacks" | "datapacks") {
                    if ui.get_asset_sel_filename().as_str() == fname {
                        ui.set_asset_sel_filename(new_name.into());
                    }
                    let q = ui.get_asset_filter_query().to_string();
                    let st = ui.get_asset_status_filter();
                    let sort = ui.get_asset_sort_mode().to_string();
                    let list = scan_installed_assets(&instances_dir, sel_id, sub.as_str(), &q, st, &sort, None);
                    apply_asset_list_to_ui(&ui, sub.as_str(), list);
                } else {
                    load_instance_into_editor(&ui, &cfg, &data_dir);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_delete_instance_asset(move |sub, name| {
            let cfg = config.lock().unwrap();
            let Some(sel_id) = cfg.selected_instance_id.as_ref() else {
                return;
            };
            let instances_dir = cfg.resolve_instances_dir(&data_dir);
            let target = instances_dir
                .join(sel_id)
                .join(".minecraft")
                .join(sub.as_str())
                .join(name.as_str());
            if target.is_dir() {
                let _ = std::fs::remove_dir_all(&target);
            } else {
                let _ = std::fs::remove_file(&target);
            }
            if let Some(ui) = ui_weak.upgrade() {
                if matches!(sub.as_str(), "mods" | "resourcepacks" | "shaderpacks" | "datapacks") {
                    let q = ui.get_asset_filter_query().to_string();
                    let st = ui.get_asset_status_filter();
                    let sort = ui.get_asset_sort_mode().to_string();
                    let list = scan_installed_assets(&instances_dir, sel_id, sub.as_str(), &q, st, &sort, None);
                    apply_asset_list_to_ui(&ui, sub.as_str(), list);
                } else {
                    load_instance_into_editor(&ui, &cfg, &data_dir);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_copy_screenshot_to_clipboard(move |name| {
            let cfg = config.lock().unwrap();
            let Some(sel_id) = cfg.selected_instance_id.as_ref() else {
                return;
            };
            let path = cfg
                .resolve_instances_dir(&data_dir)
                .join(sel_id)
                .join(".minecraft")
                .join("screenshots")
                .join(name.as_str());
            match copy_png_to_clipboard(&path) {
                Ok(()) => append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Screenshot] Copied to clipboard: {}", name),
                ),
                Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Screenshot] {}", e)),
            }
        });
    }

    // 1e. Deep Duplicate Instance & Export Instance (.mrpack)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_duplicate_selected_instance(move || {
            let mut cfg = config.lock().unwrap();
            let Some(orig) = cfg
                .instances
                .iter()
                .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                .cloned()
            else {
                return;
            };
            let mut copy = orig.clone();
            copy.name = format!("{} (Копия)", orig.name);
            let instances_dir = cfg.resolve_instances_dir(&data_dir);
            let _ = std::fs::create_dir_all(&instances_dir);
            copy.id = dir_name_from_string(&copy.name, &instances_dir, None);
            write_instance_cfg(&instances_dir, &copy);
            let cname = copy.name.clone();
            let new_id = copy.id.clone();
            let old_id = orig.id.clone();
            cfg.selected_instance_id = Some(new_id.clone());
            cfg.instances.push(copy);
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg);
            }
            let src = instances_dir.join(&old_id).join(".minecraft");
            let dst = instances_dir.join(&new_id).join(".minecraft");
            let ui_weak_c = ui_weak.clone();
            let log_buf_c = log_buf.clone();
            rt.spawn_blocking(move || {
                if src.is_dir() {
                    let _ = copy_dir_recursive(&src, &dst);
                }
                append_log_to_ui(
                    &ui_weak_c,
                    &log_buf_c,
                    format!("[Instances] Full copy of '{}' created.", cname),
                );
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_export_selected_instance(move |fmt_str| {
            let (inst_opt, instances_dir, exports_dir) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .cloned();
                (
                    inst,
                    cfg.resolve_instances_dir(&data_dir),
                    cfg.resolve_exports_dir(&data_dir),
                )
            };
            let Some(inst) = inst_opt else { return };
            let fmt = ExportFormat::from_str_tag(fmt_str.as_str());
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Export] Packaging '{}' as {}...", inst.name, fmt.label()),
            );
            rt.spawn_blocking(move || {
                match export_instance_archive(&instances_dir, &exports_dir, &inst, fmt) {
                    Ok(path) => {
                        if let Some(parent) = path.parent() {
                            let _ = open::that(parent);
                        }
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Export • {}] Done: {}", fmt.label(), path.display()),
                        );
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Export Error] {:#}", e)),
                }
            });
        });
    }

    // 2. Refresh Versions
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        ui.on_refresh_optifine_versions(move |mc_ver| {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let mcv = mc_ver.to_string();
            rt.spawn(async move {
                let list: Vec<String> = meta
                    .fetch_optifine_versions(&mcv)
                    .await
                    .map(|v| v.into_iter().map(|e| e.full_version()).collect())
                    .unwrap_or_default();
                let display_val = list
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "Нет сборок OptiFine для этой версии".to_string());
                let is_empty = list.is_empty();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        let shared: Vec<SharedString> =
                            list.into_iter().map(SharedString::from).collect();
                        ui.set_available_optifine_versions(ModelRc::from(Rc::new(VecModel::from(
                            shared,
                        ))));
                        ui.set_new_inst_optifine_version(display_val.clone().into());
                        let cur_edit = ui.get_edit_inst_optifine_ver().to_string();
                        if cur_edit.is_empty() || is_empty || cur_edit.starts_with("Нет сборок") {
                            ui.set_edit_inst_optifine_ver(display_val.into());
                        }
                    }
                });
            });
        });
    }

    // 2f. Prism-style Instance Components Manager (Toggle, Move, Remove, Edit, Revert, Actions)
    {
        fn mutate_selected_components<F: FnOnce(&mut Instance, &PathBuf)>(
            ui_weak: &slint::Weak<MainWindow>,
            config: &Arc<Mutex<LauncherConfig>>,
            data_dir: &PathBuf,
            f: F,
        ) {
                let mut cfg = config.lock().unwrap();
                let target_id = cfg.selected_instance_id.clone();
                let instances_dir = cfg.resolve_instances_dir(data_dir);
                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == target_id.as_ref())
                {
                    inst.ensure_default_components();
                    f(inst, &instances_dir);
                    write_instance_cfg(&instances_dir, inst);
                    save_config(data_dir, &cfg);
                    if let Some(ui) = ui_weak.upgrade() {
                        sync_ui_from_config(&ui, &cfg);
                    }
                }
            }

        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_component_toggle(move |idx| {
                mutate_selected_components(
                    &ui_weak,
                    &config,
                    &data_dir,
                    |inst, _| {
                        if let Some(c) = inst.components.get_mut(idx as usize) {
                            c.enabled = !c.enabled;
                        }
                    });
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_component_move(move |idx, delta| {
                let mut new_idx = idx;
                mutate_selected_components(
                    &ui_weak,
                    &config,
                    &data_dir,
                    |inst, _| {
                        let i = idx as isize;
                        let target = i + delta as isize;
                        if i >= 0
                            && target >= 0
                            && (i as usize) < inst.components.len()
                            && (target as usize) < inst.components.len()
                        {
                            inst.components.swap(i as usize, target as usize);
                            new_idx = target as i32;
                        }
                    });
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_edit_selected_component_idx(new_idx);
                }
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_component_remove(move |idx| {
                mutate_selected_components(
                    &ui_weak,
                    &config,
                    &data_dir,
                    |inst, _| {
                        if (idx as usize) < inst.components.len() {
                            inst.components.remove(idx as usize);
                        }
                    });
                if let Some(ui) = ui_weak.upgrade() {
                    let len = ui.get_edit_components().row_count() as i32;
                    if idx >= len && len > 0 {
                        ui.set_edit_selected_component_idx(len - 1);
                    }
                }
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_component_save_edit(move |idx, name, version, file_path, extra_args| {
                mutate_selected_components(
                    &ui_weak,
                    &config,
                    &data_dir,
                    |inst, _| {
                        if let Some(c) = inst.components.get_mut(idx as usize) {
                            let clean_name = name.trim().to_string();
                            if !clean_name.is_empty() {
                                c.name = clean_name;
                            }
                            c.version = version.trim().to_string();
                            c.file_path = file_path.trim().to_string();
                            c.extra_args = extra_args.trim().to_string();
                            c.customized = true;
                            if c.kind == ComponentKind::Minecraft && !c.version.is_empty() {
                                inst.mc_version = c.version.clone();
                            } else if c.kind == ComponentKind::Loader && !c.version.is_empty() {
                                inst.loader_version = c.version.clone();
                            }
                        }
                    });
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_component_open_json(move |idx| {
                let mut open_path: Option<PathBuf> = None;
                mutate_selected_components(
                    &ui_weak,
                    &config,
                    &data_dir,
                    |inst, instances_dir| {
                        let inst_id = inst.id.clone();
                        if let Some(c) = inst.components.get_mut(idx as usize) {
                            let patches_dir = instances_dir.join(&inst_id).join("patches");
                            let _ = std::fs::create_dir_all(&patches_dir);
                            let safe_uid: String = c
                                .uid
                                .chars()
                                .map(|ch| if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' { ch } else { '_' })
                                .collect();
                            let p = if !c.file_path.trim().is_empty()
                                && c.file_path.trim().to_ascii_lowercase().ends_with(".json")
                            {
                                PathBuf::from(c.file_path.trim())
                            } else {
                                patches_dir.join(format!("{}.json", safe_uid))
                            };
                            if !p.exists() {
                                let template = serde_json::json!({
                                    "formatVersion": 1,
                                    "uid": c.uid,
                                    "name": c.name,
                                    "version": c.version,
                                    "libraries": []
                                });
                                let _ = std::fs::write(
                                    &p,
                                    serde_json::to_string_pretty(&template).unwrap_or_default(),
                                );
                            }
                            c.file_path = p.to_string_lossy().to_string();
                            c.customized = true;
                            open_path = Some(p);
                        }
                    });
                if let Some(p) = open_path {
                    let _ = open::that(p);
                }
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            ui.on_component_revert(move |idx| {
                mutate_selected_components(
                    &ui_weak,
                    &config,
                    &data_dir,
                    |inst, _| {
                        if let Some(c) = inst.components.get_mut(idx as usize) {
                            c.customized = false;
                            if matches!(
                                c.kind,
                                ComponentKind::Lwjgl
                                    | ComponentKind::Minecraft
                                    | ComponentKind::Mappings
                                    | ComponentKind::Loader
                            ) {
                                c.file_path.clear();
                                c.extra_args.clear();
                            }
                            if c.kind == ComponentKind::Lwjgl {
                                c.version = "auto".to_string();
                            } else if c.kind == ComponentKind::Minecraft {
                                c.version = inst.mc_version.clone();
                            } else if c.kind == ComponentKind::Loader {
                                c.version = inst.loader_version.clone();
                            }
                        }
                    });
            });
        }
        {
            let ui_weak = ui.as_weak();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let rt = rt.clone();
            ui.on_component_action(move |action| {
                let act = action.to_string();
                if act == "open_mc" || act == "open_libs" {
                    let cfg = config.lock().unwrap();
                    if act == "open_libs" {
                        let libs = cfg.resolve_libraries_dir(&data_dir);
                        let _ = std::fs::create_dir_all(&libs);
                        let _ = open::that(libs);
                    } else if let Some(id) = &cfg.selected_instance_id {
                        let mc = cfg.resolve_instances_dir(&data_dir).join(id).join(".minecraft");
                        let _ = std::fs::create_dir_all(&mc);
                        let _ = open::that(mc);
                    }
                    return;
                }
                if act == "empty" {
                    let mut cfg = config.lock().unwrap();
                    let target_id = cfg.selected_instance_id.clone();
                    let instances_dir = cfg.resolve_instances_dir(&data_dir);
                    if let Some(inst) = cfg
                        .instances
                        .iter_mut()
                        .find(|i| Some(&i.id) == target_id.as_ref())
                    {
                        inst.ensure_default_components();
                        let n = inst.components.len() + 1;
                        let uid = format!("custom.patch.{}", n);
                        let patches_dir = instances_dir.join(&inst.id).join("patches");
                        let _ = std::fs::create_dir_all(&patches_dir);
                        let p = patches_dir.join(format!("{}.json", uid));
                        let template = serde_json::json!({
                            "formatVersion": 1,
                            "uid": uid,
                            "name": format!("Custom Component {}", n),
                            "version": "1.0.0",
                            "libraries": []
                        });
                        let _ = std::fs::write(
                            &p,
                            serde_json::to_string_pretty(&template).unwrap_or_default(),
                        );
                        inst.components.push(InstanceComponent {
                            uid,
                            name: format!("Custom Component {}", n),
                            version: "1.0.0".to_string(),
                            kind: ComponentKind::CustomPatch,
                            enabled: true,
                            file_path: p.to_string_lossy().to_string(),
                            extra_args: String::new(),
                            customized: true,
                        });
                        write_instance_cfg(&instances_dir, inst);
                        let new_idx = (inst.components.len() as i32) - 1;
                        save_config(&data_dir, &cfg);
                        if let Some(ui) = ui_weak.upgrade() {
                            sync_ui_from_config(&ui, &cfg);
                            ui.set_edit_selected_component_idx(new_idx);
                        }
                    }
                    return;
                }

                let ui_w = ui_weak.clone();
                let cfg_arc = config.clone();
                let dd = data_dir.clone();
                rt.spawn_blocking(move || {
                    let title = match act.as_str() {
                        "jarmod" => "Выберите .jar / .zip для добавления в Minecraft.jar",
                        "replace_jar" => "Выберите заменяющий Minecraft.jar",
                        "agent" => "Выберите Java Agent (.jar)",
                        _ => "Импорт компонента (.json)",
                    };
                    if let Some(chosen) = pick_native_file(title, false) {
                        let w = ui_w.clone();
                        let cfg_a = cfg_arc.clone();
                        let d_dir = dd.clone();
                        let act_c = act.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            let mut cfg = cfg_a.lock().unwrap();
                            let target_id = cfg.selected_instance_id.clone();
                            let instances_dir = cfg.resolve_instances_dir(&d_dir);
                            if let Some(inst) = cfg
                                .instances
                                .iter_mut()
                                .find(|i| Some(&i.id) == target_id.as_ref())
                            {
                                inst.ensure_default_components();
                                let fname = std::path::Path::new(&chosen)
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("component")
                                    .to_string();
                                let n = inst.components.len() + 1;
                                let (kind, uid, name, ver) = match act_c.as_str() {
                                    "jarmod" => (
                                        ComponentKind::JarMod,
                                        format!("custom.jarmod.{}", n),
                                        format!("JarMod: {}", fname),
                                        "jar".to_string(),
                                    ),
                                    "replace_jar" => {
                                        inst.components.retain(|c| c.kind != ComponentKind::ReplaceJar);
                                        (
                                            ComponentKind::ReplaceJar,
                                            "custom.replace.minecraft".to_string(),
                                            format!("Custom Minecraft.jar ({})", fname),
                                            inst.mc_version.clone(),
                                        )
                                    }
                                    "agent" => (
                                        ComponentKind::JavaAgent,
                                        format!("custom.agent.{}", n),
                                        format!("Java Agent: {}", fname),
                                        "agent".to_string(),
                                    ),
                                    _ => (
                                        ComponentKind::CustomPatch,
                                        format!("custom.import.{}", n),
                                        fname.trim_end_matches(".json").to_string(),
                                        "1.0".to_string(),
                                    ),
                                };
                                inst.components.push(InstanceComponent {
                                    uid,
                                    name,
                                    version: ver,
                                    kind,
                                    enabled: true,
                                    file_path: chosen,
                                    extra_args: String::new(),
                                    customized: true,
                                });
                                write_instance_cfg(&instances_dir, inst);
                                let new_idx = (inst.components.len() as i32) - 1;
                                save_config(&d_dir, &cfg);
                                if let Some(ui) = w.upgrade() {
                                    sync_ui_from_config(&ui, &cfg);
                                    ui.set_edit_selected_component_idx(new_idx);
                                }
                            }
                        });
                    }
                });
            });
        }
    }

    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        ui.on_refresh_versions(move |loader_idx, mc_ver, include_snapshots| {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let loader = LoaderType::from_index(loader_idx);
            let mc_ver_str = mc_ver.to_string();

            rt.spawn(async move {
                let mc_list = if loader == LoaderType::Horizon {
                    meta.fetch_horizon_mc_versions().await
                } else if loader == LoaderType::LabyMod {
                    match meta.fetch_labymod_manifest().await {
                        Ok(m) => m
                            .minecraft_versions
                            .into_iter()
                            .map(|v| v.version)
                            .collect::<Vec<_>>(),
                        Err(_) => vec!["1.21.4".to_string(), "1.21.1".to_string()],
                    }
                } else {
                    meta.fetch_minecraft_versions(include_snapshots)
                        .await
                        .unwrap_or_else(|_| vec!["1.21.4".to_string(), "1.21.1".to_string()])
                };

                let chosen_mc = if !mc_ver_str.is_empty() && mc_list.contains(&mc_ver_str) {
                    mc_ver_str.clone()
                } else {
                    mc_list
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "1.21.4".to_string())
                };

                let loader_vers = meta
                    .fetch_loader_versions(&loader, &chosen_mc)
                    .await
                    .unwrap_or_default();
                let latest_loader_ver = loader_vers
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("Нет сборок {} для этой версии", loader.as_str()));

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        let mc_shared: Vec<SharedString> =
                            mc_list.into_iter().map(SharedString::from).collect();
                        ui.set_available_mc_versions(ModelRc::from(Rc::new(VecModel::from(
                            mc_shared,
                        ))));
                        ui.set_new_inst_mc_version(chosen_mc.into());

                        let loader_shared: Vec<SharedString> =
                            loader_vers.into_iter().map(SharedString::from).collect();
                        ui.set_available_loader_versions(ModelRc::from(Rc::new(VecModel::from(
                            loader_shared,
                        ))));
                        ui.set_new_inst_loader_version(latest_loader_ver.into());
                    }
                });
            });
        });
    }



    // 2b. Refresh Versions for Edit Instance Dropdowns
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        ui.on_refresh_edit_versions(move |loader_idx, mc_ver, include_snapshots| {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let loader = LoaderType::from_index(loader_idx);
            let mc_ver_str = mc_ver.to_string();

            rt.spawn(async move {
                let mc_list = if loader == LoaderType::Horizon {
                    meta.fetch_horizon_mc_versions().await
                } else if loader == LoaderType::LabyMod {
                    match meta.fetch_labymod_manifest().await {
                        Ok(m) => m
                            .minecraft_versions
                            .into_iter()
                            .map(|v| v.version)
                            .collect::<Vec<_>>(),
                        Err(_) => vec!["1.21.4".to_string(), "1.21.1".to_string()],
                    }
                } else {
                    meta.fetch_minecraft_versions(include_snapshots)
                        .await
                        .unwrap_or_else(|_| vec!["1.21.4".to_string(), "1.21.1".to_string()])
                };

                let chosen_mc = if !mc_ver_str.is_empty() {
                    mc_ver_str.clone()
                } else {
                    mc_list
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "1.21.4".to_string())
                };

                let loader_vers = meta
                    .fetch_loader_versions(&loader, &chosen_mc)
                    .await
                    .unwrap_or_default();
                let latest_loader_ver = loader_vers
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("Нет сборок {} для этой версии", loader.as_str()));

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak.upgrade() {
                        let mc_shared: Vec<SharedString> =
                            mc_list.into_iter().map(SharedString::from).collect();
                        ui.set_available_mc_versions(ModelRc::from(Rc::new(VecModel::from(
                            mc_shared,
                        ))));
                        if ui.get_edit_inst_mc().is_empty() {
                            ui.set_edit_inst_mc(chosen_mc.into());
                        }

                        let current_lv = ui.get_edit_inst_loader_ver().to_string();
                        let needs_lv_update = loader_vers.is_empty()
                            || current_lv.is_empty()
                            || !loader_vers.contains(&current_lv);
                        let loader_shared: Vec<SharedString> =
                            loader_vers.into_iter().map(SharedString::from).collect();
                        ui.set_available_loader_versions(ModelRc::from(Rc::new(VecModel::from(
                            loader_shared,
                        ))));
                        if needs_lv_update {
                            ui.set_edit_inst_loader_ver(latest_loader_ver.into());
                        }
                    }
                });
            });
        });
    }



    // 3. Create Custom Instance (and immediately download & prepare its files with progress modal!)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        ui.on_create_instance(
            move |name, group, mc_ver, loader_idx, loader_ver, include_optifine, optifine_ver| {
                let loader = LoaderType::from_index(loader_idx);
                if loader_ver.trim().is_empty() || loader_ver.starts_with("Нет сборок") {
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!(
                            "[Instances] No {} builds for Minecraft {}",
                            loader.as_str(),
                            mc_ver
                        ),
                    );
                    return;
                }
                let (chosen_icon_id, chosen_custom_icon, use_shared_cfg) = ui_weak
                    .upgrade()
                    .map(|u| {
                        (
                            normalize_icon_id(u.get_new_inst_icon_id()),
                            u.get_new_inst_custom_icon_path().to_string(),
                            u.get_new_inst_use_shared_config(),
                        )
                    })
                    .unwrap_or_else(|| (random_icon_id(), String::new(), false));
                let (cfg_snapshot, inst_snapshot, clean_name_dl, mc_ver_dl, loader_label) = {
                    let mut cfg = config.lock().unwrap();
                    let clean_name = if name.trim().is_empty() {
                        format!("{} {}", loader.as_str(), mc_ver)
                    } else {
                        name.trim().to_string()
                    };
                    let clean_group = group.trim().to_string();
                    let instances_dir = cfg.resolve_instances_dir(&data_dir);
                    let _ = std::fs::create_dir_all(&instances_dir);
                    let id = dir_name_from_string(&clean_name, &instances_dir, None);
                    let _ = std::fs::create_dir_all(instances_dir.join(&id).join(".minecraft"));
                    let of_v = optifine_ver.trim().to_string();
                    let of_enabled = include_optifine
                        && loader == LoaderType::Forge
                        && !of_v.is_empty()
                        && !of_v.starts_with("Нет");
                    let mut inst = Instance::new_default(
                        id.clone(),
                        clean_name.clone(),
                        clean_group,
                        mc_ver.to_string(),
                        loader.clone(),
                        loader_ver.to_string(),
                        of_enabled,
                        if of_enabled { Some(of_v) } else { None },
                        "Готов",
                    );
                    inst.icon_id = chosen_icon_id;
                    inst.custom_icon_path = chosen_custom_icon;
                    inst.use_shared_config = use_shared_cfg;
                    inst.status_state = "incomplete".to_string();
                    if inst.use_shared_config {
                        let shared_path = cfg.resolve_shared_mc_config_path(&data_dir);
                        let inst_mc_dir = instances_dir.join(&inst.id).join(".minecraft");
                        let _ = launcher::ensure_shared_mc_config_link(&inst_mc_dir, &shared_path);
                    }
                    write_instance_cfg(&instances_dir, &inst);
                    let inst_clone = inst.clone();
                    cfg.instances.push(inst);
                    cfg.selected_instance_id = Some(id);
                    save_config(&data_dir, &cfg);
                    if let Some(ui) = ui_weak.upgrade() {
                        let next_ic = random_icon_id();
                        ui.set_new_inst_icon_id(next_ic);
                        ui.set_new_inst_custom_icon_path("".into());
                        ui.set_new_inst_icon_image(instance_icon_image(next_ic));
                        sync_ui_from_config(&ui, &cfg);
                        ui.set_download_modal_title("Загрузка сборки".into());
                        ui.set_download_modal_subtitle(
                            format!("{} • {} {}", clean_name, loader.as_str(), mc_ver).into(),
                        );
                        ui.set_download_modal_status(
                            "Подготовка и скачивание файлов Minecraft...".into(),
                        );
                        ui.set_download_modal_progress(0.03);
                        ui.set_download_modal_done(false);
                        ui.set_download_modal_error(false);
                        ui.set_show_download_modal(true);
                        ui.set_is_busy(true);
                        ui.set_launch_progress(0.03);
                        ui.set_status_is_error(false);
                        ui.set_status_text(
                            format!("Загрузка сборки «{}»...", clean_name).into(),
                        );
                    }
                    (
                        cfg.clone(),
                        inst_clone,
                        clean_name,
                        mc_ver.to_string(),
                        loader.as_str().to_string(),
                    )
                };
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!(
                        "[Instances] Created instance '{}' ({} | {}) — starting initial download...",
                        clean_name_dl, mc_ver_dl, loader_label
                    ),
                );

                let ui_weak_dl = ui_weak.clone();
                let log_buf_dl = log_buf.clone();
                let data_dir_dl = data_dir.clone();
                let config_dl = config.clone();
                let inst_id_dl = inst_snapshot.id.clone();
                let meta_dl = meta_holder.lock().unwrap().clone();
                rt.spawn(async move {
                    let w_log = ui_weak_dl.clone();
                    let lb_log = log_buf_dl.clone();
                    let w_prog = ui_weak_dl.clone();
                    let res = launcher::prepare_instance(
                        meta_dl,
                        cfg_snapshot,
                        inst_snapshot,
                        data_dir_dl.clone(),
                        move |line| {
                            append_log_to_ui(&w_log, &lb_log, line);
                        },
                        move |p, msg| {
                            let w = w_prog.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_download_modal_progress(p);
                                    ui.set_download_modal_status(msg.clone().into());
                                    ui.set_launch_progress(p);
                                    ui.set_status_text(msg.into());
                                }
                            });
                        },
                    )
                    .await;

                    match res {
                        Ok(()) => {
                            let cfg_clone = {
                                let mut cfg = config_dl.lock().unwrap();
                                if let Some(slot) =
                                    cfg.instances.iter_mut().find(|i| i.id == inst_id_dl)
                                {
                                    slot.status_state = "ready".to_string();
                                }
                                save_config(&data_dir_dl, &cfg);
                                cfg.clone()
                            };
                            let w = ui_weak_dl.clone();
                            let done_name = clean_name_dl.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    sync_ui_from_config(&ui, &cfg_clone);
                                    ui.set_download_modal_progress(1.0);
                                    ui.set_download_modal_done(true);
                                    ui.set_download_modal_error(false);
                                    ui.set_download_modal_status(
                                        format!(
                                            "Сборка «{}» полностью загружена и готова к запуску!",
                                            done_name
                                        )
                                        .into(),
                                    );
                                    ui.set_is_busy(false);
                                    ui.set_launch_progress(0.0);
                                    ui.set_status_is_error(false);
                                    ui.set_status_text(
                                        format!("Сборка «{}» готова к запуску", done_name).into(),
                                    );
                                }
                            });
                        }
                        Err(e) => {
                            let err_msg = format!("Ошибка загрузки сборки: {}", e);
                            append_log_to_ui(
                                &ui_weak_dl,
                                &log_buf_dl,
                                format!("[Instance] Failed to download instance: {}", e),
                            );
                            let w = ui_weak_dl.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_download_modal_error(true);
                                    ui.set_download_modal_done(false);
                                    ui.set_download_modal_status(err_msg.clone().into());
                                    ui.set_is_busy(false);
                                    ui.set_launch_progress(0.0);
                                    ui.set_status_is_error(true);
                                    ui.set_status_text(err_msg.into());
                                }
                            });
                        }
                    }
                });
            },
        );
    }

    // 3b-0. Dynamic Catalog Filters (Prism / FreesmLauncher per-provider & per-kind)
    {
        let ui_weak = ui.as_weak();
        ui.on_sync_catalog_filters(move |kind, provider_idx| {
            if let Some(ui) = ui_weak.upgrade() {
                apply_catalog_filter_preset(&ui, kind.as_str(), provider_idx);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_catalog_loader(move |idx| {
            if let Some(ui) = ui_weak.upgrade() {
                let model = ui.get_catalog_loader_chips();
                if let Some(mut chip) = model.row_data(idx as usize) {
                    chip.selected = !chip.selected;
                    model.set_row_data(idx as usize, chip);
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_catalog_category(move |ridx, cidx| {
            if let Some(ui) = ui_weak.upgrade() {
                let rmodel = ui.get_catalog_category_rows();
                if let Some(row) = rmodel.row_data(ridx as usize) {
                    if let Some(mut chip) = row.chips.row_data(cidx as usize) {
                        chip.selected = !chip.selected;
                        row.chips.set_row_data(cidx as usize, chip);
                    }
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_reset_catalog_filters(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let sort_opts = ui.get_catalog_sort_options();
                let first_sort = sort_opts.row_data(0).unwrap_or_else(|| "Релевантность".into());
                ui.set_catalog_filter_sort(first_sort);
                ui.set_catalog_filter_mc("Все".into());
                ui.set_catalog_filter_open_source(false);
                ui.set_catalog_flt_client(false);
                ui.set_catalog_flt_server(false);
                let lmodel = ui.get_catalog_loader_chips();
                for i in 0..lmodel.row_count() {
                    if let Some(mut chip) = lmodel.row_data(i) {
                        if chip.selected {
                            chip.selected = false;
                            lmodel.set_row_data(i, chip);
                        }
                    }
                }
                let rmodel = ui.get_catalog_category_rows();
                for r in 0..rmodel.row_count() {
                    if let Some(row) = rmodel.row_data(r) {
                        for c in 0..row.chips.row_count() {
                            if let Some(mut chip) = row.chips.row_data(c) {
                                if chip.selected {
                                    chip.selected = false;
                                    row.chips.set_row_data(c, chip);
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    // 3b. Search External Modpacks (with live debounce + async icon hydration)
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        let search_gen = Arc::new(AtomicU64::new(0));

        ui.on_search_modpacks(move |provider_idx, query| {
            let my_gen = search_gen.fetch_add(1, Ordering::Relaxed) + 1;
            let gen_ref = search_gen.clone();
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let provider = ExternalProvider::from_index(provider_idx);
            let q = query.to_string();
            let filter = ui_weak
                .upgrade()
                .map(|u| read_catalog_filter_from_ui(&u))
                .unwrap_or_default();
            let cache_dir = config
                .lock()
                .unwrap()
                .resolve_icons_dir(&data_dir)
                .join("catalog_cache");
            let rt_icons = rt.clone();

            rt.spawn(async move {
                if !q.trim().is_empty() {
                    tokio::time::sleep(std::time::Duration::from_millis(260)).await;
                }
                if gen_ref.load(Ordering::Relaxed) != my_gen {
                    return;
                }
                let res = match provider {
                    ExternalProvider::Modrinth => {
                        meta.search_modrinth_filtered(&q, "modpack", &filter).await
                    }
                    ExternalProvider::CurseForge => {
                        let cid: u32 = AssetKind::Modpack.curseforge_class_id().parse().unwrap_or(4471);
                        meta.search_curseforge_filtered(&q, cid, &filter).await
                    }
                    _ => {
                        meta.search_external_asset(provider, AssetKind::Modpack, &q, None, None)
                            .await
                    }
                };
                match res {
                    Ok(items) => {
                        if gen_ref.load(Ordering::Relaxed) != my_gen {
                            return;
                        }
                        let icon_urls: Vec<(usize, String)> = items
                            .iter()
                            .enumerate()
                            .filter(|(_, it)| !it.icon_url.is_empty())
                            .map(|(i, it)| (i, it.icon_url.clone()))
                            .collect();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let ui_hits: Vec<UiModHit> = items
                                    .into_iter()
                                    .map(|item| UiModHit {
                                        project_id: item.id.into(),
                                        provider: item.provider.into(),
                                        title: item.title.into(),
                                        author: item.author.into(),
                                        description: item.description.into(),
                                        downloads: item.downloads.into(),
                                        mc_version: item.mc_version.into(),
                                        loader: item.loader.into(),
                                        icon: slint::Image::default(),
                                    })
                                    .collect();
                                ui.set_modpack_search_results(ModelRc::from(Rc::new(
                                    VecModel::from(ui_hits),
                                )));
                            }
                        });

                        let sem = Arc::new(tokio::sync::Semaphore::new(6));
                        for (idx, url) in icon_urls {
                            if gen_ref.load(Ordering::Relaxed) != my_gen {
                                break;
                            }
                            let sem_p = sem.clone();
                            let meta_p = meta.clone();
                            let cd = cache_dir.clone();
                            let gen_p = gen_ref.clone();
                            let w_p = ui_weak.clone();
                            rt_icons.spawn(async move {
                                let Ok(_permit) = sem_p.acquire().await else { return; };
                                if gen_p.load(Ordering::Relaxed) != my_gen {
                                    return;
                                }
                                if let Some(path) = meta_p.download_cached_icon(&url, &cd).await {
                                    if gen_p.load(Ordering::Relaxed) != my_gen {
                                        return;
                                    }
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if gen_p.load(Ordering::Relaxed) != my_gen {
                                            return;
                                        }
                                        if let Some(ui) = w_p.upgrade() {
                                            if let Ok(img) = slint::Image::load_from_path(&path) {
                                                let model = ui.get_modpack_search_results();
                                                if let Some(mut row) = model.row_data(idx) {
                                                    row.icon = img;
                                                    model.set_row_data(idx, row);
                                                }
                                            }
                                        }
                                    });
                                }
                            });
                        }
                    }
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Modpacks • {}] Error: {}", provider.as_str(), e),
                    ),
                }
            });
        });
    }

    // 3c. Install External Modpack
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();

        ui.on_install_external_modpack(move |provider_idx, pack_id, title, mc_ver, group| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let provider = ExternalProvider::from_index(provider_idx);
            let pid = pack_id.to_string();
            let title_str = title.to_string();
            let mc_str = mc_ver.to_string();
            let grp_str = group.trim().to_string();

            if let Some(ui) = ui_weak.upgrade() {
                open_modpack_download_modal(&ui, &title_str, provider.as_str());
            }

            let (instances_dir, icons_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.resolve_instances_dir(&data_dir),
                    cfg.resolve_icons_dir(&data_dir),
                )
            };
            let ui_weak_log = ui_weak.clone();
            let log_buf_cb = log_buf.clone();
            rt.spawn(async move {
                match meta
                    .install_external_modpack(
                        provider,
                        &pid,
                        &title_str,
                        &mc_str,
                        &grp_str,
                        &instances_dir,
                        move |msg| {
                            append_log_to_ui(&ui_weak_log, &log_buf_cb, msg);
                        },
                    )
                    .await
                {
                    Ok(inst) => {
                        finalize_modpack_instance_and_prepare(
                            ui_weak,
                            config,
                            data_dir,
                            meta,
                            log_buf,
                            inst,
                            provider,
                            pid,
                            instances_dir,
                            icons_dir,
                        )
                        .await;
                    }
                    Err(e) => {
                        let err_msg = format!("Ошибка загрузки сборки: {}", e);
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_download_modal_error(true);
                                ui.set_download_modal_done(false);
                                ui.set_download_modal_status(err_msg.clone().into());
                                ui.set_is_busy(false);
                                ui.set_launch_progress(0.0);
                                ui.set_status_is_error(true);
                                ui.set_status_text(err_msg.into());
                            }
                        });
                        append_log_to_ui(&ui_weak, &log_buf, format!("[Modpack Error] {:#}", e));
                    }
                }
            });
        });
    }

    // 3d. Import Modpack Archive & Migrate from Prism/Freesm/MultiMC/PineconeMC
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();

        ui.on_import_modpack_archive(move |path_or_url, name, group| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let src = path_or_url.to_string();
            let name_str = name.to_string();
            let grp_str = group.to_string();

            let instances_dir = config.lock().unwrap().resolve_instances_dir(&data_dir);
            let ui_weak_log = ui_weak.clone();
            let log_buf_cb = log_buf.clone();
            rt.spawn(async move {
                match meta
                    .import_modpack_from_path_or_url(
                        &src,
                        &name_str,
                        &grp_str,
                        &instances_dir,
                        move |msg| {
                            append_log_to_ui(&ui_weak_log, &log_buf_cb, msg);
                        },
                    )
                    .await
                {
                    Ok(inst) => {
                        let iname = inst.name.clone();
                        {
                            let mut cfg = config.lock().unwrap();
                            cfg.selected_instance_id = Some(inst.id.clone());
                            cfg.instances.push(inst);
                            save_config(&data_dir, &cfg);
                            let cfg_clone = cfg.clone();
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    sync_ui_from_config(&ui, &cfg_clone);
                                }
                            });
                        }
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Import] Instance '{}' is ready.", iname),
                        );
                    }
                    Err(e) => {
                        append_log_to_ui(&ui_weak, &log_buf, format!("[Import Error] {:#}", e))
                    }
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();

        ui.on_migrate_external_launcher(move |custom_path| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let log_buf = log_buf.clone();
            let p_str = custom_path.to_string();
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[Migration] Searching for FreesmLauncher / PrismLauncher / MultiMC instances...".to_string(),
            );
            let instances_dir = config.lock().unwrap().resolve_instances_dir(&data_dir);
            rt.spawn_blocking(move || {
                let opt = if p_str.trim().is_empty() {
                    None
                } else {
                    Some(p_str.as_str())
                };
                match import_prism_freesm_instances(opt, &instances_dir) {
                    Ok(list) => {
                        let count = list.len();
                        let mut cfg = config.lock().unwrap();
                        if let Some(first) = list.first() {
                            cfg.selected_instance_id = Some(first.id.clone());
                        }
                        cfg.instances.extend(list);
                        save_config(&data_dir, &cfg);
                        let cfg_clone = cfg.clone();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                sync_ui_from_config(&ui, &cfg_clone);
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Migration] Instances imported: {}.", count),
                        );
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Migration] {}", e)),
                }
            });
        });
    }

    // 4. Delete Selected Instance (including files on disk!)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_delete_selected_instance(move || {
            let mut cfg = config.lock().unwrap();
            if let Some(sel_id) = cfg.selected_instance_id.clone() {
                let inst_folder = cfg.resolve_instances_dir(&data_dir).join(&sel_id);
                cfg.instances.retain(|i| i.id != sel_id);
                cfg.selected_instance_id = None;
                save_config(&data_dir, &cfg);
                if inst_folder.is_dir() {
                    let _ = std::fs::remove_dir_all(&inst_folder);
                }
                if let Some(ui) = ui_weak.upgrade() {
                    sync_ui_from_config(&ui, &cfg);
                }
                append_log_to_ui(&ui_weak, &log_buf, "[Instances] Instance deleted.".to_string());
            }
        });
    }

    // 5. Open Folders
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_open_instance_folder(move || {
            let cfg = config.lock().unwrap();
            if let Some(sel_id) = &cfg.selected_instance_id {
                let folder = cfg
                    .resolve_instances_dir(&data_dir)
                    .join(sel_id)
                    .join(".minecraft");
                let _ = std::fs::create_dir_all(&folder);
                let _ = open::that(&folder);
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("Opened folder: {}", folder.display()),
                );
            }
        });
    }
    {
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_open_root_folder(move || {
            let root = config.lock().unwrap().effective_data_root(&data_dir);
            let _ = std::fs::create_dir_all(&root);
            let _ = open::that(&root);
        });
    }
    {
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_open_instance_subfolder(move |sub| {
            let cfg = config.lock().unwrap();
            if let Some(sel_id) = &cfg.selected_instance_id {
                let folder = cfg
                    .resolve_instances_dir(&data_dir)
                    .join(sel_id)
                    .join(".minecraft")
                    .join(sub.as_str());
                let _ = std::fs::create_dir_all(&folder);
                let _ = open::that(&folder);
            }
        });
    }

    // 6. Kill Running Instance & Launch Selected Instance
    {
        let active_kill_tx = active_kill_tx.clone();
        let config_kill = config.clone();
        let ui_weak = ui.as_weak();
        let log_buf = log_buf.clone();
        ui.on_kill_running_instance(move || {
            let selected_id = config_kill.lock().unwrap().selected_instance_id.clone();
            let mut map = active_kill_tx.lock().unwrap();
            let target_key = selected_id
                .as_deref()
                .and_then(|sel| {
                    let prefix = format!("{}#", sel);
                    map.keys()
                        .find(|k| k.as_str() == sel || k.starts_with(&prefix))
                        .cloned()
                })
                .or_else(|| map.keys().next().cloned());
            if let Some(key) = target_key {
                if let Some(tx) = map.remove(&key) {
                    let _ = tx.send(());
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Process] Sent termination signal to game ({})", key),
                    );
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        let last_crash_report = last_crash_report.clone();
        let instance_logs = instance_logs.clone();
        let active_kill_tx = active_kill_tx.clone();
        let tray_ctrl = tray_ctrl.clone();
        let discord_ctrl = discord_ctrl.clone();

        ui.on_launch_selected_instance(move |force_offline| {
            let cfg_snapshot = config.lock().unwrap().clone();
            let Some(inst) = cfg_snapshot
                .instances
                .iter()
                .find(|i| Some(&i.id) == cfg_snapshot.selected_instance_id.as_ref())
                .or_else(|| cfg_snapshot.instances.first())
                .cloned()
            else {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    "Error: please create an instance first!".to_string(),
                );
                return;
            };

            // Respect per-instance account override (Freesm / Prism feature!)
            let wanted_acc_id = if inst.override_account {
                inst.custom_account_id
                    .as_ref()
                    .or(cfg_snapshot.selected_account_id.as_ref())
            } else {
                cfg_snapshot.selected_account_id.as_ref()
            };
            let Some(mut acc) = cfg_snapshot
                .accounts
                .iter()
                .find(|a| Some(&a.id) == wanted_acc_id)
                .or_else(|| cfg_snapshot.accounts.first())
                .cloned()
            else {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    "Error: please add an account first!".to_string(),
                );
                return;
            };

            let show_console_launch = if inst.override_console {
                inst.custom_show_console_on_launch
            } else {
                cfg_snapshot.show_console_on_launch
            };
            let show_console_error = if inst.override_console {
                inst.custom_show_console_on_error
            } else {
                cfg_snapshot.show_console_on_error
            };
            let hide_on_launch = if inst.override_console {
                inst.custom_close_after_launch
            } else {
                cfg_snapshot.close_after_launch
            };
            let show_tray = cfg_snapshot.show_tray_icon;
            let discord_game_enabled = if inst.override_discord {
                inst.custom_discord_rpc
            } else {
                cfg_snapshot.discord_rpc_launcher
            };
            let discord_detailed = cfg_snapshot.discord_rpc_detailed;
            let discord_cid = String::new();
            let quit_after_close = if inst.override_window {
                inst.custom_quit_after_close
            } else {
                cfg_snapshot.quit_after_game_window_closed
            };
            let hide_console_exit = if inst.override_console {
                inst.custom_hide_console_on_exit
            } else {
                cfg_snapshot.hide_console_on_exit
            };
            let record_playtime = if inst.override_playtime {
                inst.custom_record_playtime
            } else {
                cfg_snapshot.record_playtime
            };

            if !cfg_snapshot.allow_multi_instance && !active_kill_tx.lock().unwrap().is_empty() {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    "[Launch] Instance is already running. Enable multi-instance launch in Settings → Minecraft to run 2+ windows.".to_string(),
                );
                return;
            }

            static LAUNCH_RUN_SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(1);
            let run_seq = LAUNCH_RUN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let run_key = format!("{}#{}", inst.id, run_seq);
            let (kill_tx, kill_rx) = tokio::sync::oneshot::channel();
            active_kill_tx.lock().unwrap().insert(run_key.clone(), kill_tx);

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_is_busy(true);
                ui.set_is_game_running(true);
                ui.set_launch_progress(0.02);
                if show_console_launch {
                    ui.set_active_tab(4);
                }
            }

            let ui_weak_log = ui_weak.clone();
            let ui_weak_inst_log = ui_weak.clone();
            let ui_weak_prog = ui_weak.clone();
            let ui_weak_done = ui_weak.clone();
            let ui_weak_tray = ui_weak.clone();
            let log_buf_cb = log_buf.clone();
            let log_buf_done = log_buf.clone();
            let instance_logs_cb = instance_logs.clone();
            let instance_logs_done = instance_logs.clone();
            let last_crash_done = last_crash_report.clone();
            *last_crash_report.lock().unwrap() = None;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_crash_banner_visible(false);
            }
            let config_inst_log = config.clone();
            let inst_id_log = inst.id.clone();
            let meta = current_meta(&meta_holder);
            let data_dir_run = data_dir.clone();
            let config_run = config.clone();
            let active_kill_tx_run = active_kill_tx.clone();
            let tray_run = tray_ctrl.clone();
            let discord_run = discord_ctrl.clone();
            let inst_id = inst.id.clone();
            let inst_name = inst.name.clone();
            let inst_mc = inst.mc_version.clone();
            let inst_loader_str = inst.loader.as_str().to_string();

            rt.spawn(async move {
                // Auto-refresh Microsoft token before launch if online
                if !force_offline
                    && acc.account_type == AccountType::Microsoft
                    && acc.refresh_token.is_some()
                {
                    append_log_to_ui(
                        &ui_weak_done,
                        &log_buf_done,
                        "[Microsoft] Refreshing session token before launch...".to_string(),
                    );
                    let custom_cid = if cfg_snapshot.msa_client_id.trim().is_empty() {
                        None
                    } else {
                        Some(cfg_snapshot.msa_client_id.as_str())
                    };
                    match refresh_microsoft_account(meta.http(), &acc, custom_cid).await {
                        Ok(refreshed) => {
                            acc = refreshed.clone();
                            let mut cfg = config_run.lock().unwrap();
                            if let Some(slot) = cfg.accounts.iter_mut().find(|a| a.id == acc.id) {
                                *slot = refreshed;
                            }
                            save_config(&data_dir_run, &cfg);
                        }
                        Err(e) => append_log_to_ui(
                            &ui_weak_done,
                            &log_buf_done,
                            format!("[Microsoft] Token refresh warning: {}", e),
                        ),
                    }
                }

                if !force_offline && cfg_snapshot.auto_update_mods {
                    let mods_dir = cfg_snapshot
                        .resolve_instances_dir(&data_dir_run)
                        .join(&inst.id)
                        .join(".minecraft")
                        .join("mods");
                    if mods_dir.is_dir() {
                        append_log_to_ui(
                            &ui_weak_done,
                            &log_buf_done,
                            "[Mods] Checking for mod updates before launch (Modrinth)...".to_string(),
                        );
                        let w_u = ui_weak_done.clone();
                        let lb_u = log_buf_done.clone();
                        match meta
                            .update_instance_mods(
                                &mods_dir,
                                &inst.mc_version,
                                &inst.loader,
                                move |m| append_log_to_ui(&w_u, &lb_u, m),
                            )
                            .await
                        {
                            Ok(n) if n > 0 => append_log_to_ui(
                                &ui_weak_done,
                                &log_buf_done,
                                format!("[Mods] Auto-updated mods: {}", n),
                            ),
                            Ok(_) => {}
                            Err(e) => append_log_to_ui(
                                &ui_weak_done,
                                &log_buf_done,
                                format!("[Mods] Mod auto-update error: {}", e),
                            ),
                        }
                    }
                }

                if show_tray {
                    let tray_status = format!(
                        "{} {}",
                        i18n::translate_current("Играет:"),
                        inst_name
                    );
                    tray_run.set_enabled(true, &tray_status);
                }
                discord_run.set_game_presence(
                    discord_game_enabled,
                    discord_detailed,
                    &inst_name,
                    &inst_mc,
                    &inst_loader_str,
                    &discord_cid,
                );

                if hide_on_launch {
                    let w_hide = ui_weak_tray.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w_hide.upgrade() {
                            let _ = ui.hide();
                        }
                    });
                }

                let res = launch_instance(
                    meta,
                    cfg_snapshot,
                    inst,
                    acc,
                    data_dir_run.clone(),
                    force_offline,
                    kill_rx,
                    move |log_line| {
                        append_instance_log_to_ui(
                            &ui_weak_inst_log,
                            &instance_logs_cb,
                            &config_inst_log,
                            &inst_id_log,
                            log_line.clone(),
                        );
                        append_log_to_ui(&ui_weak_log, &log_buf_cb, log_line);
                    },
                    move |progress, status_msg| {
                        let w = ui_weak_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_launch_progress(progress);
                                ui.set_status_is_error(false);
                                ui.set_status_text(SharedString::from(status_msg));
                            }
                        });
                    },
                )
                .await;

                let still_running = {
                    let mut map = active_kill_tx_run.lock().unwrap();
                    map.remove(&run_key);
                    !map.is_empty()
                };
                {
                    let cfg = config_run.lock().unwrap();
                    tray_run.set_enabled(
                        cfg.show_tray_icon,
                        i18n::translate_current("Готов"),
                    );
                    if !still_running {
                        sync_discord_launcher_state(&discord_run, &cfg, launcher_start_ts, 0);
                    }
                }

                let mut clean_exit = false;
                match res {
                    Ok(outcome) => {
                        clean_exit = outcome.exit_code == 0;
                        let crashed = outcome.exit_code != 0 && outcome.exit_code != -1;
                        {
                            let mut cfg = config_run.lock().unwrap();
                            let now_ts = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            if let Some(slot) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
                                if record_playtime {
                                    slot.total_playtime_minutes = slot
                                        .total_playtime_minutes
                                        .saturating_add(outcome.played_minutes.max(1));
                                    slot.last_played_ts = now_ts;
                                    slot.last_played = Some("Недавно".to_string());
                                }
                                slot.status_state = if crashed {
                                    "crashed".to_string()
                                } else {
                                    "ready".to_string()
                                };
                            }
                            save_config(&data_dir_run, &cfg);
                            let cfg_clone = cfg.clone();
                            let w_sync = ui_weak_done.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w_sync.upgrade() {
                                    sync_ui_from_config(&ui, &cfg_clone);
                                }
                            });
                        }
                        if outcome.exit_code != 0 && outcome.exit_code != -1 {
                            let report_opt = {
                                let logs_guard = instance_logs_done.lock().unwrap();
                                logs_guard
                                    .get(&inst_id)
                                    .and_then(|lines| crash_analyzer::analyze_crash(lines))
                            };
                            if let Some(report) = report_opt {
                                let title = i18n::translate_current("Диагностика краша");
                                let reason = i18n::translate_current(report.summary_key);
                                let full_diag = if report.detail.is_empty() {
                                    format!("[{}] {}", title, reason)
                                } else {
                                    format!("[{}] {} ({})", title, reason, report.detail)
                                };
                                let log_diag = format!(
                                    "[Crash Diagnostics] {} ({})",
                                    i18n::translate(report.summary_key, "en"),
                                    report.detail
                                );
                                append_instance_log_to_ui(
                                    &ui_weak_done,
                                    &instance_logs_done,
                                    &config_run,
                                    &inst_id,
                                    log_diag.clone(),
                                );
                                append_log_to_ui(&ui_weak_done, &log_buf_done, log_diag);
                                let action_label = if report.action_label_key.is_empty() {
                                    String::new()
                                } else {
                                    i18n::translate_current(report.action_label_key).to_string()
                                };
                                let summary_for_ui = i18n::translate_current(reason).to_string();
                                let detail_for_ui = report.detail.clone();
                                *last_crash_done.lock().unwrap() = Some((inst_id.clone(), report));
                                let w_diag = ui_weak_done.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = w_diag.upgrade() {
                                        ui.set_status_is_error(true);
                                        ui.set_status_text(SharedString::from(full_diag));
                                        ui.set_crash_banner_visible(true);
                                        ui.set_crash_banner_summary(SharedString::from(summary_for_ui));
                                        ui.set_crash_banner_detail(SharedString::from(detail_for_ui));
                                        ui.set_crash_banner_action_label(SharedString::from(action_label));
                                    }
                                });
                            }
                            if show_console_error {
                                let w_err = ui_weak_done.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = w_err.upgrade() {
                                        let _ = ui.show();
                                        ui.set_active_tab(4);
                                    }
                                });
                            }
                        }
                    }
                    Err(err) => {
                        {
                            let mut cfg = config_run.lock().unwrap();
                            let mc_dir = cfg
                                .resolve_instances_dir(&data_dir_run)
                                .join(&inst_id)
                                .join(".minecraft");
                            if let Some(slot) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
                                slot.status_state = if !mc_dir.is_dir() {
                                    "incomplete".to_string()
                                } else {
                                    "crashed".to_string()
                                };
                            }
                            save_config(&data_dir_run, &cfg);
                            let cfg_clone = cfg.clone();
                            let w_sync = ui_weak_done.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w_sync.upgrade() {
                                    sync_ui_from_config(&ui, &cfg_clone);
                                }
                            });
                        }
                        append_log_to_ui(
                            &ui_weak_done,
                            &log_buf_done,
                            format!("[LAUNCH ERROR] {:#}", err),
                        );
                        if show_console_error {
                            let w_err = ui_weak_done.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w_err.upgrade() {
                                    let _ = ui.show();
                                    ui.set_active_tab(4);
                                }
                            });
                        }
                    }
                }

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = ui_weak_done.upgrade() {
                        ui.set_is_busy(still_running);
                        ui.set_is_game_running(still_running);
                        if !still_running {
                            ui.set_launch_progress(0.0);
                        }
                        if quit_after_close && clean_exit && !still_running {
                            let _ = slint::quit_event_loop();
                        } else {
                            if hide_console_exit && clean_exit && !still_running && ui.get_active_tab() == 4 {
                                ui.set_active_tab(0);
                            }
                            let _ = ui.show();
                        }
                    }
                });
            });
        });
    }



    // 7. Auth: Offline
    {
        let ui_weak_j = ui.as_weak();
        let rt_j = rt.clone();
        let nav_hist_j = nav_history.clone();
        ui.on_jump_to_nick_option(move || {
            if let Some(ui) = ui_weak_j.upgrade() {
                // Record Accounts + Add Account modal state so Mouse Back returns straight here
                let before = NavHistory::capture(&ui);
                nav_hist_j.borrow_mut().push_if_changed(before);

                ui.set_show_add_account_modal(false);
                ui.set_auth_error_text("".into());
                ui.set_auth_nick_nonstandard_error(false);
                ui.set_active_tab(3);
                ui.set_settings_subtab(1);
                ui.set_mc_inner_tab(1);

                let after = NavHistory::capture(&ui);
                nav_hist_j.borrow_mut().push_if_changed(after);

                let w = ui_weak_j.clone();
                rt_j.spawn(async move {
                    for _ in 0..3 {
                        let w1 = w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w1.upgrade() {
                                ui.set_highlight_nick_option(true);
                            }
                        });
                        tokio::time::sleep(std::time::Duration::from_millis(260)).await;
                        let w2 = w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w2.upgrade() {
                                ui.set_highlight_nick_option(false);
                            }
                        });
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                });
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_add_offline_account(move |username, custom_uuid| {
            let uuid_opt = if custom_uuid.trim().is_empty() {
                None
            } else {
                Some(custom_uuid.as_str())
            };
            let allow_non_standard = config.lock().unwrap().allow_non_standard_nick;
            if username.trim().is_empty() {
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_auth_nick_nonstandard_error(false);
                    ui.set_auth_error_text(
                        i18n::translate_current(
                            "Ник должен быть от 3 до 16 символов: только латиница (A-Z), цифры и _",
                        )
                        .into(),
                    );
                }
                return;
            }
            match create_offline_account_with_options(
                username.as_str(),
                uuid_opt,
                allow_non_standard,
            ) {
                Ok(acc) => {
                    let mut cfg = config.lock().unwrap();
                    cfg.selected_account_id = Some(acc.id.clone());
                    let uname = acc.username.clone();
                    cfg.accounts.push(acc);
                    save_config(&data_dir, &cfg);
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_auth_username("".into());
                        ui.set_auth_custom_uuid("".into());
                        ui.set_auth_error_text("".into());
                        ui.set_auth_nick_nonstandard_error(false);
                        ui.set_show_add_account_modal(false);
                        sync_ui_from_config(&ui, &cfg);
                    }
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Accounts] Added Offline profile '{}'.", uname),
                    );
                }
                Err(e) => {
                    if !allow_non_standard {
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_auth_error_text(
                                i18n::translate_current(
                                    "Ник не соответствует правилам Minecraft (3–16 символов: A-Z, 0-9, _). Измените ник или включите нестандартные ники в настройках.",
                                )
                                .into(),
                            );
                            ui.set_auth_nick_nonstandard_error(true);
                        }
                    } else {
                        let msg = e.to_string();
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_auth_nick_nonstandard_error(false);
                            ui.set_auth_error_text(msg.clone().into());
                        }
                        append_log_to_ui(&ui_weak, &log_buf, format!("[Accounts] Error: {}", msg));
                    }
                }
            }
        });
    }

    // 8. Auth: Microsoft Device Code
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();

        ui.on_start_microsoft_login(move || {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let http = current_meta(&meta_holder).http().clone();
            let log_buf = log_buf.clone();
            let custom_cid = {
                let c = config.lock().unwrap().msa_client_id.trim().to_string();
                if c.is_empty() { None } else { Some(c) }
            };

            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[Microsoft] Requesting device code...".to_string(),
            );

            rt.spawn(async move {
                match start_microsoft_device_flow(&http, custom_cid.as_deref()).await {
                    Ok(dc) => {
                        let user_code = dc.user_code.clone();
                        let verify_url = dc.verification_uri.clone();
                        let msg = dc.message.clone();
                        let _ = open::that(&verify_url);

                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_ms_user_code(user_code.into());
                                ui.set_ms_verification_url(verify_url.into());
                                ui.set_ms_device_code_info(msg.into());
                            }
                        });

                        match poll_microsoft_device_flow(
                            &http,
                            &dc.device_code,
                            dc.interval,
                            custom_cid.as_deref(),
                        )
                        .await
                        {
                            Ok(acc) => {
                                let uname = acc.username.clone();
                                {
                                    let mut cfg = config.lock().unwrap();
                                    cfg.selected_account_id = Some(acc.id.clone());
                                    cfg.accounts.push(acc);
                                    save_config(&data_dir, &cfg);
                                    let cfg_clone = cfg.clone();
                                    let w2 = ui_weak.clone();
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if let Some(ui) = w2.upgrade() {
                                            ui.set_ms_user_code("".into());
                                            ui.set_show_add_account_modal(false);
                                            sync_ui_from_config(&ui, &cfg_clone);
                                        }
                                    });
                                }
                                append_log_to_ui(
                                    &ui_weak,
                                    &log_buf,
                                    format!("[Microsoft] Signed in: {}", uname),
                                );
                            }
                            Err(e) => append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Microsoft] Error: {}", e),
                            ),
                        }
                    }
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Microsoft] Error: {}", e),
                    ),
                }
            });
        });
    }

    // 9. Auth: Ely.by & Custom Yggdrasil + Account Refresh
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();

        ui.on_add_yggdrasil_account(
            move |method_idx, server_url, username, password, custom_login_url, custom_refresh_url| {
                let ui_weak = ui_weak.clone();
                let config = config.clone();
                let data_dir = data_dir.clone();
                let http = current_meta(&meta_holder).http().clone();
                let log_buf = log_buf.clone();

                let (acc_type, url_str, login_opt, refresh_opt) = if method_idx == 2 {
                    (
                        AccountType::ElyBy,
                        "https://authserver.ely.by".to_string(),
                        None,
                        None,
                    )
                } else if method_idx == 3 {
                    (
                        AccountType::LittleSkin,
                        "https://littleskin.cn/api/yggdrasil".to_string(),
                        None,
                        None,
                    )
                } else {
                    (
                        AccountType::CustomYggdrasil,
                        server_url.to_string(),
                        Some(custom_login_url.to_string()),
                        Some(custom_refresh_url.to_string()),
                    )
                };
                let user_str = username.to_string();
                let pass_str = password.to_string();

                rt.spawn(async move {
                    match authenticate_yggdrasil(
                        &http,
                        acc_type,
                        &url_str,
                        &user_str,
                        &pass_str,
                        login_opt.as_deref(),
                        refresh_opt.as_deref(),
                    )
                    .await
                    {
                        Ok(acc) => {
                            let uname = acc.username.clone();
                            {
                                let mut cfg = config.lock().unwrap();
                                cfg.selected_account_id = Some(acc.id.clone());
                                cfg.accounts.push(acc);
                                save_config(&data_dir, &cfg);
                                let cfg_clone = cfg.clone();
                                let w = ui_weak.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = w.upgrade() {
                                        ui.set_auth_username("".into());
                                        ui.set_auth_password("".into());
                                        ui.set_auth_custom_login_url("".into());
                                        ui.set_auth_custom_refresh_url("".into());
                                        ui.set_show_add_account_modal(false);
                                        sync_ui_from_config(&ui, &cfg_clone);
                                    }
                                });
                            }
                            append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Yggdrasil] Signed in: {}", uname),
                            );
                        }
                        Err(e) => append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Yggdrasil] Error: {}", e),
                        ),
                    }
                });
            },
        );
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();

        ui.on_refresh_account(move |acc_id| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let http = current_meta(&meta_holder).http().clone();
            let log_buf = log_buf.clone();
            let id_str = acc_id.to_string();
            let (acc_opt, custom_cid) = {
                let cfg = config.lock().unwrap();
                let a = cfg.accounts.iter().find(|a| a.id == id_str).cloned();
                let cid = if cfg.msa_client_id.trim().is_empty() {
                    None
                } else {
                    Some(cfg.msa_client_id.clone())
                };
                (a, cid)
            };
            let Some(acc) = acc_opt else { return };
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Accounts] Refreshing session '{}'...", acc.username),
            );
            rt.spawn(async move {
                let res = match acc.account_type {
                    AccountType::Microsoft => {
                        refresh_microsoft_account(&http, &acc, custom_cid.as_deref()).await
                    }
                    AccountType::ElyBy | AccountType::LittleSkin | AccountType::CustomYggdrasil => {
                        refresh_yggdrasil_account(&http, &acc).await
                    }
                    AccountType::Offline => Ok(acc),
                };
                match res {
                    Ok(updated) => {
                        set_account_expired(&updated.id, false);
                        let uname = updated.username.clone();
                        let mut cfg = config.lock().unwrap();
                        if let Some(slot) = cfg.accounts.iter_mut().find(|a| a.id == updated.id) {
                            *slot = updated;
                        }
                        save_config(&data_dir, &cfg);
                        let cfg_clone = cfg.clone();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                sync_ui_from_config(&ui, &cfg_clone);
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Accounts] Token for '{}' refreshed successfully.", uname),
                        );
                    }
                    Err(e) => {
                        let err_str = e.to_string();
                        if !is_transient_network_error(&err_str) {
                            set_account_expired(&id_str, true);
                            let cfg_clone = config.lock().unwrap().clone();
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    sync_ui_from_config(&ui, &cfg_clone);
                                }
                            });
                        }
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Accounts] Refresh error: {}", err_str),
                        );
                    }
                }
            });
        });
    }

    // Drag-to-reorder Instances and Accounts (mutates VecModel in-place to preserve TouchArea pointer capture)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_move_instance_order(move |inst_id, delta| {
            let mut cfg = config.lock().unwrap();
            let id_str = inst_id.as_str();
            if let Some(pos) = cfg.instances.iter().position(|i| i.id == id_str) {
                let new_pos = (pos as isize + delta as isize)
                    .clamp(0, cfg.instances.len().saturating_sub(1) as isize)
                    as usize;
                if new_pos != pos {
                    let item = cfg.instances.remove(pos);
                    cfg.instances.insert(new_pos, item);
                    cfg.instance_sort_mode = "Свой порядок".to_string();
                    save_config(&data_dir, &cfg);
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_setting_sort_mode(cfg.instance_sort_mode.clone().into());
                        let search_q = ui.get_instance_search_query().to_string();
                        let group_f = ui.get_instance_group_filter().to_string();
                        let (ui_instances, selected_idx) = build_filtered_instances(
                            &cfg,
                            &search_q,
                            &group_f,
                            &cfg.instance_sort_mode,
                        );
                        let existing = ui.get_instances();
                        if existing.row_count() == ui_instances.len() {
                            for (idx, row) in ui_instances.into_iter().enumerate() {
                                existing.set_row_data(idx, row);
                            }
                        } else {
                            ui.set_instances(ModelRc::from(Rc::new(VecModel::from(ui_instances))));
                        }
                        ui.set_selected_instance_index(selected_idx);
                        sync_selected_instance_to_ui(&ui, &cfg);
                    }
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_move_account_order(move |acc_id, delta| {
            let mut cfg = config.lock().unwrap();
            let id_str = acc_id.as_str();
            if let Some(pos) = cfg.accounts.iter().position(|a| a.id == id_str) {
                let new_pos = (pos as isize + delta as isize)
                    .clamp(0, cfg.accounts.len().saturating_sub(1) as isize)
                    as usize;
                if new_pos != pos {
                    let item = cfg.accounts.remove(pos);
                    cfg.accounts.insert(new_pos, item);
                    save_config(&data_dir, &cfg);
                    if let Some(ui) = ui_weak.upgrade() {
                        let existing = ui.get_accounts();
                        if existing.row_count() == cfg.accounts.len() {
                            if let (Some(a), Some(b)) =
                                (existing.row_data(pos), existing.row_data(new_pos))
                            {
                                existing.set_row_data(pos, b);
                                existing.set_row_data(new_pos, a);
                            }
                            let insp = ui.get_inspect_account_id().to_string();
                            if !insp.is_empty() {
                                if let Some(i_pos) =
                                    cfg.accounts.iter().position(|a| a.id == insp)
                                {
                                    ui.set_inspect_account_index(i_pos as i32);
                                }
                            }
                        } else {
                            sync_ui_from_config(&ui, &cfg);
                        }
                    }
                }
            }
        });
    }

    // 10. Select & Remove Account
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_select_account(move |acc_id| {
            let mut cfg = config.lock().unwrap();
            cfg.selected_account_id = Some(acc_id.to_string());
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_remove_account(move |acc_id| {
            let mut cfg = config.lock().unwrap();
            if cfg.accounts.len() <= 1 {
                return;
            }
            cfg.accounts.retain(|a| a.id != acc_id.as_str());
            if cfg.selected_account_id.as_deref() == Some(acc_id.as_str()) {
                cfg.selected_account_id = cfg.accounts.first().map(|a| a.id.clone());
            }
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg);
            }
        });
    }

    // 11. Sync All Repositories
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let config = config.clone();
        let log_buf = log_buf.clone();

        ui.on_sync_all_repositories(move || {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let cfg_snap = config.lock().unwrap().clone();
            let log_buf = log_buf.clone();

            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[Repositories] Checking availability...".to_string(),
            );

            rt.spawn(async move {
                let mut rows = default_repo_rows(&cfg_snap);
                if let Ok(releases) = meta.fetch_horizon_releases().await {
                    if let Some(row) = rows.iter_mut().find(|r| r.uid == "horizon-rust/horizon") {
                        row.status = format!("OK ({} {})", releases.len(), i18n::translate_current("релизов")).into();
                    }
                }
                if let Ok(m) = meta.fetch_labymod_manifest().await {
                    if let Some(row) = rows.iter_mut().find(|r| r.uid == "net.labymod") {
                        row.status = format!("OK (v{})", m.labymod_version).into();
                    }
                }
                if let Ok(idx) = meta.fetch_prism_index("net.minecraft").await {
                    if let Some(row) = rows.iter_mut().find(|r| r.uid == "net.minecraft") {
                        row.status = format!("OK ({} {})", idx.versions.len(), i18n::translate_current("версий")).into();
                    }
                }
                if let Ok(ofs) = meta.fetch_optifine_versions("1.20.1").await {
                    if let Some(row) = rows.iter_mut().find(|r| r.uid == "optifine.OptiFine") {
                        row.status = format!("OK ({} {} 1.20.1)", ofs.len(), i18n::translate_current("сборок")).into();
                    }
                }

                let w = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_repositories(ModelRc::from(Rc::new(VecModel::from(rows))));
                    }
                });
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    "[Repositories] Availability check completed.".to_string(),
                );
            });
        });
    }

    // 12. Universal Asset Downloader (Modrinth & CurseForge for Mods, ResourcePacks, Shaders, DataPacks, Worlds!)
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        let asset_gens: Arc<[AtomicU64; 6]> = Arc::new([
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
        ]);

        ui.on_search_asset(move |kind_str, provider_idx, query| {
            let kind = AssetKind::from_str_tag(kind_str.as_str());
            let kind_slot = match kind {
                AssetKind::Mod => 0,
                AssetKind::ResourcePack => 1,
                AssetKind::Shader => 2,
                AssetKind::DataPack => 3,
                AssetKind::World => 4,
                AssetKind::Modpack => 5,
            };
            let my_gen = asset_gens[kind_slot].fetch_add(1, Ordering::Relaxed) + 1;
            let gens_ref = asset_gens.clone();
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let q = query.to_string();
            let mut filter = ui_weak
                .upgrade()
                .map(|u| read_catalog_filter_from_ui(&u))
                .unwrap_or_default();
            let (mc_ver, loader, cache_dir) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .or_else(|| cfg.instances.first());
                let (m, l) = match inst {
                    Some(i) => (Some(i.mc_version.clone()), Some(i.loader.clone())),
                    None => (None, None),
                };
                (m, l, cfg.resolve_icons_dir(&data_dir).join("catalog_cache"))
            };
            if filter.mc_version.is_empty() {
                if let Some(ref m) = mc_ver {
                    filter.mc_version = m.clone();
                }
            }
            if filter.loaders.is_empty() && kind == AssetKind::Mod {
                if let Some(ref l) = loader {
                    let ld = match l {
                        LoaderType::Fabric => "fabric",
                        LoaderType::Forge => "forge",
                        LoaderType::NeoForge => "neoforge",
                        LoaderType::Quilt => "quilt",
                        _ => "",
                    };
                    if !ld.is_empty() {
                        filter.loaders.push(ld.to_string());
                    }
                }
            }
            let rt_icons = rt.clone();

            rt.spawn(async move {
                if !q.trim().is_empty() {
                    tokio::time::sleep(std::time::Duration::from_millis(260)).await;
                }
                if gens_ref[kind_slot].load(Ordering::Relaxed) != my_gen {
                    return;
                }

                let cf_class_id: u32 = kind.curseforge_class_id().parse().unwrap_or(6);
                let hits_res: Result<Vec<ExternalPackItem>> = if provider_idx == 2 {
                    let (r_mr, r_cf) = tokio::join!(
                        meta.search_modrinth_filtered(&q, kind.modrinth_type(), &filter),
                        meta.search_curseforge_filtered(&q, cf_class_id, &filter),
                    );
                    let mr = r_mr.unwrap_or_default();
                    let cf = r_cf.unwrap_or_default();
                    let mut merged = Vec::with_capacity(mr.len() + cf.len());
                    let mut seen = std::collections::HashSet::new();
                    let max_len = mr.len().max(cf.len());
                    for i in 0..max_len {
                        if let Some(item) = mr.get(i) {
                            let key = item.title.to_lowercase();
                            if seen.insert(key) {
                                merged.push(item.clone());
                            }
                        }
                        if let Some(item) = cf.get(i) {
                            let key = item.title.to_lowercase();
                            if seen.insert(key) {
                                merged.push(item.clone());
                            }
                        }
                    }
                    Ok(merged)
                } else {
                    let provider = ExternalProvider::from_index(provider_idx);
                    match provider {
                        ExternalProvider::Modrinth => {
                            meta.search_modrinth_filtered(&q, kind.modrinth_type(), &filter)
                                .await
                        }
                        ExternalProvider::CurseForge => {
                            meta.search_curseforge_filtered(&q, cf_class_id, &filter)
                                .await
                        }
                        _ => {
                            meta.search_external_asset(provider, kind, &q, mc_ver.as_deref(), None)
                                .await
                        }
                    }
                };

                match hits_res {
                    Ok(hits) => {
                        if gens_ref[kind_slot].load(Ordering::Relaxed) != my_gen {
                            return;
                        }
                        let icon_urls: Vec<(usize, String)> = hits
                            .iter()
                            .enumerate()
                            .filter(|(_, h)| !h.icon_url.is_empty())
                            .map(|(i, h)| (i, h.icon_url.clone()))
                            .collect();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let ui_hits: Vec<UiModHit> = hits
                                    .into_iter()
                                    .map(|h| UiModHit {
                                        project_id: h.id.into(),
                                        provider: h.provider.into(),
                                        title: h.title.into(),
                                        author: h.author.into(),
                                        description: h.description.into(),
                                        downloads: h.downloads.into(),
                                        mc_version: h.mc_version.into(),
                                        loader: h.loader.into(),
                                        icon: slint::Image::default(),
                                    })
                                    .collect();
                                let model = ModelRc::from(Rc::new(VecModel::from(ui_hits)));
                                match kind {
                                    AssetKind::Mod => ui.set_mod_search_results(model),
                                    AssetKind::ResourcePack => ui.set_rp_search_results(model),
                                    AssetKind::Shader => ui.set_shader_search_results(model),
                                    AssetKind::DataPack => ui.set_dp_search_results(model),
                                    AssetKind::World => ui.set_world_search_results(model),
                                    AssetKind::Modpack => ui.set_modpack_search_results(model),
                                }
                            }
                        });

                        let sem = Arc::new(tokio::sync::Semaphore::new(6));
                        for (idx, url) in icon_urls {
                            if gens_ref[kind_slot].load(Ordering::Relaxed) != my_gen {
                                break;
                            }
                            let sem_p = sem.clone();
                            let meta_p = meta.clone();
                            let cd = cache_dir.clone();
                            let gens_p = gens_ref.clone();
                            let w_p = ui_weak.clone();
                            rt_icons.spawn(async move {
                                let Ok(_permit) = sem_p.acquire().await else { return; };
                                if gens_p[kind_slot].load(Ordering::Relaxed) != my_gen {
                                    return;
                                }
                                if let Some(path) = meta_p.download_cached_icon(&url, &cd).await {
                                    if gens_p[kind_slot].load(Ordering::Relaxed) != my_gen {
                                        return;
                                    }
                                    let _ = slint::invoke_from_event_loop(move || {
                                        if gens_p[kind_slot].load(Ordering::Relaxed) != my_gen {
                                            return;
                                        }
                                        if let Some(ui) = w_p.upgrade() {
                                            if let Ok(img) = slint::Image::load_from_path(&path) {
                                                let model = match kind {
                                                    AssetKind::Mod => ui.get_mod_search_results(),
                                                    AssetKind::ResourcePack => ui.get_rp_search_results(),
                                                    AssetKind::Shader => ui.get_shader_search_results(),
                                                    AssetKind::DataPack => ui.get_dp_search_results(),
                                                    AssetKind::World => ui.get_world_search_results(),
                                                    AssetKind::Modpack => ui.get_modpack_search_results(),
                                                };
                                                if let Some(mut row) = model.row_data(idx) {
                                                    row.icon = img;
                                                    model.set_row_data(idx, row);
                                                }
                                            }
                                        }
                                    });
                                }
                            });
                        }
                    }
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Catalog] Search error: {}", e),
                    ),
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();

        ui.on_install_asset(move |kind_str, project_id, title, provider| {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let data_dir = data_dir.clone();
            let log_buf = log_buf.clone();
            let kind = AssetKind::from_str_tag(kind_str.as_str());
            let pid = project_id.to_string();
            let title_str = title.to_string();
            let prov = provider.to_string();

            let (inst_opt, instances_dir, install_deps, detect_incompat) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .or_else(|| cfg.instances.first())
                    .cloned();
                (
                    inst,
                    cfg.resolve_instances_dir(&data_dir),
                    cfg.install_mod_dependencies,
                    cfg.detect_mod_incompatibilities,
                )
            };
            let Some(inst) = inst_opt else {
                return;
            };

            let sub = kind.subfolder();
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Install] '{}' ({}) -> {}...", title_str, prov, sub),
            );

            rt.spawn(async move {
                let dl_res = if prov == "CurseForge" {
                    let cf_mc = if kind == AssetKind::World {
                        ""
                    } else {
                        inst.mc_version.as_str()
                    };
                    meta.fetch_curseforge_download_with_deps(&pid, cf_mc).await
                } else {
                    let mr_loader = if kind == AssetKind::Mod {
                        inst.loader.clone()
                    } else {
                        LoaderType::Vanilla
                    };
                    meta.fetch_modrinth_download_with_deps(&pid, &inst.mc_version, &mr_loader)
                        .await
                };

                match dl_res {
                    Ok(plan) => {
                        let filename = plan.filename;
                        let url = plan.url;
                        let target_dir = instances_dir
                            .join(&inst.id)
                            .join(".minecraft")
                            .join(sub);
                        let _ = tokio::fs::create_dir_all(&target_dir).await;
                        let mut req = meta.http().get(&url);
                        if prov == "CurseForge" && !meta.curseforge_key().is_empty() {
                            req = req.header("x-api-key", meta.curseforge_key());
                        }
                        match req.send().await {
                            Ok(resp) if resp.status().is_success() => {
                                if let Ok(bytes) = resp.bytes().await {
                                    if kind == AssetKind::World && filename.to_lowercase().ends_with(".zip") {
                                        let tmp_zip = target_dir.join(format!(".tmp_{}", filename));
                                        let _ = tokio::fs::write(&tmp_zip, &bytes).await;
                                        match extract_world_zip(&tmp_zip, &target_dir, &title_str) {
                                            Ok(world_dir) => {
                                                let _ = tokio::fs::remove_file(&tmp_zip).await;
                                                let insts_ui = instances_dir.clone();
                                                let inst_id_ui = inst.id.clone();
                                                let w = ui_weak.clone();
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = w.upgrade() {
                                                        let list = build_ui_worlds_list(&insts_ui, &inst_id_ui);
                                                        ui.set_worlds_list(ModelRc::from(Rc::new(VecModel::from(list))));
                                                    }
                                                });
                                                append_log_to_ui(
                                                    &ui_weak,
                                                    &log_buf,
                                                    format!("[Worlds] Extracted world '{}' to saves/{}", title_str, world_dir),
                                                );
                                            }
                                            Err(e) => {
                                                let _ = tokio::fs::remove_file(&tmp_zip).await;
                                                append_log_to_ui(
                                                    &ui_weak,
                                                    &log_buf,
                                                    format!("[Worlds] Failed to extract {}: {}", filename, e),
                                                );
                                            }
                                        }
                                    } else {
                                        if kind == AssetKind::Mod && detect_incompat {
                                            if !plan.incompatible_ids.is_empty() {
                                                let warn = format!(
                                                    "[Mods] Incompatibility warning: {} ({})",
                                                    title_str,
                                                    plan.incompatible_ids.join(", ")
                                                );
                                                append_log_to_ui(&ui_weak, &log_buf, warn);
                                            }
                                            let new_stem = filename
                                                .split(['-', '_', '+'])
                                                .next()
                                                .unwrap_or("")
                                                .to_ascii_lowercase();
                                            if new_stem.len() >= 3 {
                                                if let Ok(entries) = std::fs::read_dir(&target_dir) {
                                                    for entry in entries.flatten() {
                                                        let existing = entry.file_name().to_string_lossy().to_string();
                                                        if existing != filename
                                                            && existing.to_ascii_lowercase().ends_with(".jar")
                                                            && existing
                                                                .split(['-', '_', '+'])
                                                                .next()
                                                                .unwrap_or("")
                                                                .eq_ignore_ascii_case(&new_stem)
                                                        {
                                                            let warn = format!(
                                                                "[Mods] Warning: possible mod conflict or duplicate detected: {} <-> {}",
                                                                filename,
                                                                existing
                                                            );
                                                            append_log_to_ui(&ui_weak, &log_buf, warn);
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        let target = target_dir.join(&filename);
                                        let _ = tokio::fs::write(&target, &bytes).await;

                                        if kind == AssetKind::Mod && install_deps && !plan.required_deps.is_empty() {
                                            let mut seen_deps = std::collections::HashSet::new();
                                            for (dep_pid, dep_vid) in plan.required_deps.into_iter().take(10) {
                                                let dedup_key = format!("{:?}:{:?}", dep_pid, dep_vid);
                                                if !seen_deps.insert(dedup_key) {
                                                    continue;
                                                }
                                                let dep_dl = if prov == "CurseForge" {
                                                    if let Some(ref dpid) = dep_pid {
                                                        meta.fetch_curseforge_download(dpid, &inst.mc_version).await
                                                    } else {
                                                        continue;
                                                    }
                                                } else if let Some(ref dvid) = dep_vid {
                                                    meta.fetch_modrinth_version_by_id(dvid).await
                                                } else if let Some(ref dpid) = dep_pid {
                                                    meta.fetch_modrinth_download(dpid, &inst.mc_version, &inst.loader).await
                                                } else {
                                                    continue;
                                                };
                                                if let Ok((dep_fname, dep_url)) = dep_dl {
                                                    let dep_path = target_dir.join(&dep_fname);
                                                    if !dep_path.exists() {
                                                        let mut dreq = meta.http().get(&dep_url);
                                                        if prov == "CurseForge" && !meta.curseforge_key().is_empty() {
                                                            dreq = dreq.header("x-api-key", meta.curseforge_key());
                                                        }
                                                        if let Ok(dresp) = dreq.send().await {
                                                            if dresp.status().is_success() {
                                                                if let Ok(dbytes) = dresp.bytes().await {
                                                                    if tokio::fs::write(&dep_path, &dbytes).await.is_ok() {
                                                                        let msg = format!(
                                                                            "[Mods] Installed dependency: {}",
                                                                            dep_fname
                                                                        );
                                                                        append_log_to_ui(&ui_weak, &log_buf, msg);
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        let w = ui_weak.clone();
                                        let insts_c = instances_dir.clone();
                                        let inst_id_c = inst.id.clone();
                                        match kind {
                                            AssetKind::Mod => {
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = w.upgrade() {
                                                        let mods = scan_installed_mods(&insts_c, &inst_id_c);
                                                        ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(mods))));
                                                    }
                                                });
                                            }
                                            AssetKind::ResourcePack => {
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = w.upgrade() {
                                                        let list = scan_installed_assets_default(&insts_c, &inst_id_c, "resourcepacks");
                                                        ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                                    }
                                                });
                                            }
                                            AssetKind::Shader => {
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = w.upgrade() {
                                                        let list = scan_installed_assets_default(&insts_c, &inst_id_c, "shaderpacks");
                                                        ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                                    }
                                                });
                                            }
                                            AssetKind::DataPack => {
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = w.upgrade() {
                                                        let list = scan_installed_assets_default(&insts_c, &inst_id_c, "datapacks");
                                                        ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                                    }
                                                });
                                            }
                                            AssetKind::World => {
                                                let insts_ui = insts_c.clone();
                                                let inst_id_ui = inst_id_c.clone();
                                                let _ = slint::invoke_from_event_loop(move || {
                                                    if let Some(ui) = w.upgrade() {
                                                        let list = build_ui_worlds_list(&insts_ui, &inst_id_ui);
                                                        ui.set_worlds_list(ModelRc::from(Rc::new(VecModel::from(list))));
                                                    }
                                                });
                                            }
                                            AssetKind::Modpack => {}
                                        }
                                        append_log_to_ui(
                                            &ui_weak,
                                            &log_buf,
                                            format!("[Install] Done: {} -> {}", filename, sub),
                                        );
                                    }
                                }
                            }
                            Ok(resp) => append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Install] HTTP {}: failed to download {}", resp.status(), filename),
                            ),
                            Err(e) => append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Install] Download error {}: {}", filename, e),
                            ),
                        }
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Install] {}", e)),
                }
            });
        });
    }

    // 13. Java Detection
    {
        let ui_weak = ui.as_weak();
        let log_buf = log_buf.clone();
        ui.on_detect_java(move |for_instance| {
            let javas = detect_system_javas();
            if let Some(best) = javas.first() {
                if let Some(ui) = ui_weak.upgrade() {
                    if for_instance {
                        ui.set_edit_custom_java(best.clone().into());
                    } else {
                        ui.set_setting_java_path(best.clone().into());
                    }
                }
                append_log_to_ui(&ui_weak, &log_buf, format!("[Java] Found: {}", best));
            }
        });
    }

    // 14. Save All Global Settings (rebuilds MetaClient with new proxy/timeout/keys!)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        let tray_ctrl = tray_ctrl.clone();
        let discord_ctrl = discord_ctrl.clone();
        ui.on_save_settings(move |scheme, light_mode| {
            if let Some(ui) = ui_weak.upgrade() {
                let mut cfg = config.lock().unwrap();
                // 0: LauncherPage + AppearanceWidget + Folders
                cfg.theme_scheme = scheme;
                cfg.light_theme = light_mode;
                cfg.language = ui.get_setting_language().to_string();
                cfg.use_system_locale = ui.get_setting_use_system_locale();
                cfg.use_language_for_formats = ui.get_setting_use_lang_formats();
                cfg.date_format = ui.get_setting_date_format().to_string();
                cfg.time_format_12h = ui.get_setting_time_format_12h();
                cfg.number_format = ui.get_setting_number_format().to_string();
                cfg.data_root_dir = ui.get_setting_data_root_dir().trim().to_string();
                cfg.instances_dir = ui.get_setting_instances_dir().trim().to_string();
                cfg.mods_dir = ui.get_setting_mods_dir().trim().to_string();
                cfg.icons_dir = ui.get_setting_icons_dir().trim().to_string();
                cfg.java_dir = ui.get_setting_java_dir().trim().to_string();
                cfg.skins_dir = ui.get_setting_skins_dir().trim().to_string();
                cfg.assets_dir = ui.get_setting_assets_dir().trim().to_string();
                cfg.libraries_dir = ui.get_setting_libraries_dir().trim().to_string();
                cfg.exports_dir = ui.get_setting_exports_dir().trim().to_string();
                cfg.ui_widget_style = ui.get_setting_widget_style().to_string();
                cfg.icon_theme = ui.get_setting_icon_theme().to_string();
                let uf = ui.get_setting_ui_font();
                cfg.ui_font_family = if uf.trim().is_empty() || uf.trim() == "Системный" {
                    String::new()
                } else {
                    uf.trim().to_string()
                };
                cfg.instance_card_size = ui.get_setting_instance_card_size();
                cfg.wrap_instance_names = ui.get_setting_wrap_instance_names();
                cfg.lock_toolbars = ui.get_setting_lock_toolbars();
                cfg.show_status_bar = ui.get_setting_show_status_bar();
                cfg.instance_sort_mode = ui.get_setting_sort_mode().to_string();
                cfg.folder_rename_mode = ui.get_setting_folder_rename_mode();
                cfg.enable_ui_animations = ui.get_setting_ui_animations();
                cfg.wavy_progress_bar = ui.get_setting_wavy_progress();
                cfg.enable_snow_effect = ui.get_setting_snow_effect();
                cfg.enable_cat_pack = ui.get_setting_enable_cat_pack();
                cfg.cat_pack_preset = ui.get_setting_cat_preset();
                cfg.cat_pack_opacity = ui.get_setting_cat_opacity();
                cfg.cat_pack_custom_path = ui.get_setting_cat_custom_path().to_string();
                cfg.cat_pack_scale_mode = ui.get_setting_cat_scale_mode();
                cfg.enable_custom_bg = ui.get_setting_enable_custom_bg();
                cfg.custom_bg_mode = ui.get_setting_custom_bg_mode();
                cfg.custom_bg_launcher_path = ui.get_setting_bg_launcher_path().to_string();
                cfg.custom_bg_launcher_opacity = ui.get_setting_bg_launcher_opacity();
                cfg.custom_bg_launcher_scale = ui.get_setting_bg_launcher_scale();
                cfg.custom_bg_instances_path = ui.get_setting_bg_instances_path().to_string();
                cfg.custom_bg_instances_opacity = ui.get_setting_bg_instances_opacity();
                cfg.custom_bg_instances_scale = ui.get_setting_bg_instances_scale();
                cfg.hide_panel_bg = ui.global::<M3>().get_hide_panel_bg();

                cfg.show_tray_icon = ui.get_setting_show_tray_icon();
                cfg.close_action_mode = ui.get_setting_close_action_mode().clamp(0, 2);
                cfg.minimize_to_tray = cfg.close_action_mode == 1;
                cfg.show_news_toolbar = ui.get_setting_show_news_toolbar();
                cfg.use_native_file_dialog = ui.get_setting_use_native_file_dialog();
                cfg.discord_rpc_launcher = ui.get_setting_discord_rpc_launcher();
                cfg.discord_rpc_detailed = ui.get_setting_discord_rpc_detailed();
                cfg.auto_check_updates = ui.get_setting_auto_check_updates();
                cfg.show_whats_new_after_update = ui.get_setting_show_whats_new();
                if let Ok(h) = ui.get_setting_update_hours_str().trim().parse::<u32>() {
                    cfg.update_check_interval_hours = h.min(720);
                }
                cfg.update_channel = ui.get_setting_update_channel().to_string();
                cfg.keep_mod_metadata = ui.get_setting_keep_mod_meta();
                cfg.install_mod_dependencies = ui.get_setting_install_deps();
                cfg.detect_mod_incompatibilities = ui.get_setting_detect_incompat();
                cfg.check_subfolders_blocked_mods = ui.get_setting_check_subfolders_blocked();
                cfg.move_blocked_mods = ui.get_setting_move_blocked_mods();
                cfg.suggest_update_existing_modpack = ui.get_setting_suggest_update_modpack();
                cfg.auto_update_mods = ui.get_setting_auto_update_mods();
                cfg.skip_mod_loader_compat_check = ui.get_setting_skip_mod_compat_check();
                cfg.show_mod_file_sizes = ui.get_setting_show_mod_file_sizes();
                if let Ok(lim) = ui.get_setting_log_limit_str().trim().parse::<usize>() {
                    cfg.log_history_limit = lim.clamp(100, 100_000);
                }
                cfg.stop_logging_on_overflow = ui.get_setting_stop_log_overflow();
                cfg.console_font_family = ui.get_setting_console_font().to_string();
                if let Ok(fsz) = ui.get_setting_console_font_size_str().trim().parse::<u32>() {
                    cfg.console_font_size = fsz.clamp(8, 32);
                }
                cfg.console_colorize_logs = ui.get_setting_console_colorize();
                cfg.console_auto_scroll = ui.get_setting_console_autoscroll();
                if let Ok(c) = ui.get_setting_concurrency_str().trim().parse::<usize>() {
                    cfg.download_concurrency = c.clamp(1, 32);
                }
                if let Ok(tl) = ui.get_setting_task_limit_str().trim().parse::<usize>() {
                    cfg.concurrent_task_limit = tl.clamp(1, 32);
                }
                if let Ok(rl) = ui.get_setting_retry_limit_str().trim().parse::<usize>() {
                    cfg.download_retry_limit = rl.clamp(0, 15);
                }
                if let Ok(t) = ui.get_setting_timeout_str().trim().parse::<u64>() {
                    cfg.network_timeout_secs = t.clamp(5, 300);
                }
                cfg.use_offline_meta_cache = ui.get_setting_use_offline_cache();

                // 1: MinecraftPage / MinecraftSettingsWidget
                if let Ok(w) = ui.get_setting_win_width_str().trim().parse::<u32>() {
                    cfg.window_width = w.max(640);
                }
                if let Ok(h) = ui.get_setting_win_height_str().trim().parse::<u32>() {
                    cfg.window_height = h.max(480);
                }
                cfg.start_maximized = ui.get_setting_start_maximized();
                cfg.close_after_launch = ui.get_setting_close_after_launch();
                cfg.quit_after_game_window_closed = ui.get_setting_quit_after_game_closed();
                cfg.auto_copy_screenshots = ui.get_setting_auto_copy_screenshots();
                cfg.allow_multi_instance = ui.get_setting_allow_multi_instance();
                cfg.shared_mc_config_path = ui.get_setting_shared_mc_config_path().trim().to_string();
                cfg.show_console_on_launch = ui.get_setting_show_console_on_launch();
                cfg.show_console_on_error = ui.get_setting_show_console_on_error();
                cfg.hide_console_on_exit = ui.get_setting_hide_console_on_exit();
                cfg.enable_global_datapacks = ui.get_setting_enable_global_datapacks();
                cfg.global_datapacks_path = ui.get_setting_global_datapacks_path().to_string();
                cfg.record_playtime = ui.get_setting_record_playtime();
                cfg.show_playtime_instances = ui.get_setting_show_playtime_instances();
                cfg.show_total_playtime = ui.get_setting_show_total_playtime();
                cfg.always_show_hours = ui.get_setting_always_show_hours();
                cfg.elyby_skin_mode = ui.get_setting_elyby_skin_mode();
                cfg.auth_agent_backend =
                    AuthAgentBackend::from_index(ui.get_setting_auth_backend_idx());
                cfg.auth_agent_version = ui.get_setting_auth_agent_version().to_string();
                cfg.custom_patcher_path = ui.get_setting_custom_patcher_path().to_string();
                cfg.custom_patcher_args = ui.get_setting_custom_patcher_args().to_string();
                cfg.patcher_prefetch_metadata = ui.get_setting_patcher_prefetch();
                cfg.discord_rpc_game = ui.get_setting_discord_rpc_game();
                cfg.legacy_online_fixes = ui.get_setting_legacy_online_fixes();
                cfg.force_x11_backend = ui.get_setting_force_x11();
                cfg.disable_hidpi_scaling = ui.get_setting_disable_hidpi();
                cfg.allow_non_standard_nick = ui.get_setting_allow_non_standard_nick();
                cfg.use_system_glfw = ui.get_setting_use_system_glfw();
                cfg.custom_glfw_path = ui.get_setting_custom_glfw_path().to_string();
                cfg.use_system_openal = ui.get_setting_use_system_openal();
                cfg.custom_openal_path = ui.get_setting_custom_openal_path().to_string();
                cfg.use_discrete_gpu = ui.get_setting_use_discrete_gpu();
                cfg.enable_gamemode = ui.get_setting_enable_gamemode();
                cfg.enable_mangohud = ui.get_setting_enable_mangohud();
                cfg.use_zink = ui.get_setting_use_zink();

                // 2: JavaPage / JavaSettingsWidget
                cfg.auto_detect_java = ui.get_setting_auto_detect_java();
                cfg.auto_download_java = ui.get_setting_auto_download_java();
                cfg.skip_java_compat_checks = ui.get_setting_skip_java_compat();
                cfg.skip_java_startup_prompt = ui.get_setting_skip_java_prompt();
                cfg.java_path = ui.get_setting_java_path().to_string();
                if let Ok(min_m) = ui.get_setting_min_mem_str().trim().parse::<u32>() {
                    cfg.min_memory_mb = min_m.max(8);
                }
                if let Ok(max_m) = ui.get_setting_max_mem_str().trim().parse::<u32>() {
                    cfg.max_memory_mb = max_m.max(8);
                }
                if let Ok(pg) = ui.get_setting_permgen_str().trim().parse::<u32>() {
                    cfg.permgen_mb = pg.max(4);
                }
                cfg.warn_low_memory = ui.get_setting_warn_low_mem();
                cfg.jvm_args = ui.get_setting_jvm_args().to_string();

                // 3: Custom Commands & 4: Environment
                cfg.pre_launch_cmd = ui.get_setting_pre_launch_cmd().to_string();
                cfg.wrapper_cmd = ui.get_setting_wrapper_cmd().to_string();
                cfg.post_exit_cmd = ui.get_setting_post_exit_cmd().to_string();
                cfg.env_vars = ui.get_setting_env_vars().to_string();

                // 5: Proxy & External Tools
                cfg.proxy_mode = ui.get_setting_proxy_mode();
                cfg.proxy_enabled = cfg.proxy_mode == 2 || cfg.proxy_mode == 3;
                cfg.proxy_type = if cfg.proxy_mode == 3 {
                    "SOCKS5".to_string()
                } else {
                    "HTTP".to_string()
                };
                cfg.proxy_host = ui.get_setting_proxy_host().to_string();
                if let Ok(p) = ui.get_setting_proxy_port_str().trim().parse::<u16>() {
                    cfg.proxy_port = p;
                }
                cfg.proxy_user = ui.get_setting_proxy_user().to_string();
                cfg.proxy_pass = ui.get_setting_proxy_pass().to_string();
                cfg.ext_text_editor = ui.get_setting_ext_editor().to_string();
                cfg.ext_mcedit = ui.get_setting_ext_mcedit().to_string();
                cfg.ext_jprofiler = ui.get_setting_ext_jprofiler().to_string();
                cfg.ext_visualvm = ui.get_setting_ext_visualvm().to_string();

                // 6: APIs & Repositories
                cfg.paste_service_type = ui.get_setting_paste_type().to_string();
                cfg.paste_base_url = ui.get_setting_paste_url().to_string();
                cfg.meta_url = ui.get_setting_meta_url().to_string();
                cfg.assets_server_url = ui.get_setting_assets_url().to_string();
                cfg.legacy_fml_libs_url = ui.get_setting_legacy_fml_url().to_string();
                cfg.custom_user_agent = ui.get_setting_user_agent().to_string();
                cfg.labymod_repo_url = ui.get_setting_labymod_url().to_string();
                cfg.optifine_repo_url = ui.get_setting_optifine_url().to_string();
                cfg.horizon_repo_url = ui.get_setting_horizon_url().to_string();
                cfg.custom_news_url = ui.get_setting_custom_news_url().trim().to_string();
                cfg.msa_client_id = ui.get_setting_msa_client_id().trim().to_string();
                cfg.modrinth_api_token = ui.get_setting_modrinth_token().trim().to_string();
                cfg.curseforge_api_key = ui.get_setting_cf_api_key().to_string();
                if !cfg.curseforge_api_key.trim().is_empty() {
                    cfg.curseforge_key_confirmed = true;
                }
                cfg.cf_fallback_to_modrinth = ui.get_setting_cf_fallback_modrinth();
                cfg.technic_api_key = ui.get_setting_technic_key().trim().to_string();

                save_config(&data_dir, &cfg);
                ui.set_settings_has_unsaved(false);
                tray_ctrl.set_enabled(cfg.show_tray_icon, "");
                if !cfg.discord_rpc_launcher {
                    ui.set_discord_rpc_error(false);
                }
                sync_discord_launcher_state(&discord_ctrl, &cfg, launcher_start_ts, ui.get_active_tab());
                if let Ok(new_meta) = MetaClient::from_config(&cfg) {
                    *meta_holder.lock().unwrap() = Arc::new(new_meta);
                }
                sync_ui_from_config(&ui, &cfg);
                ui.set_repositories(ModelRc::from(Rc::new(VecModel::from(default_repo_rows(
                    &cfg,
                )))));
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[Settings] All settings saved and applied.".to_string(),
            );
        });
    }

    // Unsaved settings check on leaving Settings tab
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let discord_tab = discord_ctrl.clone();
        ui.on_request_tab_switch(move |target_tab| {
            if let Some(ui) = ui_weak.upgrade() {
                if ui.get_active_tab() == 3 && target_tab != 3 {
                    let cfg = config.lock().unwrap();
                    if has_unsaved_settings(&ui, &cfg) {
                        ui.set_pending_tab_after_settings(target_tab);
                        ui.set_show_unsaved_settings_modal(true);
                        return;
                    }
                }
                ui.set_active_tab(target_tab);
                {
                    let cfg = config.lock().unwrap();
                    sync_discord_launcher_state(&discord_tab, &cfg, launcher_start_ts, target_tab);
                }
                if target_tab == 2 {
                    ui.invoke_refresh_news(ui.get_news_filter_idx());
                } else if target_tab == 1 {
                    ui.invoke_refresh_patcher_versions(ui.get_setting_auth_backend_idx());
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        ui.on_discard_unsaved_settings(move || {
            if let Some(ui) = ui_weak.upgrade() {
                let cfg = config.lock().unwrap();
                sync_ui_from_config(&ui, &cfg);
            }
        });
    }

    // Manual update of installed mods for the selected instance (Modrinth SHA-1 check)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_update_installed_mods(move || {
            let cfg_snap = config.lock().unwrap().clone();
            let Some(inst) = cfg_snap
                .instances
                .iter()
                .find(|i| Some(&i.id) == cfg_snap.selected_instance_id.as_ref())
                .cloned()
            else {
                return;
            };
            let instances_dir = cfg_snap.resolve_instances_dir(&data_dir);
            let mods_dir = instances_dir.join(&inst.id).join(".minecraft").join("mods");
            if !mods_dir.is_dir() {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    "[Mods] mods folder not found or empty.".to_string(),
                );
                return;
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_is_busy(true);
            }
            let meta = current_meta(&meta_holder);
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            let inst_id = inst.id.clone();
            let mc_ver = inst.mc_version.clone();
            let loader = inst.loader.clone();
            rt.spawn(async move {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Mods] Checking mod updates for '{}'...", inst.name),
                );
                let w_log = ui_weak.clone();
                let lb_log = log_buf.clone();
                let res = meta
                    .update_instance_mods(&mods_dir, &mc_ver, &loader, move |msg| {
                        append_log_to_ui(&w_log, &lb_log, msg);
                    })
                    .await;
                let w_done = ui_weak.clone();
                let insts_c = instances_dir.clone();
                let id_c = inst_id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w_done.upgrade() {
                        let refreshed = scan_installed_mods(&insts_c, &id_c);
                        ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(refreshed))));
                        ui.set_is_busy(false);
                    }
                });
                match res {
                    Ok(0) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        "[Mods] All installed mods are up to date.".to_string(),
                    ),
                    Ok(n) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Mods] Updated mods: {}.", n),
                    ),
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Mods] Mod update error: {}", e),
                    ),
                }
            });
        });
    }

    // 14a-2. Update Resource Packs / Shader Packs / Data Packs via Modrinth SHA-1 API
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_update_instance_assets(move |sub_str| {
            let sub = sub_str.to_string();
            let cfg_snap = config.lock().unwrap().clone();
            let Some(inst) = cfg_snap
                .instances
                .iter()
                .find(|i| Some(&i.id) == cfg_snap.selected_instance_id.as_ref())
                .cloned()
            else {
                return;
            };
            let instances_dir = cfg_snap.resolve_instances_dir(&data_dir);
            let target_dir = instances_dir.join(&inst.id).join(".minecraft").join(&sub);
            if !target_dir.is_dir() {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[{}] Folder not found or empty.", sub),
                );
                return;
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_is_busy(true);
            }
            let meta = current_meta(&meta_holder);
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            let inst_id = inst.id.clone();
            let mc_ver = inst.mc_version.clone();
            let loader = inst.loader.clone();
            rt.spawn(async move {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[{}] Checking updates for '{}'...", sub, inst.name),
                );
                let w_log = ui_weak.clone();
                let lb_log = log_buf.clone();
                let res = meta
                    .update_instance_assets(&target_dir, &sub, &mc_ver, &loader, move |msg| {
                        append_log_to_ui(&w_log, &lb_log, msg);
                    })
                    .await;
                let w_done = ui_weak.clone();
                let insts_c = instances_dir.clone();
                let id_c = inst_id.clone();
                let sub_c = sub.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w_done.upgrade() {
                        match sub_c.as_str() {
                            "resourcepacks" => {
                                let list = scan_installed_assets_default(&insts_c, &id_c, "resourcepacks");
                                ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                            }
                            "shaderpacks" => {
                                let list = scan_installed_assets_default(&insts_c, &id_c, "shaderpacks");
                                ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                            }
                            "datapacks" => {
                                let list = scan_installed_assets_default(&insts_c, &id_c, "datapacks");
                                ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                            }
                            _ => {}
                        }
                        ui.set_is_busy(false);
                    }
                });
                match res {
                    Ok(0) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[{}] All installed items are up to date.", sub),
                    ),
                    Ok(n) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[{}] Updated items: {}.", sub, n),
                    ),
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[{}] Update error: {}", sub, e),
                    ),
                }
            });
        });
    }

    // 14a-3. Refresh installed Mods / Resource Packs / Shader Packs / Data Packs (+ background icon fetch)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        ui.on_refresh_instance_assets(move |sub_str| {
            let sub = sub_str.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            if let Some(ui) = ui_weak.upgrade() {
                match sub.as_str() {
                    "mods" => {
                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "mods");
                        ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(list))));
                    }
                    "resourcepacks" => {
                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "resourcepacks");
                        ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                    }
                    "shaderpacks" => {
                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "shaderpacks");
                        ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                    }
                    "datapacks" => {
                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "datapacks");
                        ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                    }
                    _ => {}
                }
            }
            // Fetch any missing Modrinth + CurseForge icons for newly added files in the background
            let meta = current_meta(&meta_holder);
            let w_ic = ui_weak.clone();
            let cache_dir = asset_icons_cache_dir();
            let is_mod = sub == "mods";
            rt.spawn(async move {
                let dir = instances_dir.join(&inst_id).join(".minecraft").join(&sub);
                let mut missing_items: Vec<(String, PathBuf)> = Vec::new();
                let mut missing_hashes: Vec<String> = Vec::new();
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if !p.is_file() {
                            continue;
                        }
                        let Some(fnm) = p.file_name().and_then(|s| s.to_str()) else {
                            continue;
                        };
                        let low = fnm.to_lowercase();
                        let valid = if is_mod {
                            low.ends_with(".jar") || low.ends_with(".jar.disabled")
                        } else {
                            low.ends_with(".zip")
                                || low.ends_with(".zip.disabled")
                                || low.ends_with(".jar")
                                || low.ends_with(".jar.disabled")
                        };
                        if !valid || extract_icon_from_archive(&p, is_mod).is_some() {
                            continue;
                        }
                        if let Some(sha) = file_sha1_hex(&p) {
                            if !cache_dir.join(format!("{}.png", sha)).is_file()
                                && !missing_hashes.contains(&sha)
                            {
                                missing_hashes.push(sha.clone());
                                missing_items.push((sha, p));
                            }
                        }
                    }
                }
                if !missing_hashes.is_empty() {
                    let n_mr = meta
                        .fetch_modrinth_icons_by_hashes(&missing_hashes, &cache_dir)
                        .await;
                    let n_cf = meta
                        .fetch_curseforge_icons_for_files(&missing_items, &cache_dir)
                        .await;
                    if n_mr + n_cf > 0 {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w_ic.upgrade() {
                                match sub.as_str() {
                                    "mods" => {
                                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "mods");
                                        ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(list))));
                                    }
                                    "resourcepacks" => {
                                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "resourcepacks");
                                        ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                    }
                                    "shaderpacks" => {
                                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "shaderpacks");
                                        ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                    }
                                    "datapacks" => {
                                        let list = scan_installed_assets_default(&instances_dir, &inst_id, "datapacks");
                                        ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                    }
                                    _ => {}
                                }
                            }
                        });
                    }
                }
            });
        });
    }

    // 14a-4. Full Prism Launcher Asset Management Callbacks
    // (Filter/Sort, Multi-select, Bulk Enable/Disable/Delete, Add Local Files,
    //  Details Panel, Change Version, Open Page, Export List, Update Review Modal)
    let asset_selections: Arc<Mutex<std::collections::HashMap<String, std::collections::HashSet<String>>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));
    let pending_asset_updates: Arc<Mutex<(String, Vec<crate::meta::AssetUpdateCandidate>)>> =
        Arc::new(Mutex::new((String::new(), Vec::new())));

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let asset_selections = asset_selections.clone();
        ui.on_filter_instance_assets(move |sub_str, query, status_filter, sort_mode| {
            let sub = sub_str.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let sel_guard = asset_selections.lock().unwrap();
            let sel_set = sel_guard.get(&sub);
            let list = scan_installed_assets(
                &instances_dir,
                &inst_id,
                &sub,
                query.as_str(),
                status_filter,
                sort_mode.as_str(),
                sel_set,
            );
            drop(sel_guard);
            if let Some(ui) = ui_weak.upgrade() {
                apply_asset_list_to_ui(&ui, &sub, list);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let asset_selections = asset_selections.clone();
        ui.on_toggle_select_asset(move |sub_str, fname| {
            let sub = sub_str.to_string();
            let fname_s = fname.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            {
                let mut map = asset_selections.lock().unwrap();
                let set = map.entry(sub.clone()).or_default();
                if !set.remove(&fname_s) {
                    set.insert(fname_s);
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                let q = ui.get_asset_filter_query().to_string();
                let st = ui.get_asset_status_filter();
                let sort = ui.get_asset_sort_mode().to_string();
                let sel_guard = asset_selections.lock().unwrap();
                let list = scan_installed_assets(
                    &instances_dir,
                    &inst_id,
                    &sub,
                    &q,
                    st,
                    &sort,
                    sel_guard.get(&sub),
                );
                drop(sel_guard);
                apply_asset_list_to_ui(&ui, &sub, list);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let asset_selections = asset_selections.clone();
        ui.on_select_all_assets(move |sub_str, select_all| {
            let sub = sub_str.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let q = ui.get_asset_filter_query().to_string();
            let st = ui.get_asset_status_filter();
            let sort = ui.get_asset_sort_mode().to_string();
            let current = scan_installed_assets(&instances_dir, &inst_id, &sub, &q, st, &sort, None);
            {
                let mut map = asset_selections.lock().unwrap();
                let set = map.entry(sub.clone()).or_default();
                set.clear();
                if select_all {
                    for item in &current {
                        set.insert(item.filename.to_string());
                    }
                }
            }
            let sel_guard = asset_selections.lock().unwrap();
            let list = scan_installed_assets(
                &instances_dir,
                &inst_id,
                &sub,
                &q,
                st,
                &sort,
                sel_guard.get(&sub),
            );
            drop(sel_guard);
            apply_asset_list_to_ui(&ui, &sub, list);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let asset_selections = asset_selections.clone();
        ui.on_bulk_toggle_assets(move |sub_str, enable| {
            let sub = sub_str.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let dir = instances_dir.join(&inst_id).join(".minecraft").join(&sub);
            let q = ui.get_asset_filter_query().to_string();
            let st = ui.get_asset_status_filter();
            let sort = ui.get_asset_sort_mode().to_string();

            let mut map = asset_selections.lock().unwrap();
            let selected = map.entry(sub.clone()).or_default();
            let targets: Vec<String> = if !selected.is_empty() {
                selected.iter().cloned().collect()
            } else {
                scan_installed_assets(&instances_dir, &inst_id, &sub, &q, st, &sort, None)
                    .into_iter()
                    .map(|i| i.filename.to_string())
                    .collect()
            };

            let mut updated_selected = std::collections::HashSet::new();
            let had_sel = !selected.is_empty();
            for fname in targets {
                let is_disabled = fname.ends_with(".disabled");
                let new_name = if enable && is_disabled {
                    fname.trim_end_matches(".disabled").to_string()
                } else if !enable && !is_disabled {
                    format!("{}.disabled", fname)
                } else {
                    fname.clone()
                };
                if new_name != fname {
                    let _ = std::fs::rename(dir.join(&fname), dir.join(&new_name));
                }
                if had_sel {
                    updated_selected.insert(new_name);
                }
            }
            if had_sel {
                *selected = updated_selected;
            }
            let list = scan_installed_assets(
                &instances_dir,
                &inst_id,
                &sub,
                &q,
                st,
                &sort,
                Some(selected),
            );
            drop(map);
            apply_asset_list_to_ui(&ui, &sub, list);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let asset_selections = asset_selections.clone();
        let log_buf = log_buf.clone();
        ui.on_bulk_delete_assets(move |sub_str| {
            let sub = sub_str.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let dir = instances_dir.join(&inst_id).join(".minecraft").join(&sub);
            let targets: Vec<String> = {
                let mut map = asset_selections.lock().unwrap();
                let set = map.entry(sub.clone()).or_default();
                let v: Vec<String> = set.iter().cloned().collect();
                set.clear();
                v
            };
            let mut removed = 0usize;
            for fname in targets {
                let target = dir.join(&fname);
                let ok = if target.is_dir() {
                    std::fs::remove_dir_all(&target).is_ok()
                } else {
                    std::fs::remove_file(&target).is_ok()
                };
                if ok {
                    removed += 1;
                }
            }
            if removed > 0 {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[{}] Deleted {} selected item(s).", sub, removed),
                );
            }
            if let Some(ui) = ui_weak.upgrade() {
                let q = ui.get_asset_filter_query().to_string();
                let st = ui.get_asset_status_filter();
                let sort = ui.get_asset_sort_mode().to_string();
                let list = scan_installed_assets(&instances_dir, &inst_id, &sub, &q, st, &sort, None);
                apply_asset_list_to_ui(&ui, &sub, list);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_add_local_assets(move |sub_str| {
            let sub = sub_str.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let ui_w = ui_weak.clone();
            let log_b = log_buf.clone();
            std::thread::spawn(move || {
                let (title, label, exts): (&str, &str, &[&str]) = match sub.as_str() {
                    "mods" => ("Выберите файлы модов (.jar)", "Mod JARs", &["jar"]),
                    "resourcepacks" => ("Выберите ресурспаки (.zip)", "Resource Packs", &["zip"]),
                    "shaderpacks" => ("Выберите шейдерпаки (.zip)", "Shader Packs", &["zip"]),
                    "datapacks" => ("Выберите датапаки (.zip)", "Data Packs", &["zip"]),
                    _ => ("Выберите файлы", "Archives", &["zip", "jar"]),
                };
                let picked = fs_dialogs::pick_native_files_multi(
                    i18n::translate_current(title),
                    label,
                    exts,
                );
                if picked.is_empty() {
                    return;
                }
                let target_dir = instances_dir.join(&inst_id).join(".minecraft").join(&sub);
                let _ = std::fs::create_dir_all(&target_dir);
                let mut copied = 0usize;
                for src_str in picked {
                    let src = PathBuf::from(&src_str);
                    if let Some(fname) = src.file_name() {
                        if std::fs::copy(&src, target_dir.join(fname)).is_ok() {
                            copied += 1;
                        }
                    }
                }
                if copied > 0 {
                    append_log_to_ui(
                        &ui_w,
                        &log_b,
                        format!("[{}] Added {} local file(s).", sub, copied),
                    );
                    let insts_c = instances_dir.clone();
                    let id_c = inst_id.clone();
                    let sub_c = sub.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = ui_w.upgrade() {
                            let q = ui.get_asset_filter_query().to_string();
                            let st = ui.get_asset_status_filter();
                            let sort = ui.get_asset_sort_mode().to_string();
                            let list = scan_installed_assets(&insts_c, &id_c, &sub_c, &q, st, &sort, None);
                            apply_asset_list_to_ui(&ui, &sub_c, list);
                        }
                    });
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_inspect_asset(move |sub_str, fname| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let fname_s = fname.to_string();
            if ui.get_asset_sel_filename().as_str() == fname_s {
                ui.set_asset_sel_filename("".into());
                return;
            }
            let model = match sub_str.as_str() {
                "mods" => ui.get_installed_mods(),
                "resourcepacks" => ui.get_resource_packs(),
                "shaderpacks" => ui.get_shader_packs(),
                "datapacks" => ui.get_data_packs(),
                _ => return,
            };
            for i in 0..model.row_count() {
                if let Some(item) = model.row_data(i) {
                    if item.filename.as_str() == fname_s {
                        ui.set_asset_sel_filename(item.filename);
                        ui.set_asset_sel_name(item.display_name);
                        ui.set_asset_sel_version(item.version);
                        ui.set_asset_sel_authors(item.authors);
                        ui.set_asset_sel_description(item.description);
                        ui.set_asset_sel_homepage(item.homepage);
                        ui.set_asset_sel_loader(item.loader_tag);
                        ui.set_asset_sel_size(item.size_str);
                        ui.set_asset_sel_modified(item.modified_str);
                        ui.set_asset_sel_enabled(item.enabled);
                        ui.set_asset_sel_has_icon(item.has_icon);
                        ui.set_asset_sel_icon(item.icon);
                        break;
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_change_asset_version(move |sub_str, fname| {
            let sub = sub_str.to_string();
            let fname_s = fname.to_string();
            let (inst_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .or_else(|| cfg.instances.first())
                    .cloned();
                (inst, cfg.resolve_instances_dir(&data_dir))
            };
            let Some(inst) = inst_opt else {
                return;
            };
            let file_path = instances_dir
                .join(&inst.id)
                .join(".minecraft")
                .join(&sub)
                .join(&fname_s);
            if !file_path.is_file() {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Versions] Cannot identify directory or missing file: {}", fname_s),
                );
                return;
            }
            let kind_tag = match sub.as_str() {
                "mods" => "mod",
                "resourcepacks" => "resourcepack",
                "shaderpacks" => "shader",
                "datapacks" => "datapack",
                _ => "mod",
            }
            .to_string();
            let meta = current_meta(&meta_holder);
            let ui_w = ui_weak.clone();
            let log_b = log_buf.clone();
            let mc_filter = inst.mc_version.clone();

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_vp_kind(kind_tag.clone().into());
                ui.set_vp_project_id("".into());
                ui.set_vp_project_title(fname_s.clone().into());
                ui.set_vp_provider(i18n::translate_current("Поиск на Modrinth / CurseForge...").into());
                ui.set_vp_replace_filename(fname_s.clone().into());
                ui.set_vp_current_version_id("".into());
                ui.set_vp_loading(true);
                ui.set_vp_versions(ModelRc::from(Rc::new(VecModel::<UiAssetVersion>::default())));
                ui.set_show_version_picker_modal(true);
            }

            rt.spawn(async move {
                match meta.identify_installed_asset(&file_path).await {
                    Ok(ident) => {
                        let prov = ident.provider.clone();
                        let pid = ident.project_id.clone();
                        let title = ident.title.clone();
                        let cur_vid = ident.current_version_id.clone();
                        let w1 = ui_w.clone();
                        let pid_u = pid.clone();
                        let title_u = title.clone();
                        let prov_u = prov.clone();
                        let cur_u = cur_vid.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w1.upgrade() {
                                ui.set_vp_project_id(pid_u.into());
                                ui.set_vp_project_title(title_u.into());
                                ui.set_vp_provider(prov_u.into());
                                ui.set_vp_current_version_id(cur_u.into());
                            }
                        });
                        match meta.fetch_project_versions(&prov, &pid, Some(mc_filter.as_str())).await {
                            Ok(vers) => {
                                let w2 = ui_w.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = w2.upgrade() {
                                        let ui_vers: Vec<UiAssetVersion> = vers
                                            .into_iter()
                                            .map(|v| UiAssetVersion {
                                                id: v.id.into(),
                                                name: v.name.into(),
                                                version_number: v.version_number.into(),
                                                mc_versions: v.mc_versions.into(),
                                                loaders: v.loaders.into(),
                                                release_type: v.release_type.into(),
                                                date: v.date.into(),
                                                filename: v.filename.into(),
                                                download_url: v.download_url.into(),
                                            })
                                            .collect();
                                        ui.set_vp_versions(ModelRc::from(Rc::new(VecModel::from(ui_vers))));
                                        ui.set_vp_loading(false);
                                    }
                                });
                            }
                            Err(e) => {
                                let w2 = ui_w.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(ui) = w2.upgrade() {
                                        ui.set_vp_loading(false);
                                    }
                                });
                                append_log_to_ui(
                                    &ui_w,
                                    &log_b,
                                    format!("[Versions] Failed to fetch versions for '{}': {}", title, e),
                                );
                            }
                        }
                    }
                    Err(e) => {
                        let msg = format!("{}", e);
                        let msg_ui = msg.clone();
                        let w2 = ui_w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w2.upgrade() {
                                ui.set_vp_loading(false);
                                ui.set_vp_provider(msg_ui.clone().into());
                                ui.set_status_is_error(true);
                                ui.set_status_text(msg_ui.into());
                            }
                        });
                        append_log_to_ui(&ui_w, &log_b, format!("[Versions] {}: {}", fname_s, msg));
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_open_asset_page(move |sub_str, fname, homepage| {
            let hp = homepage.trim().to_string();
            if hp.starts_with("http://") || hp.starts_with("https://") {
                let _ = open::that(&hp);
                return;
            }
            let sub = sub_str.to_string();
            let fname_s = fname.to_string();
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let file_path = instances_dir
                .join(&inst_id)
                .join(".minecraft")
                .join(&sub)
                .join(&fname_s);
            if !file_path.is_file() {
                return;
            }
            let meta = current_meta(&meta_holder);
            let ui_w = ui_weak.clone();
            let log_b = log_buf.clone();
            rt.spawn(async move {
                match meta.identify_installed_asset(&file_path).await {
                    Ok(ident) => {
                        let url = if ident.provider == "CurseForge" {
                            format!("https://www.curseforge.com/projects/{}", ident.project_id)
                        } else {
                            format!("https://modrinth.com/project/{}", ident.project_id)
                        };
                        let _ = open::that(&url);
                    }
                    Err(e) => {
                        let msg = format!("{}: {}", fname_s, e);
                        let msg_ui = msg.clone();
                        let w_err = ui_w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w_err.upgrade() {
                                ui.set_status_is_error(false);
                                ui.set_status_text(msg_ui.into());
                            }
                        });
                        append_log_to_ui(&ui_w, &log_b, format!("[Open Page] {}", msg));
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_export_asset_list(move |sub_str| {
            let sub = sub_str.to_string();
            let (inst_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .cloned();
                (inst, cfg.resolve_instances_dir(&data_dir))
            };
            let Some(inst) = inst_opt else {
                return;
            };
            let items = scan_installed_assets_default(&instances_dir, &inst.id, &sub);
            let mut md = format!(
                "# {} — {} ({} items)\n\n",
                inst.name,
                sub,
                items.len()
            );
            for it in &items {
                let status = if it.enabled { "enabled" } else { "disabled" };
                if !it.version.is_empty() {
                    md.push_str(&format!(
                        "- **{}** (`{}`) — `{}` [{}]\n",
                        it.display_name, it.version, it.filename, status
                    ));
                } else {
                    md.push_str(&format!(
                        "- **{}** — `{}` [{}]\n",
                        it.display_name, it.filename, status
                    ));
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.invoke_copy_to_clipboard_native(md.into());
                ui.set_status_is_error(false);
                ui.set_status_text(
                    format!(
                        "{}: {} ({})",
                        i18n::translate_current("Список скопирован в буфер обмена"),
                        sub,
                        items.len()
                    )
                    .into(),
                );
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Export] Copied {} list ({} items) to clipboard.", sub, items.len()),
            );
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        let pending_updates = pending_asset_updates.clone();
        ui.on_check_asset_updates_modal(move |sub_str| {
            let sub = sub_str.to_string();
            let cfg_snap = config.lock().unwrap().clone();
            let Some(inst) = cfg_snap
                .instances
                .iter()
                .find(|i| Some(&i.id) == cfg_snap.selected_instance_id.as_ref())
                .cloned()
            else {
                return;
            };
            let instances_dir = cfg_snap.resolve_instances_dir(&data_dir);
            let target_dir = instances_dir.join(&inst.id).join(".minecraft").join(&sub);

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_asset_update_sub(sub.clone().into());
                ui.set_asset_update_loading(true);
                ui.set_asset_update_applying(false);
                ui.set_asset_update_summary(
                    format!("{} • MC {}", inst.name, inst.mc_version).into(),
                );
                ui.set_asset_update_items(ModelRc::from(Rc::new(VecModel::<UiAssetUpdateItem>::default())));
                ui.set_asset_update_selected_count(0);
                ui.set_show_asset_update_modal(true);
            }

            let meta = current_meta(&meta_holder);
            let ui_w = ui_weak.clone();
            let log_b = log_buf.clone();
            let pending_c = pending_updates.clone();
            let mc_ver = inst.mc_version.clone();
            let loader = inst.loader.clone();

            rt.spawn(async move {
                match meta.check_asset_updates(&target_dir, &sub, &mc_ver, &loader).await {
                    Ok(report) => {
                        let count = report.updates.len();
                        let ui_items: Vec<UiAssetUpdateItem> = report
                            .updates
                            .iter()
                            .map(|u| UiAssetUpdateItem {
                                old_filename: u.old_filename.clone().into(),
                                display_name: u.display_name.clone().into(),
                                provider: u.provider.clone().into(),
                                current_version: u.current_version.clone().into(),
                                new_version: u.new_version.clone().into(),
                                release_type: u.release_type.clone().into(),
                                selected: true,
                            })
                            .collect();
                        {
                            let mut guard = pending_c.lock().unwrap();
                            *guard = (sub.clone(), report.updates);
                        }
                        let summary = format!(
                            "{}: {} • {}: {} • {}: {}",
                            i18n::translate_current("Обновлений"),
                            count,
                            i18n::translate_current("Актуально"),
                            report.up_to_date,
                            i18n::translate_current("Локальных"),
                            report.unrecognized
                        );
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_w.upgrade() {
                                ui.set_asset_update_items(ModelRc::from(Rc::new(VecModel::from(ui_items))));
                                ui.set_asset_update_selected_count(count as i32);
                                ui.set_asset_update_summary(summary.into());
                                ui.set_asset_update_loading(false);
                            }
                        });
                    }
                    Err(e) => {
                        let err = format!("{}", e);
                        let err_ui = err.clone();
                        let w_err = ui_w.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w_err.upgrade() {
                                ui.set_asset_update_loading(false);
                                ui.set_asset_update_summary(err_ui.into());
                            }
                        });
                        append_log_to_ui(
                            &ui_w,
                            &log_b,
                            format!("[Update Check] Error ({}): {}", sub, err),
                        );
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_update_candidate(move |idx| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let model = ui.get_asset_update_items();
            let mut items = Vec::with_capacity(model.row_count());
            let mut sel_count = 0i32;
            for i in 0..model.row_count() {
                if let Some(mut it) = model.row_data(i) {
                    if i as i32 == idx {
                        it.selected = !it.selected;
                    }
                    if it.selected {
                        sel_count += 1;
                    }
                    items.push(it);
                }
            }
            ui.set_asset_update_items(ModelRc::from(Rc::new(VecModel::from(items))));
            ui.set_asset_update_selected_count(sel_count);
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_select_all_update_candidates(move |val| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let model = ui.get_asset_update_items();
            let mut items = Vec::with_capacity(model.row_count());
            for i in 0..model.row_count() {
                if let Some(mut it) = model.row_data(i) {
                    it.selected = val;
                    items.push(it);
                }
            }
            let sel_count = if val { items.len() as i32 } else { 0 };
            ui.set_asset_update_items(ModelRc::from(Rc::new(VecModel::from(items))));
            ui.set_asset_update_selected_count(sel_count);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let meta_holder = meta_holder.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        let pending_updates = pending_asset_updates.clone();
        ui.on_apply_selected_updates(move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let model = ui.get_asset_update_items();
            let mut chosen_files = std::collections::HashSet::new();
            for i in 0..model.row_count() {
                if let Some(it) = model.row_data(i) {
                    if it.selected {
                        chosen_files.insert(it.old_filename.to_string());
                    }
                }
            }
            if chosen_files.is_empty() {
                return;
            }
            let (sub, selected_candidates): (String, Vec<crate::meta::AssetUpdateCandidate>) = {
                let guard = pending_updates.lock().unwrap();
                let list = guard
                    .1
                    .iter()
                    .filter(|c| chosen_files.contains(&c.old_filename))
                    .cloned()
                    .collect();
                (guard.0.clone(), list)
            };
            if selected_candidates.is_empty() {
                return;
            }
            let (sel_id_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                (
                    cfg.selected_instance_id.clone(),
                    cfg.resolve_instances_dir(&data_dir),
                )
            };
            let Some(inst_id) = sel_id_opt else {
                return;
            };
            let target_dir = instances_dir.join(&inst_id).join(".minecraft").join(&sub);
            ui.set_asset_update_applying(true);

            let meta = current_meta(&meta_holder);
            let ui_w = ui_weak.clone();
            let log_b = log_buf.clone();
            rt.spawn(async move {
                let w_log = ui_w.clone();
                let lb_log = log_b.clone();
                let res = meta
                    .apply_selected_asset_updates(&target_dir, &selected_candidates, move |msg| {
                        append_log_to_ui(&w_log, &lb_log, msg);
                    })
                    .await;
                let w_done = ui_w.clone();
                let insts_c = instances_dir.clone();
                let id_c = inst_id.clone();
                let sub_c = sub.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w_done.upgrade() {
                        let q = ui.get_asset_filter_query().to_string();
                        let st = ui.get_asset_status_filter();
                        let sort = ui.get_asset_sort_mode().to_string();
                        let list = scan_installed_assets(&insts_c, &id_c, &sub_c, &q, st, &sort, None);
                        apply_asset_list_to_ui(&ui, &sub_c, list);
                        ui.set_asset_update_applying(false);
                        ui.set_show_asset_update_modal(false);
                        if let Ok(n) = res {
                            ui.set_status_is_error(false);
                            ui.set_status_text(
                                format!(
                                    "{}: {}",
                                    i18n::translate_current("Обновлено элементов"),
                                    n
                                )
                                .into(),
                            );
                        }
                    }
                });
            });
        });
    }

    // 14b. Configurable Folders: Browse, Open, Reset & Test Java Path (FreesmLauncher!)
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_browse_directory(move |field_key| {
            let key = field_key.to_string();
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                if let Some(chosen) = pick_native_directory("Выберите папку")
                {
                    let w = ui_weak.clone();
                    let chosen_c = chosen.clone();
                    let key_c = key.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            match key_c.as_str() {
                                "data_root" => ui.set_setting_data_root_dir(chosen_c.into()),
                                "instances" => ui.set_setting_instances_dir(chosen_c.into()),
                                "mods" => ui.set_setting_mods_dir(chosen_c.into()),
                                "icons" => ui.set_setting_icons_dir(chosen_c.into()),
                                "java" => ui.set_setting_java_dir(chosen_c.into()),
                                "skins" => ui.set_setting_skins_dir(chosen_c.into()),
                                "assets" => ui.set_setting_assets_dir(chosen_c.into()),
                                "libraries" => ui.set_setting_libraries_dir(chosen_c.into()),
                                "exports" => ui.set_setting_exports_dir(chosen_c.into()),
                                "global_datapacks" => {
                                    ui.set_setting_global_datapacks_path(chosen_c.into())
                                }
                                "migrate_launcher" => ui.set_migrate_launcher_path(chosen_c.into()),
                                _ => {}
                            }
                        }
                    });
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Folders] Selected path ({}): {} (click Save)", key, chosen),
                    );
                } else {
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        "[Folders] Folder selection dialog cancelled (or enter the path manually).".to_string(),
                    );
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_browse_file(move |field_key| {
            let key = field_key.to_string();
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                if let Some(chosen) = pick_native_file("Выберите файл", false)
                {
                    let w = ui_weak.clone();
                    let chosen_c = chosen.clone();
                    let key_c = key.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            match key_c.as_str() {
                                "cat_pack" => {
                                    ui.set_setting_cat_custom_path(chosen_c.clone().into());
                                    ui.set_setting_enable_cat_pack(true);
                                    ui.set_setting_cat_preset(5);
                                    if let Some(img) = load_slint_image_any(std::path::Path::new(&chosen_c)) {
                                        ui.set_cat_pack_image(img);
                                        ui.set_has_cat_image(true);
                                    }
                                }
                                "bg_launcher" => {
                                    ui.set_setting_bg_launcher_path(chosen_c.clone().into());
                                    ui.set_setting_enable_custom_bg(true);
                                    if let Some(img) = load_slint_image_any(std::path::Path::new(&chosen_c)) {
                                        ui.set_custom_bg_launcher_image(img);
                                        ui.set_has_launcher_bg_image(true);
                                    } else {
                                        ui.set_has_launcher_bg_image(false);
                                    }
                                }
                                "bg_instances" => {
                                    ui.set_setting_bg_instances_path(chosen_c.clone().into());
                                    ui.set_setting_enable_custom_bg(true);
                                    if let Some(img) = load_slint_image_any(std::path::Path::new(&chosen_c)) {
                                        ui.set_custom_bg_instances_image(img);
                                        ui.set_has_instances_bg_image(true);
                                    } else {
                                        ui.set_has_instances_bg_image(false);
                                    }
                                }
                                "import_archive" => ui.set_import_archive_path(chosen_c.into()),
                                "shared_mc_config" => ui.set_setting_shared_mc_config_path(chosen_c.into()),
                                "glfw" => ui.set_setting_custom_glfw_path(chosen_c.into()),
                                "openal" => ui.set_setting_custom_openal_path(chosen_c.into()),
                                "patcher" => ui.set_setting_custom_patcher_path(chosen_c.into()),
                                "custom_loader" => ui.set_edit_custom_loader_path(chosen_c.into()),
                                "java" => ui.set_setting_java_path(chosen_c.into()),
                                "ext_editor" => ui.set_setting_ext_editor(chosen_c.into()),
                                "ext_mcedit" => ui.set_setting_ext_mcedit(chosen_c.into()),
                                "ext_jprofiler" => ui.set_setting_ext_jprofiler(chosen_c.into()),
                                "ext_visualvm" => ui.set_setting_ext_visualvm(chosen_c.into()),
                                _ => {}
                            }
                        }
                    });
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[File] Selected file ({}): {}", key, chosen),
                    );
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_open_configured_folder(move |field_key| {
            let mut tmp_cfg = config.lock().unwrap().clone();
            if let Some(ui) = ui_weak.upgrade() {
                tmp_cfg.data_root_dir = ui.get_setting_data_root_dir().trim().to_string();
                tmp_cfg.instances_dir = ui.get_setting_instances_dir().trim().to_string();
                tmp_cfg.mods_dir = ui.get_setting_mods_dir().trim().to_string();
                tmp_cfg.icons_dir = ui.get_setting_icons_dir().trim().to_string();
                tmp_cfg.java_dir = ui.get_setting_java_dir().trim().to_string();
                tmp_cfg.skins_dir = ui.get_setting_skins_dir().trim().to_string();
                tmp_cfg.assets_dir = ui.get_setting_assets_dir().trim().to_string();
                tmp_cfg.libraries_dir = ui.get_setting_libraries_dir().trim().to_string();
                tmp_cfg.exports_dir = ui.get_setting_exports_dir().trim().to_string();
            }
            let target = match field_key.as_str() {
                "data_root" => tmp_cfg.effective_data_root(&data_dir),
                "instances" => tmp_cfg.resolve_instances_dir(&data_dir),
                "mods" => tmp_cfg.resolve_mods_dir(&data_dir),
                "icons" => tmp_cfg.resolve_icons_dir(&data_dir),
                "icons_packs" => {
                    let p = tmp_cfg.resolve_icon_packs_dir(&data_dir);
                    crate::ui_icons::ensure_packs_readme(&p);
                    p
                }
                "java" => tmp_cfg.resolve_java_dir(&data_dir),
                "skins" => tmp_cfg.resolve_skins_dir(&data_dir),
                "assets" => tmp_cfg.resolve_assets_dir(&data_dir),
                "libraries" => tmp_cfg.resolve_libraries_dir(&data_dir),
                "exports" => tmp_cfg.resolve_exports_dir(&data_dir),
                "themes" => tmp_cfg.effective_data_root(&data_dir).join("themes"),
                "cats" => tmp_cfg.effective_data_root(&data_dir).join("cats"),
                "instance_icons" => tmp_cfg.resolve_instance_icons_dir(&data_dir),
                "logs" => tmp_cfg.effective_data_root(&data_dir).join("logs"),
                _ => tmp_cfg.effective_data_root(&data_dir),
            };
            let _ = std::fs::create_dir_all(&target);
            let _ = open::that(&target);
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Folders] Opened folder: {}", target.display()),
            );
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_reset_folder_paths(move || {
            let mut cfg = config.lock().unwrap();
            cfg.reset_folder_paths();
            save_config(&data_dir, &cfg);
            if let Some(ui) = ui_weak.upgrade() {
                sync_ui_from_config(&ui, &cfg);
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                "[Folders] Storage paths reset to defaults.".to_string(),
            );
        });
    }
    {
        let ui_weak = ui.as_weak();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_test_java_path(move || {
            let java_cmd = ui_weak
                .upgrade()
                .map(|u| u.get_setting_java_path().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "java".to_string());
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                let res = std::process::Command::new(&java_cmd).arg("-version").output();
                let msg = match res {
                    Ok(out) => {
                        let combined = format!(
                            "{}{}",
                            String::from_utf8_lossy(&out.stderr),
                            String::from_utf8_lossy(&out.stdout)
                        );
                        let first_line = combined
                            .lines()
                            .map(|l| l.trim())
                            .find(|l| !l.is_empty())
                            .unwrap_or("Java отвечает");
                        if out.status.success() {
                            format!("✓ Java работает: {}", first_line)
                        } else {
                            format!("✗ Ошибка запуска Java: {}", first_line)
                        }
                    }
                    Err(e) => format!("✗ Не удалось запустить «{}»: {}", java_cmd, e),
                };
                let w = ui_weak.clone();
                let m_ui = msg.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_java_test_result(m_ui.into());
                    }
                });
                append_log_to_ui(&ui_weak, &log_buf, format!("[Java Test] {}", msg));
            });
        });
    }

    // 15. Console Filter, Copy, Upload (mclo.gs), Clear
    {
        let ui_weak = ui.as_weak();
        let log_buf = log_buf.clone();
        ui.on_set_console_filter(move |filter_idx| {
            if let Some(ui) = ui_weak.upgrade() {
                let text = {
                    let buf = log_buf.lock().unwrap();
                    render_filtered_log(&buf, filter_idx)
                };
                ui.set_console_log(SharedString::from(text));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_backup_world(move |folder| {
            let (instances_dir, sel_id) = {
                let cfg = config.lock().unwrap();
                let Some(id) = cfg.selected_instance_id.clone() else { return; };
                (cfg.resolve_instances_dir(&data_dir), id)
            };
            let mc_dir = instances_dir.join(&sel_id).join(".minecraft");
            match worlds::backup_world(&mc_dir, folder.as_str()) {
                Ok(zip_path) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        let list = build_ui_worlds_list(&instances_dir, &sel_id);
                        ui.set_worlds_list(ModelRc::from(Rc::new(VecModel::from(list))));
                        ui.set_status_is_error(false);
                        ui.set_status_text(SharedString::from(format!(
                            "Backup created: {}",
                            zip_path.file_name().and_then(|n| n.to_str()).unwrap_or("world.zip")
                        )));
                    }
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Worlds] Created backup for '{}': {:?}", folder, zip_path),
                    );
                }
                Err(e) => append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Worlds] Backup error for '{}': {}", folder, e),
                ),
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_restore_world_backup(move |folder| {
            let (instances_dir, sel_id) = {
                let cfg = config.lock().unwrap();
                let Some(id) = cfg.selected_instance_id.clone() else { return; };
                (cfg.resolve_instances_dir(&data_dir), id)
            };
            let mc_dir = instances_dir.join(&sel_id).join(".minecraft");
            match worlds::restore_latest_world_backup(&mc_dir, folder.as_str()) {
                Ok(bak_name) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        let list = build_ui_worlds_list(&instances_dir, &sel_id);
                        ui.set_worlds_list(ModelRc::from(Rc::new(VecModel::from(list))));
                        ui.set_status_is_error(false);
                        ui.set_status_text(SharedString::from(format!(
                            "Restored world '{}' from {}",
                            folder, bak_name
                        )));
                    }
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Worlds] Restored '{}' from {}", folder, bak_name),
                    );
                }
                Err(e) => append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Worlds] Restore error for '{}': {}", folder, e),
                ),
            }
        });
    }
    {
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_open_world_datapacks(move |folder| {
            let cfg = config.lock().unwrap();
            let Some(sel_id) = cfg.selected_instance_id.as_ref() else { return; };
            let dp_dir = cfg
                .resolve_instances_dir(&data_dir)
                .join(sel_id)
                .join(".minecraft")
                .join("saves")
                .join(folder.as_str())
                .join("datapacks");
            let _ = std::fs::create_dir_all(&dp_dir);
            let _ = open::that(&dp_dir);
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_play_world(move |folder| {
            {
                let mut cfg = config.lock().unwrap();
                let sel_id = cfg.selected_instance_id.clone();
                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == sel_id.as_ref())
                {
                    inst.enable_auto_join = true;
                    inst.quick_play_world = folder.to_string();
                    inst.quick_play_server.clear();
                }
                save_config(&data_dir, &cfg);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.invoke_launch_selected_instance(false);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_add_server_entry(move |name, ip| {
            let ip_trim = ip.trim().to_string();
            if ip_trim.is_empty() {
                return;
            }
            let name_trim = if name.trim().is_empty() {
                ip_trim.clone()
            } else {
                name.trim().to_string()
            };
            let (instances_dir, sel_id) = {
                let cfg = config.lock().unwrap();
                let Some(id) = cfg.selected_instance_id.clone() else { return; };
                (cfg.resolve_instances_dir(&data_dir), id)
            };
            let mc_dir = instances_dir.join(&sel_id).join(".minecraft");
            let mut list = worlds::load_servers_dat(&mc_dir);
            list.push(worlds::ServerEntry {
                name: name_trim.clone(),
                ip: ip_trim.clone(),
                icon_b64: None,
                accept_textures: None,
            });
            match worlds::save_servers_dat(&mc_dir, &list) {
                Ok(()) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        let ui_list = build_ui_servers_list(&instances_dir, &sel_id);
                        ui.set_servers_list(ModelRc::from(Rc::new(VecModel::from(ui_list))));
                    }
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Servers] Added server '{}' ({})", name_trim, ip_trim),
                    );
                }
                Err(e) => append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Servers] Failed to save servers.dat: {}", e),
                ),
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_delete_server_entry(move |idx| {
            let (instances_dir, sel_id) = {
                let cfg = config.lock().unwrap();
                let Some(id) = cfg.selected_instance_id.clone() else { return; };
                (cfg.resolve_instances_dir(&data_dir), id)
            };
            let mc_dir = instances_dir.join(&sel_id).join(".minecraft");
            let mut list = worlds::load_servers_dat(&mc_dir);
            let i = idx as usize;
            if i < list.len() {
                let removed = list.remove(i);
                if let Err(e) = worlds::save_servers_dat(&mc_dir, &list) {
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Servers] Failed to save servers.dat: {}", e),
                    );
                    return;
                }
                if let Some(ui) = ui_weak.upgrade() {
                    let ui_list = build_ui_servers_list(&instances_dir, &sel_id);
                    ui.set_servers_list(ModelRc::from(Rc::new(VecModel::from(ui_list))));
                }
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Servers] Removed server '{}' ({})", removed.name, removed.ip),
                );
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_join_server_entry(move |ip| {
            let ip_trim = ip.trim().to_string();
            if ip_trim.is_empty() {
                return;
            }
            {
                let mut cfg = config.lock().unwrap();
                let sel_id = cfg.selected_instance_id.clone();
                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == sel_id.as_ref())
                {
                    inst.enable_auto_join = true;
                    inst.quick_play_server = ip_trim;
                    inst.quick_play_world.clear();
                }
                save_config(&data_dir, &cfg);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.invoke_launch_selected_instance(false);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_dismiss_crash_banner(move || {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_crash_banner_visible(false);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        let last_crash_report = last_crash_report.clone();
        ui.on_apply_crash_fix(move || {
            let Some((inst_id, report)) = last_crash_report.lock().unwrap().clone() else {
                return;
            };
            use crate::crash_analyzer::CrashFixAction;
            match report.action {
                CrashFixAction::IncreaseRam { suggested_mb } => {
                    let mut cfg = config.lock().unwrap();
                    let default_max_mb = cfg.max_memory_mb;
                    if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
                        let cur = inst
                            .custom_max_memory_mb
                            .unwrap_or(default_max_mb)
                            .max(1024);
                        let next_mb = (cur + 2048).max(suggested_mb).min(32768);
                        inst.override_memory = true;
                        inst.custom_max_memory_mb = Some(next_mb);
                        save_config(&data_dir, &cfg);
                        if let Some(ui) = ui_weak.upgrade() {
                            sync_ui_from_config(&ui, &cfg);
                            ui.set_crash_banner_visible(false);
                            ui.set_status_is_error(false);
                            ui.set_status_text(SharedString::from(format!(
                                "RAM limit increased to {} MB",
                                next_mb
                            )));
                        }
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Crash Fix] Increased max RAM for '{}' to {} MB.", inst_id, next_mb),
                        );
                    }
                }
                CrashFixAction::SwitchJava { required_major } => {
                    let mut cfg = config.lock().unwrap();
                    if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
                        inst.override_java = false;
                        inst.custom_java_path = None;
                        save_config(&data_dir, &cfg);
                        if let Some(ui) = ui_weak.upgrade() {
                            sync_ui_from_config(&ui, &cfg);
                            ui.set_crash_banner_visible(false);
                            ui.set_status_is_error(false);
                            ui.set_status_text(SharedString::from(format!(
                                "Java reset to auto (requires Java {}+)",
                                required_major
                            )));
                        }
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!(
                                "[Crash Fix] Reset Java override to auto-managed (Java {}+).",
                                required_major
                            ),
                        );
                    }
                }
                CrashFixAction::DisableMod { mod_hint } => {
                    let mods_dir = {
                        let cfg = config.lock().unwrap();
                        cfg.resolve_instances_dir(&data_dir)
                            .join(&inst_id)
                            .join(".minecraft")
                            .join("mods")
                    };
                    let needle = mod_hint
                        .to_lowercase()
                        .replace(".jar", "")
                        .replace('_', "-");
                    let mut disabled_name: Option<String> = None;
                    if let Ok(entries) = std::fs::read_dir(&mods_dir) {
                        for e in entries.flatten() {
                            let fname = e.file_name().to_string_lossy().to_string();
                            let low = fname.to_lowercase().replace('_', "-");
                            if low.ends_with(".jar") && low.contains(&needle) {
                                let new_path = e.path().with_file_name(format!("{}.disabled", fname));
                                if std::fs::rename(e.path(), &new_path).is_ok() {
                                    disabled_name = Some(fname);
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_crash_banner_visible(false);
                        if let Some(fname) = disabled_name {
                            ui.set_status_is_error(false);
                            ui.set_status_text(SharedString::from(format!(
                                "Disabled mod: {}",
                                fname
                            )));
                            append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Crash Fix] Disabled mod '{}'.", fname),
                            );
                        } else {
                            ui.set_active_tab(5);
                            ui.set_edit_subtab(2);
                            ui.set_status_text(SharedString::from(format!(
                                "Open Mods tab to inspect '{}'",
                                mod_hint
                            )));
                        }
                    }
                }
                CrashFixAction::OpenModsTab => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_crash_banner_visible(false);
                        ui.set_active_tab(5);
                        ui.set_edit_subtab(2);
                    }
                }
                CrashFixAction::OpenConfigFolder { file_hint } => {
                    let cfg_dir = {
                        let cfg = config.lock().unwrap();
                        cfg.resolve_instances_dir(&data_dir)
                            .join(&inst_id)
                            .join(".minecraft")
                            .join("config")
                    };
                    let _ = std::fs::create_dir_all(&cfg_dir);
                    let _ = open::that(&cfg_dir);
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_crash_banner_visible(false);
                        ui.set_status_text(SharedString::from(format!(
                            "Opened config folder ({})",
                            file_hint
                        )));
                    }
                }
                CrashFixAction::ToggleZinkOrGpu => {
                    let mut cfg = config.lock().unwrap();
                    if let Some(inst) = cfg.instances.iter_mut().find(|i| i.id == inst_id) {
                        inst.override_linux_tweaks = true;
                        inst.custom_use_zink = !inst.custom_use_zink;
                        let zink_on = inst.custom_use_zink;
                        save_config(&data_dir, &cfg);
                        if let Some(ui) = ui_weak.upgrade() {
                            sync_ui_from_config(&ui, &cfg);
                            ui.set_crash_banner_visible(false);
                            ui.set_status_text(SharedString::from(if zink_on {
                                "Zink enabled for this instance"
                            } else {
                                "Zink disabled for this instance"
                            }));
                        }
                    }
                }
                CrashFixAction::RefreshAccount => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_crash_banner_visible(false);
                        ui.set_active_tab(1);
                    }
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_upload_console_log(move || {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let (svc_type, svc_url) = {
                let cfg = config.lock().unwrap();
                (cfg.paste_service_type.clone(), cfg.paste_base_url.clone())
            };
            let full = {
                let buf = log_buf.lock().unwrap();
                log_sanitizer::sanitize_log(&buf.join("\n"))
            };
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[{}] Uploading log...", svc_type),
            );
            rt.spawn(async move {
                match meta.upload_log(&full, &svc_type, &svc_url).await {
                    Ok(url) => {
                        let url_clip = url.clone();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.invoke_copy_to_clipboard_native(url_clip.into());
                            }
                        });
                        let _ = open::that(&url);
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[{}] Log uploaded (link copied): {}", svc_type, url),
                        );
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[{}] {}", svc_type, e)),
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let log_buf = log_buf.clone();
        ui.on_clear_console(move || {
            {
                let mut buf = log_buf.lock().unwrap();
                buf.clear();
                buf.push("[AxyLauncher] Log cleared.".to_string());
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_console_log("[AxyLauncher] Log cleared.\n".into());
            }
        });
    }

    // 15b. Per-Instance Console Filter & Clear
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let instance_logs = instance_logs.clone();
        ui.on_set_instance_console_filter(move |filter_idx| {
            if let Some(ui) = ui_weak.upgrade() {
                let sel_id = config
                    .lock()
                    .unwrap()
                    .selected_instance_id
                    .clone()
                    .unwrap_or_default();
                let text = {
                    let map = instance_logs.lock().unwrap();
                    map.get(&sel_id)
                        .map(|buf| render_filtered_log(buf, filter_idx))
                        .unwrap_or_default()
                };
                ui.set_instance_console_log(SharedString::from(text));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let instance_logs = instance_logs.clone();
        ui.on_clear_instance_console(move || {
            let sel_id = config
                .lock()
                .unwrap()
                .selected_instance_id
                .clone()
                .unwrap_or_default();
            if !sel_id.is_empty() {
                if let Some(buf) = instance_logs.lock().unwrap().get_mut(&sel_id) {
                    buf.clear();
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_instance_console_log("".into());
            }
        });
    }

    // 15c. Version Picker for Mods, Modpacks, ResourcePacks, Shaders, DataPacks, Worlds
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_open_asset_versions(move |kind_str, project_id, title, provider| {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let kind_s = kind_str.to_string();
            let pid = project_id.to_string();
            let title_s = title.to_string();
            let prov = provider.to_string();

            let (mc_filter, _loader_filter) = if kind_s == "modpack" {
                (None, None)
            } else {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .or_else(|| cfg.instances.first());
                match inst {
                    Some(i) => (
                        Some(i.mc_version.clone()),
                        if kind_s == "mod" {
                            match i.loader {
                                LoaderType::Fabric => Some("fabric".to_string()),
                                LoaderType::Forge => Some("forge".to_string()),
                                LoaderType::NeoForge => Some("neoforge".to_string()),
                                LoaderType::Quilt => Some("quilt".to_string()),
                                _ => None,
                            }
                        } else {
                            None
                        },
                    ),
                    None => (None, None),
                }
            };

            if let Some(ui) = ui_weak.upgrade() {
                ui.set_vp_kind(kind_s.clone().into());
                ui.set_vp_project_id(pid.clone().into());
                ui.set_vp_project_title(title_s.clone().into());
                ui.set_vp_provider(prov.clone().into());
                ui.set_vp_replace_filename("".into());
                ui.set_vp_current_version_id("".into());
                ui.set_vp_loading(true);
                ui.set_vp_versions(ModelRc::from(Rc::new(VecModel::<UiAssetVersion>::default())));
                ui.set_show_version_picker_modal(true);
            }

            rt.spawn(async move {
                match meta
                    .fetch_project_versions(&prov, &pid, mc_filter.as_deref())
                    .await
                {
                    Ok(vers) => {
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let ui_vers: Vec<UiAssetVersion> = vers
                                    .into_iter()
                                    .map(|v| UiAssetVersion {
                                        id: v.id.into(),
                                        name: v.name.into(),
                                        version_number: v.version_number.into(),
                                        mc_versions: v.mc_versions.into(),
                                        loaders: v.loaders.into(),
                                        release_type: v.release_type.into(),
                                        date: v.date.into(),
                                        filename: v.filename.into(),
                                        download_url: v.download_url.into(),
                                    })
                                    .collect();
                                ui.set_vp_versions(ModelRc::from(Rc::new(VecModel::from(ui_vers))));
                                ui.set_vp_loading(false);
                            }
                        });
                    }
                    Err(e) => {
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_vp_loading(false);
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Versions] Failed to load versions for '{}': {}", title_s, e),
                        );
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_install_asset_version(move |kind_str, project_id, title, provider, version_id, version_name| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let kind = AssetKind::from_str_tag(kind_str.as_str());
            let pid = project_id.to_string();
            let title_str = title.to_string();
            let prov = provider.to_string();
            let vid = version_id.to_string();
            let vname = version_name.to_string();

            if kind == AssetKind::Modpack {
                let grp_str = ui_weak
                    .upgrade()
                    .map(|u| u.get_new_inst_group().trim().to_string())
                    .unwrap_or_default();
                let (instances_dir, icons_dir) = {
                    let cfg = config.lock().unwrap();
                    (
                        cfg.resolve_instances_dir(&data_dir),
                        cfg.resolve_icons_dir(&data_dir),
                    )
                };
                if let Some(ui) = ui_weak.upgrade() {
                    open_modpack_download_modal(&ui, &title_str, &prov);
                }
                let ui_weak_log = ui_weak.clone();
                let log_buf_cb = log_buf.clone();
                rt.spawn(async move {
                    let _ = tokio::fs::create_dir_all(&instances_dir).await;
                    let inst_id = dir_name_from_string(&title_str, &instances_dir, None);
                    let instance_mc_dir = instances_dir.join(&inst_id).join(".minecraft");
                    let _ = tokio::fs::create_dir_all(&instance_mc_dir).await;

                    match meta
                        .apply_modpack_version_to_dir(
                            &prov,
                            &pid,
                            &vid,
                            &inst_id,
                            &title_str,
                            &grp_str,
                            &instance_mc_dir,
                            move |msg| append_log_to_ui(&ui_weak_log, &log_buf_cb, msg),
                        )
                        .await
                    {
                        Ok(parsed_opt) => {
                            let (mc_ver, loader, loader_ver) = parsed_opt.unwrap_or_else(|| {
                                ("1.20.1".to_string(), LoaderType::Forge, "latest".to_string())
                            });
                            let mut inst = Instance::new_default(
                                inst_id.clone(),
                                title_str.clone(),
                                grp_str,
                                mc_ver,
                                loader,
                                loader_ver,
                                false,
                                None,
                                "Готов",
                            );
                            inst.modpack_provider = prov.clone();
                            inst.modpack_id = pid.clone();
                            inst.modpack_version_id = vid.clone();
                            inst.modpack_version_name = vname.clone();

                            let ext_prov = match prov.as_str() {
                                "CurseForge" => ExternalProvider::CurseForge,
                                "FTB" => ExternalProvider::Ftb,
                                _ => ExternalProvider::Modrinth,
                            };
                            finalize_modpack_instance_and_prepare(
                                ui_weak,
                                config,
                                data_dir,
                                meta,
                                log_buf,
                                inst,
                                ext_prov,
                                pid,
                                instances_dir,
                                icons_dir,
                            )
                            .await;
                        }
                        Err(e) => {
                            let err_msg = format!("Ошибка загрузки сборки: {}", e);
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_download_modal_error(true);
                                    ui.set_download_modal_done(false);
                                    ui.set_download_modal_status(err_msg.clone().into());
                                    ui.set_is_busy(false);
                                    ui.set_launch_progress(0.0);
                                    ui.set_status_is_error(true);
                                    ui.set_status_text(err_msg.into());
                                }
                            });
                            append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Modpack] Version install failed: {}", e),
                            );
                        }
                    }
                });
                return;
            }

            let replace_filename = ui_weak
                .upgrade()
                .map(|u| {
                    let rf = u.get_vp_replace_filename().to_string();
                    u.set_vp_replace_filename("".into());
                    u.set_vp_current_version_id("".into());
                    rf
                })
                .unwrap_or_default();

            let (inst_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .or_else(|| cfg.instances.first())
                    .cloned();
                (inst, cfg.resolve_instances_dir(&data_dir))
            };
            let Some(inst) = inst_opt else {
                return;
            };
            let sub = kind.subfolder();
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Install] '{}' version '{}' ({}) -> {}...", title_str, vname, prov, sub),
            );
            rt.spawn(async move {
                match meta.fetch_specific_version_download(&prov, &pid, &vid).await {
                    Ok((filename, url)) => {
                        let target_dir = instances_dir.join(&inst.id).join(".minecraft").join(sub);
                        let _ = tokio::fs::create_dir_all(&target_dir).await;
                        let mut req = meta.http().get(&url);
                        if prov == "CurseForge" && !meta.curseforge_key().is_empty() {
                            req = req.header("x-api-key", meta.curseforge_key());
                        }
                        match req.send().await {
                            Ok(resp) if resp.status().is_success() => {
                                if let Ok(bytes) = resp.bytes().await {
                                    if kind == AssetKind::World && filename.to_lowercase().ends_with(".zip") {
                                        let tmp_zip = target_dir.join(format!(".tmp_{}", filename));
                                        let _ = tokio::fs::write(&tmp_zip, &bytes).await;
                                        let _ = extract_world_zip(&tmp_zip, &target_dir, &title_str);
                                        let _ = tokio::fs::remove_file(&tmp_zip).await;
                                    } else {
                                        let was_disabled = !replace_filename.is_empty()
                                            && replace_filename.ends_with(".disabled");
                                        let final_fname = if was_disabled && !filename.ends_with(".disabled") {
                                            format!("{}.disabled", filename)
                                        } else {
                                            filename.clone()
                                        };
                                        let new_path = target_dir.join(&final_fname);
                                        if tokio::fs::write(&new_path, &bytes).await.is_ok()
                                            && !replace_filename.is_empty()
                                            && replace_filename != final_fname
                                        {
                                            let old_path = target_dir.join(&replace_filename);
                                            if old_path.is_file() {
                                                let _ = tokio::fs::remove_file(&old_path).await;
                                            }
                                        }
                                    }
                                    let w = ui_weak.clone();
                                    let insts_c = instances_dir.clone();
                                    let inst_id_c = inst.id.clone();
                                    match kind {
                                        AssetKind::Mod => {
                                            let _ = slint::invoke_from_event_loop(move || {
                                                if let Some(ui) = w.upgrade() {
                                                    let mods = scan_installed_mods(&insts_c, &inst_id_c);
                                                    ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from(mods))));
                                                }
                                            });
                                        }
                                        AssetKind::ResourcePack => {
                                            let _ = slint::invoke_from_event_loop(move || {
                                                if let Some(ui) = w.upgrade() {
                                                    let list = scan_installed_assets_default(&insts_c, &inst_id_c, "resourcepacks");
                                                    ui.set_resource_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                                }
                                            });
                                        }
                                        AssetKind::Shader => {
                                            let _ = slint::invoke_from_event_loop(move || {
                                                if let Some(ui) = w.upgrade() {
                                                    let list = scan_installed_assets_default(&insts_c, &inst_id_c, "shaderpacks");
                                                    ui.set_shader_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                                }
                                            });
                                        }
                                        AssetKind::DataPack => {
                                            let _ = slint::invoke_from_event_loop(move || {
                                                if let Some(ui) = w.upgrade() {
                                                    let list = scan_installed_assets_default(&insts_c, &inst_id_c, "datapacks");
                                                    ui.set_data_packs(ModelRc::from(Rc::new(VecModel::from(list))));
                                                }
                                            });
                                        }
                                        AssetKind::World => {
                                            let insts_ui = insts_c.clone();
                                            let inst_id_ui = inst_id_c.clone();
                                            let _ = slint::invoke_from_event_loop(move || {
                                                if let Some(ui) = w.upgrade() {
                                                    let list = build_ui_worlds_list(&insts_ui, &inst_id_ui);
                                                    ui.set_worlds_list(ModelRc::from(Rc::new(VecModel::from(list))));
                                                }
                                            });
                                        }
                                        AssetKind::Modpack => {}
                                    }
                                    append_log_to_ui(
                                        &ui_weak,
                                        &log_buf,
                                        format!("[Install] Installed {} ({})", filename, vname),
                                    );
                                }
                            }
                            Ok(resp) => append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Install] Download HTTP {}", resp.status()),
                            ),
                            Err(e) => append_log_to_ui(
                                &ui_weak,
                                &log_buf,
                                format!("[Install] Download error: {}", e),
                            ),
                        }
                    }
                    Err(e) => append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        format!("[Install] Version lookup error: {}", e),
                    ),
                }
            });
        });
    }

    // 15d. Instance Editor -> Modpack Update / Rollback / Link
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_link_instance_modpack(move |provider, pack_id| {
            let prov = provider.trim().to_string();
            let pid = pack_id.trim().to_string();
            if pid.is_empty() {
                return;
            }
            let cfg_clone = {
                let mut cfg = config.lock().unwrap();
                let instances_dir = cfg.resolve_instances_dir(&data_dir);
                let target_id = cfg.selected_instance_id.clone();
                if let Some(inst) = cfg
                    .instances
                    .iter_mut()
                    .find(|i| Some(&i.id) == target_id.as_ref())
                {
                    inst.modpack_provider = prov.clone();
                    inst.modpack_id = pid.clone();
                    write_instance_cfg(&instances_dir, inst);
                }
                save_config(&data_dir, &cfg);
                cfg.clone()
            };
            if let Some(ui) = ui_weak.upgrade() {
                load_instance_into_editor(&ui, &cfg_clone, &data_dir);
                ui.invoke_refresh_instance_modpack_versions();
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_refresh_instance_modpack_versions(move || {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let inst_opt = {
                let cfg = config.lock().unwrap();
                cfg.instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .cloned()
            };
            let Some(inst) = inst_opt else { return; };
            if inst.modpack_id.trim().is_empty() {
                return;
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_edit_modpack_loading(true);
            }
            let prov = inst.modpack_provider.clone();
            let pid = inst.modpack_id.clone();
            let cur_vid = inst.modpack_version_id.clone();

            rt.spawn(async move {
                match meta.fetch_project_versions(&prov, &pid, None).await {
                    Ok(vers) => {
                        let latest_opt = vers.first().cloned();
                        let update_avail = latest_opt
                            .as_ref()
                            .map(|l| !cur_vid.is_empty() && l.id != cur_vid)
                            .unwrap_or(false);
                        let latest_name = latest_opt.as_ref().map(|l| l.name.clone()).unwrap_or_default();
                        let latest_id = latest_opt.as_ref().map(|l| l.id.clone()).unwrap_or_default();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let ui_vers: Vec<UiAssetVersion> = vers
                                    .into_iter()
                                    .map(|v| UiAssetVersion {
                                        id: v.id.into(),
                                        name: v.name.into(),
                                        version_number: v.version_number.into(),
                                        mc_versions: v.mc_versions.into(),
                                        loaders: v.loaders.into(),
                                        release_type: v.release_type.into(),
                                        date: v.date.into(),
                                        filename: v.filename.into(),
                                        download_url: v.download_url.into(),
                                    })
                                    .collect();
                                ui.set_edit_modpack_versions(ModelRc::from(Rc::new(VecModel::from(ui_vers))));
                                ui.set_edit_modpack_update_available(update_avail);
                                ui.set_edit_modpack_latest_ver_name(latest_name.into());
                                ui.set_edit_modpack_latest_ver_id(latest_id.into());
                                ui.set_edit_modpack_loading(false);
                            }
                        });
                    }
                    Err(e) => {
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_edit_modpack_loading(false);
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Modpack] Failed to fetch versions: {}", e),
                        );
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_apply_instance_modpack_version(move |version_id, version_name| {
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            let data_dir = data_dir.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let vid = version_id.to_string();
            let vname = version_name.to_string();

            let (inst_opt, instances_dir) = {
                let cfg = config.lock().unwrap();
                let inst = cfg
                    .instances
                    .iter()
                    .find(|i| Some(&i.id) == cfg.selected_instance_id.as_ref())
                    .cloned();
                (inst, cfg.resolve_instances_dir(&data_dir))
            };
            let Some(inst) = inst_opt else { return; };
            if inst.modpack_id.trim().is_empty() {
                return;
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_is_busy(true);
                ui.set_launch_progress(0.25);
            }
            let ui_weak_log = ui_weak.clone();
            let log_buf_cb = log_buf.clone();
            let instance_mc_dir = instances_dir.join(&inst.id).join(".minecraft");
            rt.spawn(async move {
                match meta
                    .apply_modpack_version_to_dir(
                        &inst.modpack_provider,
                        &inst.modpack_id,
                        &vid,
                        &inst.id,
                        &inst.name,
                        &inst.group,
                        &instance_mc_dir,
                        move |msg| append_log_to_ui(&ui_weak_log, &log_buf_cb, msg),
                    )
                    .await
                {
                    Ok(parsed_opt) => {
                        let mut cfg = config.lock().unwrap();
                        if let Some(slot) = cfg.instances.iter_mut().find(|i| i.id == inst.id) {
                            slot.modpack_version_id = vid.clone();
                            slot.modpack_version_name = vname.clone();
                            if let Some((mc, loader, lver)) = parsed_opt {
                                slot.mc_version = mc;
                                slot.loader = loader;
                                slot.loader_version = lver;
                            }
                            write_instance_cfg(&instances_dir, slot);
                        }
                        save_config(&data_dir, &cfg);
                        let cfg_clone = cfg.clone();
                        let w = ui_weak.clone();
                        let dd = data_dir.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_is_busy(false);
                                ui.set_launch_progress(0.0);
                                sync_ui_from_config(&ui, &cfg_clone);
                                load_instance_into_editor(&ui, &cfg_clone, &dd);
                                ui.invoke_refresh_instance_modpack_versions();
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Modpack] Switched '{}' to version '{}'.", inst.name, vname),
                        );
                    }
                    Err(e) => {
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_is_busy(false);
                                ui.set_launch_progress(0.0);
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Modpack] Failed to switch version: {}", e),
                        );
                    }
                }
            });
        });
    }

    // 15e. Settings -> Java -> Installations (Scan / Download / Remove / Use)
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_refresh_java_installations(move || {
            let java_dir = config.lock().unwrap().resolve_java_dir(&data_dir);
            let list: Vec<UiJavaInstallation> = launcher::scan_java_installations(&java_dir)
                .into_iter()
                .map(|j| UiJavaInstallation {
                    version: j.version.into(),
                    arch: j.arch.into(),
                    path: j.path.into(),
                    is_managed: j.is_managed,
                })
                .collect();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_java_installations(ModelRc::from(Rc::new(VecModel::from(list))));
                ui.set_selected_java_install_idx(-1);
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_download_managed_java(move |major| {
            let ui_weak = ui_weak.clone();
            let meta = current_meta(&meta_holder);
            let log_buf = log_buf.clone();
            let java_dir = config.lock().unwrap().resolve_java_dir(&data_dir);
            let major_u32 = major.max(8) as u32;
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_is_busy(true);
                ui.set_launch_progress(0.1);
            }
            let w_log = ui_weak.clone();
            let lb_log = log_buf.clone();
            let w_prog = ui_weak.clone();
            rt.spawn(async move {
                let log_cb = Arc::new(move |msg: String| {
                    append_log_to_ui(&w_log, &lb_log, msg);
                });
                let prog_cb = Arc::new(move |p: f32, status: String| {
                    let w = w_prog.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = w.upgrade() {
                            ui.set_launch_progress(p);
                            ui.set_status_text(status.into());
                        }
                    });
                });
                match launcher::ensure_managed_java(meta.http(), &java_dir, major_u32, log_cb, prog_cb).await {
                    Ok(path) => {
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Java] Managed Java {} ready at {}", major_u32, path.display()),
                        );
                    }
                    Err(e) => {
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Java] Failed to download Java {}: {}", major_u32, e),
                        );
                    }
                }
                let w = ui_weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_is_busy(false);
                        ui.set_launch_progress(0.0);
                        ui.invoke_refresh_java_installations();
                    }
                });
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_remove_managed_java(move |path_str| {
            let java_dir = config.lock().unwrap().resolve_java_dir(&data_dir);
            let p = PathBuf::from(path_str.as_str());
            if p.starts_with(&java_dir) {
                // Find the top-level folder under java_dir (e.g. java_dir/java-21)
                if let Ok(rel) = p.strip_prefix(&java_dir) {
                    if let Some(first_comp) = rel.components().next() {
                        let root_to_del = java_dir.join(first_comp);
                        let _ = std::fs::remove_dir_all(&root_to_del);
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            format!("[Java] Removed managed Java directory: {}", root_to_del.display()),
                        );
                    }
                }
            } else {
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Java] Cannot remove system Java installation: {}", p.display()),
                );
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.invoke_refresh_java_installations();
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_use_java_installation(move |path_str| {
            let p = path_str.to_string();
            {
                let mut cfg = config.lock().unwrap();
                cfg.java_path = p.clone();
                save_config(&data_dir, &cfg);
            }
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_setting_java_path(p.clone().into());
            }
            append_log_to_ui(
                &ui_weak,
                &log_buf,
                format!("[Java] Active Java path set to {}", p),
            );
        });
    }

    // 16. Custom Accent Color Picker (Screenshot 1!)
    {
        let ui_weak = ui.as_weak();
        ui.on_preview_custom_color(move |hex| {
            if let Some(ui) = ui_weak.upgrade() {
                if parse_hex_rgb(hex.as_str()).is_some() {
                    apply_custom_accent_to_ui(&ui, hex.as_str());
                }
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let log_buf = log_buf.clone();
        ui.on_apply_custom_color(move |hex| {
            if let Some((r, g, b)) = parse_hex_rgb(hex.as_str()) {
                let norm = rgb_to_hex(r, g, b);
                let mut cfg = config.lock().unwrap();
                cfg.theme_scheme = 7;
                cfg.custom_accent_hex = norm.clone();
                save_config(&data_dir, &cfg);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_custom_accent_hex(norm.clone().into());
                    apply_custom_accent_to_ui(&ui, &norm);
                    ui.global::<M3>().set_scheme(7);
                }
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Theme] Custom color applied: {}", norm),
                );
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_add_saved_custom_color(move |hex| {
            if let Some((r, g, b)) = parse_hex_rgb(hex.as_str()) {
                let norm = rgb_to_hex(r, g, b);
                let mut cfg = config.lock().unwrap();
                if !cfg.custom_saved_colors.iter().any(|c| c.eq_ignore_ascii_case(&norm)) {
                    cfg.custom_saved_colors.insert(0, norm);
                    if cfg.custom_saved_colors.len() > 8 {
                        cfg.custom_saved_colors.truncate(8);
                    }
                    save_config(&data_dir, &cfg);
                }
                if let Some(ui) = ui_weak.upgrade() {
                    sync_saved_colors_to_ui(&ui, &cfg);
                }
            }
        });
    }

    // 17. Microsoft Skin & Cape Upload Manager (Screenshot 2 — Freesm 2.3.2 style!)
    // Stores loaded capes for current modal session: (cape_id, alias, cached_png_path)
    let loaded_capes: Arc<Mutex<Vec<(String, String, PathBuf)>>> = Arc::new(Mutex::new(Vec::new()));

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        let loaded_capes = loaded_capes.clone();

        ui.on_open_skin_manager(move |acc_id| {
            let (acc_opt, skins_dir, capes_dir) = {
                let cfg = config.lock().unwrap();
                let acc = cfg
                    .accounts
                    .iter()
                    .find(|a| a.id == acc_id.as_str())
                    .cloned();
                (
                    acc,
                    cfg.resolve_skins_dir(&data_dir),
                    cfg.resolve_capes_dir(&data_dir),
                )
            };
            let Some(acc) = acc_opt else { return };

            let mode: i32 = match acc.account_type {
                AccountType::Microsoft => 0,
                AccountType::Offline => 1,
                AccountType::ElyBy | AccountType::LittleSkin | AccountType::CustomYggdrasil => 2,
            };
            let ext_site = match acc.account_type {
                AccountType::ElyBy => "https://ely.by/skins".to_string(),
                AccountType::LittleSkin => "https://littleskin.cn/user/closet".to_string(),
                AccountType::CustomYggdrasil => acc
                    .auth_server_url
                    .clone()
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let avatar_path = skins_dir.join("avatars").join(format!("{}.png", acc.id));

            if let Some(ui) = ui_weak.upgrade() {
                let slim_init = if mode == 1 { acc.offline_skin_slim } else { false };
                let local_skins = scan_saved_skins(&skins_dir, slim_init);
                ui.set_skin_modal_mode(mode);
                ui.set_skin_account_id(acc.id.clone().into());
                ui.set_skin_account_name(acc.username.clone().into());
                ui.set_skin_account_type_label(acc.account_type.label().into());
                ui.set_skin_external_site_url(ext_site.into());
                ui.set_skin_is_slim(slim_init);
                ui.set_skin_preview_elytra(false);
                ui.set_skin_3d_yaw(25.0);
                ui.set_skin_3d_pitch(10.0);
                ui.set_cape_preview_image(render_placeholder_cape(false));
                ui.set_selected_cape_name("Без плаща".into());
                ui.set_available_capes(ModelRc::from(Rc::new(VecModel::from(vec![
                    SharedString::from("Без плаща"),
                ]))));

                if mode == 1 {
                    let chosen = acc
                        .offline_skin_path
                        .as_deref()
                        .filter(|p| std::path::Path::new(p).is_file())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            avatar_path
                                .is_file()
                                .then(|| avatar_path.to_string_lossy().to_string())
                        })
                        .or_else(|| local_skins.first().map(|s| s.path.to_string()))
                        .unwrap_or_default();
                    ui.set_selected_skin_path(chosen.into());
                    ui.set_skin_status_text("Офлайн-скин".into());
                } else if mode == 2 {
                    let chosen = avatar_path
                        .is_file()
                        .then(|| avatar_path.to_string_lossy().to_string())
                        .unwrap_or_default();
                    ui.set_selected_skin_path(chosen.into());
                    ui.set_skin_status_text("Загрузка скина...".into());
                } else {
                    ui.set_skin_status_text("Загрузка профиля Mojang...".into());
                    if let Some(first) = local_skins.first() {
                        ui.set_selected_skin_path(first.path.clone());
                    } else {
                        ui.set_selected_skin_path("".into());
                    }
                }
                refresh_skin_3d_preview(&ui);
                ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(local_skins))));
                ui.set_show_skin_modal(true);
            }

            if mode == 1 {
                return;
            }

            if mode == 2 {
                let ui_weak = ui_weak.clone();
                let http = current_meta(&meta_holder).http().clone();
                let config_c = config.clone();
                rt.spawn(async move {
                    match fetch_account_avatar_skin(&http, &acc, &avatar_path).await {
                        Ok(()) => {
                            let cfg_clone = config_c.lock().unwrap().clone();
                            let path_s = avatar_path.to_string_lossy().to_string();
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_selected_skin_path(path_s.into());
                                    refresh_skin_3d_preview(&ui);
                                    ui.set_skin_status_text("Скин загружен".into());
                                    sync_ui_from_config(&ui, &cfg_clone);
                                }
                            });
                        }
                        Err(_) => {
                            let w = ui_weak.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = w.upgrade() {
                                    ui.set_skin_status_text("Стандартный скин".into());
                                }
                            });
                        }
                    }
                });
                return;
            }

            let ui_weak = ui_weak.clone();
            let http = current_meta(&meta_holder).http().clone();
            let log_buf = log_buf.clone();
            let loaded_capes = loaded_capes.clone();
            let skins_dir = skins_dir.clone();
            let capes_dir = capes_dir.clone();

            rt.spawn(async move {
                let _ = tokio::fs::create_dir_all(&skins_dir).await;
                let _ = tokio::fs::create_dir_all(&capes_dir).await;
                match fetch_mc_profile_skins_capes(&http, &acc.access_token).await {
                    Ok(prof) => {
                        let active_skin = prof
                            .skins
                            .iter()
                            .find(|s| s.state.eq_ignore_ascii_case("ACTIVE"))
                            .or_else(|| prof.skins.first());
                        let is_slim = active_skin
                            .map(|s| s.variant.eq_ignore_ascii_case("SLIM"))
                            .unwrap_or(false);
                        let mut active_skin_path = String::new();
                        if let Some(sk) = active_skin {
                            if let Ok(path) =
                                import_skin_from_url(&http, &sk.url, &skins_dir, Some(&prof.name))
                                    .await
                            {
                                active_skin_path = path.to_string_lossy().to_string();
                            }
                        }

                        // Download & cache all owned capes
                        let mut cape_rows: Vec<(String, String, PathBuf)> = Vec::new();
                        let mut active_cape_alias = "Без плаща".to_string();
                        let mut active_cape_png: Option<PathBuf> = None;
                        for c in &prof.capes {
                            let alias = if c.alias.trim().is_empty() {
                                c.id.clone()
                            } else {
                                c.alias.clone()
                            };
                            let cpath = capes_dir.join(format!("{}.png", c.id));
                            if !cpath.exists() {
                                if let Ok(r) = http.get(&c.url).send().await {
                                    if let Ok(bytes) = r.bytes().await {
                                        let _ = tokio::fs::write(&cpath, &bytes).await;
                                    }
                                }
                            }
                            if c.state.eq_ignore_ascii_case("ACTIVE") {
                                active_cape_alias = alias.clone();
                                active_cape_png = Some(cpath.clone());
                            }
                            cape_rows.push((c.id.clone(), alias, cpath));
                        }

                        let mut cape_names = vec![SharedString::from("Без плаща")];
                        for (_, alias, _) in &cape_rows {
                            cape_names.push(SharedString::from(alias.as_str()));
                        }
                        *loaded_capes.lock().unwrap() = cape_rows;

                        let w = ui_weak.clone();
                        let skins_dir_c = skins_dir.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_skin_is_slim(is_slim);
                                let list = scan_saved_skins(&skins_dir_c, is_slim);
                                ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(list))));
                                if !active_skin_path.is_empty() {
                                    ui.set_selected_skin_path(active_skin_path.clone().into());
                                }
                                refresh_skin_3d_preview(&ui);
                                ui.set_available_capes(ModelRc::from(Rc::new(VecModel::from(
                                    cape_names,
                                ))));
                                ui.set_selected_cape_name(active_cape_alias.into());
                                if let Some(cp) = active_cape_png {
                                    if let Some(img) = render_cape_or_elytra(&cp, false, 12) {
                                        ui.set_cape_preview_image(img);
                                    }
                                }
                                ui.set_skin_status_text("Профиль загружен".into());
                            }
                        });
                    }
                    Err(e) => {
                        let msg = format!("{}", e);
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_skin_status_text("Офлайн / обновите токен MS".into());
                            }
                        });
                        append_log_to_ui(&ui_weak, &log_buf, format!("[MS Skins] {}", msg));
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_rotate_skin_3d(move |_yaw, _pitch| {
            if let Some(ui) = ui_weak.upgrade() {
                refresh_skin_3d_preview(&ui);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_toggle_skin_preview_mode(move |_is_3d| {
            if let Some(ui) = ui_weak.upgrade() {
                refresh_skin_3d_preview(&ui);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        ui.on_refresh_external_skin(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let acc_id = ui.get_skin_account_id().to_string();
            ui.set_skin_status_text("Загрузка скина...".into());
            let (acc_opt, avatar_path) = {
                let cfg = config.lock().unwrap();
                let acc = cfg.accounts.iter().find(|a| a.id == acc_id).cloned();
                let av = cfg.resolve_skins_dir(&data_dir).join("avatars").join(format!("{}.png", acc_id));
                (acc, av)
            };
            let Some(acc) = acc_opt else { return };
            let http = current_meta(&meta_holder).http().clone();
            let ui_weak = ui_weak.clone();
            let config = config.clone();
            rt.spawn(async move {
                match fetch_account_avatar_skin(&http, &acc, &avatar_path).await {
                    Ok(()) => {
                        let cfg_clone = config.lock().unwrap().clone();
                        let path_s = avatar_path.to_string_lossy().to_string();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_selected_skin_path(path_s.into());
                                refresh_skin_3d_preview(&ui);
                                ui.set_skin_status_text("Скин обновлён".into());
                                sync_ui_from_config(&ui, &cfg_clone);
                            }
                        });
                    }
                    Err(_) => {
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_skin_status_text("Не удалось загрузить скин".into());
                            }
                        });
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        ui.on_select_skin_entry(move |path_str| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_selected_skin_path(path_str.clone());
                refresh_skin_3d_preview(&ui);
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_set_skin_model(move |slim| {
            let skins_dir = config.lock().unwrap().resolve_skins_dir(&data_dir);
            if let Some(ui) = ui_weak.upgrade() {
                refresh_skin_3d_preview(&ui);
                let list = scan_saved_skins(&skins_dir, slim);
                ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(list))));
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let loaded_capes = loaded_capes.clone();
        ui.on_select_cape_by_name(move |alias| {
            if let Some(ui) = ui_weak.upgrade() {
                let elytra = ui.get_skin_preview_elytra();
                let capes = loaded_capes.lock().unwrap();
                if let Some((_, _, cpath)) = capes.iter().find(|(_, a, _)| a == alias.as_str()) {
                    if let Some(img) = render_cape_or_elytra(cpath, elytra, 12) {
                        ui.set_cape_preview_image(img);
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let loaded_capes = loaded_capes.clone();
        ui.on_toggle_preview_elytra(move |elytra| {
            if let Some(ui) = ui_weak.upgrade() {
                let alias = ui.get_selected_cape_name().to_string();
                let capes = loaded_capes.lock().unwrap();
                if let Some((_, _, cpath)) = capes.iter().find(|(_, a, _)| a == &alias) {
                    if let Some(img) = render_cape_or_elytra(cpath, elytra, 12) {
                        ui.set_cape_preview_image(img);
                    }
                } else {
                    ui.set_cape_preview_image(render_placeholder_cape(elytra));
                }
            }
        });
    }

    {
        let config = config.clone();
        let data_dir = data_dir.clone();
        ui.on_open_skins_folder(move || {
            let skins_dir = config.lock().unwrap().resolve_skins_dir(&data_dir);
            let _ = std::fs::create_dir_all(&skins_dir);
            let _ = open::that(&skins_dir);
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_reset_ms_skin(move || {
            let acc_id = ui_weak
                .upgrade()
                .map(|u| u.get_skin_account_id().to_string())
                .unwrap_or_default();
            let (acc_type_opt, token_opt, avatar_path) = {
                let cfg = config.lock().unwrap();
                let acc = cfg.accounts.iter().find(|a| a.id == acc_id);
                let av = cfg
                    .resolve_skins_dir(&data_dir)
                    .join("avatars")
                    .join(format!("{}.png", acc_id));
                (
                    acc.map(|a| a.account_type.clone()),
                    acc.map(|a| a.access_token.clone()),
                    av,
                )
            };
            if acc_type_opt == Some(AccountType::Offline) {
                let mut cfg = config.lock().unwrap();
                if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                    acc.offline_skin_path = None;
                    acc.offline_skin_slim = false;
                }
                let _ = std::fs::remove_file(&avatar_path);
                save_config(&data_dir, &cfg);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_selected_skin_path("".into());
                    ui.set_skin_is_slim(false);
                    refresh_skin_3d_preview(&ui);
                    ui.set_skin_status_text("Скин сброшен на стандартный".into());
                    sync_ui_from_config(&ui, &cfg);
                }
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    "[Offline Skins] Offline skin reset to default.".to_string(),
                );
                return;
            }
            let Some(token) = token_opt else { return };
            let http = current_meta(&meta_holder).http().clone();
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn(async move {
                match reset_mc_skin(&http, &token).await {
                    Ok(()) => {
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_skin_status_text("Скин сброшен на стандартный".into());
                            }
                        });
                        append_log_to_ui(&ui_weak, &log_buf, "[MS Skins] Skin reset.".to_string());
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[MS Skins] {}", e)),
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_import_skin_url(move |url_str| {
            let url = url_str.trim().to_string();
            if url.is_empty() {
                return;
            }
            let skins_dir = config.lock().unwrap().resolve_skins_dir(&data_dir);
            let http = current_meta(&meta_holder).http().clone();
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn(async move {
                match import_skin_from_url(&http, &url, &skins_dir, None).await {
                    Ok(saved) => {
                        let path_s = saved.to_string_lossy().to_string();
                        let w = ui_weak.clone();
                        let sd = skins_dir.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let slim = ui.get_skin_is_slim();
                                let list = scan_saved_skins(&sd, slim);
                                ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(list))));
                                ui.set_selected_skin_path(path_s.clone().into());
                                refresh_skin_3d_preview(&ui);
                                ui.set_skin_status_text("Скин импортирован по URL".into());
                            }
                        });
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Skin Import] {}", e)),
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        ui.on_import_skin_user(move |uname| {
            let clean = uname.trim().to_string();
            if clean.is_empty() {
                return;
            }
            let skins_dir = config.lock().unwrap().resolve_skins_dir(&data_dir);
            let http = current_meta(&meta_holder).http().clone();
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn(async move {
                match import_skin_from_username(&http, &clean, &skins_dir).await {
                    Ok(saved) => {
                        let path_s = saved.to_string_lossy().to_string();
                        let w = ui_weak.clone();
                        let sd = skins_dir.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let slim = ui.get_skin_is_slim();
                                let list = scan_saved_skins(&sd, slim);
                                ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(list))));
                                ui.set_selected_skin_path(path_s.clone().into());
                                refresh_skin_3d_preview(&ui);
                                ui.set_skin_status_text(
                                    format!(
                                        "{}: {}",
                                        i18n::translate_current("Скин импортирован"),
                                        clean
                                    )
                                    .into(),
                                );
                            }
                        });
                    }
                    Err(e) => append_log_to_ui(&ui_weak, &log_buf, format!("[Skin Import] {}", e)),
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let log_buf = log_buf.clone();
        ui.on_import_skin_file(move |path_str| {
            let typed = path_str.trim().to_string();
            let skins_dir = config.lock().unwrap().resolve_skins_dir(&data_dir);
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            rt.spawn_blocking(move || {
                let chosen = if !typed.is_empty() {
                    Some(PathBuf::from(&typed))
                } else {
                    pick_native_file("Выберите PNG-скин", true).map(PathBuf::from)
                };
                if let Some(src) = chosen.filter(|p| p.is_file()) {
                    let _ = std::fs::create_dir_all(&skins_dir);
                    let fname = src
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("custom_skin.png");
                    let dest = skins_dir.join(fname);
                    if std::fs::copy(&src, &dest).is_ok() {
                        let path_s = dest.to_string_lossy().to_string();
                        let w = ui_weak.clone();
                        let sd = skins_dir.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                let slim = ui.get_skin_is_slim();
                                let list = scan_saved_skins(&sd, slim);
                                ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(list))));
                                ui.set_selected_skin_path(path_s.clone().into());
                                refresh_skin_3d_preview(&ui);
                                ui.set_skin_status_text("Файл скина импортирован".into());
                            }
                        });
                    }
                } else {
                    append_log_to_ui(
                        &ui_weak,
                        &log_buf,
                        "[Skin Import] Enter a .png file path or place it in the skins folder.".to_string(),
                    );
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let rt = rt.clone();
        let meta_holder = meta_holder.clone();
        let log_buf = log_buf.clone();
        let loaded_capes = loaded_capes.clone();
        ui.on_apply_ms_skin_cape(move || {
            let Some(ui) = ui_weak.upgrade() else { return };
            let acc_id = ui.get_skin_account_id().to_string();
            let skin_path = ui.get_selected_skin_path().to_string();
            let slim = ui.get_skin_is_slim();
            let cape_alias = ui.get_selected_cape_name().to_string();

            let (acc_type_opt, token_opt, avatar_path) = {
                let cfg = config.lock().unwrap();
                let acc = cfg.accounts.iter().find(|a| a.id == acc_id);
                let av = cfg
                    .resolve_skins_dir(&data_dir)
                    .join("avatars")
                    .join(format!("{}.png", acc_id));
                (
                    acc.map(|a| a.account_type.clone()),
                    acc.map(|a| a.access_token.clone()),
                    av,
                )
            };

            if acc_type_opt == Some(AccountType::Offline) {
                let src = PathBuf::from(&skin_path);
                if !src.is_file() {
                    ui.set_skin_status_text("Сначала выберите файл скина".into());
                    return;
                }
                if let Some(parent) = avatar_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if src != avatar_path {
                    let _ = std::fs::copy(&src, &avatar_path);
                }
                let mut cfg = config.lock().unwrap();
                let mut uname = String::new();
                if let Some(acc) = cfg.accounts.iter_mut().find(|a| a.id == acc_id) {
                    acc.offline_skin_path = Some(skin_path.clone());
                    acc.offline_skin_slim = slim;
                    uname = acc.username.clone();
                }
                save_config(&data_dir, &cfg);
                sync_ui_from_config(&ui, &cfg);
                ui.set_skin_status_text("Офлайн-скин применён!".into());
                ui.set_show_skin_modal(false);
                append_log_to_ui(
                    &ui_weak,
                    &log_buf,
                    format!("[Offline Skins] Applied local singleplayer skin for '{}'.", uname),
                );
                return;
            }

            ui.set_skin_status_text("Применение скина и плаща...".into());
            let Some(token) = token_opt else { return };
            let cape_id_opt = {
                let capes = loaded_capes.lock().unwrap();
                capes
                    .iter()
                    .find(|(_, a, _)| a == &cape_alias)
                    .map(|(id, _, _)| id.clone())
            };
            let http = current_meta(&meta_holder).http().clone();
            let ui_weak = ui_weak.clone();
            let log_buf = log_buf.clone();
            let config = config.clone();

            rt.spawn(async move {
                let mut err_msg: Option<String> = None;
                if !skin_path.is_empty() {
                    if let Ok(bytes) = tokio::fs::read(&skin_path).await {
                        if let Err(e) = upload_mc_skin(&http, &token, slim, &bytes).await {
                            err_msg = Some(format!("{}", e));
                        } else {
                            if let Some(parent) = avatar_path.parent() {
                                let _ = tokio::fs::create_dir_all(parent).await;
                            }
                            let _ = tokio::fs::write(&avatar_path, &bytes).await;
                        }
                    }
                }
                if err_msg.is_none() {
                    if let Err(e) = set_mc_cape(&http, &token, cape_id_opt.as_deref()).await {
                        err_msg = Some(format!("{}", e));
                    }
                }
                match err_msg {
                    None => {
                        let cfg_clone = config.lock().unwrap().clone();
                        let w = ui_weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_skin_status_text("Скин и плащ применены!".into());
                                ui.set_show_skin_modal(false);
                                sync_ui_from_config(&ui, &cfg_clone);
                            }
                        });
                        append_log_to_ui(
                            &ui_weak,
                            &log_buf,
                            "[MS Skins] Skin and cape updated on Microsoft account.".to_string(),
                        );
                    }
                    Some(e) => {
                        let w = ui_weak.clone();
                        let e_ui = e.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = w.upgrade() {
                                ui.set_skin_status_text("Ошибка загрузки (см. Консоль)".into());
                            }
                        });
                        append_log_to_ui(&ui_weak, &log_buf, format!("[MS Skins] {}", e_ui));
                    }
                }
            });
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let tray_ctrl = tray_ctrl.clone();
        titlebar::bind(&ui, move || {
            let mode = config.lock().unwrap().close_action_mode;
            match mode {
                1 => {
                    tray_ctrl.set_enabled(true, "");
                    if let Some(ui) = ui_weak.upgrade() {
                        let _ = ui.hide();
                    }
                }
                2 => {
                    let _ = slint::quit_event_loop();
                }
                _ => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_close_confirm_remember(false);
                        ui.set_show_close_confirm_modal(true);
                    }
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let tray_ctrl = tray_ctrl.clone();
        ui.window().on_close_requested(move || {
            let mode = config.lock().unwrap().close_action_mode;
            match mode {
                1 => {
                    tray_ctrl.set_enabled(true, "");
                    slint::CloseRequestResponse::HideWindow
                }
                2 => {
                    let _ = slint::quit_event_loop();
                    slint::CloseRequestResponse::HideWindow
                }
                _ => {
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_close_confirm_remember(false);
                        ui.set_show_close_confirm_modal(true);
                    }
                    slint::CloseRequestResponse::KeepWindowShown
                }
            }
        });
    }

    {
        let ui_weak = ui.as_weak();
        let config = config.clone();
        let data_dir = data_dir.clone();
        let tray_ctrl = tray_ctrl.clone();
        ui.on_confirm_close_action(move |action, remember| {
            if remember {
                let mut cfg = config.lock().unwrap();
                cfg.close_action_mode = action.clamp(1, 2);
                cfg.minimize_to_tray = cfg.close_action_mode == 1;
                save_config(&data_dir, &cfg);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_setting_close_action_mode(cfg.close_action_mode);
                }
            }
            if action == 1 {
                tray_ctrl.set_enabled(true, "");
                if let Some(ui) = ui_weak.upgrade() {
                    let _ = ui.hide();
                }
            } else {
                if let Some(ui) = ui_weak.upgrade() {
                    let _ = ui.hide();
                }
                let _ = slint::quit_event_loop();
            }
        });
    }

    ui.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel};
    use slint::platform::{Platform, WindowAdapter};
    use slint::{LogicalPosition, PhysicalSize};

    struct TestPlatform {
        window: Rc<MinimalSoftwareWindow>,
    }

    impl Platform for TestPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.window.clone())
        }
    }

    #[test]
    fn test_freesm_helpers_and_scroll_layout() {
        // 1. Random nickname & UUID & base64
        let n1 = generate_random_nickname();
        let n2 = generate_random_nickname();
        assert!(!n1.is_empty() && n1.len() <= 16);
        assert_ne!(n1, n2);
        assert_eq!(
            crate::auth::generate_offline_uuid("Player"),
            "a01e3843e5213998958af459800e4d11"
        );
        assert_eq!(crate::auth::base64_encode(b"hello"), "aGVsbG8=");

        // 2. Verify clean first-run defaults (no pre-populated instances/accounts, English first)
        let mut cfg = LauncherConfig::default();
        assert!(cfg.instances.is_empty());
        assert!(cfg.accounts.is_empty());
        assert_eq!(cfg.language, "English (US)");
        // Populate sample instances for filtering, sorting & export tests
        cfg.instances = vec![
            Instance::new_default(
                "Fabric 1.21.1".to_string(),
                "Fabric 1.21.1".to_string(),
                "Основное".to_string(),
                "1.21.1".to_string(),
                LoaderType::Fabric,
                "0.16.9".to_string(),
                false,
                None,
                "Готов",
            ),
            Instance::new_default(
                "Forge 1.20.1 + OptiFine".to_string(),
                "Forge 1.20.1 + OptiFine".to_string(),
                "Модпаки".to_string(),
                "1.20.1".to_string(),
                LoaderType::Forge,
                "47.3.0".to_string(),
                true,
                Some("HD_U_I6".to_string()),
                "Готов",
            ),
            Instance::new_default(
                "LabyMod 4 (1.21.4)".to_string(),
                "LabyMod 4 (1.21.4)".to_string(),
                "Клиенты".to_string(),
                "1.21.4".to_string(),
                LoaderType::LabyMod,
                "latest".to_string(),
                false,
                None,
                "Готов",
            ),
            Instance::new_default(
                "Horizon (Minecraft on Rust)".to_string(),
                "Horizon (Minecraft on Rust)".to_string(),
                "Клиенты".to_string(),
                "26.3".to_string(),
                LoaderType::Horizon,
                "latest".to_string(),
                false,
                None,
                "Native Rust",
            ),
        ];
        cfg.instances[0].total_playtime_minutes = 120;
        cfg.instances[1].total_playtime_minutes = 300;
        let (sorted, _) = build_filtered_instances(&cfg, "", "Все", "По времени игры");
        assert_eq!(sorted[0].id.as_str(), "Forge 1.20.1 + OptiFine");
        let (only_cli, _) = build_filtered_instances(&cfg, "", "Клиенты", "По имени");
        assert_eq!(only_cli.len(), 2);

        // 2a. Verify Freesm/Prism DirNameFromString + folder rename on disk
        let tmp_rename_root = std::env::temp_dir().join("minelauncher_rename_test");
        let _ = std::fs::remove_dir_all(&tmp_rename_root);
        let insts_dir = tmp_rename_root.join("instances");
        std::fs::create_dir_all(&insts_dir).unwrap();
        let d1 = dir_name_from_string("My:Pack/1.21*", &insts_dir, None);
        assert_eq!(d1, "My_Pack_1.21_");
        std::fs::create_dir_all(insts_dir.join(&d1).join(".minecraft")).unwrap();
        std::fs::write(insts_dir.join(&d1).join(".minecraft/options.txt"), "ok").unwrap();
        let d2 = dir_name_from_string("My:Pack/1.21*", &insts_dir, None);
        assert_eq!(d2, "My_Pack_1.21_ 1");
        let renamed = rename_instance_folder(&insts_dir, &d1, "Survival 1.21.4").unwrap();
        assert_eq!(renamed, "Survival 1.21.4");
        assert!(insts_dir.join("Survival 1.21.4/.minecraft/options.txt").exists());
        assert!(!insts_dir.join(&d1).exists());
        let _ = std::fs::remove_dir_all(&tmp_rename_root);

        // 2a-2. Verify Configurable Launcher Folders resolution (relative, custom root, absolute override)
        let base_root = PathBuf::from("/tmp/ml_base");
        let mut fcfg = LauncherConfig::default();
        assert_eq!(fcfg.resolve_instances_dir(&base_root), base_root.join("instances"));
        assert_eq!(fcfg.resolve_java_dir(&base_root), base_root.join("java"));
        fcfg.data_root_dir = "/mnt/Games/ML".to_string();
        assert_eq!(
            fcfg.resolve_instances_dir(&base_root),
            PathBuf::from("/mnt/Games/ML/instances")
        );
        fcfg.java_dir = "/opt/custom-javas".to_string();
        assert_eq!(
            fcfg.resolve_java_dir(&base_root),
            PathBuf::from("/opt/custom-javas")
        );
        fcfg.reset_folder_paths();
        assert_eq!(fcfg.resolve_instances_dir(&base_root), base_root.join("instances"));
        assert_eq!(fcfg.resolve_java_dir(&base_root), base_root.join("java"));

        // 2b. Verify all 3 Export formats (Prism .zip, CurseForge .zip, Modrinth .mrpack)
        let tmp_export_root = std::env::temp_dir().join("minelauncher_export_test");
        let _ = std::fs::remove_dir_all(&tmp_export_root);
        let export_insts_dir = tmp_export_root.join("instances");
        let exports_dir = tmp_export_root.join("exports");
        let sample_inst = &cfg.instances[0];
        let sample_mc = export_insts_dir.join(&sample_inst.id).join(".minecraft");
        std::fs::create_dir_all(&sample_mc).unwrap();
        std::fs::write(sample_mc.join("options.txt"), "fov:90\n").unwrap();

        let p_prism =
            export_instance_archive(&export_insts_dir, &exports_dir, sample_inst, ExportFormat::PrismZip)
                .unwrap();
        let p_cf = export_instance_archive(
            &export_insts_dir,
            &exports_dir,
            sample_inst,
            ExportFormat::CurseForgeZip,
        )
        .unwrap();
        let p_mr = export_instance_archive(
            &export_insts_dir,
            &exports_dir,
            sample_inst,
            ExportFormat::ModrinthMrpack,
        )
        .unwrap();

        let z_prism = zip::ZipArchive::new(std::fs::File::open(&p_prism).unwrap()).unwrap();
        assert!(z_prism.file_names().any(|n| n == "instance.cfg"));
        assert!(z_prism.file_names().any(|n| n == "mmc-pack.json"));
        assert!(z_prism.file_names().any(|n| n == ".minecraft/options.txt"));

        let z_cf = zip::ZipArchive::new(std::fs::File::open(&p_cf).unwrap()).unwrap();
        assert!(z_cf.file_names().any(|n| n == "manifest.json"));
        assert!(z_cf.file_names().any(|n| n == "overrides/options.txt"));

        let z_mr = zip::ZipArchive::new(std::fs::File::open(&p_mr).unwrap()).unwrap();
        assert!(z_mr.file_names().any(|n| n == "modrinth.index.json"));
        assert!(z_mr.file_names().any(|n| n == "overrides/options.txt"));
        let _ = std::fs::remove_dir_all(&tmp_export_root);

        // 3. Render MainWindow headlessly across ALL tabs & modals to verify zero layout/scroll errors!
        let sw = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        sw.set_size(PhysicalSize::new(1260, 800));
        let _ = slint::platform::set_platform(Box::new(TestPlatform { window: sw.clone() }));

        let ui = MainWindow::new().expect("MainWindow init");
        let _ = slint::set_xdg_app_id(crate::icon::XDG_APP_ID);
        // Populate 20 instances & 60 MC versions & 120 console lines
        let mut many_cfg = LauncherConfig::default();
        many_cfg.cat_pack_preset = 1;
        many_cfg.enable_snow_effect = true;
        for i in 0..20 {
            let title = if i == 0 {
                "Очень длинное название тестовой сборки Minecraft для проверки переноса текста на несколько строк и автоматического расширения высоты карточки без съезжания плашки версии".to_string()
            } else {
                format!("Сборка #{i:02} • {}", instance_icon_name(i * 3))
            };
            let mut inst = Instance::new_default(
                format!("inst-{i:02}"),
                title,
                "Основное".into(),
                "1.21.4".into(),
                LoaderType::Fabric,
                "0.16.9".into(),
                false,
                None,
                "Готов",
            );
            inst.icon_id = i * 3;
            many_cfg.instances.push(inst);
        }
        many_cfg.selected_instance_id = Some("inst-00".to_string());
        sync_ui_from_config(&ui, &many_cfg);
        assert_eq!(ui.get_instance_icons().row_count(), INSTANCE_ICON_COUNT as usize);
        for ic_id in 0..INSTANCE_ICON_COUNT {
            let img = instance_icon_image(ic_id);
            assert_eq!((img.size().width, img.size().height), (64, 64));
            assert!(!instance_icon_name(ic_id).is_empty());
        }
        let mc_vers: Vec<SharedString> = (0..60).map(|i| SharedString::from(format!("1.21.{i}"))).collect();
        ui.set_available_mc_versions(ModelRc::from(Rc::new(VecModel::from(mc_vers))));
        let loader_vers: Vec<SharedString> = (0..30).map(|i| SharedString::from(format!("0.16.{i}"))).collect();
        ui.set_available_loader_versions(ModelRc::from(Rc::new(VecModel::from(loader_vers))));
        let log_lines: String = (0..120).map(|i| format!("[INFO] Строка журнала #{i}: проверка скролла и переноса строк в консоли AxyLauncher\n")).collect();
        ui.set_console_log(log_lines.into());

        let dump_shots = std::env::var_os("ML_RENDER_SCREENSHOTS").is_some();
        let mut buf = vec![Rgb565Pixel(0); 1260 * 800];
        let mut render = |name: Option<&str>| {
            sw.draw_if_needed(|renderer| {
                renderer.render(&mut buf, 1260);
            });
            if dump_shots {
                if let Some(n) = name {
                    let mut out = format!("P6\n1260 800\n255\n").into_bytes();
                    out.reserve(1260 * 800 * 3);
                    for p in &buf {
                        let v = p.0;
                        out.push((((v >> 11) & 0x1f) as u32 * 255 / 31) as u8);
                        out.push((((v >> 5) & 0x3f) as u32 * 255 / 63) as u8);
                        out.push(((v & 0x1f) as u32 * 255 / 31) as u8);
                    }
                    let _ = std::fs::write(format!("/tmp/ml_test_{n}.ppm"), out);
                }
            }
        };

        // Render main instances tab: first with NO selection (right panel closed!), then selected + Split Export Menu
        ui.set_active_tab(0);
        ui.set_selected_instance_index(-1);
        render(Some("instances_no_selection"));
        ui.set_selected_instance_index(0);
        ui.set_show_export_menu(true);
        render(Some("instances_export_menu"));
        ui.set_show_export_menu(false);
        // Wheel scroll on instances list
        sw.dispatch_event(slint::platform::WindowEvent::PointerScrolled {
            position: LogicalPosition::new(400.0, 400.0),
            delta_x: 0.0,
            delta_y: -300.0,
        });
        render(Some("instances_scrolled"));

        // Accounts (Microsoft Device Code + Sidebar Patcher & Version Selector!)
        ui.set_active_tab(1);
        ui.set_auth_method_idx(1);
        ui.set_ms_user_code("R57RM3T5".into());
        ui.set_ms_verification_url("https://www.microsoft.com/link".into());
        ui.set_ms_device_code_info("To sign in, open https://www.microsoft.com/link and enter code R57RM3T5.".into());
        render(Some("accounts_sidebar"));

        // Settings (exact 7 FreesmLauncher pages + inner subtabs!)
        ui.set_repositories(ModelRc::from(Rc::new(VecModel::from(default_repo_rows(
            &many_cfg,
        )))));
        ui.set_active_tab(3);
        for st in 0..=6 {
            ui.set_settings_subtab(st);
            if st == 0 {
                for lt in 0..=4 {
                    ui.set_launcher_inner_tab(lt);
                    render(if lt == 0 {
                        Some("settings_launcher_folders")
                    } else if lt == 1 {
                        Some("settings_launcher_ui")
                    } else {
                        None
                    });
                }
                ui.set_launcher_inner_tab(0);
            } else if st == 1 {
                for mt in 0..=2 {
                    ui.set_mc_inner_tab(mt);
                    render(if mt == 2 {
                        Some("settings_minecraft_patcher")
                    } else {
                        None
                    });
                }
                ui.set_mc_inner_tab(0);
            } else if st == 2 {
                for jt in 0..=1 {
                    ui.set_java_inner_tab(jt);
                    render(if jt == 0 {
                        Some("settings_java")
                    } else {
                        None
                    });
                }
                ui.set_java_inner_tab(0);
            } else if st == 6 {
                for at in 0..=2 {
                    ui.set_api_inner_tab(at);
                    render(if at == 2 {
                        Some("settings_api_repos")
                    } else {
                        None
                    });
                }
                ui.set_api_inner_tab(0);
            } else {
                render(None);
            }
        }

        // Edit Instance (all 10 subtabs, including Worlds downloader & Freesm Instance Settings!)
        let mock_hits: Vec<UiModHit> = (0..12)
            .map(|i| UiModHit {
                project_id: format!("proj-{i}").into(),
                provider: if i % 2 == 0 { "Modrinth" } else { "CurseForge" }.into(),
                title: format!("Example Pack / World #{i}").into(),
                author: "Creator".into(),
                description: "Подробное описание для проверки полноценной высоты скролла в списке.".into(),
                downloads: "120000".into(),
                mc_version: "1.21.4".into(),
                loader: "Fabric".into(),
                icon: slint::Image::default(),
            })
            .collect();
        ui.set_modpack_search_results(ModelRc::from(Rc::new(VecModel::from(mock_hits.clone()))));
        ui.set_world_search_results(ModelRc::from(Rc::new(VecModel::from(mock_hits))));
        ui.set_active_tab(5);
        let of_vers: Vec<SharedString> = (1..=11)
            .rev()
            .map(|i| SharedString::from(format!("HD_U_J7_pre{i}")))
            .collect();
        ui.set_available_optifine_versions(ModelRc::from(Rc::new(VecModel::from(of_vers))));
        ui.set_edit_inst_name("Forge 1.20.1".into());
        ui.set_edit_inst_group("Основное".into());
        ui.set_edit_inst_mc("1.21.10".into());
        ui.set_edit_inst_loader_idx(2);
        ui.set_edit_inst_loader_ver("60.1.18".into());
        ui.set_edit_inst_icon_id(9);
        ui.set_edit_inst_icon_image(instance_icon_image(9));
        ui.set_edit_inst_icon_name(instance_icon_name(9).into());
        ui.set_edit_inst_optifine(true);
        ui.set_edit_inst_optifine_ver("HD_U_J7_pre11".into());
        for et in 0..=9 {
            ui.set_edit_subtab(et);
            if et == 1 {
                render(Some("edit_version_3col_optifine"));
            } else if et == 3 {
                render(Some("edit_resourcepacks"));
            } else if et == 4 {
                render(Some("edit_shaders"));
            } else if et == 6 {
                ui.set_show_world_downloader(true);
                render(Some("edit_worlds_dl"));
                ui.set_show_world_downloader(false);
            } else if et == 9 {
                render(Some("edit_settings"));
            } else {
                render(None);
            }
        }

        // Icon Picker Modal (60 pixel-art Minecraft icons!)
        ui.set_icon_picker_for_new(false);
        ui.set_show_icon_picker_modal(true);
        render(Some("icon_picker_modal"));
        ui.set_show_icon_picker_modal(false);

        // Add Instance Modal — verify empty loader state ("Нет сборок NeoForge для этой версии")!
        ui.set_active_tab(0);
        ui.set_show_create_modal(true);
        ui.set_create_mode_idx(0);
        ui.set_new_inst_icon_id(15);
        ui.set_new_inst_icon_image(instance_icon_image(15));
        ui.set_new_inst_loader_idx(3); // NeoForge
        ui.set_new_inst_mc_version("1.12.2".into());
        ui.set_new_inst_loader_version("Нет сборок NeoForge для этой версии".into());
        ui.set_available_loader_versions(ModelRc::from(Rc::new(VecModel::from(
            Vec::<SharedString>::new(),
        ))));
        render(Some("create_modal_empty_loader"));

        // Add Instance Modal — verify 3-column Forge+OptiFine side layout stays strictly locked even with long text!
        ui.set_new_inst_loader_idx(2);
        ui.set_new_inst_mc_version("1.21.10-very-long-snapshot-name".into());
        ui.set_new_inst_loader_version("60.1.18-recommended-extra-long".into());
        ui.set_new_inst_include_optifine(true);
        ui.set_new_inst_optifine_version("HD_U_J7_pre11_ultra_long_version".into());
        ui.set_available_loader_versions(ModelRc::from(Rc::new(VecModel::from(vec![
            SharedString::from("60.1.18-recommended-extra-long"),
            SharedString::from("60.1.17"),
            SharedString::from("60.1.16"),
        ]))));
        for cm in 0..=2 {
            ui.set_create_mode_idx(cm);
            render(if cm == 0 {
                Some("create_modal_forge_optifine")
            } else if cm == 1 {
                Some("create_modal_modpacks")
            } else {
                None
            });
        }
        ui.set_show_create_modal(false);

        // Setup Wizard Step 0 — verify Language Dropdown!
        ui.set_show_setup_wizard(true);
        ui.set_wizard_step(0);
        render(Some("wizard_step0"));

        // Rename Instance Folder Prompt Modal
        ui.set_show_setup_wizard(false);
        ui.set_rename_folder_old("Fabric 1.21.1".into());
        ui.set_rename_folder_new("Survival 1.21.4".into());
        ui.set_rename_folder_inst_name("Survival 1.21.4".into());
        ui.set_show_rename_folder_modal(true);
        render(Some("rename_folder_modal"));
        ui.set_show_rename_folder_modal(false);

        // Custom Accent Color Picker Modal (Screenshot 1!)
        assert_eq!(parse_hex_rgb("#7C5CBF"), Some((124, 92, 191)));
        apply_custom_accent_to_ui(&ui, "#7C5CBF");
        ui.global::<M3>().set_scheme(7);
        ui.set_active_tab(3);
        ui.set_settings_subtab(0);
        ui.set_custom_accent_hex("#7C5CBF".into());
        ui.set_show_color_picker_modal(true);
        render(Some("color_picker_modal"));
        ui.set_show_color_picker_modal(false);

        // Microsoft Skin & Cape Upload Modal (Screenshot 2!)
        ui.set_active_tab(1);
        ui.set_skin_account_name("xeon_e5_2670_v3".into());
        ui.set_skin_status_text("Профиль загружен".into());
        ui.set_skin_is_slim(true);
        ui.set_skin_preview_image(render_placeholder_skin(true, 8));
        ui.set_cape_preview_image(render_placeholder_cape(false));
        ui.set_selected_cape_name("Follower's".into());
        ui.set_available_capes(ModelRc::from(Rc::new(VecModel::from(vec![
            SharedString::from("Без плаща"),
            SharedString::from("Follower's"),
            SharedString::from("Migrator"),
            SharedString::from("Cherry Blossom"),
        ]))));
        ui.set_selected_skin_path("/skins/xeon_e5_2670_v3.png".into());
        ui.set_saved_skins(ModelRc::from(Rc::new(VecModel::from(vec![
            UiSkinEntry {
                name: "xeon_e5_2670_v3".into(),
                path: "/skins/xeon_e5_2670_v3.png".into(),
                thumbnail: render_placeholder_skin(true, 3),
            },
            UiSkinEntry {
                name: "Classic_Steve".into(),
                path: "/skins/Classic_Steve.png".into(),
                thumbnail: render_placeholder_skin(false, 3),
            },
        ]))));
        ui.set_show_skin_modal(true);
        render(Some("skin_upload_modal"));
        ui.set_show_skin_modal(false);

        // Close Confirmation Modal (Minimize to Tray or Quit)
        ui.set_active_tab(0);
        ui.set_close_confirm_remember(true);
        ui.set_show_close_confirm_modal(true);
        render(Some("close_confirm_modal"));
        ui.set_show_close_confirm_modal(false);

        // Verify PNG logo encoder decodes cleanly via Slint Image::load_from_path!
        let tmp_png = std::env::temp_dir().join("minelauncher_icon_test.png");
        let logo_rgba = crate::icon::render_logo_rgba(64);
        let png_bytes = crate::icon::encode_png_rgba(64, 64, &logo_rgba);
        std::fs::write(&tmp_png, &png_bytes).unwrap();
        let loaded_icon = slint::Image::load_from_path(&tmp_png).expect("Valid RFC-2083 PNG");
        assert_eq!((loaded_icon.size().width, loaded_icon.size().height), (64, 64));
        let _ = std::fs::remove_file(&tmp_png);

        // Verify Linux Discord Rich Presence IPC framing & handshake over real UnixListener!
        #[cfg(unix)]
        {
            let sock_path = std::env::temp_dir().join(format!(
                "ml_discord_ipc_test_{}.sock",
                std::process::id()
            ));
            let _ = std::fs::remove_file(&sock_path);
            let listener = std::os::unix::net::UnixListener::bind(&sock_path).unwrap();
            let server_handle = std::thread::spawn(move || {
                let (mut srv, _) = listener.accept().unwrap();
                let (op_hs, hs_body) = crate::discord::read_ipc_frame(&mut srv).unwrap();
                assert_eq!(op_hs, 0); // HANDSHAKE
                assert!(hs_body.contains(crate::discord::DEFAULT_DISCORD_APP_ID));
                crate::discord::write_ipc_frame(
                    &mut srv,
                    1,
                    r#"{"cmd":"DISPATCH","evt":"READY","data":{}}"#,
                )
                .unwrap();
                let (op_act, act_body) = crate::discord::read_ipc_frame(&mut srv).unwrap();
                assert_eq!(op_act, 1); // FRAME (SET_ACTIVITY)
                assert!(act_body.contains("SET_ACTIVITY"));
                assert!(act_body.contains("Fabric 1.21.1"));
            });

            let mut cli = crate::discord::connect_unix_path_and_handshake(
                &sock_path,
                crate::discord::DEFAULT_DISCORD_APP_ID,
            )
            .expect("Discord IPC handshake should succeed");
            let act = crate::discord::DiscordActivity {
                details: "Играет: Fabric 1.21.1".to_string(),
                state: "Minecraft 1.21.1 • Fabric".to_string(),
                start_timestamp: 1700000000,
                custom_client_id: None,
            };
            let payload = crate::discord::build_set_activity_payload(Some(&act), 1, true);
            assert!(payload.contains("\"large_image\":\"grass\""));
            crate::discord::write_ipc_frame(&mut cli, 1, &payload).unwrap();
            server_handle.join().unwrap();
            let _ = std::fs::remove_file(&sock_path);

            // Verify DiscordRpcController clone + drop does NOT kill the background worker
            let ctrl = crate::discord::DiscordRpcController::spawn(Arc::new(|_, _| {}));
            {
                let _cloned = ctrl.clone();
            }
            ctrl.set_launcher_presence(false, true, 0, None, "", 0);
        }

        let non_zero = buf.iter().filter(|p| p.0 != 0).count();
        assert!(non_zero > 500_000, "Expected rich rendered frame, got {non_zero} non-zero pixels");
        assert_eq!(LauncherConfig::default().meta_url, DEFAULT_FREESM_META_URL);
        assert!(ui.get_new_inst_name().is_empty());
        assert!(ui.get_modpack_search_query().is_empty());

        // Verify Linux config directory uses ~/.config/axylauncher
        #[cfg(target_os = "linux")]
        {
            let cfg_dir = get_config_dir();
            let cfg_str = cfg_dir.to_string_lossy();
            assert!(
                cfg_str.contains(".config") || std::env::var("XDG_CONFIG_HOME").is_ok(),
                "Expected config dir in .config, got {}",
                cfg_str
            );
            assert!(cfg_str.ends_with("axylauncher"));
        }

        // Verify 9-language i18n translations
        assert_eq!(i18n::translate("Настройки", "Русский (RU)"), "Настройки");
        assert_eq!(i18n::translate("Настройки", "English (US)"), "Settings");
        assert_eq!(i18n::translate("Настройки", "Українська (UA)"), "Налаштування");
        assert_eq!(i18n::translate("Настройки", "Español (ES)"), "Ajustes");
        assert_eq!(i18n::translate("Настройки", "Français (FR)"), "Paramètres");
        assert_eq!(i18n::translate("Настройки", "Deutsch (DE)"), "Einstellungen");
        assert_eq!(i18n::translate("Настройки", "Polski (PL)"), "Ustawienia");
        assert_eq!(i18n::translate("Настройки", "中文 (ZH)"), "设置");
        assert_eq!(i18n::translate("Настройки", "日本語 (JA)"), "設定");

        // Verify UI icon packs, detailed cat presets, and logo validation
        let tmp_packs = std::env::temp_dir().join("axylauncher_ui_packs_test");
        let _ = std::fs::remove_dir_all(&tmp_packs);
        crate::ui_icons::ensure_packs_readme(&tmp_packs);
        let opts = crate::ui_icons::list_icon_theme_options(&tmp_packs);
        assert!(opts.contains(&"Material".to_string()));
        assert!(opts.contains(&"Контурные".to_string()));
        assert!(opts.contains(&"Пиксельные".to_string()));
        let _ = std::fs::remove_dir_all(&tmp_packs);

        for p in 1..=4 {
            assert!(crate::cats::render_cat_preset(p).is_some());
        }
        assert!(crate::instance_icons::detect_image_ext(b"\x89PNG\r\n\x1a\n").is_some());
        assert_eq!(crate::instance_icons::detect_image_ext(b"BM\x00\x00"), Some("bmp"));
        assert_eq!(crate::instance_icons::detect_image_ext(b"\x00\x00\x01\x00"), Some("ico"));
        assert_eq!(crate::instance_icons::detect_image_ext(b"\xEF\xBB\xBF  <svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"), Some("svg"));
        assert!(crate::instance_icons::detect_image_ext(b"not_an_image").is_none());
        assert_eq!(i18n::translate("Оба", "English (US)"), "Both");
        assert_eq!(i18n::translate("Оба", "Українська (UA)"), "Обидва");
        assert_eq!(i18n::translate("Новости лаунчера ещё не указаны (Настройки → API)", "English (US)"), "Launcher news source not configured yet (Settings → API)");
        assert!(image::load_from_memory_with_format(
            b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;",
            image::ImageFormat::Gif
        ).is_ok());
        assert!(image::ImageFormat::WebP.reading_enabled());
    }

    #[test]
    fn test_updater_version_parsing_and_sync() {
        assert_eq!(updater::parse_ver_tuple("v0.3.0"), vec![0, 3]);
        assert_eq!(updater::parse_ver_tuple("0.3.0-beta"), vec![0, 3]);
        assert_eq!(updater::parse_ver_tuple("1.0.0"), vec![1]);
        assert!(updater::parse_ver_tuple("v0.3.1") > updater::parse_ver_tuple("0.3.0"));
        assert_eq!(updater::parse_ver_tuple("v0.5.5"), updater::parse_ver_tuple(updater::APP_VERSION));
    }

    #[test]
    fn test_crash_log_analyzer() {
        assert_eq!(
            launcher::analyze_crash_logs(&[
                "[main/INFO]: Starting Minecraft".to_string(),
                "java.lang.OutOfMemoryError: Java heap space".to_string(),
            ]),
            Some("Нехватка оперативной памяти (OutOfMemoryError). Увеличьте максимум RAM в настройках сборки.")
        );
        assert_eq!(
            launcher::analyze_crash_logs(&[
                "java.lang.UnsupportedClassVersionError: class file version 65.0".to_string(),
            ]),
            Some("Несовместимая версия Java (UnsupportedClassVersionError). Выберите подходящую Java в настройках.")
        );
        assert_eq!(
            launcher::analyze_crash_logs(&[
                "net.fabricmc.loader.impl.FormattedException: ModResolutionException".to_string(),
            ]),
            Some("Отсутствует обязательная зависимость мода. Проверьте список модов и установите недостающую библиотеку.")
        );
        assert_eq!(
            launcher::analyze_crash_logs(&[
                "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError".to_string(),
            ]),
            Some("Конфликт модов или Mixin. Попробуйте отключить недавно добавленные моды.")
        );
        assert_eq!(
            launcher::analyze_crash_logs(&["GLFW error 65542: WGL: The driver does not appear to support OpenGL".to_string()]),
            Some("Ошибка графического драйвера (OpenGL/GLFW). Обновите драйверы видеокарты или попробуйте переключить GPU/Zink.")
        );
        assert_eq!(
            launcher::analyze_crash_logs(&["[main/INFO]: Sound engine started".to_string()]),
            None
        );
    }

    #[test]
    fn test_new_i18n_keys_all_languages() {
        let langs = [
            "English (US)",
            "Українська (UA)",
            "Español (ES)",
            "Français (FR)",
            "Deutsch (DE)",
            "Polski (PL)",
            "中文 (ZH)",
            "日本語 (JA)",
        ];
        let keys = [
            "Открыть AxyLauncher",
            "Выход",
            "В меню AxyLauncher",
            "Выбрано:",
            "Выбор сборки Minecraft",
            "Играет:",
            "Отправлен сигнал завершения игры",
            "Установлена зависимость:",
            "Внимание: обнаружен возможный конфликт или дубликат мода:",
            "Предупреждение о несовместимости:",
            "Диагностика краша",
            "Нехватка оперативной памяти (OutOfMemoryError). Увеличьте максимум RAM в настройках сборки.",
            "Несовместимая версия Java (UnsupportedClassVersionError). Выберите подходящую Java в настройках.",
            "Отсутствует обязательная зависимость мода. Проверьте список модов и установите недостающую библиотеку.",
            "Конфликт модов или Mixin. Попробуйте отключить недавно добавленные моды.",
            "Ошибка графического драйвера (OpenGL/GLFW). Обновите драйверы видеокарты или попробуйте переключить GPU/Zink.",
            "Не удалось подключиться или проверить сессию аккаунта. Проверьте аккаунт и подключение к сети.",
        ];
        for key in keys {
            for lang in langs {
                let translated = i18n::translate(key, lang);
                assert!(!translated.is_empty(), "Empty translation for '{}' in {}", key, lang);
                if lang != "Українська (UA)" || key != "Выбрано:" {
                    assert_ne!(
                        translated, key,
                        "Missing translation for '{}' in {}",
                        key, lang
                    );
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn capture_readme_screenshots() {
        use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
        use slint::platform::Platform;
        use slint::{PhysicalSize, Rgb8Pixel};

        struct ShotPlatform {
            window: Rc<MinimalSoftwareWindow>,
        }
        impl Platform for ShotPlatform {
            fn create_window_adapter(
                &self,
            ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
                Ok(self.window.clone())
            }
        }

        let sw = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        sw.set_size(PhysicalSize::new(1260, 800));
        let _ = slint::platform::set_platform(Box::new(ShotPlatform { window: sw.clone() }));

        let ui = MainWindow::new().expect("MainWindow init");
        ui.global::<Tr>()
            .on_translate(|key, _rev| SharedString::from(i18n::translate_current(key.as_str())));
        ui.set_app_icon(render_logo_slint_image(128));

        let mut cfg = LauncherConfig::default();
        cfg.language = "English (US)".to_string();
        cfg.use_system_locale = false;
        cfg.theme_scheme = 5;
        cfg.light_theme = false;
        cfg.enable_ui_animations = false;

        let mut i1 = Instance::new_default(
            "fabric-1.21.4".into(),
            "Fabric 1.21.4 Optimized".into(),
            "Survival".into(),
            "1.21.4".into(),
            LoaderType::Fabric,
            "0.16.10".into(),
            false,
            None,
            "Готов",
        );
        i1.icon_id = 1;
        i1.total_playtime_minutes = 415;

        let mut i2 = Instance::new_default(
            "neoforge-1.21.1".into(),
            "NeoForge Tech & Magic".into(),
            "Modpacks".into(),
            "1.21.1".into(),
            LoaderType::NeoForge,
            "21.1.128".into(),
            false,
            None,
            "Готов",
        );
        i2.icon_id = 7;
        i2.total_playtime_minutes = 185;

        let mut i3 = Instance::new_default(
            "forge-1.20.1".into(),
            "Forge 1.20.1 + Shaders".into(),
            "Modpacks".into(),
            "1.20.1".into(),
            LoaderType::Forge,
            "47.3.12".into(),
            true,
            Some("HD_U_I6".into()),
            "Готов",
        );
        i3.icon_id = 14;
        i3.total_playtime_minutes = 95;

        let mut i4 = Instance::new_default(
            "horizon-rust".into(),
            "Horizon (Minecraft on Rust)".into(),
            "Clients".into(),
            "26.3".into(),
            LoaderType::Horizon,
            "latest".into(),
            false,
            None,
            "Готов",
        );
        i4.icon_id = 22;

        let mut i5 = Instance::new_default(
            "vanilla-1.21.4".into(),
            "Vanilla 1.21.4".into(),
            "Survival".into(),
            "1.21.4".into(),
            LoaderType::Vanilla,
            "".into(),
            false,
            None,
            "Готов",
        );
        i5.icon_id = 0;

        cfg.instances = vec![i1, i2, i3, i4, i5];
        cfg.selected_instance_id = Some("fabric-1.21.4".to_string());
        cfg.accounts.push(Account {
            id: "demo-acc".into(),
            username: "Steve".into(),
            uuid: "8667ba71b85a4004af54457a9734eed7".into(),
            account_type: AccountType::Microsoft,
            access_token: String::new(),
            refresh_token: None,
            auth_server_url: None,
            auth_login_url: None,
            auth_refresh_url: None,
            offline_skin_path: None,
            offline_skin_slim: false,
        });
        cfg.selected_account_id = Some("demo-acc".into());

        sync_ui_from_config(&ui, &cfg);
        ui.set_status_text("Готов".into());
        ui.set_available_mc_versions(ModelRc::from(Rc::new(VecModel::from(vec![
            SharedString::from("1.21.4"),
            SharedString::from("1.21.3"),
            SharedString::from("1.21.1"),
            SharedString::from("1.20.6"),
            SharedString::from("1.20.4"),
            SharedString::from("1.20.1"),
            SharedString::from("1.19.4"),
            SharedString::from("1.19.2"),
            SharedString::from("1.18.2"),
            SharedString::from("1.16.5"),
            SharedString::from("1.12.2"),
        ]))));
        ui.set_available_loader_versions(ModelRc::from(Rc::new(VecModel::from(vec![
            SharedString::from("0.16.10"),
            SharedString::from("0.16.9"),
            SharedString::from("0.16.7"),
            SharedString::from("0.16.5"),
        ]))));
        ui.set_modpack_search_results(ModelRc::from(Rc::new(VecModel::from(vec![
            UiModHit {
                project_id: "fabulously-optimized".into(),
                provider: "Modrinth".into(),
                title: "Fabulously Optimized".into(),
                author: "robotkoer".into(),
                description: "A simple Minecraft modpack focusing on performance and graphics enhancements.".into(),
                downloads: "14.2M".into(),
                mc_version: "1.21.4".into(),
                loader: "Fabric".into(),
                icon: instance_icon_image(1),
            },
            UiModHit {
                project_id: "simply-optimized".into(),
                provider: "Modrinth".into(),
                title: "Simply Optimized".into(),
                author: "hyperdefined".into(),
                description: "High-FPS optimization modpack tuned for modern Fabric versions.".into(),
                downloads: "6.8M".into(),
                mc_version: "1.21.4".into(),
                loader: "Fabric".into(),
                icon: instance_icon_image(5),
            },
            UiModHit {
                project_id: "cobblemon-modpack".into(),
                provider: "Modrinth".into(),
                title: "Cobblemon Official Modpack".into(),
                author: "Cobblemon".into(),
                description: "The official Cobblemon experience with quality-of-life and performance mods.".into(),
                downloads: "3.9M".into(),
                mc_version: "1.21.1".into(),
                loader: "NeoForge".into(),
                icon: instance_icon_image(12),
            },
            UiModHit {
                project_id: "additive".into(),
                provider: "Modrinth".into(),
                title: "Additive".into(),
                author: "Devon".into(),
                description: "Performance and OptiFine parity pack built for Fabric and Quilt.".into(),
                downloads: "2.1M".into(),
                mc_version: "1.21.4".into(),
                loader: "Fabric".into(),
                icon: instance_icon_image(18),
            },
        ]))));

        let out_dir = PathBuf::from("docs/screenshots");
        let _ = std::fs::create_dir_all(&out_dir);

        let render_to = |filename: &str| {
            let mut buf = vec![Rgb8Pixel { r: 0, g: 0, b: 0 }; 1260 * 800];
            sw.draw_if_needed(|renderer| {
                renderer.render(&mut buf, 1260);
            });
            sw.request_redraw();
            sw.draw_if_needed(|renderer| {
                renderer.render(&mut buf, 1260);
            });
            let mut raw = Vec::with_capacity(1260 * 800 * 3);
            for p in &buf {
                raw.push(p.r);
                raw.push(p.g);
                raw.push(p.b);
            }
            let img = image::RgbImage::from_raw(1260, 800, raw).expect("rgb image");
            img.save(out_dir.join(filename)).expect("save screenshot");
        };

        // 1. Main Instances view
        ui.set_active_tab(0);
        ui.set_show_create_modal(false);
        render_to("instances.png");

        // 2. Create Instance modal (Custom Instance)
        ui.set_new_inst_name("My Fabric World".into());
        ui.set_new_inst_mc_version("1.21.4".into());
        ui.set_new_inst_loader_idx(1);
        ui.set_new_inst_loader_version("0.16.10".into());
        ui.set_create_mode_idx(0);
        ui.set_show_create_modal(true);
        render_to("create_instance.png");

        // 3. Modpack Browser modal
        ui.set_create_mode_idx(1);
        ui.set_external_provider_idx(0);
        render_to("modpacks.png");

        // 4. Settings view (Appearance)
        ui.set_show_create_modal(false);
        ui.set_active_tab(3);
        ui.set_settings_subtab(0);
        render_to("settings.png");
    }
}
