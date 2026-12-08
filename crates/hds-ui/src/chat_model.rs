//! Роль `chat` общего llama-рантайма: спецификатор модели, список GGUF, смена
//! активной модели (V2-17). Перенесено из `lib.rs` без изменения поведения
//! (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use hds_core::config::{self, dig, load, Config};
use serde_json::{json, Value};

use crate::llm_host::{llm_host_restart, llm_job_finish, llm_job_start};
use crate::routes;

/// Спецификатор модели роли chat из **домена** `hds-llama`
/// ([`hds_llama::config::build`] → `RoleConfig::model_spec`): движок читает
/// `llm.chat.model` → `llm_server.chat.model` → `shared:chat`.
///
/// `dig` остаётся фолбэком: роль `chat` не собирается, когда `chat.provider:
/// remote` (llm-host её не поднимает) — историческое поведение сохраняется.
fn chat_model_spec(cfg: &Config) -> String {
    hds_llama::config::build(&config::config_path(), cfg)
        .role("chat")
        .map(|r| r.model_spec.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            dig(cfg, "llm_server.chat.model")
                .and_then(|v| v.as_str())
                .unwrap_or("shared:chat")
                .trim()
                .to_string()
        })
}

/// `GET /api/chat-model`: GGUF-модели роли chat в общем рантайме машины
/// (`models/chat/*.gguf`), активная (`current.json`) и состояние хоста.
pub fn chat_model_json() -> Value {
    chat_model_json_with(&load())
}

/// То же с уже прочитанным конфигом (V2-24): `route_full` передаёт свой — см. V2-25.
/// Ветка «конфиг не читается» остаётся дословной: только `error`, **без** `ok`.
pub(crate) fn chat_model_json_with(cfg: &hds_core::error::Result<Config>) -> Value {
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => return json!({ "error": e.message() }),
    };
    let rt = match hds_llama::runtime::runtime_dir() {
        Ok(d) => d,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let dir = hds_llama::runtime::models_dir(&rt, Some("chat"));
    let current = hds_llama::runtime::read_current(&rt, "chat");
    // Сначала сырой список `*.gguf`, затем шардированные модели группируются в
    // одну запись (первый фрагмент; llama.cpp сам подтягивает остальные части).
    let mut raw: Vec<(String, u64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if !p
                .extension()
                .map(|x| x.eq_ignore_ascii_case("gguf"))
                .unwrap_or(false)
            {
                continue;
            }
            raw.push((
                e.file_name().to_string_lossy().to_string(),
                e.metadata().map(|m| m.len()).unwrap_or(0),
            ));
        }
    }
    raw.sort_by(|a, b| a.0.cmp(&b.0));
    let mut models: Vec<Value> = Vec::new();
    let mut done: Vec<(String, u32)> = Vec::new();
    for (name, bytes) in &raw {
        let entry = match hds_llama::gguf::parse_shard_name(name) {
            Some((base, idx, total)) => {
                if idx != 1 {
                    continue; // части 2..N не выбираются — грузится первая
                }
                let key = (base.clone(), total);
                if done.contains(&key) {
                    continue;
                }
                done.push(key);
                let sum: u64 = raw
                    .iter()
                    .filter(|(n, _)| {
                        matches!(
                            hds_llama::gguf::parse_shard_name(n),
                            Some((b, _, t)) if b == base && t == total
                        )
                    })
                    .map(|(_, b)| *b)
                    .sum();
                json!({
                    "file": name,
                    "size_mb": sum >> 20,
                    "parts": total,
                    "current": name.eq_ignore_ascii_case(&current),
                })
            }
            None => json!({
                "file": name,
                "size_mb": bytes >> 20,
                "parts": 1,
                "current": name.eq_ignore_ascii_case(&current),
            }),
        };
        models.push(entry);
    }
    models.sort_by(|a, b| {
        a["file"]
            .as_str()
            .unwrap_or("")
            .cmp(b["file"].as_str().unwrap_or(""))
    });
    // Смена манифеста влияет на роль, только если модель берётся из общего рантайма.
    // Спецификатор модели — из доменного парсера `hds-llama` (шаг 6), а не строкой
    // `dig`: движок читает `llm.chat.model` → `llm_server.chat.model` → `shared:chat`.
    let spec = chat_model_spec(cfg);
    let warn = if spec.eq_ignore_ascii_case("shared:chat") {
        None
    } else {
        Some(format!(
            "llm_server.chat.model = «{spec}» — не shared:chat: смена активной модели \
             рантайма на эту роль не повлияет"
        ))
    };
    json!({
        "dir": dir.display().to_string(),
        "current": current,
        "models": models,
        "host_up": routes::status::llm_host_status(cfg)["up"].as_bool().unwrap_or(false),
        "warn": warn,
    })
}

/// `POST /api/chat-model/set {"file": "…gguf"}`: записать `current.json` роли chat
/// в общем рантайме и аккуратно перезапустить llm-host.
///
/// Перезапуск — [`llm_host_restart`]: `/internal/stop`, ожидание остановки,
/// разбор устаревшего pid-файла, принудительное завершение зависшего процесса —
/// «блокеров» после смены модели не остаётся. Модель грузится лениво: первый
/// ответ после смены будет с задержкой.
pub fn chat_model_set_json(file: &str) -> Value {
    let f = file.trim();
    if f.is_empty() || f.contains('/') || f.contains('\\') || f.contains("..") {
        return json!({ "ok": false,
            "msg": "ожидалось имя файла модели из общего рантайма (например Qwen3.5-9B-Q6_K.gguf)" });
    }
    if !f.to_ascii_lowercase().ends_with(".gguf") {
        return json!({ "ok": false, "msg": format!("ожидался .gguf-файл, получено «{f}»") });
    }
    // Шардированная модель: грузится только по ПЕРВОМУ фрагменту (llama.cpp сам
    // находит остальные части рядом) — не-первый фрагмент не принимаем.
    if let Some((base, idx, total)) = hds_llama::gguf::parse_shard_name(f) {
        if idx != 1 {
            let first = format!("{base}-00001-of-{total:05}.gguf");
            return json!({ "ok": false,
                "msg": format!(
                    "шардированная модель: указывайте ПЕРВЫЙ фрагмент — {first} \
                     (остальные части движок подтягивает сам)"
                ) });
        }
    }
    let rt = match hds_llama::runtime::runtime_dir() {
        Ok(d) => d,
        Err(e) => return json!({ "ok": false, "msg": e.to_string() }),
    };
    let dir = hds_llama::runtime::models_dir(&rt, Some("chat"));
    let p = dir.join(f);
    if !p.is_file() {
        return json!({ "ok": false,
            "msg": format!("файла нет в {}: {f}", dir.display()) });
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return json!({ "ok": false, "msg": format!("каталог моделей: {e}") });
    }
    let manifest = hds_llama::runtime::current_file(&rt, "chat");
    let body = json!({ "file": f, "switched_at": iso_now() });
    if let Err(e) = std::fs::write(&manifest, body.to_string() + "\n") {
        return json!({ "ok": false, "msg": format!("{}: {e}", manifest.display()) });
    }
    // Перезапуск хоста — фоновое задание с этапами (карточка показывает прогресс),
    // ответ уходит сразу: HTTP-поток не занят минутами.
    if !llm_job_start("chat-model", &format!("активация модели {f}")) {
        return json!({ "ok": false,
            "msg": "операция llm-host уже идёт — дождитесь завершения (прогресс в карточке)" });
    }
    let f_owned = f.to_string();
    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(llm_host_restart))
            .unwrap_or_else(
                |_| json!({ "ok": false, "msg": "внутренняя ошибка потока перезапуска" }),
            );
        let mut res = res;
        if res["ok"].as_bool().unwrap_or(false) {
            res["msg"] = json!(format!(
                "активная модель роли chat → {f_owned}; {}",
                res["msg"].as_str().unwrap_or("llm-host перезапущен")
            ));
        }
        llm_job_finish(res);
    });
    json!({ "ok": true, "started": true,
        "msg": format!("модель {f} записана — перезапускаю llm-host, прогресс в карточке") })
}

/// Метка времени смены модели (`current.json.switched_at`) — UTC ISO-8601
/// (реализация одна на workspace — `hds_core::timefmt::iso_utc`, V2-3).
fn iso_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    hds_core::timefmt::iso_utc(secs)
}

#[cfg(test)]
mod chat_model_tests {
    use super::chat_model_spec;
    use hds_core::config::Config;

    fn yaml(text: &str) -> Config {
        serde_yaml::from_str(text).expect("yaml")
    }

    /// Спецификатор модели берётся у парсера домена `hds-llama`: та же цепочка
    /// `llm.chat.model` → `llm_server.chat.model` → `shared:chat`.
    #[test]
    fn chat_model_spec_follows_domain_parser() {
        assert_eq!(chat_model_spec(&yaml("{}")), "shared:chat");
        assert_eq!(
            chat_model_spec(&yaml("llm_server:\n  chat:\n    model: \"D:/m/a.gguf\"\n")),
            "D:/m/a.gguf"
        );
        // Новый ключ `llm.chat.model` сильнее прежнего `llm_server.chat.model` —
        // так его читает движок, поэтому предупреждение идёт за доменом.
        assert_eq!(
            chat_model_spec(&yaml(
                "llm:\n  chat:\n    model: \"D:/m/new.gguf\"\n\
                 llm_server:\n  chat:\n    model: \"D:/m/old.gguf\"\n"
            )),
            "D:/m/new.gguf"
        );
    }

    /// `chat.provider: remote` — llm-host не поднимает chat-роль, поэтому
    /// остаётся прежний `dig`-фолбэк (поведение то же, что до шага 6).
    #[test]
    fn chat_model_spec_falls_back_for_remote_provider() {
        assert_eq!(
            chat_model_spec(&yaml(
                "chat:\n  provider: remote\n\
                 llm_server:\n  chat:\n    model: \"D:/m/a.gguf\"\n"
            )),
            "D:/m/a.gguf"
        );
        assert_eq!(
            chat_model_spec(&yaml("chat:\n  provider: remote\n")),
            "shared:chat"
        );
    }
}
