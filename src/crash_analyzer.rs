use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashFixAction {
    IncreaseRam { suggested_mb: u32 },
    SwitchJava { required_major: u32 },
    DisableMod { mod_hint: String },
    OpenModsTab,
    OpenConfigFolder { file_hint: String },
    ToggleZinkOrGpu,
    RefreshAccount,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    pub summary_key: &'static str,
    pub detail: String,
    pub action: CrashFixAction,
    pub action_label_key: &'static str,
}

fn class_version_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"class file version (\d+)\.\d+").unwrap())
}

fn mixin_mod_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)mixin apply for mod ([a-zA-Z0-9_\-\.]+) failed|from mod ([a-zA-Z0-9_\-\.]+)")
            .unwrap()
    })
}

fn fabric_mod_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"Mod '([^']+)' \(([a-zA-Z0-9_\-\.]+)\)|mod '([a-zA-Z0-9_\-\.]+)'").unwrap()
    })
}

fn forge_mod_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)Mod File:\s*([^\s/\\]+\.jar)|Failure message:.*?\(([a-zA-Z0-9_\-]+)\)|Mod ID:\s*'([a-zA-Z0-9_\-]+)'",
        )
        .unwrap()
    })
}

fn config_toml_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([a-zA-Z0-9_\-\./\\]+\.(?:toml|json5?|cfg))").unwrap())
}

fn extract_mod_culprit(tail: &[String]) -> Option<String> {
    for line in tail.iter().rev() {
        if let Some(caps) = mixin_mod_re().captures(line) {
            if let Some(m) = caps.get(1).or_else(|| caps.get(2)) {
                let s = m.as_str().trim();
                if !s.is_empty() && s != "minecraft" && s != "fabricloader" && s != "forge" {
                    return Some(s.to_string());
                }
            }
        }
        if let Some(caps) = forge_mod_re().captures(line) {
            if let Some(m) = caps.get(1).or_else(|| caps.get(2)).or_else(|| caps.get(3)) {
                let s = m.as_str().trim();
                if !s.is_empty() && s != "minecraft" && s != "forge" && s != "neoforge" {
                    return Some(s.to_string());
                }
            }
        }
        if let Some(caps) = fabric_mod_re().captures(line) {
            if let Some(m) = caps.get(2).or_else(|| caps.get(3)).or_else(|| caps.get(1)) {
                let s = m.as_str().trim();
                if !s.is_empty() && s != "minecraft" && s != "java" && s != "fabricloader" {
                    return Some(s.to_string());
                }
            }
        }
    }
    None
}

/// Inspect the tail of a game log and return a structured `CrashReport` with a suggested quick-fix action.
pub fn analyze_crash(lines: &[String]) -> Option<CrashReport> {
    let start = lines.len().saturating_sub(300);
    let tail = &lines[start..];

    for line in tail.iter().rev() {
        let low = line.to_lowercase();

        if low.contains("outofmemoryerror")
            || low.contains("insufficient memory for the java runtime")
        {
            return Some(CrashReport {
                summary_key: "Нехватка оперативной памяти (OutOfMemoryError). Увеличьте максимум RAM в настройках сборки.",
                detail: "OutOfMemoryError".to_string(),
                action: CrashFixAction::IncreaseRam { suggested_mb: 6144 },
                action_label_key: "Увеличить RAM (+2 ГБ)",
            });
        }

        if low.contains("unsupportedclassversionerror")
            || low.contains("compiled by a more recent version of the java runtime")
        {
            let required_major = tail
                .iter()
                .rev()
                .find_map(|l| {
                    class_version_re()
                        .captures(l)
                        .and_then(|c| c.get(1))
                        .and_then(|m| m.as_str().parse::<u32>().ok())
                        .and_then(|cv| cv.checked_sub(44))
                })
                .unwrap_or(21);
            return Some(CrashReport {
                summary_key: "Несовместимая версия Java (UnsupportedClassVersionError). Выберите подходящую Java в настройках.",
                detail: format!("Java {}+", required_major),
                action: CrashFixAction::SwitchJava { required_major },
                action_label_key: "Сбросить Java на авто",
            });
        }

        if low.contains("com.electronwill.nightconfig")
            || (low.contains("parsingexception") && low.contains("config"))
        {
            let file_hint = tail
                .iter()
                .rev()
                .find_map(|l| {
                    config_toml_re()
                        .captures(l)
                        .and_then(|c| c.get(1))
                        .map(|m| m.as_str().to_string())
                })
                .unwrap_or_else(|| "config/".to_string());
            return Some(CrashReport {
                summary_key: "Повреждён файл конфигурации мода (TOML/JSON). Удалите или исправьте его в папке config.",
                detail: file_hint.clone(),
                action: CrashFixAction::OpenConfigFolder { file_hint },
                action_label_key: "Открыть папку config",
            });
        }

        if low.contains("modresolutionexception")
            || low.contains("missing or unsupported mandatory dependencies")
            || low.contains("missingmodexception")
            || (low.contains("requires any version of") && low.contains("missing"))
        {
            let detail = extract_mod_culprit(tail).unwrap_or_default();
            return Some(CrashReport {
                summary_key: "Отсутствует обязательная зависимость мода. Проверьте список модов и установите недостающую библиотеку.",
                detail,
                action: CrashFixAction::OpenModsTab,
                action_label_key: "Открыть моды",
            });
        }

        if low.contains("mixinapplyerror")
            || low.contains("mixintransformererror")
            || low.contains("invalidmixinexception")
            || low.contains("incompatible mods found")
            || low.contains("modloadingexception")
        {
            if let Some(mod_hint) = extract_mod_culprit(tail) {
                return Some(CrashReport {
                    summary_key: "Конфликт модов или Mixin. Попробуйте отключить недавно добавленные моды.",
                    detail: mod_hint.clone(),
                    action: CrashFixAction::DisableMod { mod_hint },
                    action_label_key: "Отключить мод",
                });
            }
            return Some(CrashReport {
                summary_key: "Конфликт модов или Mixin. Попробуйте отключить недавно добавленные моды.",
                detail: String::new(),
                action: CrashFixAction::OpenModsTab,
                action_label_key: "Открыть моды",
            });
        }

        if low.contains("glfw error")
            || low.contains("unable to initialize sdl")
            || low.contains("no available video device")
            || low.contains("nsinternalinconsistencyexception")
            || low.contains("pixel format not accelerated")
            || low.contains("glxbadfbconfig")
            || low.contains("failed to create window")
        {
            return Some(CrashReport {
                summary_key: "Ошибка графического драйвера (OpenGL/GLFW). Обновите драйверы видеокарты или попробуйте переключить GPU/Zink.",
                detail: "OpenGL / GLFW / SDL".to_string(),
                action: CrashFixAction::ToggleZinkOrGpu,
                action_label_key: "Включить Zink",
            });
        }

        if low.contains("invalidsessionexception")
            || low.contains("failed to verify username")
            || (low.contains("authenticationexception")
                && !low.contains("failed to fetch user properties")
                && !low.contains("minecraftclienthttpexception"))
        {
            return Some(CrashReport {
                summary_key: "Не удалось подключиться или проверить сессию аккаунта. Проверьте аккаунт и подключение к сети.",
                detail: "Authentication".to_string(),
                action: CrashFixAction::RefreshAccount,
                action_label_key: "Открыть аккаунты",
            });
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_oom_and_suggests_ram_increase() {
        let logs = vec![
            "[main/ERROR]: java.lang.OutOfMemoryError: Java heap space".to_string(),
        ];
        let report = analyze_crash(&logs).expect("expected OOM report");
        assert!(matches!(report.action, CrashFixAction::IncreaseRam { .. }));
    }

    #[test]
    fn extracts_required_java_major_from_class_version() {
        let logs = vec![
            "java.lang.UnsupportedClassVersionError: net/minecraft/client/main/Main has been compiled by a more recent version of the Java Runtime (class file version 65.0), this version of the Java Runtime only recognizes class file versions up to 61.0".to_string(),
        ];
        let report = analyze_crash(&logs).expect("expected Java version report");
        assert_eq!(report.action, CrashFixAction::SwitchJava { required_major: 21 });
        assert_eq!(report.detail, "Java 21+");
    }

    #[test]
    fn extracts_culprit_mod_from_mixin_crash() {
        let logs = vec![
            "org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError: An unexpected critical error was encountered".to_string(),
            "Caused by: org.spongepowered.asm.mixin.throwables.MixinApplyError: Mixin [sodium-extra.mixins.json] from phase [DEFAULT] in config [sodium-extra.mixins.json] from mod sodium-extra FAILED during APPLY".to_string(),
        ];
        let report = analyze_crash(&logs).expect("expected Mixin report");
        assert_eq!(
            report.action,
            CrashFixAction::DisableMod {
                mod_hint: "sodium-extra".to_string()
            }
        );
    }

    #[test]
    fn detects_corrupted_nightconfig_toml() {
        let logs = vec![
            "com.electronwill.nightconfig.core.io.ParsingException: Not enough data available in config/sodium-options.toml".to_string(),
        ];
        let report = analyze_crash(&logs).expect("expected config report");
        assert!(matches!(
            report.action,
            CrashFixAction::OpenConfigFolder { ref file_hint } if file_hint.contains("sodium-options.toml")
        ));
    }

    #[test]
    fn detects_sdl_video_device_crash_over_offline_auth_warning() {
        let logs = vec![
            "[Download-2/ERROR]: Failed to fetch user properties".to_string(),
            "at knot//com.mojang.authlib.exceptions.MinecraftClientHttpException.toAuthenticationException(MinecraftClientHttpException.java:67)".to_string(),
            "java.lang.IllegalStateException: Unable to initialize SDL: No available video device".to_string(),
        ];
        let report = analyze_crash(&logs).expect("expected SDL graphics report");
        assert_eq!(report.action, CrashFixAction::ToggleZinkOrGpu);
    }
}
