//! `hds-platform` — лист графа зависимостей: то, что нужно и ядру, и GPU-хосту,
//! но не тянет за собой `hds-core` (rusqlite, sqlite-vec и т.п.).
//! `unsafe` workspace'а, кроме `hds-llama`/`hds-ort`, живёт здесь.
//!
//! V2-4 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_A.md` §4): модуль `process`
//! (FFI `OpenProcess`/`kill`). Модуль `paths` (`system_state_dir`) добавляется
//! шагом V2-7 — крейт остаётся без зависимостей в любой момент времени.

pub mod process;

pub use process::{pid_alive, terminate};
