//! Middleware UI-слоя: гейты доступа и CSRF-защита POST-маршрутов.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §2.3 «Паттерн 3» и §3 «Шаг 8»: решения
//! «пускать / 401 / 403» и проверка CSRF живут в одном месте, а не повторяются
//! в каждом маршруте. `lib.rs` оставляет себе транспорт (`read_request`,
//! `write_reply`) и роутер, здесь — только сам гейт.
//!
//! * [`auth`] — `access.enabled`, Bearer-токен, роли «админ» / «любой
//!   валидный», аудит отказов и fail-closed при нечитаемом `config.yaml`
//!   в server-профиле;
//! * [`csrf`] — проверка `Origin` / `Content-Type` / `X-HDS-UI` для POST.

pub mod auth;
pub mod csrf;
