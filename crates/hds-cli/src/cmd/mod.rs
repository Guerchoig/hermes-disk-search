//! Подкоманды CLI. Каждая — тонкий порт соответствующей функции `hds/cli.py`
//! (или `hds/dbops.py`/`hds/diag.py`); общие помощники — в [`crate::support`].

pub mod agent;
pub mod agent_result;
pub mod agent_run;
pub mod agent_sync;
// B-5: `hds anon` — только в сборках с анонимизацией (аддитивная фича `anonymize`,
// она же включает карточку «Анонимизация» в UI). В урезанной серверной сборке
// (`--no-default-features --features server`) команды нет; штатная поставка
// собирается как `server,anonymize` и команду сохраняет.
#[cfg(feature = "anonymize")]
pub mod anonymize;
pub mod ask;
pub mod auth;
pub mod check;
pub mod cline_sync;
pub mod clip_index;
pub mod config;
pub mod db_move;
pub mod forget;
pub mod index;
pub mod mcp;
pub mod mcp_http;
pub mod reindex;
pub mod reindex_fts;
pub mod search;
pub mod service;
pub mod status;
pub mod stop;
pub mod transcribe;
pub mod transcribe_check;
pub mod ui;
pub mod watch;
pub mod whisper_check;
