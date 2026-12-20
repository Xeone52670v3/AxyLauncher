use crate::models::LauncherConfig;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub static LOG_MAX_LINES: AtomicUsize = AtomicUsize::new(2000);
pub static LOG_STOP_ON_OVERFLOW: AtomicBool = AtomicBool::new(false);
pub static LOG_UI_FLUSH_PENDING: AtomicBool = AtomicBool::new(false);
pub static INST_LOG_UI_FLUSH_PENDING: AtomicBool = AtomicBool::new(false);

pub fn sync_log_limits_from_cfg(cfg: &LauncherConfig) {
    LOG_MAX_LINES.store(cfg.log_history_limit.clamp(100, 100_000), Ordering::Relaxed);
    LOG_STOP_ON_OVERFLOW.store(cfg.stop_logging_on_overflow, Ordering::Relaxed);
}

pub fn render_filtered_log(lines: &[String], filter_idx: i32) -> String {
    let filtered: Vec<&str> = lines
        .iter()
        .map(|s| s.as_str())
        .filter(|line| match filter_idx {
            1 => {
                let l = line.to_lowercase();
                l.contains("error")
                    || l.contains("ошибка")
                    || l.contains("exception")
                    || l.contains("fatal")
                    || l.contains("[stderr]")
            }
            2 => {
                let l = line.to_lowercase();
                l.contains("warn") || l.contains("предупреждение") || l.contains("внимание")
            }
            _ => true,
        })
        .collect();
    if filtered.is_empty() {
        "Нет записей для выбранного фильтра.\n".to_string()
    } else {
        let mut out = filtered.join("\n");
        out.push('\n');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_errors_and_warnings() {
        let lines = vec![
            "[INFO] Booting game".to_string(),
            "[WARN] Deprecated config key".to_string(),
            "[STDERR] java.lang.NullPointerException".to_string(),
        ];
        let errs = render_filtered_log(&lines, 1);
        assert!(errs.contains("NullPointerException"));
        assert!(!errs.contains("Booting game"));

        let warns = render_filtered_log(&lines, 2);
        assert!(warns.contains("Deprecated config key"));
        assert!(!warns.contains("NullPointerException"));

        let all = render_filtered_log(&lines, 0);
        assert!(all.contains("Booting game"));
        assert!(all.contains("NullPointerException"));
    }
}
