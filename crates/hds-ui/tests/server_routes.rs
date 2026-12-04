//! Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3, метрика §4): в **серверной сборке**
//! маршрутов вкладки «Агент» нет вовсе — `/api/agent/*` отвечает `404`, а не
//! `403` от runtime-проверки профиля (D20).
//!
//! Файл компилируется только при `server` без `desktop`, поэтому проверка имеет
//! смысл лишь в чистой серверной сборке:
//!
//! ```text
//! cargo test -p hds-ui --no-default-features --features server --test server_routes
//! ```
#![cfg(all(feature = "server", not(feature = "desktop")))]

use hds_ui::{route, ReqHeaders};

/// `HDS_CONFIG` — переменная процесса: единственный тест в бинаре, гонки нет.
#[test]
fn agent_routes_absent_in_server_build() {
    let dir = std::env::temp_dir().join(format!("hds-srvroutes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("config.yaml");
    // Пустой конфиг: `access.enabled` нет → гейт выключен, запрос доходит до
    // роутера (иначе тест проверял бы 401 вместо 404).
    std::fs::write(&cfg, "").unwrap();
    std::env::set_var("HDS_CONFIG", &cfg);

    let h = ReqHeaders {
        origin: Some("http://127.0.0.1:8765".into()),
        content_type: Some("application/json".into()),
        x_hds_ui: Some("1".into()),
        ..ReqHeaders::default()
    };

    for path in [
        "/api/agent/projects",
        "/api/agent/state",
        "/api/agent/events",
        "/api/agent/settings",
    ] {
        let (status, _, body) = route("GET", path, "project=P0001", &h, "");
        assert_eq!(status, 404, "{path}: {body}");
        assert!(body.contains("not found"), "{path}: {body}");
    }

    // POST: CSRF проходит (заголовки выше), маршрута нет → 404, не 403.
    let (status, _, body) = route("POST", "/api/agent/decision", "", &h, "{}");
    assert_eq!(status, 404, "{body}");

    // B-3 (`ARCHITECTURE_REFACTOR_BACKLOG.md` §B-3): в серверной сборке страница
    // администратора не содержит вкладки «Агент» — ни кнопки, ни разметки, ни
    // скрипта; остальные разделы остаются на месте.
    let (status, ctype, body) = route("GET", "", "", &h, "");
    assert_eq!(status, 200, "GET /: {body}");
    assert!(ctype.contains("text/html"), "GET /: {ctype}");
    for marker in ["agtab", "agmsg", "tab-agent", "loadAgentProjects"] {
        assert!(!body.contains(marker), "GET /: остался {marker}");
    }
    for marker in ["tab-transcribe", "loadTrList"] {
        assert!(body.contains(marker), "GET /: пропал {marker}");
    }
    // B-5: карточка «Анонимизация» зависит от фичи, а не от профиля (она описана и
    // для server-профиля), поэтому её наличие сверяется с `cfg!(feature)`.
    assert_eq!(
        body.contains("tab-anonymize"),
        cfg!(feature = "anonymize"),
        "GET /: карточка «Анонимизация» не совпадает с фичей `anonymize`"
    );

    std::env::remove_var("HDS_CONFIG");
    let _ = std::fs::remove_dir_all(&dir);
}
