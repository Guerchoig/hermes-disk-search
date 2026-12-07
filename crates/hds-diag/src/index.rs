//! Проверки индекса, поиска и окружения LLM-ролей.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 10»: часть бывшего `diag.rs` —
//! БД и корни, OCR (tesseract), чат-роль и провайдер, embedding-роль и её
//! контекст, лемматизатор/MPP/реранк через воркер, профиль, аудит, периметр,
//! очередь записи, раскладка установки (`layout`) и путь `which`.
//! Поведение и тексты пунктов не менялись — это механический перенос.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hds_core::config::{self, dig, Config, TypedConfig};
use hds_core::error::{CoreError, Result};
use hds_core::roots::roots_from_cfg;
use hds_core::{db, http, EMB_CONTEXT};
use hds_extract::discover_python;
use serde_json::Value;

use hds_index::Sidecar;

use super::{Check, DIAG_WORKER_IDLE, PROBE_TIMEOUT};

/// Типизированный вид конфига; `None` — разбор не удался (тогда `dig`-фолбэк).
///
/// Диагностика читает конфиг по разу на пункт, поэтому разбор (3,3 мкс) дешевле
/// дублирования ключей и фолбэков по месту.
fn typed(cfg: &Config) -> Option<TypedConfig> {
    TypedConfig::from_value(cfg).ok()
}

/// `embedding.dim` (по умолчанию 1024).
pub(super) fn dim_of(cfg: &Config) -> i64 {
    match typed(cfg) {
        Some(t) => t.embedding().dim,
        None => dig(cfg, "embedding.dim")
            .and_then(|v| v.as_i64())
            .unwrap_or(1024),
    }
}

/// Поиск исполняемого файла в `PATH` (порт `shutil.which` для одного имени).
///
/// Реализация переехала в `hds_core::tools` (`PLAN_DIARIZATION_NEMOTRON.md` W0):
/// тот же поиск нужен `hds-diarize`/`llm_host`, которые не зависят от `hds-index`.
pub use hds_core::tools::which;

/// Стандартные каталоги установки `tesseract` (кроме `PATH`).
///
/// Нужны потому, что службы (`LocalSystem`/LaunchDaemon) стартуют с минимальным
/// `PATH`: `tesseract.exe` из `C:\Program Files\Tesseract-OCR` (машинная
/// установка `UB-Mannheim.TesseractOCR`) в нём отсутствует, и проверка ложно
/// сообщала «не найден» (живой инцидент 15.10.2026, релиз 0.20.1).
#[cfg(windows)]
pub(super) fn standard_tesseract_paths() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(key) {
            v.push(
                PathBuf::from(pf)
                    .join("Tesseract-OCR")
                    .join("tesseract.exe"),
            );
        }
    }
    if let Some(la) = std::env::var_os("LOCALAPPDATA") {
        v.push(
            PathBuf::from(&la)
                .join("Programs")
                .join("Tesseract-OCR")
                .join("tesseract.exe"),
        );
        v.push(
            PathBuf::from(&la)
                .join("Tesseract-OCR")
                .join("tesseract.exe"),
        );
    }
    v
}

#[cfg(not(windows))]
pub(super) fn standard_tesseract_paths() -> Vec<PathBuf> {
    [
        "/opt/homebrew/bin/tesseract",
        "/usr/local/bin/tesseract",
        "/usr/bin/tesseract",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

/// Путь к `tesseract`: `index.ocr_tesseract_cmd` → `PATH` → стандартные каталоги.
pub fn tesseract_exe(cfg: &Config) -> Option<PathBuf> {
    // `index.ocr_tesseract_cmd` — общая секция: типизированный вид, при ошибке — `dig`.
    let configured = match typed(cfg) {
        Some(t) => t.index().ocr_tesseract_cmd.clone(),
        None => dig(cfg, "index.ocr_tesseract_cmd")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    };
    if let Some(cmd) = configured.as_deref() {
        let p = Path::new(cmd.trim());
        if !cmd.trim().is_empty() && p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    // `hds_core::tools::which` сам пробует `.exe` на Windows.
    if let Some(p) = which("tesseract") {
        return Some(p);
    }
    standard_tesseract_paths().into_iter().find(|p| p.is_file())
}

/// `tesseract` доступен (бинарь найден — путь из конфига, `PATH` или стандартный каталог).
pub fn tesseract_ready(cfg: &Config) -> bool {
    tesseract_exe(cfg).is_some()
}

/// Языки OCR из `index.ocr_lang` (`"rus+eng"` → `["rus", "eng"]`).
pub fn ocr_langs(cfg: &Config) -> Vec<String> {
    let raw = match typed(cfg) {
        Some(t) => t.index().ocr_lang.clone(),
        None => dig(cfg, "index.ocr_lang")
            .and_then(|v| v.as_str())
            .unwrap_or("rus+eng")
            .to_string(),
    };
    raw.split('+')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Каталоги `tessdata` в порядке поиска: `index.ocr_tessdata` → рядом с бинарём
/// → пользовательский (как `hds/extractors.py`).
pub fn tessdata_dirs(cfg: &Config, tess: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    let configured = match typed(cfg) {
        Some(t) => t.index().ocr_tessdata.clone(),
        None => dig(cfg, "index.ocr_tessdata")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
    };
    if let Some(d) = configured.as_deref() {
        if !d.trim().is_empty() {
            v.push(PathBuf::from(d.trim()));
        }
    }
    if let Some(dir) = tess.parent() {
        v.push(dir.join("tessdata"));
        // macOS (Homebrew): bin/../share/tessdata
        if let Some(prefix) = dir.parent() {
            v.push(prefix.join("share").join("tessdata"));
        }
    }
    if let Some(la) = std::env::var_os("LOCALAPPDATA") {
        v.push(PathBuf::from(la).join("Tesseract-OCR").join("tessdata"));
    }
    v
}

/// Языковые пакеты из `langs`, отсутствующие во **всех** каталогах `tessdata`.
pub fn missing_langs(cfg: &Config, tess: &Path) -> Vec<String> {
    let dirs = tessdata_dirs(cfg, tess);
    ocr_langs(cfg)
        .into_iter()
        .filter(|lang| {
            !dirs
                .iter()
                .any(|d| d.join(format!("{lang}.traineddata")).is_file())
        })
        .collect()
}

/// Нормализация пути для сравнения (`normcase(normpath())`: общий разделитель + нижний регистр).
pub fn norm_path(s: &str) -> String {
    s.replace('\\', "/").to_lowercase()
}

/// Каталог общего llama-рантайма (`llama_runtime.runtime_dir`): env → LOCALAPPDATA/home.
pub fn runtime_dir() -> PathBuf {
    if let Ok(v) = std::env::var("LLAMA_RUNTIME_DIR") {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    #[cfg(windows)]
    {
        if let Ok(v) = std::env::var("LOCALAPPDATA") {
            if !v.is_empty() {
                return PathBuf::from(v).join("llama-runtime");
            }
        }
        if let Ok(h) = std::env::var("USERPROFILE") {
            return PathBuf::from(h)
                .join("AppData")
                .join("Local")
                .join("llama-runtime");
        }
        PathBuf::from("llama-runtime")
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("llama-runtime")
    }
}

/// Порт `llama_runtime.resolve_model` + `llama_server._abs_model`: путь GGUF роли.
pub fn resolve_model(cfg: &Config, role: &str) -> PathBuf {
    // Рантайм (`hds-llama`) при отсутствии ключа берёт `shared:<role>`; диагностика
    // обязана разрешать так же. Иначе минимальный server-конфиг установщика (без
    // `llm_server.<role>.model`) даёт путь `<state>/<role>` и ложный fail в `hds check`.
    let spec = dig(cfg, &format!("llm_server.{role}.model"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("shared:{role}"));
    if let Some(rest) = spec.strip_prefix("shared:") {
        let r = if rest.trim().is_empty() {
            role
        } else {
            rest.trim()
        };
        let dir = runtime_dir().join("models").join(r);
        if let Some(name) = manifest_file(&dir.join("current.json")) {
            let p = dir.join(&name);
            if p.is_file() {
                return p;
            }
            if let Some(cand) = gguf_files(&dir)
                .into_iter()
                .find(|c| c.file_name().map(|n| n == name.as_str()).unwrap_or(false))
            {
                return cand;
            }
            return dir;
        }
        let ggufs = gguf_files(&dir);
        if ggufs.len() == 1 {
            return ggufs.into_iter().next().unwrap();
        }
        return dir;
    }
    let p = PathBuf::from(&spec);
    if p.is_absolute() {
        p
    } else {
        config::project_root().join(p)
    }
}

/// `*.gguf` в каталоге, отсортированные по имени (порт `sorted(d.glob("*.gguf"))`).
pub(super) fn gguf_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("gguf"))
                        .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    v
}

/// `{"file": …}` из манифеста модели (UTF-8/BOM); `None` — нет/битый.
pub(super) fn manifest_file(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    let v: Value = serde_json::from_str(text).ok()?;
    v.get("file")
        .and_then(|f| f.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

/// Порт пары `(host, port)` роли: `llm_server.host` (127.0.0.1) + `llm_server.<role>.port`.
pub fn role_addr(cfg: &Config, role: &str) -> (String, u16) {
    let host = dig(cfg, "llm_server.host")
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1")
        .to_string();
    let default = match role {
        "chat" => 8010,
        "embedding" => 8011,
        "rerank" => 8012,
        _ => 8010,
    };
    let port = dig(cfg, &format!("llm_server.{role}.port"))
        .and_then(|v| v.as_u64())
        .unwrap_or(default) as u16;
    (host, port)
}

/// Итог пробы роли (как `STATE_*` в `hds/llama_server.py`).
pub enum Probe {
    /// Живой сервер с ожидаемой моделью (наши `/health` + `/props.total_slots`).
    Llama(Value),
    /// Порт занят, но это не ожидаемый сервер (`/props` без `total_slots`/другая модель).
    Foreign,
    /// Никто не слушает.
    Down,
}

/// Порт `llama_server.probe`: `/health`, затем `/props` (сверка `total_slots` и `model_path`).
pub fn probe_role(cfg: &Config, role: &str, timeout: Duration) -> Probe {
    let (host, port) = role_addr(cfg, role);
    let healthy = http::request(&host, port, "GET", "/health", &[], None, timeout)
        .map(|r| (200..300).contains(&r.status))
        .unwrap_or(false);
    if !healthy {
        return Probe::Down;
    }
    let props = match http::request(&host, port, "GET", "/props", &[], None, timeout) {
        Ok(r) if (200..300).contains(&r.status) => r.json().unwrap_or(Value::Null),
        _ => return Probe::Foreign,
    };
    let slots = props
        .get("total_slots")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if slots < 1 {
        return Probe::Foreign;
    }
    let actual = props
        .get("model_path")
        .or_else(|| props.get("model"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !actual.is_empty() {
        let expected = resolve_model(cfg, role);
        if norm_path(actual) != norm_path(&expected.to_string_lossy()) {
            return Probe::Foreign;
        }
    }
    Probe::Llama(props)
}

/// Фактический контекст инстанса из `/props` (`props_context`).
pub fn props_context(props: &Value) -> Option<i64> {
    props
        .get("default_generation_settings")
        .and_then(|d| d.get("n_ctx"))
        .and_then(|v| v.as_i64())
        .or_else(|| props.get("n_ctx").and_then(|v| v.as_i64()))
}

/// Запуск Python-воркера извлечения/лемматизации (`sidecar/hds_extract/worker.py`).
pub(super) fn build_sidecar(root: &Path) -> Result<Sidecar> {
    let py = discover_python(root).ok_or_else(|| {
        CoreError::Other(format!(
            "не найден интерпретатор воркера (sidecar/python или .venv\\Scripts\\python.exe) в {}",
            root.display()
        ))
    })?;
    Sidecar::spawn_with(&py, root, false, DIAG_WORKER_IDLE)
}

/// Проверка БД (пункт 1): `ok`, либо `fail`/`warn` (занята).
///
/// Пишущее соединение (`open_rw`) — пункт должен создать схему на свежей базе
/// и показать фактические PRAGMA (M4 T1: journal_mode/busy_timeout — числа).
pub fn check_db(cfg: &Config) -> Check {
    let path = config::db_abs_path(cfg);
    let opts = db::DbOptions {
        busy_timeout_ms: config::db_busy_timeout_ms(cfg),
        journal_mode: config::db_journal_mode(cfg),
    };
    match db::open_rw(&path, dim_of(cfg), &opts) {
        Ok(conn) => {
            let jm: String = conn
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .unwrap_or_default();
            let bt: i64 = conn
                .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
                .unwrap_or(0);
            Check::new(
                "db",
                "ok",
                format!(
                    "База данных: {} (journal_mode={}, busy_timeout={} мс)",
                    path.display(),
                    jm,
                    bt
                ),
            )
        }
        Err(e) => {
            let es = e.message();
            let locked = es.to_lowercase().contains("locked") && path.exists();
            if locked {
                Check::new(
                    "db",
                    "warn",
                    "База данных занята другим процессом (вероятно, идёт индексация)",
                )
            } else {
                Check::new("db", "fail", format!("База данных недоступна: {es}"))
                    .msg(format!("db_path: {}", path.display()))
                    .fix("Проверьте db_path в config.yaml или перенесите базу (hds db-move).")
            }
        }
    }
}

/// Проверка корней индексации (пункт 2): пусто/нет каталогов — `warn`.
/// M1 (§3.1): показывает «корень → проект», предупреждает о дублях корня.
pub fn check_roots(cfg: &Config) -> Check {
    let roots = roots_from_cfg(cfg);
    if roots.is_empty() {
        return Check::new("roots", "warn", "Корни индексации не заданы")
            .fix("Добавьте диски/папки в config.yaml (index.roots).");
    }
    let missing: Vec<String> = roots
        .iter()
        .filter(|r| !Path::new(&r.path).is_dir())
        .map(|r| r.path.clone())
        .collect();
    if !missing.is_empty() {
        return Check::new(
            "roots",
            "warn",
            format!("Корни индексации не существуют: {}", missing.join(", ")),
        )
        .fix("Поправьте index.roots — укажите существующий диск/папку.");
    }
    let list = roots
        .iter()
        .map(|r| format!("{} → {}", r.path, r.project))
        .collect::<Vec<_>>()
        .join("; ");
    // Один и тот же путь дважды — лишний обход (проекты дублировать можно).
    let mut dup: Vec<String> = Vec::new();
    for (i, r) in roots.iter().enumerate() {
        if roots[..i]
            .iter()
            .any(|x| x.path.eq_ignore_ascii_case(&r.path))
            && !dup.contains(&r.path)
        {
            dup.push(r.path.clone());
        }
    }
    let check = Check::new("roots", "ok", format!("Корни индексации: {list}"));
    if dup.is_empty() {
        check
    } else {
        check.msg(format!("Дубли корней (лишний обход): {}", dup.join(", ")))
    }
}

/// Пункт 3: чат-роль (не критично для поиска).
///
/// M4 §3.1: показываем **фактическое** число слотов (`/props.total_slots`) рядом
/// с настроенным `llm_server.parallel` (с профильным дефолтом, см.
/// `hds_core::config::llm_parallel`); расхождение — warning с числами (резидент
/// поднят со старым конфигом). Занятая/свободная VRAM — в пункте
/// `gpu-observability`.
pub(super) fn check_chat(cfg: &Config) -> Check {
    // `chat.model` — общая секция; умолчание `?` — исторический фолбэк диагностики
    // (у RAG оно другое, поэтому в схеме ключ хранится как `Option`).
    let model = match typed(cfg) {
        Some(t) => t.chat().model_or("?").to_string(),
        None => dig(cfg, "chat.model")
            .and_then(|v| v.as_str())
            .unwrap_or("?")
            .to_string(),
    };
    let configured = hds_core::config::llm_parallel(cfg);
    match probe_role(cfg, "chat", PROBE_TIMEOUT) {
        Probe::Llama(props) => {
            let actual = props
                .get("total_slots")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if actual > 0 && actual != configured {
                Check::new(
                    "chat",
                    "warn",
                    format!(
                        "Чат-сервер отвечает ('{model}'), но слотов {actual}, а настроено \
                         llm_server.parallel: {configured} — резидент поднят со старым конфигом"
                    ),
                )
                .fix(
                    "Перезапустите владельца портов (`llm_host stop`, затем `llm_host run`) \
                     или поправьте llm_server.parallel в config.yaml.",
                )
            } else {
                Check::new(
                    "chat",
                    "ok",
                    format!("Чат-сервер llama.cpp отвечает ('{model}'), слотов {actual}"),
                )
            }
        }
        Probe::Foreign => {
            let port = role_addr(cfg, "chat").1;
            Check::new(
                "chat",
                "warn",
                format!("Порт {port} занят посторонним сервисом (не чат-роль llama-server)"),
            )
            .fix("Освободите порт или смените llm_server.chat.port в config.yaml.")
        }
        Probe::Down => Check::new(
            "chat",
            "warn",
            "Чат-сервер не запущен — ask_my_files без LLM-ответа (только список файлов)",
        )
        .fix("Запустите владельца портов: bin\\llm_host.exe run (или llm-host task)"),
    }
}

/// Пункт 4: embedding-роль (критично для поиска).
pub(super) fn emb_check(cfg: &Config, probe: &Probe) -> Check {
    let model = match typed(cfg) {
        Some(t) => t.embedding().model.clone(),
        None => dig(cfg, "embedding.model")
            .and_then(|v| v.as_str())
            .unwrap_or("text-embedding-bge-m3")
            .to_string(),
    };
    match probe {
        Probe::Llama(_) => Check::new(
            "emb",
            "ok",
            format!("Эмбеддинги: llama-server отвечает ('{model}')"),
        ),
        Probe::Foreign => {
            let port = role_addr(cfg, "embedding").1;
            Check::new(
                "emb",
                "fail",
                format!("Порт {port} занят посторонним сервисом (не роль embedding)"),
            )
            .fix("Освободите порт или смените llm_server.embedding.port в config.yaml.")
        }
        Probe::Down => {
            let path = resolve_model(cfg, "embedding");
            if !path.is_file() {
                Check::new(
                    "emb",
                    "fail",
                    format!("GGUF-модель эмбеддингов не найдена: {}", path.display()),
                )
                .fix("Скачайте модель в общий llama-рантайм или запустите установщик рантайма.")
            } else {
                Check::new("emb", "fail", "Эмбеддинг-сервер llama.cpp не запущен").fix(
                    "Запустите владельца портов: bin\\llm_host.exe run. \
                     Без него поиск работает только по ключевым словам.",
                )
            }
        }
    }
}

/// Пункт 4b: контекст embedding-инстанса меньше `EMB_CONTEXT` → предупреждение.
pub(super) fn emb_ctx_check(probe: &Probe) -> Option<Check> {
    let props = match probe {
        Probe::Llama(p) => p,
        _ => return None,
    };
    let ctx = props_context(props)?;
    if ctx < EMB_CONTEXT {
        Some(
            Check::new(
                "embctx",
                "warn",
                format!(
                    "Эмбеддинг-инстанс запущен с контекстом {ctx} (нужно {EMB_CONTEXT}) — \
                     длинные фрагменты индексируются неполно"
                ),
            )
            .fix(format!(
                "Контекст задаёт llm_server.embedding.ctx_per_slot ({EMB_CONTEXT}): \
                 перезапустите роль, затем переиндексация."
            )),
        )
    } else {
        None
    }
}

/// Пункт 5: Tesseract OCR — бинарь (конфиг / `PATH` / стандартные каталоги) и
/// языковые пакеты `index.ocr_lang`.
pub(super) fn check_ocr(cfg: &Config) -> Check {
    let Some(tess) = tesseract_exe(cfg) else {
        return Check::new(
            "ocr",
            "warn",
            "Tesseract OCR не найден — картинки и сканы без текстового слоя не индексируются",
        )
        .fix(
            "Установите Tesseract с языком 'rus' и укажите index.ocr_tesseract_cmd: \
             winget install --scope machine -e --id UB-Mannheim.TesseractOCR",
        );
    };
    let missing = missing_langs(cfg, &tess);
    if missing.is_empty() {
        return Check::new("ocr", "ok", "Tesseract OCR найден").msg(format!(
            "{}; языки {} ({})",
            tess.display(),
            ocr_langs(cfg).join("+"),
            tessdata_dirs(cfg, &tess)
                .first()
                .map(|d| d.display().to_string())
                .unwrap_or_else(|| "tessdata не найден".to_string()),
        ));
    }
    Check::new(
        "ocr",
        "warn",
        "Tesseract OCR найден, но нет языковых пакетов",
    )
    .msg(format!(
        "нет: {}; искать в: {}",
        missing.join(", "),
        tessdata_dirs(cfg, &tess)
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join("; "),
    ))
    .fix(
        "Положите <lang>.traineddata в каталог tessdata рядом с tesseract(.exe) \
             или укажите index.ocr_tessdata (файлы: github.com/tesseract-ocr/tessdata).",
    )
}

/// Возможности воркера одним запуском: `(normalize, mpp)` (пункты 7c и 8 `diag.run_checks`).
pub(super) fn worker_caps() -> Result<(bool, bool)> {
    let root = config::project_root();
    let sc = build_sidecar(&root)?;
    let caps = sc.capabilities();
    let norm = caps.has("normalize");
    let mpp = caps.has("mpp");
    sc.shutdown();
    Ok((norm, mpp))
}

/// Пункт 7c: лемматизатор (`normalize`).
pub(super) fn check_lemmatizer(has: bool) -> Check {
    if has {
        Check::new(
            "lemmatizer",
            "ok",
            "pymorphy3 установлен — русская морфология в ключевом поиске",
        )
    } else {
        Check::new(
            "lemmatizer",
            "warn",
            "pymorphy3 не установлен — ключевой поиск без русской морфологии",
        )
        .fix("Установите pymorphy3 + pymorphy3-dicts-ru, затем hds reindex-fts.")
    }
}

/// Пункт 8 (`diag.run_checks`): MS Project `.mpp` через mpxj/Java.
pub(super) fn check_mpp(has: bool) -> Check {
    if has {
        Check::new(
            "mpp",
            "ok",
            "mpxj (MS Project) установлен — файлы .mpp индексируются",
        )
    } else {
        Check::new("mpp", "warn", "mpxj/Java нет — файлы .mpp не индексируются")
            .fix("Соберите sidecar с mpxj (installers\\build_sidecar.ps1) или установите Java 11+.")
    }
}

/// Пункт 7d: реранкер (только если включён в конфиге).
pub(super) fn check_rerank(cfg: &Config) -> Option<Check> {
    // `rerank.*` — своя секция: типизированный вид, при ошибке разбора — `dig`.
    let (enabled, url) = match typed(cfg) {
        Some(t) => {
            let r = t.rerank();
            (r.enabled, r.base_url().to_string())
        }
        None => (
            dig(cfg, "rerank.enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            dig(cfg, "rerank.url")
                .and_then(|v| v.as_str())
                .unwrap_or("http://localhost:8012/v1")
                .trim_end_matches('/')
                .to_string(),
        ),
    };
    if !enabled {
        return None;
    }
    let ok = hds_core::embed::split_base(&url)
        .ok()
        .map(|(host, port, _)| {
            http::request(&host, port, "GET", "/health", &[], None, PROBE_TIMEOUT)
                .map(|r| r.status == 200)
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if ok {
        Some(Check::new(
            "rerank",
            "ok",
            "Реранкер (llama-server) отвечает",
        ))
    } else {
        Some(
            Check::new(
                "rerank",
                "warn",
                "rerank.enabled включён, но реранкер не отвечает — ask_my_files без реранкинга",
            )
            .fix("Запустите роль реранкера (владелец портов — llm-host)."),
        )
    }
}

/// Размер файла в МБ (0, если не читается).
pub(super) fn size_mb(p: &Path) -> f64 {
    std::fs::metadata(p)
        .map(|m| m.len() as f64 / 1_048_576.0)
        .unwrap_or(0.0)
}

/// M2 T1 (`PLAN_M2_SERVER_PROFILE.md` §3.1): профиль установки + рекомендации
/// для `server`. Авторизация определяется **только** `access.enabled` — профиль
/// без неё не включает auth, лишь предупреждает (решение заказчика 07.10.2026).
pub(super) fn check_profile(cfg: &Config) -> Check {
    let p = hds_core::config::profile(cfg);
    if !p.is_server() {
        return Check::new("profile", "ok", "профиль установки: desktop").msg(format!(
            "дефолт: состояние рядом с программой, автозапуск AtLogOn — поведение без изменений; \
             каталог состояния: {}",
            hds_core::config::state_dir(cfg).display()
        ));
    }
    // `access.enabled` — общая секция (гейт не привязан к профилю): типизированный
    // вид, при ошибке — `dig`. Секция `ui` проверяется на **наличие**, поэтому
    // остаётся `dig`: типизированный вид заполнил бы её дефолтами.
    let enabled = match typed(cfg) {
        Some(t) => t.access().map(|a| a.enabled).unwrap_or(false),
        None => hds_core::config::dig(cfg, "access.enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };
    let has_ui = hds_core::config::dig(cfg, "ui")
        .and_then(|v| v.as_mapping())
        .map(|m| !m.is_empty())
        .unwrap_or(false);
    let mut msgs = vec![format!(
        "серверный режим: системный каталог состояния ({}), службы без интерактивного входа, headless-UI",
        hds_core::config::state_dir(cfg).display()
    )];
    let mut fixes: Vec<String> = Vec::new();
    let mut status = "ok";
    if !enabled {
        status = "warn";
        msgs.push(
            "access.enabled выключен: MCP/UI открыты без токенов — для сервера включите авторизацию"
                .to_string(),
        );
        fixes.push(
            "access: { enabled: true } + `hds user add --admin` (README_SERVER_MULTIUSER.md)"
                .into(),
        );
    }
    if !has_ui {
        status = "warn";
        msgs.push(
            "секция ui (host/port) не задана: hds ui слушает 127.0.0.1:8765 по умолчанию"
                .to_string(),
        );
        fixes.push(
            "ui: { host: \"127.0.0.1\", port: 8765 } — наружу публикует reverse-proxy".into(),
        );
    }
    let mut c = Check::new("profile", status, "профиль установки: server").msg(msgs.join("; "));
    if !fixes.is_empty() {
        c = c.fix(fixes.join("; "));
    }
    c
}

/// M3 T2: аудит — вкл/выкл (по профилю/ключу), путь и размер JSONL.
pub(super) fn check_audit(cfg: &Config) -> Check {
    if !hds_core::audit::enabled(cfg) {
        return Check::new(
            "audit",
            "ok",
            "аудит выключен (desktop по умолчанию; включается audit.enabled)",
        );
    }
    let path = hds_core::audit::default_path(cfg);
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let max = hds_core::audit::max_mb(cfg);
    Check::new(
        "audit",
        "ok",
        format!(
            "аудит включён: {} ({})",
            path.display(),
            if size >= 1024 * 1024 {
                format!("{:.1} МиБ", size as f64 / 1024.0 / 1024.0)
            } else {
                format!("{} КиБ", size.div_ceil(1024))
            }
        ),
    )
    .msg(format!(
        "JSONL-лог событий доступа; ротация при {max} МБ -> audit.jsonl.1"
    ))
}

/// F8 (T0 M4): «сетевой периметр» — фактическая привязка host (`ui`/`mcp_http`),
/// доверие forwarded-заголовкам и состояние rate-limit. Не-loopback host
/// публикует сервис напрямую (в обход reverse-proxy) — предупреждаем; связка
/// «не-loopback + trusted_proxy» позволяет подделать IP заголовком.
pub(super) fn check_perimeter(cfg: &Config) -> Check {
    // `ui.host` / `mcp_http.host` — общие секции: типизированный вид, при ошибке — `dig`.
    let (ui_host, mcp_host) = match typed(cfg) {
        Some(t) => (t.ui().host.clone(), t.mcp_http().host.clone()),
        None => (
            hds_core::config::dig(cfg, "ui.host")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1")
                .to_string(),
            hds_core::config::dig(cfg, "mcp_http.host")
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1")
                .to_string(),
        ),
    };
    let trusted = hds_core::net::trusted_proxy(cfg);
    let rl_enabled = hds_core::config::dig(cfg, "rate_limit.enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| hds_core::config::profile(cfg).is_server());
    let non_loop = !is_loopback(&ui_host) || !is_loopback(&mcp_host);
    let mut msgs = vec![format!(
        "ui.host={ui_host}, mcp_http.host={mcp_host}; trusted_proxy={trusted}; rate_limit={}",
        if rl_enabled {
            "включён"
        } else {
            "выключен"
        }
    )];
    let mut fixes: Vec<String> = Vec::new();
    let mut status = "ok";
    if non_loop {
        status = "warn";
        msgs.push(format!(
            "host не loopback (ui={ui_host}, mcp={mcp_host}): сервис опубликован напрямую — наружу \
             должен публиковать reverse-proxy с TLS (installers/proxy/), а приложение слушать 127.0.0.1"
        ));
        fixes.push(
            "ui.host/mcp_http.host: \"127.0.0.1\" (наружу — только через reverse-proxy)".into(),
        );
    }
    if trusted && non_loop {
        status = "warn";
        msgs.push(
            "trusted_proxy: true при не-loopback host: клиент может ПОДДЕЛАТЬ IP заголовком \
             X-Forwarded-For (обход IP-лимитов и подмена в аудите)"
                .into(),
        );
        fixes.push(
            "trusted_proxy включать только когда прокси в приватной сети, а прямой доступ к \
             :8787/:8765 закрыт"
                .into(),
        );
    }
    let mut c = Check::new(
        "perimeter",
        status,
        "сетевой периметр (host/trusted_proxy/rate-limit)",
    )
    .msg(msgs.join("; "));
    if !fixes.is_empty() {
        c = c.fix(fixes.join("; "));
    }
    c
}

/// loopback ли адрес (`127.0.0.1`/`localhost`/`::1`).
pub(super) fn is_loopback(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h == "127.0.0.1" || h == "localhost" || h == "::1" || h == "[::1]"
}

/// M4 T3: очередь тяжёлых RAG — как настроена и что показывает фактический
/// статус MCP-процесса (снапшот `<state_dir>/data/mcp-queue.json`, пишется
/// раз в 2 с: глубина, ожидание p50/p95, отказы, «кто кого ждёт»).
///
/// Очередь живёт в процессе `hds mcp-http`, поэтому отсутствие/устаревание
/// снапшота при включённой очереди — это диагноз (MCP не запущен либо поднят
/// старым бинарём), а не «всё хорошо».
pub(super) fn check_queue(cfg: &Config) -> Check {
    let q = hds_core::queue::QueueConfig::from_config(cfg);
    let snap = if q.enabled {
        hds_core::queue::read_snapshot(&hds_core::queue::snapshot_path(cfg))
    } else {
        None
    };
    queue_check(cfg, &q, snap)
}

/// Ядро `check_queue` без файлового ввода-вывода (снапшот передаётся снаружи) —
/// так статусы проверяются юнит-тестами без песочницы.
pub(super) fn queue_check(
    cfg: &Config,
    q: &hds_core::queue::QueueConfig,
    snap: Option<Value>,
) -> Check {
    if !q.enabled {
        return Check::new(
            "queue",
            "ok",
            "очередь тяжёлых RAG выключена (desktop по умолчанию; включается queue.enabled)",
        );
    }
    let path = hds_core::queue::snapshot_path(cfg);
    let mut fixes: Vec<String> = Vec::new();
    if q.wait_timeout_sec >= hds_core::queue::CLIENT_TIMEOUT_SEC {
        fixes.push(format!(
            "queue.wait_timeout_sec < {} (таймаут MCP-клиента): иначе клиент обрывает \
             запрос раньше, чем придёт 503",
            hds_core::queue::CLIENT_TIMEOUT_SEC
        ));
    }
    // F3 (M5 T0.3): рассинхрон слотов чата и лимита исполнения — 5-й
    // пользователь ждал бы при свободном слоте чата.
    let par = hds_core::config::llm_parallel(cfg);
    if par > q.max_inflight as i64 {
        fixes.push(format!(
            "rate_limit.max_inflight ({}) >= llm_server.parallel ({}): лимит исполнения \
             очереди меньше слотов чата — лишние слоты простаивают",
            q.max_inflight, par
        ));
    }
    let configured = format!(
        "очередь включена: политика {}, глубина ожидания ≤ {}, одновременно исполняется ≤ {} \
         (на пользователя ≤ {}), ожидание ≤ {} с",
        q.policy.as_str(),
        q.max_depth,
        q.max_inflight,
        q.max_inflight_per_user,
        q.wait_timeout_sec
    );
    match snap {
        Some(v) => {
            let age = hds_core::queue::snapshot_age_secs(&v).unwrap_or(f64::MAX);
            let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
            let users: Vec<String> = v
                .get("per_user")
                .and_then(|p| p.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|u| {
                            Some(format!(
                                "{}: ждёт {}, исполняет {}",
                                u.get("user")?.as_str()?,
                                u.get("waiting")?.as_u64()?,
                                u.get("executing")?.as_u64()?
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let msg = format!(
                "{configured}; сейчас: исполняется {}, ждёт {}, ожидание p50/p95 {} / {} мс, \
                 отказов (очередь полна) {}, отказов (предел пользователя) {}, таймаутов ожидания {}, \
                 обрывов клиента {}{}",
                n("executing"),
                n("depth"),
                n("wait_p50_ms"),
                n("wait_p95_ms"),
                n("rejected_full"),
                n("rejected_user"),
                n("timeouts"),
                n("aborted"),
                if users.is_empty() {
                    String::new()
                } else {
                    format!("; кто ждёт — {}", users.join(", "))
                }
            );
            if age > hds_core::queue::SNAPSHOT_STALE_SEC {
                Check::new(
                    "queue",
                    "warn",
                    format!("очередь включена, но статус устарел ({age:.0} с назад)"),
                )
                .msg(msg)
                .fix(
                    "Проверьте процесс MCP-http (`hds mcp-http status`/`start`) — снапшот \
                     data/mcp-queue.json должен обновляться каждые 2 с; старый бинарь его не пишет.",
                )
            } else if fixes.is_empty() {
                Check::new(
                    "queue",
                    "ok",
                    format!("очередь тяжёлых RAG ({} с)", age.round()),
                )
                .msg(msg)
            } else {
                Check::new("queue", "warn", "очередь тяжёлых RAG: проверьте настройки")
                    .msg(msg)
                    .fix(fixes.join("; "))
            }
        }
        None => Check::new(
            "queue",
            "warn",
            "очередь тяжёлых RAG включена, но её статус не пишется",
        )
        .msg(format!(
            "{configured}; снапшот {} отсутствует",
            path.display()
        ))
        .fix(if fixes.is_empty() {
            "Запустите MCP-http (`hds mcp-http start`) — снапшот очереди пишет только он."
                .to_string()
        } else {
            format!(
                "Запустите MCP-http (`hds mcp-http start`); {}",
                fixes.join("; ")
            )
        }),
    }
}

/// M5 T1 (§3.2): пункт `chat_provider` — источник RAG-ответа: `local` (чат-роль
/// llm-host) или `remote` (внешний API `chat.base_url`). Для remote без
/// `base_url`/`api_key` — warn (сервер не заработает / ключ не задан);
/// напоминание про анонимизацию (W9) — без неё наружу уходят вопрос и фрагменты.
pub(super) fn check_chat_provider(cfg: &Config) -> Check {
    let provider = hds_core::config::chat_provider(cfg);
    if provider != "remote" {
        return Check::new(
            "chat_provider",
            "ok",
            "чат-роль локальная (llm-host, фасад :8010); provider=remote включается ключом chat.provider",
        );
    }
    let base = hds_core::config::dig(cfg, "chat.base_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let key = hds_core::config::chat_api_key(cfg);
    let mut fixes: Vec<String> = Vec::new();
    if base.is_empty() || !base.starts_with("http://") && !base.starts_with("https://") {
        fixes.push("задайте chat.base_url (внешний OpenAI-совместимый API)".to_string());
    }
    if key.is_empty() || key == "-" {
        fixes.push("задайте chat.api_key (внешний API без ключа — обычно 401)".to_string());
    }
    let msg = format!(
        "чат ВНЕШНИЙ ({base}): RAG-ответ генерирует внешний API; chat-роль llm-host не \
         поднимается (VRAM освобождена). Внимание: вопрос и фрагменты локальных файлов \
         уходят провайдеру как есть — анонимизация ещё не реализована (W9)"
    );
    if fixes.is_empty() {
        Check::new("chat_provider", "ok", "внешний chat-provider (remote)").msg(msg)
    } else {
        Check::new(
            "chat_provider",
            "warn",
            "внешний chat-provider (remote): проверьте настройки",
        )
        .msg(msg)
        .fix(fixes.join("; "))
    }
}

/// Все проверки (композиция; сеть/воркер — здесь, чистые части — отдельно).
/// R1.4 (PLAN_TRANSCRIBE_SERVICE): `index.transcribe` — legacy-ключ. ASR вынесена из конвейера
/// индексации: медиа пропускается как `skipped_media`, тексты медиа даёт только автотранскрибация.
pub fn check_index_transcribe_legacy(cfg: &Config) -> Check {
    let on = match typed(cfg) {
        Some(t) => t.index().transcribe.unwrap_or(false),
        None => dig(cfg, "index.transcribe")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };
    if on {
        Check::new(
            "index-transcribe",
            "warn",
            "ключ index.transcribe устарел и не действует",
        )
        .msg(
            "ASR в индексации отключена: медиа пропускается (skipped_media); тексты медиа даёт \
             только автотранскрибация (`hds transcribe-watch`).",
        )
        .fix(
            "уберите `index.transcribe` из config.yaml (или поставьте false); транскрибацию \
             настраивайте в секции `auto_transcribe`",
        )
    } else {
        Check::new(
            "index-transcribe",
            "ok",
            "ASR в индексации отключена (медиа пропускается)",
        )
    }
}

/// Пункт «тень конфига»: действующий `config.yaml` лежит в корне поставки, а в
/// каталоге состояния есть свой — то есть серверный конфиг **не читается**
/// (`config_path()` отдаёт приоритет корню проекта).
///
/// Живой инцидент 15.10.2026 (релиз 0.20.1): в корне поставки остался
/// desktop-образец `config.yaml` (его создал `setup.ps1`), и серверная установка
/// работала в desktop-режиме — UI без токена, чужая БД, heartbeat «не найден».
/// Тихая деградация — обязан быть `warn`.
pub fn check_config_shadow(cfg: &Config) -> Option<Check> {
    let sys_cfg = config::system_state_dir()?.join("config.yaml");
    if !sys_cfg.is_file() {
        return None;
    }
    let effective = config::config_path();
    if same_path(&effective, &sys_cfg) {
        return None; // действует конфиг каталога состояния — «тени» нет
    }
    let root_cfg = config::project_root().join("config.yaml");
    if !same_path(&effective, &root_cfg) {
        return None; // HDS_CONFIG указывает на третий файл — осознанный выбор
    }
    let sys_server = config::load_from(&sys_cfg)
        .ok()
        .map(|c| config::profile(&c).is_server())
        .unwrap_or(false);
    Some(
        Check::new(
            "config-shadow",
            "warn",
            "Корневой config.yaml перекрывает конфиг каталога состояния",
        )
        .msg(format!(
            "действует {} (profile: {}), а {} ({}) не читается",
            effective.display(),
            if config::profile(cfg).is_server() {
                "server"
            } else {
                "desktop"
            },
            sys_cfg.display(),
            if sys_server { "server" } else { "desktop" },
        ))
        .fix(
            "Удалите/переименуйте корневой config.yaml либо закрепите конфиг явно: \
             HDS_CONFIG=<каталог состояния>\\config.yaml (это делает \
             installers\\install_server.ps1 — для служб и для машины).",
        ),
    )
}

/// Пункт «раскладка установки»: из какой копии запускаются **службы** (сервер) и
/// **задания автозапуска** (настольная установка).
///
/// Зачем (инцидент 16.10.2026): и `binPath` служб, и задания Планировщика хранят
/// **абсолютный** путь к программе. Плоская установка (`<корень>\bin\hds.exe`)
/// после `update.cmd` оставалась на прежних файлах: обновление кладёт новую версию в
/// `app\<ver>` и переключает указатель `app\current`, а пути запуска не менялись.
/// Тихая деградация — обязан быть `warn`.
///
/// `None` — ни служб, ни заданий нет (dev-запуск из репозитория): пункт не печатается.
pub fn check_install_layout() -> Option<Check> {
    let mut roles: Vec<RoleBin> = Vec::new();
    for role in hds_core::service::ROLES {
        if let (Some(root), Some(exe)) = (
            hds_core::service::installed_root_of(role),
            hds_core::service::installed_exe(role),
        ) {
            roles.push(RoleBin {
                role: role.to_string(),
                root,
                exe,
            });
        }
    }
    for (task, exe) in hds_core::service::logon_task_exes() {
        if let Some(root) = hds_core::service::install_root_from_binpath(&exe.display().to_string())
        {
            roles.push(RoleBin {
                role: task,
                root,
                exe,
            });
        }
    }
    layout_check(&roles, &|p| p.is_file())
}

/// Бинарь, записанный за ролью службы: роль, корень установки и путь к бинарю.
pub(super) struct RoleBin {
    pub(super) role: String,
    pub(super) root: PathBuf,
    pub(super) exe: PathBuf,
}

/// Имя бинаря в поставке (`hds.exe` на Windows, `hds` на остальных платформах).
#[cfg(windows)]
pub(super) const EXE_NAME: &str = "hds.exe";
#[cfg(not(windows))]
pub(super) const EXE_NAME: &str = "hds";

/// Решение по раскладке — чистая функция: проверка наличия файла передаётся
/// параметром, поэтому тест не трогает ни SCM, ни файловую систему.
///
/// Сравниваются **каталоги** запуска (`<корень>\app\current\bin`), а не имена файлов:
/// имя зависит от платформы (`hds` / `hds.exe`), а смысл пункта — из какой копии
/// работают роли (красный CI 16.10.2026 на ubuntu: сравнение с `EXE_NAME` давало
/// ложное предупреждение).
pub(super) fn layout_check(bins: &[RoleBin], exists: &dyn Fn(&Path) -> bool) -> Option<Check> {
    let first = bins.first()?;
    let pointer = first.root.join("app").join("current");
    let expected_dir = pointer.join("bin");
    let expected = expected_dir.join(EXE_NAME);
    let versioned_ready = exists(&expected) || exists(&pointer);
    let foreign: Vec<&RoleBin> = bins
        .iter()
        .filter(|b| match b.exe.parent() {
            Some(dir) => !same_path(dir, &expected_dir),
            None => true,
        })
        .collect();
    if versioned_ready && !foreign.is_empty() {
        let list = foreign
            .iter()
            .map(|b| format!("{} -> {}", b.role, b.exe.display()))
            .collect::<Vec<_>>()
            .join(", ");
        return Some(
            Check::new(
                "layout",
                "warn",
                "Раскладка по версиям есть, но службы/задания запускаются не из неё",
            )
            .msg(format!(
                "ожидается {} (указатель app\\current), а записано: {}",
                expected.display(),
                list
            ))
            .fix(
                "Перерегистрируйте роли на активную версию: \
                 `<app\\current>\\bin\\hds.exe` service install <роль> для каждой (сервер) и \
                 повторный запуск `install-server.cmd` из каталога app\\current; задания \
                 автозапуска и ярлык на рабочем столе пересоздайте из app\\current. \
                 Обновление 0.20.3 и новее делает это само (update.cmd).",
            ),
        );
    }
    if versioned_ready {
        return Some(
            Check::new(
                "layout",
                "ok",
                "Раскладка по версиям: запуск из app\\current\\bin",
            )
            .msg(format!(
                "активная версия: {} (обновление и откат подменяют указатель app\\current)",
                expected.display()
            )),
        );
    }
    Some(
        Check::new("layout", "ok", "Простая раскладка: версии ещё не выделены")
            .msg(format!(
                "запуск из {}; каталога app\\current пока нет",
                first.exe.display()
            ))
            .fix(
                "Рабочее состояние: первое обновление создаст app\\<версия>, переведёт на него \
                 службы/задания и оставит прежнюю версию рядом (0.20.3 и новее). Чтобы держать \
                 версии сразу — установка сервера с корнем: `install-server.cmd -Root <машинная папка>`.",
            ),
    )
}

/// Один и тот же файл (по каноническому пути, иначе — по строке).
pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}
