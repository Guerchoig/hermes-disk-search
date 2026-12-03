//! Адаптер реестра: связь записи `ArtifactRegistry` с раскладкой хранения.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 13»: часть бывшего `mirror.rs` —
//! вид артефакта по расширению ([`kind_for`], TR-7.3), «есть ли у записи образ»
//! ([`has_image`]), пути основания и варианта (`Mirror::base_path`,
//! `Mirror::pending_path`), каталог обмена `tmp` (`Mirror::tmp_root`,
//! `Mirror::tmp_path`), карта картинок `<rel>.images.json`
//! (`Mirror::image_map_path`) и уборка опустевших каталогов образа
//! (`Mirror::prune_empty_dirs`). Логика не менялась.

use std::fs;
use std::path::{Path, PathBuf};

use crate::registry_db::{Artifact, Kind, Status};

use super::{sha256_hex, Mirror};

/// Вид артефакта по расширению (TR-7.3): образ или текстовый образ.
pub fn kind_for(rel: &str) -> Option<Kind> {
    let ext = Path::new(rel)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "docx" | "xlsx" | "txt" | "md" | "xml" => Some(Kind::Image),
        "pdf" | "pptx" | "mpp" => Some(Kind::TextImage),
        _ => None,
    }
}

impl<'a> Mirror<'a> {
    pub fn base_path(&self, orig_rel: &str) -> PathBuf {
        crate::results::variant_paths(&self.project_root, orig_rel).base
    }

    pub fn pending_path(&self, orig_rel: &str) -> PathBuf {
        crate::results::variant_paths(&self.project_root, orig_rel).pending
    }

    pub(crate) fn tmp_root(&self) -> PathBuf {
        self.project_root.join(".hds-agent").join("tmp")
    }

    pub(super) fn tmp_path(&self, anon_rel: &str) -> PathBuf {
        let hash = &sha256_hex(anon_rel.as_bytes())[..12];
        let mut candidate = self.tmp_root().join(format!("{hash}.tmp"));
        let mut n = 2u32;
        while candidate.exists() {
            candidate = self.tmp_root().join(format!("{hash}-{n}.tmp"));
            n += 1;
        }
        candidate
    }

    pub(crate) fn image_map_path(&self, base_path: &Path) -> PathBuf {
        PathBuf::from(format!("{}.images.json", base_path.to_string_lossy()))
    }

    /// Убрать опустевшие каталоги образа (но не сам workspace).
    pub(super) fn prune_empty_dirs(&self, mut dir: Option<&Path>) {
        while let Some(current) = dir {
            if current == self.workspace || !current.starts_with(&self.workspace) {
                break;
            }
            if fs::remove_dir(current).is_err() {
                break;
            }
            dir = current.parent();
        }
    }
}

/// Есть ли у записи образ (кандидат на удаление/переименование).
pub(super) fn has_image(row: &Artifact) -> bool {
    if matches!(
        row.status,
        Status::Synced | Status::Error | Status::Orphan | Status::Accepted
    ) {
        return true;
    }
    // `unsupported`/`too_big` образа не имеют, но исчезнувший оригинал должен
    // убирать и их запись — иначе реестр копил бы «файлы, которых нет».
    row.anon_rel.is_empty() && matches!(row.status, Status::Unsupported | Status::TooBig)
}
