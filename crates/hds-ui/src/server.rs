//! HTTP-транспорт UI: accept-цикл, лимиты соединений, SSE-ветка вкладки «Агент»
//! (V2-22). Перенесено из `lib.rs` без изменения порядка гейтов и текстов
//! ответов (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use std::net::{TcpListener, TcpStream};

use hds_core::config::load;
use serde_json::json;

use crate::{route_full, Reply, ReqHeaders};

#[cfg(all(feature = "desktop", not(feature = "server")))]
use crate::{agent, middleware, qp, router::ui_strip_prefix};

/// Заголовки запроса из общего разбора (`hds_core::http_server`, V2-11).
///
/// Значение `Authorization` понижается: токен регистронезависим на обоих серверах
/// (решение владельца 07.12.2026; до фазы B UI принимал только точный регистр —
/// `Bearer ABCDEF…` давал 401). Прочие значения — как пришли: `Origin` (CSRF),
/// `Last-Event-ID` (курсор SSE) и `x-forwarded-*` не нормализуем.
fn headers_from(raw: &hds_core::http_server::RawRequest) -> ReqHeaders {
    let mut h = ReqHeaders::default();
    for (k, v) in &raw.headers {
        match k.as_str() {
            "origin" => h.origin = Some(v.clone()),
            "content-type" => h.content_type = Some(v.clone()),
            "x-hds-ui" => h.x_hds_ui = Some(v.clone()),
            // T0 (M2): без этого гейт (`middleware::auth::auth_gate`) не видел
            // токен — server-режим отдавал 401 даже с валидным Bearer
            // (ловится только сокет-тестом).
            "authorization" => h.authorization = Some(v.trim().to_ascii_lowercase()),
            // M3 T1: forwarded-заголовки reverse-proxy (доверие — trusted_proxy).
            "x-forwarded-for" => h.x_forwarded_for = Some(v.clone()),
            "x-forwarded-proto" => h.x_forwarded_proto = Some(v.clone()),
            // A5.3: поток SSE (`Accept`) и переподключение (`Last-Event-ID`).
            "accept" => h.accept = Some(v.clone()),
            "last-event-id" => h.last_event_id = Some(v.clone()),
            _ => {}
        }
    }
    h
}

fn write_reply(stream: &mut TcpStream, reply: Reply) {
    let (status, ctype, body) = reply;
    hds_core::http_server::write_reply_with(stream, (status, ctype, &body), &[]);
}

/// `write_reply` с дополнительными заголовками (Retry-After и т.п.).
///
/// Запись ответа — общий код `hds_core::http_server` (V2-11): reason-фразы,
/// `Content-Type`/`Content-Length`/`Connection: close` и порядок заголовков те же,
/// что были здесь (у MCP в общий список добавлен `202 Accepted`, у UI он не встречается).
fn write_reply_with(stream: &mut TcpStream, reply: Reply, extra: &[(&str, String)]) {
    let (status, ctype, body) = reply;
    hds_core::http_server::write_reply_with(stream, (status, ctype, &body), extra);
}

/// Запустить веб-интерфейс (блокирующе).
pub fn run_http(host: &str, port: u16) -> Result<(), String> {
    let listener =
        TcpListener::bind((host, port)).map_err(|e| format!("bind {host}:{port}: {e}"))?;
    run_http_listener(listener)
}

/// Служить на готовом слушателе (отдельно — для тестов через реальный сокет:
/// тест биндит порт `0` и сам узнаёт адрес).
pub fn run_http_listener(listener: TcpListener) -> Result<(), String> {
    // V2-24: конфиг читается **один раз** на процесс — дальше только ссылки на
    // результат. Дефолты прежние: нечитаемый конфиг = «не доверяем прокси»,
    // лимит тела 512 КиБ, 32 соединения, таймаут 30 с, без ratelimit.
    let cfg = load();
    // M3 T1: доверие forwarded-заголовкам — ключ конфига `trusted_proxy`
    // (раз на процесс; нечитаемый конфиг — не доверяем, безопаснее).
    let trusted = cfg
        .as_ref()
        .map(hds_core::net::trusted_proxy)
        .unwrap_or(false);
    // M3 T4: лимит тела и предел соединений.
    let max_body = cfg
        .as_ref()
        .map(hds_core::net::max_body_bytes)
        .unwrap_or(512 * 1024);
    let max_conns = cfg.as_ref().map(hds_core::net::max_conns).unwrap_or(32);
    // F10.6 (T0): таймаут чтения запроса.
    let read_timeout = cfg
        .as_ref()
        .map(hds_core::net::read_timeout_sec)
        .unwrap_or(30);
    let conns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let limits: Option<std::sync::Arc<hds_core::ratelimit::Limiter>> = cfg
        .as_ref()
        .ok()
        .and_then(hds_core::ratelimit::Limiter::from_config)
        .map(std::sync::Arc::new);
    for conn in listener.incoming() {
        match conn {
            Ok(mut stream) => {
                // F10.6 (T0): таймаут чтения запроса (медленный клиент).
                if read_timeout > 0 {
                    let _ =
                        stream.set_read_timeout(Some(std::time::Duration::from_secs(read_timeout)));
                }
                // M3 T4: сверх предела — короткий 503 без спавна потока.
                if max_conns > 0 && conns.load(std::sync::atomic::Ordering::Relaxed) >= max_conns {
                    // F4 (T0): дочитываем запрос (короткий таймаут) перед отказом —
                    // иначе клиент получит RST вместо 503.
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let _ = hds_core::http_server::read_request(&mut stream, max_body);
                    write_reply_with(
                        &mut stream,
                        (
                            503,
                            "application/json",
                            json!({ "error": "overloaded", "hint": "too many connections, retry later" })
                                .to_string(),
                        ),
                        &[("Retry-After", "2".to_string())],
                    );
                    continue;
                }
                let peer = stream
                    .peer_addr()
                    .map(|a| a.ip().to_string())
                    .unwrap_or_else(|_| "unknown".to_string());
                let limits = limits.clone();
                let conns2 = std::sync::Arc::clone(&conns);
                conns.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                std::thread::spawn(move || {
                    let _dec = ConnGuard(&conns2);
                    match hds_core::http_server::read_request(&mut stream, max_body) {
                        Err(hds_core::http_server::ReadError::TooLarge) => {
                            // M3 T4 (F8): тело больше лимита — 413.
                            write_reply(
                                &mut stream,
                                (
                                    413,
                                    "application/json",
                                    json!({ "error": "payload too large",
                                            "hint": format!("limit is {} KiB (http.max_body_kb)",
                                                max_body / 1024) })
                                    .to_string(),
                                ),
                            );
                        }
                        Ok(raw) => {
                            let mut h = headers_from(&raw);
                            // Реальный клиент: remote_addr, за доверенным прокси — XFF.
                            h.client_ip = Some(hds_core::net::real_client_ip(
                                &peer,
                                h.x_forwarded_for.as_deref(),
                                trusted,
                            ));
                            let (m, p, q, b) = (
                                raw.method.as_str(),
                                raw.path.as_str(),
                                raw.query.as_str(),
                                raw.body.as_str(),
                            );
                            // A5.3: поток SSE идёт мимо `route_full` — там всегда
                            // `Content-Length` (грабля §6 п.1). Гейты поэтому
                            // вызываются вручную: без них в server-профиле поток
                            // отдал бы данные без 403 (D20, грабля §6 п.4).
                            //
                            // Шаг 9 (`ARCHITECTURE_REFACTOR_PLAN.md` §3): в серверной
                            // сборке маршрута нет вовсе — запрос уйдёт в `route_full`
                            // и получит 404.
                            #[cfg(all(feature = "desktop", not(feature = "server")))]
                            let sse_path = ui_strip_prefix(p);
                            #[cfg(all(feature = "desktop", not(feature = "server")))]
                            if m == "GET"
                                && sse_path == "/api/agent/events"
                                && agent::wants_stream(&h)
                            {
                                if let Err(reply) = middleware::auth::auth_gate(
                                    middleware::auth::GateScope::Admin,
                                    &h,
                                    None,
                                    m,
                                    p,
                                    q,
                                ) {
                                    write_reply(&mut stream, reply);
                                    return;
                                }
                                let cfg = match agent::gate() {
                                    Ok(cfg) => cfg,
                                    Err(reply) => {
                                        write_reply(&mut stream, reply);
                                        return;
                                    }
                                };
                                let project = qp(q, "project").unwrap_or_default();
                                if project.trim().is_empty() {
                                    write_reply(
                                        &mut stream,
                                        agent::events_json(&cfg, "", None, None),
                                    );
                                    return;
                                }
                                let after = agent::stream_after(&h, q);
                                agent::stream_events(&mut stream, &cfg, project.trim(), after);
                                return;
                            }
                            // M3 T3: лимит частоты (ключ — токен, иначе IP).
                            let token = h.authorization.as_deref().and_then(|a| {
                                a.split_once(' ')
                                    .filter(|(s, _)| s.eq_ignore_ascii_case("bearer"))
                                    .map(|(_, t)| t.trim())
                            });
                            let key = token
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| h.client_ip.clone().unwrap_or_default());
                            if let (Some(l), Some(retry)) =
                                (&limits, limits.as_ref().and_then(|l| l.check(&key)))
                            {
                                let r = (
                                    429,
                                    "application/json",
                                    serde_json::json!({
                                        "error": "rate limited",
                                        "hint": format!("retry after {retry}s")
                                    })
                                    .to_string(),
                                );
                                let hdrs = vec![
                                    ("Retry-After", retry.to_string()),
                                    ("X-RateLimit-Limit", l.cfg().requests_per_min.to_string()),
                                ];
                                write_reply_with(&mut stream, r, &hdrs);
                                return;
                            }
                            write_reply(
                                &mut stream,
                                route_full(m, p, q, &h, b, None, limits.as_deref()),
                            );
                        }
                        Err(hds_core::http_server::ReadError::Closed) => {}
                    }
                });
            }
            Err(_) => continue,
        }
    }
    Ok(())
}

/// RAII-декремент счётчика соединений (на выходе потока).
struct ConnGuard<'a>(&'a std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Drop for ConnGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}
