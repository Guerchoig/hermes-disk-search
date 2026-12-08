//! Общий разбор и запись HTTP/1.1-запроса (V2-9).
//!
//! Один код на оба адаптера (`hds-ui`, `hds-mcp`): до шага обе реализации были почти
//! построчными копиями (`drain_body` совпадал байт-в-байт, включая `CAP = 8 MiB`).
//! Что осталось у адаптеров и почему:
//! * `hds-mcp` приводит **значения** заголовков к нижнему регистру (прежний разбор шёл по
//!   `to_ascii_lowercase()` всей строки) — иначе Bearer-токен в верхнем регистре перестанет
//!   приниматься; делает это адаптер, не ядро;
//! * `hds-mcp` ждёт путь вместе с query (`route` сам режет `?`) — адаптер склеивает
//!   `path` + `query` обратно.
//!
//! `hds-llama/src/http.rs` свой сервер не отдаёт: крейт сознательно не зависит от `hds-core`
//! (`ARCHITECTURE_REFACTOR_PLAN_V2.md` §4).

use std::io::{Read, Write};
use std::net::TcpStream;

/// Предел «дочитывания» тела перед отказом (защита от враждебного клиента).
const DRAIN_CAP: usize = 8 * 1024 * 1024;
/// Предел на заголовки запроса (оба адаптера держали его одинаково).
const MAX_HEAD: usize = 1 << 20;

/// Прочитанный запрос.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawRequest {
    /// Метод (`GET`, `POST`, …) как пришёл.
    pub method: String,
    /// Путь **без** query.
    pub path: String,
    /// Часть после `?` без самого `?`; пусто, если query не было.
    pub query: String,
    /// Заголовки: ключи в нижнем регистре, значения — как пришли (без нормализации).
    pub headers: Vec<(String, String)>,
    /// Тело (lossy UTF-8), усечённое по `Content-Length`.
    pub body: String,
}

/// Исход чтения: тело сверх лимита — `413` без чтения тела; закрытие — молча.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// `Content-Length` выше `max_body` — ответить 413.
    TooLarge,
    /// Соединение закрыто/ошибка чтения — молча.
    Closed,
}

/// Дочитать (и отбросить) тело запроса после заголовков — перед отказом.
///
/// F4 (T0): ответ и закрытие сокета с непрочитанным телом даёт RST (в буфере
/// приёма остались данные) — клиент видит «connection reset» вместо кода.
pub fn drain_body(stream: &mut TcpStream, already: usize, content_length: usize) {
    let mut remaining = content_length.min(DRAIN_CAP).saturating_sub(already);
    let mut tmp = [0u8; 8192];
    while remaining > 0 {
        let want = remaining.min(tmp.len());
        match stream.read(&mut tmp[..want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => remaining -= n,
        }
    }
}

/// Читать один HTTP/1.1-запрос.
pub fn read_request(stream: &mut TcpStream, max_body: usize) -> Result<RawRequest, ReadError> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = match stream.read(&mut tmp) {
            Ok(n) => n,
            Err(_) => return Err(ReadError::Closed),
        };
        if n == 0 {
            return Err(ReadError::Closed);
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Err(ReadError::Closed);
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut content_length = 0usize;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }
    // M3 T4 (F8): тело сверх лимита — сразу 413. F4 (T0): дочитываем тело
    // (в пределах cap), иначе закрытие с непрочитанным телом → RST.
    if content_length > max_body {
        let already = buf.len().saturating_sub(header_end + 4);
        drain_body(stream, already, content_length);
        return Err(ReadError::TooLarge);
    }
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = match stream.read(&mut tmp) {
            Ok(n) => n,
            Err(_) => return Err(ReadError::Closed),
        };
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    Ok(RawRequest {
        method,
        path,
        query,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// Записать ответ; `extra` — дополнительные заголовки (`Retry-After` и т.п.).
///
/// `202 Accepted` в списке reason-фраз нужен MCP; у `hds-ui` статус 202 не
/// встречается ни разу, поэтому общий список его поведение не меняет (V2-9).
pub fn write_reply_with(
    stream: &mut TcpStream,
    (status, ctype, body): (u16, &str, &str),
    extra: &[(&str, String)],
) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    };
    let mut resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n\
         Connection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        resp.push_str(&format!("{k}: {v}\r\n"));
    }
    resp.push_str("\r\n");
    resp.push_str(body);
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Shutdown;
    use std::sync::mpsc;

    /// Поднять сервер на `127.0.0.1:0`: поток принимает одно соединение, зовёт `f`,
    /// закрывает его и отдаёт результат в канал. Закрытие нужно тестам ответов —
    /// клиент читает до EOF.
    fn with_server<T, F>(f: F) -> (TcpStream, mpsc::Receiver<T>)
    where
        T: Send + 'static,
        F: FnOnce(&mut TcpStream) -> T + Send + 'static,
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let v = f(&mut stream);
            drop(stream);
            let _ = tx.send(v);
        });
        let client = TcpStream::connect(addr).expect("connect");
        (client, rx)
    }

    #[test]
    fn reads_get_with_query() {
        let (mut client, rx) = with_server(|s| read_request(s, 1024));
        client
            .write_all(b"GET /api/search?q=abc HTTP/1.1\r\nHost: x\r\n\r\n")
            .unwrap();
        let req = rx.recv().unwrap().expect("запрос прочитан");
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/api/search");
        assert_eq!(req.query, "q=abc");
        assert!(req.body.is_empty());
    }

    #[test]
    fn reads_post_body_and_headers_as_is() {
        let (mut client, rx) = with_server(|s| read_request(s, 1024));
        client
            .write_all(
                b"POST /mcp HTTP/1.1\r\nAuthorization: Bearer ABCdef\r\nContent-Length: 5\r\n\r\n",
            )
            .unwrap();
        client.write_all(b"hello").unwrap();
        let req = rx.recv().unwrap().expect("запрос прочитан");
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/mcp");
        assert!(req.query.is_empty());
        // Значение не нормализуется: понижение регистра — дело адаптера.
        let auth = req
            .headers
            .iter()
            .find(|(k, _)| k == "authorization")
            .map(|(_, v)| v.as_str());
        assert_eq!(auth, Some("Bearer ABCdef"));
        assert_eq!(req.body, "hello");
    }

    #[test]
    fn duplicate_headers_keep_order() {
        let (mut client, rx) = with_server(|s| read_request(s, 1024));
        client
            .write_all(
                b"GET /x HTTP/1.1\r\nX-Forwarded-For: 1.1.1.1\r\nX-Forwarded-For: 2.2.2.2\r\n\r\n",
            )
            .unwrap();
        let req = rx.recv().unwrap().expect("запрос прочитан");
        let xff: Vec<&str> = req
            .headers
            .iter()
            .filter(|(k, _)| k == "x-forwarded-for")
            .map(|(_, v)| v.as_str())
            .collect();
        // Порядок исходный; адаптер возьмёт последнее вхождение (прежнее поведение).
        assert_eq!(xff, vec!["1.1.1.1", "2.2.2.2"]);
    }

    #[test]
    fn too_large_body_is_reported() {
        let (mut client, rx) = with_server(|s| read_request(s, 10));
        client
            .write_all(b"POST /x HTTP/1.1\r\nContent-Length: 100\r\n\r\n")
            .unwrap();
        // drain_body дочитывает в пределах cap; без данных он ждёт EOF.
        client.shutdown(Shutdown::Write).unwrap();
        assert_eq!(rx.recv().unwrap(), Err(ReadError::TooLarge));
    }

    #[test]
    fn closed_connection_is_closed() {
        let (client, rx) = with_server(|s| read_request(s, 1024));
        client.shutdown(Shutdown::Write).unwrap();
        assert_eq!(rx.recv().unwrap(), Err(ReadError::Closed));
    }

    #[test]
    fn write_reply_has_reason_line_and_extra() {
        let (mut client, rx) = with_server(|s| {
            write_reply_with(
                s,
                (202, "application/json", "{}"),
                &[("Retry-After", "2".to_string())],
            );
        });
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        let _ = rx.recv();
        assert!(
            resp.starts_with("HTTP/1.1 202 Accepted\r\n"),
            "ответ: {resp}"
        );
        assert!(resp.contains("Content-Length: 2\r\n"), "ответ: {resp}");
        assert!(resp.contains("Retry-After: 2\r\n"), "ответ: {resp}");
    }

    /// Коды, которые реально отдают UI/MCP (403 — гейт, 409 — конфликт, 500 — сбой):
    /// фраза статус-строки должна соответствовать коду, а не быть «OK» (контроль
    /// фазы D, `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §9).
    #[test]
    fn write_reply_reason_matches_code() {
        for (code, reason) in [
            (403u16, "Forbidden"),
            (409, "Conflict"),
            (500, "Internal Server Error"),
        ] {
            let (mut client, rx) = with_server(move |s| {
                write_reply_with(s, (code, "application/json", "{}"), &[]);
            });
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            let _ = rx.recv();
            let want = format!("HTTP/1.1 {code} {reason}\r\n");
            assert!(resp.starts_with(&want), "ответ: {resp}");
        }
    }

    #[test]
    fn write_reply_413_reason() {
        let (mut client, rx) = with_server(|s| {
            write_reply_with(s, (413, "application/json", "{}"), &[]);
        });
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        let _ = rx.recv();
        assert!(
            resp.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
            "ответ: {resp}"
        );
    }
}
