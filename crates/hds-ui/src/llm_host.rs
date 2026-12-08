//! Резидент `llm-host`: адрес фасада, живость, pid-файл (V2-15) и фоновое задание
//! перезапуска (V2-16). Перенесено из `lib.rs` без изменения поведения
//! (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use std::sync::{Mutex, OnceLock};

use hds_core::config::{dig, load, project_root, Config};
use hds_core::http;

use serde_json::{json, Value};

use crate::{find_exe, spawn_detached, typed};

/// Базовый `(host, port)` фасада `llm-host` из `chat.base_url`.
fn llm_host_addr(cfg: &Config) -> Option<(String, u16)> {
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

fn llm_host_healthy(host: &str, port: u16, timeout: std::time::Duration) -> bool {
    matches!(
        http::request(host, port, "GET", "/health", &[], None, timeout),
        Ok(r) if (200..300).contains(&r.status)
    )
}

/// Путь к бинарю резидента `llm_host(.exe)`: рядом с текущим `hds`, иначе
/// `bin/` → `target/release/` → `target/debug/` (dev-дерево).
fn llm_host_exe() -> Option<std::path::PathBuf> {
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
fn resident_owner_pid(path: &std::path::Path) -> Option<u32> {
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
fn terminate_process(pid: u32) -> bool {
    hds_platform::process::terminate(pid)
}

// --- Фоновое задание перезапуска llm-host: этапы для карточек UI ------------------

/// Состояние одного фонового задания (смена модели чата / перезапуск резидента).
#[derive(Clone)]
struct LlmJob {
    kind: String,
    stage: String,
    detail: String,
    started: std::time::Instant,
    result: Option<Value>,
}

static LLM_JOB: OnceLock<Mutex<Option<LlmJob>>> = OnceLock::new();

/// Начать задание. `false` — другое задание ещё идёт (или не выгружено за 10 мин:
/// зависший поток — считаем его мёртвым и поднимаем новое).
pub(crate) fn llm_job_start(kind: &str, detail: &str) -> bool {
    let slot = LLM_JOB.get_or_init(|| Mutex::new(None));
    let mut g = match slot.lock() {
        Ok(g) => g,
        Err(_) => return false,
    };
    if let Some(j) = g.as_ref() {
        if j.result.is_none() && j.started.elapsed().as_secs() < 600 {
            return false;
        }
    }
    *g = Some(LlmJob {
        kind: kind.to_string(),
        stage: "старт".to_string(),
        detail: detail.to_string(),
        started: std::time::Instant::now(),
        result: None,
    });
    true
}

/// Отметить этап (вызывается из потока задания; вне задания — ничего не делает).
fn llm_progress(stage: &str, detail: impl Into<String>) {
    if let Some(mut g) = LLM_JOB.get().and_then(|m| m.lock().ok()) {
        if let Some(j) = g.as_mut() {
            if j.result.is_none() {
                j.stage = stage.to_string();
                j.detail = detail.into();
            }
        }
    }
}

/// Завершить задание с результатом (остаётся доступным до следующего старта).
pub(crate) fn llm_job_finish(res: Value) {
    if let Some(mut g) = LLM_JOB.get().and_then(|m| m.lock().ok()) {
        if let Some(j) = g.as_mut() {
            j.stage = "готово".to_string();
            j.result = Some(res);
        }
    }
}

/// `GET /api/llm-host/job`: ход фонового задания (этап, деталь, таймер, результат).
pub fn llm_job_json() -> Value {
    match LLM_JOB
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.clone())
    {
        Some(j) => json!({
            "running": j.result.is_none(),
            "kind": j.kind,
            "stage": j.stage,
            "detail": j.detail,
            "elapsed_sec": j.started.elapsed().as_secs(),
            "result": j.result,
        }),
        None => json!({
            "running": false, "kind": "", "stage": "", "detail": "",
            "elapsed_sec": 0, "result": Value::Null,
        }),
    }
}

/// `POST /api/llm-host/restart`: остановить резидент `llm-host` и поднять заново.
///
/// Свой процесс нельзя перезапустить «сам в себе», но резидент — отдельный, поэтому
/// UI (`hds ui`): (1) просит фасад `:8010` завершиться (`/internal/stop`),
/// (2) ждёт освобождения портов и pid-файла, (3) запускает `llm_host run` заново
/// (detached, без окна) и (4) ждёт `/health`. Модель грузится лениво — первый ответ
/// после перезапуска будет с задержкой.
pub fn llm_host_restart() -> Value {
    let cfg = match load() {
        Ok(c) => c,
        Err(e) => return json!({ "ok": false, "msg": e.message() }),
    };
    let (host, port) = match llm_host_addr(&cfg) {
        Some(a) => a,
        None => return json!({ "ok": false, "msg": "не разобрать chat.base_url" }),
    };
    let exe = match llm_host_exe() {
        Some(p) => p,
        None => {
            return json!({ "ok": false,
                "msg": "не найден бинарь llm_host (рядом с hds / bin / target/{release,debug})" })
        }
    };
    // M2 T2: pid-файл резидента — в каталоге состояния (server — ProgramData).
    // Конфиг уже прочитан выше: повторное чтение подряд (до цикла ожидания) ничего
    // не добавляло — контроль фазы D, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §9.
    let pid_file = hds_core::config::state_dir(&cfg)
        .join("data")
        .join("llm-host.pid");

    // 1. Остановка, если резидент отвечает (или остался pid-файл).
    llm_progress("остановка", "прошу резидента завершиться (/internal/stop)");
    let was_up = llm_host_healthy(&host, port, std::time::Duration::from_secs(2));
    if was_up || pid_file.exists() {
        let _ = http::request(
            &host,
            port,
            "POST",
            "/internal/stop",
            &[],
            None,
            std::time::Duration::from_secs(10),
        );
    }
    // 2. Ждём остановки: порт не отвечает И pid-файл снят (макс ~60 c).
    let mut stopped = !was_up && !pid_file.exists();
    for it in 0..120 {
        llm_progress(
            "остановка",
            format!("жду завершения резидента… {} с", it / 2),
        );
        if stopped {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        stopped =
            !pid_file.exists() && !llm_host_healthy(&host, port, std::time::Duration::from_secs(1));
    }
    if !stopped {
        // Резидент не сдался сам. Разбираем, почему:
        // а) pid-файл остался от УМЕРШЕГО резидента (нативный краш не освобождает
        //    файл; живой инцидент 05.10.2026) — файл устаревший, снимаем и
        //    продолжаем: запускать новый резидент ничто не мешает;
        // б) процесс жив, но HTTP не отвечает (движок завис) — завершаем по
        //    pid-файлу принудительно (как `llm_host stop --force`), снимаем
        //    pid-файл и продолжаем. Случай «пока жив и мы не смогли» — отмена.
        match resident_owner_pid(&pid_file) {
            None => {
                let _ = std::fs::remove_file(&pid_file);
            }
            Some(pid) => {
                llm_progress(
                    "остановка",
                    format!("резидент (pid {pid}) не завершился — завершаю принудительно"),
                );
                if !terminate_process(pid) {
                    return json!({ "ok": false,
                        "msg": format!(
                            "резидент (pid {pid}) не отвечает на stop и не завершается \
                             принудительно — используйте `llm_host stop --force` вручную"
                        ) });
                }
                let _ = std::fs::remove_file(&pid_file);
                // процесс мог держать порт — даём ОС время освободить.
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
        }
    }

    // 3. Запуск заново (detached, без окна) — общий хелпер `spawn_detached`.
    // cwd резидента — корень проекта (как раньше: рантайм движка/модели рядом с exe);
    // файлы состояния (pid/log/heartbeat) резидент сам кладёт в state_dir (M2 T2).
    let root = project_root();
    let pid = match spawn_detached(&exe, &["run"], &root) {
        Ok(p) => p,
        Err(e) => {
            return json!({ "ok": false, "msg": format!("не запустить {}: {e}", exe.display()) })
        }
    };

    llm_progress(
        "запуск",
        format!("резидент запущен (pid {pid}) — жду /health: загрузка модели может занять минуты"),
    );
    let mut up = false;
    for it in 0..360 {
        llm_progress(
            "запуск",
            format!("жду /health… {} с (загрузка модели)", it / 2),
        );
        std::thread::sleep(std::time::Duration::from_millis(500));
        if llm_host_healthy(&host, port, std::time::Duration::from_secs(1)) {
            up = true;
            break;
        }
    }
    if up {
        json!({ "ok": true, "msg": format!("llm-host перезапущен (pid {pid})"), "pid": pid })
    } else {
        json!({ "ok": false,
            "msg": format!("llm-host запущен (pid {pid}), но /health не ответил за 180 с — см. data/logs/llm-host.log") })
    }
}
