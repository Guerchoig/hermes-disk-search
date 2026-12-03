//! Жизненный цикл резидента: `Host::start` (лог → pid → движок → инстансы →
//! фасад), `Host::stop` (порядок уборки продиктован реальными граблями) и
//! `Drop`, который зовёт `stop` ещё раз (он идемпотентен).
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 11»: часть бывшего `host.rs`.
//! Логика, порядок шагов и тексты сообщений не менялись — это механический
//! перенос.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::budget::{compute_buffer_mib, estimate_need_mib};
use crate::cluster::InstanceSpec;
use crate::config::{self, Mode};
use crate::device::describe_devices;
use crate::diar;
use crate::error::{EngineError, Result};
use crate::facade::{self, Backend, ServerConfig, Thinking};
use crate::gguf::{read_meta, KvBits};
use crate::pause::IndexPause;
use crate::registry::{self, RolePlan};
use crate::resident;
use crate::resident::{Log, PidFile};
use crate::runtime::RuntimePaths;
use crate::vram::open_vram_probe;
use crate::Engine;

use super::roles::{bind_device_probes, role_needs, ClusterBackend, ClusterShared, SLOW_CALL_MS};
use super::{describe_upstream, dig_f64, dig_i64, dig_str, layout_line, port_roles, upstream_map};
use super::{Host, HostConfig};

/// `--ngl N` для проверочных прогонов: переопределяет офлоад **в плане** (а не в
/// копии спеки при создании), чтобы `status` показывал то, что реально применили.
///
/// При `N = 0` роль переводится на **CPU-устройство**: одного `n_gpu_layers = 0`
/// мало — движок зовёт `llama_params_fit` и может сам офлоаднуть модель обратно
/// (живой прогон 30.09.2026: `offloaded 33/33 layers to GPU`, `CUDA0 model buffer
/// 6306 МиБ` несмотря на `--ngl 0`; см. `W2_REPORT.md` §9.10). Надёжный
/// переключатель устройства — `manual_devices_csv` (находка A1).
pub(super) fn apply_ngl_override(
    planned: &mut [RolePlan],
    ngl: i32,
    devices: &[crate::cluster::Device],
    log: &Log,
) {
    let cpu = crate::device::cpu_device(devices).map(|d| d.bridge_device_index);
    let mut applied = 0;
    for p in planned.iter_mut() {
        if let RolePlan::Ready(inst) = p {
            if config::role_base(&inst.role) == "whisper" {
                continue; // у аудио-роли свои правила устройства (W3)
            }
            if ngl == 0 {
                if let Some(idx) = cpu {
                    inst.spec.manual_devices_csv = Some(idx.to_string());
                }
                // явный ноль (а не `None`): `status` должен показывать ровно то,
                // что применено, а не «-1 = как в конфиге»
                inst.spec.n_gpu_layers = Some(0);
            } else {
                inst.spec.n_gpu_layers = Some(ngl);
            }
            inst.spec.allow_cpu = Some(true);
            inst.notes.push(format!(
                "проверочный прогон: --ngl {ngl}, устройство {}",
                inst.spec.manual_devices_csv.as_deref().unwrap_or("авто")
            ));
            applied += 1;
        }
    }
    log.line(&format!(
        "проверочный режим: --ngl {ngl} применён к {applied} ролям (устройство: {})",
        if ngl == 0 {
            format!(
                "CPU{}",
                cpu.map(|c| format!(" (bridge index {c})"))
                    .unwrap_or_default()
            )
        } else {
            "как в конфиге".to_string()
        }
    ));
}

impl Host {
    /// Поднять хост: лог → pid-файл → движок и инстансы (по режиму) → фасад.
    ///
    /// Порядок не случаен: pid-файл занимается **до** загрузки движка, чтобы
    /// второй экземпляр падал сразу и не трогал чужие инстансы (защита от второго
    /// владельца GPU), а лог открывается ещё раньше — иначе падение на старте не
    /// оставит следов.
    pub fn start(cfg: HostConfig) -> Result<Host> {
        let started = Instant::now();
        let log = Arc::new(match &cfg.log_file {
            Some(p) => Log::to_file(p).map_err(|e| {
                EngineError::Other(format!("не удалось открыть лог {}: {e}", p.display()))
            })?,
            None => Log::silent(),
        });
        let pid = match &cfg.pid_file {
            Some(p) => Some(PidFile::acquire(p)?),
            None => None,
        };
        if let Some(p) = &pid {
            log.line(&format!(
                "резидентность: pid {} (файл {})",
                p.pid(),
                p.path().display()
            ));
        }
        if let Some(p) = log.path() {
            log.line(&format!("лог: {}", p.display()));
        }

        let resolved = config::load(&cfg.config)?;
        let yaml: serde_yaml::Value =
            serde_yaml::from_str(&std::fs::read_to_string(&cfg.config).map_err(|e| {
                EngineError::Other(format!("конфиг {}: {e}", cfg.config.display()))
            })?)
            .map_err(|e| EngineError::Other(format!("конфиг {}: {e}", cfg.config.display())))?;
        for w in &resolved.warnings {
            log.note(&format!("конфиг: {w}"));
        }
        // W4: секция `diarization` необязательна; опечатка в ней не мешает хосту
        // подняться (жёсткая проверка значений — `hds check`, W5). Решение об
        // автовыборе backend принимается лениво (`resolved_diar_backend`), но
        // логируем его сразу: молчаливый выбор модели — источник сюрпризов.
        let (diar_settings, diar_warnings) = diar::DiarSettings::from_yaml(&yaml);
        for w in &diar_warnings {
            log.note(&format!("диаризация: {w}"));
        }
        if let Some(b) = diar_settings.backend {
            log.line(&format!(
                "[diar] backend={} (конфиг diarization.backend)",
                b.as_str()
            ));
        }
        let ffmpeg = diar::configured_ffmpeg(&yaml);
        // M6 T2 §3.5: нарушение контракта раскладки (реплики индексных ролей,
        // дубли портов) — fail-fast с числами, а не «подняли половину ролей».
        if let Some(note) = resolved.contract_note() {
            log.note(&note);
            return Err(EngineError::Other(note));
        }
        let paths = match &cfg.runtime {
            Some(r) => RuntimePaths::new(r.clone()),
            None => RuntimePaths::from_env()?,
        };
        let host = cfg.host.clone().unwrap_or_else(|| resolved.host.clone());
        let ports = port_roles(&resolved, cfg.port_base);
        let mode = resolved.mode;
        let server = ServerConfig {
            host: host.clone(),
            ports: ports.clone(),
            thinking: cfg.thinking.unwrap_or_else(|| {
                Thinking::parse(
                    &dig_str(&yaml, "chat.thinking").unwrap_or_else(|| "off".to_string()),
                )
            }),
            max_tokens: dig_i64(&yaml, "chat.max_tokens").unwrap_or(600) as i32,
            temperature: dig_f64(&yaml, "chat.temperature").unwrap_or(0.2) as f32,
            internal: cfg.internal,
            ..ServerConfig::default()
        };
        log.line(&format!(
            "конфиг: {} (режим llm_server.mode: {})",
            cfg.config.display(),
            mode.as_str()
        ));
        log.line(&format!(
            "фасад: thinking по умолчанию {}, max_tokens {}, temperature {}",
            server.thinking.as_str(),
            server.max_tokens,
            server.temperature
        ));

        let mut engine = None;
        let mut cwd = None;
        let mut cluster: Option<Arc<ClusterShared>> = None;
        let mut ids: BTreeMap<String, i64> = BTreeMap::new();
        let mut model_path: BTreeMap<String, String> = BTreeMap::new();
        let mut n_ctx_map: BTreeMap<String, i32> = BTreeMap::new();
        let mut planned = Vec::new();
        let mut engine_dir: Option<PathBuf> = None;
        let mut baseline_used_mib: Option<u64> = None;
        // Устройства движка (заполняются в режиме `embedded`) — для привязки проб VRAM.
        let mut engine_devices: Vec<crate::cluster::Device> = Vec::new();
        let upstream = upstream_map(&yaml, &resolved);
        let vram_probe = open_vram_probe(cfg.nvml_index);

        if let Some(p) = &vram_probe {
            if let Some(v) = p.snapshot() {
                log.line(&format!(
                    "VRAM ({}): {} — занято {} / {} МиБ, свободно {} МиБ",
                    p.source().as_str(),
                    p.name(),
                    v.used_mib,
                    v.total_mib,
                    v.free_mib
                ));
                // baseline: наша занятость = измеритель used − это значение (R29)
                baseline_used_mib = Some(v.used_mib);
            }
        } else {
            log.note("измеритель VRAM недоступен (нет ни NVML, ни DXGI): бюджет не проверяется");
        }

        match mode {
            Mode::Off => {
                log.line(
                    "llm_server.mode: off — движок не загружаю, инстансы не создаю \
                     (поиск работает только по FTS; фасад отвечает 503 честной причиной)",
                );
            }
            Mode::Facade => {
                if upstream.is_empty() {
                    return Err(EngineError::Other(
                        "llm_server.mode: facade, но внешний владелец не задан: укажите \
                         llm_server.facade_url (все роли), llm_server.facade.<role> или \
                         штатные адреса chat.base_url / embedding.base_url / rerank.url"
                            .to_string(),
                    ));
                }
                log.line(&format!(
                    "llm_server.mode: facade — своих инстансов не создаю, проксирую как есть на {}",
                    describe_upstream(&upstream)
                ));
            }
            Mode::Embedded => {
                log.line("llm_server.mode: embedded — поднимаю свои инстансы");
                let eng = Engine::open(cfg.engine_dir.as_deref())?;
                let guard = eng.activate()?; // cwd движка обязателен (грабли A1/A2)
                let cls = eng.create_cluster()?;
                log.line(&format!("движок: {}", eng.dir().display()));
                engine_dir = Some(eng.dir().to_path_buf());

                let devices = cls.devices()?;
                log.line(&format!(
                    "устройства движка: {}",
                    describe_devices(&devices)
                ));
                engine_devices = devices.clone();
                planned = registry::plan(&resolved, &paths.root, &devices);
                if let Some(ngl) = cfg.ngl {
                    apply_ngl_override(&mut planned, ngl, &devices, &log);
                }
                // M6 T2 §3.2: раскладка «роль → карта/backend» печатается при
                // старте — это ключевое свидетельство приёмки (роли реально идут
                // на назначенные карты).
                log.line(&format!("раскладка ролей: {}", layout_line(&planned)));
                // M6 T4 §3.4: пресет раскладки/автодетект — с числами (§5,
                // свидетельство приёмки; секретов не печатаем).
                let accel_facts = crate::config::AccelFacts::from_devices(&engine_devices);
                if let Some(note) = resolved.gpu.preset_note(&accel_facts) {
                    log.line(&format!("пресет: {note}"));
                }
                for p in &planned {
                    let inst = match p {
                        RolePlan::Ready(i) => i,
                        RolePlan::Failed { role, error } => {
                            log.note(&format!("роль {role}: не поднята — {error}"));
                            continue;
                        }
                    };
                    let spec: InstanceSpec = inst.spec.clone();
                    // Размер с учётом шардов (первый фрагмент → сумма всех частей).
                    let file_mib = crate::gguf::file_total_mib(&inst.model_path);
                    let mut need_mib: Option<u64> = None;
                    if let Ok(meta) = read_meta(&inst.model_path) {
                        let n_ctx = spec.n_ctx.unwrap_or(0) as i64;
                        let parallel = resolved.parallel.max(1) as i64;
                        // KV-тип роли и compute-буфер — часть честной оценки «нужно».
                        let kv_bits = if spec.cache_type_k == Some(8) {
                            KvBits::Q8_0
                        } else {
                            KvBits::F16
                        };
                        let n_ubatch = spec.n_ubatch.or(spec.n_batch).unwrap_or(2048).max(1) as i64;
                        let buffer_mib = compute_buffer_mib(&meta, n_ubatch);
                        // KV считается от контекста **слота**: llama.cpp делит общий
                        // n_ctx (= parallel × ctx_per_slot) между слотами (M4 §3.1).
                        // Передача общего контекста как per-slot завышала оценку
                        // KV в `parallel` раз — при parallel = 1 это было не видно.
                        let per_slot = crate::budget::per_slot_ctx(n_ctx, parallel);
                        let need = estimate_need_mib(&meta, file_mib, per_slot, parallel, kv_bits)
                            + buffer_mib.ceil() as u64;
                        log.line(&format!(
                            "роль {}: модель {file_mib} МиБ, KV {} {:.0} МиБ (слот {per_slot} токенов × {parallel}, KV-слоёв {} из {}), \
                             compute-буфер {:.0} МиБ (n_ubatch {}), n_batch {}, нужно {} МиБ",
                            inst.role,
                            if kv_bits == KvBits::Q8_0 {
                                "q8_0"
                            } else {
                                "f16"
                            },
                            crate::budget::kv_cache_mib(&meta, per_slot, parallel, kv_bits),
                            meta.kv_layer_count(),
                            meta.block_count,
                            buffer_mib,
                            n_ubatch,
                            spec.n_batch.unwrap_or(2048),
                            need
                        ));
                        need_mib = Some(need);
                        // Смысл предупреждения: при тесной карте compute-буфер съедает
                        // до 2 ГиБ, а уменьшение `n_batch` — самый дешёвый рычаг
                        // (замер 30.09.2026: 2048 → 512 даёт −1503 МиБ, §10.5).
                        if inst.role == "chat" && spec.n_batch.is_none() {
                            log.note(
                                "chat: llm.chat.n_batch не задан — движок возьмёт 2048 \
                                 (compute-буфер ≈2 ГиБ). При тесной карте задайте \
                                 `llm.chat.n_batch: 512` (+ `n_ubatch: 512`): замер дал −1503 МиБ VRAM",
                            );
                        }
                    }
                    // M4 §3.1: fit-гейт до создания инстанса — «модель + KV×parallel +
                    // compute-буфер» против свободной VRAM с резервом. Молчаливая
                    // деградация запрещена (решение заказчика): не влезает — явная
                    // ошибка с числами и подсказкой, а не невнятный отказ движка.
                    let gpu_role = spec.n_gpu_layers.is_some_and(|v| v != 0)
                        || config::role_base(&inst.role) == "whisper";
                    if gpu_role {
                        if let Some(need) = need_mib {
                            let measured = vram_probe
                                .as_ref()
                                .and_then(|p| p.snapshot())
                                .map(|v| v.free_mib);
                            let free = resolved.gpu.effective_free_mib(measured);
                            let reserve = resolved.gpu.reserve_mb;
                            let parallel = resolved.parallel.max(1) as i64;
                            match crate::budget::check_fit(free, need, reserve) {
                                crate::budget::Fit::NotEnough {
                                    free_mib,
                                    need_mib,
                                    reserve_mib,
                                    short_mib,
                                } if config::role_base(&inst.role) == "chat" => {
                                    return Err(EngineError::Other(format!(
                                        "роль chat не влезает в VRAM: нужно {need_mib} МиБ \
                                         (модель + KV×{parallel} слотов + compute-буфер), свободно \
                                         {free_mib} МиБ, резерв {reserve_mib} МиБ — не хватает \
                                         {short_mib} МиБ. Снизьте `llm_server.parallel` (сейчас \
                                         {parallel}) или `llm_server.chat.ctx_per_slot`; при тесной \
                                         карте помогает `llm.chat.n_batch: 512`"
                                    )));
                                }
                                crate::budget::Fit::NotEnough {
                                    free_mib, need_mib, ..
                                } => {
                                    // Роль грузится по запросу (LOAD_ON_DEMAND) —
                                    // стартуем, но честно предупреждаем с числами:
                                    // при обращении диспетчер вытеснит простые роли.
                                    log.note(&format!(
                                        "роль {}: сейчас может не влезть в VRAM (нужно {need_mib} МиБ, \
                                         свободно {free_mib} МиБ) — LOAD_ON_DEMAND, при обращении \
                                         диспетчер вытеснит простые роли по приоритетам",
                                        inst.role
                                    ));
                                }
                                crate::budget::Fit::Fits { .. } => {}
                            }
                        }
                    }
                    let id = cls.create_instance(&spec)?;
                    log.line(&format!("  инстанс '{}' id={id} создан", inst.role));
                    ids.insert(inst.role.clone(), id);
                    model_path.insert(inst.role.clone(), inst.model_path.display().to_string());
                    n_ctx_map.insert(inst.role.clone(), spec.n_ctx.unwrap_or(0));
                }
                if ids.is_empty() {
                    return Err(EngineError::Other(
                        "ни одной роли не удалось поднять — проверьте модели в общем рантайме \
                         (`installers/ensure_llama_runtime.ps1`) и конфиг"
                            .to_string(),
                    ));
                }
                if let Some(chat) = ids.get("chat").copied() {
                    // Смена политики (30.10.2026): чат по умолчанию load_on_demand —
                    // НЕ предзагружается при старте и не удерживается принудительно
                    // (движок выгружает его по grace-таймауту простоя). Предзагрузка
                    // остаётся только при явном `llm.chat.retention: keep_loaded`.
                    let keep = resolved
                        .role("chat")
                        .is_some_and(|r| r.retention_mode == crate::ffi::retention::KEEP_LOADED);
                    if keep {
                        log.line("загружаю чат-инстанс (KEEP_LOADED)…");
                        cls.load(chat)?;
                        let inst = cls.wait_loaded(
                            chat,
                            Duration::from_secs(300),
                            Duration::from_millis(500),
                        )?;
                        log.line(&format!("  чат: {}", inst.state_name));
                    } else {
                        log.line(
                            "чат-инстанс не предзагружается (load_on_demand) — загрузится \
                             по первому запросу и выгрузится после простоя",
                        );
                    }
                }
                // F1 (M5 T0.1): прогрев KEEP-ролей сразу после чата — иначе первый
                // RAG-запрос, дотянувшийся до on-demand роли, платил за её загрузку
                // сам (замер f1_r1: fit rerank ~27 с, перезагрузка embedding ~299 с
                // при тесной VRAM — выброс p95 315 с). Прогрев делает загрузку
                // детерминированной частью старта, а не сюрпризом под нагрузкой.
                for role in ["embedding", "rerank"] {
                    let keep = resolved
                        .role(role)
                        .is_some_and(|r| r.retention_mode == crate::ffi::retention::KEEP_LOADED);
                    if !keep {
                        continue;
                    }
                    if let Some(id) = ids.get(role).copied() {
                        log.line(&format!("прогрев роли {role} (KEEP_LOADED)…"));
                        match cls.load(id) {
                            Ok(()) => {
                                let inst = cls.wait_loaded(
                                    id,
                                    Duration::from_secs(300),
                                    Duration::from_millis(500),
                                )?;
                                log.line(&format!("  {role}: {}", inst.state_name));
                            }
                            Err(e) => {
                                // Не влезла — НЕ молчим: старт продолжается (роль
                                // поднимется по запросу), но диагностика кричит.
                                log.note(&format!(
                                    "прогрев роли {role} не удался: {e} — загрузится по \
                                     запросу (диспетчер вытеснит простые роли)"
                                ));
                            }
                        }
                    }
                }

                let shared = Arc::new(ClusterShared::new(cls));
                // L1: порог «долгого» вызова движка — строка появится в логе/heartbeat.
                shared.set_slow_ms(SLOW_CALL_MS);
                cluster = Some(shared);
                engine = Some(eng);
                cwd = Some(guard);
            }
        }

        let mut needs = role_needs(&resolved, &paths.root);
        if cfg.ngl == Some(0) {
            // проверочный прогон «всё на CPU»: VRAM ролям не нужна, иначе диспетчер
            // «освобождал» бы память выгрузкой ролей, которых там нет
            for v in needs.values_mut() {
                *v = 0;
            }
        }
        let pause = Arc::new(IndexPause::new(cfg.pause_dir.clone()));
        if pause.is_paused() {
            log.line(
                "index.pause уже стоит: запросы будут переиспользовать паузу и НЕ снимать её \
                 (пауза пользователя)",
            );
        }
        let stop = Arc::new(AtomicBool::new(false));
        // M6 T2 §3.5/§3.6: чат-реплики (по ним фасад раскидывает запросы) и карты
        // транскрибации (по одной на карту). Собираем из поднятого плана.
        let chat_roles: Vec<String> = planned
            .iter()
            .filter_map(|p| p.ready())
            .filter(|i| config::role_base(&i.role) == "chat")
            .map(|i| i.role.clone())
            .collect();
        let whisper_cards: Vec<(String, i32)> = planned
            .iter()
            .filter_map(|p| p.ready())
            .filter(|i| config::role_base(&i.role) == "whisper")
            .filter_map(|i| i.bridge_device_index.map(|c| (i.role.clone(), c)))
            .collect();
        if chat_roles.len() > 1 {
            log.line(&format!(
                "чат-реплики ({}): {} — маршрутизация least-busy → round-robin (§3.6)",
                chat_roles.len(),
                chat_roles.join(", ")
            ));
        }
        if !whisper_cards.is_empty() {
            log.line(&format!(
                "транскрибация по картам: {} — один файл на карту (§3.5/§3.6)",
                whisper_cards
                    .iter()
                    .map(|(r, c)| format!("{r} → карта {c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        // M6 T3 §3.3: карта каждой роли — по ней диспетчер считает бюджет и
        // вытеснение (роли другой карты не трогаем). Пусто — прежнее поведение.
        let role_cards: BTreeMap<String, i32> = planned
            .iter()
            .filter_map(|p| p.ready())
            .filter_map(|i| i.bridge_device_index.map(|c| (i.role.clone(), c)))
            .collect();
        if !role_cards.is_empty() {
            log.line(&format!(
                "бюджет и вытеснение по картам ролей: {}",
                role_cards
                    .iter()
                    .map(|(r, c)| format!("{r} → карта {c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        // Пробы VRAM, привязанные к устройствам движка по имени: диспетчер мерит
        // именно то устройство, на которое поедет модель (iGPU vs dGPU!).
        let device_probes = bind_device_probes(&engine_devices, cfg.nvml_index);
        if !device_probes.is_empty() {
            let bound = device_probes
                .iter()
                .map(|(idx, p)| format!("{idx}:{} ({})", p.name(), p.source().as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            log.line(&format!("пробы VRAM по устройствам: {bound}"));
        } else if !engine_devices.is_empty() {
            log.note(
                "ни одна проба VRAM не сопоставилась с устройством движка — решения по числам движка (R29)",
            );
        }
        let backend = Arc::new(ClusterBackend {
            cluster: cluster.clone(),
            ids: ids.clone(),
            model_path,
            n_ctx: n_ctx_map,
            needs: needs.clone(),
            gpu: resolved.gpu.clone(),
            vram_probe,
            devices: engine_devices,
            probes: device_probes,
            parallel: resolved.parallel,
            dispatch_enabled: cfg.dispatcher,
            decisions: Mutex::new(Vec::new()),
            last_plan: Mutex::new(None),
            last_used: Mutex::new(BTreeMap::new()),
            pause: Arc::clone(&pause),
            stop: Arc::clone(&stop),
            log: Arc::clone(&log),
            started,
            pid: pid.as_ref().map(|p| p.pid()).unwrap_or(std::process::id()),
            cfg: resolved.clone(),
            runtime_root: paths.root.clone(),
            engine_dir: engine_dir.clone(),
            baseline_used_mib,
            planned,
            pause_dir: cfg.pause_dir.clone(),
            pid_path: cfg.pid_path(),
            log_path: cfg.log_path(),
            mode,
            upstream,
            whisper: Mutex::new(BTreeMap::new()),
            chat_roles,
            chat_rr: std::sync::atomic::AtomicUsize::new(0),
            whisper_cards,
            role_cards,
            transcribe_active: Arc::new(AtomicBool::new(false)),
            anon_lease: Arc::new(AtomicBool::new(false)),
            abandoned_request_sec: resolved.gpu.abandoned_request_sec,
            diar: diar_settings,
            diar_auto: OnceLock::new(),
            nemotron: Mutex::new(None),
            ffmpeg,
        });
        // F5 (M2): на старте backend НЕ резолвится — иначе хост читал бы 400 МБ
        // модели Nemotron-3 при каждом запуске, даже без автотранскрибации.
        // Решение принимается лениво, при первом задании
        // (`ClusterBackend::resolved_diar_backend` / `pick_diar_backend`), и
        // кэшируется в `diar_auto`. Здесь — только дешёвая заметка в лог.
        match backend.diar.backend {
            Some(b) => log.line(&format!(
                "[diar] backend={} (diarization.backend; sha256 модели проверяется при \
                 первом задании)",
                b.as_str()
            )),
            None => log.line(&format!(
                "[diar] backend будет выбран при первом задании: diarization.backend не задан, \
                 модель Nemotron-3 {}",
                if backend.diar.nemotron_config().model.is_file() {
                    "на месте (sha256 проверим на задании)"
                } else {
                    "не найдена — вероятен sortformer (legacy)"
                }
            )),
        }

        let handles = if ports.is_empty() {
            log.note(
                "в конфиге нет ролей чата/эмбеддингов/реранка — фасад не поднимается \
                 (проверьте llm_server.<role>.model)",
            );
            Vec::new()
        } else {
            facade::serve(
                &server,
                Arc::clone(&backend) as Arc<dyn Backend>,
                Arc::clone(&stop),
            )?
        };
        // фоновый арбитр: ARB-3 (при живой индексации резидент уступает VRAM) и ARB-5 (простой)
        let arbiter = backend.spawn_arbiter(Arc::clone(&stop));
        // L1: heartbeat резидента — состояние видно снаружи даже когда движок занят и
        // фасад не отвечает (`W4_REPORT.md` §14).
        let heartbeat_path = resident::default_heartbeat_path(&cfg.data_dir);
        let heartbeat = backend.spawn_heartbeat(heartbeat_path.clone(), Arc::clone(&stop));
        log.line(&format!(
            "фон: heartbeat резидента (такт {} с, {}; «кто держит движок» видно и без HTTP)",
            resident::HEARTBEAT_EVERY_SECS,
            heartbeat_path.display()
        ));
        log.line(&format!(
            "фон: арбитр простоя и индексации (такт 15 с, gpu.evict_idle_sec = {}, policy {})",
            resolved.gpu.evict_idle_sec,
            resolved.gpu.policy.as_str()
        ));
        log.line(&format!(
            "готово: {} ({})",
            if ports.is_empty() {
                "фасад выключен".to_string()
            } else {
                ports
                    .iter()
                    .map(|(r, p)| format!("{r}:{p}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            if cfg.pid_file.is_some() {
                "резидентный режим: остановка — `llm-host stop` или Ctrl+C"
            } else {
                "разовый прогон (pid-файл не занимается)"
            }
        ));
        log.line(&format!(
            "роли и потребность: {}",
            if needs.is_empty() {
                "нет (модели не найдены)".to_string()
            } else {
                needs
                    .iter()
                    .map(|(r, n)| format!("{r}={n} МиБ"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));

        Ok(Host {
            cfg,
            resolved,
            server,
            host,
            mode,
            log,
            pid,
            stop,
            handles,
            arbiter: Some(arbiter),
            heartbeat: Some(heartbeat),
            backend: Some(backend),
            ids,
            cluster,
            engine,
            _cwd: cwd,
            needs,
            pause,
            engine_dir,
            ports,
            cleanup: Vec::new(),
            started,
        })
    }
}

impl Host {
    /// Остановить хост: фасад → инстансы → своя пауза → pid-файл.
    ///
    /// Порядок продиктован реальными граблями:
    /// 1. сначала `stop`-флаг и `join` потоков сокетов — иначе уборка пойдёт
    ///    параллельно с обработкой запроса;
    /// 2. потом инстансы: `unload` (освобождает VRAM) и `remove` (убирает из
    ///    кластера) — так делает и Python-менеджер ролей;
    /// 3. пауза: отпускаем **только свои аренды** (`resume` по счётчику
    ///    вложенности). `force_resume` здесь не зовём: он удаляет и паузу
    ///    пользователя, поставленную кнопкой в UI (грабля §9.7 п.8 — регресс был
    ///    пойман живым прогоном);
    /// 4. в конце — pid-файл: пока он наш, второй `llm-host` не поднимется.
    pub fn stop(&mut self) {
        if self.backend.is_none() && self.handles.is_empty() {
            return; // уже остановлен (повторный вызов из `Drop` безвреден)
        }
        self.stop.store(true, Ordering::Relaxed);
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
        if let Some(h) = self.arbiter.take() {
            let _ = h.join();
        }
        if let Some(h) = self.heartbeat.take() {
            let _ = h.join();
        }

        if let Some(cluster) = self.cluster.clone() {
            let mut cleanup = Vec::new();
            for (role, id) in &self.ids {
                let _ = cluster.with(|c| c.unload(*id));
                let removed = cluster.with(|c| c.remove_instance(*id));
                cleanup.push(format!("{role}: remove_instance -> {removed:?}"));
            }
            if !cleanup.is_empty() {
                self.log.line(&format!(
                    "инстансы сняты: {} ({})",
                    cleanup.len(),
                    cleanup.join("; ")
                ));
            }
            self.cleanup.extend(cleanup);
        }

        let mut released = 0;
        while self.pause.depth() > 0 {
            match self.pause.resume() {
                Ok(_) => released += 1,
                Err(e) => {
                    self.log
                        .note(&format!("пауза: не удалось отпустить аренду: {e}"));
                    break;
                }
            }
        }
        if released > 0 {
            self.log
                .line(&format!("index.pause: отпущено своих аренд: {released}"));
        }
        self.log.line(&format!(
            "index.pause сейчас: {}",
            if self.pause.is_paused() {
                "стоит (не наша — не снимаем)"
            } else {
                "нет"
            }
        ));

        // порядок освобождения: backend → cluster → engine (см. комментарий у структуры)
        self.backend = None;
        self.cluster = None;
        self.engine = None;
        if let Some(pid) = self.pid.take() {
            let released = pid.release();
            self.log.line(&format!(
                "pid-файл {}: {}",
                pid.path().display(),
                if released {
                    "освобождён"
                } else {
                    "не наш — оставлен"
                }
            ));
        }
        self.log.line(&format!(
            "остановлен (проработал {} с)",
            self.started.elapsed().as_secs()
        ));
    }
}

impl Drop for Host {
    /// Уборка при выходе из `main` (в т.ч. по `Ctrl+C`, если бинарь её поймал):
    /// `stop` идемпотентен, поэтому повторный вызов ничего не портит.
    fn drop(&mut self) {
        self.stop();
    }
}
