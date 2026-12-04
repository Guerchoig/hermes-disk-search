//! Порт `hds/config.py`: пути проекта, загрузка `config.yaml`, `dig`,
//! `db_abs_path`, атомарная замена файла с ретраями.
//!
//! `PROJECT_ROOT` в Python — каталог репозитория (`dirname(dirname(__file__))`).
//! В Rust крейт лежит в `crates/hds-core`, поэтому корень — `CARGO_MANIFEST_DIR/../..`
//! (тот же приём, что в бинарях `hds-llama`, функция `repo_root`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_yaml::Value;

use crate::error::{CoreError, Result};

/// Имя приложения (маркер `/health` и MCP), как `APP_NAME` в Python.
pub const APP_NAME: &str = "disk-search";

/// Целевой контекст embedding-модели (bge-m3) в llama-роли: `EMB_CONTEXT = 8192`.
pub const EMB_CONTEXT: i64 = 8192;

/// Разобранный `config.yaml` (в Python — `dict`; здесь `serde_yaml::Value`).
///
/// **Типизированный вид** — [`TypedConfig`] (шаг 6 плана): структуры с дефолтами
/// и проверкой ключей. `Value` остаётся ради совместимости: обращения
/// `dig(cfg, "…")` по всему коду переписываются постепенно, а не одним шагом.
pub type Config = Value;

pub mod desktop;
pub mod schema;
pub mod server;

pub use desktop::DesktopConfig;
pub use schema::{
    unknown_top_level, AccessConfig, AgentConfig, ChatConfig, ChunkConfig, DbConfig,
    EmbeddingConfig, HttpConfig, IndexConfig, McpHttpConfig, RerankConfig, RootEntry, SearchConfig,
    UiConfig, WatchConfig, KNOWN_TOP_LEVEL,
};
pub use server::ServerConfig;

/// Корень проекта (`config.yaml`, `sidecar/`, `models/`...).
///
/// Порядок (важно для **поставки**): `HDS_ROOT` → рядом с исполняемым файлом →
/// build-time `CARGO_MANIFEST_DIR/../..` (dev-фолбэк).
///
/// Раньше корень был **только** build-time (путь машины сборки): распакованная на
/// другой машине сборка брала несуществующий `config.yaml`. Теперь корень
/// определяется по расположению `hds.exe`/`llm_host.exe`:
/// `<root>\bin\x.exe` → `<root>`; `target\{debug,release}\x.exe` (в т.ч. `deps\`) →
/// корень репозитория; иначе — каталог самого exe.
pub fn project_root() -> PathBuf {
    if let Some(v) = std::env::var_os("HDS_ROOT") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(r) = root_from_exe(&exe) {
            return lexical_normalize(&r);
        }
    }
    lexical_normalize(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."))
}

/// Корень проекта по пути исполняемого файла (чистая функция — есть тест).
fn root_from_exe(exe: &Path) -> Option<PathBuf> {
    let mut dir = exe.parent()?.to_path_buf();
    // `target\<profile>\deps\x.exe` → `target\<profile>`
    if dir.file_name().map(|n| n == "deps").unwrap_or(false) {
        dir = dir.parent()?.to_path_buf();
    }
    // `<root>\bin\x.exe` → `<root>`
    if dir.file_name().map(|n| n == "bin").unwrap_or(false) {
        return dir.parent().map(|p| p.to_path_buf());
    }
    // `target\{debug,release}\x.exe` → корень репозитория
    let profile = matches!(
        dir.file_name().and_then(|n| n.to_str()),
        Some("debug") | Some("release")
    );
    if profile
        && dir
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n == "target")
            .unwrap_or(false)
    {
        return dir.parent()?.parent().map(|p| p.to_path_buf());
    }
    Some(dir)
}

/// Лексическая нормализация пути (`a/b/../c` → `a/c`) без обращений к ФС.
fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// `HDS_CONFIG` (если задан) или `<проект>/config.yaml` — как `config.config_path()`.
///
/// M2 T2: если конфига в корне проекта нет, а в **системном каталоге состояния**
/// есть (server-поставка) — берём его. `HDS_CONFIG` по-прежнему сильнее всего.
pub fn config_path() -> PathBuf {
    match std::env::var_os("HDS_CONFIG") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => {
            let root_cfg = project_root().join("config.yaml");
            if root_cfg.is_file() {
                return root_cfg;
            }
            if let Some(sys) = system_state_dir() {
                let sys_cfg = sys.join("config.yaml");
                if sys_cfg.is_file() {
                    return sys_cfg;
                }
            }
            root_cfg
        }
    }
}

/// Загрузка конфига по умолчанию (`config_path()`).
pub fn load() -> Result<Config> {
    load_from(&config_path())
}

/// Разобранный `config.yaml` с кэшем на процесс (ключ — путь + `mtime` + размер).
///
/// Зачем: UI/служба спрашивают конфиг на **каждый** запрос, а `config_path()`
/// может смениться между запросами — именно так 15.10.2026 (релиз 0.20.1)
/// живой сервер «переключился» на посторонний `config.yaml` в корне поставки.
/// Кэш держит результат стабильным для одного файла и перечитывает его при
/// правке (mtime/размер) — правки конфига из UI применяются сразу.
pub fn load_cached() -> Result<Config> {
    load_cached_at(None)
}

/// Тип кэша конфига: `(путь, mtime_ns, размер, разобранный конфиг)`.
type ConfigCache = std::sync::Mutex<Option<(PathBuf, u64, u64, Config)>>;

/// [`load_cached`] для конкретного файла (`None` — путь из [`config_path`]).
pub fn load_cached_at(path: Option<&Path>) -> Result<Config> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<ConfigCache> = OnceLock::new();

    let path = path.map(|p| p.to_path_buf()).unwrap_or_else(config_path);
    let meta = std::fs::metadata(&path).ok();
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);

    let cell = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, mt, l, cfg)) = guard.as_ref() {
        if *p == path && *mt == mtime && *l == len {
            return Ok(cfg.clone());
        }
    }
    let cfg = load_from(&path)?;
    *guard = Some((path, mtime, len, cfg.clone()));
    Ok(cfg)
}

/// Загрузка `config.yaml` по конкретному пути (UTF-8/BOM — `utf-8-sig` в Python).
pub fn load_from(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path)?;
    let text = text.trim_start_matches('\u{feff}');
    let v: Value = serde_yaml::from_str(text)?;
    Ok(v)
}

/// `dig(cfg, "index.roots")`: значение по пути через точку (`None` — нет ключа).
///
/// Не-словари на пути (как `isinstance(cur, dict)` в Python) дают `None`.
pub fn dig<'a>(cfg: &'a Value, dotted: &str) -> Option<&'a Value> {
    let mut cur = cfg;
    for part in dotted.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

/// `db_abs_path(cfg)`: `db_path` (по умолчанию `index.db`) относительно
/// **каталога состояния** (`state_dir`; M2 T2): desktop — корень проекта
/// (прежнее поведение), server — системный каталог.
pub fn db_abs_path(cfg: &Config) -> PathBuf {
    // `db_path` — ключ верхнего уровня: типизированный вид, при ошибке — прежний `dig`.
    let raw = match TypedConfig::from_value(cfg) {
        Ok(t) => t.db_path().map(|s| s.to_string()),
        Err(_) => dig(cfg, "db_path")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    };
    let p = PathBuf::from(raw.unwrap_or_else(|| "index.db".to_string()));
    if p.is_absolute() {
        p
    } else {
        state_dir(cfg).join(p)
    }
}

/// Имя системного каталога состояния (`PLAN_M2_SERVER_PROFILE.md` §3.2).
pub const STATE_DIR_NAME: &str = "hermes-disk-search";

/// Системный каталог состояния для server-профиля:
/// Windows — `%ProgramData%\hermes-disk-search`, macOS —
/// `/Library/Application Support/hermes-disk-search`. На прочих платформах —
/// `None` (desktop-поведение).
pub fn system_state_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join(STATE_DIR_NAME))
    }
    #[cfg(target_os = "macos")]
    {
        Some(
            PathBuf::from("/Library")
                .join("Application Support")
                .join(STATE_DIR_NAME),
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        None
    }
}

/// Каталог состояния (M2 T2): где живут `index.db`, `data/` (`access.yaml`,
/// PID, логи).
///
/// Порядок: `HDS_ROOT` переопределяет всё (изоляция тестов/перенос установки) →
/// `server` — системный каталог ([`system_state_dir`]; если та недоступна —
/// корень проекта) → `desktop` — корень проекта (прежнее поведение).
pub fn state_dir(cfg: &Config) -> PathBuf {
    if let Some(v) = std::env::var_os("HDS_ROOT") {
        if !v.is_empty() {
            return lexical_normalize(&PathBuf::from(v));
        }
    }
    if profile(cfg).is_server() {
        if let Some(d) = system_state_dir() {
            return d;
        }
    }
    project_root()
}

/// Инициализация каталога состояния при первом запуске (M2 T2): сам каталог и
/// `data/` (`access.yaml`, PID, логи). Создание идемпотентно.
pub fn ensure_state_dir(cfg: &Config) -> std::io::Result<PathBuf> {
    let d = state_dir(cfg);
    std::fs::create_dir_all(&d)?;
    std::fs::create_dir_all(d.join("data"))?;
    Ok(d)
}

/// Профиль установки (`profile` в config.yaml, план M2 §3.1).
///
/// `desktop` — одиночная машина (дефолт): состояние рядом с программой,
/// автозапуск — задачи Планировщика `AtLogOn`. `server` — серверный режим:
/// системный каталог состояния, службы без интерактивного входа, headless-UI.
/// Сам по себе профиль **не** включает авторизацию — гейт определяется
/// только `access.enabled` (`PLAN_SERVER_MULTIUSER.md`, решения 07.10.2026).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Desktop,
    Server,
}

impl Profile {
    /// Имя профиля (`desktop` | `server`) — для вывода в `hds check`/UI.
    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Desktop => "desktop",
            Profile::Server => "server",
        }
    }

    /// Серверный профиль?
    pub fn is_server(self) -> bool {
        matches!(self, Profile::Server)
    }
}

/// `profile(cfg)`: значение ключа `profile`; неизвестное/отсутствующее — `desktop`.
pub fn profile(cfg: &Config) -> Profile {
    match dig(cfg, "profile").and_then(|v| v.as_str()) {
        Some("server") => Profile::Server,
        _ => Profile::Desktop,
    }
}

/// Типизированный конфиг по профилю (`ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 6»,
/// §2.3 паттерн 2).
///
/// Даёт компилятору имена секций вместо строковых ключей и собирает дефолты в
/// одном месте ([`schema`]). `Config = Value` и [`dig`] при этом сохраняются:
/// переход вызовов `dig(...)` на типизированный вид идёт по шагам, а не разом.
#[derive(Debug, Clone)]
pub enum TypedConfig {
    /// Desktop-профиль: общие секции + `agent` + `anonymize`.
    Desktop(DesktopConfig),
    /// Server-профиль: общие секции + `access` + `audit`/`queue`/`rate_limit`.
    Server(ServerConfig),
}

impl TypedConfig {
    /// Разобрать уже загруженный YAML по профилю (`profile:`).
    ///
    /// Незнакомые секции игнорируются (конфиг эволюционирует), а ошибки типов —
    /// например `index.roots: [{path: 5}]` — возвращаются как [`CoreError::Other`]
    /// с причиной, а не тихо превращаются в «пусто».
    pub fn from_value(cfg: &Config) -> Result<Self> {
        match profile(cfg) {
            Profile::Server => serde_yaml::from_value::<ServerConfig>(cfg.clone())
                .map(TypedConfig::Server)
                .map_err(|e| CoreError::Other(format!("config (server): {e}"))),
            Profile::Desktop => serde_yaml::from_value::<DesktopConfig>(cfg.clone())
                .map(TypedConfig::Desktop)
                .map_err(|e| CoreError::Other(format!("config (desktop): {e}"))),
        }
    }

    /// Загрузить `config.yaml` (как [`load`]) и разобрать типизированно.
    pub fn load() -> Result<Self> {
        Self::from_value(&load()?)
    }

    /// Профиль этого вида.
    pub fn profile(&self) -> Profile {
        match self {
            TypedConfig::Desktop(c) => c.profile(),
            TypedConfig::Server(c) => c.profile(),
        }
    }

    /// `db_path` из конфига (`None` — дефолт `index.db` в `state_dir`).
    pub fn db_path(&self) -> Option<&str> {
        match self {
            TypedConfig::Desktop(c) => c.db_path.as_deref(),
            TypedConfig::Server(c) => c.db_path.as_deref(),
        }
    }

    /// Секция `index:` (общая для обоих профилей).
    pub fn index(&self) -> &IndexConfig {
        match self {
            TypedConfig::Desktop(c) => &c.index,
            TypedConfig::Server(c) => &c.index,
        }
    }

    /// Секция `chunk:` (общая для обоих профилей).
    pub fn chunk(&self) -> &ChunkConfig {
        match self {
            TypedConfig::Desktop(c) => &c.chunk,
            TypedConfig::Server(c) => &c.chunk,
        }
    }

    /// Секция `watch:` (общая для обоих профилей).
    pub fn watch(&self) -> &WatchConfig {
        match self {
            TypedConfig::Desktop(c) => &c.watch,
            TypedConfig::Server(c) => &c.watch,
        }
    }

    /// Секция `db:` (общая для обоих профилей).
    pub fn db(&self) -> &DbConfig {
        match self {
            TypedConfig::Desktop(c) => &c.db,
            TypedConfig::Server(c) => &c.db,
        }
    }

    /// Секция `embedding:` (общая для обоих профилей).
    pub fn embedding(&self) -> &EmbeddingConfig {
        match self {
            TypedConfig::Desktop(c) => &c.embedding,
            TypedConfig::Server(c) => &c.embedding,
        }
    }

    /// Секция `search:` (общая для обоих профилей).
    pub fn search(&self) -> &SearchConfig {
        match self {
            TypedConfig::Desktop(c) => &c.search,
            TypedConfig::Server(c) => &c.search,
        }
    }

    /// Секция `chat:` (общая для обоих профилей).
    pub fn chat(&self) -> &ChatConfig {
        match self {
            TypedConfig::Desktop(c) => &c.chat,
            TypedConfig::Server(c) => &c.chat,
        }
    }

    /// Секция `rerank:` (общая для обоих профилей).
    pub fn rerank(&self) -> &RerankConfig {
        match self {
            TypedConfig::Desktop(c) => &c.rerank,
            TypedConfig::Server(c) => &c.rerank,
        }
    }

    /// Секция `ui:` (общая для обоих профилей).
    pub fn ui(&self) -> &UiConfig {
        match self {
            TypedConfig::Desktop(c) => &c.ui,
            TypedConfig::Server(c) => &c.ui,
        }
    }

    /// Секция `mcp_http:` (общая для обоих профилей).
    pub fn mcp_http(&self) -> &McpHttpConfig {
        match self {
            TypedConfig::Desktop(c) => &c.mcp_http,
            TypedConfig::Server(c) => &c.mcp_http,
        }
    }

    /// Секция `http:` — пределы HTTP-сервера UI/MCP (общая для обоих профилей).
    pub fn http(&self) -> &HttpConfig {
        match self {
            TypedConfig::Desktop(c) => &c.http,
            TypedConfig::Server(c) => &c.http,
        }
    }

    /// Ключ `trusted_proxy` верхнего уровня (дефолт `false` — заголовки прокси
    /// игнорируются, см. `hds_core::net`).
    pub fn trusted_proxy(&self) -> bool {
        match self {
            TypedConfig::Desktop(c) => c.trusted_proxy,
            TypedConfig::Server(c) => c.trusted_proxy,
        }
    }

    /// Секция `access:` — `None`, если секции нет (гейт выключен).
    ///
    /// У server-вида секция есть всегда (у структуры дефолт), у desktop — только
    /// если записана: `access.enabled` не привязан к профилю.
    pub fn access(&self) -> Option<&AccessConfig> {
        match self {
            TypedConfig::Desktop(c) => c.access.as_ref(),
            TypedConfig::Server(c) => Some(&c.access),
        }
    }

    /// Секция `agent:` — `None`, если секции нет.
    ///
    /// Ключ читается независимо от профиля (`hds-mcp::agent`), поэтому серверный вид
    /// его тоже разбирает — значение совпадает с прежним `dig`.
    pub fn agent(&self) -> Option<&AgentConfig> {
        match self {
            TypedConfig::Desktop(c) => c.agent.as_ref(),
            TypedConfig::Server(c) => c.agent.as_ref(),
        }
    }
}

/// Дефолт `db.busy_timeout_ms` (ожидание блокировки SQLite) по профилю (M4 §3.4).
///
/// `server` — 5000 мс (читатель не должен висеть на писателе дольше SLA-бюджета);
/// `desktop` — 30000 мс (прежнее зашитое значение `connect`, поведение M3).
pub fn db_busy_timeout_default(p: Profile) -> i64 {
    if p.is_server() {
        5000
    } else {
        30_000
    }
}

/// `db.busy_timeout_ms`: ожидание блокировки SQLite, мс (M4 T1).
pub fn db_busy_timeout_ms(cfg: &Config) -> i64 {
    // Секция `db:` — общая: типизированный вид, при ошибке разбора — прежний `dig`.
    match TypedConfig::from_value(cfg) {
        Ok(t) => t.db().busy_timeout_ms(t.profile()),
        Err(_) => dig(cfg, "db.busy_timeout_ms")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(|| db_busy_timeout_default(profile(cfg)))
            .max(0),
    }
}

/// Дефолт `db.read_only_conns` по профилю (M4 §3.4).
///
/// `server` — true: читатели (MCP/UI/CLI-поиск) открывают БД read-only, писатель —
/// только конвейер индексации/watcher. `desktop` — false (прежнее поведение).
pub fn db_read_only_conns_default(p: Profile) -> bool {
    p.is_server()
}

/// `db.read_only_conns`: открывать читателям БД в read-only режиме.
pub fn db_read_only_conns(cfg: &Config) -> bool {
    match TypedConfig::from_value(cfg) {
        Ok(t) => t.db().read_only_conns(t.profile()),
        Err(_) => dig(cfg, "db.read_only_conns")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| db_read_only_conns_default(profile(cfg))),
    }
}

/// Дефолт `llm_server.parallel` (слоты чата) по профилю (M4 §3.1).
///
/// `server` — 5 (цель SLA: 5 одновременных `ask_my_files`); `desktop` — 1
/// (прежнее поведение). Правило то же, что в `hds-llama::config::build`:
/// явное значение в YAML сильнее дефолта.
pub fn llm_parallel_default(p: Profile) -> i64 {
    if p.is_server() {
        5
    } else {
        1
    }
}

/// `llm_server.parallel`: число слотов чата (для диагностик/UI).
pub fn llm_parallel(cfg: &Config) -> i64 {
    dig(cfg, "llm_server.parallel")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| llm_parallel_default(profile(cfg)))
        .max(1)
}

/// `chat.provider`: `local` (дефолт) | `remote` (M5 §3.2, контракт —
/// `PLAN_M4_CONCURRENCY_SLA.md` §3.5). Неизвестное значение → `local`.
pub fn chat_provider(cfg: &Config) -> String {
    // `chat.provider` — общая секция: типизированный вид (нормализация та же),
    // при ошибке разбора — прежний `dig`.
    if let Ok(t) = TypedConfig::from_value(cfg) {
        return t.chat().provider().to_string();
    }
    let v = dig(cfg, "chat.provider")
        .and_then(|v| v.as_str())
        .unwrap_or("local")
        .trim()
        .to_ascii_lowercase();
    if v == "remote" {
        v
    } else {
        "local".to_string()
    }
}

/// `chat.api_key` — Bearer-токен внешнего API (только `provider: remote`).
/// `-` — явное «без ключа». В диагностиках не печатать (секрет).
pub fn chat_api_key(cfg: &Config) -> String {
    let raw = match TypedConfig::from_value(cfg) {
        Ok(t) => t.chat().api_key.clone(),
        Err(_) => dig(cfg, "chat.api_key")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
    };
    raw.unwrap_or_default().trim().to_string()
}

/// `db.journal_mode`: режим журнала, который писатель (`open_rw`) ставит PRAGMA'ой.
///
/// Дефолт `wal` (порт Python). WAL персистентен в файле базы — read-only читатели
/// наследуют его и сами PRAGMA не ставят. Бэкап — только `VACUUM INTO`/`.backup`
/// (копировать файлы WAL «на горячую» нельзя — пометка для Э10).
pub fn db_journal_mode(cfg: &Config) -> String {
    match TypedConfig::from_value(cfg) {
        Ok(t) => t.db().journal_mode(),
        Err(_) => dig(cfg, "db.journal_mode")
            .and_then(|v| v.as_str())
            .unwrap_or("wal")
            .to_string(),
    }
}

/// Атомарная замена файла с ретраями на `PermissionError` (как `config.replace_file`).
///
/// Windows: UI читает `config.yaml` каждые 2 с из соседнего потока, а `os.replace`
/// (CRT) не передаёт `FILE_SHARE_DELETE` — поэтому нужны ретраи.
pub fn replace_file(src: &Path, dst: &Path) -> Result<()> {
    replace_file_opts(src, dst, 20, Duration::from_millis(50))
}

/// `replace_file` с настраиваемыми попытками/паузой (для тестов).
pub fn replace_file_opts(src: &Path, dst: &Path, attempts: u32, delay: Duration) -> Result<()> {
    let attempts = attempts.max(1);
    for i in 0..attempts {
        match std::fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e) if i + 1 < attempts && is_permission(&e) => {
                std::thread::sleep(delay);
            }
            Err(e) => return Err(CoreError::Io(e)),
        }
    }
    unreachable!("цикл возвращает результат на последней попытке")
}

fn is_permission(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied
}

#[cfg(test)]
mod typed_tests {
    use super::*;

    fn yaml(s: &str) -> Config {
        serde_yaml::from_str(s).expect("yaml")
    }

    /// Профиль выбирает вариант: по умолчанию desktop, `profile: server` — server.
    #[test]
    fn profile_routes_typed_variant() {
        assert!(matches!(
            TypedConfig::from_value(&yaml("{}")).expect("cfg"),
            TypedConfig::Desktop(_)
        ));
        assert!(matches!(
            TypedConfig::from_value(&yaml("profile: server")).expect("cfg"),
            TypedConfig::Server(_)
        ));
    }

    /// Дефолты типизированного вида совпадают с историческими фолбэками `dig(...)`.
    #[test]
    fn typed_defaults_match_legacy_helpers() {
        let empty = yaml("{}");
        let d = TypedConfig::from_value(&empty).expect("desktop");
        assert_eq!(
            d.db().busy_timeout_ms(d.profile()),
            db_busy_timeout_ms(&empty)
        );
        assert_eq!(d.db().journal_mode(), db_journal_mode(&empty));
        assert_eq!(
            d.db().read_only_conns(d.profile()),
            db_read_only_conns(&empty)
        );
        assert_eq!(
            d.db().busy_timeout_ms(d.profile()),
            30_000,
            "desktop-дефолт"
        );

        let srv = yaml("profile: server");
        let s = TypedConfig::from_value(&srv).expect("server");
        assert_eq!(
            s.db().busy_timeout_ms(s.profile()),
            db_busy_timeout_ms(&srv)
        );
        assert_eq!(
            s.db().read_only_conns(s.profile()),
            db_read_only_conns(&srv)
        );
        assert_eq!(s.db().busy_timeout_ms(s.profile()), 5_000, "server-дефолт");
        assert!(
            s.db().read_only_conns(s.profile()),
            "server читает БД read-only"
        );
    }

    /// Явные значения читаются из YAML и нормализуются как раньше.
    #[test]
    fn typed_reads_explicit_values() {
        let cfg = yaml(
            "profile: server\n\
             db_path: D:/x/index.db\n\
             db:\n  busy_timeout_ms: 1234\n  journal_mode: DELETE\n  read_only_conns: false\n\
             index:\n  clip: false\n\
             embedding:\n  dim: 768\n\
             access:\n  enabled: true\n\
             chat:\n  provider: REMOTE\n  max_context_chars: 9000\n",
        );
        let t = TypedConfig::from_value(&cfg).expect("typed");
        assert_eq!(t.db_path(), Some("D:/x/index.db"));
        assert_eq!(t.db().busy_timeout_ms(t.profile()), 1234);
        assert_eq!(t.db().journal_mode(), "DELETE");
        assert!(!t.db().read_only_conns(t.profile()));
        assert!(!t.index().clip);
        match t {
            TypedConfig::Server(s) => {
                assert_eq!(s.embedding.dim, 768);
                assert!(s.access.enabled, "access — только server");
                assert_eq!(s.chat.provider(), "remote", "провайдер нормализуется");
                assert_eq!(s.chat.max_context_chars, 9000);
            }
            other => panic!("ожидался server, получено {other:?}"),
        }
    }

    /// Шаг 6 (продолжение): `mcp_http`, `index.max_file_mb` и «чужие» для профиля
    /// секции читаются так же, как прежние `dig(...)`.
    #[test]
    fn typed_mcp_http_and_gates_match_dig() {
        let empty = yaml("{}");
        let d = TypedConfig::from_value(&empty).expect("desktop");
        assert_eq!(d.ui().host, "127.0.0.1");
        assert_eq!(d.ui().port, 8765);
        assert_eq!(d.embedding().dim, 1024);
        assert_eq!(d.chat().base_url, "http://127.0.0.1:8010/v1");
        assert_eq!(d.mcp_http().host, "127.0.0.1");
        assert_eq!(d.mcp_http().port, 8787);
        assert_eq!(d.mcp_http().path, "/mcp");
        assert_eq!(d.mcp_http().start_timeout, 30);
        assert_eq!(d.index().max_file_mb, 200);
        assert!(d.access().is_none(), "секции нет — гейт выключен");
        assert!(d.agent().is_none());

        let cfg = yaml(
            "mcp_http:\n  host: 0.0.0.0\n  port: 9001\n  path: api/mcp\n  start_timeout: 5\n\
             index:\n  max_file_mb: 50\n\
             access:\n  enabled: true\n\
             agent:\n  enabled: true\n",
        );
        let t = TypedConfig::from_value(&cfg).expect("desktop");
        assert_eq!(
            t.mcp_http().host.as_str(),
            dig(&cfg, "mcp_http.host").and_then(|v| v.as_str()).unwrap(),
        );
        assert_eq!(
            t.mcp_http().port as u64,
            dig(&cfg, "mcp_http.port").and_then(|v| v.as_u64()).unwrap(),
        );
        assert_eq!(
            t.mcp_http().start_timeout,
            dig(&cfg, "mcp_http.start_timeout")
                .and_then(|v| v.as_u64())
                .unwrap(),
        );
        assert_eq!(t.mcp_http().path, "api/mcp", "путь хранится как записан");
        assert_eq!(t.index().max_file_mb, 50);
        // Гейт доступа не привязан к профилю: desktop-конфиг с `access.enabled`
        // обязан его видеть ровно как `dig` (иначе UI сам себя «открыл» бы).
        assert_eq!(
            t.access().map(|a| a.enabled).unwrap_or(false),
            dig(&cfg, "access.enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        );
        assert!(t.access().map(|a| a.enabled).unwrap_or(false));
        assert!(t.agent().map(|a| a.enabled).unwrap_or(false));

        // server-вид: `agent.enabled` тоже разбирается (`hds-mcp` спрашивает его
        // до всякой проверки профиля).
        let s = TypedConfig::from_value(&yaml(
            "profile: server\nagent:\n  enabled: true\naccess:\n  enabled: true\n",
        ))
        .expect("server");
        assert!(s.agent().map(|a| a.enabled).unwrap_or(false));
        assert!(s.access().map(|a| a.enabled).unwrap_or(false));
    }

    /// Шаг 6 (парсеры доменов): `search.*`, `rerank.*`, бюджеты `chat.*`,
    /// `index.clip` и `embedding.*` типизированного вида совпадают с прежними
    /// `dig`-фолбэками на **реальном** шаблоне `config.example.yaml`.
    ///
    /// Шаблон — не один YAML-документ: в нём два профиля под маркерами
    /// (`hds config init` их рендерит). Тест берёт desktop-половину — до
    /// `# === SERVER ONLY ===`; плейсхолдеры `${…}` живут только в серверной.
    #[test]
    fn typed_search_rerank_chat_match_dig_on_example() {
        let tpl = include_str!("../../../../config.example.yaml");
        let desktop = tpl
            .split("# === SERVER ONLY ===")
            .next()
            .expect("desktop half");
        let cfg: Config = serde_yaml::from_str(desktop).expect("desktop-половина шаблона");
        let t = TypedConfig::from_value(&cfg).expect("typed");

        let dig_i = |k: &str, d: i64| dig(&cfg, k).and_then(|v| v.as_i64()).unwrap_or(d);
        let dig_f = |k: &str, d: f64| dig(&cfg, k).and_then(|v| v.as_f64()).unwrap_or(d);

        // `search.*` — RRF и сниппеты (домен `hds-search::Rrf`).
        let s = t.search();
        assert_eq!(s.vec_k as i64, dig_i("search.vec_k", 40));
        assert_eq!(s.fts_k as i64, dig_i("search.fts_k", 40));
        assert_eq!(s.rrf_k, dig_i("search.rrf_k", 60));
        assert_eq!(s.fts_weight, dig_f("search.fts_weight", 1.0));
        assert_eq!(s.vec_weight, dig_f("search.vec_weight", 1.0));
        assert_eq!(s.clip_weight, dig_f("search.clip_weight", 1.0));
        assert_eq!(s.snippet_chars as i64, dig_i("search.snippet_chars", 500));

        // `index.clip` / `embedding.*` (домены `hds-clip`, `hds-index::embed`).
        assert_eq!(
            t.index().clip,
            dig(&cfg, "index.clip")
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
        );
        let e = t.embedding();
        assert_eq!(
            e.base_url,
            dig(&cfg, "embedding.base_url")
                .and_then(|v| v.as_str())
                .unwrap_or("http://127.0.0.1:8011/v1")
        );
        assert_eq!(
            e.model,
            dig(&cfg, "embedding.model")
                .and_then(|v| v.as_str())
                .unwrap_or("text-embedding-bge-m3")
        );
        assert_eq!(e.batch_size, dig_i("embedding.batch_size", 64));
    }

    /// Шаг 6 (продолжение): `rerank.*` и бюджеты `chat.*` — тот же паритет с
    /// `dig` на реальном шаблоне (дефолты — `RerankConfig`/`ChatConfig`).
    #[test]
    fn typed_rerank_and_chat_match_dig_on_example() {
        let tpl = include_str!("../../../../config.example.yaml");
        let desktop = tpl
            .split("# === SERVER ONLY ===")
            .next()
            .expect("desktop half");
        let cfg: Config = serde_yaml::from_str(desktop).expect("desktop-половина шаблона");
        let t = TypedConfig::from_value(&cfg).expect("typed");
        let dig_i = |k: &str, d: i64| dig(&cfg, k).and_then(|v| v.as_i64()).unwrap_or(d);
        let dig_f = |k: &str, d: f64| dig(&cfg, k).and_then(|v| v.as_f64()).unwrap_or(d);

        // `rerank.*` — реранкер `ask_my_files`.
        let r = t.rerank();
        assert_eq!(
            r.enabled,
            dig(&cfg, "rerank.enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        );
        assert_eq!(
            r.base_url(),
            dig(&cfg, "rerank.url")
                .and_then(|v| v.as_str())
                .unwrap_or("http://localhost:8012/v1")
                .trim_end_matches('/')
        );
        assert_eq!(
            r.model,
            dig(&cfg, "rerank.model")
                .and_then(|v| v.as_str())
                .unwrap_or("bge-reranker-v2-m3")
        );
        assert_eq!(r.timeout, dig_i("rerank.timeout", 30));
        assert_eq!(r.max_latency, dig_f("rerank.max_latency", 15.0));

        // `chat.*` — бюджеты ответа RAG (`hds-search::rag`).
        let c = t.chat();
        assert_eq!(
            c.base_url,
            dig(&cfg, "chat.base_url")
                .and_then(|v| v.as_str())
                .unwrap_or("http://127.0.0.1:8010/v1")
        );
        assert_eq!(c.max_context_chars, dig_i("chat.max_context_chars", 14_000));
        assert_eq!(
            c.model_or("qwen3.5-9b"),
            dig(&cfg, "chat.model")
                .and_then(|v| v.as_str())
                .unwrap_or("qwen3.5-9b")
        );
        assert_eq!(c.temperature(), dig_f("chat.temperature", 0.2));
        assert_eq!(
            c.thinking(),
            dig(&cfg, "chat.thinking")
                .and_then(|v| v.as_str())
                .unwrap_or("off")
        );
        assert_eq!(c.timeout_secs(), dig_i("chat.timeout", 240).max(1) as u64);
        assert_eq!(
            c.rag_max_tokens(),
            dig(&cfg, "chat.rag_max_tokens")
                .or_else(|| dig(&cfg, "chat.max_tokens"))
                .and_then(|v| v.as_i64())
                .unwrap_or(600)
        );
    }

    /// Этап 3 (парсеры доменов): `http.*`, `trusted_proxy`, `access.token_ttl_days`,
    /// `index.ffmpeg_cmd`/CLIP-пути — паритет с `dig` (шаблон + явные значения).
    #[test]
    fn typed_http_trusted_proxy_and_paths_match_dig() {
        let tpl = include_str!("../../../../config.example.yaml");
        let desktop = tpl
            .split("# === SERVER ONLY ===")
            .next()
            .expect("desktop half");
        let cfg: Config = serde_yaml::from_str(desktop).expect("desktop-половина шаблона");
        let t = TypedConfig::from_value(&cfg).expect("typed");

        // В шаблоне секции `http:` нет — действуют прежние фолбэки `net.rs`.
        assert_eq!(t.http().max_body_kb, 512);
        assert_eq!(t.http().max_conns, 32);
        assert_eq!(t.http().read_timeout_sec, 30);
        assert_eq!(
            t.trusted_proxy(),
            dig(&cfg, "trusted_proxy")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        );

        // Явные значения читаются ровно как `dig`.
        let cfg = yaml(
            "trusted_proxy: true\n\
             http:\n  max_body_kb: 64\n  max_conns: 8\n  read_timeout_sec: 5\n\
             access:\n  enabled: true\n  token_ttl_days: 7\n\
             index:\n  ffmpeg_cmd: \"C:/ffmpeg/bin/ffmpeg.exe\"\n\
             \x20 clip_vision_model: \"D:/m/vision.onnx\"\n\
             \x20 clip_text_model: \"D:/m/text.onnx\"\n\
             \x20 clip_tokenizer: \"D:/m/tokenizer.json\"\n",
        );
        let t = TypedConfig::from_value(&cfg).expect("typed");
        assert!(t.trusted_proxy());
        assert_eq!(t.http().max_body_kb, 64);
        assert_eq!(t.http().max_conns, 8);
        assert_eq!(t.http().read_timeout_sec, 5);
        assert_eq!(t.access().and_then(|a| a.token_ttl_days), Some(7));
        let i = t.index();
        assert_eq!(
            i.ffmpeg_cmd.as_deref(),
            dig(&cfg, "index.ffmpeg_cmd").and_then(|v| v.as_str())
        );
        assert_eq!(
            i.clip_vision_model.as_deref(),
            dig(&cfg, "index.clip_vision_model").and_then(|v| v.as_str())
        );
        assert_eq!(
            i.clip_text_model.as_deref(),
            dig(&cfg, "index.clip_text_model").and_then(|v| v.as_str())
        );
        assert_eq!(
            i.clip_tokenizer.as_deref(),
            dig(&cfg, "index.clip_tokenizer").and_then(|v| v.as_str())
        );

        // Пустой конфиг: прокси не доверяем, секции `access` нет, `http` — дефолты.
        let empty = TypedConfig::from_value(&yaml("{}")).expect("typed");
        assert!(!empty.trusted_proxy());
        assert!(empty.access().is_none());
        assert_eq!(
            (empty.http().max_body_kb, empty.http().max_conns),
            (512, 32)
        );
    }

    /// `index.roots` в обеих формах: разбор паритетен `roots::roots_from_cfg`.
    #[test]
    fn typed_roots_parse_both_forms_and_match_legacy() {
        let cfg = yaml(
            "index:\n  roots:\n    - \"E:\\\\Archive\"\n\
             \x20   - { path: \"D:\\\\Work\\\\Sales\", project: \"Sales\" }\n",
        );
        let t = TypedConfig::from_value(&cfg).expect("typed");
        let entries = &t.index().roots;
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].path(), "E:\\Archive");
        assert_eq!(entries[0].project(), None, "проект по умолчанию — из пути");
        assert_eq!(entries[1].project(), Some("Sales"));

        let legacy = crate::roots::roots_from_cfg(&cfg);
        assert_eq!(legacy.len(), entries.len());
        for (l, e) in legacy.iter().zip(entries.iter()) {
            assert_eq!(l.path, e.path());
        }
        assert_eq!(legacy[1].project, "Sales", "явный проект доезжает как есть");
    }

    /// Этап 2 (парсеры доменов): `index.*` (пределы/чанки/OCR/`transcribe`),
    /// `chunk.*` и `watch.*` — паритет с `dig` на реальном шаблоне.
    #[test]
    fn typed_index_chunk_watch_match_dig_on_example() {
        let tpl = include_str!("../../../../config.example.yaml");
        let desktop = tpl
            .split("# === SERVER ONLY ===")
            .next()
            .expect("desktop half");
        let cfg: Config = serde_yaml::from_str(desktop).expect("desktop-половина шаблона");
        let t = TypedConfig::from_value(&cfg).expect("typed");

        let dig_u = |k: &str, d: u64| dig(&cfg, k).and_then(|v| v.as_u64()).unwrap_or(d);
        let dig_i = |k: &str, d: i64| dig(&cfg, k).and_then(|v| v.as_i64()).unwrap_or(d);
        let dig_b = |k: &str, d: bool| dig(&cfg, k).and_then(|v| v.as_bool()).unwrap_or(d);
        let dig_s = |k: &str, d: &str| {
            dig(&cfg, k)
                .and_then(|v| v.as_str())
                .unwrap_or(d)
                .to_string()
        };

        let idx = t.index();
        assert_eq!(idx.max_file_mb, dig_u("index.max_file_mb", 200));
        assert_eq!(idx.max_media_mb, dig_u("index.max_media_mb", 2500));
        assert_eq!(idx.max_chunks, dig_u("index.max_chunks", 3000));
        assert_eq!(idx.clip, dig_b("index.clip", true));
        assert_eq!(idx.ocr_lang, dig_s("index.ocr_lang", "rus+eng"));
        // Ключи-опции: `None` тогда и только тогда, когда ключа нет.
        assert_eq!(
            idx.ocr_tesseract_cmd.as_deref(),
            dig(&cfg, "index.ocr_tesseract_cmd").and_then(|v| v.as_str())
        );
        assert_eq!(
            idx.ocr_tessdata.as_deref(),
            dig(&cfg, "index.ocr_tessdata").and_then(|v| v.as_str())
        );
        assert_eq!(
            idx.transcribe,
            dig(&cfg, "index.transcribe").and_then(|v| v.as_bool()),
            "строковый `index.transcribe` — устаревший ключ, умолчание решает потребитель"
        );

        let ch = t.chunk();
        assert_eq!(ch.size, dig_u("chunk.size", 800));
        assert_eq!(ch.overlap, dig_i("chunk.overlap", 120));

        let w = t.watch();
        assert_eq!(w.debounce_seconds, dig_u("watch.debounce_seconds", 8));
        assert_eq!(w.max_stable_wait, dig_u("watch.max_stable_wait", 120));
        assert_eq!(
            w.reconcile_on_start,
            dig_b("watch.reconcile_on_start", true)
        );
    }

    /// Дефолты доменных секций на пустом конфиге — исторические `dig`-фолбэки
    /// (`search`/`rerank`/бюджеты `chat`), которые раньше стояли по месту.
    #[test]
    fn typed_domain_defaults_match_legacy_fallbacks() {
        let empty = yaml("{}");
        let t = TypedConfig::from_value(&empty).expect("typed");

        let r = t.rerank();
        assert!(!r.enabled, "реранк по умолчанию выключен");
        assert_eq!(r.base_url(), "http://localhost:8012/v1");
        assert_eq!(r.model, "bge-reranker-v2-m3");
        assert_eq!(r.timeout_secs(), 30);
        assert_eq!(r.max_latency, 15.0);

        let c = t.chat();
        assert_eq!(c.model_or("qwen3.5-9b"), "qwen3.5-9b");
        assert_eq!(c.model_or("?"), "?", "умолчание задаёт потребитель");
        assert_eq!(c.temperature(), 0.2);
        assert_eq!(c.thinking(), "off");
        assert_eq!(c.timeout_secs(), 240);
        assert_eq!(c.rag_max_tokens(), 600, "фолбэк, когда оба ключа пусты");

        let s = t.search();
        assert_eq!(
            (s.vec_k, s.fts_k, s.rrf_k, s.snippet_chars),
            (40, 40, 60, 500)
        );
        assert_eq!((s.fts_weight, s.vec_weight, s.clip_weight), (1.0, 1.0, 1.0));

        // Этап 2: пределы обхода, чанкер и демон `watch`.
        let i = t.index();
        assert_eq!(
            (i.max_file_mb, i.max_media_mb, i.max_chunks),
            (200, 2500, 3000)
        );
        assert!(i.clip, "CLIP включён по умолчанию");
        assert_eq!(i.ocr_lang, "rus+eng");
        assert_eq!(
            i.transcribe, None,
            "ключа нет — умолчание решает потребитель"
        );
        assert_eq!(
            (i.ocr_tesseract_cmd.as_deref(), i.ocr_tessdata.as_deref()),
            (None, None)
        );

        let ch = t.chunk();
        assert_eq!((ch.size, ch.overlap), (800, 120));

        let w = t.watch();
        assert_eq!((w.debounce_seconds, w.max_stable_wait), (8, 120));
        assert!(w.reconcile_on_start, "сверка при старте включена");
    }

    /// `chat.rag_max_tokens` сильнее `chat.max_tokens` — как прежняя цепочка
    /// `dig(…rag_max_tokens).or_else(dig(…max_tokens))`.
    #[test]
    fn typed_rag_budget_prefers_rag_max_tokens() {
        let t = TypedConfig::from_value(&yaml("chat:\n  max_tokens: 4096\n")).expect("typed");
        assert_eq!(t.chat().rag_max_tokens(), 4096, "только общий потолок");

        let both = yaml("chat:\n  max_tokens: 4096\n  rag_max_tokens: 800\n");
        let t = TypedConfig::from_value(&both).expect("typed");
        assert_eq!(t.chat().rag_max_tokens(), 800, "RAG-бюджет сильнее");
    }

    /// `agent` — только desktop; в server-конфиге секция не ломает разбор.
    #[test]
    fn typed_desktop_has_agent_server_ignores_it() {
        let d = TypedConfig::from_value(&yaml("agent:\n  enabled: true\n  root: D:/zone\n"))
            .expect("desktop");
        match d {
            TypedConfig::Desktop(c) => {
                let a = c.agent.expect("agent");
                assert!(a.enabled);
                assert_eq!(a.root.as_deref(), Some("D:/zone"));
            }
            other => panic!("ожидался desktop, получено {other:?}"),
        }
        let s = TypedConfig::from_value(&yaml("profile: server\nagent:\n  enabled: true\n"))
            .expect("server");
        assert!(matches!(s, TypedConfig::Server(_)));
    }

    /// Опечатка в имени секции видна проверкой ключей верхнего уровня.
    #[test]
    fn unknown_top_level_reports_typos() {
        let cfg = yaml("index:\n  roots: []\nindx:\n  roots: []\n");
        assert_eq!(unknown_top_level(&cfg), vec!["indx".to_string()]);
        assert!(unknown_top_level(&yaml("{}")).is_empty());
    }

    /// Ошибка типа в `index.roots` — ошибка с причиной, а не «пустой список».
    #[test]
    fn typed_rejects_bad_root_entry() {
        let err = TypedConfig::from_value(&yaml("index:\n  roots:\n    - { path: 5 }\n"))
            .expect_err("должно быть ошибкой");
        assert!(
            err.message().contains("config (desktop)"),
            "{}",
            err.message()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::root_from_exe;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// Тесты, трогающие env (`HDS_ROOT`/`HDS_CONFIG`/`ProgramData`), идут
    /// параллельно в потоках — гонка env недопустима.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// Путь из частей с разделителем текущей ОС (тесты идут и на ubuntu-CI).
    fn p(parts: &[&str]) -> PathBuf {
        parts.iter().collect()
    }

    #[test]
    fn root_from_shipped_bin_layout() {
        assert_eq!(
            root_from_exe(&p(&["inst", "bin", "hds.exe"])).unwrap(),
            p(&["inst"])
        );
    }

    #[test]
    fn root_from_cargo_run_layout() {
        assert_eq!(
            root_from_exe(&p(&["repo", "target", "debug", "hds.exe"])).unwrap(),
            p(&["repo"])
        );
        assert_eq!(
            root_from_exe(&p(&["repo", "target", "release", "llm_host.exe"])).unwrap(),
            p(&["repo"])
        );
    }

    #[test]
    fn root_from_cargo_test_layout() {
        assert_eq!(
            root_from_exe(&p(&["repo", "target", "debug", "deps", "some_test.exe"])).unwrap(),
            p(&["repo"])
        );
    }

    #[test]
    fn root_from_portable_flat_layout() {
        assert_eq!(
            root_from_exe(&p(&["portable", "hds.exe"])).unwrap(),
            p(&["portable"])
        );
    }

    /// M4 §3.1: `llm_server.parallel` — server-дефолт 5, desktop 1, явное сильнее.
    #[test]
    fn llm_parallel_defaults_by_profile() {
        use super::{llm_parallel, llm_parallel_default, Profile};
        assert_eq!(llm_parallel_default(Profile::Server), 5);
        assert_eq!(llm_parallel_default(Profile::Desktop), 1);
        let mk = |yaml: &str| -> super::Config { serde_yaml::from_str(yaml).unwrap() };
        assert_eq!(llm_parallel(&mk("profile: server")), 5);
        assert_eq!(llm_parallel(&mk("profile: desktop")), 1);
        assert_eq!(
            llm_parallel(&mk("profile: server\nllm_server:\n  parallel: 2")),
            2,
            "явное значение сильнее профильного дефолта"
        );
    }

    /// M2 T1: `profile` — desktop по умолчанию, server — по ключу; мусор → desktop.
    #[test]
    fn profile_defaults_and_parsing() {
        use super::{profile, Profile};
        use serde_yaml::Value;

        let cfg: Value = serde_yaml::from_str("profile: server").unwrap();
        assert_eq!(profile(&cfg), Profile::Server);

        let cfg: Value = serde_yaml::from_str("profile: desktop").unwrap();
        assert_eq!(profile(&cfg), Profile::Desktop);

        // Ключа нет — дефолт.
        let cfg: Value = serde_yaml::from_str("index:\n  roots: []").unwrap();
        assert_eq!(profile(&cfg), Profile::Desktop);

        // Неизвестное значение / не строка — desktop (не падаем).
        let cfg: Value = serde_yaml::from_str("profile: cluster").unwrap();
        assert_eq!(profile(&cfg), Profile::Desktop);
        let cfg: Value = serde_yaml::from_str("profile: [server]").unwrap();
        assert_eq!(profile(&cfg), Profile::Desktop);
    }

    /// 0.20.2: `load_cached_at` держит результат для файла и перечитывает его
    /// при правке (инцидент 15.10.2026: конфиг спрашивают на каждый запрос).
    #[test]
    fn load_cached_at_reads_and_invalidates() {
        let _env = ENV_LOCK.lock().unwrap();
        use super::{load_cached_at, profile, Profile};

        let dir = std::env::temp_dir().join(format!("hds-cfg-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("config.yaml");
        std::fs::write(&f, "profile: desktop\n").unwrap();

        let c1 = load_cached_at(Some(&f)).unwrap();
        assert_eq!(profile(&c1), Profile::Desktop);
        // Повторный вызов — из кэша (результат тот же).
        let c2 = load_cached_at(Some(&f)).unwrap();
        assert_eq!(profile(&c2), Profile::Desktop);

        // Файл изменился (размер/содержимое) — кэш обязан перечитать.
        std::fs::write(&f, "profile: server\naccess:\n  enabled: true\n").unwrap();
        let c3 = load_cached_at(Some(&f)).unwrap();
        assert_eq!(profile(&c3), Profile::Server, "кэш не инвалидировался");
        assert_eq!(
            super::dig(&c3, "access.enabled").and_then(|v| v.as_bool()),
            Some(true)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M2 T2: `state_dir` — `HDS_ROOT` сильнее всего; desktop — корень проекта;
    /// server — системный каталог (если платформа его имеет).
    #[test]
    fn state_dir_resolution() {
        let _env = ENV_LOCK.lock().unwrap();
        use super::{state_dir, system_state_dir};
        use serde_yaml::Value;

        // HDS_ROOT переопределяет даже server.
        let cfg: Value = serde_yaml::from_str("profile: server").unwrap();
        std::env::set_var("HDS_ROOT", "Z:\\tmp-hds-state");
        assert_eq!(
            state_dir(&cfg),
            std::path::PathBuf::from("Z:\\tmp-hds-state")
        );
        std::env::remove_var("HDS_ROOT");

        // desktop — корень проекта.
        let cfg: Value = serde_yaml::from_str("profile: desktop").unwrap();
        assert_eq!(state_dir(&cfg), super::project_root());

        // server — системный каталог состояния (или корень проекта, если
        // платформа без системного каталога, как linux-CI).
        let cfg: Value = serde_yaml::from_str("profile: server").unwrap();
        let expected = system_state_dir().unwrap_or_else(super::project_root);
        assert_eq!(state_dir(&cfg), expected);
        if system_state_dir().is_some() {
            assert!(expected.ends_with(super::STATE_DIR_NAME));
        }
    }

    /// M2 T2: `config_path` — при отсутствии конфига в корне проекта берём
    /// конфиг из системного каталога состояния (server-поставка).
    #[cfg(windows)]
    #[test]
    fn config_path_falls_back_to_system_state_dir() {
        let _env = ENV_LOCK.lock().unwrap();
        use super::config_path;

        // Временный каталог-заглушка вместо ProgramData: внутри — системный
        // каталог состояния с конфигом (server-поставка).
        let fake_pd = std::env::temp_dir().join(format!("hds-sysdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&fake_pd);
        let sys = fake_pd.join(super::STATE_DIR_NAME);
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::write(sys.join("config.yaml"), "profile: server\n").unwrap();

        // Изолированный корень проекта: пустой (чистим на старте — pid
        // на Windows переиспользуются, каталог мог остаться от прошлого прогона).
        let empty_root = std::env::temp_dir().join(format!("hds-emptyroot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&empty_root);
        std::fs::create_dir_all(&empty_root).unwrap();

        let prev_pd = std::env::var_os("ProgramData");
        std::env::set_var("ProgramData", &fake_pd);
        std::env::remove_var("HDS_CONFIG");
        std::env::set_var("HDS_ROOT", &empty_root);

        // Конфига в корне проекта нет — берём конфиг из системного каталога.
        let p = config_path();
        assert_eq!(p, sys.join("config.yaml"), "p={}", p.display());

        // Конфиг в корне проекта существует — он сильнее системного.
        std::fs::write(empty_root.join("config.yaml"), "profile: desktop\n").unwrap();
        let p = config_path();
        assert_eq!(p, empty_root.join("config.yaml"), "p={}", p.display());

        // Восстановление окружения.
        match prev_pd {
            Some(v) => std::env::set_var("ProgramData", v),
            None => std::env::remove_var("ProgramData"),
        }
        std::env::remove_var("HDS_ROOT");
        let _ = std::fs::remove_dir_all(&fake_pd);
        let _ = std::fs::remove_dir_all(&empty_root);
    }
}
