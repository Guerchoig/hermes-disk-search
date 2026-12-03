//! Обратный путь зеркала: workspace анонимной зоны → папка проекта (A4.3).
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 13»: часть бывшего `mirror.rs` —
//! обход workspace (`Mirror::sync_reverse`, TR-7.5/7.7), новый файл агента без
//! нашего маркера (`Mirror::consider_new_file`, `Mirror::emit_agent_new`),
//! правка образа агентом (`Mirror::make_variant` + отчёт валидатора
//! `Mirror::validate_variant`, TR-7.8/A4.5), свободное имя в папке проекта
//! (`Mirror::free_project_name`), переименование образа (`Mirror::rename`) и
//! перенос файла между томами ([`move_file`]). Логика и тексты не менялись.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::registry_db::{Artifact, Kind, Status};

use super::forward::{walk_files, ScannedFile};
use super::kind_for;
use super::{copy_file, rel_to_path, safe_components, sha256_file, split_name, split_path};
use super::{Mirror, MirrorError, SyncReport};

impl<'a> Mirror<'a> {
    /// Переименование оригинала → переименование образа (TR-7.3).
    ///
    /// `Ok(false)` — переименовать нельзя (образ пропал/занят): вызывающий
    /// сделает обычный образ, старая запись уйдёт как удалённая.
    pub(super) fn rename(
        &mut self,
        row: &Artifact,
        file: &ScannedFile,
        taken: &mut BTreeSet<String>,
        report: &mut SyncReport,
    ) -> Result<bool, MirrorError> {
        let old_path = self.workspace.join(&row.anon_rel);
        if !old_path.is_file() {
            return Ok(false);
        }
        let mut without = taken.clone();
        without.remove(&row.anon_rel);
        let new_rel = match self.plan_anon_rel(&file.rel, row.kind, &without) {
            Ok(rel) => rel,
            Err(_) => return Ok(false),
        };
        let new_path = self.workspace.join(&new_rel);
        if new_path.exists() {
            return Ok(false);
        }
        if let Some(parent) = new_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| MirrorError::Io(parent.to_path_buf(), e.to_string()))?;
        }
        fs::rename(&old_path, &new_path)
            .map_err(|e| MirrorError::Io(new_path.clone(), e.to_string()))?;
        self.prune_empty_dirs(old_path.parent());
        self.registry.rename_orig(row.id, &file.rel, &new_rel)?;
        taken.remove(&row.anon_rel);
        taken.insert(new_rel);
        report.renamed += 1;
        Ok(true)
    }

    // ── обратный путь (A4.3, TR-7.5/7.7) ───────────────────────────────

    /// Обратный путь: workspace → папка проекта.
    ///
    /// * новый файл без нашего маркера (`agent_new`) — деанонимизируется и
    ///   кладётся на своё место (суффикс ` (агент)` при занятом имени);
    /// * образ изменён агентом (`seen != issued`) — снимок основания и
    ///   вариант в `.hds-agent\pending` (TR-7.5), оригинал не трогается;
    /// * образ исчез — оригинал остаётся, запись `orphan` (A5 предложит
    ///   удалить оригинал);
    /// * наш маркер `hds-agent/<P>/<id>` повторно не выпускается (TR-7.7).
    pub(super) fn sync_reverse(
        &mut self,
        cancel: &dyn Fn() -> bool,
        report: &mut SyncReport,
    ) -> Result<(), MirrorError> {
        if !self.workspace.is_dir() {
            // До первого образа анонимной зоны может не быть вовсе.
            return Ok(());
        }
        let files = walk_files(&self.workspace)?;
        let rows = self.registry.list()?;
        let mut by_anon: BTreeMap<String, Artifact> = BTreeMap::new();
        let mut by_id: BTreeMap<i64, Artifact> = BTreeMap::new();
        for row in &rows {
            if !row.anon_rel.is_empty() {
                by_anon.insert(row.anon_rel.clone(), row.clone());
            }
            by_id.insert(row.id, row.clone());
        }
        let mut present: BTreeSet<String> = BTreeSet::new();
        for file in &files {
            // AG6-02: отмена между файлами. `present` при этом неполный,
            // поэтому подсчёт `orphan` ниже пропускается — иначе живой образ
            // выглядел бы исчезнувшим.
            if cancel() {
                return Ok(());
            }
            present.insert(file.rel.clone());
            let Some(row) = by_anon.get(&file.rel).cloned() else {
                self.consider_new_file(file, &by_id, report);
                continue;
            };
            let Ok(sha) = sha256_file(&file.abs) else {
                continue;
            };
            if row.anon_sha256_issued.as_deref() == Some(sha.as_str()) {
                continue;
            }
            if matches!(
                row.status,
                Status::Synced
                    | Status::Error
                    | Status::AgentChanged
                    | Status::PendingAccept
                    | Status::Accepted
            ) {
                self.make_variant(&row, file, &sha, report);
            }
        }
        for row in by_anon.values() {
            if present.contains(&row.anon_rel) {
                continue;
            }
            if !matches!(
                row.status,
                Status::Synced | Status::Error | Status::AgentChanged | Status::Accepted
            ) {
                continue;
            }
            // Образа не было (упавший первый проход) — запись не «осиротела».
            if row.anon_sha256_issued.is_none() {
                continue;
            }
            if self
                .registry
                .set_status_by_orig(&row.orig_rel, Status::Orphan)
                .is_ok()
            {
                report.orphans += 1;
            }
        }
        Ok(())
    }

    /// Файл workspace без записи по `anon_rel`: новый файл агента или образ.
    fn consider_new_file(
        &mut self,
        file: &ScannedFile,
        by_id: &BTreeMap<i64, Artifact>,
        report: &mut SyncReport,
    ) {
        let marker = match self.anonymizer.read_marker(&file.abs) {
            Ok(marker) => marker,
            Err(e) => {
                report.errors += 1;
                report.problems.push(format!("{}: маркер — {e}", file.rel));
                return;
            }
        };
        if marker.project_id.as_deref() == Some(self.project_id.as_str()) {
            // Наш маркер: файл выпущен демоном. Повторно его не выпускаем
            // (TR-7.7), а неизвестный id значит «реестр потерян» — это не
            // повод продублировать файл в папке проекта.
            if let Some(id) = marker.artifact_id {
                if !by_id.contains_key(&id) {
                    report.problems.push(format!(
                        "{}: маркер hds-agent/{}/{id} без записи реестра — пропущен",
                        file.rel, self.project_id
                    ));
                }
            }
            return;
        }
        self.emit_agent_new(file, report);
    }

    /// Изменённый агентом образ → снимок основания + вариант в `pending`.
    fn make_variant(
        &mut self,
        row: &Artifact,
        file: &ScannedFile,
        sha: &str,
        report: &mut SyncReport,
    ) {
        // Основание — версия оригинала, из которой сделан образ. Если
        // пользователь успел изменить оригинал, вариант собрать нельзя:
        // это конфликт TR-7.6, случай 2 (молча ничего не теряем).
        let original = self.project_root.join(rel_to_path(&row.orig_rel));
        let original_sha = sha256_file(&original).ok();
        let base_ok = original_sha
            .as_deref()
            .zip(row.orig_sha256.as_deref())
            .map(|(seen, base)| seen == base)
            .unwrap_or(false);
        if !base_ok {
            if row.status != Status::Conflict
                && self
                    .registry
                    .set_status_by_orig(&row.orig_rel, Status::Conflict)
                    .is_ok()
            {
                report.conflicts += 1;
            }
            return;
        }

        let base_path = self.base_path(&row.orig_rel);
        if !base_path.is_file() {
            if let Err(e) = copy_file(&original, &base_path) {
                report.errors += 1;
                report
                    .problems
                    .push(format!("{}: снимок основания — {e}", row.orig_rel));
                return;
            }
            let map_path = self.image_map_path(&base_path);
            match self.anonymizer.image_map(&base_path) {
                Ok(map) => {
                    let text =
                        serde_json::to_string_pretty(&map).unwrap_or_else(|_| "[]".to_string());
                    if let Err(e) = fs::write(&map_path, text) {
                        report.problems.push(format!(
                            "{}: карта картинок не записана ({e})",
                            row.orig_rel
                        ));
                    }
                }
                Err(e) => report
                    .problems
                    .push(format!("{}: карта картинок — {e}", row.orig_rel)),
            }
        }

        let pending = self.pending_path(&row.orig_rel);
        if let Some(parent) = pending.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                report.errors += 1;
                report
                    .problems
                    .push(format!("{}: каталог варианта — {e}", row.orig_rel));
                return;
            }
        }
        match self.anonymizer.deanonymize_agent(
            &file.abs,
            &pending,
            &self.project_id,
            Some(&base_path),
        ) {
            Ok(result) => {
                for warning in &result.warnings {
                    report.problems.push(format!("{}: {warning}", row.orig_rel));
                }
                match self.registry.set_issued(row.id, sha, Status::PendingAccept) {
                    Ok(()) => {
                        report.variants += 1;
                        // TR-7.8: отчёт «проверить/ок» рядом с вариантом. Ошибка
                        // валидатора не отменяет выпуск — только строка в problems.
                        self.validate_variant(row, report);
                    }
                    Err(e) => {
                        report.errors += 1;
                        report
                            .problems
                            .push(format!("{}: реестр — {e}", row.orig_rel));
                    }
                }
            }
            Err(e) => {
                // Статус не портим: следующий проход повторит сборку.
                report.errors += 1;
                report
                    .problems
                    .push(format!("{}: вариант не собран — {e}", row.orig_rel));
            }
        }
    }

    /// Отчёт валидатора к выпущенному варианту (TR-7.8, A4.5).
    ///
    /// Вызывается **после** `set_issued`: реестр уже перевёл артефакт в
    /// `pending_accept`, поэтому сбой проверки ничего не отменяет — он попадает
    /// в `SyncReport::problems`, а отчёт получает `verdict: "check"`.
    fn validate_variant(&mut self, row: &Artifact, report: &mut SyncReport) {
        let project_id = self.project_id.clone();
        let snapshot = self
            .anonymizer
            .snapshot(&project_id)
            .map_err(|e| e.to_string());
        let kind = kind_for(&row.orig_rel).unwrap_or(row.kind);
        let anon_rel = row.anon_rel.clone();
        let image = self.workspace.join(rel_to_path(&anon_rel));
        let variant = self.pending_path(&row.orig_rel);
        let base = self.base_path(&row.orig_rel);
        let images = self.image_map_path(&base);
        let outcome = crate::validator::validate(
            &crate::validator::Inputs {
                rel: &row.orig_rel,
                anon_rel: &anon_rel,
                kind,
                image: &image,
                variant: &variant,
                base: &base,
                images: &images,
            },
            snapshot,
            self.extractor,
        );
        for problem in &outcome.problems {
            report
                .problems
                .push(format!("{}: валидатор — {problem}", row.orig_rel));
        }
        if let Err(e) = outcome.report.write(&variant) {
            report.problems.push(format!(
                "{}: отчёт валидатора не записан ({e})",
                row.orig_rel
            ));
        }
    }

    /// Новый файл агента → папка проекта (D5, TR-7.5/7.9).
    fn emit_agent_new(&mut self, file: &ScannedFile, report: &mut SyncReport) {
        let deanon = match self
            .anonymizer
            .deanonymize_path(&self.project_id, &file.rel)
        {
            Ok(path) => path,
            Err(e) => {
                report.errors += 1;
                report.problems.push(format!("{}: имя — {e}", file.rel));
                return;
            }
        };
        for token in &deanon.unresolved {
            report.problems.push(format!(
                "{}: метка {token} не найдена в базе проекта (оставлена в имени)",
                file.rel
            ));
        }
        let Some(mut components) = safe_components(&deanon.components) else {
            report.errors += 1;
            report.problems.push(format!(
                "{}: небезопасный путь после деанонимизации — пропущен",
                file.rel
            ));
            return;
        };
        if components.is_empty() {
            components = split_path(&file.rel);
        }
        let separator = std::path::MAIN_SEPARATOR.to_string();
        let rel = components.join(&separator);
        let (target_rel, target) = self.free_project_name(&rel);

        let tmp_root = self.tmp_root();
        if let Err(e) = fs::create_dir_all(&tmp_root) {
            report.errors += 1;
            report
                .problems
                .push(format!("{}: каталог обмена — {e}", file.rel));
            return;
        }
        let tmp = self.tmp_path(&file.rel);
        match self
            .anonymizer
            .deanonymize_agent(&file.abs, &tmp, &self.project_id, None)
        {
            Ok(result) => {
                for warning in &result.warnings {
                    report.problems.push(format!("{}: {warning}", file.rel));
                }
                if let Err(e) = move_file(&tmp, &target) {
                    let _ = fs::remove_file(&tmp);
                    report.errors += 1;
                    report
                        .problems
                        .push(format!("{}: выпуск в проект — {e}", file.rel));
                    return;
                }
                let orig_sha = sha256_file(&target);
                let anon_sha = sha256_file(&file.abs);
                let (Ok(orig_sha), Ok(anon_sha)) = (orig_sha, anon_sha) else {
                    report.errors += 1;
                    report
                        .problems
                        .push(format!("{}: выпуск не прочитан", file.rel));
                    return;
                };
                let artifact = Artifact {
                    id: 0,
                    orig_rel: target_rel,
                    anon_rel: file.rel.clone(),
                    kind: Kind::AgentNew,
                    orig_sha256: Some(orig_sha),
                    anon_sha256_issued: Some(anon_sha.clone()),
                    anon_sha256_seen: Some(anon_sha),
                    status: Status::Synced,
                    ts: 0.0,
                };
                if let Err(e) = self.registry.upsert(&artifact) {
                    report.errors += 1;
                    report.problems.push(format!("{}: реестр — {e}", file.rel));
                } else {
                    report.emitted += 1;
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                report.errors += 1;
                report
                    .problems
                    .push(format!("{}: деанонимизация — {e}", file.rel));
            }
        }
    }

    /// Свободное имя в папке проекта: `имя (агент).ext`, `имя (агент 2).ext`.
    fn free_project_name(&self, rel: &str) -> (String, PathBuf) {
        let separator = std::path::MAIN_SEPARATOR.to_string();
        let mut components = split_path(rel);
        let Some(last) = components.last().cloned() else {
            return (rel.to_string(), self.project_root.join(rel_to_path(rel)));
        };
        let (stem, ext) = split_name(&last);
        let (stem, ext) = (stem.to_string(), ext.to_string());
        let mut candidate_rel = components.join(&separator);
        let mut candidate = self.project_root.join(rel_to_path(&candidate_rel));
        if !candidate.exists() {
            return (candidate_rel, candidate);
        }
        let index = components.len() - 1;
        for n in 1..10_000u32 {
            components[index] = if n == 1 {
                format!("{stem} (агент){ext}")
            } else {
                format!("{stem} (агент {n}){ext}")
            };
            candidate_rel = components.join(&separator);
            candidate = self.project_root.join(rel_to_path(&candidate_rel));
            if !candidate.exists() {
                return (candidate_rel, candidate);
            }
        }
        (candidate_rel, candidate)
    }
}

/// Перенести файл (выпуск в папку проекта). `rename` — атомарно в пределах тома;
/// на другой том — копирование с удалением источника.
fn move_file(src: &Path, dst: &Path) -> Result<(), MirrorError> {
    if let Ok(()) = fs::rename(src, dst) {
        return Ok(());
    }
    copy_file(src, dst)?;
    fs::remove_file(src).map_err(|e| MirrorError::Io(src.to_path_buf(), e.to_string()))
}
