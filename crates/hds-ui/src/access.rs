//! Доступ (M1 T5): пользователи, проекты, токены (V2-20) и логин (V2-21) —
//! общий код desktop- и server-профиля. Перенесено из `lib.rs` без изменения
//! поведения (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use hds_core::config::{load, Config};

use crate::middleware;
use serde_json::{json, Value};

use crate::{json_ok, Reply};

// --- Доступ (M1 T5): пользователи/проекты/токены. В server-режиме сюда
// попадают только запросы с валидным админ-токеном (`middleware::auth::auth_gate`
// с `GateScope::Admin`); в десктопе — как раньше (локальные операции через
// CLI/конфиг). ---

/// Текущее unix-время (сек).
pub(crate) fn access_now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn access_load(access_path: Option<&std::path::Path>) -> Result<hds_core::access::Access, String> {
    match access_path {
        Some(p) => hds_core::access::load_at(p),
        None => hds_core::access::load(),
    }
    .map_err(|e| e.message())
}

fn access_save(
    access_path: Option<&std::path::Path>,
    a: &hds_core::access::Access,
) -> Result<(), String> {
    match access_path {
        Some(p) => hds_core::access::save_at(p, a),
        None => hds_core::access::save(a),
    }
    .map_err(|e| e.message())
}

fn body_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn body_err(msg: &str) -> Reply {
    (400, "application/json", json!({ "error": msg }).to_string())
}

/// GET /api/access/users — пользователи (без хэшей) + корни → проекты.
pub(crate) fn access_users_json(
    access_path: Option<&std::path::Path>,
    cfg: &hds_core::error::Result<Config>,
) -> Value {
    let users: Vec<Value> = match access_load(access_path) {
        Ok(a) => a
            .users
            .iter()
            .map(|u| {
                json!({
                    "login": u.login, "name": u.name, "admin": u.admin,
                    "disabled": u.disabled, "projects": u.projects,
                })
            })
            .collect(),
        Err(e) => return json!({ "error": e }),
    };
    let roots = cfg
        .as_ref()
        .ok()
        .map(hds_core::roots::roots_from_cfg)
        .unwrap_or_default();
    json!({
        "users": users,
        "roots": roots
            .iter()
            .map(|r| json!({ "root": r.path, "project": r.project }))
            .collect::<Vec<_>>(),
    })
}

/// GET /api/access/projects — список проектов (по корням конфига).
pub(crate) fn access_projects_json(
    _access_path: Option<&std::path::Path>,
    cfg: &hds_core::error::Result<Config>,
) -> Value {
    let roots = cfg
        .as_ref()
        .ok()
        .map(hds_core::roots::roots_from_cfg)
        .unwrap_or_default();
    json!({
        "projects": roots
            .iter()
            .map(|r| json!({ "root": r.path, "project": r.project }))
            .collect::<Vec<_>>(),
    })
}

/// POST /api/access/user/add `{login, password, name?, admin?, projects?[]}`.
pub(crate) fn access_user_add(body: &str, access_path: Option<&std::path::Path>) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let (login, password) = match (body_str(&v, "login"), body_str(&v, "password")) {
        (Some(l), Some(p)) => (l, p),
        _ => return body_err("нужны поля login и password"),
    };
    let mut acc = match access_load(access_path) {
        Ok(a) => a,
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    if acc.users.iter().any(|u| u.login == login) {
        return body_err("логин уже существует");
    }
    let hash = match hds_core::access::hash_password(&password) {
        Ok(h) => h,
        Err(e) => {
            return (
                500,
                "application/json",
                json!({ "error": e.message() }).to_string(),
            )
        }
    };
    let projects: Vec<String> = v
        .get("projects")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    acc.users.push(hds_core::access::User {
        name: body_str(&v, "name").unwrap_or_else(|| login.clone()),
        login,
        password_hash: hash,
        admin: v.get("admin").and_then(|x| x.as_bool()).unwrap_or(false),
        projects: projects.clone(),
        disabled: false,
    });
    match access_save(access_path, &acc) {
        Ok(()) => json_ok(json!({ "ok": true, "msg": "Пользователь создан" })),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}
/// POST /api/access/user/del `{login}` (токены пользователя отзываются).
pub(crate) fn access_user_del(body: &str, access_path: Option<&std::path::Path>) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let login = match body_str(&v, "login") {
        Some(l) => l,
        None => return body_err("нужно поле login"),
    };
    let mut acc = match access_load(access_path) {
        Ok(a) => a,
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    if !acc.users.iter().any(|u| u.login == login) {
        return body_err("логин не найден");
    }
    acc.users.retain(|u| u.login != login);
    hds_core::access::revoke_tokens_of_user(&mut acc, &login);
    match access_save(access_path, &acc) {
        Ok(()) => json_ok(json!({ "ok": true, "msg": "Пользователь удалён" })),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

/// POST /api/access/user/passwd `{login, password}` (токены отзываются).
pub(crate) fn access_user_passwd(body: &str, access_path: Option<&std::path::Path>) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let (login, password) = match (body_str(&v, "login"), body_str(&v, "password")) {
        (Some(l), Some(p)) => (l, p),
        _ => return body_err("нужны поля login и password"),
    };
    let mut acc = match access_load(access_path) {
        Ok(a) => a,
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    let hash = match hds_core::access::hash_password(&password) {
        Ok(h) => h,
        Err(e) => {
            return (
                500,
                "application/json",
                json!({ "error": e.message() }).to_string(),
            )
        }
    };
    match acc.users.iter_mut().find(|u| u.login == login) {
        Some(u) => u.password_hash = hash,
        None => return body_err("логин не найден"),
    }
    hds_core::access::revoke_tokens_of_user(&mut acc, &login);
    match access_save(access_path, &acc) {
        Ok(()) => json_ok(json!({ "ok": true, "msg": "Пароль обновлён, токены отозваны" })),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

/// POST /api/access/user/grant `{login, projects: []}` — задаёт список проектов.
pub(crate) fn access_user_grant(body: &str, access_path: Option<&std::path::Path>) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let login = match body_str(&v, "login") {
        Some(l) => l,
        None => return body_err("нужно поле login"),
    };
    let projects: Vec<String> = v
        .get("projects")
        .and_then(|x| x.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let mut acc = match access_load(access_path) {
        Ok(a) => a,
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    match acc.users.iter_mut().find(|u| u.login == login) {
        Some(u) => u.projects = projects.clone(),
        None => return body_err("логин не найден"),
    }
    match access_save(access_path, &acc) {
        Ok(()) => json_ok(
            json!({ "ok": true, "msg": format!("Проекты {login}: {}", projects.join(", ")) }),
        ),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

/// POST /api/access/token/revoke `{sha_prefix?}` или `{user?}`.
pub(crate) fn access_token_revoke(body: &str, access_path: Option<&std::path::Path>) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let mut acc = match access_load(access_path) {
        Ok(a) => a,
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    if let Some(user) = body_str(&v, "user") {
        let n = hds_core::access::revoke_tokens_of_user(&mut acc, &user);
        match access_save(access_path, &acc) {
            Ok(()) => json_ok(json!({ "ok": true, "msg": format!("Отозвано токенов: {n}") })),
            Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
        }
    } else if let Some(sha) = body_str(&v, "sha_prefix") {
        let hit: Vec<String> = acc
            .tokens
            .iter()
            .map(|t| t.token_sha256.clone())
            .filter(|h| h.starts_with(&sha))
            .collect();
        if hit.is_empty() {
            return body_err("токен с таким префиксом не найден");
        }
        if hit.len() > 1 {
            return body_err("префикс неоднозначен");
        }
        hds_core::access::revoke_token(&mut acc, &hit[0]);
        match access_save(access_path, &acc) {
            Ok(()) => json_ok(json!({ "ok": true, "msg": "Токен отозван" })),
            Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
        }
    } else {
        body_err("нужно поле sha_prefix или user")
    }
}

/// POST /api/access/token/new `{user, ttl_days?}` → `{token, expires, user}` (M7 §3.3).
///
/// Plain-токен отдаётся **один раз** в теле ответа; в `access.yaml` пишется только
/// `token_sha256`, в аудит — факт операции (`admin_op`, общий блок POST) без токена.
/// TTL: `ttl_days` из тела либо `access.token_ttl_days` конфига.
pub fn access_token_new(body: &str, access_path: Option<&std::path::Path>) -> Reply {
    access_token_new_with(body, access_path, &load())
}

/// То же с уже прочитанным конфигом (V2-25): TTL по умолчанию берётся из
/// `access.token_ttl_days`; нечитаемый конфиг — `DEFAULT_TOKEN_TTL_DAYS`.
pub(crate) fn access_token_new_with(
    body: &str,
    access_path: Option<&std::path::Path>,
    cfg: &hds_core::error::Result<Config>,
) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let login = match body_str(&v, "user") {
        Some(l) => l,
        None => return body_err("нужно поле user"),
    };
    let ttl = v
        .get("ttl_days")
        .and_then(|x| x.as_u64())
        .filter(|d| *d > 0)
        .unwrap_or_else(|| {
            cfg.as_ref()
                .ok()
                .map(hds_core::access::token_ttl_days)
                .unwrap_or(hds_core::access::DEFAULT_TOKEN_TTL_DAYS)
        });
    let mut acc = match access_load(access_path) {
        Ok(a) => a,
        Err(e) => return (500, "application/json", json!({ "error": e }).to_string()),
    };
    if !acc.users.iter().any(|u| u.login == login && !u.disabled) {
        return body_err("логин не найден или отключён");
    }
    let (plain, token) = match hds_core::access::new_token(&login, ttl, access_now_unix()) {
        Ok(t) => t,
        Err(e) => {
            return (
                500,
                "application/json",
                json!({ "error": e.message() }).to_string(),
            )
        }
    };
    let expires = token.expires;
    acc.tokens.push(token);
    match access_save(access_path, &acc) {
        Ok(()) => json_ok(json!({ "token": plain, "expires": expires, "user": login })),
        Err(e) => (500, "application/json", json!({ "error": e }).to_string()),
    }
}

/// `POST /api/auth/login {login,password}` → `{token,expires,user,projects,admin}`.
///
/// R4.1/R4.7: тело, ответ и коды ошибок — те же, что у MCP
/// (`hds-mcp::http::handle_login`) и CLI `hds login`: `200` + токен (plain —
/// **один раз**, в файл идёт sha256), `401` при неверных данных, `400` на битый
/// JSON. Плейн-пароль и токен в аудит не пишутся: только отпечаток токена
/// (`token_issue`), как в MCP. Rate-limit антибрутфорс — на вызывающем
/// (`login_per_min` по IP).
pub(crate) fn ui_login(
    body: &str,
    access_path: Option<&std::path::Path>,
    client_ip: &str,
) -> Reply {
    let cfg = load().unwrap_or(Config::Null);
    let audit = hds_core::audit::Audit::from_config(&cfg);
    let ev = |event: &str, user: Option<&str>, token: Option<&str>, status: u16| {
        if let Some(a) = &audit {
            a.record(
                &hds_core::audit::AuditEvent {
                    ts: 0,
                    event: event.into(),
                    user: user.map(|s| s.to_string()),
                    ip: client_ip.into(),
                    method: "POST".into(),
                    path: "/api/auth/login".into(),
                    tool: None,
                    projects: None,
                    token: token.map(|s| s.to_string()),
                    status,
                    ms: 0,
                }
                .now(),
            );
        }
    };
    if !middleware::auth::access_enabled(&cfg) {
        ev("login_fail", None, None, 400);
        return (
            400,
            "application/json",
            json!({ "error": "авторизация выключена",
                    "hint": "access.enabled: false — доступ локальный, вход без токена" })
            .to_string(),
        );
    }
    let v: Value = match serde_json::from_str(body.trim()) {
        Ok(v) => v,
        Err(e) => {
            ev("login_fail", None, None, 400);
            return (
                400,
                "application/json",
                json!({ "error": format!("bad json: {e}") }).to_string(),
            );
        }
    };
    let login = v.get("login").and_then(|x| x.as_str()).unwrap_or("");
    let password = v.get("password").and_then(|x| x.as_str()).unwrap_or("");
    let path = match access_path {
        Some(p) => p.to_path_buf(),
        None => hds_core::access::access_path_from(&cfg),
    };
    let acc = match hds_core::access::load_at(&path) {
        Ok(a) => a,
        Err(e) => {
            ev("login_fail", Some(login), None, 500);
            return (
                500,
                "application/json",
                json!({ "error": e.message() }).to_string(),
            );
        }
    };
    let ctx = match hds_core::access::authenticate(&acc, login, password) {
        Some(c) => c,
        None => {
            ev("login_fail", Some(login), None, 401);
            return (
                401,
                "application/json",
                json!({ "error": "неверный логин или пароль" }).to_string(),
            );
        }
    };
    let ttl = hds_core::access::token_ttl_days(&cfg);
    let (plain, tok) = match hds_core::access::new_token(&ctx.user, ttl, access_now_unix()) {
        Ok(t) => t,
        Err(e) => {
            ev("login_fail", Some(&ctx.user), None, 500);
            return (
                500,
                "application/json",
                json!({ "error": e.message() }).to_string(),
            );
        }
    };
    let mut acc = acc;
    acc.tokens.push(tok.clone());
    if let Err(e) = hds_core::access::save_at(&path, &acc) {
        ev("login_fail", Some(&ctx.user), None, 500);
        return (
            500,
            "application/json",
            json!({ "error": e.message() }).to_string(),
        );
    }
    let fp = hds_core::access::token_sha256_hex(&plain);
    let fp = fp[..12.min(fp.len())].to_string();
    ev("login_ok", Some(&ctx.user), None, 200);
    ev("token_issue", Some(&ctx.user), Some(&fp), 200);
    (
        200,
        "application/json",
        json!({ "token": plain, "expires": tok.expires, "user": ctx.user,
                "projects": ctx.projects, "admin": ctx.admin })
        .to_string(),
    )
}
