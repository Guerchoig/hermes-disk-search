//! Проверка анонимизации (P6): sidecar, веса, БД токенов и GPU-lease.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 10»: часть бывшего `diag.rs` —
//! `has_gliner_onnx` и `check_anonymize`. Текст пункта и его статусы
//! (`warn` при отсутствии моделей — штатный fallback CPU) не менялись.

use std::fs;
use std::path::Path;

use hds_core::config::{self, Config};

use super::{probe_role, Check, Probe, PROBE_TIMEOUT};

/// Есть ли ONNX-веса GLiNER в HF-кэше (рекурсивно). Имя файла не фиксировано:
/// `knowledgator/gliner-pii-large-v1.0` публикует квантованный
/// `onnx/model_quint8.onnx`, поэтому принимаем любой `*.onnx`.
pub(super) fn has_gliner_onnx(dir: &Path) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = match fs::read_dir(&d) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .and_then(|x| x.to_str())
                .map(|x| x.eq_ignore_ascii_case("onnx"))
                .unwrap_or(false)
            {
                return true;
            }
        }
    }
    false
}

/// P6: анонимизация — sidecar (venv), веса, БД токенов и GPU-lease.
///
/// Реальный `/internal/anon/enter` **не** вызываем: он выгрузил бы роли chat на
/// время проверки. Вместо этого сообщаем конфигурацию и доступность `llm_host`
/// (пункт `chat` проверяет его подробно); недоступность — штатный fallback CPU,
/// поэтому это `warn`, а не `fail`: `hds check` не должен «краснеть» на машинах,
/// где анонимизация не используется.
pub(super) fn check_anonymize(cfg: &Config) -> Check {
    let root = config::project_root();
    let settings = hds_anonymize::Settings::from_config(cfg);
    let models = hds_anonymize::settings::models_dir(&root);
    let python = hds_anonymize::discover_python(&root);
    let db = settings.db_abs(&root);

    let mut missing: Vec<String> = Vec::new();
    if python.is_none() {
        missing.push("venv-anonymize".to_string());
    }
    if !models.join("navec_news_v1_1B_250K_300d_100q.tar").is_file() {
        missing.push("navec".to_string());
    }
    if !models.join("slovnet_ner_news_v1.tar").is_file() {
        missing.push("slovnet".to_string());
    }
    if !has_gliner_onnx(&models.join("hf-home")) {
        missing.push("GLiNER ONNX".to_string());
    }

    let db_note = if db.is_file() {
        format!("БД: {}", db.display())
    } else {
        format!("БД создастся первым актом ({})", db.display())
    };
    let lease = if settings.gpu == "off" {
        "GPU-lease: off (CPU)".to_string()
    } else {
        let state = match probe_role(cfg, "chat", PROBE_TIMEOUT) {
            Probe::Llama(_) => "llm_host доступен — lease при акте, fallback CPU",
            Probe::Foreign => "порт chat занят чужим сервисом — акты на CPU",
            Probe::Down => "llm_host не отвечает — акты на CPU (fallback)",
        };
        format!(
            "GPU-lease: {} → {} ({state})",
            settings.gpu, settings.llm_host_url
        )
    };
    let msg = format!(
        "интерпретатор: {}; модели: {}; {db_note}; {lease}",
        python
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "не найден".to_string()),
        models.display()
    );
    let title = if missing.is_empty() {
        "анонимизация: sidecar, веса и БД готовы".to_string()
    } else {
        format!("анонимизация: нет {}", missing.join(", "))
    };
    let check = Check::new(
        "anonymize",
        if missing.is_empty() { "ok" } else { "warn" },
        title,
    )
    .msg(msg);
    if missing.is_empty() {
        check
    } else {
        check.fix(
            "Соберите venv и скачайте модели: installers\\build_anonymize_sidecar.ps1 \
             -Profile cpu|cuda; installers\\fetch_anonymize_models.ps1",
        )
    }
}
