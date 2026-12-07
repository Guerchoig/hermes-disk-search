//! `hds-platform` — лист графа зависимостей: то, что нужно и ядру, и GPU-хосту,
//! но не тянет за собой `hds-core` (rusqlite, sqlite-vec и т.п.).
//! `unsafe` workspace'а, кроме `hds-llama`/`hds-ort`, живёт здесь.
//!
//! Модули: `process` (FFI `OpenProcess`/`kill`, шаг V2-4) и `paths`
//! (`system_state_dir`, шаг V2-7). Зависимостей нет ни у одного.

pub mod paths;
pub mod process;

pub use paths::{system_state_dir, STATE_DIR_NAME};
pub use process::{pid_alive, terminate};
