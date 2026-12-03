//! Результаты агентской работы: решения, копии и журнал.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 12»: бывший один файл `results.rs`
//! (3106 строк) разрезан по назначению — [`decide`] (решения по вариантам:
//! принять/отклонить/конфликт, `ResultsError`), [`backup`] (копии прежних
//! версий, откат, «Пересоздать образ», relink, пересборка образов после склейки
//! меток), [`journal`] (очередь сообщений агенту и журнал решений). Здесь —
//! общие типы результатов (`VariantPaths`, `RefreshReport`, `CompareReport`),
//! пути `.hds-agent`, лимиты diff и тесты.
//!
//! Публичный API (`hds_agent::results::…`) не изменился: всё, что было `pub`,
//! реэкспортировано ниже.

mod backup;
mod decide;
mod journal;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::mirror::{rel_to_path, sha256_file};
use crate::registry_db::{Kind, Status};

#[cfg(test)]
use crate::mirror::Mirror;

pub use backup::{backup_stamp, BackupCopy};
pub use decide::{normalize_rel, ConflictChoice, Decision, DecisionReport, ResultsError};
pub use journal::{
    append_decision, append_message, mark_delivered, queue_prompt, read_queue, DecisionEntry,
    Message, MessageKind, DECISIONS_FILE, DECISIONS_ROTATE_BYTES, DELIVERED_FILE, MESSAGES_FILE,
};

/// Служебный каталог проекта (TR-7.1): не зеркалится и не индексируется.
pub const SERVICE_DIR: &str = ".hds-agent";

/// Копии прежних версий оригиналов: подкаталог [`SERVICE_DIR`] (TR-7.6).
pub const BACKUP_SUBDIR: &str = "backup";

/// Каталог workspace для вариантов при конфликте (TR-7.1/7.6).
pub const CONFLICTS_DIR: &str = "_conflicts";

/// Суффикс анонимной копии варианта агента в [`CONFLICTS_DIR`].
pub const CONFLICT_SUFFIX: &str = " (вариант агента)";

/// «Сравнить» (A5.4, В-A5-4): сколько строк diff отдаём вкладке.
pub const DIFF_MAX_LINES: usize = 200;

/// «Сравнить»: потолок символов в diff (панель не должна получать мегабайты).
pub const DIFF_MAX_CHARS: usize = 2000;

/// Сколько строк каждой стороны участвует в diff (защита от гигантских файлов).
pub const DIFF_SCAN_LINES: usize = 400;

/// Потолок длины одной строки diff.
pub const DIFF_LINE_CHARS: usize = 200;

/// Пути варианта и основания документа (A5.4).
///
/// Вкладка «Агент» не склеивает `.hds-agent\pending\…` сама: правило §5
/// «статусы и пути — только из ядра». Свободная функция, потому что панели
/// «Результаты» пути нужны без зеркала (воркеры для этого не поднимаются).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantPaths {
    /// Оригинал в папке проекта.
    pub original: PathBuf,
    /// Вариант агента: `.hds-agent\pending\<rel>`.
    pub pending: PathBuf,
    /// Снимок основания: `.hds-agent\base\<rel>`.
    pub base: PathBuf,
    /// Отчёт валидатора рядом с вариантом: `<rel>.report.json`.
    pub report: PathBuf,
}

/// Пути варианта и основания для относительного пути оригинала.
pub fn variant_paths(project_root: &Path, orig_rel: &str) -> VariantPaths {
    let service = project_root.join(SERVICE_DIR);
    let tail = rel_to_path(orig_rel);
    let pending = service.join("pending").join(&tail);
    VariantPaths {
        original: project_root.join(&tail),
        report: crate::validator::report_path(&pending),
        base: service.join("base").join(tail),
        pending,
    }
}

/// Образ, пересозданный после склейки меток (A5.5).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RebuiltImage {
    /// Относительный путь оригинала (папка проекта).
    pub rel: String,
    /// Относительный путь образа (workspace).
    pub anon_rel: String,
    pub status: Status,
}

/// Итог пересборки образов после склейки/разъединения меток (A5.5).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RefreshReport {
    pub rebuilt: Vec<RebuiltImage>,
    /// Оригиналы, которые не пересобирались: вариант, конфликт или правка
    /// агента — пересборка потеряла бы их (В-A5.5-5).
    pub skipped: Vec<String>,
}

impl RefreshReport {
    /// Ситуации, в которых пересборка безопасна: образ совпадает с тем, что
    /// выпустило зеркало, и варианта в `pending` нет.
    pub(super) fn rebuildable(status: Status) -> bool {
        matches!(status, Status::Synced | Status::Accepted)
    }
}

/// Одна сторона сравнения: путь, наличие, размер, sha256 и время изменения.
#[derive(Debug, Clone, Serialize)]
pub struct FileInfo {
    /// Абсолютный путь (зона пользователя: папка проекта/workspace).
    pub path: String,
    pub exists: bool,
    pub size: Option<u64>,
    pub sha256: Option<String>,
    /// Unix-время изменения (секунды с дробной частью).
    pub mtime: Option<f64>,
}

/// Отчёт «Сравнить» (TR-7.6, В-A5-4): метаданные обеих сторон, отчёт
/// валидатора (TR-7.8) и текстовый diff в пределах [`DIFF_MAX_LINES`] /
/// [`DIFF_MAX_CHARS`].
///
/// Word-compare и ячеечный diff xlsx — фаза 2 (долг §4.2 п.7). Здесь документ
/// читается через `hds_extract` и сравнивается построчно: для панели этого
/// достаточно, чтобы увидеть, что именно изменил агент.
#[derive(Debug, Clone, Serialize)]
pub struct CompareReport {
    pub rel: String,
    pub anon_rel: String,
    pub kind: Kind,
    pub status: Status,
    /// Оригинал в папке проекта.
    pub original: FileInfo,
    /// Вариант агента в `.hds-agent\pending`.
    pub variant: FileInfo,
    /// Снимок основания.
    pub base: FileInfo,
    /// Образ в workspace (то, что видит агент).
    pub image: FileInfo,
    /// Отчёт валидатора рядом с вариантом (`None` — отчёта нет).
    pub report: Option<crate::validator::Report>,
    /// Совпадает ли содержимое оригинала и варианта (sha256).
    pub identical: bool,
    /// Построчный diff: `"  "` — общая строка, `"- "` — было, `"+ "` — стало.
    pub diff: Vec<String>,
    /// Diff обрезан лимитом (вкладка подписывает «показано N строк»).
    pub diff_truncated: bool,
    /// Почему diff пуст (файл не читается, формата нет в `hds_extract`).
    pub diff_note: Option<String>,
}

/// Есть ли в тексте хотя бы одна из меток набора (`[PERSON_1|дат]` = `[PERSON_1]`).
///
/// Сравниваются части метки (`hds_core::labels`), а не строки: падежный
/// суффикс — не другая сущность (та же грабля, что у валидатора, A4.5).
pub(super) fn mentions_any(text: &str, targets: &BTreeSet<(String, u32)>) -> bool {
    hds_core::labels::find_labels(text)
        .iter()
        .filter_map(|token| hds_core::labels::label_parts(token))
        .any(|(kind, n, _gram)| targets.contains(&(kind, n)))
}

/// Метаданные файла: путь, наличие, размер, sha256, время изменения.
pub(super) fn file_info(path: &Path) -> FileInfo {
    let meta = fs::metadata(path).ok();
    FileInfo {
        path: path.display().to_string(),
        exists: meta.is_some(),
        size: meta.as_ref().map(|m| m.len()),
        sha256: if path.is_file() {
            sha256_file(path).ok()
        } else {
            None
        },
        mtime: meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64()),
    }
}

/// Строки одной стороны diff: обрезка по [`DIFF_SCAN_LINES`] и
/// [`DIFF_LINE_CHARS`]; `true` — текст пришлось обрезать.
pub(super) fn diff_lines(text: &str) -> (Vec<String>, bool) {
    let mut lines: Vec<String> = text
        .lines()
        .take(DIFF_SCAN_LINES)
        .map(|line| clip_chars(line, DIFF_LINE_CHARS))
        .collect();
    let more = text.lines().count() > DIFF_SCAN_LINES;
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    (lines, more)
}

/// Строка не длиннее `max` символов (`…` вместо хвоста).
pub(super) fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Построчный diff (LCS) с жёсткими лимитами: строк ≤ [`DIFF_MAX_LINES`],
/// символов ≤ [`DIFF_MAX_CHARS`]. Одинаковый текст — пустой diff.
pub(super) fn line_diff(old: &str, new: &str) -> (Vec<String>, bool) {
    if old == new {
        return (Vec::new(), false);
    }
    let (a, a_more) = diff_lines(old);
    let (b, b_more) = diff_lines(new);
    let mut truncated = a_more || b_more;
    let (n, m) = (a.len(), b.len());
    // LCS по строкам: 400×400 в худшем случае — это 160 тыс. ячеек, дешевле
    // любого внешнего diff и без новых зависимостей.
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut chars = 0usize;
    let (mut i, mut j) = (0usize, 0usize);
    while i < n || j < m {
        let prefix;
        let mut take_a = false;
        let mut take_b = false;
        if i < n && j < m && a[i] == b[j] {
            prefix = "  ";
            take_a = true;
            take_b = true;
        } else if j >= m || (i < n && dp[i + 1][j] >= dp[i][j + 1]) {
            prefix = "- ";
            take_a = true;
        } else {
            prefix = "+ ";
            take_b = true;
        }
        let line = if take_a { a[i].clone() } else { b[j].clone() };
        if take_a {
            i += 1;
        }
        if take_b {
            j += 1;
        }
        let cost = line.chars().count() + prefix.len();
        if out.len() >= DIFF_MAX_LINES || chars + cost > DIFF_MAX_CHARS {
            truncated = true;
            break;
        }
        chars += cost;
        out.push(format!("{prefix}{line}"));
    }
    (out, truncated)
}

#[cfg(test)]
mod tests {
    //! Четыре ситуации TR-7.6 на копиях: приём, отклонение, три исхода
    //! конфликта и занятый файл. Воркеры — поддельные (`crate::mirror::tests`),
    //! поэтому проверяется логика решений, а не NER.
    use super::*;
    use crate::mirror::tests::{fast, FakeAnon, FakeExtractor, Stand};
    use crate::registry_db::ArtifactRegistry;

    /// AG-20: очередь сообщений читается и после доставки переезжает в
    /// `messages.delivered.jsonl` (повторно агенту не придёт, но останется
    /// для аудита — только метки и пути, I8).
    #[test]
    fn queue_is_read_and_moved_to_delivered() {
        let stand = Stand::new("queue");
        assert!(read_queue(&stand.project).is_empty(), "пустой очереди нет");
        let message = append_message(
            &stand.project,
            MessageKind::DocumentRejected,
            "Протоколы\\[DOC_1].docx",
            "изменения документа [DOC_1] отклонены пользователем".to_string(),
        )
        .expect("очередь");
        // `ts` — f64 из JSON: парсер serde_json может отличаться на 1 ulp от
        // исходного значения, поэтому время сверяем с допуском, а остальные
        // поля записи — точно (иначе тест «мигает» раз в сотню прогонов).
        let queued = read_queue(&stand.project);
        assert_eq!(queued.len(), 1, "одна запись в очереди");
        assert_eq!(queued[0].kind, message.kind);
        assert_eq!(queued[0].rel, message.rel);
        assert_eq!(queued[0].text, message.text);
        assert!(
            (queued[0].ts - message.ts).abs() < 1e-3,
            "время записи: {} vs {}",
            queued[0].ts,
            message.ts
        );
        let prompt = queue_prompt(&read_queue(&stand.project)).expect("текст для агента");
        assert!(prompt.contains("[DOC_1]"), "{prompt}");
        mark_delivered(&stand.project).expect("доставлено");
        assert!(
            read_queue(&stand.project).is_empty(),
            "очередь очищена после доставки"
        );
        let delivered =
            std::fs::read_to_string(stand.project.join(SERVICE_DIR).join(DELIVERED_FILE))
                .expect("журнал доставки");
        assert!(delivered.contains("[DOC_1]"), "{delivered}");
        let _ = std::fs::remove_dir_all(&stand.root);
    }

    /// Стенд с собранным вариантом: образ выпущен, агент его правит, второй
    /// проход кладёт вариант в `.hds-agent\pending` и снимок основания.
    fn stand_with_variant(tag: &str) -> (Stand, FakeAnon, FakeExtractor) {
        let stand = Stand::new(tag);
        stand.write(&rel(), "Контакт: Иванов Иван\n");
        let mut anon = FakeAnon::default();
        let mut ext = FakeExtractor::default();
        assert_eq!(stand.run(&mut anon, &mut ext, 200).created, 1);
        stand.write_ws(&anon_rel(), "Контакт: [PERSON_1] — правка агента\n");
        let report = stand.run(&mut anon, &mut ext, 200);
        assert_eq!(report.variants, 1, "вариант должен быть собран: {report:?}");
        (stand, anon, ext)
    }

    /// Решение через `Mirror::decide` — так же, как это делает CLI.
    fn decide(
        stand: &Stand,
        anon: &mut FakeAnon,
        ext: &mut FakeExtractor,
        decision: Decision,
    ) -> Result<DecisionReport, ResultsError> {
        let registry = ArtifactRegistry::open(&stand.db).unwrap();
        let mut mirror = Mirror::new(
            "P0001",
            &stand.project,
            &stand.workspace,
            &registry,
            anon,
            ext,
            fast(),
            200,
        );
        mirror.decide(&rel(), decision)
    }

    /// Оригинал в подкаталоге (разделитель платформы — как в реестре).
    fn rel() -> String {
        format!(
            "06 Переписка{}Письмо Иванов Иван.md",
            std::path::MAIN_SEPARATOR
        )
    }

    /// Образ того же документа: имя с меткой, без значений.
    fn anon_rel() -> String {
        format!(
            "06 Переписка{}Письмо [PERSON_1].md",
            std::path::MAIN_SEPARATOR
        )
    }

    fn service(stand: &Stand, sub: &str) -> PathBuf {
        stand.project.join(SERVICE_DIR).join(sub)
    }

    fn messages(stand: &Stand) -> String {
        fs::read_to_string(service(stand, MESSAGES_FILE)).unwrap_or_default()
    }

    /// Ситуация 1: оригинал = вариант, backup хранит прежнюю версию, образ
    /// пересоздан из нового оригинала, pending и основание убраны.
    #[test]
    fn accept_replaces_original_with_variant_and_rebuilds_image() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-accept");
        let report = decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        assert_eq!(report.status, Status::Accepted);
        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            "Контакт: Иванов Иван — правка агента\n",
            "оригинал заменён деанонимизированным вариантом"
        );
        let backup = report.backup.clone().expect("backup обязателен");
        assert!(backup.is_file(), "{}", backup.display());
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "Контакт: Иванов Иван\n"
        );
        assert!(
            backup.starts_with(service(&stand, BACKUP_SUBDIR)),
            "{}",
            backup.display()
        );

        // Образ пересоздан из нового оригинала: метка и правка, маркера в тексте нет.
        let image = stand.image(&anon_rel());
        assert!(image.contains("[PERSON_1] — правка агента"), "{image}");
        assert!(image.starts_with("<!-- hds-agent/P0001/"), "{image}");
        assert!(!image.contains("Иванов Иван"), "{image}");

        assert!(!service(&stand, "pending").join(rel()).exists());
        assert!(!service(&stand, "base").join(rel()).exists());
        assert!(!service(&stand, "base")
            .join(format!("{}.images.json", rel()))
            .exists());

        let registry = stand.registry();
        let row = registry.by_orig(&rel()).unwrap().unwrap();
        let orig_sha = sha256_file(&stand.project.join(rel())).unwrap();
        let image_sha = sha256_file(&stand.workspace.join(anon_rel())).unwrap();
        assert_eq!(row.status, Status::Accepted);
        assert_eq!(row.orig_sha256.as_deref(), Some(orig_sha.as_str()));
        assert_eq!(row.anon_sha256_issued.as_deref(), Some(image_sha.as_str()));
        assert_eq!(row.anon_sha256_seen.as_deref(), Some(image_sha.as_str()));
        assert!(registry.list_pending().unwrap().is_empty());
        drop(registry);

        // Критерий A4.4: повторный проход — 0 изменений.
        assert_eq!(stand.run(&mut anon, &mut ext, 200).changes(), 0);
        assert!(!service(&stand, MESSAGES_FILE).exists(), "приём молчаливый");
    }

    /// AG-23: сбой пересборки образа после замены оригинала — оригинал
    /// возвращается из копии, статус прежний, агенту — `decision_failed`.
    #[test]
    fn accept_rolls_back_when_rebuild_fails() {
        let (stand, mut anon, mut ext) = stand_with_variant("a66-rollback");
        // Воркер падает на пересборке образа: вход — файл проекта.
        anon.fail_on = Some("Письмо Иванов Иван.md".to_string());
        let err =
            decide(&stand, &mut anon, &mut ext, Decision::Accept).expect_err("образ не пересоздан");
        assert!(
            matches!(err, ResultsError::RolledBack { .. }),
            "ожидался RolledBack: {err}"
        );

        // Оригинал — прежняя версия (замена откатана), вариант и статус на месте.
        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            "Контакт: Иванов Иван\n"
        );
        assert!(
            service(&stand, "pending").join(rel()).is_file(),
            "вариант цел"
        );
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::PendingAccept
        );
        assert!(
            !service(&stand, BACKUP_SUBDIR).exists(),
            "пустой каталог копий прибран"
        );

        // Агенту — след без значений (I8).
        let messages = messages(&stand);
        assert!(messages.contains("decision_failed"), "{messages}");
        assert!(messages.contains("образ не пересоздан"), "{messages}");
        assert!(!messages.contains("Иванов Иван"), "I8: {messages}");
    }

    /// AG-23: «Отклонить» при сбое образа ничего не меняет, но оставляет след.
    #[test]
    fn reject_failure_keeps_variant_and_notes_agent() {
        let (stand, mut anon, mut ext) = stand_with_variant("a66-reject-fail");
        anon.fail_on = Some("Письмо Иванов Иван.md".to_string());
        let err =
            decide(&stand, &mut anon, &mut ext, Decision::Reject).expect_err("образ не пересоздан");
        assert!(matches!(err, ResultsError::Mirror(_)), "{err}");

        assert!(
            service(&stand, "pending").join(rel()).is_file(),
            "вариант цел"
        );
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::PendingAccept
        );
        let messages = messages(&stand);
        assert!(messages.contains("decision_failed"), "{messages}");
        assert!(messages.contains("отклонение"), "{messages}");
        assert!(!messages.contains("Иванов Иван"), "I8: {messages}");
        assert_eq!(
            MessageKind::parse("decision_failed"),
            Some(MessageKind::DecisionFailed)
        );
    }

    /// Принятый артефакт живёт дальше: правка пользователя обновляет образ,
    /// новая правка агента снова даёт вариант (статус `accepted` не «замирает»).
    #[test]
    fn accepted_artifact_keeps_being_mirrored() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-accepted-live");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");

        stand.write(&rel(), "Контакт: Петров Пётр\n");
        let report = stand.run(&mut anon, &mut ext, 200);
        assert_eq!(report.updated, 1, "{report:?}");
        let image = stand.image(&anon_rel());
        assert!(image.contains("[PERSON_2]"), "{image}");

        stand.write_ws(
            &anon_rel(),
            "<!-- hds-agent/P0001/1 -->\nКонтакт: [PERSON_2] — вторая правка\n",
        );
        let report = stand.run(&mut anon, &mut ext, 200);
        assert_eq!(report.variants, 1, "{report:?}");
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::PendingAccept
        );
    }

    /// Ситуация 2: «Принять» при изменившемся оригинале запрещено — иначе
    /// правки пользователя потерялись бы молча.
    #[test]
    fn accept_refuses_when_original_changed_after_base() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-stale");
        stand.write(&rel(), "Контакт: Петров Пётр — правка пользователя\n");
        assert_eq!(
            stand.run(&mut anon, &mut ext, 200).conflicts,
            1,
            "прямой проход фиксирует конфликт"
        );

        let err = decide(&stand, &mut anon, &mut ext, Decision::Accept).expect_err("нельзя");
        match &err {
            ResultsError::WrongStatus { status, .. } => assert_eq!(*status, Status::Conflict),
            other => panic!("ожидался конфликт, получено: {other}"),
        }
        assert!(err.to_string().contains("conflict"), "{err}");
        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            "Контакт: Петров Пётр — правка пользователя\n"
        );
        assert!(service(&stand, "pending").join(rel()).is_file());
    }

    /// Ситуация 2, исход «оставить вариант агента»: оригинал заменяется, но с
    /// backup и предупреждением о потере правок.
    #[test]
    fn conflict_agent_choice_replaces_original_and_warns() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-conflict-agent");
        stand.write(&rel(), "Контакт: Петров Пётр — правка пользователя\n");
        assert_eq!(stand.run(&mut anon, &mut ext, 200).conflicts, 1);

        let report = decide(
            &stand,
            &mut anon,
            &mut ext,
            Decision::Conflict(ConflictChoice::Agent),
        )
        .expect("оставить вариант");
        assert_eq!(report.status, Status::Accepted);
        assert!(
            !report.warnings.is_empty(),
            "потеря правок должна быть предупреждена"
        );
        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            "Контакт: Иванов Иван — правка агента\n"
        );
        // backup хранит именно версию пользователя — она перезаписана.
        let backup = report.backup.expect("backup обязателен");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "Контакт: Петров Пётр — правка пользователя\n"
        );
        assert!(!service(&stand, "pending").join(rel()).exists());
        assert!(!service(&stand, "base").join(rel()).exists());
        assert!(stand.image(&anon_rel()).contains("[PERSON_1]"));
        assert_eq!(stand.run(&mut anon, &mut ext, 200).changes(), 0);
    }

    /// Ситуация 2, исход «взять новую версию»: оригинал не трогается, образ —
    /// из новой официальной версии, агент получает сообщение с меткой.
    #[test]
    fn conflict_new_takes_official_version_and_notifies_agent() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-conflict-new");
        stand.write(&rel(), "Контакт: Петров Пётр — правка пользователя\n");
        assert_eq!(stand.run(&mut anon, &mut ext, 200).conflicts, 1);

        let report = decide(
            &stand,
            &mut anon,
            &mut ext,
            Decision::Conflict(ConflictChoice::New),
        )
        .expect("взять новую версию");
        assert_eq!(report.status, Status::Synced);
        assert!(report.backup.is_none(), "оригинал не заменяется");
        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            "Контакт: Петров Пётр — правка пользователя\n"
        );
        let image = stand.image(&anon_rel());
        assert!(
            image.contains("[PERSON_2]"),
            "образ из новой версии: {image}"
        );
        assert!(!image.contains("правка агента"), "{image}");
        assert!(!service(&stand, "pending").join(rel()).exists());
        assert!(!service(&stand, "base").join(rel()).exists());

        let text = messages(&stand);
        assert_eq!(text.lines().count(), 1, "{text}");
        let line: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(line["kind"], "document_rejected");
        assert_eq!(line["rel"], anon_rel());
        assert!(line["ts"].as_f64().unwrap() > 0.0);
        assert!(
            line["text"].as_str().unwrap().contains("[PERSON_1]"),
            "в сообщении метка, а не значение: {text}"
        );
        assert!(!text.contains("Петров Пётр"), "значения не уходят: {text}");

        assert_eq!(stand.run(&mut anon, &mut ext, 200).changes(), 0);
        assert_eq!(
            messages(&stand).lines().count(),
            1,
            "сообщений не прибавилось"
        );
    }
    /// Ситуация 2, исход «поручить агенту»: вариант остаётся доступным агенту
    /// анонимной копией в `_conflicts`, образ — из новой версии.
    #[test]
    fn conflict_delegate_moves_variant_to_conflicts() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-conflict-delegate");
        stand.write(&rel(), "Контакт: Петров Пётр — правка пользователя\n");
        assert_eq!(stand.run(&mut anon, &mut ext, 200).conflicts, 1);

        let report = decide(
            &stand,
            &mut anon,
            &mut ext,
            Decision::Conflict(ConflictChoice::Delegate),
        )
        .expect("поручить агенту");
        assert_eq!(report.status, Status::Synced);
        let copy = report.conflict_copy.clone().expect("копия варианта");
        assert!(copy.starts_with(CONFLICTS_DIR), "{copy}");
        let copy_text = fs::read_to_string(stand.workspace.join(rel_to_path(&copy))).unwrap();
        assert!(
            copy_text.contains("[PERSON_1] — правка агента"),
            "{copy_text}"
        );
        assert!(
            !copy_text.contains("Иванов Иван"),
            "копия анонимна: {copy_text}"
        );

        let image = stand.image(&anon_rel());
        assert!(image.contains("[PERSON_2]"), "{image}");
        assert!(!image.contains("правка агента"), "{image}");
        assert!(!service(&stand, "pending").join(rel()).exists());
        assert!(!service(&stand, "base").join(rel()).exists());

        let text = messages(&stand);
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("conflict_delegated"), "{text}");
        assert!(text.contains("_conflicts"), "{text}");
        assert!(!text.contains("Иванов Иван"), "значения не уходят: {text}");

        // Повторный проход не плодит ни копий в `_conflicts`, ни сообщений.
        let copies = fs::read_dir(stand.workspace.join(CONFLICTS_DIR))
            .unwrap()
            .count();
        assert_eq!(stand.run(&mut anon, &mut ext, 200).changes(), 0);
        assert_eq!(
            fs::read_dir(stand.workspace.join(CONFLICTS_DIR))
                .unwrap()
                .count(),
            copies
        );
        assert_eq!(messages(&stand).lines().count(), 1);
    }

    /// Ситуация 4: образ возвращается к оригиналу, вариант и основание убраны,
    /// агенту уходит одно сообщение — и повторный проход его не дублирует.
    #[test]
    fn reject_restores_image_and_notifies_agent_once() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-reject");
        let report = decide(&stand, &mut anon, &mut ext, Decision::Reject).expect("отклонить");
        assert_eq!(report.status, Status::Synced);
        assert!(
            report.backup.is_none(),
            "оригинал не меняется — backup не нужен"
        );
        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            "Контакт: Иванов Иван\n"
        );
        let image = stand.image(&anon_rel());
        assert!(image.contains("[PERSON_1]"), "{image}");
        assert!(
            !image.contains("правка агента"),
            "образ вернулся к оригиналу: {image}"
        );
        assert!(!service(&stand, "pending").join(rel()).exists());
        assert!(!service(&stand, "base").join(rel()).exists());

        let text = messages(&stand);
        assert_eq!(text.lines().count(), 1, "{text}");
        let line: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(line["kind"], "document_rejected");
        assert!(line["text"]
            .as_str()
            .unwrap()
            .contains("образ восстановлен"));
        assert!(!text.contains("Иванов Иван"), "значения не уходят: {text}");

        assert_eq!(stand.run(&mut anon, &mut ext, 200).changes(), 0);
        assert_eq!(messages(&stand).lines().count(), 1);
    }
    /// Ситуация 3: файл держит Word/Excel — «файл занят», ничего не меняется.
    ///
    /// Открываем оригинал так же, как офисный редактор: `FILE_SHARE_READ` без
    /// `FILE_SHARE_DELETE`. Чтение (sha256) разрешено, замена — нет.
    #[cfg(windows)]
    #[test]
    fn accept_on_busy_file_keeps_everything_as_is() {
        use std::os::windows::fs::OpenOptionsExt;
        let (stand, mut anon, mut ext) = stand_with_variant("a44-busy");
        let original = stand.project.join(rel());
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x0000_0001)
            .open(&original)
            .expect("открыть как Word");

        let err = decide(&stand, &mut anon, &mut ext, Decision::Accept).expect_err("занят");
        assert!(matches!(err, ResultsError::Busy(_)), "{err}");
        assert!(err.to_string().contains("файл занят"), "{err}");
        drop(held);

        // Состояние не изменилось: вариант на месте, статус прежний, backup нет.
        assert!(service(&stand, "pending").join(rel()).is_file());
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::PendingAccept
        );
        let backup_root = service(&stand, BACKUP_SUBDIR);
        assert_eq!(
            fs::read_dir(&backup_root).map(|it| it.count()).unwrap_or(0),
            0,
            "при занятом файле backup не создаётся"
        );
        assert_eq!(
            fs::read_to_string(&original).unwrap(),
            "Контакт: Иванов Иван\n"
        );

        // После закрытия файла «Принять» проходит.
        let report = decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("после закрытия");
        assert_eq!(report.status, Status::Accepted);
    }

    /// Ошибки — с подсказкой, что делать: путь, отсутствие записи, повторное решение.
    #[test]
    fn decide_reports_actionable_errors() {
        let (stand, mut anon, mut ext) = stand_with_variant("a44-errors");
        {
            let registry = ArtifactRegistry::open(&stand.db).unwrap();
            let mut mirror = Mirror::new(
                "P0001",
                &stand.project,
                &stand.workspace,
                &registry,
                &mut anon,
                &mut ext,
                fast(),
                200,
            );
            let err = mirror
                .decide("..\\..\\секрет.md", Decision::Accept)
                .expect_err("путь вне проекта");
            assert!(matches!(err, ResultsError::BadPath(_)), "{err}");
            let err = mirror
                .decide("Нет такого.md", Decision::Accept)
                .expect_err("нет записи");
            assert!(matches!(err, ResultsError::NotFound(_)), "{err}");
            assert!(err.to_string().contains("реестр"), "{err}");
        }

        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let err = decide(&stand, &mut anon, &mut ext, Decision::Accept).expect_err("уже принято");
        match &err {
            ResultsError::WrongStatus { status, .. } => assert_eq!(*status, Status::Accepted),
            other => panic!("ожидался статус, получено: {other}"),
        }
        let err = decide(&stand, &mut anon, &mut ext, Decision::Reject).expect_err("нечего");
        assert!(matches!(err, ResultsError::WrongStatus { .. }), "{err}");
    }

    /// Пути из CLI: `a/b` и `a\b` — одно и то же, выход из проекта запрещён.
    #[test]
    fn normalize_rel_accepts_slashes_and_rejects_escape() {
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(
            normalize_rel("a/b\\c.md").unwrap(),
            format!("a{sep}b{sep}c.md")
        );
        assert!(normalize_rel("").is_err());
        assert!(normalize_rel("../x.md").is_err());
        assert!(normalize_rel("a/../x.md").is_err());
        assert!(normalize_rel("C:\\x.md").is_err());
    }

    /// Разбор `--choice` и строк сообщений — то, чем пользуется CLI и A5.
    #[test]
    fn choices_and_message_kinds_parse_back() {
        assert_eq!(
            ConflictChoice::parse(" AGENT "),
            Some(ConflictChoice::Agent)
        );
        assert_eq!(ConflictChoice::parse("new"), Some(ConflictChoice::New));
        assert_eq!(
            ConflictChoice::parse("delegate"),
            Some(ConflictChoice::Delegate)
        );
        assert_eq!(ConflictChoice::parse("оба"), None);
        assert_eq!(
            Decision::Conflict(ConflictChoice::New).as_str(),
            "conflict:new"
        );
        assert_eq!(
            MessageKind::parse("document_rejected"),
            Some(MessageKind::DocumentRejected)
        );
        assert_eq!(
            MessageKind::parse(MessageKind::ConflictDelegated.as_str()),
            Some(MessageKind::ConflictDelegated)
        );
        // A5.5: сообщения о склейке меток
        assert_eq!(
            MessageKind::parse("labels_merged"),
            Some(MessageKind::LabelsMerged)
        );
        assert_eq!(
            MessageKind::parse(MessageKind::LabelsUnmerged.as_str()),
            Some(MessageKind::LabelsUnmerged)
        );
        assert_eq!(MessageKind::LabelsMerged.as_str(), "labels_merged");
        assert_eq!(MessageKind::parse("что-то"), None);
    }

    /// A5.5: «Разъединить» пересобирает образ по старшей метке, а вариант в
    /// `pending` не трогает — его правки потерялись бы (В-A5.5-5).
    #[test]
    fn refresh_rebuilds_synced_images_and_skips_variants() {
        let stand = Stand::new("a55-refresh");
        stand.write("А.md", "Контакт: Иванов Иван\n");
        stand.write("Б.md", "Контакт: Петров Пётр\n");
        stand.write("В.md", "Контакт: Петров Пётр\n");
        let mut anon = FakeAnon::default();
        let mut ext = FakeExtractor::default();
        assert_eq!(stand.run(&mut anon, &mut ext, 200).created, 3);
        // «В» получает правку агента → вариант в pending (статус pending_accept);
        // метка в правке остаётся, поэтому файл нельзя пересобирать
        stand.write_ws(
            "В.md",
            "<!-- hds-agent/P0001/3 -->\nКонтакт: [PERSON_2] — правка\n",
        );
        let report = stand.run(&mut anon, &mut ext, 200);
        assert_eq!(report.variants, 1, "{report:?}");

        let registry = ArtifactRegistry::open(&stand.db).unwrap();
        let mut mirror = Mirror::new(
            "P0001",
            &stand.project,
            &stand.workspace,
            &registry,
            &mut anon,
            &mut ext,
            fast(),
            200,
        );
        let refresh = mirror
            .refresh_label_images(&["[PERSON_2]".to_string()])
            .expect("пересборка образов");
        assert_eq!(refresh.rebuilt.len(), 1, "{refresh:?}");
        assert_eq!(refresh.rebuilt[0].rel, "Б.md");
        assert_eq!(refresh.rebuilt[0].status, Status::Synced);
        // вариант агента не пересобирается: правки потерялись бы
        assert_eq!(refresh.skipped, vec!["В.md".to_string()]);
        // образ «В» с правкой на месте
        assert_eq!(
            fs::read_to_string(stand.workspace.join("В.md")).unwrap(),
            "<!-- hds-agent/P0001/3 -->\nКонтакт: [PERSON_2] — правка\n"
        );
        drop(registry);

        // После пересборки один проход — без изменений (критерий TR-2.6).
        assert_eq!(stand.run(&mut anon, &mut ext, 200).changes(), 0);
    }

    /// A5.5: очередь агенту — строка JSON, только метки, без значений (I8).
    #[test]
    fn append_message_writes_labels_only_queue() {
        let stand = Stand::new("a55-message");
        let message = append_message(
            &stand.project,
            MessageKind::LabelsMerged,
            "",
            crate::labels::merge_message("[PERSON_1]", &["[PERSON_2]".to_string()]),
        )
        .expect("сообщение в очередь");
        assert_eq!(message.rel, "");
        let text = messages(&stand);
        assert_eq!(text.lines().count(), 1, "{text}");
        let line: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(line["kind"], "labels_merged");
        assert_eq!(line["rel"], "");
        let body = line["text"].as_str().unwrap();
        assert!(body.contains("[PERSON_2]"), "{body}");
        assert!(body.contains("[PERSON_1]"), "{body}");
        let unmerge = append_message(
            &stand.project,
            MessageKind::LabelsUnmerged,
            "",
            crate::labels::unmerge_message(&["[PERSON_2]".to_string()]),
        )
        .expect("второе сообщение");
        assert_eq!(unmerge.kind, MessageKind::LabelsUnmerged);
        assert_eq!(messages(&stand).lines().count(), 2);
    }

    /// A4.5: отчёт валидатора уходит вместе с вариантом — любым решением.
    #[test]
    fn decision_removes_validator_report() {
        let report_of =
            |stand: &Stand| crate::validator::report_path(&service(stand, "pending").join(rel()));

        let (stand, mut anon, mut ext) = stand_with_variant("a45-report-accept");
        let report = report_of(&stand);
        assert!(report.is_file(), "отчёт создан вместе с вариантом");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        assert!(!report.exists(), "после «Принять» отчёт не нужен");
        assert!(!service(&stand, "pending").join(rel()).exists());
        let left = fs::read_dir(service(&stand, "pending"))
            .map(|dir| dir.count())
            .unwrap_or(0);
        assert_eq!(left, 0, "каталог вариантов пуст: отчёт не пережил решение");

        let (stand, mut anon, mut ext) = stand_with_variant("a45-report-reject");
        let report = report_of(&stand);
        assert!(report.is_file(), "отчёт создан вместе с вариантом");
        decide(&stand, &mut anon, &mut ext, Decision::Reject).expect("отклонить");
        assert!(!report.exists(), "после «Отклонить» отчёт не нужен");
    }

    /// A5.4: «Сравнить» — метаданные обеих сторон, отчёт валидатора и diff.
    #[test]
    fn compare_reports_metadata_report_and_diff() {
        let (stand, mut anon, mut ext) = stand_with_variant("a54-compare");
        let registry = ArtifactRegistry::open(&stand.db).unwrap();
        let mut mirror = Mirror::new(
            "P0001",
            &stand.project,
            &stand.workspace,
            &registry,
            &mut anon,
            &mut ext,
            fast(),
            200,
        );
        let report = mirror.compare(&rel()).expect("сравнение");
        assert_eq!(report.rel, rel());
        assert_eq!(report.status, Status::PendingAccept);
        assert!(
            report.original.exists && report.variant.exists,
            "{report:?}"
        );
        assert!(report.base.exists && report.image.exists, "{report:?}");
        let original_sha = report.original.sha256.clone().expect("sha оригинала");
        let variant_sha = report.variant.sha256.clone().expect("sha варианта");
        assert_ne!(original_sha, variant_sha);
        assert!(!report.identical);
        // Отчёт валидатора уже написан зеркалом (TR-7.8): четыре проверки.
        let validator = report.report.as_ref().expect("отчёт валидатора");
        assert_eq!(validator.checks.len(), 4, "{validator:?}");
        assert_eq!(validator.rel, rel());
        // Diff: удалённая и добавленная строки, без обрезки на маленьком файле.
        assert!(
            report.diff.iter().any(|line| line.starts_with("- ")),
            "{:?}",
            report.diff
        );
        assert!(
            report.diff.iter().any(|line| line.starts_with("+ ")),
            "{:?}",
            report.diff
        );
        assert!(!report.diff_truncated);
        assert!(report.diff_note.is_none(), "{report:?}");
    }

    /// A5.4: запись без варианта не мешает сравнению (в панели она не видна,
    /// но маршрут не должен падать), а неизвестный путь — 404-ошибка ядра.
    #[test]
    fn compare_tolerates_missing_variant_and_unknown_rel() {
        let (stand, mut anon, mut ext) = stand_with_variant("a54-compare-missing");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let registry = ArtifactRegistry::open(&stand.db).unwrap();
        let mut mirror = Mirror::new(
            "P0001",
            &stand.project,
            &stand.workspace,
            &registry,
            &mut anon,
            &mut ext,
            fast(),
            200,
        );
        let report = mirror.compare(&rel()).expect("сравнение после решения");
        assert_eq!(report.status, Status::Accepted);
        assert!(!report.variant.exists, "вариант удалён решением");
        assert!(report.report.is_none());
        assert!(
            report.diff_note.is_some(),
            "варианта нет — почему diff пуст"
        );

        let err = mirror.compare("нет такого.md").expect_err("нет записи");
        assert!(matches!(err, ResultsError::NotFound(_)), "{err}");
        assert!(mirror.compare("../вне.md").is_err(), "путь наружу запрещён");
    }

    /// A5.4: лимиты diff — 200 строк и 2 000 символов, `truncated` честный.
    #[test]
    fn compare_diff_respects_limits() {
        let build = |extra: &str| {
            let mut text = String::new();
            for i in 0..1000 {
                text.push_str(&format!("строка {i}\n"));
            }
            text.push_str(extra);
            text
        };
        let (diff, truncated) = line_diff(&build(""), &build("добавлено\n"));
        assert!(truncated, "1000 строк не влезают в лимит");
        assert!(diff.len() <= DIFF_MAX_LINES, "{}", diff.len());
        let chars: usize = diff.iter().map(|line| line.chars().count()).sum();
        assert!(chars <= DIFF_MAX_CHARS, "{chars}");

        // Одинаковый текст — пустой diff, а не 200 строк контекста.
        let (same, truncated) = line_diff("одно\nдва\n", "одно\nдва\n");
        assert!(same.is_empty() && !truncated);
    }

    /// A5.4: разбор `decision`/`choice` из тела маршрута.
    #[test]
    fn decision_parse_accepts_known_forms() {
        assert_eq!(Decision::parse("accept", None), Some(Decision::Accept));
        assert_eq!(Decision::parse(" Reject ", None), Some(Decision::Reject));
        assert_eq!(
            Decision::parse("conflict", Some("agent")),
            Some(Decision::Conflict(ConflictChoice::Agent))
        );
        assert_eq!(
            Decision::parse("conflict", Some("delegate")),
            Some(Decision::Conflict(ConflictChoice::Delegate))
        );
        // Слитая форма — так решение попадает в журнал (`conflict:<choice>`).
        assert_eq!(
            Decision::parse("conflict:new", None),
            Some(Decision::Conflict(ConflictChoice::New))
        );
        assert_eq!(Decision::parse("conflict", None), None);
        assert_eq!(Decision::parse("conflict", Some("как-нибудь")), None);
        assert_eq!(Decision::parse("принять", None), None);
        assert_eq!(Decision::parse("", None), None);
    }

    /// A6.4: операция на стенде — тот же `Mirror`, что у CLI и вкладки.
    fn with_mirror<T>(
        stand: &Stand,
        anon: &mut FakeAnon,
        ext: &mut FakeExtractor,
        action: impl for<'m> FnOnce(&mut Mirror<'m>) -> T,
    ) -> T {
        let registry = ArtifactRegistry::open(&stand.db).unwrap();
        let mut mirror = Mirror::new(
            "P0001",
            &stand.project,
            &stand.workspace,
            &registry,
            anon,
            ext,
            fast(),
            200,
        );
        action(&mut mirror)
    }

    /// В-A6-4: копии видны списком (свежие первыми), фильтр по `rel` даёт sha,
    /// посторонние файлы в `backup` и пустой путь отбрасываются.
    #[test]
    fn backups_lists_copies_newest_first_and_filters_by_rel() {
        let (stand, mut anon, mut ext) = stand_with_variant("a64-backups");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let root = service(&stand, BACKUP_SUBDIR);
        let old = root.join("20000101-000000").join(rel());
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, "Контакт: Иванов Иван — старая версия\n").unwrap();
        // Посторонний файл в корне backup — не копия и в список не попадает.
        fs::write(root.join("not-a-stamp"), "x").unwrap();

        let (all, filtered, none, bad_path) = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            (
                mirror.backups(None).unwrap(),
                mirror.backups(Some(&rel())).unwrap(),
                mirror.backups(Some("Нет такого.md")).unwrap(),
                mirror.backups(Some("")).is_err(),
            )
        });
        assert_eq!(all.len(), 2, "{all:?}");
        assert_eq!(filtered.len(), 2, "{filtered:?}");
        assert_ne!(all[0].stamp, "20000101-000000", "свежие штампы первыми");
        assert_eq!(all[0].stamp, filtered[0].stamp);
        assert!(
            all.iter().all(|copy| copy.sha256.is_none()),
            "список всех копий не читает содержимое"
        );
        assert!(
            filtered.iter().all(|copy| copy.sha256.is_some()),
            "копии одного файла — с sha256"
        );
        assert!(none.is_empty());
        assert!(bad_path, "пустой путь — ошибка пути");

        let old_copy = filtered
            .iter()
            .find(|copy| copy.stamp == "20000101-000000")
            .expect("старая копия");
        assert_eq!(old_copy.size, fs::metadata(&old).unwrap().len());
        assert_eq!(old_copy.path, old);
    }

    /// В-A6-4: «Вернуть» даёт sha выбранной копии, копия не тратится, образ
    /// пересоздаётся из восстановленного оригинала, журнал решений пишется.
    #[test]
    fn restore_returns_chosen_copy_and_rebuilds_image() {
        let (stand, mut anon, mut ext) = stand_with_variant("a64-restore");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let accepted = fs::read_to_string(stand.project.join(rel())).unwrap();
        assert!(accepted.contains("правка агента"), "{accepted}");
        let copies = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.backups(Some(&rel())).unwrap()
        });
        let copy = copies[0].clone();
        let copy_sha = copy.sha256.clone().expect("sha копии");

        // Без --stamp — свежая копия.
        let report = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.restore(&rel(), None)
        })
        .expect("вернуть");
        assert_eq!(report.status, Status::Synced);
        assert_eq!(report.stamp.as_deref(), Some(copy.stamp.as_str()));
        assert_eq!(report.sha256.as_deref(), Some(copy_sha.as_str()));
        assert_eq!(
            sha256_file(&stand.project.join(rel())).unwrap(),
            copy_sha,
            "sha восстановленного оригинала = sha копии"
        );
        let restored = fs::read_to_string(stand.project.join(rel())).unwrap();
        assert!(restored.contains("Иванов Иван"), "{restored}");
        assert!(!restored.contains("правка агента"), "{restored}");
        assert!(copy.path.is_file(), "копия остаётся в backup");

        // AG6-03: прежняя (принятая) версия тоже сохранена отдельной копией.
        let after = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.backups(Some(&rel())).unwrap()
        });
        assert_eq!(
            after.len(),
            2,
            "копия «Вернуть» + копия прежней версии: {after:?}"
        );
        assert!(
            after.iter().any(|item| fs::read_to_string(&item.path)
                .map(|text| text.contains("правка агента"))
                .unwrap_or(false)),
            "прежняя версия доступна в backup: {after:?}"
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("прежняя версия")),
            "{:?}",
            report.warnings
        );

        let image = stand.image(&anon_rel());
        assert!(image.contains("[PERSON_1]"), "{image}");
        assert!(
            !image.contains("правка агента"),
            "образ из восстановленного оригинала: {image}"
        );
        let image_sha = sha256_file(&stand.workspace.join(anon_rel())).unwrap();
        let registry = stand.registry();
        let row = registry.by_orig(&rel()).unwrap().unwrap();
        assert_eq!(row.status, Status::Synced);
        assert_eq!(row.anon_sha256_issued.as_deref(), Some(image_sha.as_str()));
        assert_eq!(row.anon_sha256_seen.as_deref(), Some(image_sha.as_str()));
        drop(registry);

        // Неизвестный штамп — отказ со списком доступных.
        let err = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.restore(&rel(), Some("19990101-000000"))
        })
        .expect_err("неизвестный штамп");
        match &err {
            ResultsError::NoBackup { available, .. } => {
                assert_eq!(available.len(), 2, "{available:?}");
                assert!(available.contains(&copy.stamp), "{available:?}");
            }
            other => panic!("ожидался NoBackup: {other}"),
        }
        assert!(err.to_string().contains("доступны"), "{err}");

        // По штампу — та же копия.
        let report = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.restore(&rel(), Some(copy.stamp.as_str()))
        })
        .expect("по штампу");
        assert_eq!(report.stamp.as_deref(), Some(copy.stamp.as_str()));

        // Журнал решений: пути и статусы; текста документа и значений нет (I8).
        let journal = fs::read_to_string(service(&stand, DECISIONS_FILE)).unwrap();
        assert!(journal.contains("\"action\":\"accept\""), "{journal}");
        assert!(journal.contains("\"action\":\"restore\""), "{journal}");
        assert!(
            journal.contains(&format!("\"stamp\":\"{}\"", copy.stamp)),
            "штамп копии в записи accept: {journal}"
        );
        assert!(
            !journal.contains("Контакт:") && !journal.contains("правка агента"),
            "содержимое документа не пишется: {journal}"
        );
    }

    /// TR-7.6, случай 3: занятый файл при «Вернуть» — `Busy`, состояние прежнее.
    #[cfg(windows)]
    #[test]
    fn restore_on_busy_file_keeps_state() {
        use std::os::windows::fs::OpenOptionsExt;
        let (stand, mut anon, mut ext) = stand_with_variant("a64-busy");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let original = stand.project.join(rel());
        let before = sha256_file(&original).unwrap();
        let status = stand.registry().by_orig(&rel()).unwrap().unwrap().status;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x0000_0001)
            .open(&original)
            .expect("открыть как Word");

        let err = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.restore(&rel(), None)
        })
        .expect_err("занят");
        assert!(matches!(err, ResultsError::Busy(_)), "{err}");
        assert_eq!(
            sha256_file(&original).unwrap(),
            before,
            "оригинал не изменён"
        );
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            status
        );
        let copies = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.backups(Some(&rel())).unwrap()
        });
        assert_eq!(copies.len(), 1, "копия на месте");
        let tmp = original.with_file_name(format!(
            ".{}.hds-restore.tmp",
            original.file_name().unwrap().to_string_lossy()
        ));
        assert!(!tmp.exists(), "временный файл убран");
        drop(held);

        let report = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.restore(&rel(), None)
        })
        .expect("после закрытия");
        assert_eq!(report.status, Status::Synced);
    }

    /// AG6-03: сбой пересборки образа после замены при «Вернуть» — оригинал
    /// возвращается из копии, статус прежний, агенту `decision_failed`.
    #[test]
    fn restore_rolls_back_when_rebuild_fails() {
        let (stand, mut anon, mut ext) = stand_with_variant("a64-restore-fail");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let accepted = fs::read_to_string(stand.project.join(rel())).unwrap();
        assert!(accepted.contains("правка агента"), "{accepted}");
        // Воркер падает на пересборке образа из восстановленного оригинала.
        anon.fail_on = Some("Письмо Иванов Иван.md".to_string());
        let err = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.restore(&rel(), None)
        })
        .expect_err("образ не пересобран");
        assert!(matches!(err, ResultsError::RolledBack { .. }), "{err}");

        assert_eq!(
            fs::read_to_string(stand.project.join(rel())).unwrap(),
            accepted,
            "оригинал — прежняя (принятая) версия"
        );
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::Accepted
        );
        let messages = messages(&stand);
        assert!(messages.contains("decision_failed"), "{messages}");
        assert!(!messages.contains("Иванов Иван"), "I8: {messages}");
        // Копия для откатa прибрана: остаётся только копия «Принять».
        let copies = with_mirror(&stand, &mut anon, &mut ext, |mirror| {
            mirror.backups(Some(&rel())).unwrap()
        });
        assert_eq!(copies.len(), 1, "{copies:?}");
    }

    /// A6.4: «Пересоздать образ» — только `orphan`; у `pending_accept` отказ.
    #[test]
    fn rebuild_only_for_orphan() {
        let (stand, mut anon, mut ext) = stand_with_variant("a64-rebuild");
        let err = with_mirror(&stand, &mut anon, &mut ext, |mirror| mirror.rebuild(&rel()))
            .expect_err("не orphan");
        match &err {
            ResultsError::NotApplicable { status, op, .. } => {
                assert_eq!(*status, Status::PendingAccept);
                assert_eq!(*op, "rebuild");
            }
            other => panic!("ожидался отказ по статусу: {other}"),
        }

        // orphan: образ удалён агентом, оригинал остался.
        fs::remove_file(stand.workspace.join(anon_rel())).unwrap();
        stand
            .registry()
            .set_status_by_orig(&rel(), Status::Orphan)
            .unwrap();
        let report = with_mirror(&stand, &mut anon, &mut ext, |mirror| mirror.rebuild(&rel()))
            .expect("пересоздать");
        assert_eq!(report.status, Status::Synced);
        assert!(stand.workspace.join(anon_rel()).is_file(), "образ появился");
        let image = stand.image(&anon_rel());
        assert!(image.contains("[PERSON_1]"), "{image}");
        let registry = stand.registry();
        let row = registry.by_orig(&rel()).unwrap().unwrap();
        assert_eq!(row.status, Status::Synced);
        assert_eq!(row.anon_sha256_issued, row.anon_sha256_seen);
        drop(registry);
        assert!(report.sha256.is_some(), "в отчёте sha нового образа");

        // Журнал: операция rebuild записана.
        let journal = fs::read_to_string(service(&stand, DECISIONS_FILE)).unwrap();
        assert!(journal.contains("\"action\":\"rebuild\""), "{journal}");
    }

    /// В-A6-5: relink — только по команде. Проход зеркала запись `error` не
    /// восстанавливает, `relink` по своему маркеру — восстанавливает; чужой
    /// маркер и отсутствующий образ — понятный отказ.
    #[test]
    fn relink_by_marker_only_on_command() {
        let (stand, mut anon, mut ext) = stand_with_variant("a64-relink");
        decide(&stand, &mut anon, &mut ext, Decision::Accept).expect("принять");
        let row = stand.registry().by_orig(&rel()).unwrap().unwrap();
        let image_body = stand.image(&anon_rel());
        let marker = image_body.lines().next().unwrap_or("").to_string();
        assert!(
            marker.starts_with(&format!("<!-- hds-agent/P0001/{}", row.id)),
            "{marker}"
        );

        // Ошибка обработки: образ и оригинал сходятся, поэтому проход зеркала
        // запись не трогает — значит relink сам не срабатывает.
        stand
            .registry()
            .set_status_by_orig(&rel(), Status::Error)
            .unwrap();
        let report = stand.run(&mut anon, &mut ext, 200);
        assert_eq!(
            report.changes(),
            0,
            "в проходе relink не срабатывает: {report:?}"
        );
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::Error,
            "проход оставил запись как есть"
        );

        let report = with_mirror(&stand, &mut anon, &mut ext, |mirror| mirror.relink(&rel()))
            .expect("relink по команде");
        assert_eq!(report.status, Status::Synced);
        let row = stand.registry().by_orig(&rel()).unwrap().unwrap();
        assert_eq!(row.status, Status::Synced);
        assert_eq!(row.anon_sha256_issued, row.anon_sha256_seen);

        // Чужой маркер — отказ, статус не меняется.
        stand
            .registry()
            .set_status_by_orig(&rel(), Status::Orphan)
            .unwrap();
        stand.write_ws(
            &anon_rel(),
            "<!-- hds-agent/P0002/1 -->\nКонтакт: [PERSON_1]\n",
        );
        let err = with_mirror(&stand, &mut anon, &mut ext, |mirror| mirror.relink(&rel()))
            .expect_err("чужой маркер");
        assert!(matches!(err, ResultsError::BadMarker(_)), "{err}");
        assert_eq!(
            stand.registry().by_orig(&rel()).unwrap().unwrap().status,
            Status::Orphan
        );

        // Образа нет — восстанавливать нечего.
        fs::remove_file(stand.workspace.join(anon_rel())).unwrap();
        let err = with_mirror(&stand, &mut anon, &mut ext, |mirror| mirror.relink(&rel()))
            .expect_err("нет образа");
        assert!(matches!(err, ResultsError::NoImage(_)), "{err}");

        // Не тот статус — отказ с текстом операции.
        let (stand2, mut anon2, mut ext2) = stand_with_variant("a64-relink-status");
        let err = with_mirror(&stand2, &mut anon2, &mut ext2, |mirror| {
            mirror.relink(&rel())
        })
        .expect_err("нечего восстанавливать");
        match &err {
            ResultsError::NotApplicable { op, .. } => assert_eq!(*op, "relink"),
            other => panic!("ожидался отказ по статусу: {other}"),
        }
    }

    /// В-A6-6: журнал решений — JSONL, ротация при 1 МБ, только пути/статусы.
    #[test]
    fn decisions_journal_rotates_and_keeps_paths_only() {
        let stand = Stand::new("a64-journal");
        let entry = DecisionEntry {
            ts: 1.0,
            action: "restore".to_string(),
            orig_rel: "Документы\\Письмо [PERSON_1].md".to_string(),
            stamp: Some("20260101-120000".to_string()),
            status: "synced".to_string(),
            image: Some("Документы\\Письмо [PERSON_1].md".to_string()),
            extra: Some("sha256=abc123".to_string()),
        };
        append_decision(&stand.project, &entry).expect("запись журнала");
        let path = service(&stand, DECISIONS_FILE);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 1);
        let line: DecisionEntry = serde_json::from_str(text.trim()).expect("JSONL");
        assert_eq!(line, entry);
        assert!(
            !text.contains("Иванов"),
            "только пути/статусы/числа (I8): {text}"
        );

        // Ротация: прежний журнал уезжает в `.1`, новый начинается с нуля.
        fs::write(&path, vec![b'x'; (DECISIONS_ROTATE_BYTES + 1) as usize]).unwrap();
        append_decision(&stand.project, &entry).expect("после ротации");
        assert!(
            PathBuf::from(format!("{}.1", path.display())).is_file(),
            "прежний журнал в .1"
        );
        let fresh = fs::read_to_string(&path).unwrap();
        assert_eq!(fresh.lines().count(), 1, "новый журнал — одна строка");
    }
}
