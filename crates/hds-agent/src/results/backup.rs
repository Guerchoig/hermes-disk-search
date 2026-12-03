//! Копии прежних версий, откат, «Пересоздать образ» и relink.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 12»: часть бывшего `results.rs` —
//! [`BackupCopy`] и штампы копий, блокировка заменяемого файла ([`FileLock`]),
//! откат копии, `Mirror::rebuild_image` (образ из текущего оригинала),
//! `Mirror::backups`/`restore`/`rebuild`/`relink` и пересборка образов после
//! склейки меток (`refresh_label_images`). Логика и тексты не менялись.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use hds_core::config::replace_file;
use hds_core::error::CoreError;
use hds_core::timefmt::{now_epoch, stamp_local};
use serde::Serialize;

use crate::mirror::{
    copy_file, kind_for, rel_to_path, sha256_file, walk_files, Mirror, ScannedFile,
};
use crate::registry_db::{Artifact, Kind, Status};

use super::decide::{DecisionReport, ResultsError};
use super::{
    append_message, mentions_any, normalize_rel, MessageKind, RebuiltImage, RefreshReport,
    BACKUP_SUBDIR, SERVICE_DIR,
};

/// Одна копия прежней версии оригинала (A6.4, В-A6-4).
///
/// `sha256` считается только при выборке по конкретному файлу: список всех
/// копий проекта не должен читать гигабайты ради панели.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BackupCopy {
    /// Штамп каталога копии: `YYYYMMDD-HHMMSS` (возможен суффикс `-2`).
    pub stamp: String,
    /// Относительный путь оригинала (как в реестре).
    pub rel: String,
    /// Абсолютный путь копии.
    pub path: PathBuf,
    pub size: u64,
    /// Unix-время изменения копии (секунды с дробной частью).
    pub mtime: f64,
    /// sha256 копии (есть, когда копии выбирались по `rel`).
    pub sha256: Option<String>,
}

/// Короткий lock-файл (`create_new`) с ожиданием и снятием залипшего.
///
/// `None` — взять не удалось (чужой процесс держит дольше таймаута): запись
/// журнала продолжается без ротации, терять строку из-за lock нельзя.
pub(super) fn acquire_file_lock(path: &Path, timeout: Duration) -> Option<FileLock> {
    let deadline = Instant::now() + timeout;
    loop {
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
        {
            Ok(_) => {
                return Some(FileLock {
                    path: path.to_path_buf(),
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = fs::metadata(path)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|time| time.elapsed().ok())
                    .map(|age| age > Duration::from_secs(30))
                    .unwrap_or(false);
                if stale {
                    let _ = fs::remove_file(path);
                    continue;
                }
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Lock-файл, снимаемый при выходе.
pub(super) struct FileLock {
    path: PathBuf,
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Штамп копии по пути `.hds-agent\backup\<stamp>\<rel>`.
///
/// Идём вверх до каталога `backup`: `rel` бывает вложенным, поэтому
/// «родитель файла» — не обязательно каталог штампа.
pub fn backup_stamp(backup: &Path) -> Option<String> {
    let mut current = Some(backup);
    while let Some(path) = current {
        let parent = path.parent()?;
        let is_root = parent
            .file_name()
            .map(|name| name == BACKUP_SUBDIR)
            .unwrap_or(false);
        if is_root {
            let name = path.file_name()?.to_string_lossy().into_owned();
            return valid_stamp(&name).then_some(name);
        }
        current = Some(parent);
    }
    None
}

/// Имя штампа — только компонент каталога: ни `..`, ни разделителей, ни диска.
pub(super) fn valid_stamp(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', ':'])
        && !name.contains("..")
}

/// Время изменения файла в секундах Unix (0 — если платформа не отдала).
pub(super) fn mtime_of(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Временный файл рядом с оригиналом: атомарная замена через
/// [`hds_core::config::replace_file`]. Расширение `.tmp` — зеркало его пропускает.
pub(super) fn restore_tmp_path(original: &Path) -> PathBuf {
    let name = original
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut candidate = original.with_file_name(format!(".{name}.hds-restore.tmp"));
    let mut n = 2u32;
    while candidate.exists() {
        candidate = original.with_file_name(format!(".{name}.hds-restore-{n}.tmp"));
        n += 1;
    }
    candidate
}

/// Откатить созданную копию: при занятом файле backup оставаться не должен
/// (TR-7.6, случай 3 — «backup не создаётся»).
pub(super) fn rollback_backup(backup: &Path) {
    let _ = fs::remove_file(backup);
    let mut dir = backup.parent();
    while let Some(current) = dir {
        if fs::remove_dir(current).is_err() {
            break;
        }
        if current.file_name().map(|n| n == BACKUP_SUBDIR) == Some(true) {
            break;
        }
        dir = current.parent();
    }
}

/// Убрать опустевшие каталоги вверх до `root` (сам `root` не удаляется).
pub(super) fn prune_under(root: &Path, dir: Option<&Path>) {
    let mut current = dir;
    while let Some(path) = current {
        if path == root || !path.starts_with(root) {
            break;
        }
        if fs::remove_dir(path).is_err() {
            break;
        }
        current = path.parent();
    }
}

// Пересборка образов после склейки меток (A5.5, TR-2.6) и копии/откат/
// пересоздание образа/relink (A6.4: В-A6-4…В-A6-7).
impl<'a> Mirror<'a> {
    /// Пересоздать образ из **текущего** оригинала и записать новое основание.
    ///
    /// Возвращает относительный путь образа в workspace. Образ пересоздаётся
    /// тем же кодом, что и прямой путь (`anonymize mode:"agent"` /
    /// `text_image`), поэтому в workspace оказывается «официальная» версия, а
    /// не правка агента.
    pub(super) fn rebuild_image(
        &mut self,
        row: &Artifact,
        status: Status,
    ) -> Result<String, ResultsError> {
        let kind = kind_for(&row.orig_rel).ok_or(ResultsError::Kind(row.kind))?;
        if !matches!(kind, Kind::Image | Kind::TextImage) {
            return Err(ResultsError::Kind(kind));
        }
        let original = self.project_root.join(rel_to_path(&row.orig_rel));
        let meta = fs::metadata(&original)
            .map_err(|e| ResultsError::Io(original.clone(), e.to_string()))?;
        let orig_sha = sha256_file(&original)
            .map_err(|e| ResultsError::Io(original.clone(), e.to_string()))?;
        let anon_rel = if row.anon_rel.is_empty() {
            // Запись без образа (упавший проход) — имя строим как прямой путь.
            let taken: BTreeSet<String> = self
                .registry
                .list()?
                .into_iter()
                .filter(|other| other.id != row.id && !other.anon_rel.is_empty())
                .map(|other| other.anon_rel)
                .collect();
            self.plan_anon_rel(&row.orig_rel, kind, &taken)?
        } else {
            row.anon_rel.clone()
        };
        let out = self.workspace.join(rel_to_path(&anon_rel));
        let file = ScannedFile {
            rel: row.orig_rel.clone(),
            abs: original,
            size: meta.len(),
            mtime: meta.modified().unwrap_or(UNIX_EPOCH),
        };
        self.write_image(&file, kind, &out, row.id)?;
        let anon_sha =
            sha256_file(&out).map_err(|e| ResultsError::Io(out.clone(), e.to_string()))?;
        self.registry
            .set_baseline(row.id, &orig_sha, &anon_sha, status)?;
        Ok(anon_rel)
    }

    /// Путь копии прежнего оригинала: `.hds-agent\backup\<stamp>\<rel>`.
    ///
    /// Метка — локальное `YYYYMMDD-HHMMSS`; два решения в одну секунду не
    /// должны затереть друг друга, поэтому занятый каталог получает `-2`, `-3`.
    pub(super) fn backup_path(&self, orig_rel: &str) -> PathBuf {
        let root = self.project_root.join(SERVICE_DIR).join(BACKUP_SUBDIR);
        let stamp = stamp_local(now_epoch());
        let mut dir = root.join(&stamp);
        let mut n = 2u32;
        while dir.exists() {
            dir = root.join(format!("{stamp}-{n}"));
            n += 1;
        }
        dir.join(rel_to_path(orig_rel))
    }

    /// Дописать сообщение агенту в `.hds-agent\messages.jsonl` (В-6).
    /// Компенсация после сбоя `rebuild_image` при «Принять» (AG-23).
    ///
    /// Копия прежнего оригинала уже создана, и оригинал уже заменён вариантом.
    /// Возвращаем оригинал из копии, статус — прежний, агенту — сообщение
    /// `decision_failed` (только имя образа, штамп и статус — I8). Возвращается
    /// готовая ошибка [`ResultsError::RolledBack`] с тем, что удалось.
    pub(super) fn rollback_accept(
        &mut self,
        row: &Artifact,
        report: &DecisionReport,
        cause: &ResultsError,
    ) -> ResultsError {
        let original = self.project_root.join(rel_to_path(&row.orig_rel));
        let mut notes: Vec<String> = Vec::new();
        if let Some(backup) = &report.backup {
            // Оригинал сейчас — это вариант: возвращаем его в `pending`, иначе
            // откат «съел» бы последний вариант пользователя.
            let pending = self.pending_path(&row.orig_rel);
            if let Err(_e) = copy_file(&original, &pending) {
                notes.push("вариант в pending не возвращён".to_string());
            }
            match replace_file(backup, &original) {
                Ok(()) => {
                    // Каталог копии опустел — прибираем, как при занятом файле.
                    rollback_backup(backup);
                    notes.push(format!(
                        "оригинал возвращён из копии {}",
                        report.stamp.as_deref().unwrap_or("-")
                    ));
                }
                Err(_e) => {
                    notes.push("оригинал вернуть не удалось (ошибка ввода-вывода)".to_string())
                }
            }
        }
        match self.registry.set_status_by_orig(&row.orig_rel, row.status) {
            Ok(true) => notes.push(format!("статус снова {}", row.status.as_str())),
            Ok(false) => notes.push("записи реестра уже нет".to_string()),
            Err(_e) => notes.push("статус не возвращён".to_string()),
        }
        let text = format!(
            "решение по {} не выполнено: образ не пересоздан; {}",
            report.anon_rel,
            notes.join("; ")
        );
        let _ = append_message(
            &self.project_root,
            MessageKind::DecisionFailed,
            &report.anon_rel,
            text.clone(),
        );
        ResultsError::RolledBack {
            rel: row.orig_rel.clone(),
            stamp: report.stamp.clone(),
            message: format!("{cause}; {text}"),
        }
    }

    /// Пересоздать образы, где встречаются `dropped`-метки.
    ///
    /// После склейки NER отдаёт старшую метку, поэтому образы пересобираются из
    /// **текущего** оригинала тем же кодом, что и прямой путь. Варианты и
    /// конфликты не трогаем: там правки агента, и пересборка их потеряла бы —
    /// такие записи попадают в `skipped` (пользователь решает по
    /// «Результатам»).
    pub fn refresh_label_images(
        &mut self,
        dropped: &[String],
    ) -> Result<RefreshReport, ResultsError> {
        let targets: BTreeSet<(String, u32)> = dropped
            .iter()
            .filter_map(|token| hds_core::labels::label_parts(token))
            .map(|(kind, n, _gram)| (kind, n))
            .collect();
        let mut report = RefreshReport::default();
        if targets.is_empty() {
            return Ok(report);
        }
        for row in self.registry.list()? {
            if row.anon_rel.is_empty() {
                continue;
            }
            let image = self.workspace.join(rel_to_path(&row.anon_rel));
            let Ok(text) = crate::validator::read_text(&image, self.extractor) else {
                // Образ не прочитан (нет файла или воркера извлечения) — молча
                // пропускаем: пересборка начнётся с оригинала, а не с образа.
                continue;
            };
            if !mentions_any(&text, &targets) {
                continue;
            }
            let rebuildable =
                matches!(kind_for(&row.orig_rel), Some(Kind::Image | Kind::TextImage))
                    && RefreshReport::rebuildable(row.status);
            if !rebuildable {
                report.skipped.push(row.orig_rel.clone());
                continue;
            }
            let anon_rel = self.rebuild_image(&row, Status::Synced)?;
            report.rebuilt.push(RebuiltImage {
                rel: row.orig_rel.clone(),
                anon_rel,
                status: Status::Synced,
            });
        }
        Ok(report)
    }

    /// Копии прежних версий из `.hds-agent\backup\<stamp>\<rel>` (В-A6-4).
    ///
    /// Свежие штампы первыми. `rel = None` — все копии проекта (sha не
    /// считается: список не должен читать содержимое), `Some` — копии одного
    /// файла с sha256. Имя штампа — только компонент каталога: `..`, `\`, `/`
    /// и `:` отбрасываются, поэтому обход не выходит из `backup`.
    pub fn backups(&self, rel: Option<&str>) -> Result<Vec<BackupCopy>, ResultsError> {
        let root = self.project_root.join(SERVICE_DIR).join(BACKUP_SUBDIR);
        let filter = match rel {
            Some(value) => Some(normalize_rel(value)?),
            None => None,
        };
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(ResultsError::Io(root, e.to_string())),
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let stamp = entry.file_name().to_string_lossy().into_owned();
            if !valid_stamp(&stamp) {
                continue;
            }
            match &filter {
                Some(rel) => {
                    let path = dir.join(rel_to_path(rel));
                    let meta = match fs::metadata(&path) {
                        Ok(meta) if meta.is_file() => meta,
                        _ => continue,
                    };
                    let sha = sha256_file(&path)
                        .map_err(|e| ResultsError::Io(path.clone(), e.to_string()))?;
                    out.push(BackupCopy {
                        stamp,
                        rel: rel.clone(),
                        path,
                        size: meta.len(),
                        mtime: mtime_of(&meta),
                        sha256: Some(sha),
                    });
                }
                None => {
                    let files = match walk_files(&dir) {
                        Ok(files) => files,
                        // Каталог копии мог исчезнуть между чтением и обходом.
                        Err(_) => continue,
                    };
                    for file in files {
                        out.push(BackupCopy {
                            stamp: stamp.clone(),
                            rel: file.rel,
                            path: file.abs,
                            size: file.size,
                            mtime: file
                                .mtime
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs_f64())
                                .unwrap_or(0.0),
                            sha256: None,
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| b.stamp.cmp(&a.stamp).then_with(|| a.rel.cmp(&b.rel)));
        Ok(out)
    }

    /// «Вернуть» (TR-7.6, В-A6-4): заменить оригинал копией и пересобрать образ.
    ///
    /// `stamp = None` — самая свежая копия. Копия **копируется** во временный
    /// файл и уже он атомарно заменяет оригинал: набор копий не тратится, а
    /// занятый файл (`os error 32`) даёт [`ResultsError::Busy`] и не меняет
    /// состояние (ни оригинал, ни реестр). В `messages.jsonl` не пишется:
    /// результат виден в UI (AG-20).
    ///
    /// **Текущая версия оригинала тоже сохраняется** в
    /// `.hds-agent\backup\<штамп>` (как при «Принять»), иначе «Вернуть» было бы
    /// единственной операцией, после которой прежнюю версию не достать
    /// (AGENT_A6_CODE_REVIEW AG6-03). Сбой пересборки образа после замены
    /// откатывает оригинал из этой копии и возвращает прежний статус (AG-23).
    pub fn restore(
        &mut self,
        rel: &str,
        stamp: Option<&str>,
    ) -> Result<DecisionReport, ResultsError> {
        let rel = normalize_rel(rel)?;
        let row = self
            .registry
            .by_orig(&rel)?
            .ok_or_else(|| ResultsError::NotFound(rel.clone()))?;
        // Образ пересобирается сразу после замены: формат проверяем до неё,
        // иначе оригинал вернулся бы, а образ остался прежним.
        match kind_for(&row.orig_rel) {
            Some(Kind::Image | Kind::TextImage) => {}
            other => return Err(ResultsError::Kind(other.unwrap_or(row.kind))),
        }
        let copies = self.backups(Some(&rel))?;
        let copy = match stamp.map(str::trim).filter(|s| !s.is_empty()) {
            Some(want) => copies
                .iter()
                .find(|copy| copy.stamp == want)
                .cloned()
                .ok_or_else(|| ResultsError::NoBackup {
                    rel: rel.clone(),
                    stamp: Some(want.to_string()),
                    available: copies.iter().map(|copy| copy.stamp.clone()).collect(),
                })?,
            None => copies
                .into_iter()
                .next()
                .ok_or_else(|| ResultsError::NoBackup {
                    rel: rel.clone(),
                    stamp: None,
                    available: Vec::new(),
                })?,
        };
        let sha = match copy.sha256.clone() {
            Some(sha) => sha,
            None => sha256_file(&copy.path)
                .map_err(|e| ResultsError::Io(copy.path.clone(), e.to_string()))?,
        };
        let original = self.project_root.join(rel_to_path(&rel));
        if let Some(parent) = original.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| ResultsError::Io(parent.to_path_buf(), e.to_string()))?;
        }
        let tmp = restore_tmp_path(&original);
        copy_file(&copy.path, &tmp)?;
        // AG6-03: прежняя версия — в `backup\<штамп>`, как при «Принять».
        // Не смогли её сохранить — не заменяем оригинал вовсе.
        let keep = if original.is_file() {
            let backup = self.backup_path(&row.orig_rel);
            match copy_file(&original, &backup) {
                Ok(()) => Some(backup),
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
            }
        } else {
            None
        };
        let mut report = DecisionReport::new(&row);
        report.backup = Some(copy.path.clone());
        report.stamp = Some(copy.stamp.clone());
        report.sha256 = Some(sha.clone());
        match replace_file(&tmp, &original) {
            Ok(()) => {}
            Err(CoreError::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                let _ = fs::remove_file(&tmp);
                if let Some(keep) = &keep {
                    rollback_backup(keep);
                }
                return Err(ResultsError::Busy(original));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                if let Some(keep) = &keep {
                    rollback_backup(keep);
                }
                return Err(ResultsError::Io(original, err.to_string()));
            }
        }
        let restored = sha256_file(&original)
            .map_err(|e| ResultsError::Io(original.clone(), e.to_string()))?;
        if restored != sha {
            // Копия испорчена: возвращаем прежнюю версию, состояние не меняем.
            let mut notes: Vec<String> = Vec::new();
            if let Some(keep) = &keep {
                if replace_file(keep, &original).is_ok() {
                    rollback_backup(keep);
                    notes.push("оригинал возвращён из копии".to_string());
                } else {
                    notes.push("оригинал вернуть не удалось".to_string());
                }
            }
            return Err(ResultsError::RolledBack {
                rel: row.orig_rel.clone(),
                stamp: report.stamp.clone(),
                message: format!(
                    "sha256 восстановленного файла не совпал с копией; {}",
                    notes.join("; ")
                ),
            });
        }
        let anon_rel = match self.rebuild_image(&row, Status::Synced) {
            Ok(rel) => rel,
            Err(cause) => {
                // AG6-03: без образа «Вернуть» не выполнено — возвращаем прежнюю
                // версию, статус прежний, агенту след без значений (I8).
                let mut notes: Vec<String> = Vec::new();
                if let Some(keep) = &keep {
                    match replace_file(keep, &original) {
                        Ok(()) => {
                            rollback_backup(keep);
                            notes.push("оригинал возвращён из копии".to_string());
                        }
                        Err(_) => notes.push("оригинал вернуть не удалось".to_string()),
                    }
                } else {
                    notes.push("прежней версии не было".to_string());
                }
                match self.registry.set_status_by_orig(&row.orig_rel, row.status) {
                    Ok(true) => notes.push(format!("статус снова {}", row.status.as_str())),
                    Ok(false) => notes.push("записи реестра уже нет".to_string()),
                    Err(_) => notes.push("статус не возвращён".to_string()),
                }
                let text = format!(
                    "«Вернуть» не выполнено: образ не пересобран; {}",
                    notes.join("; ")
                );
                let _ = append_message(
                    &self.project_root,
                    MessageKind::DecisionFailed,
                    &row.anon_rel,
                    text.clone(),
                );
                return Err(ResultsError::RolledBack {
                    rel: row.orig_rel.clone(),
                    stamp: report.stamp.clone(),
                    message: format!("{cause}; {text}"),
                });
            }
        };
        report.anon_rel = anon_rel;
        report.status = Status::Synced;
        if let Some(keep) = &keep {
            if let Some(stamp) = backup_stamp(keep) {
                report
                    .warnings
                    .push(format!("прежняя версия сохранена в копии {stamp}"));
            }
        }
        let extra = report.sha256.as_ref().map(|sha| format!("sha256={sha}"));
        self.journal(&mut report, "restore", extra);
        Ok(report)
    }

    /// «Пересоздать образ» для записи `orphan` (A6.4).
    ///
    /// У остальных статусов образ либо актуален, либо ждёт решения в
    /// `.hds-agent\pending` — тогда пересборка потеряла бы правки агента
    /// (отказ с понятным текстом).
    pub fn rebuild(&mut self, rel: &str) -> Result<DecisionReport, ResultsError> {
        let rel = normalize_rel(rel)?;
        let row = self
            .registry
            .by_orig(&rel)?
            .ok_or_else(|| ResultsError::NotFound(rel.clone()))?;
        if row.status != Status::Orphan {
            return Err(ResultsError::NotApplicable {
                rel: row.orig_rel.clone(),
                status: row.status,
                op: "rebuild",
            });
        }
        let mut report = DecisionReport::new(&row);
        let anon_rel = self.rebuild_image(&row, Status::Synced)?;
        let image = self.workspace.join(rel_to_path(&anon_rel));
        report.sha256 =
            Some(sha256_file(&image).map_err(|e| ResultsError::Io(image.clone(), e.to_string()))?);
        report.anon_rel = anon_rel;
        report.status = Status::Synced;
        let extra = report.sha256.as_ref().map(|sha| format!("sha256={sha}"));
        self.journal(&mut report, "rebuild", extra);
        Ok(report)
    }

    /// Relink: восстановить запись по маркеру образа (A6.4, В-A6-5).
    ///
    /// **Только по команде**: в проходе зеркала не вызывается. Маркер
    /// `hds-agent/<P>/<id>` должен принадлежать этому проекту, а `artifact_id`
    /// — этой же записи реестра; статус — `orphan`/`error`. Восстановление —
    /// через [`ArtifactRegistry::set_baseline`] (контракт §4: не «руками»).
    pub fn relink(&mut self, rel: &str) -> Result<DecisionReport, ResultsError> {
        let rel = normalize_rel(rel)?;
        let row = self
            .registry
            .by_orig(&rel)?
            .ok_or_else(|| ResultsError::NotFound(rel.clone()))?;
        if !matches!(row.status, Status::Orphan | Status::Error) {
            return Err(ResultsError::NotApplicable {
                rel: row.orig_rel.clone(),
                status: row.status,
                op: "relink",
            });
        }
        if row.anon_rel.is_empty() {
            return Err(ResultsError::NoImage(row.orig_rel.clone()));
        }
        let image = self.workspace.join(rel_to_path(&row.anon_rel));
        if !image.is_file() {
            return Err(ResultsError::NoImage(row.orig_rel.clone()));
        }
        let marker = self.anonymizer.read_marker(&image)?;
        let own_id = match (marker.project_id.as_deref(), marker.artifact_id) {
            (Some(project), Some(id)) if project == self.project_id => self
                .registry
                .by_id(id)?
                .map(|found| found.orig_rel == row.orig_rel)
                .unwrap_or(false),
            _ => false,
        };
        if !own_id {
            return Err(ResultsError::BadMarker(row.orig_rel.clone()));
        }
        let original = self.project_root.join(rel_to_path(&row.orig_rel));
        if !original.is_file() {
            return Err(ResultsError::NotFound(row.orig_rel.clone()));
        }
        let orig_sha = sha256_file(&original)
            .map_err(|e| ResultsError::Io(original.clone(), e.to_string()))?;
        let anon_sha =
            sha256_file(&image).map_err(|e| ResultsError::Io(image.clone(), e.to_string()))?;
        self.registry
            .set_baseline(row.id, &orig_sha, &anon_sha, Status::Synced)?;
        let mut report = DecisionReport::new(&row);
        report.anon_rel = row.anon_rel.clone();
        report.status = Status::Synced;
        report.sha256 = Some(anon_sha);
        let extra = Some(format!("artifact_id={}", row.id));
        self.journal(&mut report, "relink", extra);
        Ok(report)
    }
}
