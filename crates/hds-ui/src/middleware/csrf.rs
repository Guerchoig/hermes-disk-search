//! CSRF-защита POST-маршрутов UI.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 8»: проверка вынесена из `lib.rs`
//! в middleware без изменения поведения (исходник — `_csrf_ok` Python-версии
//! `hds/ui_server.py`).

use crate::ReqHeaders;

/// CSRF-защита POST (аналог `_csrf_ok`): Origin пуст или loopback **и**
/// (`Content-Type: application/json` **или** заголовок `X-HDS-UI: 1`).
pub fn csrf_ok(h: &ReqHeaders, server_mode: bool) -> bool {
    // M1 T5: в server-режиме запрос уже прошёл Bearer-проверку админа
    // (`auth_gate`) — reverse-proxy может быть не-loopback, origin не проверяем.
    if server_mode {
        return h.content_type.as_deref().is_some() || h.x_hds_ui.as_deref() == Some("1");
    }
    let origin_ok = match h.origin.as_deref() {
        None | Some("") => true,
        Some(o) => {
            let lo = o.to_lowercase();
            lo.starts_with("http://127.0.0.1") || lo.starts_with("http://localhost")
        }
    };
    let ctype_ok = h
        .content_type
        .as_deref()
        .map(|c| {
            c.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false);
    let marker_ok = h.x_hds_ui.as_deref() == Some("1");
    origin_ok && (ctype_ok || marker_ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Заголовки запроса: `(origin, content-type, X-HDS-UI: 1)`.
    fn h(origin: Option<&str>, ctype: Option<&str>, marker: bool) -> ReqHeaders {
        ReqHeaders {
            origin: origin.map(str::to_string),
            content_type: ctype.map(str::to_string),
            x_hds_ui: marker.then(|| "1".to_string()),
            ..ReqHeaders::default()
        }
    }

    /// Десктоп: loopback-Origin (или его отсутствие) + JSON либо маркер —
    /// пропускаем; чужой Origin или `text/plain` без маркера — нет.
    #[test]
    fn desktop_csrf_requires_loopback_origin_and_json_or_marker() {
        assert!(csrf_ok(
            &h(
                Some("http://127.0.0.1:8765"),
                Some("application/json"),
                false
            ),
            false
        ));
        // `Content-Type` с параметрами — тот же JSON.
        assert!(csrf_ok(
            &h(None, Some("application/json; charset=utf-8"), false),
            false
        ));
        // Без Origin, но с маркером — пропускаем (fetch из UI).
        assert!(csrf_ok(
            &h(Some("http://localhost:8765"), None, true),
            false
        ));
        // Чужой Origin — отклоняем даже с JSON.
        assert!(!csrf_ok(
            &h(
                Some("https://evil.example"),
                Some("application/json"),
                false
            ),
            false
        ));
        // Нет JSON и нет маркера — отклоняем.
        assert!(!csrf_ok(&h(None, Some("text/plain"), false), false));
    }

    /// Server-режим: запрос уже прошёл Bearer-проверку админа, поэтому Origin
    /// (за reverse-proxy он не loopback) не проверяется.
    #[test]
    fn server_csrf_skips_origin_check() {
        assert!(csrf_ok(
            &h(
                Some("https://proxy.example"),
                Some("application/json"),
                false
            ),
            true
        ));
        assert!(csrf_ok(&h(None, None, true), true));
        assert!(!csrf_ok(&h(None, None, false), true));
    }
}
