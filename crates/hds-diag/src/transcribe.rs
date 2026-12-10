//! Проверки транскрибации: ffmpeg, движок, диаризация, модели, демон.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 10»: часть бывшего `diag.rs` —
//! `ffmpeg_exe`/`engine_dir`/`ffmpeg_verdict`, сводка и вердикты диаризации
//! (`DiarSummary`, `DiarBackend`, `NemotronCheck`), сводка моделей
//! (`TranscribeSummary`), легаси-пункт пути через `llm_host`, каталоги
//! автотранскрибации и демон. Поведение и тексты пунктов не менялись.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use hds_core::config::{self, dig, Config};
use hds_core::tools;
use serde_json::Value;

use hds_index::{pipeline, walk};

use super::{size_mb, Check};

/// Путь к CLI `ffmpeg`: `index.ffmpeg_cmd` → `PATH` → стандартные каталоги.
///
/// Реализация — `hds_core::tools::find_ffmpeg` (W0): тот же поиск использует
/// новый путь диаризации (`hds-diarize::decode` в `llm_host`), который не может
/// зависеть от `hds-index`. Поведение и порядок поиска не изменились.
pub fn ffmpeg_exe(cfg: &Config) -> Option<PathBuf> {
    tools::find_ffmpeg(cfg)
}

/// Каталог движка: `index.whisper_engine_dir` → `HDS_ENGINE_DIR` (machine env,
/// её ставит серверный установщик) → `%APPDATA%\OpenResearchTools\
/// TranscribeOffline\Engine`, если он существует.
pub fn engine_dir(cfg: &Config) -> Option<PathBuf> {
    if let Some(s) = dig(cfg, "index.whisper_engine_dir").and_then(|v| v.as_str()) {
        let p = PathBuf::from(s.trim());
        if !s.trim().is_empty() && p.is_dir() {
            return Some(p);
        }
    }
    if let Ok(env) = std::env::var("HDS_ENGINE_DIR") {
        let p = PathBuf::from(env.trim());
        if !env.trim().is_empty() && p.is_dir() {
            return Some(p);
        }
    }
    let base = directories::BaseDirs::new()?;
    let p = base
        .config_dir()
        .join("OpenResearchTools")
        .join("TranscribeOffline")
        .join("Engine");
    p.is_dir().then_some(p)
}

/// Вердикт по ffmpeg — **чистая** функция (тестируется без ФС).
///
/// В Rust-конвейере CLI `ffmpeg` не вызывается вовсе: медиа не индексируется, а
/// ASR идёт через `llm-host` (`/internal/transcribe`), где декодирование делает
/// движок своими библиотеками (`Engine\vendor\ffmpeg`). Поэтому при живом
/// движке отсутствие CLI — не предупреждение, а справка (инцидент 15.10.2026:
/// сервер показывал warn про ffmpeg, хотя транскрибация работает).
pub fn ffmpeg_verdict(cli: Option<&Path>, engine_ok: bool) -> Check {
    if let Some(p) = cli {
        return Check::new("ffmpeg", "ok", "ffmpeg найден").msg(p.display().to_string());
    }
    if engine_ok {
        return Check::new(
            "ffmpeg",
            "ok",
            "ffmpeg CLI не требуется: медиа декодирует движок",
        )
        .msg(
            "ASR идёт через llm-host (/internal/transcribe); движок несёт свои \
                 библиотеки декодирования (Engine\\vendor\\ffmpeg). CLI нужен только \
                 Python-путям (hds/extract_av.py) и спайкам.",
        );
    }
    Check::new(
        "ffmpeg",
        "warn",
        "ffmpeg не найден — видео без транскрипции",
    )
    .fix(
        "Установите Gyan.FFmpeg машинно (winget install --scope machine -e --id Gyan.FFmpeg) \
         или укажите index.ffmpeg_cmd.",
    )
}

/// Пункт 6: ffmpeg — путь из конфига / `PATH` / стандартных каталогов + наличие
/// движка (см. [`ffmpeg_verdict`]).
pub(super) fn check_ffmpeg(cfg: &Config) -> Check {
    ffmpeg_verdict(ffmpeg_exe(cfg).as_deref(), engine_dir(cfg).is_some())
}

/// Backend диаризации, который выберет `llm_host` (`diarization.backend` → авто).
///
/// W5: `hds check`/`hds whisper-check` показывают тот же выбор, что сделает хост
/// (`host::pick_diar_backend`/`resolved_diar_backend`), чтобы расхождение было
/// видно до первого задания.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiarBackend {
    /// Nemotron-3 (Sortformer v3, 8 спикеров) через `hds-diarize`.
    Nemotron3,
    /// Прежний путь движка (sortformer GGUF) — рабочий fallback.
    Sortformer,
    /// Диаризация выключена (как `diarization: false`).
    Off,
}

impl DiarBackend {
    /// Строка как в конфиге (`nemotron3|sortformer|off`).
    pub fn as_str(&self) -> &'static str {
        match self {
            DiarBackend::Nemotron3 => "nemotron3",
            DiarBackend::Sortformer => "sortformer",
            DiarBackend::Off => "off",
        }
    }
}

/// Что означает `device: auto` на этой платформе (`Diarizer::choose_device`).
pub(super) fn platform_diar_ep() -> &'static str {
    if cfg!(windows) {
        "directml"
    } else if cfg!(target_os = "macos") {
        "coreml"
    } else {
        "cpu"
    }
}

/// Результат проверки модели Nemotron-3 в [`DiarSummary`] (F5, ревью M2).
///
/// Раньше это был `Option<Result<(), String>>`: `None` путало «файла нет» и
/// «не проверяли», а `diarization_summary` хешировала 400 МБ **до** выбора
/// backend — то есть и при `backend: off`/`sortformer`, где модель не нужна.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NemotronCheck {
    /// Файла модели нет (ни явного, ни автопоиска).
    Missing,
    /// Backend не `nemotron3` — модель не проверяли (sha256 не считается).
    NotChecked,
    /// Размер и sha256 сошлись.
    Ok,
    /// Файл есть, но проверка не прошла (причина — размер/sha256/чтение).
    Failed(String),
}

impl NemotronCheck {
    /// Из результата `hds_diarize::verify_model`.
    fn from_result(r: std::result::Result<(), String>) -> NemotronCheck {
        match r {
            Ok(()) => NemotronCheck::Ok,
            Err(e) => NemotronCheck::Failed(e),
        }
    }

    /// Модель проверена фактически (sha256 считался): `Ok`/`Failed`.
    ///
    /// `Missing` (файла нет) и `NotChecked` (backend не nemotron3) — `false`.
    pub fn checked(&self) -> bool {
        matches!(self, NemotronCheck::Ok | NemotronCheck::Failed(_))
    }
}

/// Сводка диаризации для `hds check` и `hds whisper-check` (W5).
///
/// Собирается из конфига и файловой системы; модель проверяется
/// `hds_diarize::verify_model` (размер + sha256, результат кэшируется по
/// `(путь, размер, mtime)` — 400 МБ хешируются не чаще раза за процесс) и
/// **только** когда backend действительно `nemotron3` (F5).
#[derive(Debug, Clone)]
pub struct DiarSummary {
    /// `diarization.backend` как в конфиге (`None` — секции/ключа нет).
    pub configured: Option<String>,
    /// Backend по правилу хоста: конфиг → авто (решения владельца №10/№13).
    pub backend: DiarBackend,
    /// `diarization.nemotron3.device` (по умолчанию `auto`).
    pub device: String,
    /// Что означает `auto` на этой платформе.
    pub device_auto: &'static str,
    /// `diarization.nemotron3.chunk_min`.
    pub chunk_min: f64,
    /// Путь модели Nemotron-3 (явный из конфига или найденный автопоиском).
    pub nemotron_model: Option<PathBuf>,
    /// Проверка модели (см. [`NemotronCheck`]).
    pub nemotron: NemotronCheck,
    /// Sortformer-модель движка (нужна только legacy-ветке).
    pub sortformer_model: Option<PathBuf>,
    /// CLI `ffmpeg` найден: для nemotron3 **обязателен** (им декодируется WAV).
    pub ffmpeg: bool,
    /// Предупреждения разбора конфига (хост их пишет в лог, но не падает).
    pub warnings: Vec<String>,
}

impl DiarSummary {
    /// Модель Nemotron-3 есть и проходит размер+sha256.
    pub fn nemotron_ok(&self) -> bool {
        matches!(self.nemotron, NemotronCheck::Ok)
    }
}

/// Собрать сводку по конфигу (`diarization.*`, `auto_transcribe.diarization_model`).
pub fn diarization_summary(cfg: &Config) -> DiarSummary {
    let mut warnings: Vec<String> = Vec::new();
    let configured = dig(cfg, "diarization.backend")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    // Список строгий, как разбор backend-строки в `llama`-слое: неизвестное значение
    // не роняет хост — backend выбирается автоматически (предупреждение ниже).
    let parsed = match configured.as_deref() {
        None => None,
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "nemotron3" => Some(DiarBackend::Nemotron3),
            "sortformer" => Some(DiarBackend::Sortformer),
            "off" => Some(DiarBackend::Off),
            _ => {
                warnings.push(format!(
                    "diarization.backend '{raw}' неизвестен (ожидается nemotron3|sortformer|off) \
                     — хост выберет backend автоматически"
                ));
                None
            }
        },
    };

    let nemotron_model = hds_index::autotranscribe::nemotron_model_for(cfg);
    // F5 (M2): сначала выбираем backend, потом (и только если он nemotron3 или
    // режим «авто») проверяем модель. При `off`/`sortformer` 400 МБ не читаются.
    let mut auto_result: Option<std::result::Result<(), String>> = None;
    let auto = match nemotron_model.as_deref() {
        Some(p) if p.is_file() => {
            let r = hds_diarize::verify_model(p).map_err(|e| e.to_string());
            let ok = r.is_ok();
            auto_result = Some(r);
            if ok {
                DiarBackend::Nemotron3
            } else {
                DiarBackend::Sortformer
            }
        }
        _ => DiarBackend::Sortformer,
    };
    let backend = parsed.unwrap_or(auto);
    let verify_now = |p: &Path| {
        NemotronCheck::from_result(hds_diarize::verify_model(p).map_err(|e| e.to_string()))
    };
    let nemotron = if parsed.is_none() {
        // Авто-правило модель уже проверило (или её нет) — это и определило выбор.
        match (&nemotron_model, auto_result) {
            (None, _) => NemotronCheck::Missing,
            (Some(_), Some(r)) => NemotronCheck::from_result(r),
            (Some(_), None) => NemotronCheck::Missing,
        }
    } else {
        match backend {
            DiarBackend::Nemotron3 => match nemotron_model.as_deref() {
                None => NemotronCheck::Missing,
                Some(p) => verify_now(p),
            },
            // off/sortformer: модель Nemotron-3 не нужна — sha256 не считаем.
            _ => NemotronCheck::NotChecked,
        }
    };

    let device = dig(cfg, "diarization.nemotron3.device")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    match hds_diarize::Device::parse(&device) {
        None => warnings.push(format!(
            "diarization.nemotron3.device '{device}' неизвестен (auto|cpu|directml|coreml) — \
             хост возьмёт auto"
        )),
        Some(hds_diarize::Device::DirectMl) if !cfg!(windows) => warnings.push(
            "diarization.nemotron3.device 'directml' доступен только на Windows — \
             прогон упадёт на этом EP"
                .to_string(),
        ),
        Some(hds_diarize::Device::CoreMl) if !cfg!(target_os = "macos") => warnings.push(
            "diarization.nemotron3.device 'coreml' доступен только на macOS — \
             прогон упадёт на этом EP"
                .to_string(),
        ),
        _ => {}
    }
    let chunk_min = dig(cfg, "diarization.nemotron3.chunk_min")
        .and_then(|v| v.as_f64())
        .unwrap_or(10.0);
    if !(2.0..=30.0).contains(&chunk_min) {
        warnings.push(format!(
            "diarization.nemotron3.chunk_min {chunk_min} вне 2..=30 — хост оставит 10"
        ));
    }

    DiarSummary {
        configured,
        backend,
        device,
        device_auto: platform_diar_ep(),
        chunk_min,
        nemotron_model,
        nemotron,
        sortformer_model: hds_index::autotranscribe::diarization_model_for(cfg),
        ffmpeg: ffmpeg_exe(cfg).is_some(),
        warnings,
    }
}

/// Вердикт пункта `diarization` по готовой сводке (диск не трогает — поэтому
/// тестируется без 400-МБ модели).
///
/// Правила (`docs/archive/DIARIZATION_NEMOTRON_W4_HANDOFF.md` W5):
/// * `backend: off` — `ok` (диаризация выключена осознанно);
/// * `nemotron3` (явно или авто) без модели / с несошедшимся sha256 / без `ffmpeg` —
///   `fail`: задание упадёт, fallback в `speech` нет;
/// * секции нет и сработал legacy-fallback — `warn` с причиной;
/// * `sortformer` явно — прежнее поведение (`warn`, если модели нет).
pub fn diarization_check(s: &DiarSummary) -> Check {
    let notes = s.warnings.join("; ");
    let device = format!("EP {} (auto → {})", s.device, s.device_auto);
    let mut c = match s.backend {
        DiarBackend::Off => Check::new("diarization", "ok", "диаризация выключена (backend=off)"),
        DiarBackend::Sortformer => sortformer_legacy_check(s, &device),
        DiarBackend::Nemotron3 => nemotron3_check(s, &device),
    };
    if !notes.is_empty() {
        c.msg = if c.msg.is_empty() {
            notes
        } else {
            format!("{}; {notes}", c.msg)
        };
    }
    c
}

/// T5 + W5: пункт `diarization` — backend, модель (путь + sha256), EP, `ffmpeg`.
///
/// Без модели автотранскрибация с диаризацией падает: задание `mode: transcript`
/// требует модель и **не** деградирует в `speech` (`PLAN_AUTO_TRANSCRIBE` §0 п.6).
pub fn check_diarization(cfg: &Config) -> Check {
    diarization_check(&diarization_summary(cfg))
}

/// F2 (B2): что **клиент** автотранскрибации попросит у хоста телом
/// `/internal/transcribe`.
///
/// `requested` — [`hds_index::transcribe::TranscribeConfig::requested_backend`]:
/// `Some` только когда ключ `auto_transcribe.diarization_backend` задан явно.
/// `None` (ключа нет) → `None`: поле не отправляется, backend выберет хост по
/// `diarization.backend` → авто (решения №3/№10).
///
/// Зачем отдельный пункт: раньше клиент всегда посылал `nemotron3`, а `hds check`
/// и `--dry-run` показывали хостовый конфиг (`[ok] sortformer`/`off`), и задание
/// падало уже на хосте — диагностика расходилась с фактом.
pub fn requested_backend_check(cfg: &Config, requested: Option<&str>) -> Option<Check> {
    requested_backend_check_with(
        requested,
        hds_index::autotranscribe::nemotron_model_for(cfg).as_deref(),
        hds_index::autotranscribe::diarization_model_for(cfg).as_deref(),
    )
}

/// Та же проверка по заранее найденным моделям (файловую систему не трогает —
/// поэтому тестируется детерминированно, в т.ч. на машине с установленным
/// sortformer).
pub(super) fn requested_backend_check_with(
    requested: Option<&str>,
    nemotron: Option<&Path>,
    sortformer: Option<&Path>,
) -> Option<Check> {
    let raw = requested?.trim();
    if raw.is_empty() {
        return None;
    }
    let value = raw.to_ascii_lowercase();
    Some(match value.as_str() {
        "off" => Check::new(
            "transcribe_request",
            "ok",
            "конвейер автотранскрибации запросит: off (диаризация выключена в клиенте)",
        ),
        "nemotron3" => match nemotron {
            None => Check::new(
                "transcribe_request",
                "fail",
                "конвейер автотранскрибации запросит: nemotron3 — модель не найдена",
            )
            .msg(format!(
                "{} нет ни в одном каталоге моделей (HDS_MODELS_DIR → \
                 %ProgramData%\\hermes-disk-search\\models → %APPDATA%\\OpenResearchTools\\models); \
                 явный запрос сильнее конфига хоста — задание упадёт (fallback в speech нет)",
                hds_diarize::NEMOTRON_FILE
            ))
            .fix(
                "installers\\fetch_nemotron3_model.ps1, либо \
                 auto_transcribe.diarization_backend: sortformer (или убрать ключ — решит хост)",
            ),
            Some(p) => match hds_diarize::verify_model(p) {
                Ok(()) => Check::new(
                    "transcribe_request",
                    "ok",
                    format!(
                        "конвейер автотранскрибации запросит: nemotron3 ({:.0} МБ, sha256 ok)",
                        size_mb(p)
                    ),
                )
                .msg(format!("модель: {}", p.display())),
                Err(e) => Check::new(
                    "transcribe_request",
                    "fail",
                    format!(
                        "конвейер автотранскрибации запросит: nemotron3 — модель {} не прошла проверку",
                        p.display()
                    ),
                )
                .msg(e.to_string())
                .fix("Перекачайте модель: installers\\fetch_nemotron3_model.ps1 -Force"),
            },
        },
        "sortformer" => match sortformer {
            Some(p) => Check::new(
                "transcribe_request",
                "ok",
                format!(
                    "конвейер автотранскрибации запросит: sortformer (legacy), {:.0} МБ",
                    size_mb(p)
                ),
            )
            .msg(format!("модель: {}", p.display())),
            None => Check::new(
                "transcribe_request",
                "warn",
                "конвейер автотранскрибации запросит: sortformer — .gguf не найден",
            )
            .msg(
                "явный запрос sortformer сильнее конфига хоста: задание `mode: transcript` \
                 без модели отказывает (fallback в speech нет)",
            )
            .fix(
                "installers\\fetch_diarization_model.ps1 (или auto_transcribe.diarization_model), \
                 либо убрать ключ — решит хост",
            ),
        },
        other => Check::new(
            "transcribe_request",
            "warn",
            format!(
                "конвейер автотранскрибации запросит: '{other}' — неизвестный backend"
            ),
        )
        .msg(
            "ожидается nemotron3|sortformer|off; хост запишет предупреждение и выберет \
             backend по своему конфигу",
        ),
    })
}

/// F2: что клиент запросит телом (или `None`, если поля в теле нет).
///
/// Рядом с хостовой строкой это даёт `hds check` полную картину: конфиг хоста —
/// и фактический запрос конвейера.
pub fn requested_backend_of(cfg: &Config) -> Option<String> {
    hds_index::transcribe::TranscribeConfig::from_auto_transcribe(cfg)
        .requested_backend()
        .map(|s| s.to_string())
}

/// P1: сводка нового python-пути транскрибации (`transcribe.*`).
#[derive(Debug, Clone)]
pub struct TranscribeSummary {
    /// `transcribe.engine`: `python` | `legacy`.
    pub engine: String,
    /// `transcribe.profile`: `cuda|cpu|dml`.
    pub profile: String,
    /// Найденный интерпретатор воркера (`HDS_TRANSCRIBE_PYTHON` → venv профиля).
    pub python: Option<PathBuf>,
    /// Каталог артефактов (`transcript.json`/`diarization.json`).
    pub state_dir: PathBuf,
    /// Строка ASR для отчёта: `e2e_rnnt / torch / cuda / batch 8`.
    pub asr: String,
    /// `transcribe.asr.backend` (`torch|onnx`) — нужен, чтобы не требовать ONNX
    /// от CUDA-профиля (P5.6).
    pub asr_backend: String,
    /// Строка диаризации: модель, устройство, размер блока.
    pub diarization: String,
    /// P4: статус LLM-постобработки одной строкой (включена/выключена, модель, хост).
    pub llm: String,
    /// P4: счётчики патчей последнего `postprocess.llm` из `state_dir` (если есть).
    pub llm_stats: Option<String>,
    /// Заметки о маппинге старых ключей / неподдержанных режимах.
    pub notices: Vec<String>,
    /// P5.6: наличие моделей на диске (`GigaAM`, `wav2vec2`, `community-1`,
    /// `segmentation-3.0`, `ONNX`) — проверка без запуска воркера.
    pub models: Vec<(String, bool)>,
}

/// Каталог моделей без загрузки настроек воркера (P5.6).
pub(super) fn transcribe_models_root(settings: &hds_transcribe::Settings) -> PathBuf {
    if !settings.models_dir.as_os_str().is_empty() {
        return settings.models_dir.clone();
    }
    if let Ok(value) = std::env::var("HDS_MODELS_DIR") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    if cfg!(windows) {
        if let Some(pd) = std::env::var_os("ProgramData") {
            return PathBuf::from(pd).join("hermes-disk-search").join("models");
        }
    }
    PathBuf::from("models")
}

/// P5.6: есть ли в каталоге ONNX-граф варианта (`<variant>_encoder.onnx`,
/// `v3_<variant>_encoder.onnx`, `<variant>.onnx` или `encoder.onnx`).
pub(super) fn onnx_present(dir: &Path, variant: &str) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    let expected = [
        format!("{variant}_encoder.onnx"),
        format!("v3_{variant}_encoder.onnx"),
        "encoder.onnx".to_string(),
        format!("{variant}.onnx"),
        format!("v3_{variant}.onnx"),
    ];
    names.iter().any(|n| expected.contains(n))
}

/// P5.6: GigaAM-веса, HF-модели (align/diarization/segmentation) и ONNX.
pub(super) fn transcribe_models(settings: &hds_transcribe::Settings) -> Vec<(String, bool)> {
    let root = transcribe_models_root(settings);
    let variant = settings.asr.variant.as_str();
    let gigaam = [
        root.join("gigaam").join(format!("v3_{variant}.ckpt")),
        root.join("gigaam").join(format!("{variant}.ckpt")),
    ]
    .iter()
    .any(|p| p.is_file());
    let cached = |repo: &str| {
        let snapshots = root
            .join("hf-home")
            .join("hub")
            .join(format!("models--{}", repo.replace('/', "--")))
            .join("snapshots");
        fs::read_dir(&snapshots)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
    };
    let onnx = [
        root.join("gigaam-onnx").join(variant),
        root.join("gigaam-onnx").join(format!("{variant}_fp32")),
        root.join("onnx").join(variant),
        root.join("onnx").join(format!("{variant}_fp32")),
    ]
    .iter()
    .any(|dir| onnx_present(dir, variant));
    vec![
        ("GigaAM".to_string(), gigaam),
        ("wav2vec2-ru".to_string(), cached(&settings.align.model)),
        (
            "community-1".to_string(),
            cached(&settings.diarization.model),
        ),
        (
            "segmentation-3.0".to_string(),
            cached("pyannote/segmentation-3.0"),
        ),
        ("ONNX".to_string(), onnx),
    ]
}

/// P4: статус LLM-постобработки для `hds check` (без запуска воркера).
///
/// `llm.enabled` по умолчанию `false` — это норма, поэтому строка честная, а не
/// «ошибка»: при выключенной LLM замены делает только глоссарий.
pub(super) fn llm_line(settings: &hds_transcribe::Settings) -> String {
    let llm = &settings.llm;
    if !llm.enabled {
        return "выключена (только глоссарий)".to_string();
    }
    format!(
        "включена: model={}, host={}, ≤{} правок/1000 слов, timeout {:.0} с",
        llm.model, llm.base_url, llm.max_edits_per_1000, llm.timeout_sec
    )
}

/// P4: сводка патчей последнего транскрипта (`transcript.json.postprocess.llm`).
///
/// Читаем самый свежий `*.transcript.json` в `state_dir`: это дешёвая
/// диагностика «что реально сделала LLM», без запуска воркера и моделей.
/// `None` — журнала нет или LLM в нём не включали.
pub(super) fn latest_llm_stats(state_dir: &Path) -> Option<String> {
    let mut rows: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(state_dir).ok()?.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !name.ends_with(".transcript.json") {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(UNIX_EPOCH);
        rows.push((modified, path));
    }
    rows.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, path) in rows {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(llm) = data.get("postprocess").and_then(|p| p.get("llm")) else {
            continue;
        };
        if llm.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let count = |key: &str| llm.get(key).and_then(|v| v.as_u64()).unwrap_or(0);
        let latency = llm
            .get("latency_ms")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        return Some(format!(
            "патчи LLM: предложено {}, принято {}, отклонено {}, review {}, {:.0} мс",
            count("proposed"),
            count("applied"),
            count("rejected"),
            count("needs_review"),
            latency
        ));
    }
    None
}

/// Собрать сводку `transcribe.*` (не запускает воркер и не грузит модели).
pub fn transcribe_summary(cfg: &Config) -> TranscribeSummary {
    let settings = hds_transcribe::Settings::from_config(cfg);
    let root = hds_core::config::project_root();
    let python = settings.python(&root);
    let asr = format!(
        "{} / {} / {} / batch {}",
        settings.asr.variant, settings.asr.backend, settings.asr.device, settings.asr.batch_size
    );
    let diarization = format!(
        "{} / {} / блоки {:.0} мин{}",
        settings.diarization.model,
        settings.diarization.device,
        settings.diarization.block_minutes,
        if settings.diarization.enabled {
            ""
        } else {
            " (выключена)"
        }
    );
    let models = transcribe_models(&settings);
    TranscribeSummary {
        engine: settings.engine.clone(),
        profile: settings.profile.clone(),
        python,
        state_dir: settings.state_dir.clone(),
        llm_stats: latest_llm_stats(&settings.state_dir),
        llm: llm_line(&settings),
        asr,
        asr_backend: settings.asr.backend.clone(),
        diarization,
        notices: settings.notices.clone(),
        models,
    }
}

/// Пункт для legacy-ветки (sortformer GGUF): регресс не ломаем.
pub(super) fn sortformer_legacy_check(s: &DiarSummary, device: &str) -> Check {
    let legacy = match s.sortformer_model.as_deref() {
        Some(p) => format!("модель: {} ({:.0} МБ)", p.display(), size_mb(p)),
        None => "sortformer-модель не найдена".to_string(),
    };
    let explicit = s
        .configured
        .as_deref()
        .map(|v| v.trim().eq_ignore_ascii_case("sortformer"))
        .unwrap_or(false);
    if explicit {
        return match s.sortformer_model.as_deref() {
            Some(p) => Check::new(
                "diarization",
                "ok",
                format!(
                    "диаризация: sortformer (legacy), {device} — {} ({:.0} МБ)",
                    p.display(),
                    size_mb(p)
                ),
            )
            .msg(format!("{legacy}; {device}")),
            None => Check::new(
                "diarization",
                "warn",
                "модель диаризации (sortformer) не найдена",
            )
            .msg(
                "`hds transcribe-watch` будет падать: задание `mode: transcript` без \
                         модели отказывает (fallback в speech нет)",
            )
            .fix(
                "installers\\fetch_diarization_model.ps1 \
                         (или auto_transcribe.diarization_model)",
            ),
        };
    }
    // Авто: секции нет (или backend неизвестен) и Nemotron-3 недоступен.
    let reason = match (&s.nemotron_model, &s.nemotron) {
        (Some(p), NemotronCheck::Failed(e)) => {
            format!("модель Nemotron-3 {} не прошла проверку: {e}", p.display())
        }
        (Some(p), NemotronCheck::Ok) => format!(
            "модель Nemotron-3 {} в порядке, но backend задан как sortformer",
            p.display()
        ),
        _ => "модель Nemotron-3 не найдена".to_string(),
    };
    Check::new(
        "diarization",
        "warn",
        "диаризация: sortformer (legacy) — сработал автоподбор backend",
    )
    .msg(format!("{reason}; {legacy}; {device}"))
    .fix(
        "W5: `diarization.backend: nemotron3` + installers\\fetch_nemotron3_model.ps1 \
         (8 спикеров вместо 4); sortformer остаётся fallback.",
    )
}

/// Пункт для Nemotron-3: модель обязательна (жёсткий отказ задания) + `ffmpeg`.
pub(super) fn nemotron3_check(s: &DiarSummary, device: &str) -> Check {
    let Some(path) = s.nemotron_model.as_deref() else {
        return Check::new(
            "diarization",
            "fail",
            "диаризация: модель Nemotron-3 не найдена",
        )
        .msg(format!(
            "backend=nemotron3 ищет {} в каталогах моделей (HDS_MODELS_DIR → \
             %ProgramData%\\hermes-disk-search\\models → %APPDATA%\\OpenResearchTools\\models); \
             задание упадёт, fallback в speech нет",
            hds_diarize::NEMOTRON_FILE
        ))
        .fix("installers\\fetch_nemotron3_model.ps1 (или diarization.nemotron3.model)");
    };
    if let NemotronCheck::Failed(e) = &s.nemotron {
        return Check::new(
            "diarization",
            "fail",
            "диаризация: модель Nemotron-3 не прошла проверку",
        )
        .msg(format!(
            "{e}; ожидалось {} байт, sha256 {}",
            hds_diarize::NEMOTRON_SIZE,
            hds_diarize::NEMOTRON_SHA256
        ))
        .fix("Перекачайте модель: installers\\fetch_nemotron3_model.ps1 -Force");
    }
    // F5: backend nemotron3, но модель не проверяли — «sha256 ok» писать нельзя.
    if !s.nemotron_ok() {
        return Check::new(
            "diarization",
            "warn",
            "диаризация: модель Nemotron-3 не проверялась",
        )
        .msg(format!(
            "{} найдена, но sha256 не считался; хост проверит её при первом задании.",
            path.display()
        ))
        .fix("Запустите `hds check` ещё раз или `installers\\fetch_nemotron3_model.ps1 -Force`");
    }
    let source = match s.configured.as_deref() {
        Some(v) if v.trim().eq_ignore_ascii_case("nemotron3") => "конфиг".to_string(),
        Some(v) => format!("авто, diarization.backend '{v}'"),
        None => "авто: секции diarization нет".to_string(),
    };
    // `hds check` печатает у `ok` только заголовок — путь/sha256/EP/ffmpeg должны
    // быть видны сразу (полные данные остаются и в `msg` для `/api/diagnostics`).
    let flag = if s.ffmpeg {
        "ffmpeg найден"
    } else {
        "ffmpeg НЕ найден"
    };
    let title = format!(
        "диаризация: nemotron3 (Sortformer v3), {device} — {} ({:.0} МБ, sha256 ok), {flag}",
        path.display(),
        size_mb(path)
    );
    let msg = format!(
        "модель: {} ({:.0} МБ, sha256 ok); backend: {source}; {device}; chunk_min {}",
        path.display(),
        size_mb(path),
        s.chunk_min
    );
    if s.ffmpeg {
        return Check::new("diarization", "ok", title).msg(msg);
    }
    Check::new("diarization", "fail", title)
        .msg(format!(
            "{msg}; ffmpeg не найден — WAV для диаризации декодировать нечем"
        ))
        .fix(
            "Установите Gyan.FFmpeg машинно (winget install --scope machine -e --id Gyan.FFmpeg) \
             или укажите index.ffmpeg_cmd.",
        )
}

/// R2.4 (PLAN_TRANSCRIBE_SERVICE): пункт `auto-transcribe-dirs` — каталоги `inbox_dir`/`out_dir`
/// абсолютные, существуют, различны, не вложены друг в друга и **исключены** из индексации
/// (неявно через `auto_transcribe.*` или явно в `index.exclude_paths`).
pub fn check_auto_transcribe_dirs(cfg: &Config) -> Check {
    let enabled = dig(cfg, "auto_transcribe.enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let inbox = dig(cfg, "auto_transcribe.inbox_dir")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let out = dig(cfg, "auto_transcribe.out_dir")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !enabled && inbox.is_empty() && out.is_empty() {
        return Check::new(
            "auto-transcribe-dirs",
            "ok",
            "автотранскрибация не настроена",
        );
    }
    let mut problems: Vec<String> = Vec::new();
    if inbox.is_empty() {
        problems.push("не задан `auto_transcribe.inbox_dir`".into());
    }
    if out.is_empty() {
        problems.push("не задан `auto_transcribe.out_dir`".into());
    }
    for (name, path) in [("inbox_dir", &inbox), ("out_dir", &out)] {
        if path.is_empty() {
            continue;
        }
        let p = Path::new(path);
        if !p.is_absolute() {
            problems.push(format!("{name} не абсолютный: {path}"));
        } else if !p.is_dir() {
            problems.push(format!("{name} не существует: {path}"));
        }
    }
    if !inbox.is_empty() && !out.is_empty() {
        if inbox == out {
            problems.push("inbox_dir и out_dir совпадают".into());
        } else {
            let ni = walk::normalize_path(&inbox);
            let no = walk::normalize_path(&out);
            if ni.starts_with(&format!("{no}/")) || no.starts_with(&format!("{ni}/")) {
                problems.push("inbox_dir и out_dir вложены друг в друга".into());
            }
        }
    }
    // обе папки исключены из индексации (неявные/явные excludes)
    let (excl, _) = pipeline::index_filter(cfg);
    for (name, path) in [("inbox_dir", &inbox), ("out_dir", &out)] {
        if !path.is_empty()
            && !excl.matches_prefix(Path::new(path))
            && !excl.excludes_path(Path::new(path))
        {
            problems.push(format!("{name} не исключён из индексации ({path})"));
        }
    }
    if problems.is_empty() {
        Check::new(
            "auto-transcribe-dirs",
            "ok",
            "каталоги автотранскрибации корректны и исключены",
        )
        .msg("Транскрипты ищутся только после переноса из `out_dir` в индексируемую папку.")
    } else {
        Check::new("auto-transcribe-dirs", "warn", "каталоги автотранскрибации")
            .msg(problems.join("; "))
            .fix(
                "задайте абсолютные, разные, не вложенные `auto_transcribe.inbox_dir`/`out_dir`; \
                 они неявно исключаются из индексации",
            )
    }
}

/// R3.11 (PLAN_TRANSCRIBE_SERVICE): единственный демон автотранскрибации. `transcribe.lock`
/// с живым PID — норма; залипший файл без процесса — предупреждение (мусор/попытка второго демона).
pub fn check_transcribe_daemon() -> Check {
    let lock = config::project_root().join("transcribe.lock");
    if !lock.exists() {
        return Check::new("transcribe-daemon", "ok", "демон transcribe не запущен");
    }
    let pid = std::fs::read_to_string(&lock)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok());
    match pid {
        Some(p) if hds_index::watch::pid_alive(p) => {
            Check::new("transcribe-daemon", "ok", "демон transcribe запущен (один)")
                .msg(format!("PID {p} жив (transcribe.lock)"))
        }
        _ => Check::new("transcribe-daemon", "warn", "залипший transcribe.lock")
            .msg("файл transcribe.lock без живого процесса")
            .fix("если служба/задача transcribe не запущена — удалите transcribe.lock"),
    }
}

/// P1: `transcribe.engine` — python (sidecar) или legacy (llm_host).
///
/// Для python проверяем наличие интерпретатора воркера (env → venv профиля →
/// sidecar/python → `.venv`): без него задания падают ещё до модели.
pub(super) fn check_transcribe(cfg: &Config) -> Check {
    let s = transcribe_summary(cfg);
    if s.engine != "python" {
        return Check::new(
            "transcribe",
            "ok",
            format!("транскрибация: legacy, профиль {}", s.profile),
        )
        .msg(format!("ASR: {}; диаризация: {}", s.asr, s.diarization));
    }
    let title = format!("транскрибация: python, профиль {}", s.profile);
    let models_line = s
        .models
        .iter()
        .map(|(name, ok)| format!("{name}: {}", if *ok { "есть" } else { "нет" }))
        .collect::<Vec<_>>()
        .join(", ");
    match &s.python {
        Some(python) => {
            // ONNX нужен только onnx-бэкенду (dml/cpu); CUDA работает на torch.
            let missing: Vec<&str> = s
                .models
                .iter()
                .filter(|(name, ok)| !*ok && (name.as_str() != "ONNX" || s.asr_backend == "onnx"))
                .map(|(name, _)| name.as_str())
                .collect();
            let check = Check::new(
                "transcribe",
                if missing.is_empty() { "ok" } else { "warn" },
                title,
            )
            .msg(format!(
                "интерпретатор: {}; ASR: {}; диаризация: {}; модели: {}",
                python.display(),
                s.asr,
                s.diarization,
                models_line
            ));
            if missing.is_empty() {
                check
            } else {
                check.fix(format!(
                    "нет моделей ({}): powershell -File installers\\fetch_transcribe_models.ps1 \
                     -ModelsDir <каталог моделей>{}",
                    missing.join(", "),
                    if missing.contains(&"ONNX") {
                        " и installers\\export_gigaam_onnx.ps1"
                    } else {
                        ""
                    }
                ))
            }
        }
        None => Check::new("transcribe", "fail", title)
            .msg(
                "интерпретатор воркера не найден (HDS_TRANSCRIBE_PYTHON / sidecar/venv-transcribe)",
            )
            .fix(
                "Соберите venv профиля (sidecar\\hds_transcribe\\requirements*.lock) \
                 или задайте HDS_TRANSCRIBE_PYTHON.",
            ),
    }
}

/// P4: отдельный пункт `hds check` про LLM-постобработку.
///
/// `cmd_check` печатает `msg` только у `warn/fail`, поэтому статус, модель, хост
/// и счётчики последнего прогона собраны **в заголовке** — иначе при `ok`
/// (LLM выключена штатно или включена и работает) пользователь их не увидит.
pub(super) fn check_transcribe_llm(cfg: &Config) -> Check {
    let s = transcribe_summary(cfg);
    let mut title = format!("LLM-постобработка: {}", s.llm);
    if let Some(stats) = &s.llm_stats {
        title.push_str("; ");
        title.push_str(stats);
    }
    Check::new("transcribe-llm", "ok", title)
}
