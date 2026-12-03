//! Роли и VRAM: шлюз к движку, оценки «модель + KV», выбор карты и реплики,
//! диспетчер вытеснения, арбитр и heartbeat.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 11»: часть бывшего `host.rs` —
//! [`ClusterShared`] (сериализация доступа к кластеру), бюджеты ожидания,
//! [`ClusterBackend`] с его полями и role-методами (`ensure_loaded`, `prepare`,
//! `uses`, `pick_chat_role`, `free_for_role`, `whisper_idle_evict`,
//! `spawn_arbiter`, `arbiter_tick`), модели ролей (whisper/диаризация) и
//! `pick_replica`. Логика и порядок решений не менялись.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use hds_diarize::Diarizer;

use crate::budget::{compute_buffer_mib, estimate_need_mib};
use crate::cluster::Cluster;
use crate::config::{self, GpuConfig, LlmHostConfig, Mode};
use crate::diar::{self, Backend as DiarBackend};
use crate::dispatch::{
    self, instance_use, plan_query, plan_transcribe, Demand, InstanceUse, Plan, Verdict,
};
use crate::error::{EngineError, Result};
use crate::facade::Backend;
use crate::gguf::{read_meta, KvBits};
use crate::pause::{read_heartbeat, IndexPause, PauseLease};
use crate::registry::RolePlan;
use crate::resident;
use crate::resident::Log;
use crate::vram::VramProbe;

/// Оценка «модель + KV» по ролям: сколько VRAM просит каждая роль при запросе.
///
/// Считается по конфигу и метаданным GGUF — **без обращения к движку**, поэтому
/// годится и для резидентного хоста, и для разового `llm_host status` без
/// кластера. Диспетчер (`dispatch::plan_query`) обязан получать те же числа, что
/// печатает `status`, иначе решение и отчёт разъезжаются.
/// Оценка «модель + KV» по ролям: сколько VRAM просит каждая роль при запросе.
///
/// Считается по конфигу и метаданным GGUF — **без обращения к движку**, поэтому
/// годится и для резидентного хоста, и для разового `llm_host status` без
/// кластера. Диспетчер (`dispatch::plan_query`) обязан получать те же числа, что
/// печатает `status`, иначе решение и отчёт разъезжаются.
pub fn role_needs(cfg: &LlmHostConfig, runtime_root: &Path) -> BTreeMap<String, u64> {
    let mut needs = BTreeMap::new();
    for rc in &cfg.roles {
        let model_path =
            match crate::runtime::resolve_model_checked(runtime_root, &rc.model_spec, &rc.role) {
                Ok(p) => p,
                Err(_) => continue, // роли без модели нечего планировать
            };
        let file_mib = std::fs::metadata(&model_path)
            .map(|m| m.len() >> 20)
            .unwrap_or(0);
        // роль на CPU (`-ngl 0`, например legacy-реранкер) VRAM не занимает: иначе
        // диспетчер считал бы её «кандидатом на вытеснение» и «освобождал» память,
        // которой она не держит
        let n_gpu_layers = if cfg.gpu.n_gpu_layers_set {
            cfg.gpu.n_gpu_layers
        } else {
            rc.legacy_n_gpu_layers.unwrap_or(cfg.gpu.n_gpu_layers)
        };
        if n_gpu_layers == 0 && config::role_base(&rc.role) != "whisper" {
            needs.insert(rc.role.clone(), 0);
            continue;
        }
        let parallel = cfg.parallel.max(1) as i64;
        // KV-тип роли учитываем в оценке: с нашим патчем движка `--cache-type-k/v`
        // доходит до llama.cpp, и q8_0 даёт примерно вдвое меньше KV у чата.
        let kv_bits = if rc.cache_type_k == Some(8) {
            KvBits::Q8_0
        } else {
            KvBits::F16
        };
        let need = match read_meta(&model_path) {
            Ok(meta) => {
                // `rc.n_ctx` — общий контекст (parallel × ctx_per_slot); llama.cpp
                // делит его между слотами, поэтому KV считаем от контекста слота
                // (M4 §3.1). Умножение общего контекста на parallel ещё раз
                // завышало оценку в `parallel` раз (при parallel = 1 не видно).
                let per_slot = crate::budget::per_slot_ctx(rc.n_ctx.max(0) as i64, parallel);
                let base = estimate_need_mib(&meta, file_mib, per_slot, parallel, kv_bits);
                // compute-буфер движка: масштабируется `n_ubatch`, и на больших значениях
                // (legacy embedding `--ubatch-size 8192`) это гигабайты — прежняя оценка
                // «модель + KV» их не видела вовсе.
                let ubatch = rc.n_ubatch.or(rc.n_batch).unwrap_or(2048).max(1) as i64;
                base + compute_buffer_mib(&meta, ubatch).ceil() as u64
            }
            // без метаданных считаем хотя бы вес файла (+5 %, как в оценке бюджета)
            Err(_) => file_mib + file_mib / 20,
        };
        needs.insert(rc.role.clone(), need);
    }
    needs
}

/// Инстансы глазами диспетчера: у каждого инстанса — **его собственная** оценка
/// «модель + KV» (замер A4: считать освобождаемое по запрошенной роли — враньё в
/// арифметике вытеснения), простой — из `idle`.
pub fn instance_uses(
    instances: &[crate::cluster::Instance],
    needs: &BTreeMap<String, u64>,
    idle: &BTreeMap<String, u64>,
) -> Vec<InstanceUse> {
    instances
        .iter()
        .map(|i| {
            let own = needs.get(&i.name).copied().unwrap_or(0);
            instance_use(
                i,
                &i.name.clone(),
                own,
                idle.get(&i.name).copied().unwrap_or(0),
            )
        })
        .collect()
}

/// Кластер, доступный из потоков фасада (§3 плана W2: «один владелец GPU»).
///
/// `Cluster` держит сырой указатель движка (FFI), поэтому сам по себе не `Send`;
/// фасад обслуживает запросы в потоках сокетов — значит доступ сериализуем
/// мьютексом: движок вызывается **из одного потока за раз**.
///
/// Обёртка над [`crate::gate::Gate`] добавлена после инцидента `W4_REPORT.md` §14:
/// зависший вызов движка держал мьютекс, а снаружи это выглядело как «резидент не
/// отвечает» (статус и роли ждали тот же мьютекс). Теперь видно **кто** держит
/// движок и **сколько**, а «наблюдательные» вызовы умеют ждать с бюджетом
/// ([`ClusterShared::try_with`]) и честно отдавать `Busy`.
pub struct ClusterShared(crate::gate::Gate<Cluster>);

// SAFETY: доступ к кластеру идёт только через шлюз ([`crate::gate::Gate`]):
// `with()`/`with_tagged()`/`try_with()` — эксклюзивно (управление кластером),
// `with_shared()`/`try_with_shared()` — параллельно для генерации (M4 T2).
// Методы `Cluster` берут `&self` (FFI-вызовы внутри), поэтому разделяемый доступ
// безопасен на уровне Rust; конкурентность самих запросов внутри движка
// обеспечивают слоты инстанса (патч P1: `wait_for_instance_slot` с дедлайном).
unsafe impl Send for ClusterShared {}
unsafe impl Sync for ClusterShared {}

/// Бюджет ожидания для «наблюдательных» вызовов (статус, `/props`, арбитр):
/// дольше ждать нет смысла — лучше честно сказать «движок занят».
pub const OBSERVE_BUDGET: Duration = Duration::from_millis(300);

/// Порог «долгого» вызова движка (мс): при превышении вызывающий пишет строку в лог
/// резидента и в heartbeat — чтобы инцидент вида «загрузка роли повисла» был виден
/// постфактум (зависший вызов из `W4_REPORT.md` §14 шёл 3 часа и не оставлял следов).
pub const SLOW_CALL_MS: u64 = 30_000;

/// Бюджет ожидания шлюза при загрузке/ожидании готовности роли (`ensure_loaded`,
/// `/internal/load`). Дольше ждать не нужно: движок либо отвечает, либо мы честно
/// говорим «занят» (`W4_REPORT.md` §14).
pub const LOAD_STEP_BUDGET: Duration = Duration::from_secs(30);

/// Бюджет ожидания шлюза для применения решения диспетчера. Если движок занят чужим
/// вызовом, вытеснение **откладывается**: вставать в очередь нельзя — именно это
/// превращало запрос в «резидент не отвечает».
pub const DISPATCH_BUDGET: Duration = Duration::from_millis(500);

/// Бюджет ожидания для фонового арбитра: занят движок — просто пропускаем такт
/// (арбитру не нужно решение «во что бы то ни стало»).
pub const ARBITER_BUDGET: Duration = Duration::from_millis(500);

/// Ошибка «движок занят»: клиент видит её как `503` вместо бесконечного ожидания.
pub(super) fn busy_err(busy: crate::gate::Busy) -> EngineError {
    EngineError::Other(format!("движок занят ({busy}) — попробуйте позже"))
}

/// Страж брошенных запросов (чистая функция — тестируется без движка): сработать,
/// если держатель — «engine» (запрос чата/эмбеддингов, а не служебная операция)
/// и он держится дольше порога. Порог 0 = страж выключен (никогда не срабатывает).
pub(super) fn abandoned_request_guard(
    busy: &crate::gate::Busy,
    engine_tag: &str,
    threshold_sec: u64,
) -> bool {
    threshold_sec > 0 && busy.what == engine_tag && busy.secs() >= threshold_sec
}

impl ClusterShared {
    pub fn new(cluster: Cluster) -> ClusterShared {
        ClusterShared(crate::gate::Gate::new(cluster))
    }

    /// Вызвать движок под мьютексом (единственный блокирующий путь к кластеру).
    pub fn with<T>(&self, f: impl FnOnce(&Cluster) -> T) -> T {
        self.0.with_tagged("engine", f)
    }

    /// То же, но с меткой операции — она попадает в `busy`/`status`/heartbeat
    /// (роль `embedding`, `wait_loaded`, `arbiter`…), поэтому зависший движок
    /// больше не выглядит безымянным.
    pub fn with_tagged<T>(&self, what: &str, f: impl FnOnce(&Cluster) -> T) -> T {
        self.0.with_tagged(what, f)
    }

    /// Ожидание с бюджетом: `Err(Busy)` — движок занят (внутри — кто и сколько).
    pub fn try_with<T>(
        &self,
        what: &str,
        budget: Duration,
        f: impl FnOnce(&Cluster) -> T,
    ) -> std::result::Result<T, crate::gate::Busy> {
        self.0.try_with(what, budget, f)
    }

    /// **Разделяемый** вызов для генерации (M4 T2): параллельно с другими
    /// генерациями, но не с управлением кластером (загрузка/выгрузка/арбитр).
    ///
    /// Метка занятости — `engine` (как у [`ClusterShared::with`]): страж брошенных
    /// запросов и heartbeat продолжают её узнавать.
    pub fn with_shared<T>(&self, f: impl FnOnce(&Cluster) -> T) -> T {
        self.0.with_shared_tagged("engine", f)
    }

    /// Разделяемый вызов с бюджетом: `Err(Busy)` — идёт управление кластером.
    pub fn try_with_shared<T>(
        &self,
        what: &str,
        budget: Duration,
        f: impl FnOnce(&Cluster) -> T,
    ) -> std::result::Result<T, crate::gate::Busy> {
        self.0.try_with_shared(what, budget, f)
    }

    /// Дождаться готовности инстанса, **не удерживая шлюз**: опрос шагами, между
    /// шагами замок свободен. Нужен всем, кто ждёт загрузку (`ensure_loaded`,
    /// `/internal/load`): иначе один ожидающий блокирует `status`, арбитр и другие роли
    /// — ровно то, что случилось в инциденте `W4_REPORT.md` §14 (загрузка держала
    /// мьютекс, а снаружи это выглядело как «резидент не отвечает»).
    pub fn wait_loaded_stepwise(
        &self,
        what: &str,
        id: crate::ffi::InstanceId,
        timeout: Duration,
    ) -> Result<crate::cluster::Instance> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.try_with(what, LOAD_STEP_BUDGET, |c| {
                c.instance_by_id(id).ok().flatten()
            }) {
                Ok(Some(inst)) if inst.is_loaded() || inst.is_failed() => return Ok(inst),
                Ok(Some(_)) => {}
                Ok(None) => {
                    return Err(EngineError::InstanceNotFound {
                        name: format!("id={id}"),
                    })
                }
                // шлюз занят чужим вызовом: ждём следующего шага, пока идёт таймаут
                Err(_) => {}
            }
            if Instant::now() >= deadline {
                return Err(EngineError::Other(format!(
                    "таймаут ожидания загрузки инстанса {id} ({timeout:?}): движок не ответил"
                )));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Кто держит движок сейчас (`None` — свободен).
    pub fn busy(&self) -> Option<crate::gate::Busy> {
        self.0.busy()
    }

    /// Последний долгий вызов `(что, мс)` — для `status`/heartbeat/логов.
    pub fn last_slow(&self) -> Option<(String, u64)> {
        self.0.last_slow()
    }

    /// Порог «долгого» вызова движка (мс) — при превышении пишем в лог и в heartbeat.
    pub fn set_slow_ms(&self, ms: u64) {
        self.0.set_slow_ms(ms);
    }
}

/// Нормализация имени устройства для сопоставления: нижний регистр, без
/// пунктуации, одиночные пробелы (`AMD Radeon(TM) Graphics` → `amd radeon tm graphics`).
pub(super) fn normalized_device_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// «Шумовые» токены имён, которые драйверы добавляют произвольно (`(TM)`, `(R)`):
/// после их удаления имена одной карты у движка, NVML и DXGI совпадают буквально.
pub(super) const DEVICE_NAME_NOISE: [&str; 3] = ["tm", "r", "reg"];

/// Значимые токены имени устройства (нормализация минус шумовые токены).
pub(super) fn device_name_tokens(s: &str) -> Vec<String> {
    normalized_device_name(s)
        .split_whitespace()
        .filter(|t| !DEVICE_NAME_NOISE.contains(t))
        .map(|t| t.to_string())
        .collect()
}

/// Совпадают ли устройство движка и проба VRAM (NVML/DXGI)?
///
/// Сверка **строгая**: после нормализации и удаления шумовых токенов списки
/// токенов должны совпасть точно. Это осознанный выбор: движок, NVML и DXGI
/// берут имя у одного драйвера, поэтому имена либо совпадают, либо различаются
/// по существу. «Мягкое» сопоставление по вхождению дало бы ложные срабатывания
/// (`RTX 3060` ⊂ `RTX 3060 Ti`, `Radeon Graphics` ⊂ `Radeon Vega Graphics`) и
/// привязало бы пробу **другой** карты — а это тот самый баг «мерим один GPU,
/// грузим на другой», от которого мы уходим. Не сопоставилось — проба не
/// используется (падаем на числа движка), и это безопаснее.
pub fn names_match(engine_desc: &str, probe_name: &str) -> bool {
    let a = device_name_tokens(engine_desc);
    let b = device_name_tokens(probe_name);
    !a.is_empty() && a == b
}

/// Сопоставить пробы VRAM с устройствами движка: bridge-индекс → проба.
///
/// Порядок предпочтения: NVML (источник истины на NVIDIA, R29) → DXGI
/// (вендор-нейтральный, Windows). Проба используется только для устройства с
/// совпавшим именем; устройство без совпадения остаётся на числах движка.
pub fn bind_device_probes(
    devices: &[crate::cluster::Device],
    nvml_index: u32,
) -> BTreeMap<i32, Arc<dyn VramProbe>> {
    let mut candidates: Vec<Arc<dyn VramProbe>> = Vec::new();
    // NVML: карта из конфига — первой, затем остальные NVIDIA-карты по индексу.
    if let Ok(p) = crate::vram::NvmlProbe::open(nvml_index) {
        candidates.push(Arc::new(p));
    }
    for idx in 0..8u32 {
        if idx == nvml_index {
            continue;
        }
        if let Ok(p) = crate::vram::NvmlProbe::open(idx) {
            candidates.push(Arc::new(p));
        }
    }
    #[cfg(windows)]
    if let Ok(adapters) = crate::vram::dxgi::DxgiProbe::open_all() {
        candidates.extend(
            adapters
                .into_iter()
                .map(|p| Arc::new(p) as Arc<dyn VramProbe>),
        );
    }
    let mut out: BTreeMap<i32, Arc<dyn VramProbe>> = BTreeMap::new();
    for dev in devices.iter().filter(|d| d.is_accelerator()) {
        let desc = dev.description_or_name();
        if let Some(p) = candidates.iter().find(|c| names_match(&desc, &c.name())) {
            out.insert(dev.bridge_device_index, Arc::clone(p));
        }
    }
    out
}

/// Основная часть — перенос из `bin/llm_host_facade.rs` (A5), поэтому поля и
/// порядок решений совпадают с проверенным живым прогоном (§7.3 `W2_REPORT.md`).
/// Убрать `PauseIndex` из плана для ролей, которые обслуживают **самого индексатора**.
///
/// `embedding`/`rerank` во время индексации вызывает сам индексатор; пауза
/// индексации на таких запросах — «индексатор ставит паузу себе»: файл
/// `index.pause` появляется/исчезает на каждом запросе эмбеддингов → UI мигает
/// «идёт ↔ пауза», а лог диспетчера растёт на две строки за запрос (живой
/// инцидент 05.10.2026, ноутбук во время первичной индексации). Пауза имеет
/// смысл для пользовательских запросов (chat) и транскрибации — их не трогаем.
/// Арифметика VRAM и остальные действия плана не меняются.
pub(super) fn strip_index_self_pause(plan: &mut Plan, role: &str) {
    if role == "embedding" || role == "rerank" {
        plan.actions
            .retain(|a| !matches!(a, crate::dispatch::Action::PauseIndex { .. }));
    }
}

pub struct ClusterBackend {
    /// Кластер движка. `None` в режимах `facade`/`off` — инстансов нет, запросы
    /// ролей отклоняются честной причиной (или проксируются, если есть upstream).
    pub(super) cluster: Option<Arc<ClusterShared>>,

    /// Инстансы по ролям (id из `create_instance`).
    pub(super) ids: BTreeMap<String, i64>,
    /// Модель и контекст роли — для `/props`.
    pub(super) model_path: BTreeMap<String, String>,
    pub(super) n_ctx: BTreeMap<String, i32>,
    /// Оценка «модель + KV» по ролям (для решений диспетчера).
    pub(super) needs: BTreeMap<String, u64>,
    pub(super) gpu: GpuConfig,
    pub(super) vram_probe: Option<Arc<dyn VramProbe>>,
    /// Устройства движка на старте — источник сопоставления проб VRAM с GPU.
    pub(super) devices: Vec<crate::cluster::Device>,
    /// Проба VRAM, **привязанная к устройству** (bridge-индекс → проба).
    ///
    /// Зачем: на машине с двумя GPU измерять одну карту, а грузить модель на
    /// другую — грубая ошибка (живой замер 05.10.2026: NVML мерил RTX (свободно
    /// 3569 МиБ), а роль выбиралась на встроенную AMD с 31 ГиБ свободных → ложный
    /// «не хватает VRAM»). Привязка — по имени устройства (`names_match`).
    pub(super) probes: BTreeMap<i32, Arc<dyn VramProbe>>,
    pub(super) pause: Arc<IndexPause>,
    /// Диспетчер включён (флаг `--dispatcher on`).
    pub(super) dispatch_enabled: bool,
    /// Параллелизм слотов (`llama_server.parallel`) — для `/props`.
    pub(super) parallel: i32,
    /// Журнал решений диспетчера (для `--json`, логов и `status`).
    pub(super) decisions: Mutex<Vec<String>>,
    /// Последнее решение диспетчера — его печатает `status` (не прогноз: резидент
    /// знает факт).
    pub(super) last_plan: Mutex<Option<Plan>>,
    /// Простой инстансов: время последнего запроса/загрузки.
    pub(super) last_used: Mutex<BTreeMap<String, Instant>>,
    /// Флаг остановки процесса: выставляет `/internal/stop`.
    pub(super) stop: Arc<AtomicBool>,
    /// Лог резидентно процесса (консоль + `data/logs/llm-host.log`).
    pub(super) log: Arc<Log>,
    pub(super) started: Instant,
    pub(super) pid: u32,
    // --- данные для `/internal/status` (отчёт собирается на живых данных) ---
    pub(super) cfg: LlmHostConfig,
    pub(super) runtime_root: PathBuf,
    pub(super) engine_dir: Option<PathBuf>,
    pub(super) baseline_used_mib: Option<u64>,
    pub(super) planned: Vec<RolePlan>,
    pub(super) pause_dir: PathBuf,
    pub(super) pid_path: PathBuf,
    pub(super) log_path: PathBuf,
    /// Режим работы: `embedded` (кластер) | `facade` (проксирование) | `off`.
    pub(super) mode: Mode,
    /// Базовые URL внешнего владельца по ролям (режим `facade`).
    pub(super) upstream: BTreeMap<String, String>,
    /// W3 + M6 T2 §3.5: транскрибаторы whisper **по картам** (bridge-индекс → клетка).
    /// Один экземпляр на карту, один файл за раз (per-card mutex); разные файлы на
    /// разных картах идут параллельно. Ключ `-1` — CPU.
    pub(super) whisper: Mutex<BTreeMap<i32, Arc<WhisperCell>>>,
    /// M6 T2 §3.6: роли-реплики чата (`chat`, `chat-2`, …) — запросы фасада
    /// раскидываются по ним **least-busy**, при равенстве — round-robin.
    pub(super) chat_roles: Vec<String>,
    /// Счётчик round-robin между равнозагруженными репликами (атомарный: фасад
    /// обслуживает запросы в потоках сокетов).
    pub(super) chat_rr: std::sync::atomic::AtomicUsize,
    /// M6 T2 §3.5/§3.6: карты, на которых разрешена транскрибация (роли
    /// `whisper`, `whisper-2`, …): один экземпляр на карту, карту под файл
    /// выбираем по свободной VRAM (числа — в логе).
    pub(super) whisper_cards: Vec<(String, i32)>,
    /// M6 T3 §3.3: карта каждой роли (`role → bridge-индекс`) — из поднятого плана.
    ///
    /// Диспетчер считает бюджет и вытеснение **по карте роли**, а не по «целевой
    /// карте» `gpu.device_index`: на машине с несколькими GPU нехватка на одной
    /// карте не должна выгружать роли с другой. Пусто (нет раскладки/одна карта) —
    /// поведение до M6 сохраняется.
    pub(super) role_cards: BTreeMap<String, i32>,
    /// T3.1 (§6): сейчас идёт задание автотранскрибации — индексация и предохранитель
    /// простоя не вытесняют транскрибатор, пока он работает. Запрос чата/поиска
    /// вытеснить его **может** (приоритет 1 > 2).
    pub(super) transcribe_active: Arc<AtomicBool>,
    /// P3 (§2.2 анонимизации): активен lease роли `anon` — anon единственный
    /// владелец GPU, новые роли не загружаются до `/internal/anon/exit`.
    pub(super) anon_lease: Arc<AtomicBool>,
    /// Страж брошенных запросов: порог одного вызова движка в секундах
    /// (`gpu.abandoned_request_sec`; 0 — выключен).
    pub(super) abandoned_request_sec: u64,
    /// W4: настройки диаризации (`diarization.*`) — backend, модель, EP, вход ASR.
    pub(super) diar: diar::DiarSettings,
    /// Backend по умолчанию (конфиг или авто по решению №10) — кэш решения.
    pub(super) diar_auto: OnceLock<DiarBackend>,
    /// Nemotron-3: проверенная модель и ORT-сессия; переиспользуются между
    /// заданиями (`run_*` требует `&mut`, поэтому под `Mutex`).
    pub(super) nemotron: Mutex<Option<Diarizer>>,
    /// Явный `index.ffmpeg_cmd` (остальной поиск — `diar::find_ffmpeg`).
    pub(super) ffmpeg: Option<PathBuf>,
}

/// Ленивый транскрибатор whisper под `Mutex` (raw-указатели bridge ⇒ `!Send/!Sync`;
/// доступ строго под `Mutex`, поэтому `Send+Sync` помечаем вручную — как
/// [`ClusterShared`]).
pub(super) struct WhisperCell(pub(super) Mutex<crate::whisper::Whisper>);
unsafe impl Send for WhisperCell {}
unsafe impl Sync for WhisperCell {}

/// Дополнительный буфер whisper на GPU (compute/KV сверх веса модели), МиБ —
/// для проверки VRAM-бюджета перед созданием (критерий приёмки W3).
pub(super) const WHISPER_OVERHEAD_MIB: u64 = 256;

/// Решение об устройстве whisper по VRAM (чистая логика — тестируется без движка).
///
/// `free == None` (NVML недоступен) — доверяем запросу (best effort). Иначе, если
/// свободной VRAM меньше «модель + буфер + резерв», возвращаем CPU (`-1`) и причину.
pub(super) fn whisper_device(
    gpu: i32,
    model_mib: u64,
    reserve_mb: u64,
    free: Option<u64>,
) -> (i32, Option<String>) {
    if gpu < 0 {
        return (gpu, None);
    }
    let need = model_mib + WHISPER_OVERHEAD_MIB + reserve_mb;
    match free {
        Some(f) if f < need => (
            -1,
            Some(format!(
                "свободно {f} МиБ < {need} (модель {model_mib} + буфер \
                 {WHISPER_OVERHEAD_MIB} + резерв {reserve_mb})"
            )),
        ),
        _ => (gpu, None),
    }
}

/// R3.4 (PLAN_TRANSCRIBE_SERVICE): каталоги моделей в порядке приоритета —
/// env `HDS_MODELS_DIR` → `%ProgramData%\hermes-disk-search\models` (машинный, виден
/// службам под LocalSystem) → общий каталог движка `%APPDATA%\OpenResearchTools\models`.
/// Перебор идёт по списку: первый каталог с найденной моделью побеждает.
pub(super) fn models_roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("HDS_MODELS_DIR") {
        if !v.is_empty() {
            out.push(PathBuf::from(v));
        }
    }
    if let Some(pd) = std::env::var_os("ProgramData") {
        let p = PathBuf::from(pd);
        if !p.as_os_str().is_empty() {
            out.push(p.join("hermes-disk-search").join("models"));
        }
    }
    if let Some(base) = directories::BaseDirs::new() {
        out.push(base.config_dir().join("OpenResearchTools").join("models"));
    }
    out
}

/// whisper-модель из общего каталога моделей: `*.bin`/`*.gguf` в каталоге `*whisper*`.
///
/// R3.4: каталоги перебираются в приоритете [`models_roots`].
pub(super) fn default_whisper_model() -> Option<PathBuf> {
    for root in models_roots() {
        if let Some(p) = whisper_in_dir(&root) {
            return Some(p);
        }
    }
    None
}

/// Поиск whisper-модели в одном каталоге моделей.
pub(super) fn whisper_in_dir(root: &std::path::Path) -> Option<PathBuf> {
    for e in std::fs::read_dir(root).ok()?.flatten() {
        let dir = e.path();
        let is_whisper = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase().contains("whisper"))
            .unwrap_or(false);
        if !dir.is_dir() || !is_whisper {
            continue;
        }
        for f in std::fs::read_dir(&dir).ok()?.flatten() {
            let p = f.path();
            let ok = p
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("bin") || x.eq_ignore_ascii_case("gguf"))
                .unwrap_or(false);
            if ok {
                return Some(p);
            }
        }
    }
    None
}

/// sortformer-модель диаризации из общего каталога моделей: первый `*.gguf` в
/// каталоге `*sortformer*`. R3.4: каталоги перебираются в приоритете [`models_roots`].
pub(super) fn default_diarization_model() -> Option<PathBuf> {
    for root in models_roots() {
        if let Some(p) = diarization_in_dir(&root) {
            return Some(p);
        }
    }
    None
}

/// Поиск sortformer-модели в одном каталоге моделей.
pub(super) fn diarization_in_dir(root: &std::path::Path) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .map(|n| n.to_string_lossy().to_lowercase().contains("sortformer"))
                    .unwrap_or(false)
        })
        .collect();
    dirs.sort();
    for dir in dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|f| f.path())
            .filter(|p| {
                p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| x.eq_ignore_ascii_case("gguf"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        if let Some(p) = files.into_iter().next() {
            return Some(p);
        }
    }
    None
}

/// Взводит флаг «идёт задание автотранскрибации» и снимает его на `Drop` (§6, T3.1).
///
/// Флаг читают `uses()`/`whisper_idle_evict()`: индексация и предохранитель простоя
/// не вытесняют транскрибатор **во время работы**. Запрос чата/поиска вытеснить его
/// может — приоритет 1 > 2.
pub(super) struct TranscribeGuard(Arc<AtomicBool>);

impl TranscribeGuard {
    pub(super) fn set(flag: &Arc<AtomicBool>) -> TranscribeGuard {
        flag.store(true, Ordering::Relaxed);
        TranscribeGuard(Arc::clone(flag))
    }
}

impl Drop for TranscribeGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Оценка VRAM задания автотранскрибации: whisper-модель + sortformer + буфер.
///
/// Считается по размерам файлов (замер T0.1: turbo 1549 МБ + sortformer 449 МБ,
/// фактическая дельта VRAM ≈ 0,86 ГБ) — этого достаточно для решения арбитра.
pub(super) fn transcribe_need_mib(whisper: &Path, diar: Option<&Path>) -> u64 {
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len() >> 20).unwrap_or(0);
    size(whisper) + diar.map(size).unwrap_or(0) + WHISPER_OVERHEAD_MIB
}

/// F9 (ревью M6): `diarization_required` тела сильнее `diarization.required` хоста.
///
/// Ключ аддитивный (старые клиенты его не шлют): нет ключа ⇒ конфиг; `false` ⇒
/// сбой диаризации не валит задание (для `nemotron3` — `.md` без меток и
/// `diarization.enabled: false`). Legacy `sortformer` деградации не умеет и при
/// сбое всё равно отказывает — это пишется в лог.
pub(super) fn pick_required(body: &Value, configured: bool) -> bool {
    body.get("diarization_required")
        .and_then(|v| v.as_bool())
        .unwrap_or(configured)
}

/// Выбор реплики под запрос (M6 §3.6): **least-busy**, при равенстве —
/// round-robin. Чистая функция (загрузки передаются аргументом) — тестируется
/// без движка; порядок реплик — как в конфиге (`chat`, `chat-2`, …).
pub fn pick_replica<'a>(
    roles: &'a [String],
    loads: &BTreeMap<String, i32>,
    rr: &std::sync::atomic::AtomicUsize,
) -> Option<&'a str> {
    if roles.is_empty() {
        return None;
    }
    if roles.len() == 1 {
        return Some(roles[0].as_str());
    }
    let min = roles
        .iter()
        .map(|r| loads.get(r).copied().unwrap_or(0))
        .min()
        .unwrap_or(0);
    let idle: Vec<&String> = roles
        .iter()
        .filter(|r| loads.get(*r).copied().unwrap_or(0) == min)
        .collect();
    let idx = rr.fetch_add(1, Ordering::Relaxed) % idle.len();
    Some(idle[idx].as_str())
}

impl ClusterBackend {
    /// Кластер движка или объяснение, почему его нет (режим `llm_server.mode`).
    pub(super) fn cl(&self) -> Result<&Arc<ClusterShared>> {
        self.cluster.as_ref().ok_or_else(|| {
            EngineError::Other(match self.mode {
                Mode::Off => "LLM выключен (llm_server.mode: off) — инстансы не создаются, \
                     поиск работает только по FTS"
                    .to_string(),
                Mode::Facade => "режим llm_server.mode: facade — своих инстансов нет, роли держит \
                     внешний OpenAI-совместимый сервер"
                    .to_string(),
                Mode::Embedded => "кластер движка не создан".to_string(),
            })
        })
    }

    /// Свободная VRAM — NVML (источник истины, R29) или DXGI (вендор-нейтральный
    /// фолбэк Windows); `None` — измерить нечем.
    pub(super) fn free_mib(&self) -> Option<u64> {
        self.vram_probe
            .as_ref()
            .and_then(|p| p.snapshot())
            .map(|v| v.free_mib)
    }

    /// Bridge-индекс устройства, выбранного для ролей (`gpu.device_index`).
    ///
    /// Именно это устройство получит инстанс, поэтому и измерять надо его, а не
    /// «первую карту системы» (на машинах с iGPU + dGPU это разные GPU).
    pub(super) fn target_bridge_index(&self) -> Option<i32> {
        match crate::device::selection_from_config_index(self.gpu.device_index, &self.devices) {
            Ok(crate::device::DeviceSelection::Csv(csv)) => {
                csv.split(',').next()?.trim().parse::<i32>().ok()
            }
            _ => None,
        }
    }

    /// Живые числа движка по устройству (неблокирующе: движок занят → `None`).
    pub(super) fn engine_free_mib(&self, bridge_index: i32) -> Option<u64> {
        let cluster = self.cluster.as_ref()?;
        let devices = cluster
            .try_with("devices", DISPATCH_BUDGET, |c| c.devices())
            .ok()?
            .ok()?;
        devices
            .iter()
            .find(|d| d.bridge_device_index == bridge_index)
            .map(|d| d.memory_free >> 20)
    }

    /// Имя устройства движка по bridge-индексу (`CUDA0`/`Vulkan0`/`Metal0`/`CPU`).
    ///
    /// Раньше имя диаризации хардкодилось `CUDA{gpu}` — валидно только для
    /// CUDA-сборки движка; на Vulkan/Metal-сборках такого бэкенда нет, и
    /// диаризация падала «failed to initialize backend: CUDA0» (живой инцидент
    /// 05.10.2026, ноутбук AMD). Для CPU-пути (`gpu < 0`) возвращаем `None` —
    /// движок сам оставит диаризацию на CPU (`whisper_no_gpu`).
    pub(super) fn engine_device_name(&self, bridge_index: i32) -> Option<String> {
        if bridge_index < 0 {
            return None;
        }
        let cluster = self.cluster.as_ref()?;
        let devices = cluster
            .try_with("devices", DISPATCH_BUDGET, |c| c.devices())
            .ok()?
            .ok()?;
        devices
            .iter()
            .find(|d| d.bridge_device_index == bridge_index)
            .map(|d| d.name.clone())
    }

    /// Свободная VRAM **целевого устройства** — то, чем распоряжается диспетчер.
    ///
    /// Берём минимум из двух сигналов: проба (NVML/DXGI — «сколько разрешено ОС»)
    /// и живые числа движка по тому же устройству («сколько видит его бэкенд»).
    /// На UMA-системах (iGPU, Metal) второе — реальная граница: DXGI-бюджет там
    /// заметно больше heap движка (замер 05.10.2026: бюджет iGPU 48 ГиБ против
    /// heap 16 ГиБ). Если проба не сопоставилась — используем числа движка с
    /// оговоркой R29 (лучше, чем «нет замера»: движок — тот, кто аллоцирует).
    pub(super) fn target_free_mib(&self) -> Option<u64> {
        let idx = self.target_bridge_index()?;
        let by_probe = self
            .probes
            .get(&idx)
            .and_then(|p| p.snapshot())
            .map(|v| v.free_mib);
        match (by_probe, self.engine_free_mib(idx)) {
            (Some(p), Some(e)) => Some(p.min(e)),
            (Some(p), None) => Some(p),
            (None, Some(e)) => Some(e),
            (None, None) => None,
        }
    }

    /// Свободная VRAM **заданной** карты (проба по bridge-индексу, минимум с
    /// числами движка) — для выбора карты под транскрибацию (M6 §3.6).
    ///
    /// `None` — замера нет (например UMA/AMD: NVML карту не мерит) — это честное
    /// «нет замера», а не догадка; решение тогда по числам движка/фолбэку.
    pub(super) fn card_free_mib(&self, bridge_index: i32) -> Option<u64> {
        if bridge_index < 0 {
            return None;
        }
        let by_probe = self
            .probes
            .get(&bridge_index)
            .and_then(|p| p.snapshot())
            .map(|v| v.free_mib);
        match (by_probe, self.engine_free_mib(bridge_index)) {
            (Some(p), Some(e)) => Some(p.min(e)),
            (Some(p), None) => Some(p),
            (None, Some(e)) => Some(e),
            (None, None) => None,
        }
    }

    /// Свободная VRAM **карты роли** (M6 T3 §3.3): проба ↔ числа движка по её
    /// bridge-индексу. Роль без раскладки — как раньше: целевое устройство
    /// (`gpu.device_index`), то есть одна карта на все роли.
    pub(super) fn free_for_role(&self, role: &str) -> Option<u64> {
        match self.role_cards.get(role).copied() {
            Some(card) => self.card_free_mib(card),
            None => self.target_free_mib(),
        }
    }

    /// Инстансы **карты роли** — бюджет и вытеснение внутри неё (M6 T3 §3.3).
    ///
    /// Роль без раскладки карт не ограничивает: отдаём все инстансы (компат).
    pub(super) fn uses_for_role(&self, role: &str, uses: Vec<InstanceUse>) -> Vec<InstanceUse> {
        let card = self.role_cards.get(role).copied();
        crate::dispatch::on_card(&uses, card)
    }

    /// Карта под файл транскрибации (M6 §3.6): среди настроенных ролей
    /// `whisper*` выбираем карту с максимальной свободной VRAM (числа — в логе),
    /// один файл — одна карта (split отвергнут). Ролей не настроено — остаётся
    /// исторический дефолт (bridge-индекс 0, дальше решает `whisper_device`).
    pub(super) fn pick_whisper_card(&self, model_mib: u64) -> i32 {
        if self.whisper_cards.is_empty() {
            return 0;
        }
        let need = model_mib + WHISPER_OVERHEAD_MIB + self.gpu.reserve_mb;
        let mut best: Option<(i32, u64, String)> = None;
        for (role, card) in &self.whisper_cards {
            let free = self.card_free_mib(*card);
            self.log.line(&format!(
                "[whisper] карта {card} (роль {role}): свободно {} — нужно {need} МиБ \
                 (модель {model_mib} + буфер {WHISPER_OVERHEAD_MIB} + резерв {})",
                free.map(|f| f.to_string())
                    .unwrap_or_else(|| "нет замера".to_string()),
                self.gpu.reserve_mb
            ));
            let fits = free.map(|f| f >= need).unwrap_or(true);
            if fits {
                // «нет замера» считаем свободной: движок сам решит (как раньше)
                let score = free.unwrap_or(u64::MAX);
                match &best {
                    Some((_, s, _)) if *s >= score => {}
                    _ => best = Some((*card, score, role.clone())),
                }
            }
        }
        match best {
            Some((card, score, role)) => {
                self.log.line(&format!(
                    "[whisper] выбрана карта {card} (роль {role}): свободно {} МиБ ≥ нужно \
                     {need} МиБ — файл пойдёт на неё (§3.6: один файл — одна карта)",
                    if score == u64::MAX {
                        "нет замера".to_string()
                    } else {
                        score.to_string()
                    }
                ));
                card
            }
            None => {
                let card = self.whisper_cards[0].1;
                self.log.line(&format!(
                    "[whisper] ни одна карта не даёт {need} МиБ — берём карту {card}: \
                     `whisper_device` уведёт на CPU по VRAM-бюджету (§3.6)"
                ));
                card
            }
        }
    }

    pub(super) fn id_of(&self, role: &str) -> Result<i64> {
        self.cl()?;
        self.ids.get(role).copied().ok_or_else(|| {
            EngineError::Other(format!(
                "инстанс роли '{role}' не создан (нет модели или роли нет в конфиге)"
            ))
        })
    }

    /// Загружена ли роль прямо сейчас (M4 T2).
    ///
    /// Разделяемый доступ: эксклюзивный `with` при занятом генерацией движке
    /// просто встал бы в очередь за ней и вернул бы сериализацию, которую T2 и
    /// убирает. Ошибки/занятость трактуем как «не загружена» — тогда вызывающий
    /// идёт штатным путём (`prepare` + `ensure_loaded`).
    pub(super) fn role_loaded(&self, role: &str) -> bool {
        let (Ok(cl), Ok(id)) = (self.cl(), self.id_of(role)) else {
            return false;
        };
        cl.try_with_shared("check", OBSERVE_BUDGET, |c| {
            c.instance_by_id(id)
                .ok()
                .flatten()
                .map(|i| i.is_loaded())
                .unwrap_or(false)
        })
        .unwrap_or(false)
    }

    /// Загрузить роль, если она выгружена, и дождаться готовности.
    ///
    /// Нужен не только для `LOAD_ON_DEMAND`: диспетчер может выгрузить чат, чтобы
    /// отдать память другой роли (§8.6.2), и следующий запрос обязан его вернуть.
    pub(super) fn ensure_loaded(&self, role: &str) -> Result<i64> {
        let cl = self.cl()?;
        let id = self.id_of(role)?;
        let loaded = cl.with_tagged("instances", |c| {
            c.instance_by_id(id)
                .ok()
                .flatten()
                .map(|i| i.is_loaded())
                .unwrap_or(false)
        });
        if !loaded {
            let load_tag = format!("load:{role}");
            // `load_instance` идёт секунды (модель с диска) — это нормально, но и сама
            // загрузка, и ожидание готовности берут бюджет, а не «ждут вечно»: замок
            // между шагами свободен (§14).
            cl.try_with(&load_tag, LOAD_STEP_BUDGET, |c| c.load(id))
                .map_err(|busy| {
                    EngineError::Other(format!(
                        "движок занят ({busy}) — роль '{role}' не загрузить за {} с",
                        LOAD_STEP_BUDGET.as_secs()
                    ))
                })??;
            let wait_tag = format!("wait_loaded:{role}");
            cl.wait_loaded_stepwise(&wait_tag, id, Duration::from_secs(300))?;
        }
        self.note_used(role);
        Ok(id)
    }

    /// Отметить, что роль работала (для `gpu.evict_idle_sec`).
    pub(super) fn note_used(&self, name: &str) {
        if let Ok(mut m) = self.last_used.lock() {
            m.insert(name.to_string(), Instant::now());
        }
    }

    /// Простой по инстансам в секундах (для арбитра).
    pub(super) fn idle_map(&self) -> BTreeMap<String, u64> {
        let now = Instant::now();
        self.last_used
            .lock()
            .map(|m| {
                m.iter()
                    .map(|(k, t)| (k.clone(), now.duration_since(*t).as_secs()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Инстансы кластера глазами диспетчера (с оценками и простоем).
    ///
    /// Ожидание ограничено [`OBSERVE_BUDGET`]: если движок занят (загрузка/инференс
    /// другой роли), арбитр и `status` получают пустой список и **busy**-метку, а не
    /// встают в очередь за зависшим вызовом (инцидент `W4_REPORT.md` §14).
    pub(super) fn uses(&self) -> Vec<InstanceUse> {
        let instances = self
            .cluster
            .as_ref()
            .and_then(|c| {
                c.try_with("instances", OBSERVE_BUDGET, |x| x.instances())
                    .ok()
            })
            .and_then(|r| r.ok())
            .unwrap_or_default();
        let mut uses = instance_uses(&instances, &self.needs, &self.idle_map());
        // M6 T3 §3.3: помечаем карту инстанса (имя инстанса = имя роли) — по ней
        // диспетчер считает бюджет и ограничивает вытеснение картой.
        for u in uses.iter_mut() {
            if let Some(card) = self.role_cards.get(&u.name).copied() {
                u.card = Some(card);
            }
        }
        // §6 (T3.1): пока идёт задание автотранскрибации, помечаем его носитель —
        // индексация и предохранитель простоя его не вытесняют.
        if self.transcribe_active.load(Ordering::Relaxed) {
            for u in uses.iter_mut() {
                if u.role == crate::dispatch::TRANSCRIBE_TRANSPORT_ROLE {
                    u.transcribe_active = true;
                }
            }
        }
        uses
    }

    /// Загрузка чат-реплик (M6 §3.6): активные + ожидающие запросы инстанса.
    ///
    /// Читается неблокирующе (`OBSERVE_BUDGET`): занят движок — считаем, что
    /// загрузки неизвестны (0), и решает round-robin; запрос всё равно попадёт
    /// в реплику.
    pub(super) fn chat_loads(&self) -> BTreeMap<String, i32> {
        let instances = self
            .cluster
            .as_ref()
            .and_then(|c| {
                c.try_with("chat:pick", OBSERVE_BUDGET, |x| x.instances())
                    .ok()
            })
            .and_then(|r| r.ok())
            .unwrap_or_default();
        self.chat_roles
            .iter()
            .map(|role| {
                let load = self
                    .ids
                    .get(role)
                    .and_then(|id| instances.iter().find(|i| i.id == *id))
                    .map(|i| i.active_request_count + i.queued_request_count)
                    .unwrap_or(0);
                (role.clone(), load)
            })
            .collect()
    }

    /// Реплика чата под запрос: least-busy, при равенстве — round-robin (§3.6).
    /// `None` — чат-роль не поднята вовсе.
    pub(super) fn pick_chat_role(&self) -> Option<String> {
        pick_replica(&self.chat_roles, &self.chat_loads(), &self.chat_rr).map(|s| s.to_string())
    }

    /// Перед запросом: решить по VRAM и применить решение (ARB-1/ARB-2).
    ///
    /// Возвращает `PauseLease`, который держится до конца запроса: на `Drop` пауза
    /// снимается (если ставили её мы) — индексные роли вернутся сами.
    ///
    /// `Err` — после вытеснения памяти всё ещё не хватает: запрос надо отклонить с
    /// отчётом (`Verdict::NotEnough`), **без авто-деградации** (§8.6.2).
    pub(super) fn prepare(&self, role: &str) -> Result<Option<PauseLease>> {
        let need = self.needs.get(role).copied().unwrap_or(0);
        self.prepare_demand(role, need, false)
    }

    /// Как [`ClusterBackend::prepare`], но потребность задаётся явно, и можно выбрать
    /// план **автотранскрибации** ([`plan_transcribe`], §6).
    ///
    /// Нужно потому, что у логической роли `transcribe` нет инстанса в кластере:
    /// её потребность (whisper + sortformer + буфер) считает вызывающий.
    pub(super) fn prepare_demand(
        &self,
        role: &str,
        need: u64,
        transcribe: bool,
    ) -> Result<Option<PauseLease>> {
        if !self.dispatch_enabled {
            return Ok(None);
        }
        // P3 (§2.2): пока активен lease анонимизации, anon — единственный
        // владелец GPU: новые роли не загружаются (иначе chat/индексация
        // перезаняли бы карту у GLiNER). Роли вернутся по потребности после
        // /internal/anon/exit.
        if self.anon_lease.load(Ordering::Relaxed) {
            return Err(EngineError::Other(format!(
                "GPU занят анонимизацией (lease 'anon'): роль '{role}' не загружается, \
                 пока аренда не снята"
            )));
        }
        if need == 0 {
            return Ok(None);
        }
        let plan = {
            // сколько освободит каждый инстанс — по ЕГО собственной роли, а не по
            // запрошенной: иначе арифметика вытеснения врёт (поймано живым прогоном)
            let uses = self.uses_for_role(role, self.uses());
            let demand = Demand::new(role, need);
            let mut plan = if transcribe {
                plan_transcribe(&self.gpu, self.free_for_role(role), &demand, &uses)
            } else {
                plan_query(&self.gpu, self.free_for_role(role), &demand, &uses)
            };
            if let Some(card) = self.role_cards.get(role).copied() {
                plan.notes.push(format!(
                    "карта роли '{role}' — {card}: бюджет и вытеснение в её пределах (M6 §3.3)"
                ));
            }
            strip_index_self_pause(&mut plan, role);
            plan
        };
        // Применяем решение к движку — но **с бюджетом**: если движок занят чужим
        // вызовом (загрузка/инференс другой роли), вытеснение откладываем. Ждать
        // нельзя: именно ожидание за чужим вызовом превращало запрос в «резидент не
        // отвечает» (`W4_REPORT.md` §14), а запрос без вытеснения обычно проходит —
        // движок сам поднимет роль (`LOAD_ON_DEMAND`) или честно откажет.
        let mut defer_line: Option<String> = None;
        let deferred = match self
            .cl()?
            .try_with("dispatcher", DISPATCH_BUDGET, |cluster| {
                dispatch::apply(cluster, &self.pause, &plan)
            }) {
            Ok(log) => {
                for line in plan.lines().iter().chain(log.iter()) {
                    self.log.line(&format!("[dispatcher] {line}"));
                }
                false
            }
            Err(busy) => {
                defer_line = Some(format!("движок занят ({busy}) — вытеснение отложено"));
                self.log.line(&format!(
                    "[dispatcher] {}",
                    defer_line.as_deref().unwrap_or("")
                ));
                true
            }
        };
        let verdict_str = plan.verdict.as_str().to_string();
        if let Ok(mut d) = self.decisions.lock() {
            d.push(format!("{role}: {verdict_str}"));
            d.extend(plan.lines());
            if let Some(why) = &defer_line {
                d.push(format!("[deferred] {why}"));
            }
        }
        // Verdict::Unknown («замера нет — решает движок») — это пропуск запроса,
        // а не отказ: план уже содержит EnsureLoaded. Раньше Unknown трактовался
        // как «не хватает» и отклонялся с вводящим в заблуждение «свободно ?» —
        // на машинах без NVML (AMD/Intel) автотранскрибация не проходила вовсе
        // (живой инцидент 05.10.2026).
        let verdict_ok = plan.verdict.is_ok() || matches!(plan.verdict, Verdict::Unknown);
        if let Ok(mut last) = self.last_plan.lock() {
            *last = Some(plan);
        }
        if !verdict_ok && !deferred {
            // Паузу мы поставили «под запрос» (действие PauseIndex), но запрос
            // отклонён — снимаем её здесь же: иначе неудавшийся запрос оставит
            // индексацию стоящей навсегда (R30: «индексация встала»). Чужую паузу
            // `resume` не трогает — только нашу.
            let _ = self.pause.resume();
            return Err(EngineError::Other(format!(
                "не хватает VRAM для роли '{role}': нужно {need} МиБ, свободно {}; \
                 вытеснение не помогло — авто-деградации нет (gpu.model_policy: {})",
                self.free_for_role(role)
                    .map(|f| f.to_string())
                    .unwrap_or_else(|| "?".to_string()),
                self.cfg.model_policy
            )));
        }
        if !verdict_ok {
            // Вытеснение не выполнено (движок занят), а вердикт «не хватает» — это наша
            // оценка, а не приговор: движок умеет выгружать сам. Отдаём запрос как есть —
            // откажет, и клиент получит честную ошибку движка.
            self.log.line(&format!(
                "[dispatcher] вердикт {verdict_str}: вытеснение не выполнено — запрос \
                 '{role}' отдаём движку как есть"
            ));
        }
        Ok(self.pause.lease(&format!("запрос роли {role}")).ok())
    }

    /// Базовый URL внешнего владельца роли (режим `llm_server.mode: facade`).
    pub(super) fn upstream_for(&self, role: &str) -> Option<String> {
        if self.mode != Mode::Facade {
            return None;
        }
        self.upstream
            .get(role)
            .or_else(|| self.upstream.get("*"))
            .filter(|u| !u.trim().is_empty())
            .cloned()
    }

    /// Роли, которыми управляет фасад (есть инстанс или upstream).
    pub(super) fn known_roles(&self) -> Vec<String> {
        let mut v: Vec<String> = self.ids.keys().cloned().collect();
        for r in self.upstream.keys() {
            if r != "*" && !v.contains(r) {
                v.push(r.clone());
            }
        }
        v
    }

    /// Снимок состояния резидента для heartbeat-файла (L1, `W4_REPORT.md` §15).
    ///
    /// Собирается **без** обращения к движку: занятость читается с гейта
    /// ([`ClusterShared::busy`]), VRAM — из NVML плюс атрибуция по процессам (PDH).
    /// Именно поэтому heartbeat обновляется, даже когда движок занят и HTTP не отвечает.
    pub fn heartbeat(&self, pid: u32, uptime_sec: u64, ts_unix: u64) -> resident::Heartbeat {
        let used = self
            .vram_probe
            .as_ref()
            .and_then(|p| p.snapshot())
            .map(|s| s.used_mib)
            .unwrap_or(0);
        let attribution = crate::gpuattr::attribution_for_current_process(used);
        let busy = self
            .cluster
            .as_ref()
            .and_then(|cl| cl.busy())
            .map(|b| b.to_string());
        let (last_slow_what, last_slow_ms) =
            match self.cluster.as_ref().and_then(|cl| cl.last_slow()) {
                Some((what, ms)) => (Some(what), Some(ms)),
                None => (None, None),
            };
        let has_vram = used > 0;
        resident::Heartbeat {
            pid,
            uptime_sec,
            ts_unix,
            busy,
            last_slow_what,
            last_slow_ms,
            vram_ours_mib: has_vram.then_some(attribution.ours_mib),
            vram_foreign_mib: has_vram.then_some(attribution.foreign_mib),
            vram_total_used_mib: has_vram.then_some(attribution.total_used_mib),
        }
    }

    /// Поток heartbeat резидента: раз в [`resident::HEARTBEAT_EVERY_SECS`] пишет
    /// `data/llm-host.heartbeat.json` (pid, uptime, занятость движка, атрибуция VRAM).
    ///
    /// Зачем отдельный поток: при занятом движке фасад может не ответить, и без файла
    /// внешний наблюдатель (UI, `hds check`, `llm-host status`) остаётся с диагнозом
    /// «резидент не отвечает» — ровно то, что мешало в инциденте §14.
    pub fn spawn_heartbeat(
        self: &Arc<Self>,
        path: PathBuf,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<()> {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let step = Duration::from_millis(250);
            let every = Duration::from_secs(resident::HEARTBEAT_EVERY_SECS);
            let mut reported_busy = false;
            loop {
                let hb = me.heartbeat(me.pid, me.started.elapsed().as_secs(), resident::unix_now());
                if let Err(e) = hb.write(&path) {
                    me.log
                        .note(&format!("heartbeat: не записал {}: {e}", path.display()));
                }
                // Переходы «занят ↔ свободен» дублируем в лог: файла для разбора
                // инцидента мало (его перезаписывает следующий снимок).
                match (&hb.busy, reported_busy) {
                    (Some(what), false) => {
                        me.log.line(&format!(
                            "[busy] движок занят: {what} (см. heartbeat {})",
                            path.display()
                        ));
                        reported_busy = true;
                    }
                    (None, true) => {
                        me.log.line("[busy] движок свободен");
                        reported_busy = false;
                    }
                    _ => {}
                }
                // Страж брошенных запросов: «engine — N с» дольше порога = генерация,
                // чей клиент уже ушёл. Штатная остановка резидента освобождает GPU.
                if me.abandoned_request_sec > 0 {
                    if let Some(b) = me.cl().ok().as_ref().and_then(|c| c.busy()) {
                        if abandoned_request_guard(&b, "engine", me.abandoned_request_sec) {
                            me.log.line(&format!(
                                "[guard] вызов движка «engine» держится {} с ≥ порога {} с \
                                 — клиент, скорее всего, оборвал запрос; ШТАТНАЯ остановка \
                                 резидента для освобождения GPU (автозапуск поднимет заново)",
                                b.secs(),
                                me.abandoned_request_sec
                            ));
                            // Result осознанно не проверяем: страж повторит попытку
                            // на следующем такте, если остановка не прошла.
                            let _ = me.internal_stop();
                        }
                    }
                }
                // сон мелкими кусками: остановка не должна ждать такт целиком
                let mut slept = Duration::ZERO;
                while slept < every && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(step);
                    slept += step;
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }
            me.log
                .line("heartbeat: поток остановлен (файл оставлен как последний снимок)");
        })
    }

    /// Поток фонового арбитра: ARB-3 (живой прогон индексации и нехватка VRAM →
    /// разрешено выгрузить резидента-чат) и ARB-5 (простой дольше `gpu.evict_idle_sec`).
    ///
    /// Зачем отдельный поток: решения «в запросе» принимает `prepare`, но эти два
    /// сценария к запросам не привязаны — индексация идёт сама, а роль простаивает
    /// между запросами. Такт — раз в 15 с (компромисс: не мешать движку и успевать
    /// реагировать до того, как чужая память понадобится).
    ///
    /// Ничего не делает при `gpu.policy: manual` и когда `gpu.evict_idle_sec = 0`
    /// (решения остаются за оператором) — это проверяет сама `dispatch`.
    /// W3 ARB-5: выгрузить whisper-транскрибатор по простою — освободить VRAM.
    ///
    /// Транскрибатор не является инстансом кластера (bridge-API), поэтому арбитр
    /// следит за ним отдельно; пересоздаётся лениво при следующем запросе.
    /// При `gpu.policy: manual` или `evict_idle_sec = 0` не трогаем (за оператором).
    pub(super) fn whisper_idle_evict(&self) {
        if self.gpu.policy == crate::config::GpuPolicy::Manual || self.gpu.evict_idle_sec == 0 {
            return;
        }
        // §6 (T3.1): идёт задание автотранскрибации — предохранитель простоя не
        // должен выгружать транскрибатор прямо во время работы.
        if self.transcribe_active.load(Ordering::Relaxed) {
            return;
        }
        if let Some(sec) = self.idle_map().get("whisper").copied() {
            if sec >= self.gpu.evict_idle_sec {
                let mut map = self.whisper.lock().unwrap();
                let cards: Vec<i32> = map.keys().copied().collect();
                if !cards.is_empty() {
                    map.clear();
                    self.log.line(&format!(
                        "[arbiter/idle] whisper: простой {sec} с ≥ {} — выгружены \
                         транскрибаторы карт {cards:?} (VRAM освобождена)",
                        self.gpu.evict_idle_sec
                    ));
                }
            }
        }
    }

    pub fn spawn_arbiter(self: &Arc<Self>, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            let interval = Duration::from_secs(15);
            // сон мелкими кусками: остановка хоста не должна ждать такт целиком
            // (иначе `llm-host stop` висит до 15 с — поймано тестом `host_resident`)
            let step = Duration::from_millis(250);
            let mut slept = Duration::ZERO;
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(step);
                slept += step;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if slept >= interval {
                    slept = Duration::ZERO;
                    me.arbiter_tick();
                }
            }
        })
    }

    /// Один такт арбитра (без сна — чтобы вызывать и из тестов/CLI).
    pub fn arbiter_tick(&self) {
        if self.cl().is_err() {
            return; // режимы facade/off: инстансов нет
        }
        // W3 ARB-5: простой whisper → выгружаем транскрибатор (VRAM возвращается)
        self.whisper_idle_evict();
        let heartbeat = read_heartbeat(&self.pause_dir);
        let indexing_live = heartbeat.as_ref().map(|h| h.is_live()).unwrap_or(false);
        let mut plans: Vec<(String, Plan)> = Vec::new();

        // ARB-5: простой роли (свой предохранитель + grace роли)
        //
        // M6 T3 §3.3: на машине с раскладкой по картам предохранитель работает
        // **в каждой карте отдельно** — роли другой карты не выгружаем чужой
        // нехваткой VRAM. Карты неизвестны (нет раскладки) — поведение прежнее.
        let uses = self.uses();
        let cards = dispatch::cards_in_use(&uses);
        if cards.is_empty() {
            let idle_actions = dispatch::idle_evictions(&self.gpu, &uses);
            if !idle_actions.is_empty() {
                let mut plan = Plan::new(self.free_mib(), 0, self.gpu.reserve_mb);
                plan.actions = idle_actions;
                plans.push(("idle".to_string(), plan));
            }
        } else {
            for card in cards {
                let on_card = dispatch::on_card(&uses, Some(card));
                let idle_actions = dispatch::idle_evictions(&self.gpu, &on_card);
                if idle_actions.is_empty() {
                    continue;
                }
                let mut plan = Plan::new(self.card_free_mib(card), 0, self.gpu.reserve_mb);
                plan.notes.push(format!(
                    "карта {card}: предохранитель простоя — только её роли (M6 §3.3)"
                ));
                plan.actions = idle_actions;
                plans.push((format!("idle:{card}"), plan));
            }
        }

        // ARB-3: идёт индексация, памяти не хватает — резидент (chat) уступает ей
        if indexing_live {
            let need = self.needs.get("embedding").copied().unwrap_or(0);
            if need > 0 {
                // Индексация — на карте роли `embedding` (M6 §3.3/§3.5): бюджет и
                // вытеснение в её пределах; нет раскладки — прежнее поведение.
                let card = self.role_cards.get("embedding").copied();
                let uses_on = dispatch::on_card(&uses, card);
                let plan = dispatch::plan_indexing(
                    &self.gpu,
                    self.free_for_role("embedding"),
                    &Demand::new("embedding", need),
                    &uses_on,
                );
                if !plan.actions.is_empty() {
                    plans.push(("indexing".to_string(), plan));
                }
            }
        }

        for (why, plan) in plans {
            // Арбитр не должен залипать на чужом вызове: занят движок — пропускаем такт
            // (в §14 арбитр ждал за зависшей загрузкой и не мог вытеснить ничего).
            let log = match self.cl() {
                Ok(cl) => match cl.try_with("arbiter", ARBITER_BUDGET, |cluster| {
                    dispatch::apply(cluster, &self.pause, &plan)
                }) {
                    Ok(log) => log,
                    Err(busy) => vec![format!("движок занят ({busy}) — вытеснение отложено")],
                },
                Err(_) => Vec::new(),
            };
            for line in plan.lines().iter().chain(log.iter()) {
                self.log.line(&format!("[arbiter/{why}] {line}"));
            }
            if let Ok(mut d) = self.decisions.lock() {
                d.push(format!("[arbiter/{why}] {}", plan.verdict.as_str()));
                d.extend(plan.lines());
            }
            if let Ok(mut last) = self.last_plan.lock() {
                *last = Some(plan);
            }
        }
    }
}
