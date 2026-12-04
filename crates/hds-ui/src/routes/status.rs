//! `/api/status` — состояние индекса и роли `llm-host`.
//!
//! Перенесено из `lib.rs` (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 4»). Данные о
//! БД берутся через [`AppContext`] (тот же путь и режим соединения, что у
//! сервиса поиска), а ответ `llm-host` — HTTP-опрос фасада `/internal/status`.

use hds_app::AppContext;
use hds_core::config::{dig, Config, TypedConfig};
use hds_core::{db, http};
use serde_json::{json, Value};

/// `GET /api/status`: `{index: {...}, llm_host: {...}}`.
///
/// `running` передаёт вызывающий: признак «индексация идёт» складывается из
/// локального флага процесса UI (`INDEXING`) и кросс-процессного heartbeat —
/// флаг принадлежит `hds-ui`, а не маршруту.
pub fn status_json(ctx: &AppContext, running: bool) -> Value {
    let mut index = json!({
        "running": running,
        "paused": ctx.root().join("index.pause").exists(),
    });
    if let Ok(conn) = ctx.connect() {
        if let Ok(st) = db::stats(&conn) {
            index["chunks"] = json!(st.chunks);
            index["statuses"] = json!(st
                .by_status
                .iter()
                .map(|(k, n)| format!("{}={}", k.clone().unwrap_or_default(), n))
                .collect::<Vec<_>>()
                .join(", "));
            index["kinds"] = json!(st
                .by_kind
                .iter()
                .map(|(k, n)| format!("{}={}", k.clone().unwrap_or_default(), n))
                .collect::<Vec<_>>()
                .join(", "));
            index["errors"] = json!(st.errors.len());
        }
    }
    json!({ "index": index, "llm_host": llm_host_status(&ctx.cfg) })
}

/// Состояние резидентного `llm-host` (владельца портов 8010–8012).
///
/// Раньше жило в `lib.rs`; используется и карточкой статуса, и `/api/diagnostics`.
///
/// Шаг 6 плана: `chat.base_url` берётся из типизированного конфига; при ошибке
/// разбора — прежний `dig` (поведение на битом конфиге не меняется).
pub fn llm_host_status(cfg: &Config) -> Value {
    let base = match TypedConfig::from_value(cfg) {
        Ok(t) => t.chat().base_url.clone(),
        Err(_) => dig(cfg, "chat.base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("http://127.0.0.1:8010/v1")
            .to_string(),
    };
    let (host, port, _) = match hds_app::domain::split_base(&base) {
        Ok(x) => x,
        Err(_) => return json!({ "up": false }),
    };
    match http::request(
        &host,
        port,
        "GET",
        "/internal/status",
        &[],
        None,
        std::time::Duration::from_secs(3),
    ) {
        Ok(r) if r.status == 200 => {
            let v = r.json().unwrap_or_else(|_| json!({}));
            let roles = v
                .get("lines")
                .and_then(|l| l.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .filter(|s| {
                            s.contains("chat") || s.contains("embedding") || s.contains("rerank")
                        })
                        .take(3)
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .unwrap_or_default();
            json!({
                "up": true,
                "mode": v.get("mode").cloned().unwrap_or(Value::Null),
                "pid": v.get("pid").cloned().unwrap_or(Value::Null),
                "roles": roles,
            })
        }
        _ => json!({ "up": false }),
    }
}
