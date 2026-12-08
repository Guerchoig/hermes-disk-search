//! Маршрутизация UI: `route`/`route_with_access`/`route_full` и префиксы путей
//! (V2-23). Перенесено из `lib.rs`; порядок гейтов не менялся
//! (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use hds_core::config::load;
use serde_json::{json, Value};

use crate::{
    ask_json, body_list, config_edit, diagnostics_json_with, index_action, json_ok, middleware,
    page, qp, search_json, status_json, transcribe, tree, user, Reply, ReqHeaders,
};

// Обработчики берутся из своих модулей напрямую (не через корень крейта):
// зависимости роутера видны в одном месте (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §2 п.5).
use crate::access::{
    access_projects_json, access_token_new_with, access_token_revoke, access_user_add,
    access_user_del, access_user_grant, access_user_passwd, access_users_json, ui_login,
};
use crate::chat_model::{chat_model_json_with, chat_model_set_json};
use crate::daemons::{
    cline_sync_json_with, mcp_http_action_with, mcp_http_status_with, watch_json, watch_status,
};
use crate::llm_host::{llm_host_restart, llm_job_finish, llm_job_json, llm_job_start};
use crate::services::{services_action_json_with, services_json_with};

#[cfg(feature = "anonymize")]
use crate::anonymize;
#[cfg(all(feature = "desktop", not(feature = "server")))]
use crate::routes;

/// Маршрутизация (чистая функция — тестируется без сокетов).
///
/// `path` — без query; `query` — часть после `?`; `h` — заголовки; `body` — тело POST.
pub fn route(method: &str, path: &str, query: &str, h: &ReqHeaders, body: &str) -> Reply {
    route_with_access(method, path, query, h, body, None)
}

/// `route` с явным путём хранилища доступа (тесты); `None` — путь по умолчанию.
pub fn route_with_access(
    method: &str,
    path: &str,
    query: &str,
    h: &ReqHeaders,
    body: &str,
    access_path: Option<&std::path::Path>,
) -> Reply {
    route_full(method, path, query, h, body, access_path, None)
}

/// Снять префикс `/ui` (R4.6): reverse-proxy публикует UI как `/ui/*`, а сам
/// сервер обслуживает те же маршруты и от корня — работает и так, и так.
pub(crate) fn ui_strip_prefix(p: &str) -> String {
    if p == "/ui" {
        return String::new();
    }
    match p.strip_prefix("/ui/") {
        Some(rest) => format!("/{rest}"),
        None => p.to_string(),
    }
}

/// «Безопасный» маршрут (R4.2/R4.5): доступен любому валидному токену (админ
/// или не-админ) — страница пользователя, поиск, транскрипты/спикеры.
///
/// Управление демоном транскрибации (`/api/transcribe/daemon`), конфиг, службы,
/// доступ и индексация сюда **не** входят: это админские маршруты.
fn is_user_route(p: &str) -> bool {
    matches!(
        p,
        "/user"
            | "/api/search"
            | "/api/transcribe/list"
            | "/api/transcribe/file"
            | "/api/transcribe/speakers"
            | "/api/transcribe/apply"
    ) || p.starts_with("/api/user/")
}

/// Маршрутизация с явным хранилищем доступа и лимитером (сокет-цикл и тесты).
///
/// R4.2: `POST /api/auth/login` — публичный (антибрутфорс `login_per_min` по
/// IP); страница пользователя и «безопасные» API — под user-гейтом; остальное —
/// под админ-гейтом (не-админ получает `403`, без токена — `401`).
pub fn route_full(
    method: &str,
    path: &str,
    query: &str,
    h: &ReqHeaders,
    body: &str,
    access_path: Option<&std::path::Path>,
    limits: Option<&hds_core::ratelimit::Limiter>,
) -> Reply {
    let stripped = ui_strip_prefix(path.trim_end_matches('/'));
    let p = stripped.as_str();
    // V2-25: конфиг на запрос — лениво и не более одного раза. Страница `/`,
    // статика и пользовательские GET его не требуют, поэтому читаем по первому
    // обращению, а не в начале. Аудит ниже читает файл **заново** (см. комментарий
    // там): POST-маршруты могут менять `config.yaml` в этом же запросе.
    let cfg_cell = std::cell::OnceCell::new();
    let cfg = || cfg_cell.get_or_init(load);
    let is_login = method == "POST" && p == "/api/auth/login";
    let user_route = is_user_route(p);
    let (server_mode, ctx) = if is_login {
        (false, None)
    } else if user_route {
        // R4.2: кабинет пользователя и «безопасные» API — любой валидный токен.
        match middleware::auth::auth_gate(
            middleware::auth::GateScope::User,
            h,
            access_path,
            method,
            p,
            query,
        ) {
            Ok(v) => (v.is_some(), v),
            Err(reply) => return reply,
        }
    } else {
        // Остальной UI и `/api/*` — только админ (нет токена 401, не-админ 403).
        match middleware::auth::auth_gate(
            middleware::auth::GateScope::Admin,
            h,
            access_path,
            method,
            p,
            query,
        ) {
            Ok(v) => (v.is_some(), v),
            Err(reply) => return reply,
        }
    };
    let auth_user = ctx.as_ref().map(|c| c.user.clone());
    // M3 T2 / F2 (T0): операции UI (POST-маршруты в server-режиме). Аудит пишем
    // ПОСЛЕ маршрута, с фактическим статусом ответа (раньше запись шла до
    // маршрута и всегда со `status: 200` — аудит «врал»). R4.2: админские и
    // пользовательские операции различаем событиями `admin_op`/`user_op`.
    let is_admin_op = server_mode && method == "POST" && p.starts_with("/api/") && !user_route;
    let is_user_op = server_mode && method == "POST" && user_route;
    let reply = (|| -> Reply {
        // Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3): маршруты вкладки «Агент»
        // живут в `routes::agent` и существуют только в desktop-сборке. В
        // серверной сборке вызова нет — путь провалится в общий 404.
        #[cfg(all(feature = "desktop", not(feature = "server")))]
        if method == "GET" {
            if let Some(reply) = routes::agent::get_route(p, query) {
                return reply;
            }
        }
        match (method, p) {
            // B-3 (`ARCHITECTURE_REFACTOR_BACKLOG.md` §B-3): `page()` собирает
            // документ под профиль сборки — в серверной сборке вкладки «Агент» нет.
            ("GET", "") | ("GET", "/index.html") => (200, "text/html; charset=utf-8", page::page()),
            // R4.3: страница пользователя (поиск, установка клиента, транскрипты).
            ("GET", "/user") => (200, "text/html; charset=utf-8", page::PAGE_USER.to_string()),
            ("GET", "/api/user/me") => json_ok(user::me_json(ctx.as_ref())),
            ("GET", "/api/user/client") => json_ok(user::client_json()),
            ("GET", "/api/status") => json_ok(status_json()),
            ("GET", "/api/tree") => json_ok(tree::tree_json(
                qp(query, "walk").is_some(),
                qp(query, "refresh").is_some(),
            )),
            ("GET", "/api/diagnostics") => json_ok(diagnostics_json_with(cfg())),
            ("GET", "/api/watch/daemon") => json_ok(watch_status()),
            ("GET", "/api/chat-model") => json_ok(chat_model_json_with(cfg())),
            ("GET", "/api/mcp-http") => json_ok(mcp_http_status_with(cfg())),
            ("GET", "/api/services") => json_ok(services_json_with(cfg())),
            ("GET", "/api/llm-host/job") => json_ok(llm_job_json()),
            ("GET", "/api/transcribe/daemon") => json_ok(transcribe::daemon_status()),
            ("GET", "/api/transcribe/list") => json_ok(transcribe::list_json()),
            ("GET", "/api/transcribe/file") => {
                let name = qp(query, "name").unwrap_or_default();
                if name.trim().is_empty() {
                    return (
                        400,
                        "application/json",
                        json!({ "error": "нет параметра name" }).to_string(),
                    );
                }
                json_ok(transcribe::file_json(&name))
            }
            // P5 (§2.5): обзор входа и ход акта анонимизации.
            #[cfg(feature = "anonymize")]
            ("GET", "/api/anonymize/ls") => {
                let path = qp(query, "path").unwrap_or_default();
                json_ok(anonymize::ls_json(&path))
            }
            // P5: выбор файла/папки на сервере для кнопки «Обзор…».
            #[cfg(feature = "anonymize")]
            ("GET", "/api/anonymize/browse") => {
                let path = qp(query, "path").unwrap_or_default();
                json_ok(anonymize::browse_json(&path))
            }
            #[cfg(feature = "anonymize")]
            ("GET", "/api/anonymize/status") => json_ok(anonymize::status_json()),
            ("GET", "/api/config") => json_ok(config_edit::get_config()),
            ("GET", "/api/access/users") => json_ok(access_users_json(access_path, cfg())),
            ("GET", "/api/access/projects") => json_ok(access_projects_json(access_path, cfg())),
            ("GET", "/api/search") => {
                let q = qp(query, "q").unwrap_or_default();
                if q.trim().is_empty() {
                    return (
                        400,
                        "application/json",
                        json!({ "error": "нет параметра q" }).to_string(),
                    );
                }
                let limit = qp(query, "limit").and_then(|v| v.parse().ok()).unwrap_or(8);
                let kinds = qp(query, "kinds").unwrap_or_default();
                // R4.3: выдача фильтруется проектами токена (пустой список = ничего).
                // Реализация одна на workspace — `hds_core::access` (V2-2).
                let projects = hds_core::access::project_filter(ctx.as_ref());
                json_ok(search_json(&q, limit, &kinds, projects.as_deref()))
            }
            ("GET", "/api/ask") => {
                let q = qp(query, "q").unwrap_or_default();
                if q.trim().is_empty() {
                    return (
                        400,
                        "application/json",
                        json!({ "error": "нет параметра q" }).to_string(),
                    );
                }
                json_ok(ask_json(&q))
            }
            // R4.1/R4.7: вход по логину/паролю. Контракт (тело, ответ, коды
            // ошибок) — тот же, что у MCP `/auth/login` и CLI `hds login`.
            // Публичный маршрут: гейта нет, защита — `login_per_min` по IP.
            ("POST", "/api/auth/login") => {
                let ip = h.client_ip.clone().unwrap_or_else(|| "-".into());
                if let Some(retry) = limits.and_then(|l| l.check_login(&ip)) {
                    return (
                        429,
                        "application/json",
                        json!({ "error": "rate limited",
                                "hint": format!("слишком много попыток входа, повторите через {retry}s") })
                        .to_string(),
                    );
                }
                ui_login(body, access_path, &ip)
            }
            ("POST", _) => {
                if !middleware::csrf::csrf_ok(h, server_mode) {
                    return (
                        403,
                        "application/json",
                        json!({ "error": "cross-origin/тип запроса отклонён" }).to_string(),
                    );
                }
                // Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3): агентские POST —
                // только desktop-сборка; CSRF проверен выше, порядок прежний
                // (CSRF → маршрут → аудит `admin_op`/`user_op`).
                #[cfg(all(feature = "desktop", not(feature = "server")))]
                if let Some(reply) = routes::agent::post_route(p, body) {
                    return reply;
                }
                match p {
                    "/api/access/user/add" => access_user_add(body, access_path),
                    "/api/access/user/del" => access_user_del(body, access_path),
                    "/api/access/user/passwd" => access_user_passwd(body, access_path),
                    "/api/access/user/grant" => access_user_grant(body, access_path),
                    "/api/access/token/revoke" => access_token_revoke(body, access_path),
                    "/api/access/token/new" => access_token_new_with(body, access_path, cfg()),
                    "/api/services" => services_action_json_with(body, cfg()),
                    "/api/index/start" => {
                        let full = qp(query, "full")
                            .map(|v| v == "1" || v == "true")
                            .unwrap_or(false);
                        json_ok(index_action("start", full))
                    }
                    "/api/index/stop" => json_ok(index_action("stop", false)),
                    "/api/index/pause" => json_ok(index_action("pause", false)),
                    "/api/index/resume" => json_ok(index_action("resume", false)),
                    "/api/roots/save" => {
                        // TR-4.1: в режиме агента корни заданы агентом (D9) —
                        // менять их из настроек нельзя, иначе индекс ушёл бы
                        // за пределы анонимной зоны.
                        // V2-25: берём конфиг запроса (ленивое чтение), он прочитан
                        // до любых записей в этом же запросе — семантика прежняя.
                        if cfg()
                            .as_ref()
                            .map(hds_core::roots::agent_enabled)
                            .unwrap_or(false)
                        {
                            return (
                                409,
                                "application/json",
                                json!({ "ok": false,
                                        "msg": "корни заданы агентом (agent.enabled: true): \
                                                индексируется только <agent.root>\\P*\\workspace" })
                                .to_string(),
                            );
                        }
                        let roots = body_list(body, "roots");
                        json_ok(config_edit::set_roots(&roots))
                    }
                    "/api/llm-host/restart" => {
                        if !llm_job_start("llm-host-restart", "перезапуск по кнопке карточки")
                        {
                            return (
                                409,
                                "application/json",
                                json!({ "ok": false,
                                "msg": "операция llm-host уже идёт — прогресс в карточке" })
                                .to_string(),
                            );
                        }
                        std::thread::spawn(|| {
                            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                            llm_host_restart,
                        ))
                        .unwrap_or_else(|_| {
                            json!({ "ok": false, "msg": "внутренняя ошибка потока перезапуска" })
                        });
                            llm_job_finish(res);
                        });
                        json_ok(json!({
                            "ok": true, "started": true,
                            "msg": "перезапуск запущен — прогресс в карточке"
                        }))
                    }
                    "/api/chat-model/set" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let file = v
                            .get("file")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        json_ok(chat_model_set_json(&file))
                    }
                    "/api/mcp-http" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let action = v
                            .get("action")
                            .and_then(|x| x.as_str())
                            .unwrap_or("status")
                            .to_string();
                        json_ok(mcp_http_action_with(&action, cfg()))
                    }
                    "/api/cline/sync" => json_ok(cline_sync_json_with(cfg())),
                    "/api/config/excludes" => {
                        let paths = body_list(body, "paths");
                        json_ok(config_edit::set_exclude_paths(&paths))
                    }
                    "/api/transcribe/speakers" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let name = v
                            .get("name")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        if name.trim().is_empty() {
                            return (
                                400,
                                "application/json",
                                json!({ "error": "нет поля name" }).to_string(),
                            );
                        }
                        let names = v.get("names").cloned().unwrap_or_else(|| json!({}));
                        json_ok(transcribe::speakers_json(&name, &names))
                    }
                    "/api/transcribe/apply" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let name = v
                            .get("name")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        if name.trim().is_empty() {
                            return (
                                400,
                                "application/json",
                                json!({ "error": "нет поля name" }).to_string(),
                            );
                        }
                        json_ok(transcribe::apply_json(&name))
                    }
                    "/api/watch/daemon" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let action = v
                            .get("action")
                            .and_then(|x| x.as_str())
                            .unwrap_or("status")
                            .to_string();
                        json_ok(watch_json(&action))
                    }
                    "/api/transcribe/daemon" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let action = v
                            .get("action")
                            .and_then(|x| x.as_str())
                            .unwrap_or("status")
                            .to_string();
                        json_ok(transcribe::daemon_json(&action))
                    }
                    "/api/config/transcribe-dirs" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let inbox = v
                            .get("inbox_dir")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        let out = v
                            .get("out_dir")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        json_ok(config_edit::set_transcribe_dirs(&inbox, &out))
                    }
                    // P5 (§2.5): акт анонимизации (фоновая пачка, поллинг
                    // `/api/anonymize/status`). Значения PII в ответ не попадают.
                    #[cfg(feature = "anonymize")]
                    "/api/anonymize/run" => json_ok(anonymize::run_json(body)),
                    #[cfg(feature = "anonymize")]
                    "/api/config/anonymize-dirs" => {
                        let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
                        let out = v
                            .get("out_dir")
                            .and_then(|x| x.as_str())
                            .unwrap_or("")
                            .to_string();
                        json_ok(config_edit::set_anonymize_out_dir(&out))
                    }
                    _ => (
                        404,
                        "application/json",
                        // F10.5 (T0): путь не эхоим.
                        json!({ "error": "not found" }).to_string(),
                    ),
                }
            }
            _ => (
                404,
                "application/json",
                json!({ "error": "not found" }).to_string(),
            ),
        }
    })();
    if is_admin_op || is_user_op {
        // V2-25: аудит читает конфиг **заново**, а не из кэша запроса: POST-маршруты
        // (`/api/config/*`, `/api/roots/save`) могли только что изменить `config.yaml`,
        // и запись должна идти по новому содержимому (прежнее поведение).
        if let Some(a) = load()
            .ok()
            .and_then(|c| hds_core::audit::Audit::from_config(&c))
        {
            a.record(
                &hds_core::audit::AuditEvent {
                    ts: 0,
                    event: if is_admin_op {
                        "admin_op".into()
                    } else {
                        "user_op".into()
                    },
                    user: auth_user,
                    ip: h.client_ip.clone().unwrap_or_else(|| "-".into()),
                    method: method.into(),
                    path: path.into(),
                    tool: None,
                    projects: None,
                    token: None,
                    status: reply.0,
                    ms: 0,
                }
                .now(),
            );
        }
    }
    reply
}
