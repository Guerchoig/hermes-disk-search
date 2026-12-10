//! Задача «Транскрибация» (`PLAN_AUTO_TRANSCRIBE.md` §8): список файлов `out_dir`,
//! чтение превью, детект меток спикеров, **подстановка имён** на месте (+`.bak`) и
//! управление демоном `hds transcribe-watch`.
//!
//! Перенесено из `hds-ui/src/transcribe.rs` (`ARCHITECTURE_REFACTOR_PLAN.md` §4.2,
//! `docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md`): это use case-ы прикладного слоя,
//! поэтому они живут в `hds-app`, а интерфейс (`hds-ui`) держит тонкий фасад и
//! занимается только транспортом. Поведение и тексты ответов сохранены дословно.
//!
//! Правила из плана:
//! * **имя файла разрешается строго внутри `out_dir`** (§8.3): запрещены `..`,
//!   абсолютные пути, разделители каталогов, `:`/устройства; финальная проверка —
//!   через `canonicalize` (уход по репарс-точкам тоже исключается);
//! * метки спикеров распознаёт **общий рукописный сканер** [`crate::domain::detect_speaker_slots`]
//!   (§5.4 — без `regex`), поэтому UI и демон видят одни и те же токены;
//! * подстановка **частичная**: пустое имя или совпадающее с меткой — пропускается;
//! * запись **атомарная** (temp + `replace_file`), перед ней — копия `.bak`
//!   (одна, перезаписываемая);
//! * sidecar `<stem>.speakers.json` обновляется (`{placeholder: name}`), поэтому
//!   повторное открытие окна подставляет уже сохранённые имена (§8.3).
//!
//! Изменяется **только строка-заголовок реплики** (`### SPEAKER_NN [ … ]`) — упоминания
//! метки в тексте не трогаем (то же решение, что у сканера).
//!
//! Шаг 6 плана (продолжение): секции `auto_transcribe.*` читаются **не** через
//! `dig`, а из типизированного вида [`AutoTranscribeConfig`] (он же разбирает ключи
//! для демона — `hds-index::autotranscribe`), причём **один раз на операцию**:
//! сборка вида резолвит пути моделей (файловый ввод-вывод), поэтому в цикле по
//! файлам `out_dir` её повторять нельзя.

use std::path::{Path, PathBuf};

use crate::domain::{
    append_queue, detect_speaker_slots, job_for, AutoTranscribeConfig, FileMeta,
    DEFAULT_OUT_FORMAT, DEFAULT_UNASSIGNED_LABEL,
};
use crate::process::{hds_exe, spawn_detached, wait_file};
use crate::service_control::{control_reply, wait_stopped, RESTART_STOP_TIMEOUT};
use hds_core::config::{load, profile, project_root, replace_file, Config};
use serde_json::{json, Value};

/// Предел чтения файла в превью (защита от гигантских выходов).
const MAX_PREVIEW_BYTES: u64 = 8 << 20;

/// Разобранные настройки автотранскрибации — **одна** сборка на операцию.
///
/// Источник — [`AutoTranscribeConfig`] (транзитивно `hds_transcribe::Settings`):
/// те же ключи, что у демона, поэтому UI и служба не расходятся. Нормализация
/// значений — прежняя (`dig`-эпохи): формат без ведущей точки, пустое → дефолт.
struct Cfg {
    /// `auto_transcribe.out_dir` (абсолютный путь; `None` — ключа нет).
    out_dir: Option<PathBuf>,
    /// Каталог сервисных файлов (`auto_transcribe.state_dir`, абсолютный).
    state_dir: PathBuf,
    /// `auto_transcribe.out_format` без ведущей точки (дефолт `md`).
    out_format: String,
    /// Метка неприсвоенной реплики (`auto_transcribe.unassigned_label`).
    unassigned_label: String,
    /// Полный типизированный вид (нужен `apply`: `inbox_dir`, `queue_file`,
    /// `poll_seconds`).
    at: AutoTranscribeConfig,
}

impl Cfg {
    /// Собрать из конфига (недостающее — дефолты, как у демона).
    fn of(cfg: &Config) -> Self {
        let at = AutoTranscribeConfig::from_config(cfg);
        let out_format = {
            let s = at.transcribe.out_format.trim().trim_start_matches('.');
            if s.is_empty() {
                DEFAULT_OUT_FORMAT.to_string()
            } else {
                s.to_string()
            }
        };
        let unassigned_label = {
            let s = at.transcribe.unassigned_label.trim();
            if s.is_empty() {
                DEFAULT_UNASSIGNED_LABEL.to_string()
            } else {
                s.to_string()
            }
        };
        Cfg {
            out_dir: at.out_dir.clone(),
            state_dir: at.state_dir.clone(),
            out_format,
            unassigned_label,
            at,
        }
    }
}

/// Проверка «имени» из UI: это **имя файла**, а не путь (§8.3, path-safety).
///
/// Отклоняем: пустое, с разделителями, с `..`, с `:`/устройствами, начинающееся с
/// `/` или `\` (абсолютное/UNC) и содержащее управляющие символы.
pub fn is_safe_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 {
        return false;
    }
    if name == "." || name == ".." || name.contains("..") {
        return false;
    }
    if name.contains('/') || name.contains('\\') || name.contains(':') {
        return false;
    }
    if name.starts_with('~') {
        return false;
    }
    if name.chars().any(|c| (c as u32) < 0x20) {
        return false;
    }
    true
}

/// Разрешить имя в путь внутри `out_dir` (и убедиться, что файл там и лежит).
///
/// Двойная защита: лексическая (имя не содержит пути) + фактическая
/// (`canonicalize` обеих сторон и проверка префикса — симлинки/джанкшены не уведут).
pub fn resolve_out_file(cfg: &Config, name: &str) -> Result<PathBuf, String> {
    resolve_out_file_in(&Cfg::of(cfg), name)
}

/// [`resolve_out_file`] по уже разобранным настройкам (без повторной сборки вида).
fn resolve_out_file_in(c: &Cfg, name: &str) -> Result<PathBuf, String> {
    if !is_safe_name(name) {
        return Err("недопустимое имя файла".to_string());
    }
    let dir = c
        .out_dir
        .clone()
        .ok_or_else(|| "не задан auto_transcribe.out_dir".to_string())?;
    let cand = dir.join(name);
    if !cand.is_file() {
        return Err(format!("файл не найден в out_dir: {name}"));
    }
    let dir_real = std::fs::canonicalize(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let cand_real = std::fs::canonicalize(&cand).map_err(|e| format!("{}: {e}", cand.display()))?;
    if !cand_real.starts_with(&dir_real) {
        return Err("путь вне out_dir".to_string());
    }
    Ok(cand)
}

/// Снять ведущий BOM (U+FEFF), если он есть: файл `.md` мог быть сохранён
/// редактором Windows (Блокнот) с BOM — тогда первая строка `### SPEAKER_00 …`
/// не распознавалась бы (метка ищется от начала строки). Запись после правки
/// идёт уже без BOM — это и есть нормализация.
fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Имя sidecar по стему выхода (`клип.md` → `клип.speakers.json`).
fn sidecar_name(file: &Path) -> String {
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    format!("{stem}.speakers.json")
}

/// Путь sidecar для **чтения**: в каталоге сервисных файлов, а если его там ещё
/// нет — рядом с выходом (совместимость с прогонами до переноса сервисных файлов).
pub fn sidecar_of(cfg: &Config, file: &Path) -> PathBuf {
    sidecar_of_in(&Cfg::of(cfg), file)
}

/// [`sidecar_of`] по уже разобранным настройкам (без повторной сборки вида).
fn sidecar_of_in(c: &Cfg, file: &Path) -> PathBuf {
    let name = sidecar_name(file);
    let svc = c.state_dir.join(&name);
    if svc.exists() {
        return svc;
    }
    file.with_file_name(name)
}

/// Прочитать карту спикеров из sidecar (`{}` — если нет/битый).
fn read_sidecar_in(c: &Cfg, file: &Path) -> Value {
    std::fs::read_to_string(sidecar_of_in(c, file))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or_else(|| json!({}))
}

/// Присвоены ли имена (в карте sidecar есть хотя бы одно непустое значение).
fn is_renamed(sidecar: &Value) -> bool {
    sidecar
        .get("speakers")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.values()
                .any(|v| v.as_str().map(|s| !s.trim().is_empty()).unwrap_or(false))
        })
        .unwrap_or(false)
}

/// Метки спикеров файла: сканируем **текст** (он авторитетнее — в `speaker_spans`
/// движка записи `UNASSIGNED` может не быть, спайк T0.1 §3); sidecar — фолбэк.
fn speakers_of_file(file: &Path, sidecar: &Value) -> Vec<String> {
    if let Ok(md) = std::fs::metadata(file) {
        if md.len() <= MAX_PREVIEW_BYTES {
            if let Ok(text) = std::fs::read_to_string(file) {
                return detect_speaker_slots(strip_bom(&text));
            }
        }
    }
    sidecar
        .get("speakers")
        .and_then(|v| v.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// `GET /api/transcribe/list`: файлы `out_dir` (выходы; sidecar/`.orig`/`.bak` скрыты).
pub fn list_json() -> Value {
    let cfg = load().unwrap_or(Config::Null);
    // Один разбор конфига на всю операцию: вид резолвит пути моделей (файловый
    // ввод-вывод), в цикле по файлам его повторять нельзя.
    let c = Cfg::of(&cfg);
    let Some(dir) = c.out_dir.clone() else {
        return json!({ "dir": Value::Null, "files": [],
            "error": "не задан auto_transcribe.out_dir (см. config.yaml)" });
    };
    if !dir.is_dir() {
        return json!({ "dir": dir.display().to_string(), "files": [],
            "error": "каталог out_dir не найден (создастся при первом задании)" });
    }
    let fmt = c.out_format.clone();
    let mut files: Vec<Value> = Vec::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // выходы — только `<stem>.<fmt>`; `.orig.<fmt>`, sidecar и `.bak` не показываем
        if name.contains(".orig.") || name.ends_with(".bak") {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != fmt {
            continue;
        }
        let md = e.metadata().ok();
        let size = md.as_ref().map(|m| m.len()).unwrap_or(0);
        let mtime = md
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let sidecar = read_sidecar_in(&c, &p);
        let speakers = speakers_of_file(&p, &sidecar);
        files.push(json!({
            "name": name,
            "size": size,
            "mtime": mtime,
            "speakers": speakers,
            "renamed": is_renamed(&sidecar),
        }));
    }
    // свежие сверху
    files.sort_by(|a, b| {
        b["mtime"]
            .as_f64()
            .partial_cmp(&a["mtime"].as_f64())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    json!({
        "dir": dir.display().to_string(),
        "format": fmt,
        "unassigned_label": c.unassigned_label.clone(),
        "files": files,
    })
}

/// `GET /api/transcribe/file?name=…`: текст выхода + метки спикеров + уже
/// сохранённые имена из sidecar (окно открывается с прошлыми значениями).
pub fn file_json(name: &str) -> Value {
    let cfg = load().unwrap_or(Config::Null);
    let c = Cfg::of(&cfg);
    let path = match resolve_out_file_in(&c, name) {
        Ok(p) => p,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let meta = std::fs::metadata(&path).ok();
    if meta
        .as_ref()
        .map(|m| m.len() > MAX_PREVIEW_BYTES)
        .unwrap_or(false)
    {
        return json!({ "ok": false, "error": "файл слишком большой для превью" });
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => strip_bom(&t).to_string(),
        Err(e) => return json!({ "ok": false, "error": format!("чтение: {e}") }),
    };
    let sidecar = read_sidecar_in(&c, &path);
    // Список для окна имён = найденные в тексте метки + сохранённые в sidecar:
    // после подстановки имён меток в тексте уже нет, и без sidecar окно «теряло» бы
    // строки (повторное открытие должно показывать уже присвоенные имена, §8.3).
    let mut speakers = detect_speaker_slots(&text);
    if let Some(m) = sidecar.get("speakers").and_then(|v| v.as_object()) {
        for k in m.keys() {
            if !speakers.iter().any(|s| s == k) {
                speakers.push(k.clone());
            }
        }
    }
    json!({
        "ok": true,
        "name": name,
        "path": path.display().to_string(),
        "text": text,
        "speakers": speakers,
        "saved": sidecar.get("speakers").cloned().unwrap_or_else(|| json!({})),
        "renamed": is_renamed(&sidecar),
        "unassigned_label": c.unassigned_label.clone(),
    })
}

/// Подставить имена в **заголовки реплик** (`### SPEAKER_NN [ … ]`).
///
/// Рукописно, без `regex`: идём по строкам, у строки-заголовка берём первый токен
/// (до пробела) и, если он есть в карте, заменяем его. Упоминания метки в тексте
/// реплики не трогаем — как и сканер. Возвращает `(текст, число замен)`.
pub fn replace_speaker_labels(text: &str, map: &[(String, String)]) -> (String, usize) {
    let text = strip_bom(text);
    let mut out = String::with_capacity(text.len());
    let mut replaced = 0usize;
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let indent = line.len() - line.trim_start().len();
        let rest = &line[indent..];
        let Some(after_hash) = rest.strip_prefix("###") else {
            out.push_str(line);
            continue;
        };
        let after_ws = after_hash.trim_start();
        let ws = after_hash.len() - after_ws.len();
        let token_len = after_ws.find(char::is_whitespace).unwrap_or(after_ws.len());
        let token = &after_ws[..token_len];
        match map
            .iter()
            .find(|(k, v)| k == token && !v.trim().is_empty() && v != token)
        {
            Some((_, name)) => {
                let token_start = indent + 3 + ws;
                out.push_str(&line[..token_start]);
                out.push_str(name);
                out.push_str(&line[token_start + token_len..]);
                replaced += 1;
            }
            None => out.push_str(line),
        }
    }
    (out, replaced)
}

/// Атомарная запись текста: временный файл рядом + `replace_file` (ретраи на Windows).
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("dat");
    let tmp = path.with_extension(format!("{ext}.tmp"));
    std::fs::write(&tmp, text).map_err(|e| format!("запись {}: {e}", tmp.display()))?;
    replace_file(&tmp, path).map_err(|e| e.message())
}

/// Обновить sidecar: мержим переданные имена в существующую карту (§8.3).
/// Пишем в каталог сервисных файлов (`state_dir`), рядом с выходом не сорим.
fn update_sidecar(
    c: &Cfg,
    path: &Path,
    name: &str,
    map: &[(String, String)],
) -> Result<(), String> {
    let side = read_sidecar_in(c, path);
    let mut obj = side
        .get("speakers")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    for (k, v) in map {
        obj.insert(k.clone(), json!(v));
    }
    let out = json!({
        "speakers": Value::Object(obj),
        "unassigned_label": c.unassigned_label.clone(),
        "source": side.get("source").cloned().unwrap_or(Value::Null),
        "out": path.display().to_string(),
        "file": name,
    });
    let text = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    let side_path = c.state_dir.join(sidecar_name(path));
    if let Some(dir) = side_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    write_atomic(&side_path, &text)
}

/// Пары замен «что ищем → на что меняем» для подстановки имён (§8.3).
///
/// * `saved` — карта sidecar (`{speakers:{placeholder:name}}`) — что уже подставлено;
/// * `names` — запрос из UI (`{placeholder: name}`).
///
/// Источник замены — **прошлое имя**, если оно уже подставлялось, иначе метка:
/// вторая правка («Иван» → «Пётр») должна найти в тексте «Иван», а не `SPEAKER_00`
/// (метки там уже нет). Пустые имена и пары «не изменилось» отбрасываются — это и
/// есть частичная подстановка («подставляются только заполненные»).
pub fn rename_pairs(saved: &Value, names: &Value) -> Vec<(String, String)> {
    let prev_of = |placeholder: &str| {
        saved
            .get("speakers")
            .and_then(|v| v.get(placeholder))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    names
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.trim().to_string())))
                .filter(|(k, v)| !v.is_empty() && v != k)
                .map(|(k, v)| {
                    let prev = prev_of(&k);
                    let from = if prev.is_empty() { k } else { prev };
                    (from, v)
                })
                .filter(|(from, to)| from != to)
                .collect()
        })
        .unwrap_or_default()
}

/// `POST /api/transcribe/speakers` (тело `{name, names:{"SPEAKER_00":"Иван"}}`).
///
/// Подставляются **только непустые** имена, отличные от самой метки (§8.3 —
/// «частичное заполнение»). Перед правкой — копия `.bak` (одна, перезаписываемая).
pub fn speakers_json(name: &str, names: &Value) -> Value {
    let cfg = load().unwrap_or(Config::Null);
    let c = Cfg::of(&cfg);
    let path = match resolve_out_file_in(&c, name) {
        Ok(p) => p,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let map: Vec<(String, String)> = names
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.trim().to_string())))
                .filter(|(k, v)| !v.is_empty() && v != k)
                .collect()
        })
        .unwrap_or_default();
    if map.is_empty() {
        return json!({ "ok": false, "error": "нет непустых имён для подстановки" });
    }
    let sidecar = read_sidecar_in(&c, &path);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => strip_bom(&t).to_string(),
        Err(e) => return json!({ "ok": false, "error": format!("чтение: {e}") }),
    };
    let pairs = rename_pairs(&sidecar, names);
    if pairs.is_empty() {
        return json!({ "ok": false, "error": "нет изменений: имена уже такие" });
    }
    let (new_text, replaced) = replace_speaker_labels(&text, &pairs);
    if replaced == 0 {
        return json!({ "ok": false, "error": "метки не найдены в заголовках реплик" });
    }
    let bak = c.state_dir.join(format!("{name}.bak"));
    if let Some(dir) = bak.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            return json!({ "ok": false, "error": format!("каталог сервисных файлов: {e}") });
        }
    }
    if let Err(e) = std::fs::write(&bak, &text) {
        return json!({ "ok": false, "error": format!("копия .bak: {e}") });
    }
    if let Err(e) = write_atomic(&path, &new_text) {
        return json!({ "ok": false, "error": e });
    }
    match update_sidecar(&c, &path, name, &map) {
        Ok(()) => json!({ "ok": true, "replaced": replaced, "saved": true,
            "msg": format!("Применено замен: {replaced}. Копия: {}", bak.display()) }),
        Err(e) => json!({ "ok": true, "replaced": replaced, "saved": false,
            "error": e, "msg": format!("Имена подставлены ({replaced}), но sidecar не обновлён: {e}") }),
    }
}

/// Исходник задания по стему выхода: медиафайл с тем же стемом в `inbox_dir`
/// (обход — по `auto_transcribe.recursive`).
fn find_source(at: &AutoTranscribeConfig, stem: &str) -> Option<PathBuf> {
    let inbox = at.inbox_dir.as_ref()?;
    let depth = if at.recursive { usize::MAX } else { 1 };
    let mut found: Vec<PathBuf> = walkdir::WalkDir::new(inbox)
        .max_depth(depth)
        .into_iter()
        .flatten()
        .map(|e| e.path().to_path_buf())
        .filter(|p| {
            p.is_file()
                && p.file_stem().and_then(|s| s.to_str()) == Some(stem)
                && crate::domain::kind_of_path(p) == Some("media")
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// `POST /api/transcribe/apply`: поставить задание по файлу **заново** (§8.3).
///
/// Исходник ищем в `inbox_dir` по стему выхода. После успешной обработки исходник
/// удаляется (`source_disposal: delete`), поэтому «перезапустить» можно только пока
/// файл на месте — об этом честно сообщаем, а не делаем вид, что задание принято.
///
/// Задание кладём в **журнал очереди** (демон подхватывает его периодическим
/// merge'ом, ≤ `poll_seconds`): UI не ждёт транскрибации минутами и не держит HTTP.
pub fn apply_json(name: &str) -> Value {
    let cfg = load().unwrap_or(Config::Null);
    let c = Cfg::of(&cfg);
    let path = match resolve_out_file_in(&c, name) {
        Ok(p) => p,
        Err(e) => return json!({ "ok": false, "error": e }),
    };
    let at = &c.at;
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return json!({ "ok": false, "error": "не разобрать имя файла" });
    };
    let Some(src) = find_source(at, stem) else {
        return json!({ "ok": false,
            "error": "исходник не найден в inbox_dir: после успеха он удаляется \
                      (`source_disposal`). Положите медиа во входную папку заново." });
    };
    let Some(meta) = FileMeta::of(&src) else {
        return json!({ "ok": false, "error": "не прочитать исходник" });
    };
    if let Err(e) = append_queue(&at.queue_file, &job_for(&src, meta, "pending")) {
        return json!({ "ok": false, "error": format!("журнал очереди: {}", e.message()) });
    }
    let daemon = project_root().join("transcribe.lock").exists();
    json!({
        "ok": true,
        "queued": src.display().to_string(),
        "daemon": daemon,
        "msg": if daemon {
            format!("Задание поставлено: {}. Демон подхватит в течение {} с",
                    src.display(), at.poll_seconds.max(1))
        } else {
            format!("Задание поставлено: {}. Демон не запущен (`hds transcribe-watch`) — \
                     заберёт его при старте", src.display())
        },
    })
}

/// Имя задачи Планировщика автозапуска демона (desktop; `install_autostart.ps1`).
pub const AUTOSTART_TASK: &str = "HermesDiskSearchTranscribe";

/// Задача Планировщика зарегистрирована? (desktop-автозапуск демона.)
///
/// Значение кэшируется на процесс: UI спрашивает состояние карточкой каждые
/// несколько секунд, а `schtasks` — внешний процесс (звать его на каждый
/// запрос нельзя). Набор задач во время работы UI не меняется.
#[cfg(windows)]
fn autostart_task_exists() -> bool {
    static TASK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TASK.get_or_init(|| {
        std::process::Command::new("schtasks")
            .args(["/query", "/tn", AUTOSTART_TASK])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

#[cfg(not(windows))]
fn autostart_task_exists() -> bool {
    false
}

/// Форма управления демоном (R3.9):
/// * `service` — server-профиль: SCM `hermes-disk-search-transcribe`
///   (`hds service start|stop|restart transcribe`);
/// * `task` — desktop с задачей Планировщика `HermesDiskSearchTranscribe`;
/// * `process` — desktop без задачи: кнопки UI поднимают/останавливают процесс.
pub fn daemon_form(cfg: &Config) -> &'static str {
    if profile(cfg).is_server() {
        "service"
    } else if autostart_task_exists() {
        "task"
    } else {
        "process"
    }
}

/// Статус демона `hds transcribe-watch` (для кнопок на закладке «Транскрибация»).
///
/// «Запущен» определяется по `transcribe.lock` (демон держит его RAII-файлом);
/// «застрял» (`stale`) — lock остался от умершего процесса (его снимет следующий старт).
pub fn daemon_status() -> Value {
    let cfg = load().unwrap_or(Config::Null);
    let c = Cfg::of(&cfg);
    let at = &c.at;
    let root = project_root();
    let lock = root.join("transcribe.lock");
    let stale = lock.exists() && !crate::process::daemon_alive(&lock);
    let running = lock.exists() && !stale;
    let pid = std::fs::read_to_string(&lock)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|_| running);
    // R3.9: форма управления + живое состояние роли SCM (только server-профиль —
    // `sc query`/`sc qc` это два внешних процесса, в desktop они не нужны).
    let form = daemon_form(&cfg);
    let service = if profile(&cfg).is_server() {
        serde_json::to_value(hds_core::service::status("transcribe")).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    json!({
        "running": running,
        "stale": stale,
        "pid": pid,
        "lock": lock.display().to_string(),
        "stop_requested": root.join("transcribe.stop").exists(),
        "enabled": at.enabled,
        "inbox_dir": at.inbox_dir.as_ref().map(|p| p.display().to_string()),
        "out_dir": at.out_dir.as_ref().map(|p| p.display().to_string()),
        "poll_seconds": at.poll_seconds,
        // R3.9: форма управления (service/task/process) + состояние роли SCM.
        "form": form,
        "task": form == "task",
        "service": service,
    })
}

/// Действия демоном в server-профиле (R3.9): идём в SCM
/// (`hds service start|stop|restart transcribe`), а не поднимаем свой процесс —
/// иначе рядом со службой появился бы дубль-демон (риск плана R3.10).
///
/// `hds_exe` нужен `sc.exe`/`launchctl` для управления ролью (как в
/// `/api/services`); в службе UI (LocalSystem) прав хватает, при ручном запуске
/// без прав `control_reply` вернёт понятную подсказку.
fn daemon_service_json(action: &str) -> Value {
    let action = action.trim();
    if action.is_empty() || action == "status" {
        return json!({ "ok": true, "form": "service", "msg": "состояние службы",
            "status": daemon_status() });
    }
    let Some(exe) = hds_exe() else {
        return json!({ "ok": false, "form": "service",
            "msg": "не найден бинарь hds (рядом с UI / bin / target/{release,debug})" });
    };
    let with_form = |mut v: Value| -> Value {
        v["form"] = json!("service");
        v
    };
    match action {
        "install" | "uninstall" | "start" | "stop" => {
            let r = hds_core::service::control(action, "transcribe", &exe);
            with_form(control_reply(action, "transcribe", &r))
        }
        "restart" => {
            let stop = hds_core::service::control("stop", "transcribe", &exe);
            if !stop.ok() {
                return with_form(control_reply("stop", "transcribe", &stop));
            }
            // `sc.exe stop` асинхронн: ждём фактического останова перед старт,
            // иначе `start` вернёт 1053/1062 (как в `/api/services` restart).
            let stopped = wait_stopped("transcribe", RESTART_STOP_TIMEOUT);
            let start = hds_core::service::control("start", "transcribe", &exe);
            let mut body = control_reply(
                if start.ok() { "restart" } else { "start" },
                "transcribe",
                &start,
            );
            if !stopped {
                body["hint"] = json!(
                    "служба не перешла в stopped за отведённое время — проверьте состояние и повторите restart"
                );
            }
            with_form(body)
        }
        other => json!({ "ok": false, "form": "service",
            "msg": format!("неизвестное действие: {other} (start|stop|restart|status)") }),
    }
}

/// Управление демоном из UI: `start` | `stop` | `restart` | `status`.
///
/// Демон запускается **detached** (без окна), как резидент в `/api/llm-host/restart`;
/// вывод демона отбрасывается (в UI журнала нет — смотреть `data/auto-transcribe*`).
/// Дубль невозможен: демон сам держит `transcribe.lock`; устаревший lock снимается.
///
/// R3.9: в server-профиле действия уходят в SCM ([`daemon_service_json`]).
pub fn daemon_json(action: &str) -> Value {
    let cfg = load().unwrap_or(Config::Null);
    if profile(&cfg).is_server() {
        return daemon_service_json(action);
    }
    let root = project_root();
    let lock = root.join("transcribe.lock");
    let stop = root.join("transcribe.stop");
    match action.trim() {
        "" | "status" => daemon_status(),
        "stop" => {
            if !daemon_status()["running"].as_bool().unwrap_or(false) {
                let _ = std::fs::remove_file(&stop);
                return json!({ "ok": true, "msg": "демон не запущен", "status": daemon_status() });
            }
            if let Err(e) = std::fs::write(&stop, b"") {
                return json!({ "ok": false, "msg": format!("не создать {}: {e}", stop.display()) });
            }
            if !wait_file(&lock, false, 20) {
                return json!({ "ok": false,
                    "msg": "демон не остановился за 20 с — смотрите `data/auto-transcribe*` \
                            или повторите",
                    "status": daemon_status() });
            }
            json!({ "ok": true, "msg": "демон остановлен", "status": daemon_status() })
        }
        "start" => {
            let st = daemon_status();
            if st["running"].as_bool().unwrap_or(false) {
                return json!({ "ok": false, "msg": "демон уже запущен", "status": st });
            }
            let _ = std::fs::remove_file(&lock); // устаревший lock не мешает старту
            let _ = std::fs::remove_file(&stop);
            let Some(exe) = hds_exe() else {
                return json!({ "ok": false,
                    "msg": "не найден бинарь hds (рядом с UI / bin / target/{release,debug})" });
            };
            if let Err(e) = spawn_detached(&exe, &["transcribe-watch"], &root) {
                return json!({ "ok": false, "msg": format!("не запустить {}: {e}", exe.display()) });
            }
            if !wait_file(&lock, true, 15) {
                let hint = if st["enabled"].as_bool().unwrap_or(false) {
                    "проверьте auto_transcribe.inbox_dir/out_dir (обе папки обязательны)"
                } else {
                    "auto_transcribe.enabled: false — демон выходит сразу, включите его в config.yaml"
                };
                return json!({ "ok": false,
                    "msg": format!("демон не занял transcribe.lock за 15 с: {hint}"),
                    "status": daemon_status() });
            }
            let mut out = json!({ "ok": true, "msg": "демон запущен", "status": daemon_status() });
            if !st["enabled"].as_bool().unwrap_or(false) {
                out["warn"] = json!(
                    "auto_transcribe.enabled: false — демон завершится сам; включите в config.yaml"
                );
            }
            out
        }
        "restart" => {
            let stopped = daemon_json("stop");
            if stopped["ok"].as_bool() != Some(true) {
                return stopped;
            }
            let mut res = daemon_json("start");
            res["msg"] = json!(format!(
                "перезапуск: {}",
                res["msg"].as_str().unwrap_or("готово")
            ));
            res
        }
        other => json!({ "ok": false,
            "msg": format!("неизвестное действие: {other} (start|stop|restart|status)") }),
    }
}

// Управление демоном использует общие хелперы `crate::{hds_exe, spawn_detached, wait_file}`
// (они же обслуживают резидент в `/api/llm-host/restart` и демон индексации).

#[cfg(test)]
mod tests {
    use super::*;

    /// §8.3: имя — это **имя файла**, любые «пути» отклоняются (path-safety).
    #[test]
    fn unsafe_names_are_rejected() {
        for ok in ["клип.md", "встреча-2.md", "a.b.md", "文件.md"] {
            assert!(is_safe_name(ok), "должно приниматься: {ok}");
        }
        for bad in [
            "",
            "..",
            "../secret.md",
            "..\\secret.md",
            "sub/файл.md",
            "sub\\файл.md",
            "C:\\Windows\\system32\\x.md",
            "D:/out/x.md",
            "C:secret.md",
            "/etc/passwd",
            "\\\\server\\share\\x.md",
            "x.md:stream",
            "~/x.md",
            "bad\nname.md",
            "~$x.md",
        ] {
            assert!(!is_safe_name(bad), "должно отклоняться: {bad:?}");
        }
        assert!(!is_safe_name(&"я".repeat(300)));
    }

    /// §5.4/§8.3: подстановка идёт **только в заголовках** и только для заполненных
    /// строк; пустые и «имя == метка» пропускаются (частичное заполнение).
    #[test]
    fn replace_labels_partial_and_header_only() {
        let text = "### SPEAKER_00 [00:00:01 - 00:00:02]\nПривет, SPEAKER_01 — это текст.\n\n\
                    ### SPEAKER_01 [00:00:03 - 00:00:04]\nОтвет.\n\n\
                    ### UNASSIGNED [00:00:05 - 00:00:06]\nХвост.\n";
        let map = vec![
            ("SPEAKER_00".to_string(), "Иван".to_string()),
            ("SPEAKER_01".to_string(), "".to_string()), // пусто → пропуск
            ("UNASSIGNED".to_string(), "UNASSIGNED".to_string()), // совпадает → пропуск
        ];
        let (out, n) = replace_speaker_labels(text, &map);
        assert_eq!(n, 1, "заменена только одна метка");
        assert!(out.starts_with("### Иван [00:00:01 - 00:00:02]"), "{out}");
        assert!(
            out.contains("### SPEAKER_01 [00:00:03 - 00:00:04]"),
            "пустое имя не подставляем: {out}"
        );
        assert!(
            out.contains("Привет, SPEAKER_01 — это текст."),
            "упоминание в теле реплики не трогаем: {out}"
        );
        assert!(
            out.contains("### UNASSIGNED [00:00:05"),
            "метка осталась: {out}"
        );
        assert_eq!(
            out.lines().count(),
            text.lines().count(),
            "число строк не меняется"
        );
    }

    /// Заменяются все вхождения метки; счётчик точно совпадает (идемпотентности
    /// повторного прогона не нарушает — после подстановки метки уже нет).
    #[test]
    fn replace_labels_counts_all_occurrences_and_is_idempotent() {
        let text =
            "### SPEAKER_00 [00:00:01 - 00:00:02]\nA\n\n### SPEAKER_00 [00:00:03 - 00:00:04]\nB\n";
        let map = vec![("SPEAKER_00".to_string(), "Мария".to_string())];
        let (out, n) = replace_speaker_labels(text, &map);
        assert_eq!(n, 2);
        assert_eq!(out.matches("### Мария").count(), 2);
        let (again, n2) = replace_speaker_labels(&out, &map);
        assert_eq!(
            (n2, again),
            (0, out),
            "повторная подстановка ничего не делает"
        );
    }

    /// Имя sidecar по стему выхода (`клип.md` → `клип.speakers.json`); чтение — из
    /// каталога сервисных файлов, а если его там нет — рядом с выходом (старые прогоны).
    /// Путь собирается через `join`, чтобы тест шёл и на Windows, и на Linux
    /// (строка `D:\out\…` на Linux — одна компонента без разделителей).
    #[test]
    fn sidecar_name_follows_stem() {
        let file = Path::new("D:").join("out").join("клип.md");
        assert_eq!(sidecar_name(&file), "клип.speakers.json");
        let cfg = Config::Null;
        assert_eq!(
            sidecar_of(&cfg, &file),
            Path::new("D:").join("out").join("клип.speakers.json"),
            "sidecar в service_dir не найден → читаем рядом с выходом"
        );
    }

    /// §8.3: первая правка — метка→имя; повторная — **прошлое имя**→новое;
    /// пустые и «не изменилось» отбрасываются (частичное заполнение).
    #[test]
    fn rename_pairs_first_repeat_and_partial() {
        let no_sidecar = json!({});
        let names = json!({
            "SPEAKER_00": "Иван",
            "SPEAKER_01": "",
            "UNASSIGNED": "UNASSIGNED",
        });
        assert_eq!(
            rename_pairs(&no_sidecar, &names),
            vec![("SPEAKER_00".to_string(), "Иван".to_string())],
            "первый раз: метка→имя; пустое и совпадающее с меткой — пропущены"
        );

        let saved = json!({ "speakers": { "SPEAKER_00": "Иван", "UNASSIGNED": "" } });
        assert!(
            rename_pairs(&saved, &json!({ "SPEAKER_00": "Иван" })).is_empty(),
            "то же имя — работы нет"
        );
        assert_eq!(
            rename_pairs(&saved, &json!({ "SPEAKER_00": "Пётр" })),
            vec![("Иван".to_string(), "Пётр".to_string())],
            "вторая правка меняет прошлое имя, а не метку"
        );
    }

    /// Файл `.md`, сохранённый редактором Windows с BOM, обрабатывается так же:
    /// метка первой строки распознаётся и заменяется (найдено живой приёмкой R5).
    #[test]
    fn bom_is_tolerated() {
        let text = "\u{feff}### SPEAKER_00 [00:00:01 - 00:00:02]\nПривет\n";
        let map = vec![("SPEAKER_00".to_string(), "Иван".to_string())];
        let (out, n) = replace_speaker_labels(text, &map);
        assert_eq!(n, 1, "BOM не должен мешать замене: {out}");
        assert!(
            out.starts_with("### Иван"),
            "BOM снят, имя подставлено: {out}"
        );
        assert!(!out.contains('\u{feff}'), "BOM убран из результата");
    }
}
