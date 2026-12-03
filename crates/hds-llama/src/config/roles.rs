//! Роли `llm-host`: параметры инстансов и разбор `llm_server.<role>.*`.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 14»: часть бывшего `config.rs` —
//! [`RoleConfig`], дефолты роли ([`role_defaults`]), сборка параметров роли
//! ([`build_role`]: модель, порт, контекст, retention, KV-кэш, батчи, карта),
//! состав ролей конфига ([`config_role_names`]: базовые + явные реплики,
//! реплики индексных ролей — нарушение §3.5) и уникальность портов
//! ([`check_unique_ports`]), плюс разбор legacy `extra_args`
//! ([`parse_extra_args`], [`parse_kv_type`]). Логика и тексты не менялись.

use std::collections::BTreeMap;

use serde_yaml::Value;

use crate::ffi::{model_kind, retention};

use super::gpu::GpuConfig;
use super::whisper;
use super::{
    dig, dig_i64, dig_str, is_replica, replica_index, role_base, single_instance_violation, ROLES,
};

/// Параметры одной роли для `llm-host`.
#[derive(Debug, Clone)]
pub struct RoleConfig {
    pub role: String,
    /// Спецификатор модели из конфига (`shared:<role>` или путь).
    pub model_spec: String,
    pub port: u16,
    pub n_ctx: i32,
    /// `retention_mode`: chat — `KEEP_LOADED`, остальные — `LOAD_ON_DEMAND`.
    pub retention_mode: i32,
    pub grace_seconds: i32,
    pub model_kind: i32,
    pub embedding: bool,
    pub reranking: bool,
    pub n_batch: Option<i32>,
    pub n_ubatch: Option<i32>,
    pub n_threads: Option<i32>,
    /// Тип KV-кэша роли: `llm.<role>.cache_type_k/v` (имя «q8_0» или число) либо legacy
    /// `--cache-type-k/v` из `extra_args`. Работает нашим патчем движка: в стоковом
    /// cluster/bridge API таких полей нет, поэтому флаги раньше игнорировались.
    pub cache_type_k: Option<i32>,
    pub cache_type_v: Option<i32>,
    /// Legacy `-ngl` из `llm_server.<role>.extra_args` (используется, если
    /// `gpu.n_gpu_layers` не задан явно).
    pub legacy_n_gpu_layers: Option<i32>,
    /// Явная карта роли (M6 §3.1): `llm_server.<role>.device` — наш индекс
    /// (`0` = CPU, `1..N` = ускорители). `None` — из `gpu.devices[].roles`,
    /// иначе компат `gpu.device_index`.
    pub device: Option<i32>,
    /// Замечания по роли (идут в `warnings` и `hdsw check`).
    pub notes: Vec<String>,
}

/// Имена ролей из конфига: базовые [`ROLES`] + явные реплики чата/транскрибации
/// (`llm.<role>.*`, `llm_server.<role>.*`, `gpu.devices[].roles`).
///
/// Реплики индексных ролей (`embedding-2`, `rerank-3`) — нарушение §3.5
/// («индексация — ровно один экземпляр на машину»): попадают в `errors`
/// (fail-fast с числами), роль не создаётся.
pub(super) fn config_role_names(
    root: &Value,
    gpu: &GpuConfig,
    errors: &mut Vec<String>,
) -> Vec<String> {
    let python_transcribe = whisper::python_engine(root);
    let mut extra: Vec<String> = Vec::new();
    for section in ["llm", "llm_server"] {
        if let Some(map) = dig(root, section).and_then(|v| v.as_mapping()) {
            for (k, _) in map {
                if let Some(name) = k.as_str() {
                    extra.push(name.trim().to_string());
                }
            }
        }
    }
    for a in &gpu.devices {
        extra.extend(a.roles.iter().cloned());
    }
    let mut replicas: Vec<String> = Vec::new();
    for name in extra {
        if name.is_empty() || ROLES.contains(&name.as_str()) || replicas.contains(&name) {
            continue;
        }
        if python_transcribe && role_base(&name) == "whisper" {
            continue;
        }
        if let Some(base) = single_instance_violation(&name) {
            errors.push(format!(
                "роль «{name}»: «{base}» существует ровно в одном экземпляре на машину \
                 (§3.5) — реплики индексных ролей не поддерживаются, уберите «{name}» \
                 (один набор моделей индексации обрабатывает один файл одновременно)"
            ));
            continue;
        }
        if is_replica(&name) {
            replicas.push(name);
        }
    }
    // Реплики — по базовой роли и номеру: `chat-2`, `chat-3`, `whisper-2`…
    replicas.sort_by_key(|n| (role_base(n).to_string(), replica_index(n).unwrap_or(0)));
    let mut names: Vec<String> = ROLES
        .iter()
        .filter(|r| !(python_transcribe && **r == "whisper"))
        .map(|s| s.to_string())
        .collect();
    names.extend(replicas);
    names
}

/// §3.5: порты ролей/реплик уникальны — иначе два фасада рвутся за один порт.
pub(super) fn check_unique_ports(roles: &[RoleConfig], errors: &mut Vec<String>) {
    let mut seen: BTreeMap<u16, String> = BTreeMap::new();
    for rc in roles {
        if rc.port == 0 {
            continue; // роль без HTTP-порта (whisper-подобные)
        }
        if let Some(prev) = seen.insert(rc.port, rc.role.clone()) {
            errors.push(format!(
                "порт {} занят двумя ролями: «{prev}» и «{}» — репликам задайте явные \
                 порты (`llm.{}.port`); базовые роли остаются на 8010/8011/8012 (§3.5)",
                rc.port, rc.role, rc.role
            ));
        }
    }
}

/// Умолчания роли — из `hds/llama_server.py` (`_role_cfg` и `DEFAULTS`).
///
/// Для реплик (`chat-2`, `whisper-2`) берём умолчания **базовой** роли; порт
/// реплики чата — `8010+N` (§3.6: «порты реплик 8010+N — внутренние/
/// диагностические»), но при совпадении с базовой ролью задаётся явно в конфиге
/// (иначе `check_unique_ports` вернёт ошибку с числами).
fn role_defaults(role: &str) -> (u16, i32, &'static str) {
    match role_base(role) {
        "chat" => {
            let port = match replica_index(role) {
                Some(n) => (8010 + n).min(u16::MAX as u32) as u16,
                None => 8010,
            };
            (
                port,
                32768,
                "--cache-type-k q8_0 --cache-type-v q8_0 -ngl 99",
            )
        }
        "embedding" => (8011, 8192, "--batch-size 8192 --ubatch-size 8192 -ngl 99"),
        "rerank" => (8012, 8192, "-ngl 0"),
        // whisper — не HTTP-роль: ASR-инстанс поднимается в W3 (порт 0)
        _ => whisper::defaults(),
    }
}

/// Параметры роли: новые ключи `llm.<role>.*` приоритетнее старых `llm_server.<role>.*`.
pub(super) fn build_role(
    root: &Value,
    role: &str,
    parallel: i32,
    gpu: &GpuConfig,
    warnings: &mut Vec<String>,
) -> Option<RoleConfig> {
    let (def_port, def_ctx, def_extra) = role_defaults(role);
    let base = role_base(role);
    let mut notes: Vec<String> = Vec::new();

    // Модель: llm.<role>.model → llm_server.<role>.model → index.whisper_model_path
    let model_spec = dig_str(root, &format!("llm.{role}.model"))
        .or_else(|| dig_str(root, &format!("llm_server.{role}.model")))
        .or_else(|| {
            if base == "whisper" {
                whisper::model_path(root)
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            if base == "whisper" {
                String::new()
            } else {
                // дефолт W2: модель из общего рантайма, а не каталог проекта (§14.7);
                // у реплик модель та же, что у базовой роли (§3.5)
                format!("shared:{base}")
            }
        });
    if base == "whisper" && model_spec.is_empty() {
        return None; // ASR-инстанс появится в W3
    }

    let port = dig_i64(root, &format!("llm.{role}.port"))
        .or_else(|| dig_i64(root, &format!("llm_server.{role}.port")))
        .unwrap_or(def_port as i64) as u16;
    // M6 §3.1: явная карта роли (`llm.<role>.device` приоритетнее
    // `llm_server.<role>.device`, как у остальных ключей роли).
    let device = dig_i64(root, &format!("llm.{role}.device"))
        .or_else(|| dig_i64(root, &format!("llm_server.{role}.device")))
        .filter(|v| *v >= 0)
        .map(|v| v as i32);
    if device.is_none()
        && dig_i64(root, &format!("llm_server.{role}.device")).map(|v| v < 0) == Some(true)
    {
        let msg = format!(
            "{role}: llm_server.{role}.device = {v} (< 0) игнорируется — индексы \
             устройств: 0 = CPU, 1..N = ускорители (см. llm-host devices)",
            v = dig_i64(root, &format!("llm_server.{role}.device")).unwrap_or_default()
        );
        warnings.push(msg.clone());
        notes.push(msg);
    }
    let ctx_per_slot =
        dig_i64(root, &format!("llm_server.{role}.ctx_per_slot")).unwrap_or(def_ctx as i64);
    // как у llama-server: --ctx-size = parallel * ctx_per_slot
    let n_ctx = dig_i64(root, &format!("llm.{role}.n_ctx"))
        .unwrap_or(parallel as i64 * ctx_per_slot)
        .max(0) as i32;

    let extra = dig_str(root, &format!("llm_server.{role}.extra_args"))
        .unwrap_or_else(|| def_extra.to_string());
    let ea = parse_extra_args(&extra);
    if !ea.unknown.is_empty() {
        let msg = format!(
            "{role}: флаги extra_args не распознаны и игнорируются: {} — перенесите их \
             в llm.{role}.* / gpu.* (W2)",
            ea.unknown.join(", ")
        );
        warnings.push(msg.clone());
        notes.push(msg);
    }

    // F1 (M5 T0.1, корень выброса ~315 с): повторная загрузка роли on_demand
    // при занятой VRAM идёт через `llama_params_fit_impl` движка, который при
    // тесной памяти («свободно ~1900 МиБ,Projected 334») завершается за ~299 с
    // (замер f1_r1: fit chat 0,57 с → embedding 4,2 с → rerank 27,3 с →
    // embedding-перезагрузка 299 с). Если роль не выгружать, перезагрузок нет —
    // поэтому в server-профиле embedding/rerank по умолчанию держатся в VRAM
    // (`keep`, прогрев при старте, host.rs); desktop экономит VRAM как раньше.
    //
    // Смена политики по запросу владельца (30.10.2026): чат больше НЕ резидент.
    // По умолчанию в обоих профилях `load_on_demand`: модель чата не
    // предзагружается при старте llm-host и не удерживается принудительно —
    // движок выгружает её по grace-таймауту после простоя (по умолчанию 300 с),
    // а первый после простоя запрос платит за загрузку (секунды-десятки секунд).
    // Прежнее поведение возвращает явный `llm.chat.retention: keep_loaded`.
    let server = dig_str(root, "profile").as_deref() == Some("server");
    let default_retention = if server && (base == "embedding" || base == "rerank") {
        retention::KEEP_LOADED
    } else {
        retention::LOAD_ON_DEMAND
    };
    let retention_mode = match dig_str(root, &format!("llm.{role}.retention")).as_deref() {
        Some("keep_loaded") | Some("keep-loaded") | Some("keep") => retention::KEEP_LOADED,
        Some("load_on_demand") | Some("load-on-demand") | Some("ondemand") => {
            retention::LOAD_ON_DEMAND
        }
        Some(other) => {
            let msg = format!(
                "{role}: неизвестное llm.{role}.retention = «{other}» (ожидается \
                 keep_loaded|load_on_demand) — беру значение по умолчанию"
            );
            warnings.push(msg.clone());
            notes.push(msg);
            default_retention
        }
        None => default_retention,
    };
    let grace_seconds = dig_i64(root, &format!("llm.{role}.grace_seconds"))
        .unwrap_or(300)
        .max(0) as i32;

    let (kind, embedding, reranking) = match base {
        "embedding" => (model_kind::EMBEDDINGS, true, false),
        "rerank" => (model_kind::RERANK, false, true),
        "whisper" => (model_kind::WHISPER, false, false),
        _ => (model_kind::TEXT, false, false),
    };

    // legacy -ngl: уважаем, если gpu.n_gpu_layers не задан явно
    let legacy_n_gpu_layers = ea.n_gpu_layers;
    if let Some(n) = legacy_n_gpu_layers {
        if gpu.n_gpu_layers_set {
            if base != "whisper" {
                let msg = format!(
                    "{role}: -ngl {n} из extra_args игнорируется — задано \
                     gpu.n_gpu_layers = {}",
                    gpu.n_gpu_layers
                );
                warnings.push(msg.clone());
                notes.push(msg);
            }
        } else if base != "whisper" {
            notes.push(format!(
                "{role}: -ngl {n} взят из legacy extra_args; перенесите в gpu.n_gpu_layers"
            ));
        }
    }

    // `llm.<role>.*` приоритетнее legacy `extra_args`: у чата большой n_batch
    // (2048) даёт compute-буфер ≈1972 МиБ (замер §7.2), и его имеет смысл уменьшить
    // именно конфигом, а не строкой флагов llama-server.
    let n_batch = dig_i64(root, &format!("llm.{role}.n_batch"))
        .map(|v| v.max(0) as i32)
        .or(ea.n_batch);
    let n_ubatch = dig_i64(root, &format!("llm.{role}.n_ubatch"))
        .map(|v| v.max(0) as i32)
        .or(ea.n_ubatch);
    let n_threads = dig_i64(root, &format!("llm.{role}.n_threads"))
        .map(|v| v.max(0) as i32)
        .or(ea.n_threads);
    // KV-кэш роли: `llm.<role>.cache_type_k/v` (строка «q8_0» или число) приоритетнее
    // legacy `--cache-type-k/v`. Применяется нашим патчем движка.
    let cache_type_k = dig(root, &format!("llm.{role}.cache_type_k"))
        .and_then(|v| v.as_str())
        .and_then(parse_kv_type)
        .or_else(|| dig_i64(root, &format!("llm.{role}.cache_type_k")).map(|v| v.max(0) as i32))
        .or(ea.cache_type_k);
    let cache_type_v = dig(root, &format!("llm.{role}.cache_type_v"))
        .and_then(|v| v.as_str())
        .and_then(parse_kv_type)
        .or_else(|| dig_i64(root, &format!("llm.{role}.cache_type_v")).map(|v| v.max(0) as i32))
        .or(ea.cache_type_v);
    if let (Some(ub), Some(b)) = (n_ubatch, n_batch) {
        if ub > b {
            let msg = format!(
                "{role}: llm.{role}.n_ubatch ({ub}) больше n_batch ({b}) — движок урежет сам, \
                 но лучше задать n_ubatch <= n_batch"
            );
            warnings.push(msg.clone());
            notes.push(msg);
        }
    }

    Some(RoleConfig {
        role: role.to_string(),
        model_spec,
        port,
        n_ctx,
        retention_mode,
        grace_seconds,
        model_kind: kind,
        embedding,
        reranking,
        n_batch,
        n_ubatch,
        n_threads,
        cache_type_k,
        cache_type_v,
        legacy_n_gpu_layers,
        device,
        notes,
    })
}

/// Разобранные флаги legacy `extra_args`.
#[derive(Debug, Default, PartialEq)]
pub struct ExtraArgs {
    pub n_gpu_layers: Option<i32>,
    pub n_batch: Option<i32>,
    pub n_ubatch: Option<i32>,
    pub n_threads: Option<i32>,
    /// `--cache-type-k/v` (ggml_type): работает с нашим патчем движка.
    pub cache_type_k: Option<i32>,
    pub cache_type_v: Option<i32>,
    /// Нераспознанные флаги (с значениями) — для `hdsw check`.
    pub unknown: Vec<String>,
}

/// Тип KV-кэша по имени или числу (как у `llama-server --cache-type-k/v`).
///
/// Понимаем `f16` (1), `q4_0` (2), `q5_0` (6), `q8_0` (8), `bf16` (30) и просто
/// число (ggml_type). Неизвестное имя → `None`, тогда флаг попадёт в `unknown`
/// и честно останется в предупреждениях.
pub fn parse_kv_type(s: &str) -> Option<i32> {
    match s.trim().to_ascii_lowercase().as_str() {
        "f16" | "fp16" => Some(1),
        "q4_0" => Some(2),
        "q5_0" => Some(6),
        "q8_0" => Some(8),
        "bf16" => Some(30),
        "" => None,
        other => other.parse::<i32>().ok(),
    }
}

/// Разобрать строку `extra_args` (как её писал llama-server).
pub fn parse_extra_args(s: &str) -> ExtraArgs {
    let mut out = ExtraArgs::default();
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let t = tokens[i];
        // значение флага — следующий токен, если он не начинается с '-'
        let value = |i: &mut usize| -> Option<String> {
            match tokens.get(*i + 1).copied() {
                Some(v) if !v.starts_with('-') => {
                    *i += 1;
                    Some(v.to_string())
                }
                _ => None,
            }
        };
        match t {
            "-ngl" | "--n-gpu-layers" | "--gpu-layers" => {
                out.n_gpu_layers = value(&mut i).and_then(|v| v.parse().ok());
            }
            "-b" | "--batch-size" => {
                out.n_batch = value(&mut i).and_then(|v| v.parse().ok());
            }
            "-ub" | "--ubatch-size" => {
                out.n_ubatch = value(&mut i).and_then(|v| v.parse().ok());
            }
            "-t" | "--threads" => {
                out.n_threads = value(&mut i).and_then(|v| v.parse().ok());
            }
            "--cache-type-k" | "-ctk" => {
                out.cache_type_k = value(&mut i).and_then(|v| parse_kv_type(&v));
            }
            "--cache-type-v" | "-ctv" => {
                out.cache_type_v = value(&mut i).and_then(|v| parse_kv_type(&v));
            }
            other if other.starts_with('-') => {
                let v = value(&mut i);
                out.unknown.push(match v {
                    Some(v) => format!("{other} {v}"),
                    None => other.to_string(),
                });
            }
            other => out.unknown.push(other.to_string()),
        }
        i += 1;
    }
    out
}
