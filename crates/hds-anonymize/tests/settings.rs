//! Настройки `anonymize.*` → аргументы воркера (§2.6): дефолты, notices,
//! абсолютные пути, профиль.

use hds_anonymize::settings::Settings;
use hds_core::config::Config;

fn cfg(yaml: &str) -> Config {
    serde_yaml::from_str(yaml).expect("тестовый конфиг")
}

#[test]
fn defaults_match_plan() {
    let s = Settings::from_config(&Config::Null);
    assert_eq!(s.output_dir, "data/anonymized");
    assert_eq!(s.db_path, "data/anonymize.db");
    assert_eq!(s.model, "knowledgator/gliner-pii-large-v1.0");
    assert_eq!(s.threshold, 0.3, "порог 0.3 — НЕ 0.5 (§2.6)");
    assert_eq!(s.max_input_chars, 1500);
    assert_eq!(s.chunk_overlap, 200);
    assert_eq!(s.timeout_sec, 300);
    assert!(s.natasha);
    assert_eq!(s.max_file_mb, 200);
    assert_eq!(s.gpu, "auto");
    assert_eq!(s.request_timeout_sec, 600);
    assert_eq!(s.idle_timeout_sec, 60);
    assert_eq!(s.keep_terms_file, None);
    assert_eq!(s.agent_images, "strip");
    assert!(s.notices.is_empty());
}

#[test]
fn keep_terms_file_and_agent_images_from_config() {
    let s = Settings::from_config(&cfg(
        "anonymize:\n  keep_terms_file: data/keep.yaml\n  agent:\n    images: keep\n",
    ));
    assert_eq!(s.keep_terms_file.as_deref(), Some("data/keep.yaml"));
    assert_eq!(s.agent_images, "keep");
    let root = std::env::temp_dir();
    let args = s.worker_args(&root);
    let index = args
        .iter()
        .position(|a| a == "--keep-terms")
        .expect("флаг --keep-terms должен уйти воркеру");
    assert!(
        args[index + 1].ends_with("keep.yaml"),
        "{}",
        args[index + 1]
    );

    // неизвестное значение agent.images — notice и безопасный strip
    let bad = Settings::from_config(&cfg("anonymize:\n  agent:\n    images: blur\n"));
    assert_eq!(bad.agent_images, "strip");
    assert!(bad.notices.iter().any(|n| n.contains("agent.images")));
}

#[test]
fn agent_images_flag_goes_to_worker() {
    let default = Settings::from_config(&Config::Null);
    let args = default.worker_args(&std::env::temp_dir());
    let index = args
        .iter()
        .position(|a| a == "--agent-images")
        .expect("флаг --agent-images должен уходить воркеру");
    assert_eq!(args[index + 1], "strip");
}

#[test]
fn worker_args_for_carries_device_and_gpu_limit() {
    let s = Settings::from_config(&Config::Null);
    let root = std::env::temp_dir();
    // CPU (P2-совместимость): без лимита
    let cpu = s.worker_args(&root);
    let val = |args: &[String], name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    assert_eq!(val(&cpu, "--device").as_deref(), Some("cpu"));
    assert_eq!(val(&cpu, "--gpu-mem-limit-mb"), None);
    // GPU (P3, lease): --device cuda + лимит ORT из lease
    let gpu = s.worker_args_for(&root, "cuda", 4096);
    assert_eq!(val(&gpu, "--device").as_deref(), Some("cuda"));
    assert_eq!(val(&gpu, "--gpu-mem-limit-mb").as_deref(), Some("4096"));
    // лимит 0 — флаг не ставится (размер аренды контролирует ORT)
    let no_limit = s.worker_args_for(&root, "cuda", 0);
    assert_eq!(val(&no_limit, "--gpu-mem-limit-mb"), None);
}

#[test]
fn gpu_settings_have_defaults() {
    let s = Settings::from_config(&Config::Null);
    assert_eq!(s.gpu, "auto");
    assert_eq!(s.llm_host_url, "http://127.0.0.1:8010");
    assert_eq!(s.gpu_reserve_mb, 2048);
    assert_eq!(s.lease_timeout_sec, 120);
}

#[test]
fn optional_hide_categories_default_open() {
    let s = Settings::from_config(&Config::Null);
    assert!(!s.hide_dates, "даты по умолчанию открыты");
    assert!(!s.hide_numbers, "числа по умолчанию открыты");
    assert!(!s.hide_software, "продукты по умолчанию открыты");
    assert!(!s.hide_departments, "подразделения по умолчанию открыты");
    // выключенные флаги не уходят воркеру вообще
    let args = s.worker_args(&std::env::temp_dir());
    assert!(!args.iter().any(|a| a.starts_with("--hide-")), "{args:?}");
}

#[test]
fn hide_flags_reach_worker_args() {
    let s = Settings::from_config(&cfg(
        "anonymize:\n  hide_dates: true\n  hide_numbers: true\n  hide_software: true\n  hide_departments: true\n",
    ));
    let args = s.worker_args(&std::env::temp_dir());
    let val = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    assert_eq!(val("--hide-dates").as_deref(), Some("1"));
    assert_eq!(val("--hide-numbers").as_deref(), Some("1"));
    assert_eq!(val("--hide-software").as_deref(), Some("1"));
    assert_eq!(val("--hide-departments").as_deref(), Some("1"));
}

#[test]
fn values_are_carried_to_worker_args() {
    let s = Settings::from_config(&cfg(
        "anonymize:\n  threshold: 0.35\n  natasha: false\n  timeout_sec: 120\n",
    ));
    let root = std::env::temp_dir();
    let args = s.worker_args(&root);
    let val = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    assert_eq!(val("--threshold").as_deref(), Some("0.35"));
    assert_eq!(val("--natasha").as_deref(), Some("0"));
    assert_eq!(val("--timeout").as_deref(), Some("120"));
    assert_eq!(val("--device").as_deref(), Some("cpu"), "P2: только CPU");
    // абсолютные пути уходят воркеру
    assert!(val("--db").unwrap().contains("anonymize.db"));
    assert!(val("--models-dir").unwrap().ends_with("anonymize"));
}

#[test]
fn bad_threshold_and_chars_become_notices() {
    let s = Settings::from_config(&cfg(
        "anonymize:\n  threshold: 1.5\n  max_input_chars: 10\n",
    ));
    assert_eq!(s.threshold, 0.3, "некорректный порог → дефолт");
    assert_eq!(s.max_input_chars, 1500);
    assert!(s.notices.len() >= 2, "{:?}", s.notices);
}

#[test]
fn relative_paths_resolve_against_root() {
    let s = Settings::from_config(&Config::Null);
    let root = Path::new("D:/proj");
    assert!(s.db_abs(root).starts_with(root));
    assert!(s.output_dir_abs(root).starts_with(root));
    let abs = s.db_abs(root);
    assert!(abs.ends_with("data/anonymize.db") || abs.ends_with("data\\anonymize.db"));
}

use std::path::Path;

#[test]
fn models_search_order_and_machine_fallback() {
    // Порядок кандидатов: машинный каталог установщика -> общий %APPDATA% -> <root>/models.
    let root = Path::new("D:/hds");
    let machine = PathBuf::from("C:/ProgramData/hermes-disk-search/models");
    let shared = PathBuf::from("C:/Users/u/AppData/Roaming/OpenResearchTools/models");
    let c = hds_anonymize::settings::models_candidates(
        root,
        Some(machine.clone()),
        Some(shared.clone()),
    );
    assert_eq!(c.len(), 3, "{c:?}");
    assert_eq!(c[0], machine.join("anonymize"));
    assert_eq!(c[1], shared.join("anonymize"));
    assert_eq!(c[2], root.join("models").join("anonymize"));

    // Явный HDS_MODELS_DIR сильнее всего и отдаётся даже пустым (как у установщика).
    let explicit = hds_anonymize::settings::models_dir_with(
        root,
        Some("E:/models"),
        Some(machine.clone()),
        Some(shared.clone()),
    );
    assert_eq!(explicit, PathBuf::from("E:/models").join("anonymize"));

    // Пустое значение переменной — как «не задана»: работает поиск по кандидатам.
    // (Машинные каталоги здесь не передаём: на рабочей машине модели могут быть
    //  уже скачаны установщиком, и тест стал бы машино-зависимым.)
    let blank = hds_anonymize::settings::models_dir_with(root, Some("   "), None, None);
    assert_eq!(blank, root.join("models").join("anonymize"));
}

#[test]
fn pick_models_dir_finds_first_non_empty_candidate() {
    let base = std::env::temp_dir().join(format!("hds-anon-models-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let empty = base.join("empty").join("anonymize");
    let filled = base.join("machine").join("anonymize");
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::create_dir_all(filled.join("hf-home")).unwrap();
    let root = base.join("root");

    let picked =
        hds_anonymize::settings::models_candidates(&root, Some(base.join("machine")), None);
    assert_eq!(
        hds_anonymize::settings::pick_models_dir(&picked),
        filled,
        "машинный каталог с весами должен победить <root>/models"
    );

    // Ни в одном кандидате моделей нет — возвращается последний (<root>/models/anonymize).
    let none = hds_anonymize::settings::models_candidates(&root, None, None);
    assert_eq!(
        hds_anonymize::settings::pick_models_dir(&none),
        root.join("models").join("anonymize")
    );
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gpu_key_accepts_zone_and_rejects_garbage() {
    let zone = Settings::from_config(&cfg("anonymize:\n  gpu: zone\n"));
    assert_eq!(zone.gpu, "zone");
    assert!(zone.zone_uses_gpu(), "zone — аренда и в долгоживущих путях");
    // `auto`/`off` — зона на CPU (прежнее поведение)
    assert!(!Settings::from_config(&Config::Null).zone_uses_gpu());
    assert!(!Settings::from_config(&cfg("anonymize:\n  gpu: off\n")).zone_uses_gpu());
    // мусор — notice и безопасный auto
    let bad = Settings::from_config(&cfg("anonymize:\n  gpu: turbo\n"));
    assert_eq!(bad.gpu, "auto");
    assert!(bad.notices.iter().any(|n| n.contains("anonymize.gpu")));
}

use std::path::PathBuf;
