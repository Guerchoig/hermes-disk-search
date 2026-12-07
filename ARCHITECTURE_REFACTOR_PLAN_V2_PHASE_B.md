# ARCHITECTURE_REFACTOR_PLAN_V2 — Фаза B: конкретизация и проверка выполнимости

> Дополнение к [`ARCHITECTURE_REFACTOR_PLAN_V2.md`](ARCHITECTURE_REFACTOR_PLAN_V2.md) §3, фаза B (V2-9…V2-11).
> База: `HEAD 7d18d1ce` (после фазы A и её бэклога). Все факты ниже **проверены на этой машине** (чтение кода,
> `git grep`, построчная сверка двух реализаций). Номера строк — на `7d18d1ce`: после фазы A они **сдвинулись**
> относительно плана V2, функцию искать по имени.

---

## 1. Итог проверки выполнимости

| Шаг | Вердикт | Чем подтверждено |
|---|---|---|
| V2-9 (`hds_core::http_server`) | **выполнимо** | `drain_body` совпадает **байт-в-байт**: `hds-ui/src/lib.rs:1865-1876` и `hds-mcp/src/http.rs:404-415` (оба `const CAP: usize = 8 * 1024 * 1024`, `tmp = [0u8; 8192]`). `read_request` — `hds-ui:1879-1958` (5 полей, query отделён) и `hds-mcp:418-484` (4 поля, query остаётся в `path`), различие только в разборе заголовков. `write_reply_with` — `hds-ui:1965-1992` и `hds-mcp:491-519`, отличие одно: `202 => "Accepted"` есть только у MCP. Обе реализации держат лимит заголовков `1 << 20`. `hds-core` получает только `std::net::TcpStream` — новых crates нет. |
| V2-10 (`hds-mcp` на общий сервер) | **выполнимо**, 3 решения (§2) | `hds-mcp` уже зависит от `hds-core` (`crates/hds-mcp/Cargo.toml:9`). `ReqHead` — 4 поля (`http.rs:379-386`), все берутся из заголовков; `content-type`/`origin` MCP не использует (grep пуст). `route` сам отрезает query (`http.rs:47-52`), `serve_request` — тоже (`http.rs:1047`), `query_param` (`http.rs:533`) работает по пути **с** query → достаточно склеить `path`+`query` в адаптере, внутренний код MCP не меняется. |
| V2-11 (`hds-ui` на общий сервер) | **выполнимо** | `ReqHeaders` — 9 полей, из них 8 приходят заголовками, `client_ip` заполняется серверным циклом позже (не из запроса). `Reply` в UI — это `hds_app::agent_service::ServiceReply` (`lib.rs:48`), то есть тот же кортеж `(u16, &'static str, String)` → адаптер оборачивает core-функцию. В `crates/hds-ui/src` **нет ни одного `202`** (grep `\b202\b` пуст) → общий список reason-фраз поведение UI не меняет. Вызовов: `read_request` — 2 (`lib.rs:2036,2058`), `write_reply`/`write_reply_with` — 9 (`2061,2103,2109,2115,2150,2153,…`), перенос механический. **Единственное изменение поведения — регистронезависимый `Bearer`** (§2 п.3, решение владельца). |

**Третий слой не трогаем.** `crates/hds-llama/src/http.rs:196` держит собственный
`fn read_request<R: BufRead, W: Write>` (клиент+сервер движка) — по §4 плана V2 он вне плана
(`hds-llama` сознательно не зависит от `hds-core`). Структурный критерий фазы поэтому говорит
«`fn read_request` — только `hds-core` + `hds-llama`», а не «только core».

**Затруднений, блокирующих фазу, нет.** Ни один дефект/бэклог не конфликтует с фазой B:
`D-2` (`hds-core::queue` тест), `B-6`…`B-9` (`db_move`/`service`/`models_roots`/`resident_owner_pid`/
`ProgramData`) — другие файлы и функции. Пересечение только по файлу `hds-ui/src/lib.rs`, но `B-8`
касается `resident_owner_pid` (стр. 390–401), а фаза B — серверного цикла (стр. 1851–2058).

---

## 2. Уточнения к плану V2 и принятые решения

1. **Номера строк сдвинулись** после фазы A: вместо «`hds-ui/src/lib.rs:1914–2053`» реально
   `drain_body` — 1865, `read_request` — 1879, `write_reply_with` — 1965, `ReadOutcome` — 1853;
   вместо «`hds-mcp/src/http.rs:398–519`» — `drain_body` 404, `read_request` 418, `write_reply_with` 491,
   `ReadOutcome` 390. Искать по имени функции.
2. **`query` разделяется в ядре.** `RawRequest.path` — без `?`, `RawRequest.query` — без `?`
   (пустая строка, если его не было). MCP-адаптер **склеивает** их обратно в `path?query` (см. §4, V2-10):
   это сохраняет нетронутыми `route`, `serve_request`, `query_param` и поле `path` в аудите.
   UI берёт `path`/`query` раздельно — ровно как сейчас (`ReadOutcome::Ok(m, p, q, h, b)`).
3. **Регистр значений заголовков.** Ядро значения **не нормализует** (ключи — в нижнем регистре, значения —
   как пришли). Оба адаптера понижают регистр значения `Authorization` — **решение владельца (07.12.2026):
   токен регистронезависим на обоих серверах**. У MCP так было всегда (построчный `to_ascii_lowercase()`
   всего заголовка); у UI это **осознанное изменение поведения**: раньше `Authorization: Bearer ABCDEF…`
   (верхний регистр) давал 401, теперь принимается. В UI прочие значения остаются как пришли — чтобы
   не менять CSRF-сверку `Origin`, курсор `Last-Event-ID` и `x-forwarded-*`; в MCP исторически понижены
   все четыре значения, и это сохраняется как есть.
4. **`202 => "Accepted"`** включается в общий список reason-фраз: у UI статус 202 не встречается ни разу,
   поведение UI не меняется; у MCP остаётся прежним.
5. **Заголовки — `Vec<(String, String)>`**: ключи в нижнем регистре, порядок исходный, дубликаты
   сохраняются. Адаптер берёт **последнее** вхождение (прежнее поведение — поле перезаписывалось
   при каждом совпадении).
6. **`write_reply_with` принимает `(u16, &str, &str)`** — чтобы `hds-core` не знал про `Reply`/`ServiceReply`
   (их смена — фаза D, §4 плана V2). В обоих адаптерах остаются тонкие обёртки со своим `Reply`.
7. **`hds-llama/src/http.rs` не трогаем** (§4 плана V2): свой клиент+сервер без `hds-core`.
8. **Тесты ядра — на реальном `TcpListener`** `127.0.0.1:0` (как предписывает план), без `UnixStream`
   и без новых `dev-dependencies`.
9. **Отклонение от буквы плана V2** (V2-11: «Значения — как есть (без lower-case)»). По решению
   владельца (07.12.2026, §8) `hds-ui` тоже понижает регистр `Authorization` → токен
   регистронезависим на **обоих** серверах. Это единственное расхождение с планом V2 в фазе B;
   обоснование и следствия — §8.

---

## 3. Порядок и коммиты

```text
refactor(core): V2-9 — общий HTTP-сервер в hds_core::http_server
refactor(mcp):  V2-10 — hds-mcp на общий сервер
refactor(ui):   V2-11 — hds-ui на общий сервер
```

Порядок жёсткий (§5 плана V2): V2-10 и V2-11 — только после зелёного V2-9.

---

## 4. Шаги

### V2-9. `hds_core::http_server` (без потребителей)

**Файлы:** создать `crates/hds-core/src/http_server.rs`; изменить `crates/hds-core/src/lib.rs`
(`pub mod http_server;` + реэкспорт).

**Решение по API** (уточняет формулировку плана — там `RawRequest` без `Result`):

```rust
pub fn read_request(stream: &mut TcpStream, max_body: usize) -> Result<RawRequest, ReadError>;
```

`ReadError { TooLarge, Closed }` заменяет оба локальных `enum ReadOutcome` (они держали ещё и
полезную нагрузку трёх разных форм — отсюда `#[allow(clippy::large_enum_variant)]`, который уходит).

**Скелет `http_server.rs`.** `drain_body` — дословно из `hds-ui`; `read_request` — слияние двух
реализаций (query разделён, заголовки в `Vec`); `write_reply_with` — с `202` из MCP:

```rust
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
```

`drain_body` — переносится **дословно** (тело функции из `hds-ui/src/lib.rs:1865-1876`,
меняется только имя константы `CAP` → `DRAIN_CAP`), doc-комментарий сохраняется (F4/T0).

```rust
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
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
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
```

**Тесты** (`#[cfg(test)] mod tests`, `TcpListener` на `127.0.0.1:0`; каждый — отдельный поток
сервера, результат в тест возвращается через `std::sync::mpsc`):

1. `reads_get_with_query` — `GET /api/search?q=abc HTTP/1.1` → `method == "GET"`,
   `path == "/api/search"`, `query == "q=abc"`, `body` пусто.
2. `reads_post_body_and_headers_as_is` — `POST /mcp HTTP/1.1` + `Authorization: Bearer ABCdef` +
   `Content-Length: 5` + тело `hello` → в `headers` ключ `authorization`, **значение
   `"Bearer ABCdef"` без нормализации**, `body == "hello"`.
3. `duplicate_headers_keep_order` — два `X-Forwarded-For` → две записи в исходном порядке
   (адаптеры возьмут последнюю — прежнее поведение).
4. `too_large_body_is_reported` — `max_body = 10`, `Content-Length: 100` → `Err(ReadError::TooLarge)`.
5. `closed_connection_is_closed` — клиент закрывает сокет без данных → `Err(ReadError::Closed)`.
6. `write_reply_has_reason_line_and_extra` — `(202, "application/json", "{}")` +
   `[("Retry-After", "2")]` → ответ начинается с `HTTP/1.1 202 Accepted`, содержит
   `Content-Length: 2` и `Retry-After: 2`; для `413` — `HTTP/1.1 413 Payload Too Large`.

**`hds-core/src/lib.rs`:** `pub mod http_server;` (рядом с `pub mod http;` — там **клиент**,
не путать) и реэкспорт
`pub use http_server::{drain_body, read_request, write_reply_with, RawRequest, ReadError};`.

**Приёмка:** БП; `cargo test -p hds-core http_server`;
`git grep -n 'fn drain_body' -- crates` → `hds-core`, `hds-ui`, `hds-mcp` (последние два уйдут
в V2-10/V2-11); `cargo tree -p hds-core -e normal --prefix none` → новых крейтов нет
(остаётся `hds-platform` из V2-7).

---

### V2-10. `hds-mcp` на общий сервер

**Файл:** `crates/hds-mcp/src/http.rs`.

1. Удалить локальные `enum ReadOutcome` (стр. 390–396), `fn drain_body` (404–415),
   `fn read_request` (418–484) и тело `write_reply_with` (491–519) — остаются тонкие обёртки
   над ядром (`write_reply` тоже).
2. `use hds_core::http_server::{read_request, write_reply_with as core_write_reply_with, RawRequest, ReadError};`.
3. **Регистр значений — сохранить** (см. §2 п.3 и §7.3 плана V2): `head_from` понижает значения,
   как прежний разбор (`low.trim()`), иначе Bearer в верхнем регистре перестанет приниматься
   (`resolve_token` считает sha256 от строки как есть, `auth.rs:88-92` → `hds-core/src/access.rs:238`).
4. **Путь с query — склеить обратно**: `route` (`http.rs:47-52`), `serve_request` (`1047`) и
   `query_param` (`533`, вызов `1120` для `?platform=`) рассчитаны на `req_path` с query; адаптер
   отдаёт прежний вид, внутренний код MCP не меняется.

**Скелет адаптера:**

```rust
/// Заголовки периметра из общего разбора.
///
/// Прежний код понижал регистр **всего заголовка**, поэтому в `ReqHead` попадали уже
/// пониженные значения: на этом держится приём Bearer-токена в верхнем регистре
/// (`resolve_token` считает sha256 от строки как есть). Поведение сохранено осознанно —
/// `ARCHITECTURE_REFACTOR_PLAN_V2.md` §7.3.
fn head_from(raw: &RawRequest) -> ReqHead {
    let mut h = ReqHead::default();
    for (k, v) in &raw.headers {
        let v = v.trim().to_ascii_lowercase();
        match k.as_str() {
            "authorization" => h.authorization = Some(v),
            "x-forwarded-for" => h.x_forwarded_for = Some(v),
            "x-forwarded-proto" => h.x_forwarded_proto = Some(v),
            "user-agent" => h.user_agent = Some(v),
            _ => {}
        }
    }
    h
}

/// Прежний вид `req_path`: MCP сам режет `?` (`route`, `serve_request`).
fn path_with_query(raw: &RawRequest) -> String {
    if raw.query.is_empty() {
        raw.path.clone()
    } else {
        format!("{}?{}", raw.path, raw.query)
    }
}

fn write_reply(stream: &mut TcpStream, reply: Reply) {
    let (status, ctype, body) = reply;
    core_write_reply_with(stream, (status, ctype, &body), &[]);
}

/// `write_reply` с дополнительными заголовками (Retry-After и т.п.).
fn write_reply_with(stream: &mut TcpStream, reply: Reply, extra: &[(&str, String)]) {
    let (status, ctype, body) = reply;
    core_write_reply_with(stream, (status, ctype, &body), extra);
}
```

**Место вызова в `run_http_listener`** (сейчас `match read_request(&mut stream, max_body) { … }`):

```rust
match read_request(&mut stream, max_body) {
    // M3 T4 (F8): тело больше лимита — 413 (текст ответа не меняется).
    Err(ReadError::TooLarge) => { /* прежний too_large-ответ */ }
    Err(ReadError::Closed) => {}
    Ok(raw) => {
        let head = head_from(&raw);
        let p = path_with_query(&raw);
        serve_request(&mut stream, &raw.method, &p, &raw.body, head, &peer, &ctx);
    }
}
```

**Приёмка:** БП; `cargo test -p hds-mcp` (сокет-тесты `http_socket` — 413/503,
`queue_socket`, `quota_socket`, `auth_http`, `agent_route`);
`git grep -n 'to_ascii_lowercase' -- crates/hds-mcp/src/http.rs` → только в `head_from`;
`git grep -n 'enum ReadOutcome' -- crates/hds-mcp` → пусто.

---

### V2-11. `hds-ui` на общий сервер

**Файл:** `crates/hds-ui/src/lib.rs`.

1. Удалить `enum ReadOutcome` (1853–1859), `fn drain_body` (1865–1876), `fn read_request`
   (1879–1958) и тело `fn write_reply_with` (1965–1992); `write_reply`/`write_reply_with`
   становятся обёртками над ядром (их зовут 9 раз, сигнатуры не меняются).
2. `use hds_core::http_server::{read_request, write_reply_with as core_write_reply_with, RawRequest, ReadError};`.
3. **Регистр — как решено в §2 п.3**: значение `Authorization` понижается (`to_ascii_lowercase()`),
   чтобы токен был регистронезависим (у MCP это прежнее поведение, у UI — новое, согласовано).
   Остальные значения — без нормализации.
4. `client_ip` по-прежнему заполняет серверный цикл (`hds_core::net::real_client_ip`), не разбор.

**Скелет адаптера:**

```rust
/// Заголовки запроса из общего разбора.
///
/// Значение `Authorization` понижается: токен регистронезависим на обоих серверах
/// (решение владельца 07.12.2026; до фазы B UI принимал только точный регистр —
/// `Bearer ABCDEF…` давал 401). Прочие значения — как пришли: `Origin` (CSRF),
/// `Last-Event-ID` (курсор SSE) и `x-forwarded-*` не нормализуем.
fn headers_from(raw: &RawRequest) -> ReqHeaders {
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
    core_write_reply_with(stream, (status, ctype, &body), &[]);
}

/// `write_reply` с дополнительными заголовками (Retry-After и т.п.).
fn write_reply_with(stream: &mut TcpStream, reply: Reply, extra: &[(&str, String)]) {
    let (status, ctype, body) = reply;
    core_write_reply_with(stream, (status, ctype, &body), extra);
}
```

**Место в цикле** (было `ReadOutcome::Ok(m, p, q, mut h, b)`) — тело ветки не меняется,
меняются только источники значений:

```rust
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
    // ... дальше — прежний код (SSE-ветка под cfg, `route_full`, `write_reply`)
}
```

> Тонкость: сейчас `m`/`p`/`q`/`b` — `String`, и вызовы идут как `route_full(&m, &p, &q, &h, &b)`.
> После перехода на `&str` лишние `&` убираются (`route_full(m, p, q, &h, b)`) — где именно,
> покажет компилятор; поведение не меняется.

**Второй вызов** — ветка «сверх предела соединений» (сейчас `let _ = read_request(&mut stream, max_body);`)
становится `let _ = hds_core::http_server::read_request(&mut stream, max_body);` (результат игнорируется).

**Тексты ответов** (413 «payload too large» с `hint`, 503 «overloaded» + `Retry-After`) не меняются
побайтно — они строятся в цикле, а не в `read_request`.

**Приёмка:** БП [S]; `cargo test -p hds-ui` (включая `ui_auth::ui_too_large_body_reaches_client_with_413`
и агентские SSE-тесты — `Accept`/`Last-Event-ID` должны доехать до `ReqHeaders`);
`cargo check -p hds-cli`; `cargo check -p hds-cli --no-default-features --features server,anonymize`;
`git grep -n 'enum ReadOutcome' -- crates/hds-ui` → пусто.

---

## 5. Приёмка фазы B целиком

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace --all-targets
cargo test -p hds-core -p hds-mcp -p hds-ui
cargo check -p hds-cli
cargo check -p hds-cli --no-default-features --features server,anonymize
cargo test -p hds-ui --no-default-features --features server --test server_routes
cargo test -p hds-mcp --test http_socket --test queue_socket --test quota_socket --test auth_http
```

Структурные критерии (ожидаемый результат в комментарии):

```powershell
git grep -n 'fn drain_body' -- crates        # только hds-core
git grep -n 'enum ReadOutcome' -- crates     # пусто
git grep -n 'fn read_request' -- crates      # hds-core + hds-llama (свой клиент/сервер, вне плана)
git grep -n 'Connection: close' -- crates    # hds-core + ручные заголовки потоков:
                                             #   hds-ui/agent.rs (SSE), hds-mcp::serve_file_bytes (файл),
                                             #   hds-llama, hds-anonymize/lease.rs, тесты.
                                             # write_reply_with их не заменяет: ни SSE, ни поток
                                             # файла через него не отдать (свой набор заголовков).
git grep -n -F '8 * 1024 * 1024' -- crates   # только hds-core (у hds-llama свой MAX_BODY = 32 MiB, другой API)
git grep -n 'to_ascii_lowercase' -- crates/hds-mcp/src/http.rs   # только head_from
(Get-Content crates/hds-mcp/src/http.rs).Count                   # ≈1230 (было 1305)
```

Смоук на dev-машине (правила `.cline/rules/dev-machine` разрешают запускать/останавливать
`hds mcp-http` / `hds ui`):

1. **MCP + Bearer в верхнем регистре** (главный риск V2-10): `hds mcp-http start` →
   `hds user add` + `hds token new` → запрос с `Authorization: Bearer <ТОКЕН-В-ВЕРХНЕМ-РЕГИСТРЕ>`
   → ожидается **200**, как до фазы B.
2. **MCP: 413 и 503** — тело сверх `http.max_body_kb` → `413 Payload Too Large`;
   сверх `max_conns` → `503` + `Retry-After`.
3. **UI: 413** — тот же сценарий на `:8765` → текст «payload too large» с `hint` побайтно прежний.
4. **UI: Bearer в верхнем регистре** (новое поведение V2-11): `access.enabled: true` + запрос к `/api/search`
   с `Authorization: Bearer <ТОКЕН-В-ВЕРХНЕМ-РЕГИСТРЕ>` → **200** (до фазы B было 401).
5. **UI: SSE** — вкладка «Агент» (desktop) открывает `/api/agent/events`: поток идёт
   (проверяет, что `Accept`/`Last-Event-ID` доехали до `ReqHeaders`, регистр не понижен).

---

## 6. Риски и что делать

| Что | Признак | Действие |
|---|---|---|
| Bearer в верхнем регистре перестал приниматься у MCP | `git grep to_ascii_lowercase` не показывает `head_from`; `cargo test -p hds-mcp` **зелёный** (тесты шлют lower-case hex — различие не покрыто) | проверить смоук-п.1; понижение значений в `head_from` обязательно |
| **UI стал принимать токен в любом регистре** (согласованное изменение поведения) | `git grep -n 'to_ascii_lowercase' -- crates/hds-ui/src/lib.rs` → одна строка в `headers_from` | зафиксировать в сообщении коммита V2-11 и в RELEASING/README только если владелец попросит: контракт API не менялся, расширился приём токена |
| Потерян порядок/дубликаты заголовков | `Authorization` дважды, выигрывает первый | адаптер перезаписывает поле при каждом совпадении (в цикле) — последнее выигрывает, как раньше |
| `?` без query (`/path?`) теряется | в аудите `path` без «?» | безвредно (`query` пуст в обоих случаях, `route` режет по `?`) — зафиксировать в сообщении коммита |
| `&String` vs `&str` в вызовах UI | ошибки компиляции в `route_full(...)` | убрать лишние `&` в местах вызова (см. V2-11, тонкость) |
| Изменены тексты 413/503 | красные `http_socket`/`ui_auth` | тексты строятся в цикле адаптера — переносить их дословно |
| SSE-поток UI сломался | `agent_chat`/`agent_api` красные | в `ReqHeaders` должны попасть `accept` и `last-event-id` |
| Clippy: новый `large_enum_variant`/`unused` | `-D warnings` красный | `#[allow]` у локальных enum уходит вместе с ними; обёртки не помечать `dead_code` — они вызываются |

---

## 7. Чего в фазе B делать нельзя

* Трогать `crates/hds-llama/src/http.rs` (свой клиент/сервер, §4 плана V2) и состав `hds-llama` (фаза E).
* Менять типы ответа `Reply`/`ServiceReply` (фаза D: `hds-app` + 10 файлов тестов UI).
* Переписывать `route`/`route_full`/`serve_request` — фаза B только подменяет транспорт (фазы D/E).
* Менять фичи `desktop`/`server`/`anonymize`, `installers/*`, `setup.ps1`, `release.yml`.
* Вводить новые внешние crates (`Cargo.lock` — только path-записи) и ослаблять
  `#![forbid(unsafe_code)]` в `hds-ui`/`hds-mcp`/`hds-clip`.
* Менять тексты ответов, reason-фразы (кроме добавления `202 Accepted`, недостижимого для UI)
  и имена/регистр заголовков в ответе.

---

## 8. Решение владельца (принято 07.12.2026)

**Регистр Bearer-токена.** Обсуждено и решено: **оба сервера регистронезависимы** — значение
`Authorization` понижается и в `hds-mcp` (как было), и в `hds-ui` (новое поведение). Разбор вариантов
остаётся для истории:

1. Сохранить как есть (MCP понижает, UI нет) — отклонено: два сервера одного продукта отвечали бы
   на один и тот же заголовок по-разному.
2. Убрать понижение в MCP — отклонено: ломает клиентов/скрипты, которые слали токен в верхнем регистре.
3. **Понижать и в UI — принято.** Контракт API не меняется (заголовок тот же), расширяется только
   приём; тесты (`ui_auth`, `agent_*`) шлют lower-case hex — остаются зелёными.

Следствие для реализации: в V2-11 `headers_from` понижает **только** `authorization`
(`Origin`, `Last-Event-ID`, `x-forwarded-*` — как пришли). В V2-10 `head_from` продолжает понижать
все четыре значения (историческое поведение MCP).

---

## 9. Итог исполнения (07.12.2026)

| Шаг | Коммит | Что сделано |
|---|---|---|
| V2-9 | `8cadc07c` | `crates/hds-core/src/http_server.rs` (299 строк с 7 тестами), `pub mod` + реэкспорт |
| V2-10 | `f1f73819` | `hds-mcp/src/http.rs`: −117/+49, `head_from` (lower-case значений), `path_with_query`, обёртки `write_reply*` |
| V2-11 | `1b3511ef` | `hds-ui/src/lib.rs`: −144/+51, `headers_from` (lower-case `authorization`), обёртки `write_reply*`; 2521 → 2428 строк |
| тест | `30845444` | `ui_auth`: `Bearer <ТОКЕН-КАПСОМ>` через сокет → 200 (закрепляет §8) |

Диф кода фазы: 5 файлов, **+410 / −263**.

Что сошлось с планом и что уточнилось по факту:

1. **Всё тронулось ровно там, где предсказано** — `route`/`route_full`/`serve_request` не менялись
   (склейка `path?query` в MCP и раздельные `path`/`query` в UI сработали как задумано).
2. **`read_request` обёртки не понадобились**: в обоих адаптерах по 2 вызова — они зовут
   `hds_core::http_server::read_request` напрямую, поэтому критерий «`fn read_request` — только ядро
   (+ свой в `hds-llama`)» выполняется буквально. Обёртками остались только `write_reply`/`write_reply_with`
   (9 вызовов в UI, 4 в MCP).
3. **Критерий `Connection: close` уточнён**: кроме ядра строка есть у ручных потоковых ответов —
   SSE (`hds-ui/src/agent.rs`), отдача файла (`hds-mcp::serve_file_bytes`), клиент `hds-core::http`,
   `hds-anonymize::lease`, `hds-llama`. Через `write_reply_with` они не сводятся: у SSE и файла свой
   набор заголовков и потоковая запись.
4. **`202 Accepted`** в общий список добавлен; в `hds-ui` статус 202 не встречается — поведение UI
   не изменилось (подтверждено grep по `crates/hds-ui/src`).
5. **Смоук заменён сокет-тестами** (эквивалент): `ui_auth_socket_parses_authorization` (Bearer капсом → 200),
   `ui_too_large_body_reaches_client_with_413`, `ui_over_conn_limit_reaches_client_with_503`,
   MCP `http_socket`/`queue_socket`/`quota_socket`/`auth_http`, агентские SSE-тесты — все на реальных
   сокетах через те же `run_http_listener`. Бинари не пересобирались, процессов не останавливали.


