//! Порты воркеров, которые нужны и ядру (поиск), и индексному слою (V2-12):
//! реализации (`TokenLemmatizer`, `Sidecar`) живут в `hds-index`, здесь — только трейт.

use crate::error::Result;

/// Трейт лемматизации: тексты чанков → текст для `chunks_fts`.
pub trait Lemmatizer: Send + Sync {
    fn normalize_many(&self, texts: &[String]) -> Result<Vec<String>>;
}
