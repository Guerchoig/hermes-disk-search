//! Чтение `config.yaml` для `llm-host` (A2): маппинг
//! `llm_server.*` / `llm.*` / `gpu.*` → параметры инстансов.
//!
//! Правила совместимости (`PLAN_W2_LLM_HOST.md` §A2):
//! * старые ключи `llm_server.<role>.{port,model,ctx_per_slot,extra_args}`
//!   продолжают работать; `--ctx-size` в llama-server был `parallel * ctx_per_slot`,
//!   поэтому `n_ctx` считаем так же;
//! * из `extra_args` понимаем `-ngl/--n-gpu-layers`, `--batch-size`, `--ubatch-size`,
//!   `-t/--threads`; остальные флаги (например `--cache-type-k`) **не** молча
//!   игнорируются, а попадают в `warnings` для `hdsw check`;
//! * новые ключи `llm.<role>.{model,n_ctx,retention,grace_seconds}` и `gpu.*`
//!   имеют приоритет;
//! * `shared:<role>` резолвится в общий рантайм машины (`%LOCALAPPDATA%\llama-runtime`),
//!   а не в каталог проекта — иначе повторяется дефект `SPIKES.md` §14.7.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 14»: бывший один файл `config.rs`
//! (1827 строк) разрезан по секциям конфига, логика и тексты предупреждений не
//! менялись:
//!
//! * [`chat`] — режим LLM ([`Mode`]) и чат-специфика сборки: слоты
//!   (`llm_server.parallel`, дефолт по профилю) и внешний провайдер
//!   (`chat.provider: remote`);
//! * [`roles`] — [`RoleConfig`] и разбор `llm_server.<role>.*` / `llm.<role>.*`:
//!   имена ролей и реплик, дефолты, legacy `extra_args`, уникальность портов;
//! * [`gpu`] — `gpu.*`: бюджет VRAM, политика вытеснения, раскладка по картам
//!   (`GpuConfig`, `GpuPreset`, `AccelFacts`, разбор секции);
//! * [`whisper`] — транскрибация: псевдо-роль [`TRANSCRIBE_ROLE`], выбор
//!   Python-движка (`transcribe.engine: python`) и путь модели;
//! * здесь — имена базовых ролей и их реплик ([`role_base`] и соседи),
//!   [`LlmHostConfig`], чтение YAML ([`load`], [`dig`]) и общая сборка
//!   ([`build`]) плюс тесты.
//!
//! Публичный API (`hds_llama::config::…`, реэкспорт в `lib.rs`) не изменился.

mod chat;
mod gpu;
mod roles;
mod whisper;

use std::path::{Path, PathBuf};

use serde_yaml::Value;

use crate::error::{EngineError, Result};

pub use chat::Mode;
pub use gpu::{AccelFacts, GpuConfig, GpuDeviceAssignment, GpuPolicy, GpuPreset};
pub use roles::{parse_extra_args, parse_kv_type, ExtraArgs, RoleConfig};
pub use whisper::TRANSCRIBE_ROLE;

/// Роли, которые поднимает `llm-host` (порядок важен для логов/`status`).
pub const ROLES: [&str; 4] = ["chat", "embedding", "rerank", "whisper"];

/// Роли, существующие **ровно в одном экземпляре на машину** (§3.5): индексация
/// («один набор моделей индексации обрабатывает один файл одновременно»).
pub const SINGLE_INSTANCE_ROLES: [&str; 2] = ["embedding", "rerank"];

/// База имени с номером: `chat-2` → `Some("chat")`, `rerank-2` → `Some("rerank")`,
/// `embedding` → `None` (числа нет).
fn numbered_base(role: &str) -> Option<&str> {
    let (base, num) = role.rsplit_once('-')?;
    if base.is_empty() || num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(base)
}

/// Базовая роль имени: `chat-2`/`chat-3` → `chat`, `whisper-2` → `whisper`,
/// `embedding`/`rerank-2` → сами себя (M6 §3.5: реплики отличаются от базовой
/// роли только именем, портом и слотами — модель/контекст у них те же; реплики
/// допустимы только у чата и транскрибации).
pub fn role_base(role: &str) -> &str {
    for base in ["chat", "whisper"] {
        if role
            .strip_prefix(base)
            .and_then(|r| r.strip_prefix('-'))
            .is_some()
        {
            if let Some(nb) = numbered_base(role) {
                if nb == base {
                    return base;
                }
            }
        }
    }
    role
}

/// Номер реплики (`chat-2` → `Some(2)`, `chat`/`embedding`/`rerank-2` → `None`).
pub fn replica_index(role: &str) -> Option<u32> {
    let base = role_base(role);
    if base == role {
        return None;
    }
    role[base.len() + 1..].parse::<u32>().ok()
}

/// Роль-реплика (номерная роль с поддерживаемой базой: `chat-2`, `whisper-3`).
pub fn is_replica(role: &str) -> bool {
    replica_index(role).is_some()
}

/// Запрещённая реплика роли, существующей в единственном экземпляре (§3.5):
/// `embedding-2`, `rerank-3` и т.п. Возвращает базовую роль.
pub fn single_instance_violation(role: &str) -> Option<&'static str> {
    let base = numbered_base(role)?;
    SINGLE_INSTANCE_ROLES.iter().copied().find(|b| *b == base)
}

/// Конфиг `llm-host`: всё, что нужно треку A (без чтения индекса/поиска).
#[derive(Debug, Clone)]
pub struct LlmHostConfig {
    pub path: PathBuf,
    pub host: String,
    pub parallel: i32,
    pub autostart: bool,
    pub start_timeout: u64,
    pub mode: Mode,
    /// `llm.model_policy`: `fixed` (без авто-деградации) по умолчанию.
    pub model_policy: String,
    pub gpu: GpuConfig,
    pub roles: Vec<RoleConfig>,
    /// Некритичные замечания (идут в `hdsw check`).
    pub warnings: Vec<String>,
    /// Нарушения контракта §3.5 (fail-fast с числами): повторное назначение
    /// индексной роли, дубликаты портов и т.п. Непустой список = конфиг
    /// запускать нельзя (`Host::start`/`hds-llama-tools`: `llm_host_plan` отказываются с текстом).
    pub errors: Vec<String>,
}

impl LlmHostConfig {
    /// Роль по имени.
    pub fn role(&self, name: &str) -> Option<&RoleConfig> {
        self.roles.iter().find(|r| r.role == name)
    }

    /// Роли-реплики базовой роли (например все `chat*`): базовая — первой,
    /// затем `chat-2`, `chat-3`… по номеру (M6 §3.5/§3.6: одинаковые реплики,
    /// запросы раскидываются по ним внутри хоста).
    pub fn replicas_of(&self, base: &str) -> Vec<&RoleConfig> {
        let mut out: Vec<&RoleConfig> = self
            .roles
            .iter()
            .filter(|r| role_base(&r.role) == base)
            .collect();
        out.sort_by_key(|r| replica_index(&r.role).unwrap_or(0));
        out
    }

    /// Нарушения контракта (§3.5) в текстовом виде — для бинарей/логов.
    pub fn contract_note(&self) -> Option<String> {
        if self.errors.is_empty() {
            None
        } else {
            Some(format!(
                "конфиг нарушает правила раскладки ролей (§3.5) — {} ошибка(и):\n  {}",
                self.errors.len(),
                self.errors.join("\n  ")
            ))
        }
    }
}

/// Прочитать YAML-конфиг (BOM допускается, как в `hds/config.py`).
pub fn load(path: &Path) -> Result<LlmHostConfig> {
    let text = std::fs::read_to_string(path).map_err(|e| EngineError::Config {
        path: path.to_path_buf(),
        detail: format!("не читается: {e}"),
    })?;
    let root: Value = serde_yaml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
        EngineError::Config {
            path: path.to_path_buf(),
            detail: format!("не разобран как YAML: {e}"),
        }
    })?;
    Ok(build(path, &root))
}

/// Достать значение по пути вида `index.roots` (порт `hds/config.py:dig`).
pub fn dig<'a>(root: &'a Value, dotted: &str) -> Option<&'a Value> {
    let mut cur = root;
    for part in dotted.split('.') {
        cur = cur.get(part)?;
    }
    Some(cur)
}

pub(super) fn dig_str(root: &Value, dotted: &str) -> Option<String> {
    dig(root, dotted)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

pub(super) fn dig_i64(root: &Value, dotted: &str) -> Option<i64> {
    dig(root, dotted).and_then(|v| v.as_i64())
}

pub(super) fn dig_bool(root: &Value, dotted: &str) -> Option<bool> {
    dig(root, dotted).and_then(|v| v.as_bool())
}

/// Собрать конфиг из уже разобранного YAML (тестируется без файловой системы).
pub fn build(path: &Path, root: &Value) -> LlmHostConfig {
    let mut warnings: Vec<String> = Vec::new();
    let gpu = gpu::parse_gpu(root, &mut warnings);

    let parallel = chat::parallel(root);
    let mut roles: Vec<RoleConfig> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let chat_remote = chat::remote(root);
    // M6 T2 (§3.5): имена ролей = базовые `ROLES` + явные реплики чата/транскрибации
    // из конфига (`llm.<role>.*`, `llm_server.<role>.*`, `gpu.devices[].roles`).
    // Реплики индексных ролей запрещены: индексация — ровно один экземпляр.
    for role in roles::config_role_names(root, &gpu, &mut errors) {
        let role = role.as_str();
        if role == "chat" && chat_remote {
            warnings.push(
                "chat: provider remote — chat-роль в llm-host не поднимается (RAG ходит \
                 в chat.base_url); llm_server.chat.* игнорируется"
                    .to_string(),
            );
            continue;
        }
        if let Some(rc) = roles::build_role(root, role, parallel, &gpu, &mut warnings) {
            roles.push(rc);
        }
    }
    // §3.5: уникальные порты ролей/реплик (иначе два фасада рвутся за один порт).
    roles::check_unique_ports(&roles, &mut errors);

    LlmHostConfig {
        path: path.to_path_buf(),
        host: dig_str(root, "llm_server.host").unwrap_or_else(|| "127.0.0.1".to_string()),
        parallel,
        autostart: dig_bool(root, "llm_server.autostart").unwrap_or(true),
        start_timeout: dig_i64(root, "llm_server.start_timeout")
            .unwrap_or(300)
            .max(1) as u64,
        mode: Mode::parse(
            &dig_str(root, "llm_server.mode").unwrap_or_else(|| "embedded".to_string()),
        ),
        model_policy: dig_str(root, "llm.model_policy").unwrap_or_else(|| "fixed".to_string()),
        gpu,
        roles,
        warnings,
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::{model_kind, retention};

    /// Страж брошенных запросов: ключ из YAML доезжает до `GpuConfig`, 0 = выключен.
    #[test]
    fn abandoned_request_sec_parsed() {
        let root: serde_yaml::Value =
            serde_yaml::from_str("gpu:\n  abandoned_request_sec: 300\n").unwrap();
        let cfg = build(Path::new("t.yaml"), &root);
        assert_eq!(cfg.gpu.abandoned_request_sec, 300);

        let root: serde_yaml::Value =
            serde_yaml::from_str("gpu:\n  abandoned_request_sec: 0\n").unwrap();
        let cfg = build(Path::new("t.yaml"), &root);
        assert_eq!(cfg.gpu.abandoned_request_sec, 0, "0 = явно выключен");

        // без ключа — дефолт 900 с (15 мин)
        let root: serde_yaml::Value = serde_yaml::from_str("gpu: {}\n").unwrap();
        let cfg = build(Path::new("t.yaml"), &root);
        assert_eq!(cfg.gpu.abandoned_request_sec, 900);
    }

    /// Legacy-строка из реального конфига: понятые флаги + список непонятых.
    #[test]
    fn python_engine_drops_whisper_role() {
        let root: serde_yaml::Value = serde_yaml::from_str(
            "transcribe:\n  engine: python\nllm:\n  whisper:\n    model: w.bin\n",
        )
        .unwrap();
        let cfg = build(Path::new("t.yaml"), &root);
        assert!(
            !cfg.roles.iter().any(|r| role_base(&r.role) == "whisper"),
            "{:?}",
            cfg.roles.iter().map(|r| &r.role).collect::<Vec<_>>()
        );
        assert!(cfg.role("chat").is_some());

        let root: serde_yaml::Value = serde_yaml::from_str(
            "transcribe:\n  engine: legacy\nllm:\n  whisper:\n    model: w.bin\n",
        )
        .unwrap();
        let cfg = build(Path::new("t.yaml"), &root);
        assert!(cfg.role("whisper").is_some(), "legacy keeps whisper");
    }

    #[test]
    fn extra_args_parses_known_flags() {
        let ea = parse_extra_args("--cache-type-k q8_0 --cache-type-v q8_0 -ngl 99");
        assert_eq!(ea.n_gpu_layers, Some(99));
        // С нашим патчем движка эти флаги больше не «неизвестные»: они доезжают
        // до llama.cpp (q8_0 = GGML_TYPE_Q8_0 = 8).
        assert_eq!(ea.cache_type_k, Some(8));
        assert_eq!(ea.cache_type_v, Some(8));
        assert!(
            ea.unknown.is_empty(),
            "непознанных флагов быть не должно: {:?}",
            ea.unknown
        );

        let ea = parse_extra_args("--batch-size 8192 --ubatch-size 8192 -ngl 99");
        assert_eq!(ea.n_batch, Some(8192));
        assert_eq!(ea.n_ubatch, Some(8192));
        assert_eq!(ea.n_gpu_layers, Some(99));
        assert!(ea.unknown.is_empty());

        let ea = parse_extra_args("-ngl 0");
        assert_eq!(ea.n_gpu_layers, Some(0));
        assert!(ea.unknown.is_empty());

        let ea = parse_extra_args("-fa --jinja");
        assert_eq!(ea.n_gpu_layers, None);
        assert_eq!(ea.unknown, vec!["-fa".to_string(), "--jinja".to_string()]);
    }

    /// Маппинг конфига: `shared:<role>`, `n_ctx = parallel * ctx_per_slot`,
    /// retention, модель-виды и warning про нераспознанные флаги.
    #[test]
    fn config_maps_roles_like_python() {
        let yaml = r#"
index:
  whisper_model_path: ""
llm_server:
  host: "127.0.0.1"
  parallel: 1
  chat:
    port: 8010
    model: "shared:chat"
    ctx_per_slot: 32768
    extra_args: "--cache-type-k q8_0 -ngl 99"
  embedding:
    port: 8011
    model: "shared:embedding"
    ctx_per_slot: 8192
  rerank:
    port: 8012
    model: "shared:rerank"
    ctx_per_slot: 8192
    extra_args: "-ngl 0"
"#;
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("test.yaml"), &root);

        assert_eq!(cfg.mode, Mode::Embedded);
        assert_eq!(cfg.model_policy, "fixed");
        assert_eq!(cfg.gpu.device_index, 1);
        assert_eq!(cfg.parallel, 1);
        assert_eq!(cfg.roles.len(), 3, "whisper без модели роль не планируем");

        let chat = cfg.role("chat").expect("chat");
        assert_eq!(chat.model_spec, "shared:chat");
        assert_eq!(chat.n_ctx, 32768);
        // Смена политики (30.10.2026): чат по умолчанию load_on_demand — не резидент.
        assert_eq!(chat.retention_mode, retention::LOAD_ON_DEMAND);
        assert_eq!(chat.model_kind, model_kind::TEXT);
        assert_eq!(chat.legacy_n_gpu_layers, Some(99));

        let emb = cfg.role("embedding").expect("embedding");
        assert_eq!(emb.model_kind, model_kind::EMBEDDINGS);
        assert!(emb.embedding && !emb.reranking);
        assert_eq!(emb.retention_mode, retention::LOAD_ON_DEMAND);
        assert_eq!(emb.n_batch, Some(8192));
        assert_eq!(emb.n_ubatch, Some(8192));

        let rr = cfg.role("rerank").expect("rerank");
        assert_eq!(rr.model_kind, model_kind::RERANK);
        assert!(rr.reranking && !rr.embedding);
        assert_eq!(
            rr.legacy_n_gpu_layers,
            Some(0),
            "реранкер по legacy — на CPU"
        );

        // KV-квант из legacy `extra_args` теперь применяется нашим патчем движка,
        // а не превращается в предупреждение «флаг не распознан».
        assert_eq!(chat.cache_type_k, Some(8), "q8_0 из extra_args");
        assert_eq!(
            chat.cache_type_v, None,
            "в этом конфиге задан только `--cache-type-k`"
        );
        assert!(
            !cfg.warnings.iter().any(|w| w.contains("--cache-type-k")),
            "предупреждения про KV-флаги быть не должно: {:?}",
            cfg.warnings
        );
    }

    /// M4 §3.1: слоты чата по профилю — `profile: server` без явного
    /// `llm_server.parallel` → 5; desktop/без профиля → 1; явное значение сильнее.
    #[test]
    fn parallel_defaults_by_profile() {
        let server: Value =
            serde_yaml::from_str("profile: server\nllm_server: {host: \"127.0.0.1\"}").unwrap();
        assert_eq!(build(Path::new("t.yaml"), &server).parallel, 5);
        let desktop: Value = serde_yaml::from_str("llm_server: {host: \"127.0.0.1\"}").unwrap();
        assert_eq!(build(Path::new("t.yaml"), &desktop).parallel, 1);
        let explicit: Value =
            serde_yaml::from_str("profile: server\nllm_server: {host: \"127.0.0.1\", parallel: 2}")
                .unwrap();
        assert_eq!(
            build(Path::new("t.yaml"), &explicit).parallel,
            2,
            "явное значение сильнее профильного дефолта"
        );
    }

    /// F1 (M5 T0.1): в server-профиле embedding/rerank по умолчанию `keep`
    /// (без перезагрузок нет и ~299-с fit при тесной VRAM); desktop —
    /// `load_on_demand` как раньше; явный ключ сильнее дефолта профиля.
    #[test]
    fn retention_defaults_by_profile() {
        let server: Value = serde_yaml::from_str(
            "profile: server\nllm_server: {host: \"127.0.0.1\"}\nembedding: {base_url: \"http://127.0.0.1:8011/v1\"}",
        )
        .unwrap();
        let cfg = build(Path::new("t.yaml"), &server);
        assert_eq!(
            cfg.role("embedding").unwrap().retention_mode,
            retention::KEEP_LOADED,
            "server: embedding держим в VRAM"
        );
        assert_eq!(
            cfg.role("rerank").unwrap().retention_mode,
            retention::KEEP_LOADED,
            "server: rerank держим в VRAM"
        );

        let desktop: Value = serde_yaml::from_str("llm_server: {host: \"127.0.0.1\"}").unwrap();
        let cfg = build(Path::new("t.yaml"), &desktop);
        assert_eq!(
            cfg.role("embedding").unwrap().retention_mode,
            retention::LOAD_ON_DEMAND,
            "desktop: экономия VRAM как раньше"
        );
        assert_eq!(
            cfg.role("rerank").unwrap().retention_mode,
            retention::LOAD_ON_DEMAND
        );

        // Явный ключ сильнее профильного дефолта.
        let explicit: Value = serde_yaml::from_str(
            "profile: server\nllm:\n  embedding:\n    retention: load_on_demand",
        )
        .unwrap();
        let cfg = build(Path::new("t.yaml"), &explicit);
        assert_eq!(
            cfg.role("embedding").unwrap().retention_mode,
            retention::LOAD_ON_DEMAND,
            "явный retention сильнее дефолта профиля"
        );
    }

    /// Имена/числа типов KV-кэша (`--cache-type-k/v`) → ggml_type.
    #[test]
    fn kv_type_names_map_to_ggml_ids() {
        assert_eq!(parse_kv_type("Q8_0"), Some(8), "регистр не важен");
        assert_eq!(parse_kv_type("q8_0"), Some(8));
        assert_eq!(parse_kv_type("f16"), Some(1));
        assert_eq!(parse_kv_type("bf16"), Some(30));
        assert_eq!(
            parse_kv_type("4"),
            Some(4),
            "числовой ggml_type проходит как есть"
        );
        assert_eq!(parse_kv_type("не-тип"), None);
        assert_eq!(parse_kv_type(""), None);
    }

    /// T1.4 (PLAN_AUTO_TRANSCRIBE): `transcribe` — выше индексации и index-ролей,
    /// ниже чата; порядок «1) поиск/чат → 2) автотранскрибация → 3) индексация».
    #[test]
    fn transcribe_priority_sits_between_chat_and_index_roles() {
        let gpu = GpuConfig::default();
        assert_eq!(gpu.priority_of(TRANSCRIBE_ROLE), 60);
        assert!(
            gpu.priority_of("chat") > gpu.priority_of(TRANSCRIBE_ROLE),
            "чат вытесняется позже автотранскрибации"
        );
        for index_role in ["embedding", "rerank", "whisper"] {
            assert!(
                gpu.priority_of(TRANSCRIBE_ROLE) > gpu.priority_of(index_role),
                "'{index_role}' должен вытесняться раньше автотранскрибации"
            );
        }
    }

    /// Роль вне `gpu.priorities` получает 0 — вытесняется первой (защита чата).
    #[test]
    fn unknown_role_priority_is_zero() {
        assert_eq!(GpuConfig::default().priority_of("не-роль"), 0);
    }

    /// M6 T2 (§3.5): чат-реплика `chat-2` — своя роль с портом/контекстом; модель
    /// наследуется от базовой роли (`shared:chat`), retention — как у чата (дефолт
    /// `load_on_demand`; явный `llm.chat-2.retention` тоже работает).
    #[test]
    fn chat_replica_is_parsed_like_base_role() {
        let yaml = r#"
llm:
  chat-2:
    port: 8030
llm_server:
  parallel: 5
  chat: { port: 8010 }
"#;
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        assert!(
            cfg.errors.is_empty(),
            "реплика чата легальна: {:?}",
            cfg.errors
        );
        let chat2 = cfg.role("chat-2").expect("реплика разобрана");
        assert_eq!(chat2.port, 8030, "порт реплики — из конфига");
        assert_eq!(
            chat2.model_spec, "shared:chat",
            "модель — как у базовой роли"
        );
        assert_eq!(chat2.model_kind, model_kind::TEXT);
        assert_eq!(
            chat2.retention_mode,
            retention::LOAD_ON_DEMAND,
            "чат-реплика наследует новый дефолт load_on_demand"
        );
        assert_eq!(cfg.replicas_of("chat").len(), 2, "chat + chat-2");
    }

    /// M6 T2 (§3.5): реплика индексной роли — нарушение контракта с числами
    /// (индексация существует ровно в одном экземпляре на машину).
    #[test]
    fn index_role_replica_is_contract_error() {
        let root: Value =
            serde_yaml::from_str("llm:\n  rerank-2: { model: \"shared:rerank\" }\n").expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        let note = cfg.contract_note().expect("ошибка контракта");
        assert!(note.contains("rerank-2"), "{note}");
        assert!(note.contains("§3.5"), "{note}");
        assert!(note.contains("одном экземпляре"), "{note}");
        assert!(cfg.role("rerank-2").is_none(), "роль не создаётся");
    }

    /// M6 T2 (§3.5): порты ролей уникальны — дубль даёт ошибку с числами.
    #[test]
    fn duplicate_ports_are_contract_error() {
        let root: Value = serde_yaml::from_str(
            "llm:\n  chat-2: { port: 8012 }\nllm_server:\n  chat: { port: 8010 }\n",
        )
        .expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        let note = cfg.contract_note().expect("ошибка контракта");
        assert!(note.contains("8012"), "число порта в сообщении: {note}");
        assert!(note.contains("chat-2"), "{note}");
        assert!(note.contains("rerank"), "обе роли названы: {note}");
    }

    /// M6 T2 (§3.5): `role_base`/`replica_index` разбирают имена реплик, а
    /// индексные роли реплик не имеют.
    #[test]
    fn replica_name_helpers() {
        assert_eq!(role_base("chat"), "chat");
        assert_eq!(role_base("chat-2"), "chat");
        assert_eq!(role_base("whisper-10"), "whisper");
        assert_eq!(role_base("embedding"), "embedding");
        assert_eq!(replica_index("chat-2"), Some(2));
        assert_eq!(replica_index("chat"), None);
        assert!(!is_replica("embedding"));
        assert_eq!(single_instance_violation("embedding-2"), Some("embedding"));
        assert_eq!(single_instance_violation("chat-2"), None);
    }

    /// Новые ключи `llm.<role>.{n_batch,n_ubatch,n_threads}` приоритетнее legacy
    /// `extra_args` (и предупреждают, если `n_ubatch > n_batch`).
    #[test]
    fn new_keys_override_legacy_batch() {
        let yaml = r#"
index:
  whisper_model_path: ""
llm_server:
  host: "127.0.0.1"
  parallel: 1
  chat:
    port: 8010
    model: "shared:chat"
    ctx_per_slot: 32768
    extra_args: "--batch-size 4096 --ubatch-size 4096 -ngl 99"
llm:
  chat:
    n_batch: 512
    n_ubatch: 1024
    n_threads: 4
"#;
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("test.yaml"), &root);
        let chat = cfg.role("chat").expect("chat");
        assert_eq!(
            chat.n_batch,
            Some(512),
            "llm.chat.n_batch перебивает --batch-size"
        );
        assert_eq!(chat.n_ubatch, Some(1024));
        assert_eq!(chat.n_threads, Some(4));
        assert!(
            cfg.warnings.iter().any(|w| w.contains("n_ubatch")),
            "n_ubatch > n_batch — предупреждаем: {:?}",
            cfg.warnings
        );
    }

    /// T1: `gpu.devices` разбирается, неизвестные роли и кривые записи — warn
    /// (не молча), остальная раскладка продолжает работать.
    #[test]
    fn gpu_devices_layout_parsed_with_warnings() {
        let yaml = r#"
index:
  whisper_model_path: ""
gpu:
  device_index: 2
  devices:
    - { index: 1, roles: [chat] }
    - { index: 2, roles: [embedding, rerank] }
    - { index: 3, roles: [unknown_role] }
    - { index: бяка, roles: [] }
    - { index: 4 }
llm_server:
  chat: { port: 8010, model: "shared:chat" }
"#;
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        assert_eq!(
            cfg.gpu.role_assignments("chat"),
            vec![1],
            "карта chat из раскладки"
        );
        assert_eq!(
            cfg.gpu.role_assignments("embedding"),
            vec![2],
            "карта embedding из раскладки"
        );
        assert_eq!(
            cfg.gpu.role_assignments("rerank"),
            vec![2],
            "embedding/rerank легально делят одну карту (§3.5: «лёгкая добавка»)"
        );
        assert!(cfg.gpu.role_assignments("whisper").is_empty());
        assert!(
            cfg.warnings.iter().any(|w| w.contains("unknown_role")),
            "неизвестная роль — предупреждение: {:?}",
            cfg.warnings
        );
        assert!(
            cfg.warnings.iter().any(|w| w.contains("gpu.devices[3]")),
            "кривые записи — предупреждение: {:?}",
            cfg.warnings
        );
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("gpu.device_index=2")),
            "смешение стилей (devices + device_index) — предупреждение"
        );
    }

    /// T1: `llm_server.<role>.device` парсится; `llm.<role>.device` сильнее;
    /// отрицательный индекс игнорируется с предупреждением.
    #[test]
    fn role_device_key_parsed() {
        let yaml = r#"
index:
  whisper_model_path: ""
llm_server:
  chat:
    port: 8010
    model: "shared:chat"
    device: 2
  rerank:
    port: 8012
    device: -5
llm:
  chat:
    device: 3
"#;
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        assert_eq!(
            cfg.role("chat").unwrap().device,
            Some(3),
            "llm.<role>.device приоритетнее llm_server.<role>.device"
        );
        assert_eq!(
            cfg.role("rerank").unwrap().device,
            None,
            "отрицательный индекс игнорируется"
        );
        assert!(
            cfg.warnings
                .iter()
                .any(|w| w.contains("rerank") && w.contains("-5")),
            "отрицательный device — предупреждение: {:?}",
            cfg.warnings
        );
    }

    /// M6 T4 §3.4: пресет раскладывает существующие роли по картам; явная
    /// `gpu.devices` сильнее; без пресета/автодетекта ничего не меняется.
    #[test]
    fn gpu_preset_layout_and_override() {
        let yaml = r#"
index:
  whisper_model_path: ""
gpu:
  preset: nvidia-n
llm_server:
  parallel: 1
  chat:    { port: 8010, model: "shared:chat" }
  chat-2:  { port: 8030, model: "shared:chat" }
  embedding: { port: 8011, model: "shared:embedding" }
  rerank:  { port: 8012, model: "shared:rerank" }
llm:
  whisper:   { model: "shared:whisper" }
  whisper-2: { model: "shared:whisper" }
"#;
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        assert_eq!(cfg.gpu.preset, GpuPreset::NvidiaN);
        let names: Vec<String> = cfg.roles.iter().map(|r| r.role.clone()).collect();
        let facts = AccelFacts {
            count: 2,
            vendors: vec!["nvidia".into(), "nvidia".into()],
        };
        let layout = cfg.gpu.effective_layout(&facts, &names).expect("layout");
        let card_of = |role: &str| {
            layout
                .iter()
                .find(|a| a.roles.iter().any(|r| r == role))
                .map(|a| a.index)
        };
        assert_eq!(card_of("chat"), Some(1), "чат-реплики — round-robin");
        assert_eq!(card_of("chat-2"), Some(2));
        assert_eq!(card_of("whisper"), Some(1), "whisper — по картам");
        assert_eq!(card_of("whisper-2"), Some(2));
        assert_eq!(
            card_of("embedding"),
            Some(2),
            "индексация — выделенная карта"
        );
        assert_eq!(card_of("rerank"), Some(2));

        // Пресет nvidia-n на AMD-картах — fail-fast с числами (§2).
        let amd = AccelFacts {
            count: 1,
            vendors: vec!["amd".into()],
        };
        let err = cfg.gpu.effective_layout(&amd, &names).expect_err("AMD");
        assert!(err.contains("nvidia"), "err={err}");
        assert!(err.contains("amd"), "err={err}");

        // Явная `gpu.devices` сильнее пресета (§3.4).
        let yaml2 = r#"
index:
  whisper_model_path: ""
gpu:
  preset: nvidia-n
  devices:
    - { index: 1, roles: [chat] }
llm_server:
  chat:   { port: 8010, model: "shared:chat" }
  chat-2: { port: 8030, model: "shared:chat" }
"#;
        let root2: Value = serde_yaml::from_str(yaml2).expect("yaml2");
        let cfg2 = build(Path::new("t.yaml"), &root2);
        let names2: Vec<String> = cfg2.roles.iter().map(|r| r.role.clone()).collect();
        let layout2 = cfg2.gpu.effective_layout(&facts, &names2).expect("layout2");
        assert_eq!(layout2.len(), 1, "взята явная раскладка: {layout2:?}");
        assert_eq!(layout2[0].index, 1);
        assert_eq!(layout2[0].roles, vec!["chat".to_string()]);
    }

    /// M6 T4 §3.4: `gpu.autodetect` по умолчанию выключен (ничего не меняется);
    /// при `true` пресет подбирается по вендорам/числу карт.
    #[test]
    fn gpu_autodetect_off_by_default() {
        assert_eq!(GpuPreset::parse("nvidia-n"), Some(GpuPreset::NvidiaN));
        assert_eq!(GpuPreset::parse("amd"), Some(GpuPreset::AmdN));
        assert_eq!(GpuPreset::parse("metal"), Some(GpuPreset::Apple));
        assert_eq!(GpuPreset::parse("бяка"), None);

        let yaml = "index:\n  whisper_model_path: \"\"\nllm_server:\n  chat: { port: 8010, model: \"shared:chat\" }\n";
        let root: Value = serde_yaml::from_str(yaml).expect("yaml");
        let cfg = build(Path::new("t.yaml"), &root);
        let names: Vec<String> = cfg.roles.iter().map(|r| r.role.clone()).collect();
        let facts = AccelFacts {
            count: 2,
            vendors: vec!["nvidia".into(), "nvidia".into()],
        };
        assert!(!cfg.gpu.autodetect, "автодетект по умолчанию выключен");
        assert!(
            cfg.gpu.effective_layout(&facts, &names).unwrap().is_empty(),
            "без пресета/автодетекта раскладка пуста (компат)"
        );

        let yaml2 = "gpu:\n  autodetect: true\nindex:\n  whisper_model_path: \"\"\nllm_server:\n  chat: { port: 8010, model: \"shared:chat\" }\n";
        let root2: Value = serde_yaml::from_str(yaml2).expect("yaml2");
        let cfg2 = build(Path::new("t.yaml"), &root2);
        let names2: Vec<String> = cfg2.roles.iter().map(|r| r.role.clone()).collect();
        let layout = cfg2
            .gpu
            .effective_layout(&facts, &names2)
            .expect("autodetect layout");
        let card_of = |role: &str| {
            layout
                .iter()
                .find(|a| a.roles.iter().any(|r| r == role))
                .map(|a| a.index)
        };
        assert_eq!(
            card_of("chat"),
            Some(1),
            "две NVIDIA → nvidia-n: {layout:?}"
        );
        assert_eq!(card_of("embedding"), Some(2), "индексация — карта 2");

        // Одна NVIDIA → nvidia-one (одна запись на карту 1).
        let one = AccelFacts {
            count: 1,
            vendors: vec!["nvidia".into()],
        };
        assert_eq!(GpuPreset::autodetect(&one), GpuPreset::NvidiaOne);
        assert_eq!(GpuPreset::autodetect(&facts), GpuPreset::NvidiaN);
    }
}
