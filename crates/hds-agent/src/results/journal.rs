//! Очередь сообщений агенту и журнал решений.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 12»: часть бывшего `results.rs` —
//! [`MessageKind`]/[`Message`] и очередь `.hds-agent\messages.jsonl`
//! (`read_queue`, `queue_prompt`, `mark_delivered`), `append_message`,
//! журнал решений `.hds-agent\decisions.jsonl` ([`DecisionEntry`],
//! `append_decision`) и методы `Mirror::journal`/`notify`/`note_failed`.
//! Формат записей и ротация не менялись.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use hds_core::timefmt::now_epoch;
use serde::{Deserialize, Serialize};

use crate::mirror::Mirror;
use crate::registry_db::Artifact;

use super::backup::acquire_file_lock;
use super::decide::failure_reason;
use super::{DecisionReport, ResultsError, SERVICE_DIR};

/// Очередь сообщений агенту внутри [`SERVICE_DIR`] (решение В-6).
pub const MESSAGES_FILE: &str = "messages.jsonl";

/// Журнал решений `.hds-agent\decisions.jsonl` (В-A6-6).
pub const DECISIONS_FILE: &str = "decisions.jsonl";

/// Ротация журнала решений: больше этого — в `decisions.jsonl.1` (В-A6-6).
pub const DECISIONS_ROTATE_BYTES: u64 = 1024 * 1024;

/// Вид сообщения агенту (очередь `.hds-agent\messages.jsonl`, В-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// Правки не приняты, образ восстановлен/пересоздан из оригинала.
    DocumentRejected,
    /// Документ обновлён пользователем, правки переносить из `_conflicts`.
    ConflictDelegated,
    /// Метки склеены пользователем: младшие теперь обозначаются старшей (A5.5).
    LabelsMerged,
    /// Склейка меток отменена: метки снова самостоятельные (A5.5).
    LabelsUnmerged,
    /// Решение не выполнено (AG-23): замена откатана или вариант сохранён —
    /// агент должен знать, что образ не пересоздан.
    DecisionFailed,
}

impl MessageKind {
    /// Строка для БД/журнала и тестов.
    pub fn as_str(self) -> &'static str {
        match self {
            MessageKind::DocumentRejected => "document_rejected",
            MessageKind::ConflictDelegated => "conflict_delegated",
            MessageKind::LabelsMerged => "labels_merged",
            MessageKind::LabelsUnmerged => "labels_unmerged",
            MessageKind::DecisionFailed => "decision_failed",
        }
    }

    /// Разбор строки из очереди (A5 будет доставлять эти же записи).
    pub fn parse(s: &str) -> Option<MessageKind> {
        match s.trim() {
            "document_rejected" => Some(MessageKind::DocumentRejected),
            "conflict_delegated" => Some(MessageKind::ConflictDelegated),
            "labels_merged" => Some(MessageKind::LabelsMerged),
            "labels_unmerged" => Some(MessageKind::LabelsUnmerged),
            "decision_failed" => Some(MessageKind::DecisionFailed),
            _ => None,
        }
    }
}

/// Запись очереди сообщений агенту (В-6): по строке JSON на событие.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Unix-время (секунды с дробной частью).
    pub ts: f64,
    /// Вид события.
    pub kind: MessageKind,
    /// Относительный путь **образа** (метки, без значений — I8).
    pub rel: String,
    /// Текст для агента: путь и метки, без значений (I8).
    pub text: String,
}

/// Файл «доставленные сообщения»: очередь не удаляется, а переезжает сюда
/// (аудит решений, AG-20).
pub const DELIVERED_FILE: &str = "messages.delivered.jsonl";

/// Прочитать очередь сообщений агенту (`.hds-agent\messages.jsonl`).
///
/// **AG-20.** Очередь писалась (`decide`, склейки меток), но её никто не читал:
/// агент не узнавал ни об отклонённых правках, ни о перенесённых метках.
/// Битые строки пропускаются — очередь не должна ломать старт сессии.
pub fn read_queue(project_root: &Path) -> Vec<Message> {
    let path = project_root.join(SERVICE_DIR).join(MESSAGES_FILE);
    std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Message>(line).ok())
        .collect()
}

/// Пометить очередь доставленной: строки переезжают в
/// `.hds-agent\messages.delivered.jsonl`, очередь очищается.
///
/// Так сообщение не повторится в следующем ходе (`initialMessages` передаются
/// только при открытии сессии), но останется в зоне пользователя для аудита.
pub fn mark_delivered(project_root: &Path) -> Result<(), ResultsError> {
    let dir = project_root.join(SERVICE_DIR);
    let queue = dir.join(MESSAGES_FILE);
    let delivered = dir.join(DELIVERED_FILE);
    let text = match std::fs::read_to_string(&queue) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(ResultsError::Io(queue, e.to_string())),
    };
    if text.trim().is_empty() {
        let _ = std::fs::remove_file(&queue);
        return Ok(());
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&delivered)
        .map_err(|e| ResultsError::Io(delivered.clone(), e.to_string()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| ResultsError::Io(delivered, e.to_string()))?;
    fs::remove_file(&queue).map_err(|e| ResultsError::Io(queue, e.to_string()))
}

/// Текст реплики для агента из очереди: заголовок + строки сообщений.
///
/// В сообщениях только метки и пути (I8), значения не добавляются. `None` —
/// очередь пуста (передавать агенту нечего).
pub fn queue_prompt(messages: &[Message]) -> Option<String> {
    if messages.is_empty() {
        return None;
    }
    let mut out =
        String::from("Служебные сообщения от пользователя (после его последнего запроса):\n");
    for message in messages {
        out.push_str("- ");
        out.push_str(&message.text);
        out.push('\n');
    }
    out.push_str(
        "Учти их в работе: если документ отклонён или заменён — не считай свой образ \
         актуальным; если метки склеены — используй старшую.\n",
    );
    Some(out)
}

/// Дописать сообщение агенту в `.hds-agent\messages.jsonl` (В-6, A5.5).
///
/// Очередь общая для решений по документам и для склеек меток: у меток
/// `rel` пустой, текст — только метки («метки [PERSON_5] теперь обозначаются
/// [PERSON_3]»), значений в нём быть не должно (I8).
pub fn append_message(
    project_root: &Path,
    kind: MessageKind,
    rel: &str,
    text: String,
) -> Result<Message, ResultsError> {
    let message = Message {
        ts: now_epoch(),
        kind,
        rel: rel.to_string(),
        text,
    };
    let dir = project_root.join(SERVICE_DIR);
    fs::create_dir_all(&dir).map_err(|e| ResultsError::Io(dir.clone(), e.to_string()))?;
    let path = dir.join(MESSAGES_FILE);
    let mut line = serde_json::to_string(&message)
        .map_err(|e| ResultsError::Io(path.clone(), e.to_string()))?;
    line.push('\n');
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| ResultsError::Io(path.clone(), e.to_string()))?;
    file.write_all(line.as_bytes())
        .map_err(|e| ResultsError::Io(path, e.to_string()))?;
    Ok(message)
}

/// Запись журнала решений `.hds-agent\decisions.jsonl` (В-A6-6).
///
/// Только пути, статусы и числа (I8): значений из базы меток тут быть не может
/// по построению — все поля собираются из реестра и путей.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionEntry {
    /// Unix-время записи.
    pub ts: f64,
    /// `accept`, `reject`, `conflict:*`, `restore`, `rebuild`, `relink`.
    pub action: String,
    /// Относительный путь оригинала.
    pub orig_rel: String,
    /// Штамп использованной копии (restore / accept / conflict:agent).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stamp: Option<String>,
    /// Итоговый статус записи реестра.
    pub status: String,
    /// Относительный путь образа после операции.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Числовой довесок (`sha256=…`, `artifact_id=…`) — без значений (I8).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<String>,
}

/// Дописать строку в `.hds-agent\decisions.jsonl` с ротацией при 1 МБ.
///
/// Ротация — как у `sync.log` (`LOG_ROTATE_BYTES`): прежний файл уезжает в
/// `decisions.jsonl.1` и заменяет его. Неудача записи не должна отменять само
/// решение: вызывающий превращает её в предупреждение.
pub fn append_decision(project_root: &Path, entry: &DecisionEntry) -> Result<(), ResultsError> {
    let dir = project_root.join(SERVICE_DIR);
    fs::create_dir_all(&dir).map_err(|e| ResultsError::Io(dir.clone(), e.to_string()))?;
    let path = dir.join(DECISIONS_FILE);
    // AG6-04: ротация под коротким lock-файлом. Два процесса (вкладка + CLI)
    // иначе могли одновременно увидеть размер > 1 МБ: один переименовывал
    // журнал, второй успевал удалить свежий `.1` — до 1 МБ аудита терялось.
    let lock = acquire_file_lock(&path.with_extension("lock"), Duration::from_millis(1500));
    let too_big = fs::metadata(&path)
        .map(|meta| meta.len() > DECISIONS_ROTATE_BYTES)
        .unwrap_or(false);
    if too_big && lock.is_some() {
        let rotated = PathBuf::from(format!("{}.1", path.display()));
        // `.1` заменяется целиком; при занятом файле пробуем ещё раз после удаления.
        if fs::rename(&path, &rotated).is_err() {
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&path, &rotated);
        }
    }
    let mut line =
        serde_json::to_string(entry).map_err(|e| ResultsError::Io(path.clone(), e.to_string()))?;
    line.push('\n');
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| ResultsError::Io(path.clone(), e.to_string()))?;
    file.write_all(line.as_bytes())
        .map_err(|e| ResultsError::Io(path, e.to_string()))
}

impl<'a> Mirror<'a> {
    /// Дописать операцию в `.hds-agent\decisions.jsonl` (В-A6-6).
    ///
    /// Ошибка журнала — предупреждение в отчёте, а не отказ: решение уже
    /// выполнено, и откатывать его из-за журнала нельзя.
    pub(super) fn journal(&self, report: &mut DecisionReport, action: &str, extra: Option<String>) {
        let entry = DecisionEntry {
            ts: now_epoch(),
            action: action.to_string(),
            orig_rel: report.orig_rel.clone(),
            stamp: report.stamp.clone(),
            status: report.status.as_str().to_string(),
            image: match report.anon_rel.is_empty() {
                true => None,
                false => Some(report.anon_rel.clone()),
            },
            extra,
        };
        if let Err(e) = append_decision(&self.project_root, &entry) {
            report
                .warnings
                .push(format!("журнал решений не записан: {e}"));
        }
    }

    /// След агенту, что решение не выполнено (AG-23: reject/конфликт).
    ///
    /// В очередь — только метки, путь образа и вид сбоя: текст ошибки может
    /// содержать путь с именем файла пользователя (I8).
    pub(super) fn note_failed(&self, row: &Artifact, action: &str, cause: &ResultsError) {
        let text = format!(
            "{action} не выполнено: образ не пересоздан ({}); вариант и статус не изменены",
            failure_reason(cause)
        );
        let _ = append_message(
            &self.project_root,
            MessageKind::DecisionFailed,
            &row.anon_rel,
            text,
        );
    }

    pub(super) fn notify(
        &self,
        report: &mut DecisionReport,
        kind: MessageKind,
        text: String,
    ) -> Result<(), ResultsError> {
        let message = append_message(&self.project_root, kind, &report.anon_rel, text)?;
        report.message = Some(message);
        Ok(())
    }
}
