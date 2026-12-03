//! A6 — резидентный `llm-host`: единственный владелец GPU + фасад `:8010–8012`.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 11»: бывший один файл `host.rs`
//! (4299 строк) разрезан по ролям ответственности — [`lifecycle`] (старт/стоп
//! резидента и `Drop`), [`roles`] (роли, VRAM, диспетчер, выбор карты/реплики),
//! [`facade`] (реализация `Backend`: чат/эмбеддинги/реранк и внутренний API
//! `/internal/*`). Здесь — конфигурация и статус хоста (`HostConfig`,
//! `LocalStatus`), сам [`Host`] с аксессорами, утилиты путей/портов и тесты.
//! Публичный API (`hds_llama::host::…`) не изменился: всё, что было `pub` в
//! `host.rs`, реэкспортировано ниже.
//!
//! До A6 всё, что умеет хост, жило в бинаре `bin/llm_host_facade.rs` (прогон с
//! `--hold SEC`): создавал инстансы по конфигу (A2), обслуживал фасад (A5) и
//! применял решения диспетчера VRAM (A4). A6 добавляет то, чего не хватало для
//! боевого режима:
//!
//! * **резидентность** — `Host::start` занимает `data/llm-host.pid` (защита от
//!   второго владельца GPU), пишет `data/logs/llm-host.log`, а `Host::stop`
//!   снимает инстансы, отпускает **свою** паузу индексации и освобождает pid;
//! * **управление по HTTP** — внутренние маршруты `/internal/*` фасада
//!   (`status`/`load`/`unload`/`devices`/`stop`): CLI `llm-host` работает через
//!   них, поэтому `cargo run` рядом с резидентом не нужен, а кросс-процессная
//!   адресация инстансов (её нет — замер A3) и не требуется;
//! * **режим `llm_server.mode`** — `embedded` (свой кластер), `facade` (без
//!   инстансов: проксирование на внешний OpenAI-совместимый сервер) и `off`
//!   (LLM выключен, поиск только по FTS).
//!
//! Разделение намеренное: решения (что вытеснить, что влезает) живут в
//! `dispatch`/`budget`/`registry` и проверяются тестами без GPU, а здесь —
//! сборка живой машины и её уборка. Бины (`llm_host`, `llm_host_facade`,
//! `llm_host_status`) остаются тонкими: разбор argv + вызов этого модуля.

mod facade;
mod lifecycle;
mod roles;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::config::{self, LlmHostConfig, Mode};
use crate::dispatch::{plan_query, Demand};
use crate::error::{EngineError, Result};
use crate::facade::{Backend, ServerConfig, Thinking};
use crate::pause::{read_heartbeat, IndexPause};
use crate::registry::{self, RolePlan};
use crate::resident::{self, Log, PidFile};
use crate::runtime::RuntimePaths;
use crate::status::{StatusInput, StatusReport};
use crate::vram::open_vram_probe;
use crate::{engine::EngineCwd, Engine};

pub use roles::{
    bind_device_probes, instance_uses, names_match, pick_replica, role_needs, ClusterBackend,
    ClusterShared, ARBITER_BUDGET, DISPATCH_BUDGET, LOAD_STEP_BUDGET, OBSERVE_BUDGET, SLOW_CALL_MS,
};

#[cfg(test)]
use facade::effective_mode;
#[cfg(test)]
use roles::{abandoned_request_guard, pick_required, strip_index_self_pause, whisper_device};

/// Корень репозитория (относительно крейта: `crates/hds-llama/../..`).
///
/// Нужен для путей по умолчанию: `config.yaml`, `index.pause`, `data/`.
///
/// Порядок — как в `hds_core::config::project_root` (важно для **поставки**):
/// `HDS_ROOT` → по расположению исполняемого файла → build-time
/// `CARGO_MANIFEST_DIR/../..` (dev-фолбэк). Раньше корень был **только**
/// build-time (путь машины сборки; у CI-сборки — `D:\a\<repo>\<repo>`):
/// распакованный на другой машине релизный `llm_host.exe` падал на старте
/// с «конфиг …\config.yaml: не читается (os error 2)» ещё **до** записи лога.
pub fn repo_root() -> PathBuf {
    if let Some(v) = std::env::var_os("HDS_ROOT") {
        if !v.is_empty() {
            return clean_path(Path::new(&v));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(r) = root_from_exe(dir) {
                return clean_path(&r);
            }
        }
    }
    clean_path(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."))
}

/// Системный каталог состояния (server-профиль, M2 T2) — зеркально
/// `hds_core::config::system_state_dir` (hds-llama от hds-core не зависит):
/// Windows — `%ProgramData%\hermes-disk-search`, macOS —
/// `/Library/Application Support/hermes-disk-search`.
pub fn system_state_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("hermes-disk-search"))
    }
    #[cfg(target_os = "macos")]
    {
        Some(
            PathBuf::from("/Library")
                .join("Application Support")
                .join("hermes-disk-search"),
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        None
    }
}

/// data-корень файлов состояния резидента (pid/лог/heartbeat, M2 T2):
/// `HDS_ROOT` переопределяет всё (M3 T0 F3 — зеркально
/// `hds_core::config::state_dir`: без этого server-профиль при заданном
/// `HDS_ROOT` всё равно писал состояние в системный каталог), далее
/// `profile: server` в конфиге → системный каталог состояния, иначе корень
/// проекта (прежнее поведение). Профиль читается по пути конфига.
pub fn resident_data_root(config_path: &Path) -> PathBuf {
    if let Some(v) = std::env::var_os("HDS_ROOT") {
        if !v.is_empty() {
            return clean_path(Path::new(&v));
        }
    }
    let is_server = std::fs::read_to_string(config_path)
        .ok()
        .and_then(|t| {
            serde_yaml::from_str::<serde_yaml::Value>(t.trim_start_matches('\u{feff}')).ok()
        })
        .and_then(|v| {
            v.get("profile")
                .and_then(|p| p.as_str())
                .map(|s| s == "server")
        })
        .unwrap_or(false);
    if is_server {
        if let Some(d) = system_state_dir() {
            return d;
        }
    }
    repo_root()
}

/// Корень проекта по каталогу исполняемого файла (чистая функция, зеркально
/// `hds_core::config::root_from_exe`): `<root>\bin\x.exe` → `<root>`;
/// `target\{debug,release}[\deps]\x.exe` → корень репозитория; иначе — каталог exe.
fn root_from_exe(dir: &Path) -> Option<PathBuf> {
    let mut dir = dir.to_path_buf();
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

/// Абсолютный путь **до** переключения cwd на каталог движка (`Engine::activate`).
pub fn absolutize(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Нормализовать путь (убрать `..`/`.`) — без обращения к ФС и без `\\?\`-префикса,
/// который добавляет `canonicalize`: в логах и отчётах он только мешает.
pub fn clean_path(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Конфигурация запуска/опроса хоста — то, что раньше разбирал бинарь `llm_host_facade`.
///
/// Оставлена плоской структурой с `pub` полями (как `Args` в бинаре): бины
/// разбирают argv самостоятельно, а логика старта живёт в [`Host::start`].
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// `config.yaml` проекта (`HDS_CONFIG` — только как подсказка для бинов).
    pub config: PathBuf,
    /// Каталог общего llama-рантайма (иначе `LLAMA_RUNTIME_DIR`/ОС-умолчание).
    pub runtime: Option<PathBuf>,
    /// Каталог движка (иначе автопоиск: `index.whisper_engine_dir` → `%APPDATA%`).
    pub engine_dir: Option<PathBuf>,
    /// Переопределение `llm_server.host` (например для проверок на 127.0.0.2).
    pub host: Option<String>,
    /// Смещение портов для проверочных прогонов (`chat=base`, `embedding=base+1`…).
    pub port_base: Option<u16>,
    /// Принудительный `n_gpu_layers` (проверки: `--ngl 0` — всё на CPU, без VRAM).
    pub ngl: Option<i32>,
    /// Переопределение режима размышлений по умолчанию.
    pub thinking: Option<Thinking>,
    /// Диспетчер VRAM (вытеснение/пауза). `false` — только наблюдение.
    pub dispatcher: bool,
    /// Каталог сигнальных файлов (`index.pause`) — корень проекта.
    pub pause_dir: PathBuf,
    /// Каталог состояния для pid/лог/heartbeat (M2 T2): desktop — корень проекта,
    /// `profile: server` — системный каталог (`%ProgramData%\hermes-disk-search` /
    /// `/Library/Application Support/hermes-disk-search`).
    pub data_dir: PathBuf,
    /// pid-файл (`None` — не занимать: разовые прогоны, проверки).
    pub pid_file: Option<PathBuf>,
    /// лог-файл (`None` — только консоль).
    pub log_file: Option<PathBuf>,
    /// Обслуживать `/internal/*` (CLI). По умолчанию да (`true`).
    pub internal: bool,
    /// Индекс GPU в номерe NVML (0 — первая NVIDIA-карта).
    pub nvml_index: u32,
}

impl Default for HostConfig {
    fn default() -> Self {
        let root = repo_root();
        // M2 T2: конфиг — `HDS_CONFIG` → корень проекта; если в корне его нет
        // (server-поставка) — системный каталог состояния.
        let config = match std::env::var("HDS_CONFIG") {
            Ok(v) if !v.is_empty() => PathBuf::from(v),
            _ => {
                let root_cfg = root.join("config.yaml");
                if root_cfg.is_file() {
                    root_cfg
                } else if let Some(sys) = system_state_dir() {
                    let sys_cfg = sys.join("config.yaml");
                    if sys_cfg.is_file() {
                        sys_cfg
                    } else {
                        root_cfg
                    }
                } else {
                    root_cfg
                }
            }
        };
        let data_dir = resident_data_root(&config);
        HostConfig {
            config,
            runtime: None,
            engine_dir: None,
            host: None,
            port_base: None,
            ngl: None,
            thinking: None,
            dispatcher: true,
            pause_dir: root,
            data_dir: data_dir.clone(),
            pid_file: Some(resident::default_pid_path(&data_dir)),
            log_file: Some(resident::default_log_path(&data_dir)),
            internal: true,
            nvml_index: 0,
        }
    }
}

impl HostConfig {
    /// Конфиг `config.yaml` проекта со всеми умолчаниями (резидентность включена).
    pub fn new(config: impl Into<PathBuf>) -> Self {
        HostConfig {
            config: config.into(),
            ..HostConfig::default()
        }
    }

    /// Конфиг **без** pid/лог-файлов: разовые прогоны (`--hold`), проверки и тесты
    /// не должны отбирать resident-слот у боевого процесса.
    pub fn without_residency(mut self) -> Self {
        self.pid_file = None;
        self.log_file = None;
        self
    }

    /// Путь pid-файла (даже если резидентность выключена — для сообщений).
    pub fn pid_path(&self) -> PathBuf {
        self.pid_file
            .clone()
            .unwrap_or_else(|| resident::default_pid_path(&self.pause_dir))
    }

    /// Путь лог-файла (даже если лог выключен — для сообщений).
    pub fn log_path(&self) -> PathBuf {
        self.log_file
            .clone()
            .unwrap_or_else(|| resident::default_log_path(&self.pause_dir))
    }
}

/// Аргументы локального отчёта — «что происходит с GPU/ролями прямо сейчас»,
/// без резидентного процесса. Это то, что делает `llm_host_status`, а также
/// `llm_host status`, если резидент не отвечает.
pub struct LocalStatusArgs {
    pub config: PathBuf,
    pub runtime: Option<PathBuf>,
    pub engine_dir: Option<PathBuf>,
    pub baseline_used_mib: Option<u64>,
    pub pause_dir: PathBuf,
    /// Не открывать движок (например когда он занят боевым процессом).
    pub no_engine: bool,
    pub nvml_index: u32,
}

impl Default for LocalStatusArgs {
    fn default() -> Self {
        LocalStatusArgs {
            config: HostConfig::default().config,
            runtime: None,
            engine_dir: None,
            baseline_used_mib: None,
            pause_dir: repo_root(),
            no_engine: false,
            nvml_index: 0,
        }
    }
}

/// Готовый локальный отчёт: сам `StatusReport` + строки, которые печатает бинарь.
pub struct LocalStatus {
    pub report: StatusReport,
    pub pause_line: String,
    /// `None` — в кластере нет инстансов (или движок не открывался).
    pub instances_line: Option<String>,
    /// Как измеряется **целевое** устройство (проба ↔ устройство движка).
    pub target_line: Option<String>,
    /// M6 T3 §3.3: VRAM по картам (карта, бэкенд, свободно, роли).
    pub cards_line: Option<String>,
}

impl LocalStatus {
    /// Человеческие строки для консоли (`llm_host_status`, `llm_host status`).
    pub fn lines(&self) -> Vec<String> {
        let mut out = self.report.lines();
        if let Some(line) = &self.target_line {
            out.push(line.clone());
        }
        if let Some(line) = &self.cards_line {
            out.push(line.clone());
        }
        out.push(self.pause_line.clone());
        if let Some(line) = &self.instances_line {
            out.push(line.clone());
        }
        out
    }
}

/// Собрать локальный отчёт: устройства движка, свободная VRAM (NVML — источник
/// истины, R29), бюджет, `index.pause` + heartbeat, роли и прогноз диспетчера.
pub fn local_status(args: &LocalStatusArgs) -> Result<LocalStatus> {
    let cfg = config::load(&args.config)?;
    let paths = match &args.runtime {
        Some(r) => RuntimePaths::new(r.clone()),
        None => RuntimePaths::from_env()?,
    };

    let mut engine_dir: Option<PathBuf> = args.engine_dir.clone();
    let mut devices = Vec::new();
    let mut instances = Vec::new();
    if !args.no_engine {
        match Engine::open(args.engine_dir.as_deref()) {
            Ok(engine) => {
                engine_dir = Some(engine.dir().to_path_buf());
                let _cwd = engine.activate()?; // cwd движка обязателен (грабли A1/A2)
                let cluster = engine.create_cluster()?;
                devices = cluster.devices()?;
                instances = cluster.instances()?;
            }
            Err(e) => println!("движок недоступен: {e}"),
        }
    }

    let needs = role_needs(&cfg, &paths.root);
    let planned = if devices.is_empty() {
        Vec::new()
    } else {
        registry::plan(&cfg, &paths.root, &devices)
    };

    let pause = IndexPause::new(args.pause_dir.clone());
    let heartbeat = read_heartbeat(&args.pause_dir);
    let vram_probe = open_vram_probe(args.nvml_index);
    let vram = vram_probe.as_ref().and_then(|p| p.snapshot());

    // Пробы, привязанные к устройствам движка: прогноз должен считаться по тому
    // устройству, на которое поедет роль (`gpu.device_index`), а не по «первой
    // карте системы» — иначе на машине с iGPU+dGPU прогноз бессмыслен.
    let probes = bind_device_probes(&devices, args.nvml_index);
    let target_bridge =
        match crate::device::selection_from_config_index(cfg.gpu.device_index, &devices) {
            Ok(crate::device::DeviceSelection::Csv(csv)) => csv
                .split(',')
                .next()
                .and_then(|s| s.trim().parse::<i32>().ok()),
            _ => None,
        };
    let by_probe = target_bridge
        .and_then(|idx| probes.get(&idx))
        .and_then(|p| p.snapshot())
        .map(|v| v.free_mib);
    let by_engine = target_bridge.and_then(|idx| {
        devices
            .iter()
            .find(|d| d.bridge_device_index == idx)
            .map(|d| d.memory_free >> 20)
    });
    let target_free = match (by_probe, by_engine) {
        (Some(p), Some(e)) => Some(p.min(e)),
        (Some(p), None) => Some(p),
        (None, Some(e)) => Some(e),
        (None, None) => None,
    };
    let target_line = target_bridge.map(|idx| {
        let dev = devices.iter().find(|d| d.bridge_device_index == idx);
        match &probes.get(&idx) {
            Some(p) => format!(
                "измерение целевого устройства (index={idx}{}): {} ({}) — свободно {} МиБ",
                dev.map(|d| format!(", {}", d.description_or_name()))
                    .unwrap_or_default(),
                p.name(),
                p.source().as_str(),
                target_free
                    .map(|f| f.to_string())
                    .unwrap_or_else(|| "?".to_string())
            ),
            None => format!(
                "измерение целевого устройства (index={idx}{}): проба не сопоставилась — \
                 по числам движка: свободно {} МиБ",
                dev.map(|d| format!(", {}", d.description_or_name()))
                    .unwrap_or_default(),
                target_free
                    .map(|f| f.to_string())
                    .unwrap_or_else(|| "?".to_string())
            ),
        }
    });

    // Прогноз диспетчера: что будет, если запрос чата придёт прямо сейчас.
    let idle: BTreeMap<String, u64> = BTreeMap::new();
    let uses = instance_uses(&instances, &needs, &idle);
    let forecast = cfg.role("chat").map(|_| {
        plan_query(
            &cfg.gpu,
            target_free,
            &Demand::new("chat", needs.get("chat").copied().unwrap_or(0)),
            &uses,
        )
    });

    let report = StatusReport::build(StatusInput {
        config: &cfg,
        runtime_root: &paths.root,
        engine_dir: engine_dir.as_deref(),
        devices: &devices,
        instances: &instances,
        vram,
        vram_source: cfg.gpu.vram_source,
        baseline_used_mib: args.baseline_used_mib,
        paused: pause.is_paused(),
        pause_file: pause.path(),
        heartbeat,
        planned: &planned,
        needs: &needs,
        decision: None,
        forecast: forecast.as_ref().map(|p| ("chat", p)),
    });

    let pause_line = format!(
        "пауза индексации: файл {} — {}, вложенность {}",
        pause.path().display(),
        if pause.is_paused() {
            "стоит"
        } else {
            "нет"
        },
        pause.depth()
    );
    let instances_line = if instances.is_empty() {
        None
    } else {
        Some(format!(
            "инстансы кластера: {}",
            uses.iter()
                .map(|i| format!(
                    "{}[{}/{}, активных {}]",
                    i.name,
                    crate::ffi::state::name(i.state),
                    i.retention_label(),
                    i.active_requests
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ))
    };

    // M6 T3 §3.3: строки по картам — какая карта сколько имеет свободной VRAM и
    // какие роли на ней (свидетельство раскладки для оператора).
    let role_cards: BTreeMap<String, i32> = planned
        .iter()
        .filter_map(|p| p.ready())
        .filter_map(|i| i.bridge_device_index.map(|c| (i.role.clone(), c)))
        .collect();
    let cards = cards_lines(&devices, &role_cards, &|c| {
        probes
            .get(&c)
            .and_then(|p| p.snapshot())
            .map(|v| v.free_mib)
    });
    let cards_line = if cards.is_empty() {
        None
    } else {
        Some(cards.join("; "))
    };

    Ok(LocalStatus {
        report,
        pause_line,
        instances_line,
        target_line,
        cards_line,
    })
}

/// Записать JSON-отчёт (каталог создаётся) — для бинарей `--json`.
pub fn write_json_file(path: &Path, value: &Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| EngineError::Other(format!("json: {e}")))?;
    std::fs::write(path, text)
        .map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?;
    println!("отчёт: {}", path.display());
    Ok(())
}

/// Порты фасада по ролям конфига (`--port-base` — смещение для проверок).
///
/// Порт берём из `llm_server.<role>.port` (конфиг заказчика), а если он не задан —
/// из умолчаний `llama-server` (`8010/8011/8012`): клиенты (UI, MCP, Hermes)
/// должны попасть туда же, куда ходили раньше.
pub fn port_roles(cfg: &LlmHostConfig, base: Option<u16>) -> Vec<(String, u16)> {
    cfg.roles
        .iter()
        // M6 T2 §3.6: наружу публикуется **один фасад** (chat/embedding/rerank);
        // роли-реплики (`chat-2`, `whisper-2`) — внутренние: их порты только
        // справочные (печатаются в статусе/`hds check`), клиенты ходят на 8010.
        .filter(|rc| !config::is_replica(&rc.role))
        .filter_map(|rc| {
            let port = match base {
                Some(b) => match rc.role.as_str() {
                    "chat" => b,
                    "embedding" => b + 1,
                    "rerank" => b + 2,
                    _ => return None, // whisper в фасад не входит (W3)
                },
                None if rc.port > 0 => rc.port,
                None => crate::facade::default_port(&rc.role),
            };
            if port == 0 {
                return None;
            }
            Some((rc.role.clone(), port))
        })
        .collect()
}

/// Клиентские адреса внутреннего API (`/internal/*`) для CLI: те же порты, что у
/// фасада. Порядок — как в конфиге (сначала `chat`).
pub fn client_ports(cfg: &LlmHostConfig, host: &str, base: Option<u16>) -> Vec<String> {
    port_roles(cfg, base)
        .into_iter()
        .map(|(_, p)| format!("http://{host}:{p}"))
        .collect()
}

/// Значение из YAML по пути `a.b.c` (`chat.*` и прочие ключи, которых нет в
/// `LlmHostConfig`).
pub fn dig<'a>(root: &'a serde_yaml::Value, path: &str) -> Option<&'a serde_yaml::Value> {
    let mut cur = root;
    for part in path.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

/// Строка из YAML по пути (`None` — нет ключа или это не строка).
pub fn dig_str(root: &serde_yaml::Value, path: &str) -> Option<String> {
    dig(root, path)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Число из YAML по пути.
pub fn dig_i64(root: &serde_yaml::Value, path: &str) -> Option<i64> {
    dig(root, path).and_then(|v| v.as_i64())
}

/// Дробное из YAML по пути.
pub fn dig_f64(root: &serde_yaml::Value, path: &str) -> Option<f64> {
    dig(root, path).and_then(|v| v.as_f64())
}

/// Базовые URL внешнего владельца для режима `llm_server.mode: facade`.
///
/// Источники (по приоритету): `llm_server.facade_url` — на все роли (`*`),
/// `llm_server.facade.<role>` — на конкретную, иначе штатные клиентские адреса из
/// конфига (`chat.base_url`, `embedding.base_url`, `rerank.url`): они уже указывают
/// на тот же OpenAI-совместимый сервер, что обслуживает проект сегодня.
fn upstream_map(yaml: &serde_yaml::Value, cfg: &LlmHostConfig) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    for rc in &cfg.roles {
        if let Some(url) = dig_str(yaml, &format!("llm_server.facade.{}", rc.role)) {
            m.insert(rc.role.clone(), url);
        }
    }
    for (role, path) in [
        ("chat", "chat.base_url"),
        ("embedding", "embedding.base_url"),
        ("rerank", "rerank.url"),
    ] {
        if let Some(url) = dig_str(yaml, path) {
            m.entry(role.to_string()).or_insert(url);
        }
    }
    if let Some(url) = dig_str(yaml, "llm_server.facade_url") {
        m.insert("*".to_string(), url);
    }
    m
}

/// Строка раскладки «роль → карта/backend» (M6 T2 §3.2) для лога/статуса.
///
/// Роли, не поднятые (`RolePlan::Failed`), в строку не входят — о них пишет
/// отдельная строка лога с числами.
/// M6 T3 §3.3: строки VRAM **по картам** — карта, бэкенд, устройство, свободно и
/// какие роли на ней.
///
/// `free` — «сколько свободно на карте» (проба ↔ числа движка): замыкание, чтобы
/// функция осталась чистой и проверялась тестами без движка и GPU.
pub fn cards_lines(
    devices: &[crate::cluster::Device],
    role_cards: &BTreeMap<String, i32>,
    free: &dyn Fn(i32) -> Option<u64>,
) -> Vec<String> {
    let mut cards: Vec<i32> = devices
        .iter()
        .filter(|d| d.is_accelerator())
        .map(|d| d.bridge_device_index)
        .chain(role_cards.values().copied())
        .collect();
    cards.sort_unstable();
    cards.dedup();
    cards
        .into_iter()
        .map(|card| {
            let dev = devices.iter().find(|d| d.bridge_device_index == card);
            let backend = dev
                .map(|d| d.backend.clone())
                .unwrap_or_else(|| "—".to_string());
            let name = dev
                .map(|d| d.description_or_name())
                .unwrap_or_else(|| "—".to_string());
            let mut roles: Vec<String> = role_cards
                .iter()
                .filter(|(_, c)| **c == card)
                .map(|(r, _)| r.clone())
                .collect();
            roles.sort();
            let free_txt = free(card)
                .map(|f| format!("{f} МиБ"))
                .unwrap_or_else(|| "нет замера".to_string());
            format!(
                "карта {card} ({backend}, {name}): свободно {free_txt}, роли: {}",
                if roles.is_empty() {
                    "—".to_string()
                } else {
                    roles.join(", ")
                }
            )
        })
        .collect()
}

pub fn layout_line(planned: &[RolePlan]) -> String {
    let items: Vec<String> = planned
        .iter()
        .filter_map(|p| p.ready())
        .map(|i| {
            format!(
                "{} → карта {} ({})",
                i.role,
                i.bridge_device_index
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "—".to_string()),
                i.device_backend.as_deref().unwrap_or("—")
            )
        })
        .collect();
    if items.is_empty() {
        "нет поднятых ролей".to_string()
    } else {
        items.join(", ")
    }
}

/// Человеческое описание апстримов для лога.
fn describe_upstream(m: &BTreeMap<String, String>) -> String {
    if let Some(url) = m.get("*") {
        return format!("{url} (все роли)");
    }
    m.iter()
        .map(|(r, u)| format!("{r} → {u}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Резидентный `llm-host`: владеет движком, инстансами, фасадом, pid- и лог-файлом.
///
/// Порядок полей важен: при `Drop` они уходят в этом же порядке, поэтому
/// `backend` (вместе с его `Arc<ClusterShared>`) освобождается раньше `cluster`,
/// а `cluster` (в `Drop` — `cluster_destroy`) раньше `engine`.
pub struct Host {
    cfg: HostConfig,
    resolved: LlmHostConfig,
    server: ServerConfig,
    host: String,
    mode: Mode,
    log: Arc<Log>,
    pid: Option<PidFile>,
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
    /// Поток фонового арбитра (ARB-3/ARB-5) — присоединяется в `stop`.
    arbiter: Option<std::thread::JoinHandle<()>>,
    /// Поток heartbeat резидента (L1): `data/llm-host.heartbeat.json`.
    heartbeat: Option<std::thread::JoinHandle<()>>,
    backend: Option<Arc<ClusterBackend>>,
    cluster: Option<Arc<ClusterShared>>,
    engine: Option<Engine>,
    /// Защита «текущий каталог = каталог движка» (`EngineCwd`): держим всю жизнь
    /// хоста, иначе движок перестанет видеть ggml-бэкенды (грабли A1/A2).
    _cwd: Option<EngineCwd>,
    ids: BTreeMap<String, i64>,
    needs: BTreeMap<String, u64>,
    pause: Arc<IndexPause>,
    engine_dir: Option<PathBuf>,
    ports: Vec<(String, u16)>,
    cleanup: Vec<String>,
    started: Instant,
}

/// Чтение состояния и остановка — вторая часть `impl`, чтобы `start` не тонул
/// в мелочах.
impl Host {
    /// Режим работы (`embedded` | `facade` | `off`).
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Порты фасада по ролям (`chat`/`embedding`/`rerank`).
    pub fn ports(&self) -> &[(String, u16)] {
        &self.ports
    }

    /// Адрес, на котором слушает фасад (`llm_server.host`).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Настройки фасада (thinking/max_tokens/temperature/internal).
    pub fn server(&self) -> &ServerConfig {
        &self.server
    }

    /// Инстансы по ролям (`id` из `create_instance`).
    pub fn ids(&self) -> &BTreeMap<String, i64> {
        &self.ids
    }

    /// Оценка «модель + KV» по ролям, МиБ.
    pub fn needs(&self) -> &BTreeMap<String, u64> {
        &self.needs
    }

    /// Каталог движка (`None` в режимах `facade`/`off`).
    pub fn engine_dir(&self) -> Option<&Path> {
        self.engine_dir.as_deref()
    }

    /// Конфигурация запуска (пути, порты, флаги).
    pub fn config(&self) -> &HostConfig {
        &self.cfg
    }

    /// Разобранный `config.yaml` (роли, gpu, warnings).
    pub fn resolved(&self) -> &LlmHostConfig {
        &self.resolved
    }

    /// Лог (консоль + файл) — тот же, что пишут backend и уборка.
    pub fn log(&self) -> &Arc<Log> {
        &self.log
    }

    /// Путь лог-файла (даже если лог не ведётся).
    pub fn log_path(&self) -> PathBuf {
        self.cfg.log_path()
    }

    /// Путь pid-файла (даже если резидентность выключена).
    pub fn pid_path(&self) -> PathBuf {
        self.cfg.pid_path()
    }

    /// Наш pid (`None` — pid-файл не занимался).
    pub fn pid(&self) -> Option<u32> {
        self.pid.as_ref().map(|p| p.pid())
    }

    /// Сколько хост уже работает (для `status`).
    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// Журнал решений диспетчера (строки «что решили» — для `--json`/логов).
    pub fn dispatcher_lines(&self) -> Vec<String> {
        self.backend
            .as_ref()
            .and_then(|b| b.decisions.lock().ok().map(|d| d.clone()))
            .unwrap_or_default()
    }

    /// Стоит ли `index.pause` сейчас (в т.ч. пауза пользователя).
    pub fn pause_present(&self) -> bool {
        self.pause.is_paused()
    }

    /// Журнал уборки (заполняется в [`Host::stop`]).
    pub fn cleanup_log(&self) -> Vec<String> {
        self.cleanup.clone()
    }

    /// Готовый отчёт резидента (транспорт — тот же, что у CLI: `/internal/status`).
    pub fn status(&self) -> Result<Value> {
        match &self.backend {
            Some(b) => b.internal_status(),
            None => Err(EngineError::Other("хост уже остановлен".to_string())),
        }
    }

    /// Ждать остановки: `hold_secs > 0` — ограниченный прогон (проверки/скрипты),
    /// `0` — до команды `llm-host stop` или Ctrl+C.
    pub fn wait(&self, hold_secs: u64) {
        let deadline = if hold_secs > 0 {
            Some(Instant::now() + Duration::from_secs(hold_secs))
        } else {
            None
        };
        while !self.stop.load(Ordering::Relaxed) {
            if let Some(d) = deadline {
                if Instant::now() >= d {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod whisper_device_tests {
    use super::names_match;
    use super::pick_replica;
    use super::strip_index_self_pause;
    use super::whisper_device;

    /// F9 (ревью M6): `diarization_required` тела сильнее `diarization.required`
    /// конфига; без ключа действует конфиг (аддитивность для старых клиентов).
    #[test]
    fn required_from_body_overrides_config() {
        use super::pick_required;
        assert!(!pick_required(
            &serde_json::json!({ "diarization_required": false }),
            true
        ));
        assert!(pick_required(
            &serde_json::json!({ "diarization_required": true }),
            false
        ));
        assert!(pick_required(&serde_json::json!({}), true));
        assert!(!pick_required(&serde_json::json!({}), false));
        // Не булево значение — как «ключа нет».
        assert!(pick_required(
            &serde_json::json!({ "diarization_required": "false" }),
            true
        ));
    }
    use crate::dispatch::{Action, Plan};

    /// F10 (ревью L1): `mode` ответа nemotron-ветки — фактический (`transcript`),
    /// а не запрошенный: диаризация всегда даёт `.md` с метками.
    #[test]
    fn effective_mode_is_the_fact() {
        use super::effective_mode;
        assert_eq!(effective_mode("speech"), "transcript");
        assert_eq!(effective_mode("subtitle"), "transcript");
        assert_eq!(effective_mode("transcript"), "transcript");
    }

    /// Страж брошенных запросов: срабатывает только на «engine» дольше порога —
    /// служебные операции (status/arbiter/dispatcher) и короткие вызовы не трогаем.
    #[test]
    fn abandoned_request_guard_semantics() {
        use super::abandoned_request_guard;
        use crate::gate::Busy;
        use std::time::Duration;
        let mk = |what: &str, secs: u64| Busy {
            what: what.to_string(),
            since: std::time::Instant::now() - Duration::from_secs(secs),
            // M4 T2: при параллельной генерации держателей больше одного —
            // на семантику стража (метка `engine`) это не влияет.
            holders: 1,
        };
        // запрос чата висит дольше порога → остановка
        assert!(abandoned_request_guard(&mk("engine", 901), "engine", 900));
        // ровно на пороге → тоже срабатываем
        assert!(abandoned_request_guard(&mk("engine", 900), "engine", 900));
        // ещё держится недолго → терпим
        assert!(!abandoned_request_guard(&mk("engine", 899), "engine", 900));
        // служебные операции — не запросы, их не сбрасываем
        assert!(!abandoned_request_guard(
            &mk("arbiter", 5_000),
            "engine",
            900
        ));
        assert!(!abandoned_request_guard(
            &mk("status:devices", 5_000),
            "engine",
            900
        ));
        // страж выключен (порог 0) → никогда
        assert!(!abandoned_request_guard(&mk("engine", 5_000), "engine", 0));
    }

    /// M6 T2 §3.6: выбор чат-реплики — least-busy, при равенстве round-robin
    /// (чистая логика: загрузки передаются аргументом).
    #[test]
    fn replica_pick_is_least_busy_then_round_robin() {
        use std::collections::BTreeMap;
        use std::sync::atomic::AtomicUsize;
        let roles = vec!["chat".to_string(), "chat-2".to_string()];
        let rr = AtomicUsize::new(0);
        // least-busy: свободная реплика важнее порядка
        let mut loads = BTreeMap::new();
        loads.insert("chat".to_string(), 3);
        loads.insert("chat-2".to_string(), 0);
        assert_eq!(pick_replica(&roles, &loads, &rr), Some("chat-2"));
        // равенство (в т.ч. «нет замера») → round-robin по кругу
        let empty = BTreeMap::new();
        let rr2 = AtomicUsize::new(0);
        assert_eq!(pick_replica(&roles, &empty, &rr2), Some("chat"));
        assert_eq!(pick_replica(&roles, &empty, &rr2), Some("chat-2"));
        assert_eq!(pick_replica(&roles, &empty, &rr2), Some("chat"));
        // одна реплика — она и есть; ролей нет — None
        assert_eq!(pick_replica(&roles[..1], &empty, &rr), Some("chat"));
        assert_eq!(pick_replica(&[], &empty, &rr), None);
    }

    /// Роли индексации не ставят паузу индексации сами себе (фликер в UI).
    #[test]
    fn index_roles_do_not_pause_indexing() {
        let mut plan = Plan::new(Some(7000), 726, 1024);
        plan.actions.push(Action::PauseIndex {
            reason: "запрос роли 'embedding'".to_string(),
        });
        plan.actions.push(Action::EnsureLoaded {
            role: "embedding".to_string(),
        });
        strip_index_self_pause(&mut plan, "embedding");
        assert!(
            !plan
                .actions
                .iter()
                .any(|a| matches!(a, Action::PauseIndex { .. })),
            "пауза снята для embedding"
        );
        assert!(
            plan.actions
                .iter()
                .any(|a| matches!(a, Action::EnsureLoaded { .. })),
            "остальные действия целы"
        );

        // Пользовательские роли — пауза остаётся (запрос важнее индексации).
        let mut plan = Plan::new(Some(7000), 9036, 1024);
        plan.actions.push(Action::PauseIndex {
            reason: "запрос роли 'chat'".to_string(),
        });
        strip_index_self_pause(&mut plan, "chat");
        assert!(plan
            .actions
            .iter()
            .any(|a| matches!(a, Action::PauseIndex { .. })));
    }

    #[test]
    fn enough_vram_keeps_gpu() {
        let (d, fb) = whisper_device(0, 1549, 1024, Some(11255));
        assert_eq!(d, 0);
        assert!(fb.is_none());
    }

    #[test]
    fn tight_vram_falls_back_to_cpu() {
        // 1549 + 256 + 1024 = 2829 > 2000 → CPU с причиной
        let (d, fb) = whisper_device(0, 1549, 1024, Some(2000));
        assert_eq!(d, -1);
        assert!(fb.unwrap().contains("2829"));
    }

    #[test]
    fn explicit_cpu_is_respected() {
        let (d, fb) = whisper_device(-1, 1549, 1024, Some(10));
        assert_eq!(d, -1);
        assert!(fb.is_none(), "запрос на CPU не считается фолбэком");
    }

    #[test]
    fn no_nvml_keeps_gpu() {
        let (d, fb) = whisper_device(0, 1549, 1024, None);
        assert_eq!(d, 0);
        assert!(fb.is_none());
    }

    // --- сопоставление пробы VRAM с устройством движка (общий случай: iGPU+dGPU) ---
    #[test]
    fn names_match_engine_desc_and_probe_names() {
        // Замеры 05.10.2026: описания движка и имена NVML/DXGI совпадают.
        assert!(names_match(
            "NVIDIA GeForce RTX 3060",
            "NVIDIA GeForce RTX 3060"
        ));
        assert!(names_match(
            "AMD Radeon(TM) Graphics",
            "AMD Radeon(TM) Graphics"
        ));
        // Пунктуация/регистр не должны мешать.
        assert!(names_match(
            "AMD Radeon(TM) Graphics",
            "amd radeon graphics"
        ));
        // Разные карты не совпадают; имя без описания (`Vulkan0`) — тоже нет.
        assert!(!names_match(
            "AMD Radeon(TM) Graphics",
            "NVIDIA GeForce RTX 3060"
        ));
        assert!(!names_match("Vulkan0", "NVIDIA GeForce RTX 3060"));
        // Страж от «мягкого» сопоставления: другая ревизия той же линейки — НЕ та карта.
        assert!(!names_match(
            "NVIDIA GeForce RTX 3060",
            "NVIDIA GeForce RTX 3060 Ti"
        ));
        assert!(!names_match("", "NVIDIA GeForce RTX 3060"));
        assert!(!names_match("NVIDIA GeForce RTX 3060", ""));
    }

    // --- M6 T3 §3.3: строки VRAM по картам ---

    /// Строки по картам: карта, бэкенд, устройство, свободно и её роли. Картами
    /// считаются ускорители движка плюс карты из раскладки ролей; CPU в карты не
    /// попадает. Функция чистая — проверяется без движка и GPU.
    #[test]
    fn cards_lines_show_per_card_roles_and_free() {
        use super::cards_lines;
        use crate::cluster::Device;
        use std::collections::BTreeMap;
        let dev = |idx: i32, backend: &str, name: &str, desc: &str| Device {
            bridge_device_index: idx,
            device_type: 1,
            memory_free: 3 * 1024 * 1024 * 1024,
            memory_total: 12 * 1024 * 1024 * 1024,
            backend: backend.to_string(),
            name: name.to_string(),
            description: desc.to_string(),
        };
        let devices = vec![
            dev(0, "CUDA", "CUDA0", "NVIDIA GeForce RTX 3060"),
            dev(1, "CPU", "CPU", "AMD Ryzen 7 5700G"),
        ];
        let mut roles = BTreeMap::new();
        roles.insert("chat".to_string(), 0);
        roles.insert("chat-2".to_string(), 0);
        roles.insert("embedding".to_string(), 1);
        let lines = cards_lines(&devices, &roles, &|c| {
            if c == 0 {
                Some(3269)
            } else {
                None
            }
        });
        assert_eq!(
            lines.len(),
            2,
            "CPU-устройство картой не считается: {lines:?}"
        );
        assert!(
            lines[0].contains("карта 0 (CUDA, NVIDIA GeForce RTX 3060)"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("свободно 3269 МиБ"), "{}", lines[0]);
        assert!(lines[0].contains("chat, chat-2"), "{}", lines[0]);
        assert!(lines[1].contains("нет замера"), "{}", lines[1]);
        assert!(lines[1].contains("embedding"), "{}", lines[1]);
        // Нет ни ускорителей, ни раскладки — нет и строк (не выдумываем карты).
        assert!(cards_lines(&[], &BTreeMap::new(), &|_| None).is_empty());
    }
}
