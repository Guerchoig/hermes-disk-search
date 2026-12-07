//! Диагностика окружения (порт `hds/diag.py::run_checks` «по смыслу») — общий код
//! для `hds check` (CLI) и `/api/diagnostics` (веб-интерфейс).
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 10»: бывший один файл `diag.rs`
//! (4789 строк) разрезан по подсистемам — [`index`] (БД, корни, OCR, роли LLM,
//! лемматизатор, реранк, профиль, аудит, периметр, очередь, раскладка установки),
//! [`gpu`] (наблюдаемость и карта ролей по устройствам), [`transcribe`]
//! (ffmpeg, движок, диаризация, модели, демон), [`anonymize`] и [`agent`]
//! (A6.1). Здесь остались общий тип [`Check`], константы, сборка
//! [`run_checks`] и тесты.
//!
//! Публичный API не изменился: всё, что было `pub` в `diag.rs`, реэкспортировано
//! ниже.
//!
//! V2-14: вынесен из `hds-index` в отдельный крейт `hds-diag`; прежний путь
//! `hds-index::diag::…` упразднён — потребители зовут `hds_diag::…`, а `hds-index`
//! освобождён от `hds-agent`/`hds-anonymize` (они были нужны только диагностике).
//!
//! Раньше жил в `hds-cli`, но `hds-cli` зависит от `hds-ui` (подкоманда `hds ui`) —
//! поэтому вынесен в отдельную библиотеку, чтобы UI мог вызывать проверки
//! **в процессе**, без запуска второго бинаря.
//!
//! Покрываем: БД, корни, чат-роль, embedding-роль (+контекст), OCR (tesseract),
//! ffmpeg, лемматизатор (через `capabilities` воркера), реранк, GPU-раскладку,
//! транскрибацию, анонимизацию и зону агента (`agent-*`, A6.1 — при выключенном
//! агенте одна строка «агент выключен»). Осознанно **не** покрываем
//! whisper/mpxj/vulkan — их проверяет Python-версия до W5.

pub mod agent;
pub mod anonymize;
pub mod gpu;
pub mod index;
pub mod transcribe;

use std::time::Duration;

use hds_core::config::Config;

// Публичный API крейта (шаг 10: имена и группировка сохранены).
pub use agent::{check_agent, check_agent_for};
pub use gpu::check_gpu_observability;
pub use index::{
    check_db, check_index_transcribe_legacy, check_install_layout, check_roots, missing_langs,
    norm_path, ocr_langs, probe_role, props_context, resolve_model, role_addr, runtime_dir,
    tessdata_dirs, tesseract_exe, tesseract_ready, which, Probe,
};
pub use transcribe::{
    check_auto_transcribe_dirs, check_diarization, check_transcribe_daemon, diarization_check,
    diarization_summary, engine_dir, ffmpeg_exe, ffmpeg_verdict, requested_backend_check,
    requested_backend_of, transcribe_summary, DiarBackend, DiarSummary, NemotronCheck,
    TranscribeSummary,
};

// Внутренние помощники: нужны сборке `run_checks`; помощники, которые
// вызывает только тестовый модуль, импортируются под `cfg(test)`.
use anonymize::check_anonymize;
use gpu::check_gpu_roles;
use index::{
    check_audit, check_chat, check_chat_provider, check_config_shadow, check_lemmatizer, check_mpp,
    check_ocr, check_perimeter, check_profile, check_queue, check_rerank, emb_check, emb_ctx_check,
    size_mb, worker_caps,
};
use transcribe::{check_ffmpeg, check_transcribe, check_transcribe_llm};

#[cfg(test)]
use gpu::{preset_hint_text, role_device_from_cfg};
#[cfg(test)]
use index::{layout_check, queue_check, RoleBin};
#[cfg(test)]
use transcribe::{latest_llm_stats, llm_line, platform_diar_ep, requested_backend_check_with};

/// Таймаут сетевого зонда (как `_PROBE_TIMEOUT = 3` в Python).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Idle-timeout воркера диагностики (проверка лемматизатора короткая, но 60 с
/// дефолта иногда мало на старте — держим как CLI: 3600 с).
const DIAG_WORKER_IDLE: Duration = Duration::from_secs(3600);

/// Один пункт проверки (поля как в `diag.run_checks`: `id/status/title/msg/fix`).
pub struct Check {
    pub id: &'static str,
    /// `ok` | `warn` | `fail`.
    pub status: &'static str,
    pub title: String,
    pub msg: String,
    pub fix: String,
}

impl Check {
    fn new(id: &'static str, status: &'static str, title: impl Into<String>) -> Check {
        Check {
            id,
            status,
            title: title.into(),
            msg: String::new(),
            fix: String::new(),
        }
    }

    fn msg(mut self, m: impl Into<String>) -> Check {
        self.msg = m.into();
        self
    }

    fn fix(mut self, f: impl Into<String>) -> Check {
        self.fix = f.into();
        self
    }
}

pub fn run_checks(cfg: &Config) -> Vec<Check> {
    let mut checks = vec![
        check_profile(cfg),
        check_db(cfg),
        check_roots(cfg),
        check_chat(cfg),
    ];
    checks.push(check_diarization(cfg));
    // F2 (B2): фактический запрос конвейера — рядом с хостовым выбором. Строки
    // нет, если клиентского ключа нет (backend решит хост).
    if let Some(c) = requested_backend_check(cfg, requested_backend_of(cfg).as_deref()) {
        checks.push(c);
    }
    checks.push(check_index_transcribe_legacy(cfg));
    checks.push(check_auto_transcribe_dirs(cfg));
    checks.push(check_transcribe_daemon());
    // P1: новый путь транскрибации (python-sidecar) — движок/профиль/интерпретатор.
    checks.push(check_transcribe(cfg));
    // P4: LLM-постобработка — включённость/модель/хост и счётчики последнего
    // прогона (в заголовке, потому что `ok` печатается без `msg`).
    checks.push(check_transcribe_llm(cfg));
    // P6: анонимизация — venv/веса/БД/lease (`hds anon check` — та же сводка).
    checks.push(check_anonymize(cfg));
    // A6.1: зона агента — конфиг, Node-воркер, Python, база меток v2, реестр
    // проектов, ключи и токены, маршрут /mcp/agent/<P>, индекс, демон зеркала.
    // При `agent.enabled: false` — ровно одна строка «агент выключен».
    checks.extend(check_agent(cfg));

    // embedding-роль пробуем один раз — переиспользуем для контекста (как Python)
    let emb_probe = probe_role(cfg, "embedding", PROBE_TIMEOUT);
    checks.push(emb_check(cfg, &emb_probe));
    if let Some(c) = emb_ctx_check(&emb_probe) {
        checks.push(c);
    }

    checks.push(check_ocr(cfg));
    checks.push(check_ffmpeg(cfg));
    if let Some(c) = check_config_shadow(cfg) {
        checks.push(c);
    }
    if let Some(c) = check_install_layout() {
        checks.push(c);
    }
    match worker_caps() {
        Ok((norm, mpp)) => {
            checks.push(check_lemmatizer(norm));
            checks.push(check_mpp(mpp));
        }
        Err(e) => {
            checks.push(check_lemmatizer(false).msg(e.message()));
            checks.push(check_mpp(false).msg(e.message()));
        }
    }
    if let Some(c) = check_rerank(cfg) {
        checks.push(c);
    }

    checks.push(check_gpu_observability(cfg));
    checks.push(check_gpu_roles(cfg));
    checks.push(check_audit(cfg));
    checks.push(check_perimeter(cfg));
    checks.push(check_queue(cfg));
    checks.push(check_chat_provider(cfg));
    checks.push(
        Check::new(
            "gpu-manual",
            "warn",
            "whisper / Vulkan проверяются вручную (GPU-чек-лист W3)",
        )
        .msg("Аппаратные пути (CUDA/Vulkan/Metal) в CI не проверяются: нет GPU/раннера."),
    );
    checks
}

#[cfg(test)]
mod tests {
    use super::{check_perimeter, check_profile, layout_check, RoleBin};
    use serde_yaml::Value;
    use std::path::PathBuf;

    fn cfg(text: &str) -> Value {
        serde_yaml::from_str(text).unwrap()
    }

    /// M4 T3: статусы пункта `queue` — выключено/нет снапшота/свежий/устаревший
    /// и предупреждение про `wait_timeout_sec` ≥ клиентского таймаута.
    #[test]
    fn queue_check_statuses() {
        use super::queue_check;
        use hds_core::queue::{QueueConfig, CLIENT_TIMEOUT_SEC};
        use serde_json::json;

        let snapshot = |ts: f64| {
            json!({
                "ts": ts,
                "enabled": true,
                "policy": "rr",
                "max_inflight": 4,
                "max_depth": 20,
                "wait_timeout_sec": 240,
                "depth": 2,
                "executing": 1,
                "granted": 7,
                "rejected_full": 1,
                "timeouts": 2,
                "aborted": 0,
                "total_wait_ms": 4200,
                "wait_p50_ms": 1200,
                "wait_p95_ms": 3000,
                "per_user": [{ "user": "user:anna", "waiting": 2, "executing": 1 }],
            })
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();

        // desktop (по умолчанию) — очередь выключена, пункт ok.
        let c = cfg("index:\n  roots: []");
        let q = QueueConfig::from_config(&c);
        let chk = queue_check(&c, &q, None);
        assert_eq!(chk.status, "ok");
        assert!(chk.title.contains("выключена"), "title={}", chk.title);

        // server без снапшота — warn: статус никто не пишет (MCP не запущен).
        let c = cfg("profile: server");
        let q = QueueConfig::from_config(&c);
        let chk = queue_check(&c, &q, None);
        assert_eq!(chk.status, "warn", "msg={}", chk.msg);
        assert!(chk.msg.contains("отсутствует"), "msg={}", chk.msg);
        assert!(chk.fix.contains("mcp-http"), "fix={}", chk.fix);

        // server + свежий снапшот — ok с числами и «кто кого ждёт».
        let chk = queue_check(&c, &q, Some(snapshot(now)));
        assert_eq!(chk.status, "ok", "msg={}", chk.msg);
        assert!(chk.msg.contains("исполняется 1"), "msg={}", chk.msg);
        assert!(chk.msg.contains("ждёт 2"), "msg={}", chk.msg);
        assert!(chk.msg.contains("1200 / 3000"), "msg={}", chk.msg);
        assert!(chk.msg.contains("user:anna: ждёт 2"), "msg={}", chk.msg);

        // server + устаревший снапшот — warn с подсказкой про MCP-процесс.
        let chk = queue_check(&c, &q, Some(snapshot(now - 120.0)));
        assert_eq!(chk.status, "warn");
        assert!(chk.title.contains("устарел"), "title={}", chk.title);
        assert!(chk.fix.contains("mcp-http"), "fix={}", chk.fix);

        // server + ожидание ≥ клиентского таймаута — warn с числами.
        let c2 = cfg("profile: server\nqueue:\n  wait_timeout_sec: 300");
        let q2 = QueueConfig::from_config(&c2);
        assert!(q2.wait_timeout_sec >= CLIENT_TIMEOUT_SEC);
        let chk = queue_check(&c2, &q2, Some(snapshot(now)));
        assert_eq!(chk.status, "warn");
        assert!(
            chk.fix.contains(&CLIENT_TIMEOUT_SEC.to_string()),
            "fix={}",
            chk.fix
        );
    }

    /// P4: `hds check` показывает статус LLM и счётчики патчей из последнего
    /// `transcript.json` (без запуска воркера).
    #[test]
    fn transcribe_check_reports_llm_status_and_patch_stats() {
        use super::{latest_llm_stats, llm_line};
        let s = hds_transcribe::Settings::from_config(&cfg("transcribe:\\n  engine: python"));
        assert!(llm_line(&s).contains("выключена"), "{}", llm_line(&s));

        let s = hds_transcribe::Settings::from_config(&cfg(
            "transcribe:\n  llm:\n    enabled: true\n    model: chat\n    base_url: 'http://127.0.0.1:8010/v1'\n",
        ));
        let line = llm_line(&s);
        assert!(line.contains("включена: model=chat"), "{line}");
        assert!(line.contains("model=chat"), "{line}");
        assert!(line.contains("http://127.0.0.1:8010/v1"), "{line}");

        let dir = std::env::temp_dir().join(format!("hds-diag-llm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp");
        assert!(latest_llm_stats(&dir).is_none(), "пустой state_dir");
        std::fs::write(
            dir.join("meet.transcript.json"),
            r#"{"postprocess": {"llm": {"enabled": true, "model": "chat",
                "proposed": 9, "applied": 2, "rejected": 7, "needs_review": 1,
                "latency_ms": 1235.4}}}"#,
        )
        .expect("записать");
        let stats = latest_llm_stats(&dir).expect("счётчики");
        assert!(stats.contains("предложено 9"), "{stats}");
        assert!(stats.contains("принято 2"), "{stats}");
        assert!(stats.contains("отклонено 7"), "{stats}");
        assert!(stats.contains("review 1"), "{stats}");
        assert!(stats.contains("1235 мс"), "{stats}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F3 (M5 T0.3): рассинхрон `llm_server.parallel` ↔ `rate_limit.max_inflight`
    /// помечается warn с числами; согласованные дефолты — не помечаются.
    #[test]
    fn queue_check_warns_on_inflight_parallel_mismatch() {
        use super::queue_check;
        use hds_core::queue::QueueConfig;

        // Явный рассинхрон: слотов чата 5, исполнение 3 → warn с числами.
        let c = cfg("profile: server\nllm_server:\n  parallel: 5\n\
             rate_limit:\n  max_inflight: 3\nqueue:\n  enabled: true");
        let q = QueueConfig::from_config(&c);
        let chk = queue_check(&c, &q, None);
        assert_eq!(chk.status, "warn", "msg={}", chk.msg);
        assert!(
            chk.fix.contains("llm_server.parallel (5)"),
            "fix={}",
            chk.fix
        );
        assert!(chk.fix.contains("max_inflight (3)"), "fix={}", chk.fix);

        // Согласованные дефолты server (parallel 5 / inflight 5) — warn только
        // про отсутствие снапшота, не про рассинхрон.
        let c = cfg("profile: server");
        let q = QueueConfig::from_config(&c);
        assert_eq!(q.max_inflight, 5, "дефолт server — как parallel (F3)");
        let chk = queue_check(&c, &q, None);
        assert!(!chk.fix.contains("max_inflight (3)"), "fix={}", chk.fix);
    }

    /// M5 T1 (§3.2): пункт `chat_provider` — local по умолчанию; remote без
    /// base_url/api_key — warn с подсказками; полный remote — ok.
    #[test]
    fn chat_provider_check_statuses() {
        use super::check_chat_provider;

        // Дефолт (нет ключа provider) — local, ok.
        let c = check_chat_provider(&cfg("index:\n  roots: []"));
        assert_eq!(c.status, "ok");
        assert!(c.title.contains("локальная"), "title={}", c.title);

        // remote без base_url и api_key — warn с двумя подсказками.
        let c = check_chat_provider(&cfg("chat:\n  provider: remote"));
        assert_eq!(c.status, "warn", "msg={}", c.msg);
        assert!(c.fix.contains("chat.base_url"), "fix={}", c.fix);
        assert!(c.fix.contains("chat.api_key"), "fix={}", c.fix);

        // Полный remote (https + ключ) — ok, с напоминанием об анонимизации.
        let c = check_chat_provider(&cfg(
            "chat:\n  provider: remote\n  base_url: \"https://api.example.com/v1\"\n  api_key: \"sk-test\"",
        ));
        assert_eq!(c.status, "ok", "msg={}", c.msg);
        assert!(
            c.msg.contains("W9"),
            "напоминание про анонимизацию: {}",
            c.msg
        );
        assert!(
            !c.msg.contains("sk-test"),
            "секрет не печатается: {}",
            c.msg
        );
    }

    /// M6 T1 (§3.1/§3.5): пункт `gpu_roles` — без раскладки ok (компат);
    /// двойное назначение роли и кривые записи — warn (fix содержит числа).
    /// HTTP-ветка (живые устройства) в юнит-тестах не проверяется — правила
    /// «одна роль — одна карта» дублируются fail-fast'ом реестра (registry_plan.rs).
    #[test]
    fn gpu_roles_check_statuses() {
        use super::check_gpu_roles;

        // Раскладки нет — ok, компат device_index.
        let c = check_gpu_roles(&cfg("index:\n  roots: []"));
        assert_eq!(c.status, "ok", "msg={}", c.msg);
        assert!(c.title.contains("не задана"), "title={}", c.title);
        assert!(c.msg.contains("gpu.device_index=1"), "msg={}", c.msg);
        // M6 T4 §3.4: подсказка о пресете — в msg, статус не меняет.
        assert!(c.msg.contains("пресет раскладки"), "msg={}", c.msg);

        // Двойное назначение embedding (devices + role-ключ) — warn с числами.
        let c = check_gpu_roles(&cfg(
            "gpu:\n  devices:\n    - { index: 1, roles: [chat, embedding] }\n\
             llm_server:\n  embedding:\n    device: 2",
        ));
        assert_eq!(c.status, "warn", "msg={}", c.msg);
        assert!(c.fix.contains("более чем на одну карту"), "fix={}", c.fix);
        assert!(c.fix.contains("embedding"), "fix={}", c.fix);

        // Кривая запись gpu.devices — warn с номером записи, молча не пропускается.
        let c = check_gpu_roles(&cfg("gpu:\n  devices:\n    - {}"));
        assert_eq!(c.status, "warn", "msg={}", c.msg);
        assert!(c.fix.contains("gpu.devices[0]"), "fix={}", c.fix);
    }

    /// M6-1 (код-ревью M6, 10.10.2026): карта роли читается и из нового ключа
    /// `llm.<role>.device` (приоритетнее `llm_server.<role>.device`) — зеркально
    /// рантайму `hds-llama::config::build_role`. До фикса роль «исчезала» из
    /// `gpu_roles`, а двойное назначение с `gpu.devices` не ловилось.
    #[test]
    fn role_device_prefers_llm_key() {
        use super::role_device_from_cfg;

        // Новый ключ `llm.<role>.device`.
        let (ix, n) = role_device_from_cfg(&cfg("llm:\n  chat:\n    device: 2"), "chat");
        assert_eq!(ix, Some(2), "карта из llm.chat.device");
        assert_eq!(n, 1);

        // Старый ключ `llm_server.<role>.device` — фолбэк сохранён.
        let (ix, n) = role_device_from_cfg(&cfg("llm_server:\n  chat:\n    device: 3"), "chat");
        assert_eq!(ix, Some(3), "фолбэк на llm_server.chat.device");
        assert_eq!(n, 1);

        // Новый ключ + запись gpu.devices → два источника (двойное назначение).
        let (ix, n) = role_device_from_cfg(
            &cfg(
                "llm:\n  chat:\n    device: 2\ngpu:\n  devices:\n    - { index: 1, roles: [chat] }",
            ),
            "chat",
        );
        assert_eq!(ix, Some(2), "role-ключ сильнее раскладки");
        assert_eq!(n, 2, "двойное назначение видно: {n} источников");

        // Отрицательный индекс игнорируется (как в рантайме: filter(>=0)).
        let (ix, n) = role_device_from_cfg(&cfg("llm:\n  chat:\n    device: -1"), "chat");
        assert_eq!(ix, None);
        assert_eq!(n, 0);
    }

    /// M6 T4 §3.4: подсказка о пресете — подбор по вендорам/числу карт,
    /// смешанные вендоры → «пресеты недоступны»; статус пункта не меняется.
    #[test]
    fn preset_hint_suggests_by_vendor() {
        use super::preset_hint_text;
        use serde_json::json;

        let dev = |desc: &str| json!({ "backend": "CUDA", "description": desc });
        let one = [dev("NVIDIA GeForce RTX 3060")];
        let two = [
            dev("NVIDIA GeForce RTX 3060"),
            dev("NVIDIA GeForce RTX 4090"),
        ];
        let amd = [dev("AMD Radeon RX 7900 XTX")];
        let mixed = [
            dev("NVIDIA GeForce RTX 3060"),
            dev("AMD Radeon RX 7900 XTX"),
        ];
        fn refs_fn(v: &[serde_json::Value]) -> Vec<&serde_json::Value> {
            v.iter().collect()
        }

        assert!(
            preset_hint_text(None, false, &refs_fn(&one)).contains("gpu.preset=nvidia-one"),
            "одна NVIDIA → nvidia-one"
        );
        assert!(
            preset_hint_text(None, false, &refs_fn(&two)).contains("gpu.preset=nvidia-n"),
            "две NVIDIA → nvidia-n"
        );
        assert!(
            preset_hint_text(None, false, &refs_fn(&amd)).contains("gpu.preset=amd-n"),
            "AMD → amd-n"
        );
        assert!(
            preset_hint_text(None, false, &refs_fn(&mixed)).contains("смешанные вендоры"),
            "микс → пресеты недоступны"
        );
        assert!(
            preset_hint_text(Some("amd-n"), false, &refs_fn(&one))
                .contains("задан gpu.preset=amd-n"),
            "явно заданный пресет виден в подсказке"
        );
        assert!(
            preset_hint_text(None, false, &[]).contains("не видно"),
            "без живых устройств — честное «не видно»"
        );
        let auto = preset_hint_text(None, true, &refs_fn(&one));
        assert!(auto.contains("autodetect=true"), "autodetect виден: {auto}");
        assert!(
            auto.contains("уместен gpu.preset=nvidia-one"),
            "автодетект подсказывает пресет: {auto}"
        );
    }

    /// M2 T1: desktop — ok; server без access.enabled/ui — warn; полный server — ok.
    #[test]
    fn profile_check_statuses() {
        // Нет ключа profile → desktop, ok.
        let c = check_profile(&cfg("index:\n  roots: []"));
        assert_eq!(c.status, "ok");
        assert!(c.title.contains("desktop"), "title={}", c.title);

        // server без access.enabled и без ui → warn (два предупреждения).
        let c = check_profile(&cfg("profile: server"));
        assert_eq!(c.status, "warn", "msg={}", c.msg);
        assert!(c.msg.contains("access.enabled"), "msg={}", c.msg);
        assert!(c.msg.contains("ui"), "msg={}", c.msg);
        assert!(!c.fix.is_empty());

        // server + access.enabled, ui нет → warn (только про ui).
        let c = check_profile(&cfg("profile: server\naccess:\n  enabled: true"));
        assert_eq!(c.status, "warn");
        assert!(c.msg.contains("ui"), "msg={}", c.msg);
        assert!(!c.msg.contains("access.enabled выключен"), "msg={}", c.msg);

        // server + access.enabled + ui → ok.
        let c = check_profile(&cfg(
            "profile: server\naccess:\n  enabled: true\nui:\n  host: 127.0.0.1\n  port: 8765",
        ));
        assert_eq!(c.status, "ok");
    }

    /// F8 (T0 M4): периметр — loopback → ok; не-loopback host → warn;
    /// не-loopback + trusted_proxy → предупреждение о подделке IP.
    #[test]
    fn perimeter_check_statuses() {
        // Дефолт (loopback) — ok, состояние видно в msg.
        let c = check_perimeter(&cfg("index:\n  roots: []"));
        assert_eq!(c.status, "ok", "msg={}", c.msg);
        assert!(c.msg.contains("trusted_proxy=false"), "msg={}", c.msg);
        assert!(c.msg.contains("rate_limit=выключен"), "msg={}", c.msg);

        // Не-loopback host — warn с подсказкой.
        let c = check_perimeter(&cfg("ui:\n  host: 0.0.0.0\n"));
        assert_eq!(c.status, "warn", "msg={}", c.msg);
        assert!(c.msg.contains("не loopback"), "msg={}", c.msg);
        assert!(!c.fix.is_empty());

        // Не-loopback + trusted_proxy — warn про подделку IP.
        let c = check_perimeter(&cfg("trusted_proxy: true\nmcp_http:\n  host: 0.0.0.0\n"));
        assert_eq!(c.status, "warn");
        assert!(c.msg.contains("ПОДДЕЛАТЬ"), "msg={}", c.msg);

        // trusted_proxy при loopback — не предупреждаем.
        let c = check_perimeter(&cfg("trusted_proxy: true\nui:\n  host: 127.0.0.1\n"));
        assert_eq!(c.status, "ok", "msg={}", c.msg);
        assert!(c.msg.contains("trusted_proxy=true"), "msg={}", c.msg);

        // server-профиль → rate_limit включён в состоянии.
        let c = check_perimeter(&cfg("profile: server\nui:\n  host: 127.0.0.1\n"));
        assert!(c.msg.contains("rate_limit=включён"), "msg={}", c.msg);
    }
    /// Инцидент 15.10.2026 (релиз 0.20.1): OCR/ffmpeg не должны выглядеть
    /// «не найденными» из-за минимального `PATH` службы — проверяем разбор языков
    /// и вердикт ffmpeg (чистые функции, без ФС и без реального окружения).
    #[test]
    fn ocr_langs_split_and_ffmpeg_verdict() {
        use super::{ffmpeg_verdict, ocr_langs};

        assert_eq!(
            ocr_langs(&cfg("index:\n  ocr_lang: \"rus+eng\"")),
            vec!["rus", "eng"]
        );
        assert_eq!(ocr_langs(&cfg("index:\n  ocr_lang: eng")), vec!["eng"]);
        // Ключа нет — прежний продуктовый дефолт.
        assert_eq!(ocr_langs(&cfg("index:\n  roots: []")), vec!["rus", "eng"]);

        // CLI найден → ok независимо от движка (путь виден в msg).
        let p = std::path::Path::new("C:/tools/ffmpeg.exe");
        let c = ffmpeg_verdict(Some(p), false);
        assert_eq!(c.status, "ok");
        assert!(c.msg.contains("ffmpeg.exe"), "msg={}", c.msg);

        // CLI нет, но движок на месте → не warn, а справка (декодирует движок).
        let c = ffmpeg_verdict(None, true);
        assert_eq!(c.status, "ok", "msg={}", c.msg);
        assert!(c.msg.contains("llm-host"), "msg={}", c.msg);

        // Ни CLI, ни движка → warn с подсказкой про машинную установку.
        let c = ffmpeg_verdict(None, false);
        assert_eq!(c.status, "warn");
        assert!(c.fix.contains("winget"), "fix={}", c.fix);
    }

    /// Tesseract: отсутствующие языковые пакеты ищутся в `index.ocr_tessdata`
    /// (не только рядом с бинарём и не только в пользовательском каталоге).
    #[test]
    fn missing_ocr_langs_reads_tessdata_dir() {
        use super::missing_langs;

        let dir = std::env::temp_dir().join(format!("hds-diag-ocr-{}", std::process::id()));
        let td = dir.join("tessdata");
        std::fs::create_dir_all(&td).unwrap();
        std::fs::write(td.join("rus.traineddata"), b"x").unwrap();
        let tess = dir.join("tesseract.exe");
        std::fs::write(&tess, b"x").unwrap();

        let c = cfg(&format!(
            "index:\n  ocr_lang: \"rus+zzz\"\n  ocr_tessdata: '{}'",
            td.display()
        ));
        assert_eq!(
            missing_langs(&c, &tess),
            vec!["zzz"],
            "rus на месте, zzz нет"
        );

        std::fs::write(td.join("zzz.traineddata"), b"x").unwrap();
        assert!(missing_langs(&c, &tess).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 0.20.3: пункт `layout` — раскладка, из которой запускаются роли служб.
    ///
    /// Живой инцидент 16.10.2026: плоская установка (`<root>\bin\hds.exe`) осталась
    /// зарегистрированной на `bin\`, а обновление подменяло только `app\<ver>` за
    /// указателем `app\current` — роли продолжали работать прежними файлами, и откат
    /// указателя ни на что не влиял. Пункт обязан это показывать.
    #[test]
    fn layout_check_flags_flat_roles_next_to_a_versioned_tree() {
        let root = PathBuf::from(r"C:\hds");
        let flat = vec![RoleBin {
            role: "ui".into(),
            root: root.clone(),
            exe: root.join("bin").join("hds.exe"),
        }];

        // Версии ещё нет: простая раскладка — рабочее состояние, не warn.
        let before = layout_check(&flat, &|_| false).expect("службы есть — пункт печатается");
        assert_eq!(before.status, "ok", "{}", before.msg);
        assert!(before.title.contains("Простая"), "{}", before.title);

        // Версия есть, а роль работает из плоского bin\ — сам инцидент.
        let bad = layout_check(&flat, &|_| true).expect("службы есть");
        assert_eq!(bad.status, "warn", "{}", bad.msg);
        assert!(bad.msg.contains("hds.exe"), "{}", bad.msg);
        assert!(bad.fix.contains("service install"), "{}", bad.fix);

        // Роли переведены на активную версию — снимаем предупреждение.
        let versioned = vec![RoleBin {
            role: "ui".into(),
            root: root.clone(),
            exe: root.join("app").join("current").join("bin").join("hds.exe"),
        }];
        let good = layout_check(&versioned, &|_| true).expect("службы есть");
        assert_eq!(good.status, "ok", "{}", good.msg);
        assert!(good.title.contains(r"app\current"), "{}", good.title);

        // Служб нет (настольная установка) — пункта нет вовсе.
        assert!(layout_check(&[], &|_| true).is_none());
    }

    /// Установщик сервера генерирует минимальный конфиг без `llm_server.<role>.model`.
    /// Диагностика обязана подставлять `shared:<role>` — как рантайм, иначе `hds check`
    /// ищет GGUF в `<state>/<role>` и ложно падает (находка при установке 0.20.5).
    #[test]
    fn resolve_model_defaults_to_shared_role() {
        use super::resolve_model;
        use std::sync::Mutex;

        // `LLAMA_RUNTIME_DIR` — глобальная переменная процесса; сериализуем тест.
        static ENV: Mutex<()> = Mutex::new(());
        let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());

        let td = std::env::temp_dir().join(format!("hds-diag-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&td);
        let runtime = td.join("runtime");
        let emb = runtime.join("models").join("embedding");
        std::fs::create_dir_all(&emb).unwrap();
        let gguf = emb.join("bge-m3-Q8_0.gguf");
        std::fs::write(&gguf, b"x").unwrap();
        std::env::set_var("LLAMA_RUNTIME_DIR", &runtime);

        // Минимальный server-конфиг установщика: роль не задана.
        let c = cfg("profile: server\nllm_server:\n  parallel: 1");
        assert_eq!(resolve_model(&c, "embedding"), gguf);

        // Пустое значение — тоже дефолт, а не путь от корня проекта.
        let c = cfg("llm_server:\n  embedding:\n    model: ''");
        assert_eq!(resolve_model(&c, "embedding"), gguf);

        // Явный путь по-прежнему сильнее дефолта.
        let explicit = td.join("explicit.gguf");
        let c = cfg(&format!(
            "llm_server:\n  embedding:\n    model: '{}'",
            explicit.display()
        ));
        assert_eq!(resolve_model(&c, "embedding"), explicit);

        std::env::remove_var("LLAMA_RUNTIME_DIR");
        let _ = std::fs::remove_dir_all(&td);
    }

    /// W8: `device: auto` в диагностике показывает тот EP, который выберет платформа
    /// (directml — Windows, coreml — macOS, cpu — прочее); macOS вживую не проверен.
    #[test]
    fn platform_auto_ep_matches_platform() {
        let ep = super::platform_diar_ep();
        let want = if cfg!(windows) {
            "directml"
        } else if cfg!(target_os = "macos") {
            "coreml"
        } else {
            "cpu"
        };
        assert_eq!(ep, want);
    }

    /// W5: вердикт пункта `diarization` — off / nemotron3 / legacy-fallback.
    #[test]
    fn diarization_verdict_statuses() {
        use super::{diarization_check, DiarBackend, DiarSummary, NemotronCheck};

        fn summary(configured: Option<&str>, backend: DiarBackend) -> DiarSummary {
            DiarSummary {
                configured: configured.map(|s| s.to_string()),
                backend,
                device: "auto".to_string(),
                device_auto: "cpu",
                chunk_min: 10.0,
                nemotron_model: None,
                nemotron: NemotronCheck::Missing,
                sortformer_model: None,
                ffmpeg: true,
                warnings: Vec::new(),
            }
        }
        let model = PathBuf::from("D:\\models\\nemotron3\\nemotron3_diar_v3.onnx");

        // off — диаризация выключена осознанно.
        let c = diarization_check(&summary(Some("off"), DiarBackend::Off));
        assert_eq!(c.status, "ok");
        assert!(c.title.contains("выключена"), "{}", c.title);

        // nemotron3 без модели — fail: задание упадёт, fallback в speech нет.
        let c = diarization_check(&summary(Some("nemotron3"), DiarBackend::Nemotron3));
        assert_eq!(c.status, "fail");
        assert!(c.fix.contains("fetch_nemotron3_model"), "{}", c.fix);

        // Модель есть, но не прошла размер/sha256 — тоже fail.
        let mut s = summary(Some("nemotron3"), DiarBackend::Nemotron3);
        s.nemotron_model = Some(model.clone());
        s.nemotron = NemotronCheck::Failed("размер модели не тот".to_string());
        let c = diarization_check(&s);
        assert_eq!(c.status, "fail");
        assert!(c.title.contains("не прошла проверку"), "{}", c.title);

        // Модель в порядке — ok; путь/sha256/EP/ffmpeg видны в заголовке
        // (`hds check` печатает у `ok` только его).
        s.nemotron = NemotronCheck::Ok;
        let c = diarization_check(&s);
        assert_eq!(c.status, "ok");
        assert!(c.title.contains("sha256 ok"), "{}", c.title);
        assert!(c.title.contains("ffmpeg найден"), "{}", c.title);
        assert!(c.title.contains("EP auto"), "{}", c.title);
        assert!(c.title.contains("nemotron3_diar_v3.onnx"), "{}", c.title);

        // Без ffmpeg nemotron3 работать не может — fail.
        s.ffmpeg = false;
        let c = diarization_check(&s);
        assert_eq!(c.status, "fail");
        assert!(c.title.contains("ffmpeg"), "{}", c.title);

        // Авто-подбор без Nemotron-3 — warn с причиной (legacy sortformer).
        let mut s = summary(None, DiarBackend::Sortformer);
        s.sortformer_model = Some(PathBuf::from("D:\\models\\sf\\model.gguf"));
        let c = diarization_check(&s);
        assert_eq!(c.status, "warn");
        assert!(c.msg.contains("Nemotron-3 не найдена"), "{}", c.msg);
        assert!(c.fix.contains("nemotron3"), "{}", c.fix);

        // Явный sortformer: с моделью ok (регресс), без модели — warn.
        let mut s = summary(Some("sortformer"), DiarBackend::Sortformer);
        s.sortformer_model = Some(PathBuf::from("D:\\models\\sf\\model.gguf"));
        let c = diarization_check(&s);
        assert_eq!(c.status, "ok");
        assert!(c.title.contains("legacy"), "{}", c.title);
        let c = diarization_check(&summary(Some("sortformer"), DiarBackend::Sortformer));
        assert_eq!(c.status, "warn");

        // Предупреждения разбора конфига не теряются.
        let mut s = summary(Some("nemotron3"), DiarBackend::Nemotron3);
        s.nemotron_model = Some(model);
        s.nemotron = NemotronCheck::Ok;
        s.warnings.push("chunk_min 99 вне 2..=30".to_string());
        assert!(diarization_check(&s).msg.contains("chunk_min 99"));
    }

    /// F5 (ревью M2): при `backend: off`/`sortformer` модель Nemotron-3 **не**
    /// проверяется (400 МБ не читаются) — состояние `NotChecked`; при `nemotron3`
    /// проверка остаётся (файл неверного размера — `Failed`).
    #[test]
    fn off_and_sortformer_do_not_hash_model() {
        use super::{diarization_summary, DiarBackend, NemotronCheck};

        let td = std::env::temp_dir().join(format!("hds-diar-nohash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&td);
        std::fs::create_dir_all(&td).unwrap();
        let model = td.join("nemotron3_diar_v3.onnx");
        std::fs::write(&model, b"y").unwrap();
        let model_yaml = model.display().to_string().replace('\\', "/");

        for (value, backend) in [
            ("off", DiarBackend::Off),
            ("sortformer", DiarBackend::Sortformer),
        ] {
            let c = cfg(&format!(
                "diarization:\n  backend: {value}\n  nemotron3:\n    model: '{model_yaml}'\n"
            ));
            let s = diarization_summary(&c);
            assert_eq!(s.backend, backend);
            assert_eq!(
                s.nemotron,
                NemotronCheck::NotChecked,
                "backend {value}: модель не должна проверяться"
            );
            assert!(!s.nemotron.checked() && !s.nemotron_ok());
        }

        // Нужен nemotron3 — проверяем: маленький файл не проходит по размеру.
        let c = cfg(&format!(
            "diarization:\n  backend: nemotron3\n  nemotron3:\n    model: '{model_yaml}'\n"
        ));
        let s = diarization_summary(&c);
        assert!(s.nemotron.checked(), "nemotron3 обязан проверить модель");
        assert!(
            matches!(s.nemotron, NemotronCheck::Failed(_)),
            "{:?}",
            s.nemotron
        );

        let _ = std::fs::remove_dir_all(&td);
    }

    /// W5: `diarization_summary` читает новые ключи и повторяет правило хоста
    /// «конфиг → авто»; sha256 не считается для файла неверного размера.
    #[test]
    fn diarization_summary_reads_config() {
        use super::{diarization_summary, DiarBackend, NemotronCheck};

        let td = std::env::temp_dir().join(format!("hds-diar-sum-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&td);
        std::fs::create_dir_all(&td).unwrap();
        let model = td.join("nemotron3_diar_v3.onnx");
        std::fs::write(&model, b"x").unwrap();
        let model_yaml = model.display().to_string().replace('\\', "/");

        let c = cfg(&format!(
            "diarization:\n  backend: nemotron3\n  nemotron3:\n    model: '{model_yaml}'\n    \
             device: directml\n    chunk_min: 99\n"
        ));
        let s = diarization_summary(&c);
        assert_eq!(s.backend, DiarBackend::Nemotron3);
        assert_eq!(s.configured.as_deref(), Some("nemotron3"));
        assert_eq!(s.nemotron_model.as_deref(), Some(model.as_path()));
        // Маленький файл не проходит проверку размера — и sha256 не считается.
        assert!(matches!(s.nemotron, NemotronCheck::Failed(_)));
        assert!(!s.nemotron_ok());
        assert!(s.warnings.iter().any(|w| w.contains("chunk_min")));

        // Неизвестный backend — предупреждение, дальше авто (модель не прошла ⇒ sortformer).
        let c = cfg(&format!(
            "diarization:\n  backend: bogus\n  nemotron3:\n    model: '{model_yaml}'\n"
        ));
        let s = diarization_summary(&c);
        assert_eq!(s.backend, DiarBackend::Sortformer);
        assert!(
            s.warnings.iter().any(|w| w.contains("'bogus'")),
            "{:?}",
            s.warnings
        );

        // off — прямой выбор; неизвестный device — предупреждение.
        let c = cfg("diarization:\n  backend: off\n  nemotron3:\n    device: gpu\n");
        let s = diarization_summary(&c);
        assert_eq!(s.backend, DiarBackend::Off);
        assert_eq!(s.device, "gpu");
        assert!(
            s.warnings.iter().any(|w| w.contains("'gpu'")),
            "{:?}",
            s.warnings
        );

        // Секции `diarization.backend` нет — backend решает модель. Явно задаём
        // несуществующий путь, чтобы тест не зависел от установленных моделей
        // машины: файла нет ⇒ sortformer.
        let absent = td
            .join("absent.onnx")
            .display()
            .to_string()
            .replace('\\', "/");
        let c = cfg(&format!(
            "index:\n  roots: []\ndiarization:\n  nemotron3:\n    model: '{absent}'\n"
        ));
        let s = diarization_summary(&c);
        assert!(s.configured.is_none());
        assert_eq!(s.backend, DiarBackend::Sortformer);
        assert!(
            !s.nemotron_model
                .as_deref()
                .map(|p| p.exists())
                .unwrap_or(false),
            "модель не должна существовать"
        );
        assert_eq!(s.device, "auto");

        let _ = std::fs::remove_dir_all(&td);
    }

    /// F2 (B2): фактический запрос конвейера — `None` без ключа, `off`/`ok`,
    /// явный `nemotron3` без модели — `fail` с командой установки, явный
    /// `sortformer` без `.gguf` — `warn`, неизвестное значение — `warn`.
    ///
    /// Модели передаются напрямую (`requested_backend_check_with`): результат не
    /// зависит от того, что установлено на машине (dev-машина с sortformer/whisper
    /// в `%APPDATA%` `directories` читает через Win32, env-переменной не подменить).
    #[test]
    fn requested_backend_check_statuses() {
        use super::requested_backend_check_with;

        // Ключа нет — строки нет (backend решит хост).
        assert!(requested_backend_check_with(None, None, None).is_none());
        assert!(requested_backend_check_with(Some("  "), None, None).is_none());

        // Явный off — ok (модели не нужны).
        let c = requested_backend_check_with(Some("off"), None, None).expect("off");
        assert_eq!(c.status, "ok");

        // Явный nemotron3 без модели — fail: запрос сильнее конфига хоста.
        let c = requested_backend_check_with(Some("nemotron3"), None, None).expect("nemotron3");
        assert_eq!(c.status, "fail");
        assert!(c.fix.contains("fetch_nemotron3_model"), "{}", c.fix);

        // Модель есть, но размер не тот — fail про проверку (sha256 не считается).
        let td = std::env::temp_dir().join(format!("hds-req-backend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&td);
        std::fs::create_dir_all(&td).unwrap();
        let model = td.join("nemotron3_diar_v3.onnx");
        std::fs::write(&model, b"x").unwrap();
        let hit =
            requested_backend_check_with(Some("nemotron3"), Some(&model), None).expect("nemotron3");
        assert_eq!(hit.status, "fail");
        assert!(hit.title.contains("не прошла проверку"), "{}", hit.title);

        // Явный sortformer: без `.gguf` — warn, с моделью — ok.
        let hit = requested_backend_check_with(Some("sortformer"), Some(&model), None)
            .expect("sortformer");
        assert_eq!(hit.status, "warn");
        assert!(hit.fix.contains("fetch_diarization_model"), "{}", hit.fix);
        let gguf = td.join("model.gguf");
        std::fs::write(&gguf, b"x").unwrap();
        let hit = requested_backend_check_with(Some("sortformer"), None, Some(&gguf))
            .expect("sortformer");
        assert_eq!(hit.status, "ok");
        assert!(hit.title.contains("sortformer"), "{}", hit.title);

        // Неизвестное значение — warn, задание не блокируем.
        let hit = requested_backend_check_with(Some("bogus"), None, None).expect("bogus");
        assert_eq!(hit.status, "warn");
        assert!(hit.title.contains("bogus"), "{}", hit.title);

        let _ = std::fs::remove_dir_all(&td);
    }

    /// F2: `requested_backend_of` повторяет правило клиента — `None`, пока ключ
    /// `auto_transcribe.diarization_backend` не задан явно.
    #[test]
    fn requested_backend_of_follows_client_key() {
        use super::requested_backend_of;
        assert_eq!(
            requested_backend_of(&cfg("auto_transcribe:\n  mode: transcript\n")),
            None
        );
        assert_eq!(
            requested_backend_of(&cfg(
                "auto_transcribe:\n  diarization_backend: sortformer\n"
            ))
            .as_deref(),
            Some("sortformer")
        );
        // Выключенная диаризация — поля в теле нет.
        assert_eq!(
            requested_backend_of(&cfg(
                "auto_transcribe:\n  diarization: false\n  diarization_backend: sortformer\n"
            )),
            None
        );
    }

    /// P5.6: `hds check` видит модели на диске по `transcribe.models_dir`
    /// (GigaAM-веса, HF-снапшоты, ONNX-экспорт) без запуска воркера.
    #[test]
    fn transcribe_summary_lists_models_from_models_dir() {
        use super::transcribe_summary;
        let root = std::env::temp_dir().join(format!("hds-diag-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let models = root.join("models");
        std::fs::create_dir_all(models.join("gigaam")).expect("temp");
        std::fs::write(models.join("gigaam").join("v3_e2e_rnnt.ckpt"), b"x").expect("temp");
        let segmentation = models
            .join("hf-home")
            .join("hub")
            .join("models--pyannote--segmentation-3.0")
            .join("snapshots")
            .join("abc");
        std::fs::create_dir_all(&segmentation).expect("temp");
        std::fs::create_dir_all(models.join("gigaam-onnx").join("e2e_rnnt")).expect("temp");
        std::fs::write(
            models
                .join("gigaam-onnx")
                .join("e2e_rnnt")
                .join("v3_e2e_rnnt_encoder.onnx"),
            b"x",
        )
        .expect("temp");
        let path = models.to_string_lossy().replace('\\', "/");
        let text = format!(
            "transcribe:\n  engine: python\n  models_dir: '{path}'\n  asr:\n    backend: onnx\n"
        );
        let s = transcribe_summary(&cfg(&text));
        let present = |name: &str| {
            s.models
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, ok)| *ok)
                .unwrap_or(false)
        };
        assert!(present("GigaAM"), "{:?}", s.models);
        assert!(present("segmentation-3.0"), "{:?}", s.models);
        assert!(present("ONNX"), "{:?}", s.models);
        assert!(!present("wav2vec2-ru"), "{:?}", s.models);
        let _ = std::fs::remove_dir_all(&root);
    }
}
