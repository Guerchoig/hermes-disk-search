//! Гейты доступа UI: `access.enabled`, Bearer-токен, роли «админ» / «любой
//! валидный», аудит отказов.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §2.3 «Паттерн 3» и §3 «Шаг 8»: раньше логика
//! была размазана по двум функциям `lib.rs` (`ui_auth_gate` / `ui_user_gate`) с
//! общей подготовкой (`ui_gate_config`, `ui_plain_token`, `ui_token_ctx`).
//! Теперь решение принимает одна точка — [`auth_gate`], а различие ролей
//! задаётся аргументом [`GateScope`]. Поведение и тексты ответов сохранены
//! дословно: 401 — нет валидного токена, 403 — валидный не-админ (R4.2),
//! отказы пишутся в аудит (`unauthorized` / `forbidden`).

use std::path::Path;
use std::sync::OnceLock;

use hds_core::access::AuthCtx;
use hds_core::config::{dig, Config, TypedConfig};
use serde_json::json;

use crate::{qp, Reply, ReqHeaders};

/// Кого пускает гейт (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 8»).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateScope {
    /// Админский UI и `/api/*`: нет токена → 401, валидный не-админ → 403.
    Admin,
    /// Кабинет пользователя `/ui/user/` и «безопасные» API: любой валидный
    /// токен (админ или не-админ), иначе 401.
    User,
}

/// Конфиг для гейтов UI: `Ok(Some(cfg))` — прочитан, `Ok(None)` — не читается
/// (десктоп: прежнее поведение «вход свободный»), `Err(reply)` — fail-closed.
///
/// M3 T4 (F2): в server-поставке нечитаемый/битый config.yaml молча открывал UI
/// без токена. Fail-closed: если в системном каталоге состояния лежит конфиг с
/// `profile: server`, гейт закрывается (401) — безопаснее.
fn gate_config() -> Result<Option<Config>, Reply> {
    // Путь фиксируем при старте (см. `gate_config_path`): посторонний
    // `config.yaml`, появившийся позже, режим больше не переключает.
    let pinned = gate_config_path();
    match hds_core::config::load_cached_at(Some(&pinned)) {
        Ok(c) => Ok(Some(c)),
        Err(_) => {
            let sys_cfg = hds_core::config::system_state_dir().map(|d| d.join("config.yaml"));
            let server_cfg = sys_cfg
                .filter(|p| p.is_file())
                .and_then(|p| hds_core::config::load_from(&p).ok())
                .map(|c| hds_core::config::profile(&c).is_server())
                .unwrap_or(false);
            if server_cfg {
                eprintln!("ui: config.yaml не читается при profile: server — fail-closed (401)");
                return Err((
                    401,
                    "application/json",
                    json!({ "error": "unauthorized",
                            "hint": "UI: config unreadable in server profile — fix config.yaml" })
                    .to_string(),
                ));
            }
            Ok(None) // без конфига — прежнее поведение (desktop)
        }
    }
}

/// Путь конфига для гейтов UI.
///
/// Если путь задан явно (`HDS_CONFIG` — так стартуют службы после установщика
/// 0.20.2 и так работают тесты), берём его как есть. Иначе путь **фиксируется
/// при первом обращении процесса**: `config_path()` мог бы между запросами
/// переехать на посторонний файл в корне поставки и «тихо» открыть админский UI
/// (инцидент 15.10.2026, релиз 0.20.1).
fn gate_config_path() -> std::path::PathBuf {
    static PINNED: OnceLock<std::path::PathBuf> = OnceLock::new();
    if std::env::var_os("HDS_CONFIG").is_some() {
        return hds_core::config::config_path();
    }
    PINNED.get_or_init(hds_core::config::config_path).clone()
}

/// Включён ли гейт доступа (`access.enabled`).
///
/// Нужен и гейтам, и `ui_login` (вход при выключенном доступе — 400).
///
/// Шаг 6 плана: значение берётся из типизированного конфига, но гейт обязан
/// остаться **fail-closed** — при ошибке разбора (битый `config.yaml`) работает
/// прежний `dig`: нет ключа → `false`. Секция `access` разбирается и в
/// desktop-виде, поэтому поведение не зависит от `profile:`.
pub fn access_enabled(cfg: &Config) -> bool {
    match TypedConfig::from_value(cfg) {
        Ok(t) => t.access().map(|a| a.enabled).unwrap_or(false),
        Err(_) => dig(cfg, "access.enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

/// Токен запроса: заголовок `Authorization: Bearer`, иначе `?token=`.
///
/// Браузер не может прислать заголовок при навигации, поэтому первый GET `/`
/// приходит без Authorization: фронтенд (`page.rs`) читает `?token=`, кладёт его
/// в localStorage и подставляет заголовок для последующих API-запросов. Без
/// этого `?token=` не срабатывал бы вовсе (гейт отклонял саму страницу).
fn plain_token(h: &ReqHeaders, query: &str) -> Option<String> {
    let header_tok = h.authorization.as_deref().and_then(|x| {
        x.split_once(' ')
            .filter(|(s, _)| s.eq_ignore_ascii_case("bearer"))
            .map(|(_, t)| t.trim().to_string())
            .filter(|t| !t.is_empty())
    });
    header_tok.or_else(|| qp(query, "token").filter(|v| !v.is_empty()))
}

/// Контекст по plain-токену (нет токена / истёк / отозван / отключён → `None`).
fn token_ctx(cfg: &Config, access_path: Option<&Path>, plain: Option<&str>) -> Option<AuthCtx> {
    let t = plain?;
    let acc = match access_path {
        Some(p) => hds_core::access::load_at(p),
        // F10.4 (M2-ревью): конфиг уже загружен (`cfg`) — путь строим из него,
        // не парсим config.yaml повторно на каждый запрос.
        None => hds_core::access::load_at(&hds_core::access::access_path_from(cfg)),
    };
    acc.ok()
        .and_then(|a| hds_core::access::resolve_token(&a, t, crate::access::access_now_unix()))
}

/// Аудит отказа доступа (M3 T2 / R4.2): `unauthorized` (нет валидного токена)
/// или `forbidden` (валидный токен без прав). Пишется только если аудит включён
/// конфигом — десктоп по умолчанию не пишет.
fn audit_denied(
    cfg: &Config,
    h: &ReqHeaders,
    method: &str,
    path: &str,
    event: &str,
    user: Option<String>,
    status: u16,
) {
    if let Some(a) = hds_core::audit::Audit::from_config(cfg) {
        a.record(
            &hds_core::audit::AuditEvent {
                ts: 0,
                event: event.into(),
                user,
                ip: h.client_ip.clone().unwrap_or_else(|| "-".into()),
                method: method.into(),
                path: path.into(),
                tool: None,
                projects: None,
                token: None,
                status,
                ms: 0,
            }
            .now(),
        );
    }
}

/// `401` + аудит `unauthorized`.
fn unauthorized(cfg: &Config, h: &ReqHeaders, method: &str, path: &str, hint: &str) -> Reply {
    audit_denied(cfg, h, method, path, "unauthorized", None, 401);
    (
        401,
        "application/json",
        json!({ "error": "unauthorized", "hint": hint }).to_string(),
    )
}

/// `403` + аудит `forbidden` (валидный не-админ на админском API — R4.2).
fn forbidden(cfg: &Config, h: &ReqHeaders, method: &str, path: &str, user: &str) -> Reply {
    audit_denied(
        cfg,
        h,
        method,
        path,
        "forbidden",
        Some(user.to_string()),
        403,
    );
    (
        403,
        "application/json",
        json!({ "error": "forbidden",
                "hint": "нужны права администратора (этот раздел — только для админа)",
                "user": user })
        .to_string(),
    )
}

/// Гейт UI (M1 T5 + R4.2) — единая точка для `access.enabled`, Bearer и ролей.
///
/// `access_path` — явный путь хранилища доступа (тесты); `None` —
/// `data/access.yaml` по умолчанию.
///
/// Возвращает:
/// * `Ok(Some(ctx))` — server-режим и валидный токен нужной роли;
/// * `Ok(None)` — доступ выключен (десктоп, вход свободный, как раньше);
/// * `Err(reply)` — 401 (нет/невалидный токен) или 403 (валидный не-админ в
///   [`GateScope::Admin`]); оба отказа — с аудитом, если он включён.
pub fn auth_gate(
    scope: GateScope,
    h: &ReqHeaders,
    access_path: Option<&Path>,
    method: &str,
    path: &str,
    query: &str,
) -> Result<Option<AuthCtx>, Reply> {
    let Some(cfg) = gate_config()? else {
        return Ok(None);
    };
    if !access_enabled(&cfg) {
        return Ok(None);
    }
    let plain = plain_token(h, query);
    match token_ctx(&cfg, access_path, plain.as_deref()) {
        // R4.2: гейт различает «нет токена» (401) и «валидный, но без прав» (403).
        Some(c) if scope == GateScope::Admin && !c.admin => {
            Err(forbidden(&cfg, h, method, path, &c.user))
        }
        Some(c) => Ok(Some(c)),
        None => Err(unauthorized(
            &cfg,
            h,
            method,
            path,
            match scope {
                GateScope::Admin => "UI: Bearer admin token (?token=...)",
                GateScope::User => {
                    "UI: нужен валидный токен (вход по логину/паролю или ?token=...)"
                }
            },
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(auth: Option<&str>) -> ReqHeaders {
        ReqHeaders {
            authorization: auth.map(str::to_string),
            ..ReqHeaders::default()
        }
    }

    /// Заголовок `Bearer` важнее `?token=`; схема сравнивается без учёта
    /// регистра, пробелы вокруг токена срезаются.
    #[test]
    fn plain_token_prefers_bearer_header_over_query() {
        assert_eq!(
            plain_token(&headers(Some("bearer  abc123 ")), "token=from-query").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            plain_token(&headers(Some("Bearer abc123")), "token=from-query").as_deref(),
            Some("abc123")
        );
    }

    /// Без заголовка берётся `?token=`; чужая схема и пустой `?token=` — `None`
    /// (десктопную навигацию это не ломает: гейт тогда просто не включён).
    #[test]
    fn plain_token_falls_back_to_query_and_ignores_other_schemes() {
        assert_eq!(
            plain_token(&headers(None), "a=1&token=from-query").as_deref(),
            Some("from-query")
        );
        assert_eq!(plain_token(&headers(Some("Basic abc")), ""), None);
        assert_eq!(plain_token(&headers(Some("Bearer   ")), "token="), None);
    }
}
