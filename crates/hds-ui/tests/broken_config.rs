//! D0 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md`): ответы обработчиков при
//! нечитаемом `config.yaml`.
//!
//! Тест зовёт обработчики **напрямую**, минуя `route()`: гейт `middleware::auth`
//! при битом конфиге отвечает 401 по конфигу машины (`%ProgramData%`), поэтому
//! через маршрутизатор результат зависел бы от того, где запущен тест.
//! Один `#[test]` — потому что `HDS_CONFIG`/`HDS_ROOT` общие на процесс.

use std::fs;

use serde_json::Value;

fn keys(v: &Value) -> Vec<&str> {
    let mut k: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    k.sort_unstable();
    k
}

#[test]
fn handlers_keep_their_answers_when_config_is_unreadable() {
    let dir = std::env::temp_dir().join(format!("hds-ui-broken-cfg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("config.yaml");
    fs::write(&cfg, "chat: [unclosed\n  : :\n").unwrap();
    std::env::set_var("HDS_CONFIG", &cfg);
    std::env::set_var("HDS_ROOT", &dir);

    // Предусловие: конфиг действительно не читается (иначе тест ничего не доказывает).
    assert!(
        hds_core::config::load().is_err(),
        "битый YAML должен давать Err"
    );

    // GET /api/chat-model: только `error` — БЕЗ `ok` (lib.rs:786).
    let v = hds_ui::chat_model_json();
    assert_eq!(keys(&v), ["error"], "{v}");
    assert!(v["error"].as_str().is_some_and(|s| !s.is_empty()), "{v}");

    // GET /api/mcp-http: усечённый ответ «down» с дефолтным URL, а не 500.
    let v = hds_ui::mcp_http_status();
    assert_eq!(keys(&v), ["error", "pid", "state", "url", "version"], "{v}");
    assert_eq!(v["state"], "down");
    assert_eq!(v["url"], "http://127.0.0.1:8787/mcp");
    assert!(v["pid"].is_null() && v["version"].is_null(), "{v}");
    assert!(v["error"].as_str().is_some_and(|s| !s.is_empty()), "{v}");

    // POST /api/mcp-http: имя действия проверяется ДО чтения конфига.
    let v = hds_ui::mcp_http_action("bogus");
    assert_eq!(v["ok"], false, "{v}");
    assert!(
        v["msg"].as_str().unwrap().contains("неизвестное действие"),
        "{v}"
    );
    let v = hds_ui::mcp_http_action("start");
    assert_eq!(keys(&v), ["msg", "ok"], "{v}");
    assert_eq!(v["ok"], false);

    // POST /api/cline/sync.
    let v = hds_ui::cline_sync_json();
    assert_eq!(keys(&v), ["error", "ok"], "{v}");
    assert_eq!(v["ok"], false);

    // GET /api/services: конфиг не нужен — профиль desktop, пустой список.
    let v = hds_ui::services_json();
    assert_eq!(v["profile"], "desktop", "{v}");
    assert_eq!(v["services"].as_array().unwrap().len(), 0, "{v}");
    assert!(v.get("error").is_none(), "{v}");

    // POST /api/services: роль и действие проверяются ДО чтения конфига — 400 даже
    // при битом YAML (комментарий к `services_action_json_with`, V2-25).
    let (status, _, body) = hds_ui::services_action_json(r#"{"role":"zzz","action":"start"}"#);
    assert_eq!(status, 400, "{body}");
    let (status, _, body) = hds_ui::services_action_json(r#"{"role":"ui","action":"zzz"}"#);
    assert_eq!(status, 400, "{body}");

    // GET /api/diagnostics: одна проверка `config` со статусом fail.
    let v = hds_ui::diagnostics_json();
    assert_eq!(v["ok"], false, "{v}");
    let checks = v["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 1, "{v}");
    assert_eq!(checks[0]["id"], "config");
    assert_eq!(checks[0]["status"], "fail");
    assert!(v["config"].as_str().is_some(), "{v}");

    // POST /api/llm-host/restart: отказ до любых побочных действий.
    let v = hds_ui::llm_host_restart();
    assert_eq!(keys(&v), ["msg", "ok"], "{v}");
    assert_eq!(v["ok"], false);

    std::env::remove_var("HDS_CONFIG");
    std::env::remove_var("HDS_ROOT");
    let _ = fs::remove_dir_all(&dir);
}
