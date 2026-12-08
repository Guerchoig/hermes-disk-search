//! Резидент `llm-host`: адрес фасада, живость, pid-файл (V2-15) и фоновое задание
//! перезапуска (V2-16). Перенесено из `lib.rs` без изменения поведения
//! (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use hds_core::config::{dig, Config};
use hds_core::http;

use crate::{find_exe, typed};

/// Базовый `(host, port)` фасада `llm-host` из `chat.base_url`.
pub(crate) fn llm_host_addr(cfg: &Config) -> Option<(String, u16)> {
    // Шаг 6 плана: `chat.base_url` из типизированного конфига, `dig` — фолбэк.
    let base = match typed(cfg) {
        Some(t) => t.chat().base_url.clone(),
        None => dig(cfg, "chat.base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("http://127.0.0.1:8010/v1")
            .to_string(),
    };
    hds_app::domain::split_base(&base)
        .ok()
        .map(|(h, p, _)| (h, p))
}

pub(crate) fn llm_host_healthy(host: &str, port: u16, timeout: std::time::Duration) -> bool {
    matches!(
        http::request(host, port, "GET", "/health", &[], None, timeout),
        Ok(r) if (200..300).contains(&r.status)
    )
}

/// Путь к бинарю резидента `llm_host(.exe)`: рядом с текущим `hds`, иначе
/// `bin/` → `target/release/` → `target/debug/` (dev-дерево).
pub(crate) fn llm_host_exe() -> Option<std::path::PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["llm_host.exe", "llm_host"]
    } else {
        &["llm_host", "llm_host.exe"]
    };
    find_exe(names)
}

/// pid-файл резидента: `Some(pid)` — процесс жив, `None` — мёртв/мусор.
///
/// Компактная копия `hds_llama::resident::owner_pid` (та же логика чтения pid и
/// проверки живости): hds-ui сознательно не зависит от hds-llama, а кнопке
/// «Перезапустить llm-host» нужно отличать устаревший pid-файл (резидент упал
/// нативно и файл не освободил) от живого процесса.
pub(crate) fn resident_owner_pid(path: &std::path::Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let pid: u32 = text.trim().parse().ok()?;
    if pid == 0 || !process_alive(pid) {
        return None;
    }
    Some(pid)
}

/// Жив ли процесс.
///
/// V2-6 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md` §4): реализация одна на
/// workspace — `hds_platform::process::pid_alive` (`OpenProcess` +
/// `GetExitCodeProcess`), поэтому `hds-ui` остаётся без `unsafe` и без `tasklist`.
pub(crate) fn process_alive(pid: u32) -> bool {
    hds_platform::process::pid_alive(pid)
}

/// Принудительно завершить процесс резидента (`taskkill /T /F`) — как
/// `llm_host stop --force`. `false` — не удалось (пусть пользователь действует
/// вручную).
pub(crate) fn terminate_process(pid: u32) -> bool {
    hds_platform::process::terminate(pid)
}
