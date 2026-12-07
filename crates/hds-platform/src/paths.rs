//! Системный каталог состояния для server-профиля (`PLAN_M2_SERVER_PROFILE.md` §3.2).
//!
//! Перенесено дословно из `hds-core/src/config/mod.rs` (V2-7): копия жила и в
//! `hds-llama/src/host/mod.rs` («страховка» — тест `hds-ui/tests/state_dir_parity.rs`),
//! теперь реализация одна, а оба крейта держат только обёртки.

use std::path::PathBuf;

/// Имя системного каталога состояния (`PLAN_M2_SERVER_PROFILE.md` §3.2).
pub const STATE_DIR_NAME: &str = "hermes-disk-search";

/// Системный каталог состояния для server-профиля:
/// Windows — `%ProgramData%\hermes-disk-search`, macOS —
/// `/Library/Application Support/hermes-disk-search`. На прочих платформах —
/// `None` (desktop-поведение).
pub fn system_state_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join(STATE_DIR_NAME))
    }
    #[cfg(target_os = "macos")]
    {
        Some(
            PathBuf::from("/Library")
                .join("Application Support")
                .join(STATE_DIR_NAME),
        )
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        None
    }
}
