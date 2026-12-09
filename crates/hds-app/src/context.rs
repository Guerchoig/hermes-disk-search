//! Единый контекст приложения: конфиг, БД, эмбеддинги и sidecar-воркер.
//!
//! Раньше каждая точка входа (`hds-ui`, `hds-mcp`, `hds-cli`) собирала эти
//! четыре вещи сама — копипастой по 10–15 строк и с расхождениями в текстах
//! ошибок (`ARCHITECTURE_REFACTOR_PLAN.md` §1.2, проблема 3). Теперь сборка
//! одна — [`AppContext`], а интерфейсы получают готовый контекст.
//!
//! Два осознанных отличия от эскиза §3 «Шаг 2» (`db: Connection`,
//! `sidecar: Sidecar`), продиктованных тем, как интерфейсы работают сейчас:
//!
//! * **Соединение не хранится**, а открывается методом [`AppContext::connect`]
//!   на операцию. `rusqlite::Connection` не `Sync`, поэтому контекст с живым
//!   соединением нельзя было бы держать в `Arc` между потоками (`hds ui` и
//!   `hds mcp-http` обслуживают запросы потоками), а одна долгая операция под
//!   `Mutex` сериализовала бы поиск. Поведение — прежнее: соединение на запрос.
//! * **Sidecar поднимается лениво** и живёт в пуле
//!   ([`AppContext::sidecar`] → [`crate::sidecar_pool::SidecarPool::acquire`]):
//!   запуск Python в конструкторе — это ровно тот «воркер на каждый запрос», от
//!   которого уже уходили в `hds-mcp` (статический воркер с idle-таймаутом).
//!   Живость проверяется при выдаче: воркер, вышедший по idle-таймауту или
//!   упавший, заменяется свежим при том же вызове; освободившийся процесс
//!   возвращается в пул и переиспользуется следующим запросом (шаг 15 плана).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hds_core::config::{self, db_abs_path, dig, load, project_root, Config};
use hds_core::db::{self, DbOptions};
use hds_core::embed::Embedder;
use hds_core::error::Result;
use rusqlite::Connection;

use crate::sidecar_pool::{PooledSidecar, SidecarPool};

/// Размер вектора эмбеддингов по умолчанию (`embedding.dim`), как в UI/MCP.
pub const DEFAULT_EMB_DIM: i64 = 1024;

/// Контекст приложения: всё, что нужно use case-ам для работы.
///
/// `Send + Sync`, потому что не держит ни соединения с БД, ни процесса-воркера
/// напрямую (см. модульный доккомментарий): сервисы кладут его в `Arc` и
/// создают из него соединения/используют общий sidecar.
pub struct AppContext {
    /// Разобранный `config.yaml`.
    pub cfg: Config,
    /// Клиент эмбеддингов (фасад `llm-host` `:8011`).
    pub embedder: Embedder,
    /// Фильтр проектов из токена доступа (M1 T4): `None` — без фильтра
    /// (админ/десктоп), `Some(&[])` — не видно ничего.
    pub projects: Option<Vec<String>>,
    /// Корень проекта (`config.yaml`, `sidecar/`, `models/`).
    root: PathBuf,
    /// Абсолютный путь к `index.db` (`db_path` из конфига).
    db_path: PathBuf,
    /// Читателям открывать БД в read-only (`db.read_only_conns`, M4 T1).
    read_only: bool,
    /// Пул общих Python-воркеров извлечения/лемматизации (шаг 15 плана).
    ///
    /// В `Arc`: контексты, собранные методом [`AppContext::with_filter`], делят
    /// **один** пул процесса (фильтр проектов у каждого токена свой, а
    /// Python-процессы общие — иначе на каждый HTTP-запрос снова поднимался бы
    /// интерпретатор).
    sidecar: Arc<SidecarPool>,
}

impl AppContext {
    /// Контекст из конфига по умолчанию, без фильтра проектов.
    pub fn new() -> Result<Self> {
        Self::with_projects(None)
    }

    /// Контекст из конфига по умолчанию с фильтром проектов токена (M1 T4).
    ///
    /// `None` — без фильтра (десктоп/админ), `Some(список)` — только эти
    /// проекты; пустой список означает «не видно ничего».
    pub fn with_projects(projects: Option<Vec<String>>) -> Result<Self> {
        let cfg = load()?;
        Self::from_config(cfg, projects)
    }

    /// Контекст из уже загруженного конфига (тесты, вызывающие с явным `cfg`).
    pub fn from_config(cfg: Config, projects: Option<Vec<String>>) -> Result<Self> {
        let root = project_root();
        let db_path = db_abs_path(&cfg);
        let read_only = config::db_read_only_conns(&cfg);
        let embedder = Embedder::from_config(&cfg);
        let sidecar = Arc::new(SidecarPool::new(root.clone()));
        Ok(AppContext {
            cfg,
            embedder,
            projects,
            root,
            db_path,
            read_only,
            sidecar,
        })
    }

    /// Копия контекста с другим фильтром проектов.
    ///
    /// Конфиг, пути и **пул sidecar** общие: процессы одни на процесс, а фильтр
    /// проектов у каждого токена доступа свой (`hds-ui` держит базовый контекст
    /// и на каждый запрос берёт копию с фильтром своего пользователя).
    pub fn with_filter(&self, projects: Option<Vec<String>>) -> AppContext {
        AppContext {
            cfg: self.cfg.clone(),
            embedder: Embedder::from_config(&self.cfg),
            projects,
            root: self.root.clone(),
            db_path: self.db_path.clone(),
            read_only: self.read_only,
            sidecar: Arc::clone(&self.sidecar),
        }
    }

    /// Корень проекта.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Абсолютный путь к `index.db`.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Читателям открывать БД в read-only?
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// Фильтр проектов в виде среза — как его ждёт `hds_search`.
    pub fn project_filter(&self) -> Option<&[String]> {
        self.projects.as_deref()
    }

    /// Подключение **читателя** (`search`, `ask`, `status`).
    ///
    /// При `db.read_only_conns` (server-дефолт) — read-only соединение без DDL;
    /// иначе прежнее rw-поведение (desktop, M4 T1).
    pub fn connect(&self) -> Result<Connection> {
        if self.read_only {
            let opts = self.db_opts();
            db::open_ro(&self.db_path, &opts)
        } else {
            self.connect_rw()
        }
    }

    /// Подключение **писателя** (индексация, переиндексация): открывает/создаёт
    /// БД и применяет схему.
    pub fn connect_rw(&self) -> Result<Connection> {
        // Шаг 6 плана (`ARCHITECTURE_REFACTOR_PLAN.md` §3): первый продовый
        // потребитель типизированного конфига. При ошибке разбора — прежний `dig`,
        // чтобы поведение на битом конфиге не менялось.
        let dim = match config::TypedConfig::from_value(&self.cfg) {
            Ok(t) => t.embedding().dim,
            Err(_) => dig(&self.cfg, "embedding.dim")
                .and_then(|v| v.as_i64())
                .unwrap_or(DEFAULT_EMB_DIM),
        };
        db::open_rw(&self.db_path, dim, &self.db_opts())
    }

    /// Параметры подключения из конфига (`db.busy_timeout_ms`, `db.journal_mode`).
    fn db_opts(&self) -> DbOptions {
        DbOptions {
            busy_timeout_ms: config::db_busy_timeout_ms(&self.cfg),
            journal_mode: config::db_journal_mode(&self.cfg),
        }
    }

    /// Взять воркера из общего пула (шаг 15 плана).
    ///
    /// Поднимается при первом обращении; вышедший (idle-таймаут 60 с) или упавший
    /// воркер заменяется свежим. Выданный воркер возвращается в пул сам — при
    /// разрушении [`PooledSidecar`] (RAII), даже если вызывающий вышел по ошибке
    /// или панике.
    pub fn sidecar(&self) -> Result<PooledSidecar> {
        self.sidecar.acquire()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Временный каталог с уборкой (тесты `hds-app` не пишут в репозиторий).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let p = std::env::temp_dir().join(format!(
                "hds-app-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).expect("temp dir");
            TempDir(p)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Конфиг с абсолютным `db_path` и явным режимом соединений читателя.
    fn cfg_with_db(db: &Path, read_only: bool) -> Config {
        serde_yaml::from_str(&format!(
            "db_path: '{}'\ndb:\n  read_only_conns: {read_only}\n",
            db.display()
        ))
        .expect("yaml")
    }

    /// Контекст обязан быть `Send + Sync`: его кладут в `Arc` и делят между
    /// потоками запросов (`hds ui`, `hds mcp-http`). Проверка компиляционная —
    /// если в `AppContext` появится `Connection` или другой `!Sync` член, тест
    /// перестанет собираться (это и есть защита от регресса шага 2).
    #[test]
    fn context_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<AppContext>();
    }

    #[test]
    fn projects_filter_is_kept() {
        let dir = TempDir::new("projects");
        let cfg = cfg_with_db(&dir.path().join("index.db"), false);
        let ctx = AppContext::from_config(cfg, Some(vec!["P0001".into()])).expect("ctx");
        assert_eq!(ctx.project_filter(), Some(["P0001".to_string()].as_slice()));
    }

    #[test]
    fn empty_projects_filter_is_not_none() {
        let dir = TempDir::new("empty-projects");
        let cfg = cfg_with_db(&dir.path().join("index.db"), false);
        let ctx = AppContext::from_config(cfg, Some(Vec::new())).expect("ctx");
        // Some(&[]) — «не видно ничего», это не то же самое, что «без фильтра».
        assert_eq!(ctx.project_filter().map(|p| p.len()), Some(0));
    }

    #[test]
    fn no_projects_filter_by_default() {
        let dir = TempDir::new("no-projects");
        let cfg = cfg_with_db(&dir.path().join("index.db"), false);
        let ctx = AppContext::from_config(cfg, None).expect("ctx");
        assert!(ctx.project_filter().is_none());
    }

    #[test]
    fn db_path_is_resolved_from_config() {
        let dir = TempDir::new("db-path");
        let db = dir.path().join("index.db");
        let cfg = cfg_with_db(&db, false);
        let ctx = AppContext::from_config(cfg, None).expect("ctx");
        assert_eq!(ctx.db_path(), db.as_path());
    }
    #[test]
    fn with_filter_shares_sidecar_slot_and_paths() {
        let dir = TempDir::new("with-filter");
        let db = dir.path().join("index.db");
        let cfg = cfg_with_db(&db, false);
        let base = AppContext::from_config(cfg, None).expect("ctx");
        let filtered = base.with_filter(Some(vec!["P0001".into()]));
        assert_eq!(
            filtered.project_filter(),
            Some(["P0001".to_string()].as_slice())
        );
        assert_eq!(filtered.db_path(), base.db_path());
        assert_eq!(filtered.root(), base.root());
        // Воркер общий на процесс: пул sidecar — тот же самый (шаг 15 плана).
        assert!(Arc::ptr_eq(&filtered.sidecar, &base.sidecar));
    }

    #[test]
    fn read_only_reader_refuses_missing_db() {
        let dir = TempDir::new("ro-missing");
        let cfg = cfg_with_db(&dir.path().join("missing.db"), true);
        let ctx = AppContext::from_config(cfg, None).expect("ctx");
        assert!(ctx.read_only());
        let err = ctx.connect().expect_err("read-only без файла БД");
        assert!(
            err.message().contains("read-only"),
            "ожидалось сообщение про read-only, получено: {}",
            err.message()
        );
    }

    #[test]
    fn writer_creates_db_with_schema() {
        let dir = TempDir::new("rw-create");
        let db = dir.path().join("index.db");
        let cfg = cfg_with_db(&db, false);
        let ctx = AppContext::from_config(cfg, None).expect("ctx");
        let conn = ctx.connect_rw().expect("open_rw");
        let files: i64 = conn
            .query_row("SELECT count(*) FROM files", [], |r| r.get(0))
            .expect("таблица files есть");
        assert_eq!(files, 0);
        assert!(db.is_file(), "БД создана по пути из конфига");
        // desktop-поведение (`read_only_conns: false`): читатель открывает ту же БД.
        let reader = ctx.connect().expect("connect читателя");
        let stats = hds_core::db::stats(&reader).expect("stats");
        assert_eq!(stats.chunks, 0);
        assert!(stats.by_kind.is_empty());
    }
}
