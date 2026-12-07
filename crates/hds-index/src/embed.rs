//! Клиент эмбеддингов — переехал в `hds_core::embed` (V2-12): единственная причина
//! зависимости `hds-search → hds-index` и сам `Embedder` жили здесь.
//! Реэкспорт сохраняет прежние пути `hds_index::embed::…` и `hds_index::{Embedder, vector_blob}`.

pub use hds_core::embed::*;
