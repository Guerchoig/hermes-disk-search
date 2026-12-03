//! Решения по вариантам агента: «Принять», «Отклонить» и три исхода конфликта.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 12»: часть бывшего `results.rs` —
//! [`Decision`]/[`ConflictChoice`] и их разбор, отчёт [`DecisionReport`], ошибки
//! [`ResultsError`] (с текстами для CLI/UI), чистые проверки статуса и метод
//! `Mirror::decide` с ветками accept/reject/conflict, а также «Сравнить»
//! (`Mirror::compare`). Порядок операций и тексты ошибок не менялись.

use std::fs;
use std::path::PathBuf;

use hds_core::config::replace_file;
use hds_core::error::CoreError;

use crate::mirror::{
    copy_file, kind_for, rel_to_path, sha256_file, split_name, split_path, Mirror, MirrorError,
};
use crate::registry_db::{Artifact, Kind, RegistryError, Status};

use super::backup::{backup_stamp, prune_under, rollback_backup};
use super::{
    file_info, line_diff, variant_paths, CompareReport, Message, MessageKind, BACKUP_SUBDIR,
    CONFLICTS_DIR, CONFLICT_SUFFIX, SERVICE_DIR,
};

/// Исход конфликта (TR-7.6, случай 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    /// «Оставить вариант агента»: оригинал заменяется вариантом, правки
    /// пользователя, сделанные после основания, теряются (копия — в backup).
    Agent,
    /// «Взять новую версию»: вариант отбрасывается, образ — из нового оригинала.
    New,
    /// «Поручить агенту»: образ из нового оригинала, вариант — в `_conflicts`.
    Delegate,
}

impl ConflictChoice {
    /// Разбор `--choice` (`agent`/`new`/`delegate`); `None` — неизвестное слово.
    pub fn parse(s: &str) -> Option<ConflictChoice> {
        match s.trim().to_ascii_lowercase().as_str() {
            "agent" => Some(ConflictChoice::Agent),
            "new" => Some(ConflictChoice::New),
            "delegate" => Some(ConflictChoice::Delegate),
            _ => None,
        }
    }

    /// Строка для журнала и CLI.
    pub fn as_str(self) -> &'static str {
        match self {
            ConflictChoice::Agent => "agent",
            ConflictChoice::New => "new",
            ConflictChoice::Delegate => "delegate",
        }
    }
}

/// Решение пользователя по варианту.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// «Принять» (ситуация 1).
    Accept,
    /// «Отклонить» (ситуация 4).
    Reject,
    /// Разрешение конфликта (ситуация 2).
    Conflict(ConflictChoice),
}

impl Decision {
    /// Разбор решения из тела API: `accept` | `reject` | `conflict`
    /// (для конфликта обязателен `choice`: `agent` | `new` | `delegate`).
    ///
    /// `None` — неизвестное слово: вкладка отвечает 400, а не догадывается.
    pub fn parse(decision: &str, choice: Option<&str>) -> Option<Decision> {
        let action = decision.trim().to_ascii_lowercase();
        // Допускаем и слитую форму `conflict:agent` (так решение пишется в журнал).
        if let Some(rest) = action.strip_prefix("conflict:") {
            return ConflictChoice::parse(rest).map(Decision::Conflict);
        }
        match action.as_str() {
            "accept" => Some(Decision::Accept),
            "reject" => Some(Decision::Reject),
            "conflict" => ConflictChoice::parse(choice.unwrap_or("")).map(Decision::Conflict),
            _ => None,
        }
    }

    /// Строка для журнала и CLI: `accept`, `reject`, `conflict:<choice>`.
    pub fn as_str(self) -> String {
        match self {
            Decision::Accept => "accept".to_string(),
            Decision::Reject => "reject".to_string(),
            Decision::Conflict(choice) => format!("conflict:{}", choice.as_str()),
        }
    }
}

/// Что сделано — для вывода CLI, журнала и будущих кнопок A5.
#[derive(Debug, Clone)]
pub struct DecisionReport {
    /// Относительный путь оригинала (папка проекта).
    pub orig_rel: String,
    /// Относительный путь образа (workspace), каким он стал после решения.
    pub anon_rel: String,
    /// Итоговый статус записи реестра.
    pub status: Status,
    /// Копия прежнего оригинала (нет у «Отклонить» и у «Взять новую версию»).
    pub backup: Option<PathBuf>,
    /// Штамп каталога копии (`YYYYMMDD-HHMMSS`): по нему «Вернуть» выбирает
    /// версию (A6.4, В-A6-4).
    pub stamp: Option<String>,
    /// sha256 того, что операция записала (восстановленный оригинал или новый
    /// образ): пользователь видит, что вернулось именно выбранное (A6.4).
    pub sha256: Option<String>,
    /// Анонимная копия варианта в `_conflicts` («Поручить агенту»).
    pub conflict_copy: Option<String>,
    /// Сообщение, положенное в очередь агенту.
    pub message: Option<Message>,
    /// Предупреждения пользователю (пути/метки, без значений — I8).
    pub warnings: Vec<String>,
}

impl DecisionReport {
    pub(super) fn new(row: &Artifact) -> DecisionReport {
        DecisionReport {
            orig_rel: row.orig_rel.clone(),
            anon_rel: row.anon_rel.clone(),
            status: row.status,
            backup: None,
            stamp: None,
            sha256: None,
            conflict_copy: None,
            message: None,
            warnings: Vec::new(),
        }
    }
}

/// Почему решение не выполнено. Текст — для пользователя: что случилось и что
/// делать (CLI печатает его как есть, код возврата 1).
#[derive(Debug)]
pub enum ResultsError {
    /// Нет записи реестра по этому пути.
    NotFound(String),
    /// Запись есть, но решать нечего (не `pending_accept`/`conflict`).
    WrongStatus {
        rel: String,
        status: Status,
    },
    /// Варианта нет в `.hds-agent\pending`.
    NoVariant(String),
    /// Оригинал изменился после создания образа — «Принять» нельзя.
    OriginalChanged(String),
    /// Правок агента нет — делегировать нечего.
    NothingToDelegate(String),
    /// Файл занят (Word/Excel): замена оригинала невозможна.
    Busy(PathBuf),
    /// Путь не является относительным путём внутри проекта.
    BadPath(String),
    /// Вид артефакта не допускает замены оригинала (текстовый образ).
    Kind(Kind),
    /// Копии нет в `.hds-agent\backup` (в том числе неизвестный `--stamp`).
    NoBackup {
        rel: String,
        stamp: Option<String>,
        /// Какие штампы есть — чтобы пользователь выбрал существующий.
        available: Vec<String>,
    },
    /// Операция неприменима к текущему статусу записи (`op`: `rebuild`/`relink`).
    NotApplicable {
        rel: String,
        status: Status,
        op: &'static str,
    },
    /// Образа нет в workspace — восстанавливать запись не из чего.
    NoImage(String),
    /// Маркер образа не наш: чужой проект, чужой `artifact_id` или его нет.
    BadMarker(String),
    /// Решение отменено (AG-23): замена оригинала откатана из копии, образ не
    /// пересоздан. `message` — что именно случилось (без значений из меток).
    RolledBack {
        rel: String,
        stamp: Option<String>,
        message: String,
    },
    Io(PathBuf, String),
    Registry(RegistryError),
    Mirror(MirrorError),
}

impl std::fmt::Display for ResultsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResultsError::NotFound(rel) => write!(
                f,
                "'{rel}': нет записи в реестре — документ не зеркалился (hds agent sync)"
            ),
            ResultsError::WrongStatus { rel, status } => {
                write!(f, "'{rel}': статус {}, решать нечего", status.as_str())?;
                match status {
                    Status::AgentChanged => {
                        write!(f, " — вариант ещё не собран, запустите hds agent sync")
                    }
                    Status::Conflict => write!(
                        f,
                        " — это конфликт: hds agent result conflict --choice agent|new|delegate"
                    ),
                    Status::Synced | Status::Accepted => {
                        write!(f, " — правок агента нет, документ синхронизирован")
                    }
                    _ => Ok(()),
                }
            }
            ResultsError::NoVariant(rel) => write!(
                f,
                "'{rel}': варианта нет в {SERVICE_DIR}\\pending — принимать нечего \
                 (запустите hds agent sync)"
            ),
            ResultsError::OriginalChanged(rel) => write!(
                f,
                "'{rel}': оригинал изменился после создания образа — принимайте через \
                 hds agent result conflict --choice agent (иначе правки пользователя \
                 потерялись бы без предупреждения)"
            ),
            ResultsError::NothingToDelegate(rel) => write!(
                f,
                "'{rel}': правок агента нет — делегировать нечего (образ совпадает с выпущенным)"
            ),
            ResultsError::Busy(path) => write!(
                f,
                "файл занят ({}): закройте его в Word/Excel и повторите — состояние не изменено",
                path.display()
            ),
            ResultsError::BadPath(rel) => write!(
                f,
                "'{rel}': нужен относительный путь внутри папки проекта (без '..' и диска)"
            ),
            ResultsError::Kind(kind) => write!(
                f,
                "вариант вида {} принять нельзя: оригинал такого формата агент не меняет \
                 (TR-7.3a) — используйте reject",
                kind.as_str()
            ),
            ResultsError::NoBackup {
                rel,
                stamp,
                available,
            } => {
                match stamp {
                    Some(stamp) => write!(
                        f,
                        "'{rel}': копии '{stamp}' нет в {SERVICE_DIR}\\{BACKUP_SUBDIR}"
                    )?,
                    None => write!(
                        f,
                        "'{rel}': копий в {SERVICE_DIR}\\{BACKUP_SUBDIR} нет — вернуть нечего \
                         (копия делается при «Принять»)"
                    )?,
                }
                if !available.is_empty() {
                    write!(f, " — доступны: {}", available.join(", "))?;
                }
                Ok(())
            }
            ResultsError::NotApplicable { rel, status, op } => match *op {
                "rebuild" => write!(
                    f,
                    "'{rel}': статус {} — «Пересоздать образ» можно только для orphan \
                     (образ удалён или оригинал заменён агентом)",
                    status.as_str()
                ),
                _ => write!(
                    f,
                    "'{rel}': статус {} — запись восстанавливают только из orphan/error \
                     (остальные обновляет hds agent sync)",
                    status.as_str()
                ),
            },
            ResultsError::NoImage(rel) => write!(
                f,
                "'{rel}': образа нет в workspace — восстанавливать запись не из чего \
                 (запустите hds agent sync)"
            ),
            ResultsError::BadMarker(rel) => write!(
                f,
                "'{rel}': маркер образа не наш (нужен hds-agent/<P>/<id> этого проекта) — \
                 запись не восстановлена"
            ),
            ResultsError::RolledBack {
                rel,
                stamp,
                message,
            } => {
                write!(f, "'{rel}': решение отменено")?;
                if let Some(stamp) = stamp {
                    write!(f, " (оригинал возвращён из копии {stamp})")?;
                }
                write!(f, " — образ не пересоздан: {message}")
            }
            ResultsError::Io(path, why) => write!(f, "{}: {why}", path.display()),
            ResultsError::Registry(err) => write!(f, "{err}"),
            ResultsError::Mirror(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for ResultsError {}

impl From<RegistryError> for ResultsError {
    fn from(err: RegistryError) -> ResultsError {
        ResultsError::Registry(err)
    }
}

impl From<MirrorError> for ResultsError {
    fn from(err: MirrorError) -> ResultsError {
        ResultsError::Mirror(err)
    }
}

/// Нормализовать путь из CLI: `a/b` и `a\b` — одно и то же, `..` запрещён.
pub fn normalize_rel(rel: &str) -> Result<String, ResultsError> {
    let parts = split_path(rel);
    if parts.is_empty() || parts.iter().any(|part| part == ".." || part.contains(':')) {
        return Err(ResultsError::BadPath(rel.to_string()));
    }
    Ok(parts.join(std::path::MAIN_SEPARATOR_STR))
}

/// Решение возможно только для записи, которая ждёт решения (TR-7.2).
pub(super) fn require_status(row: &Artifact, allowed: &[Status]) -> Result<(), ResultsError> {
    if allowed.contains(&row.status) {
        return Ok(());
    }
    Err(ResultsError::WrongStatus {
        rel: row.orig_rel.clone(),
        status: row.status,
    })
}

/// Заменить оригинал можно только у образа того же формата.
///
/// Текстовый образ (`*.pdf.md`, `*.pptx.md`, `*.mpp.md`) — только для чтения
/// (TR-7.3a/D22): подменить им pdf значило бы испортить документ.
pub(super) fn require_replaceable(row: &Artifact) -> Result<(), ResultsError> {
    match kind_for(&row.orig_rel) {
        Some(Kind::Image) => Ok(()),
        other => Err(ResultsError::Kind(other.unwrap_or(row.kind))),
    }
}

/// Вид сбоя для сообщения агенту (AG-23): без пути и текста ошибки — в
/// очереди только метки и безопасные слова (I8).
pub(super) fn failure_reason(cause: &ResultsError) -> &'static str {
    match cause {
        ResultsError::Mirror(MirrorError::Anonymizer(_)) => "воркер анонимизации",
        ResultsError::Mirror(MirrorError::Extractor(_)) => "воркер извлечения",
        ResultsError::Mirror(MirrorError::Registry(_)) | ResultsError::Registry(_) => {
            "реестр артефактов"
        }
        _ => "ввод-вывод",
    }
}

// Решения по вариантам и «Сравнить» (A5.4, TR-7.6): решения ничего не делают
// автоматически, конфликт всегда требует явного выбора.
impl<'a> Mirror<'a> {
    /// Принять решение по варианту документа (TR-7.6).
    ///
    /// `rel` — относительный путь **оригинала** в папке проекта (как в реестре;
    /// разделитель — платформы, `a/b` тоже принимается).
    pub fn decide(
        &mut self,
        rel: &str,
        decision: Decision,
    ) -> Result<DecisionReport, ResultsError> {
        let rel = normalize_rel(rel)?;
        let row = self
            .registry
            .by_orig(&rel)?
            .ok_or_else(|| ResultsError::NotFound(rel.clone()))?;
        let mut report = match decision {
            Decision::Accept => self.accept_variant(&row)?,
            Decision::Reject => self.reject_variant(&row)?,
            Decision::Conflict(choice) => self.resolve_conflict(&row, choice)?,
        };
        // В-A6-6: журнал решений — после успешного решения; сбой записи не
        // отменяет сделанное, но виден пользователю предупреждением.
        self.journal(&mut report, &decision.as_str(), None);
        Ok(report)
    }

    /// Ситуация 1: оригинал не менялся, вариант становится оригиналом.
    pub(super) fn accept_variant(
        &mut self,
        row: &Artifact,
    ) -> Result<DecisionReport, ResultsError> {
        require_status(row, &[Status::PendingAccept])?;
        require_replaceable(row)?;
        if !self.pending_path(&row.orig_rel).is_file() {
            return Err(ResultsError::NoVariant(row.orig_rel.clone()));
        }
        let original = self.project_root.join(rel_to_path(&row.orig_rel));
        let current = sha256_file(&original)
            .map_err(|e| ResultsError::Io(original.clone(), e.to_string()))?;
        if row.orig_sha256.as_deref() != Some(current.as_str()) {
            // Молча затирать правки пользователя нельзя — это конфликт.
            return Err(ResultsError::OriginalChanged(row.orig_rel.clone()));
        }
        let mut report = DecisionReport::new(row);
        self.replace_with_variant(row, &mut report)?;
        // AG-23: сбой пересборки образа после замены оригинала — откат из
        // копии и сообщение, а не «ошибка при уже заменённом файле».
        let anon_rel = match self.rebuild_image(row, Status::Accepted) {
            Ok(rel) => rel,
            Err(cause) => return Err(self.rollback_accept(row, &report, &cause)),
        };
        report.anon_rel = anon_rel;
        report.status = Status::Accepted;
        self.cleanup_decision(row);
        Ok(report)
    }

    /// Ситуация 4: вариант отбрасывается, образ возвращается к оригиналу.
    pub(super) fn reject_variant(
        &mut self,
        row: &Artifact,
    ) -> Result<DecisionReport, ResultsError> {
        require_status(
            row,
            &[
                Status::PendingAccept,
                Status::Conflict,
                Status::AgentChanged,
            ],
        )?;
        let mut report = DecisionReport::new(row);
        // Сначала образ, потом удаление: сбой воркера не должен стоить
        // пользователю последнего варианта (§3.4 журнала).
        let anon_rel = match self.rebuild_image(row, Status::Synced) {
            Ok(rel) => rel,
            Err(cause) => {
                // AG-23: ничего не изменено; агент получает след о сбое.
                self.note_failed(row, "отклонение", &cause);
                return Err(cause);
            }
        };
        report.anon_rel = anon_rel;
        report.status = Status::Synced;
        self.cleanup_decision(row);
        let text = format!(
            "изменения документа {} отклонены пользователем; образ восстановлен",
            report.anon_rel
        );
        self.notify(&mut report, MessageKind::DocumentRejected, text)?;
        Ok(report)
    }

    /// Ситуация 2: конфликт — три исхода, автоматически не делается ничего.
    pub(super) fn resolve_conflict(
        &mut self,
        row: &Artifact,
        choice: ConflictChoice,
    ) -> Result<DecisionReport, ResultsError> {
        require_status(row, &[Status::Conflict, Status::PendingAccept])?;
        let mut report = DecisionReport::new(row);
        match choice {
            ConflictChoice::Agent => {
                require_replaceable(row)?;
                if !self.pending_path(&row.orig_rel).is_file() {
                    return Err(ResultsError::NoVariant(row.orig_rel.clone()));
                }
                let original = self.project_root.join(rel_to_path(&row.orig_rel));
                let current = sha256_file(&original)
                    .map_err(|e| ResultsError::Io(original.clone(), e.to_string()))?;
                if row.orig_sha256.as_deref() != Some(current.as_str()) {
                    report.warnings.push(format!(
                        "правки оригинала после основания потеряны ({}): копия прежней \
                         версии — в {SERVICE_DIR}\\{BACKUP_SUBDIR}",
                        row.orig_rel
                    ));
                }
                self.replace_with_variant(row, &mut report)?;
                // AG-23: как «Принять» — сбой образа откатывает замену.
                let anon_rel = match self.rebuild_image(row, Status::Accepted) {
                    Ok(rel) => rel,
                    Err(cause) => return Err(self.rollback_accept(row, &report, &cause)),
                };
                report.anon_rel = anon_rel;
                report.status = Status::Accepted;
                self.cleanup_decision(row);
            }
            ConflictChoice::New => {
                let anon_rel = match self.rebuild_image(row, Status::Synced) {
                    Ok(rel) => rel,
                    Err(cause) => {
                        self.note_failed(row, "«взять новую версию»", &cause);
                        return Err(cause);
                    }
                };
                report.anon_rel = anon_rel;
                report.status = Status::Synced;
                self.cleanup_decision(row);
                let text = format!(
                    "документ обновлён пользователем; правки агента не приняты — образ \
                     пересоздан из новой версии ({})",
                    report.anon_rel
                );
                self.notify(&mut report, MessageKind::DocumentRejected, text)?;
            }
            ConflictChoice::Delegate => {
                let copy = self.copy_variant_to_conflicts(row)?;
                report.conflict_copy = Some(copy.clone());
                let anon_rel = match self.rebuild_image(row, Status::Synced) {
                    Ok(rel) => rel,
                    Err(cause) => {
                        // AG-23: копия в `_conflicts` без решения не нужна.
                        let _ = fs::remove_file(self.workspace.join(rel_to_path(&copy)));
                        self.note_failed(row, "перенос правок", &cause);
                        return Err(cause);
                    }
                };
                report.anon_rel = anon_rel;
                report.status = Status::Synced;
                self.cleanup_decision(row);
                let text = format!(
                    "документ обновлён; перенеси правки из {copy} в новую версию ({})",
                    report.anon_rel
                );
                self.notify(&mut report, MessageKind::ConflictDelegated, text)?;
            }
        }
        Ok(report)
    }

    /// backup → атомарная замена оригинала вариантом → статус `accepted`.
    ///
    /// Занятый файл (Word/Excel) — [`ResultsError::Busy`]: созданная копия
    /// откатывается, вариант и статус остаются как были (TR-7.6, случай 3).
    pub(super) fn replace_with_variant(
        &mut self,
        row: &Artifact,
        report: &mut DecisionReport,
    ) -> Result<(), ResultsError> {
        let original = self.project_root.join(rel_to_path(&row.orig_rel));
        let pending = self.pending_path(&row.orig_rel);
        let backup = self.backup_path(&row.orig_rel);
        copy_file(&original, &backup)?;
        match replace_file(&pending, &original) {
            Ok(()) => {}
            Err(CoreError::Io(err)) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                rollback_backup(&backup);
                return Err(ResultsError::Busy(original));
            }
            Err(err) => {
                rollback_backup(&backup);
                return Err(ResultsError::Io(original, err.to_string()));
            }
        }
        report.stamp = backup_stamp(&backup);
        report.backup = Some(backup);
        if !self
            .registry
            .set_status_by_orig(&row.orig_rel, Status::Accepted)?
        {
            return Err(ResultsError::NotFound(row.orig_rel.clone()));
        }
        Ok(())
    }

    /// Убрать вариант, основание и отчёт валидатора: после решения они не нужны.
    ///
    /// Отчёт (`<rel>.report.json`, A4.5) удаляется **до** чистки каталогов:
    /// иначе каталог, где остался только отчёт, не считался бы пустым.
    pub(super) fn cleanup_decision(&self, row: &Artifact) {
        let pending_root = self.project_root.join(SERVICE_DIR).join("pending");
        let pending = self.pending_path(&row.orig_rel);
        let _ = fs::remove_file(crate::validator::report_path(&pending));
        let _ = fs::remove_file(&pending);
        prune_under(&pending_root, pending.parent());
        let base_root = self.project_root.join(SERVICE_DIR).join("base");
        let base = self.base_path(&row.orig_rel);
        let _ = fs::remove_file(&base);
        let _ = fs::remove_file(self.image_map_path(&base));
        prune_under(&base_root, base.parent());
    }

    /// Анонимная копия варианта агента в `<P>\workspace\_conflicts\`.
    ///
    /// Копируется **образ** (в нём метки), а не вариант из `pending` (там
    /// реальные значения): `_conflicts` живёт в анонимной зоне, значения туда
    /// попадать не должны (I1/I8).
    pub(super) fn copy_variant_to_conflicts(
        &mut self,
        row: &Artifact,
    ) -> Result<String, ResultsError> {
        if row.anon_rel.is_empty() {
            return Err(ResultsError::NothingToDelegate(row.orig_rel.clone()));
        }
        let image = self.workspace.join(rel_to_path(&row.anon_rel));
        if !image.is_file() {
            return Err(ResultsError::NothingToDelegate(row.orig_rel.clone()));
        }
        let seen =
            sha256_file(&image).map_err(|e| ResultsError::Io(image.clone(), e.to_string()))?;
        let has_pending = self.pending_path(&row.orig_rel).is_file();
        if !has_pending && row.anon_sha256_issued.as_deref() == Some(seen.as_str()) {
            return Err(ResultsError::NothingToDelegate(row.orig_rel.clone()));
        }
        let name = split_path(&row.anon_rel).pop().unwrap_or_default();
        let (stem, ext) = split_name(&name);
        let dir = self.workspace.join(CONFLICTS_DIR);
        fs::create_dir_all(&dir).map_err(|e| ResultsError::Io(dir.clone(), e.to_string()))?;
        let mut rel = String::new();
        for n in 0..10_000u32 {
            let candidate = if n == 0 {
                format!("{stem}{CONFLICT_SUFFIX}{ext}")
            } else {
                format!("{stem}{CONFLICT_SUFFIX} ({}){ext}", n + 1)
            };
            if !dir.join(&candidate).exists() {
                rel = candidate;
                break;
            }
        }
        if rel.is_empty() {
            return Err(ResultsError::Io(
                dir,
                "нет свободного имени в _conflicts".to_string(),
            ));
        }
        copy_file(&image, &dir.join(&rel))?;
        Ok(format!("{CONFLICTS_DIR}{}{rel}", std::path::MAIN_SEPARATOR))
    }

    /// Отчёт «Сравнить»: метаданные, отчёт валидатора, построчный diff.
    ///
    /// Решения не принимает и ничего не меняет — только читает. Запись
    /// реестра ищется по относительному пути оригинала: панель «Результаты»
    /// показывает только то, что зеркало уже выпустило.
    pub fn compare(&mut self, rel: &str) -> Result<CompareReport, ResultsError> {
        let rel = normalize_rel(rel)?;
        let row = self
            .registry
            .by_orig(&rel)?
            .ok_or_else(|| ResultsError::NotFound(rel.clone()))?;
        let paths = variant_paths(&self.project_root, &row.orig_rel);
        let image = if row.anon_rel.is_empty() {
            PathBuf::new()
        } else {
            self.workspace.join(rel_to_path(&row.anon_rel))
        };
        let original_info = file_info(&paths.original);
        let variant_info = file_info(&paths.pending);
        // Diff строится по тексту: md/txt/xml читаются напрямую, docx/xlsx/
        // pdf/pptx — через `hds_extract` (тот же путь, что у валидатора).
        let mut diff_note = None;
        let (diff, diff_truncated) = match (
            crate::validator::read_text(&paths.original, self.extractor),
            crate::validator::read_text(&paths.pending, self.extractor),
        ) {
            (Ok(old), Ok(new)) => line_diff(&old, &new),
            (Err(e), _) => {
                diff_note = Some(format!("оригинал не прочитан: {e}"));
                (Vec::new(), false)
            }
            (_, Err(e)) => {
                diff_note = Some(format!("вариант не прочитан: {e}"));
                (Vec::new(), false)
            }
        };
        let identical = matches!(
            (&original_info.sha256, &variant_info.sha256),
            (Some(a), Some(b)) if a == b
        );
        Ok(CompareReport {
            rel: row.orig_rel.clone(),
            anon_rel: row.anon_rel.clone(),
            kind: row.kind,
            status: row.status,
            original: original_info,
            variant: variant_info,
            base: file_info(&paths.base),
            image: file_info(&image),
            report: crate::validator::Report::read(&paths.pending),
            identical,
            diff,
            diff_truncated,
            diff_note,
        })
    }
}
