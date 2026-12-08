//! V2-30 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md`): демон зеркала переехал в
//! `hds_app::agent_sync`; здесь — реэкспорт, чтобы прежние пути
//! `crate::cmd::agent_sync::{cmd_sync, anonymizer_factory, extractor_factory}`
//! (`agent.rs:53`, `agent_result.rs:34`) работали без правок.
pub use hds_app::agent_sync::*;
