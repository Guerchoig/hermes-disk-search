//! Прямой путь зеркала: папка проекта → workspace анонимной зоны (A4.2).
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 13»: часть бывшего `mirror.rs` —
//! обход папки проекта ([`walk_files`], служебные имена и junction'ы не
//! обходятся, AG-11), ожидание «файл успокоился» ([`wait_stable_at`]), статусы
//! `unsupported`/`too_big`, публикация образа (`Mirror::publish`,
//! `Mirror::write_image`, `Mirror::plan_anon_rel`), переименование оригинала
//! (`Mirror::rename`, живёт в [`super::reverse`]) и удаление исчезнувших
//! оригиналов (`Mirror::remove_missing`). Логика и тексты не менялись.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::registry_db::{Artifact, Kind, Status};
use crate::settings::SyncSettings;

use super::registry::{has_image, kind_for};
use super::{
    canonical_clean, fit_component, is_service_dir, is_service_file, sha256_file, split_name,
    split_path, Mirror, MirrorError, SyncReport,
};

/// Файл папки проекта, попавший в обход.
#[derive(Debug, Clone)]
pub struct ScannedFile {
    /// Относительный путь (разделитель платформы), как в реестре.
    pub rel: String,
    /// Абсолютный путь.
    pub abs: PathBuf,
    pub size: u64,
    pub mtime: SystemTime,
}

/// Обойти папку проекта (TR-7.1): рекурсивно, детерминированно, без служебного.
///
/// Junction/симлинк не обходится: каталог канонизируется и обязан остаться
/// внутри корня (AG-11) — иначе ссылка утащила бы в зеркало чужие файлы.
pub fn walk_files(root: &Path) -> Result<Vec<ScannedFile>, MirrorError> {
    let root_canon = canonical_clean(root);
    let mut out = Vec::new();
    walk_dir(root, &root_canon, Path::new(""), &mut out)?;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn walk_dir(
    dir: &Path,
    root_canon: &Path,
    rel: &Path,
    out: &mut Vec<ScannedFile>,
) -> Result<(), MirrorError> {
    let entries =
        fs::read_dir(dir).map_err(|e| MirrorError::Walk(dir.to_path_buf(), e.to_string()))?;
    let mut items: Vec<fs::DirEntry> = entries.filter_map(|entry| entry.ok()).collect();
    items.sort_by_key(|entry| entry.file_name());
    for entry in items {
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_type = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        let rel_path = if rel.as_os_str().is_empty() {
            PathBuf::from(&name)
        } else {
            rel.join(&name)
        };
        if file_type.is_dir() {
            if is_service_dir(&name) {
                continue;
            }
            let canon = canonical_clean(&entry.path());
            if !canon.starts_with(root_canon) {
                continue;
            }
            walk_dir(&entry.path(), root_canon, &rel_path, out)?;
        } else if file_type.is_file() {
            if is_service_file(&name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            out.push(ScannedFile {
                rel: rel_path.to_string_lossy().into_owned(),
                abs: entry.path(),
                size: meta.len(),
                mtime: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
    }
    Ok(())
}

/// Итог ожидания «файл успокоился» (TR-7.3 п.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stable {
    /// Можно обрабатывать.
    Ready,
    /// Не дождались: отложить до следующего прохода (не ошибка).
    Deferred,
    /// Файл исчез, пока ждали.
    Gone,
}

/// `wait_stable` с явным «сейчас» — чтобы тест не спал реальные секунды.
///
/// Логика: файл старше `settle_age_sec` не ждём вовсе (первый проход по
/// большой папке не тормозит), иначе опрашиваем размер+mtime каждые
/// `wait_poll_ms`, пока они не продержатся `wait_stable_sec`; дольше
/// `wait_max_sec` не ждём.
pub fn wait_stable_at(path: &Path, opts: &SyncSettings, now: SystemTime) -> Stable {
    let Ok(meta) = fs::metadata(path) else {
        return Stable::Gone;
    };
    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    if now.duration_since(mtime).unwrap_or_default().as_secs() >= opts.settle_age_sec {
        return Stable::Ready;
    }
    if opts.wait_stable_sec == 0 {
        return Stable::Ready;
    }
    let poll = Duration::from_millis(opts.wait_poll_ms.max(1));
    let deadline = now + Duration::from_secs(opts.wait_max_sec);
    let mut last = (meta.len(), mtime);
    let mut stable = Duration::ZERO;
    loop {
        if SystemTime::now() >= deadline {
            return Stable::Deferred;
        }
        std::thread::sleep(poll);
        let Ok(meta) = fs::metadata(path) else {
            return Stable::Gone;
        };
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if (meta.len(), mtime) == last {
            stable += poll;
            if stable.as_secs() >= opts.wait_stable_sec {
                return Stable::Ready;
            }
        } else {
            last = (meta.len(), mtime);
            stable = Duration::ZERO;
        }
    }
}

impl<'a> Mirror<'a> {
    fn max_bytes(&self) -> u64 {
        self.max_file_mb.saturating_mul(1024 * 1024)
    }

    /// Прямой путь (A4.2): папка проекта → workspace.
    ///
    /// `cancel` (AG6-02) проверяется в начале каждой итерации обоих циклов по
    /// файлам; отмена в первом цикле завершает проход без публикации и без
    /// удаления исчезнувших оригиналов (`present` тогда неполный).
    pub(super) fn sync_forward(
        &mut self,
        cancel: &dyn Fn() -> bool,
    ) -> Result<SyncReport, MirrorError> {
        let mut report = SyncReport::default();
        let files = walk_files(&self.project_root)?;
        report.scanned = files.len();

        let mut by_orig: BTreeMap<String, Artifact> = BTreeMap::new();
        for row in self.registry.list()? {
            by_orig.insert(row.orig_rel.clone(), row);
        }

        let mut present: BTreeSet<String> = BTreeSet::new();
        let mut shas: BTreeMap<String, String> = BTreeMap::new();
        for file in &files {
            // AG6-02: отмена — только между файлами; текущий файл дорабатывается.
            if cancel() {
                return Ok(report);
            }
            present.insert(file.rel.clone());
            let Some(kind) = kind_for(&file.rel) else {
                self.mark_status(&by_orig, file, Kind::Unknown, Status::Unsupported)?;
                report.unsupported += 1;
                continue;
            };
            if file.size > self.max_bytes() {
                self.mark_status(&by_orig, file, kind, Status::TooBig)?;
                report.too_big += 1;
                continue;
            }
            match wait_stable_at(&file.abs, &self.sync, SystemTime::now()) {
                Stable::Ready => {}
                Stable::Deferred => {
                    report.deferred += 1;
                    continue;
                }
                Stable::Gone => continue,
            }
            // Файл мог подрасти, пока ждали: лимит проверяем ещё раз.
            if fs::metadata(&file.abs)
                .map(|m| m.len())
                .unwrap_or(file.size)
                > self.max_bytes()
            {
                self.mark_status(&by_orig, file, kind, Status::TooBig)?;
                report.too_big += 1;
                continue;
            }
            match sha256_file(&file.abs) {
                Ok(sha) => {
                    shas.insert(file.rel.clone(), sha);
                }
                Err(e) => {
                    report.errors += 1;
                    report
                        .problems
                        .push(format!("{}: не прочитан ({e})", file.rel));
                }
            }
        }

        // Исчезнувшие оригиналы: из них же берутся кандидаты на переименование.
        let mut missing: BTreeMap<String, Artifact> = by_orig
            .iter()
            .filter(|(rel, row)| !present.contains(rel.as_str()) && has_image(row))
            .map(|(rel, row)| (rel.clone(), row.clone()))
            .collect();
        let mut missing_by_sha: BTreeMap<String, String> = BTreeMap::new();
        for (rel, row) in &missing {
            if let Some(sha) = &row.orig_sha256 {
                missing_by_sha
                    .entry(sha.clone())
                    .or_insert_with(|| rel.clone());
            }
        }

        let mut taken: BTreeSet<String> = by_orig
            .values()
            .filter(|row| !row.anon_rel.is_empty())
            .map(|row| row.anon_rel.clone())
            .collect();

        for file in &files {
            // AG6-02: сигнал в этом цикле — публикацию не продолжаем и
            // исчезнувшие оригиналы не удаляем (следующий проход доделает).
            if cancel() {
                return Ok(report);
            }
            let Some(sha) = shas.get(&file.rel).cloned() else {
                continue;
            };
            let kind = kind_for(&file.rel).expect("отфильтровано выше");
            if !by_orig.contains_key(&file.rel) {
                if let Some(old_rel) = missing_by_sha.remove(&sha) {
                    if let Some(row) = missing.remove(&old_rel) {
                        match self.rename(&row, file, &mut taken, &mut report) {
                            Ok(true) => continue,
                            Ok(false) => {}
                            Err(e) => {
                                report.errors += 1;
                                report
                                    .problems
                                    .push(format!("{}: переименование — {e}", file.rel));
                                continue;
                            }
                        }
                    }
                }
            }
            let existing = by_orig.get(&file.rel).cloned();
            self.publish(file, &sha, kind, existing.as_ref(), &mut taken, &mut report);
        }

        for row in missing.values() {
            match self.remove_missing(row) {
                Ok(MissingAction::Deleted) => report.removed += 1,
                Ok(MissingAction::Orphan) => report.orphans += 1,
                Ok(MissingAction::Kept) => {}
                Err(e) => {
                    report.errors += 1;
                    report
                        .problems
                        .push(format!("{}: удаление — {e}", row.orig_rel));
                }
            }
        }
        Ok(report)
    }

    /// Статус `unsupported`/`too_big`: запись есть, образа нет (TR-7.3 п.4).
    ///
    /// Идемпотентно: повторная запись с тем же статусом БД не трогает.
    fn mark_status(
        &self,
        rows: &BTreeMap<String, Artifact>,
        file: &ScannedFile,
        kind: Kind,
        status: Status,
    ) -> Result<(), MirrorError> {
        match rows.get(&file.rel) {
            Some(row) if row.status == status => Ok(()),
            Some(row) => {
                if !row.anon_rel.is_empty() {
                    let image = self.workspace.join(&row.anon_rel);
                    let _ = fs::remove_file(&image);
                    self.prune_empty_dirs(image.parent());
                }
                self.registry.set_status_by_orig(&file.rel, status)?;
                Ok(())
            }
            None => {
                self.registry
                    .upsert(&Artifact::new(&file.rel, "", kind, status))?;
                Ok(())
            }
        }
    }

    /// Записать образ (или обновить запись), не трогая чужую правку агента.
    fn publish(
        &mut self,
        file: &ScannedFile,
        sha: &str,
        kind: Kind,
        existing: Option<&Artifact>,
        taken: &mut BTreeSet<String>,
        report: &mut SyncReport,
    ) {
        if let Some(row) = existing {
            if !is_forward_managed(row.status) {
                // `pending_accept`/`conflict`/`accepted` — A4.3: образ не
                // перезаписываем, а расхождение основания фиксируем.
                if matches!(row.status, Status::PendingAccept | Status::Conflict)
                    && row.orig_sha256.as_deref() != Some(sha)
                    && row.status != Status::Conflict
                    && self
                        .registry
                        .set_status_by_orig(&file.rel, Status::Conflict)
                        .is_ok()
                {
                    report.conflicts += 1;
                }
                return;
            }
            if row.orig_sha256.as_deref() != Some(sha) && row.anon_sha256_issued.is_some() {
                // Оригинал изменился. Если параллельно правился и образ —
                // это конфликт TR-7.6 (случай 2): образ агента не затираем.
                if let Ok(current) = sha256_file(&self.workspace.join(&row.anon_rel)) {
                    if row.anon_sha256_issued.as_deref() != Some(current.as_str()) {
                        if row.status != Status::Conflict
                            && self
                                .registry
                                .set_status_by_orig(&file.rel, Status::Conflict)
                                .is_ok()
                        {
                            report.conflicts += 1;
                        }
                        return;
                    }
                }
            }
            if row.orig_sha256.as_deref() == Some(sha) {
                let image = self.workspace.join(&row.anon_rel);
                match sha256_file(&image) {
                    Ok(seen) if row.anon_sha256_issued.as_deref() == Some(seen.as_str()) => {
                        let mark = row.anon_sha256_seen.as_deref() != Some(seen.as_str());
                        let restore = row.status == Status::Orphan;
                        if (mark && self.registry.mark_seen(row.id, Some(&seen)).is_err())
                            || (restore
                                && self
                                    .registry
                                    .set_status_by_orig(&file.rel, Status::Synced)
                                    .is_err())
                        {
                            report.errors += 1;
                            report
                                .problems
                                .push(format!("{}: не записан mark_seen", file.rel));
                        } else {
                            report.unchanged += 1;
                        }
                        return;
                    }
                    Ok(_) => {
                        // Оригинал прежний, образ другой — правка агента.
                        if row.status != Status::AgentChanged
                            && self
                                .registry
                                .set_status_by_orig(&file.rel, Status::AgentChanged)
                                .is_ok()
                        {
                            report.agent_changed += 1;
                        }
                        return;
                    }
                    Err(_) if row.anon_sha256_issued.is_some() => {
                        // Образ исчез: считаем это удалением агентом — оригинал
                        // не трогаем и образ заново не создаём (TR-7.5; решение
                        // «удалить оригинал?» — A5). Пересоздание вернуло бы
                        // файл, который агент осознанно удалил.
                        if row.status != Status::Orphan
                            && self
                                .registry
                                .set_status_by_orig(&file.rel, Status::Orphan)
                                .is_ok()
                        {
                            report.orphans += 1;
                        }
                        return;
                    }
                    Err(_) => {
                        // Образа ещё не было (прошлый проход упал) — пересоздаём.
                    }
                }
            }
        }

        let out_rel = match existing {
            Some(row) if !row.anon_rel.is_empty() => row.anon_rel.clone(),
            _ => match self.plan_anon_rel(&file.rel, kind, taken) {
                Ok(rel) => rel,
                Err(e) => {
                    report.errors += 1;
                    report
                        .problems
                        .push(format!("{}: имя образа — {e}", file.rel));
                    return;
                }
            },
        };
        taken.insert(out_rel.clone());

        let id = match existing {
            Some(row) => row.id,
            None => {
                let mut provisional = Artifact::new(&file.rel, &out_rel, kind, Status::Synced);
                provisional.orig_sha256 = Some(sha.to_string());
                match self.registry.insert(&provisional) {
                    Ok(id) => id,
                    Err(e) => {
                        report.errors += 1;
                        report.problems.push(format!("{}: реестр — {e}", file.rel));
                        return;
                    }
                }
            }
        };

        let out_path = self.workspace.join(&out_rel);
        match self.write_image(file, kind, &out_path, id) {
            Ok(()) => match sha256_file(&out_path) {
                Ok(anon_sha) => {
                    let artifact = Artifact {
                        id,
                        orig_rel: file.rel.clone(),
                        anon_rel: out_rel,
                        kind,
                        orig_sha256: Some(sha.to_string()),
                        anon_sha256_issued: Some(anon_sha.clone()),
                        anon_sha256_seen: Some(anon_sha),
                        status: Status::Synced,
                        ts: 0.0,
                    };
                    if let Err(e) = self.registry.upsert(&artifact) {
                        report.errors += 1;
                        report.problems.push(format!("{}: реестр — {e}", file.rel));
                    } else if existing.is_some() {
                        report.updated += 1;
                    } else {
                        report.created += 1;
                    }
                }
                Err(e) => {
                    let _ = self.registry.set_status_by_orig(&file.rel, Status::Error);
                    report.errors += 1;
                    report
                        .problems
                        .push(format!("{}: образ не прочитан ({e})", file.rel));
                }
            },
            Err(e) => {
                let _ = self.registry.set_status_by_orig(&file.rel, Status::Error);
                report.errors += 1;
                report.problems.push(format!("{}: {e}", file.rel));
            }
        }
    }

    pub(crate) fn write_image(
        &mut self,
        file: &ScannedFile,
        kind: Kind,
        out_path: &Path,
        id: i64,
    ) -> Result<(), MirrorError> {
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| MirrorError::Io(parent.to_path_buf(), e.to_string()))?;
        }
        match kind {
            Kind::Image => {
                self.anonymizer
                    .anonymize_agent(&file.abs, out_path, &self.project_id, id)
            }
            Kind::TextImage => {
                let text = self.extractor.extract(&file.abs)?;
                self.anonymizer
                    .text_image(&file.abs, out_path, &self.project_id, id, Some(&text))
            }
            _ => Err(MirrorError::Config(format!(
                "вид {} не имеет прямого образа",
                kind.as_str()
            ))),
        }
    }

    /// Анонимное имя образа: `anonymize_path` + длина + коллизии (TR-7.1).
    pub(crate) fn plan_anon_rel(
        &mut self,
        rel: &str,
        kind: Kind,
        taken: &BTreeSet<String>,
    ) -> Result<String, MirrorError> {
        let anon = self.anonymizer.anonymize_path(&self.project_id, rel)?;
        let mut components = split_path(&anon);
        if components.is_empty() {
            // Воркер вернул пустое имя — не теряем файл, берём исходное.
            components = split_path(rel);
        }
        let mut components: Vec<String> = components
            .iter()
            .map(|part| {
                if part == ".." {
                    part.clone()
                } else {
                    fit_component(part)
                }
            })
            .collect();
        let last = components.len() - 1;
        if kind == Kind::TextImage {
            components[last].push_str(".md");
        }
        let separator = std::path::MAIN_SEPARATOR.to_string();
        let (stem, ext) = split_name(&components[last]);
        let (stem, ext) = (stem.to_string(), ext.to_string());
        let mut n = 2u32;
        let mut candidate = components.join(&separator);
        while taken.contains(&candidate) || self.workspace.join(&candidate).exists() {
            components[last] = format!("{stem} ({n}){ext}");
            n += 1;
            candidate = components.join(&separator);
        }
        Ok(candidate)
    }

    /// Исчезнувший оригинал: удалить образ или оставить `orphan` (TR-7.3 п.5).
    fn remove_missing(&self, row: &Artifact) -> Result<MissingAction, MirrorError> {
        if !matches!(
            row.status,
            Status::Synced
                | Status::Error
                | Status::Unsupported
                | Status::TooBig
                | Status::Accepted
        ) {
            return Ok(MissingAction::Kept);
        }
        if row.anon_rel.is_empty() {
            self.registry.delete(row.id)?;
            return Ok(MissingAction::Deleted);
        }
        let image = self.workspace.join(&row.anon_rel);
        if !image.is_file() {
            self.registry.delete(row.id)?;
            return Ok(MissingAction::Deleted);
        }
        let seen = sha256_file(&image).ok();
        let untouched = match (&seen, &row.anon_sha256_issued) {
            (Some(seen), Some(issued)) => seen == issued,
            (_, None) => true,
            _ => false,
        };
        if untouched {
            let _ = fs::remove_file(&image);
            self.prune_empty_dirs(image.parent());
            self.registry.delete(row.id)?;
            Ok(MissingAction::Deleted)
        } else {
            self.registry
                .set_status_by_orig(&row.orig_rel, Status::Orphan)?;
            Ok(MissingAction::Orphan)
        }
    }
}

/// Что стало с записью исчезнувшего оригинала.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingAction {
    Deleted,
    Orphan,
    Kept,
}

/// Статусы, которыми управляет прямой путь (A4.2).
///
/// `accepted` (A4.4) — тоже обычный артефакт: после «Принять» оригинал равен
/// варианту, образ пересоздан, и пользователь продолжает править документ.
/// Без этого статуса принятая запись замирала бы: прямой путь её больше не
/// обслуживал бы, а образ агента после приёма не обновлялся бы никогда.
fn is_forward_managed(status: Status) -> bool {
    matches!(
        status,
        Status::Synced
            | Status::Error
            | Status::Unsupported
            | Status::TooBig
            | Status::Orphan
            | Status::Accepted
    )
}
