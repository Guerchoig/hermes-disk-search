//! `IndexService` — use case-ы индексации и демона индексации
//! (`docs/archive/ARCHITECTURE_REFACTOR_PLAN_STEPS_16_17.md` §3, шаг 16).
//!
//! До шага 16 эта логика была скопирована в двух интерфейсах:
//! `hds-ui::index_action`/`run_index_bg`/`watch_*` и `hds-mcp::tools`
//! (`index_status`, `start_indexing`, `stop_indexing`, `reindex_path`) — каждый со
//! своим флагом «индексация идёт», своим `connect` и своим запуском sidecar.
//! Здесь одна реализация; интерфейсы остаются рендером (JSON в UI, текст в MCP).
//!
//! Что важно сохранить (контракт интерфейсов):
//! * флаг «идёт» — **на процесс** (у `hds ui` и `hds mcp` свои процессы и свои
//!   флаги), плюс heartbeat-файл с окном 30 с (кросс-процессный признак);
//! * ошибки фонового прогона не пробрасываются вызывающему: `start` отвечает
//!   сразу, результат виден через `snapshot`/heartbeat (прежнее поведение);
//! * файлы-сигналы те же: `index.stop`, `index.pause` в корне проекта;
//! * тексты сообщений остаются у интерфейсов — сервис отдаёт данные
//!   ([`StartOutcome`], [`IndexSnapshot`], [`ReindexOutcome`]) и ошибки.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use hds_core::config::Config;
use hds_core::db;
use hds_core::error::{CoreError, Result};
use hds_index::heartbeat::{self, HeartbeatFile};
use hds_index::lag::{self, ProjectLag};
use hds_index::watch::lock_is_stale;
use hds_index::RunIndexArgs;

use crate::context::AppContext;
use crate::process::{hds_exe, spawn_detached, wait_file};

/// Окно живости heartbeat: индексация считается идущей, если файл моложе 30 с.
///
/// То же значение было зашито в `hds-ui` и `hds-mcp` (`heartbeat::index_running`).
pub const HEARTBEAT_MAX_AGE: f64 = 30.0;

/// Запущена ли фоновая индексация **этим процессом** интерфейса.
///
/// Один статик на процесс — раньше их было два (по одному в `hds-ui` и `hds-mcp`),
/// а `hds mcp-http`/`hds ui` делят процесс со своими сервисами.
static INDEXING: AtomicBool = AtomicBool::new(false);

/// Итог `start`: понятная интерфейсу причина вместо текста.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartOutcome {
    /// Фоновый прогон запущен этим вызовом.
    Started,
    /// Индексация уже идёт (флаг процесса или свежий heartbeat) — не запускаем.
    AlreadyRunning,
}

/// Состояние индекса для `index_status` (MCP) и `/api/status` (UI).
pub struct IndexSnapshot {
    /// Индексация идёт: флаг процесса или heartbeat ≤ [`HEARTBEAT_MAX_AGE`].
    pub running: bool,
    /// Содержимое `index.heartbeat.json` как есть (`None` — файла нет/битый).
    pub heartbeat: Option<serde_json::Value>,
    /// Счётчики БД (`db::stats`): файлы по видам/статусам, чанки, ошибки.
    pub stats: db::Stats,
}

/// Итог переиндексации пути: путь нужен интерфейсу и в тексте успеха, и в ошибке.
pub struct ReindexOutcome {
    /// Абсолютный путь, который переиндексировали (как в прежних сообщениях).
    pub path: PathBuf,
    /// Счётчики прогона (`pipeline::run_index` возвращает JSON).
    pub counters: serde_json::Value,
}

/// Почему переиндексация не удалась — интерфейсы печатают три разных текста.
///
/// Прежние копии в UI/MCP различали «нет БД», «нет воркера» и сбой самого
/// прогона по пути; одной [`CoreError`] тут не хватает — по ней не восстановить,
/// какую строку показывать.
#[derive(Debug)]
pub enum ReindexError {
    /// Соединение с БД (писатель).
    Db(CoreError),
    /// Python-воркер извлечения/лемматизации.
    Worker(CoreError),
    /// Прогон конвейера по конкретному пути.
    Run { path: PathBuf, error: CoreError },
}

impl ReindexError {
    /// Текст причины (путь печатает вызывающий — он его знает).
    pub fn message(&self) -> String {
        match self {
            ReindexError::Db(e) | ReindexError::Worker(e) => e.message(),
            ReindexError::Run { error, .. } => error.message(),
        }
    }
}

impl std::fmt::Display for ReindexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// Почему не удалось посчитать отставание проекта: прежние тексты различали
/// «нет БД» и сбой самого запроса.
#[derive(Debug)]
pub enum ProjectStatusError {
    /// Соединение с БД (читатель).
    Db(CoreError),
    /// Запрос отставания (`lag::project_lag`).
    Query(CoreError),
}

impl ProjectStatusError {
    /// Текст причины для интерфейса.
    pub fn message(&self) -> String {
        match self {
            ProjectStatusError::Db(e) | ProjectStatusError::Query(e) => e.message(),
        }
    }
}

impl std::fmt::Display for ProjectStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// Сколько секунд ждём, что демон подхватит `watch.lock` при запуске.
pub const START_LOCK_WAIT_SECS: u64 = 15;

/// Сколько секунд по умолчанию ждём мягкой остановки демона (`stop` из UI).
pub const DEFAULT_STOP_WAIT_SECS: u64 = 15;

/// Сколько секунд ждём остановки при перезапуске (длинный обход — законный случай).
pub const RESTART_STOP_WAIT_SECS: u64 = 45;

/// Снимок демона `hds watch` — ровно ключи прежнего `watch_status()` из UI.
pub struct WatchSnapshot {
    /// Демон жив (`watch.lock` есть и не устарел).
    pub running: bool,
    /// Lock есть, но процесс из него мёртв или пустой — можно снимать.
    pub stale: bool,
    /// PID владельца lock (только пока `running`).
    pub pid: Option<u32>,
    /// Путь lock-файла (в JSON UI отдавался строкой).
    pub lock: String,
    /// Стоит `index.stop` — остановка запрошена.
    pub stop_requested: bool,
    /// Стоит `index.pause` — индексация на паузе.
    pub paused: bool,
    /// Индексация идёт (флаг процесса или heartbeat).
    pub indexing: bool,
    /// Эффективные корни индексации (`index.roots` или корни агента).
    pub roots: Vec<String>,
    /// Корни заданы анонимной зоной (`agent.enabled`) — UI блокирует поле.
    pub agent_roots: bool,
    /// Корень анонимной зоны (`agent.root`) как есть.
    pub agent_root: Option<String>,
}

/// Действие над демоном индексации (без `status` — это не действие, см. [`IndexService::watch_status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchAction {
    /// Запустить `hds watch` detached (`watch.lock` не даёт дублю).
    Start,
    /// Мягкая остановка: `index.stop` + ожидание ухода процесса.
    Stop,
    /// Остановка и запуск заново (UI склеивает сообщение «перезапуск: …»).
    Restart,
}

/// Причина и данные результата — тексты остаются у интерфейсов.
///
/// Варианты перечисляют ровно те ветки, что были в `watch_json`/`stop_watch`:
/// каждая несёт данные, подставлявшиеся в сообщение (путь, ошибка, секунды).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchMessage {
    /// `stop`: демон не запущен (заодно снимаем висящий `index.stop`).
    StopNotRunning,
    /// `stop`: не удалось поставить `index.stop`.
    StopWriteFailed { path: String, error: String },
    /// `stop`: демон вышел за отведённые секунды.
    Stopped,
    /// `stop`: сигнал поставлен, процесс ещё не вышел — UI честно показывает `pending`.
    StopPending { indexing: bool, wait_secs: u64 },
    /// `start`: демон уже запущен.
    StartAlreadyRunning,
    /// `start`: в конфиге нет корней — watcher вышел бы сразу.
    StartNoRoots,
    /// `start`: не нашли бинарь `hds`.
    StartExeNotFound,
    /// `start`: процесс не запустился.
    StartSpawnFailed { exe: String, error: String },
    /// `start`: watcher не занял `watch.lock` за отведённые секунды.
    StartLockTimeout { wait_secs: u64 },
    /// `start`: демон запущен.
    Started,
    /// `restart`: текущий watcher ещё завершается — повторить позже.
    RestartPending,
    /// `restart`: успешный итог запуска с префиксом «перезапуск: …».
    Restarted { inner: Box<WatchMessage> },
}

/// Результат действия над демоном: `ok`/`pending` + причина + снимок (если был).
pub struct WatchOutcome {
    /// Действие выполнено (у `stop` «ещё завершается» тоже `ok` — сигнал поставлен).
    pub ok: bool,
    /// Остановка запрошена, но процесс ещё жив в отведённые секунды.
    pub pending: bool,
    /// Причина/итог — интерфейс превращает его в прежний текст.
    pub message: WatchMessage,
    /// Состояние демона после действия (`None` — там, где UI его не отдавал).
    pub status: Option<WatchSnapshot>,
}

/// Признак индексации по одному heartbeat-файлу (без контекста).
///
/// Нужен интерфейсу, когда `config.yaml` не читается: [`IndexService::running`]
/// требует `AppContext`, а статус в UI в этом случае исторически показывался
/// деградированным (только heartbeat), а не ошибкой.
pub fn heartbeat_running(root: &Path) -> bool {
    heartbeat::index_running(&HeartbeatFile::new(root), HEARTBEAT_MAX_AGE)
}

/// Снимок демона по конфигу и корню — чистая функция (без обращения к контексту).
///
/// Нужна и методу [`IndexService::watch_status`], и интерфейсу в вырожденном
/// случае «конфиг не читается» (раньше UI отдавал статус с пустыми корнями,
/// а не ошибку — поведение сохраняется вызовом с `Config::Null`).
pub fn watch_snapshot(cfg: &Config, root: &Path, indexing: bool) -> WatchSnapshot {
    let lock = root.join("watch.lock");
    let stale = lock.exists() && lock_is_stale(&lock);
    let running = lock.exists() && !stale;
    let pid = std::fs::read_to_string(&lock)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|_| running);
    let roots: Vec<String> = hds_core::roots::effective_roots(cfg)
        .into_iter()
        .map(|r| r.path)
        .collect();
    WatchSnapshot {
        running,
        stale,
        pid,
        lock: lock.display().to_string(),
        stop_requested: root.join("index.stop").exists(),
        paused: root.join("index.pause").exists(),
        indexing,
        roots,
        agent_roots: hds_core::roots::agent_enabled(cfg),
        agent_root: hds_core::roots::agent_root(cfg),
    }
}

/// Индексация как use case: запуск, остановка, пауза, статус, переиндексация пути.
pub struct IndexService {
    ctx: Arc<AppContext>,
    /// Корень проекта — источник/приёмник файлов-сигналов и heartbeat.
    ///
    /// Хранится отдельно от `ctx.root()`, чтобы тесты работали во временном
    /// каталоге и не зависели от состояния репозитория.
    root: PathBuf,
}

impl IndexService {
    /// Сервис поверх процессного контекста (общий `AppContext` интерфейса).
    pub fn new(ctx: Arc<AppContext>) -> Self {
        let root = ctx.root().to_path_buf();
        IndexService { ctx, root }
    }

    /// Только флаг этого процесса (без чтения heartbeat) — для `/api/status`.
    pub fn process_flag(&self) -> bool {
        INDEXING.load(Ordering::Relaxed)
    }

    /// Индексация идёт: флаг процесса или свежий heartbeat (окно 30 с).
    pub fn running(&self) -> bool {
        self.process_flag() || heartbeat_running(&self.root)
    }

    /// Запустить индексацию в фоне (порт `start_indexing` и `index_action("start")`).
    ///
    /// Возвращается сразу: прогон идёт в отдельном потоке, его ошибки не
    /// пробрасываются (прежнее поведение обоих интерфейсов) — их видно по
    /// `snapshot`/heartbeat. Если индексация уже идёт, второй прогон не стартует.
    pub fn start(&self, full: bool) -> Result<StartOutcome> {
        if self.running() {
            return Ok(StartOutcome::AlreadyRunning);
        }
        INDEXING.store(true, Ordering::Relaxed);
        let ctx = Arc::clone(&self.ctx);
        let root = self.root.clone();
        std::thread::spawn(move || {
            let svc = IndexService { ctx, root };
            let _ = svc.run_index(full);
            INDEXING.store(false, Ordering::Relaxed);
        });
        Ok(StartOutcome::Started)
    }

    /// Остановка: `index.stop` в корне проекта (проверяется конвейером перед
    /// каждым файлом). `Ok`, даже если файл уже был — перезапись безвредна.
    pub fn stop(&self) -> Result<()> {
        let path = self.root.join("index.stop");
        std::fs::write(&path, b"")
            .map_err(|e| CoreError::Other(format!("не создать {}: {e}", path.display())))
    }

    /// Пауза (`index.pause` есть) или её снятие. Отсутствие файла при снятии — норма.
    pub fn set_paused(&self, paused: bool) -> Result<()> {
        let path = self.root.join("index.pause");
        let res = if paused {
            std::fs::write(&path, b"")
        } else {
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        };
        res.map_err(|e| CoreError::Other(format!("{}: {e}", path.display())))
    }

    /// Переиндексация файла/папки (порт `reindex_path`): одиночный путь, полный
    /// разбор, без prune.
    pub fn reindex_path(&self, path: &str) -> std::result::Result<ReindexOutcome, ReindexError> {
        let conn = self.ctx.connect_rw().map_err(ReindexError::Db)?;
        let side = self.ctx.sidecar().map_err(ReindexError::Worker)?;
        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| Path::new(path).to_path_buf());
        let args = RunIndexArgs {
            single_paths: Some(vec![abs.clone()]),
            full: true,
            prune: false,
            quiet: true,
            ..RunIndexArgs::default()
        };
        let counters = hds_index::pipeline::run_index(
            &conn,
            &self.ctx.cfg,
            &self.ctx.embedder,
            side.worker(),
            side.worker(),
            &args,
        )
        .map_err(|error| ReindexError::Run {
            path: abs.clone(),
            error,
        })?;
        Ok(ReindexOutcome {
            path: abs,
            counters,
        })
    }

    /// Снимок состояния индекса (счётчики БД + heartbeat + признак «идёт»).
    pub fn snapshot(&self) -> Result<IndexSnapshot> {
        let conn = self.ctx.connect()?;
        // Сбой подсчёта не превращает статус в ошибку: `hds-mcp` и `hds-ui`
        // печатали пустые счётчики (прежнее `unwrap_or_default`/`if let Ok`).
        let stats = db::stats(&conn).unwrap_or_default();
        let hb = HeartbeatFile::new(&self.root);
        Ok(IndexSnapshot {
            running: self.running(),
            heartbeat: hb.read(),
            stats,
        })
    }

    /// Отставание индекса по проекту (TR-4.7): всего/готово/в очереди/ошибки.
    pub fn project_status(
        &self,
        project: &str,
    ) -> std::result::Result<ProjectLag, ProjectStatusError> {
        let conn = self.ctx.connect().map_err(ProjectStatusError::Db)?;
        lag::project_lag(&conn, &self.ctx.cfg, project).map_err(ProjectStatusError::Query)
    }

    /// Фоновый прогон конвейера (тело прежних `run_index_bg`/`run_indexing`).
    ///
    /// Перед запуском снимает `index.stop`: иначе прогон завершится на первом же
    /// файле (остался от прошлой остановки).
    fn run_index(&self, full: bool) -> Result<serde_json::Value> {
        let conn = self.ctx.connect_rw()?;
        let stop = self.root.join("index.stop");
        if stop.exists() {
            let _ = std::fs::remove_file(&stop);
        }
        let side = self.ctx.sidecar()?;
        let args = RunIndexArgs {
            full,
            prune: true,
            quiet: true,
            ..RunIndexArgs::default()
        };
        hds_index::pipeline::run_index(
            &conn,
            &self.ctx.cfg,
            &self.ctx.embedder,
            side.worker(),
            side.worker(),
            &args,
        )
    }

    /// Снимок демона `hds watch` (порт `watch_status` из UI).
    pub fn watch_status(&self) -> WatchSnapshot {
        watch_snapshot(&self.ctx.cfg, &self.root, self.running())
    }

    /// Действие над демоном с таймаутом по умолчанию (`stop` ждёт 15 с).
    pub fn watch(&self, action: WatchAction) -> Result<WatchOutcome> {
        Ok(self.watch_timeout(action, DEFAULT_STOP_WAIT_SECS))
    }

    /// То же с явным таймаутом ожидания остановки (UI: `stop` 15 с, `restart` 45 с).
    pub fn watch_timeout(&self, action: WatchAction, wait_secs: u64) -> WatchOutcome {
        match action {
            WatchAction::Start => self.watch_start(),
            WatchAction::Stop => self.watch_stop(wait_secs),
            WatchAction::Restart => self.watch_restart(wait_secs),
        }
    }

    /// Мягкая остановка: `index.stop` + ожидание ухода процесса (прежний `stop_watch`).
    fn watch_stop(&self, wait_secs: u64) -> WatchOutcome {
        let status = self.watch_status();
        let stop = self.root.join("index.stop");
        if !status.running {
            // Висящий сигнал от прошлой остановки снимаем — иначе новый watcher
            // завершится на первом же файле.
            let _ = std::fs::remove_file(&stop);
            return WatchOutcome {
                ok: true,
                pending: false,
                message: WatchMessage::StopNotRunning,
                status: Some(status),
            };
        }
        if let Err(e) = std::fs::write(&stop, b"") {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::StopWriteFailed {
                    path: stop.display().to_string(),
                    error: e.to_string(),
                },
                status: None,
            };
        }
        let lock = self.root.join("watch.lock");
        if wait_file(&lock, false, wait_secs) {
            return WatchOutcome {
                ok: true,
                pending: false,
                message: WatchMessage::Stopped,
                status: Some(self.watch_status()),
            };
        }
        let indexing = self.watch_status().indexing;
        WatchOutcome {
            ok: true,
            pending: true,
            message: WatchMessage::StopPending {
                indexing,
                wait_secs,
            },
            status: Some(self.watch_status()),
        }
    }

    /// Запуск `hds watch` detached (прежний `watch_json("start")`).
    fn watch_start(&self) -> WatchOutcome {
        let status = self.watch_status();
        if status.running {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::StartAlreadyRunning,
                status: Some(status),
            };
        }
        if status.roots.is_empty() {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::StartNoRoots,
                status: Some(status),
            };
        }
        let lock = self.root.join("watch.lock");
        let stop = self.root.join("index.stop");
        let _ = std::fs::remove_file(&lock); // устаревший lock не мешает старту
        let _ = std::fs::remove_file(&stop); // иначе новый watcher завершится сразу
        let Some(exe) = hds_exe() else {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::StartExeNotFound,
                status: None,
            };
        };
        if let Err(error) = spawn_detached(&exe, &["watch"], &self.root) {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::StartSpawnFailed {
                    exe: exe.display().to_string(),
                    error,
                },
                status: None,
            };
        }
        if !wait_file(&lock, true, START_LOCK_WAIT_SECS) {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::StartLockTimeout {
                    wait_secs: START_LOCK_WAIT_SECS,
                },
                status: Some(self.watch_status()),
            };
        }
        WatchOutcome {
            ok: true,
            pending: false,
            message: WatchMessage::Started,
            status: Some(self.watch_status()),
        }
    }

    /// Перезапуск: остановка → (если вышёл) запуск; UI склеивает «перезапуск: …».
    fn watch_restart(&self, wait_secs: u64) -> WatchOutcome {
        let stopped = self.watch_stop(wait_secs);
        if !stopped.ok {
            return stopped;
        }
        if stopped.pending {
            return WatchOutcome {
                ok: false,
                pending: false,
                message: WatchMessage::RestartPending,
                status: stopped.status,
            };
        }
        let mut res = self.watch_start();
        res.message = WatchMessage::Restarted {
            inner: Box::new(res.message),
        };
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Флаг процесса — глобальный статик: тесты, которые его трогают, идут по очереди.
    static FLAG_LOCK: Mutex<()> = Mutex::new(());

    /// Временный каталог с уборкой (тесты `hds-app` не пишут в репозиторий).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let p = std::env::temp_dir().join(format!(
                "hds-app-index-{tag}-{}-{:?}",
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

    /// Сервис с контекстом на временную БД и корнем во временном каталоге:
    /// ни `index.pause`/`index.stop`, ни heartbeat репозитория не участвуют.
    fn service(dir: &TempDir) -> IndexService {
        let cfg: hds_core::config::Config = serde_yaml::from_str(&format!(
            "db_path: '{}'\ndb:\n  read_only_conns: false\n",
            dir.path().join("index.db").display()
        ))
        .expect("yaml");
        let ctx = Arc::new(AppContext::from_config(cfg, None).expect("ctx"));
        IndexService {
            ctx,
            root: dir.path().to_path_buf(),
        }
    }

    /// `index.pause` и `index.stop` — ровно те же файлы в корне проекта, что и раньше.
    #[test]
    fn signal_files_are_written_and_removed() {
        let dir = TempDir::new("signals");
        let svc = service(&dir);
        let pause = dir.path().join("index.pause");
        let stop = dir.path().join("index.stop");

        svc.set_paused(true).expect("пауза");
        assert!(pause.exists(), "index.pause создан");
        svc.set_paused(false).expect("снятие паузы");
        assert!(!pause.exists(), "index.pause удалён");
        svc.set_paused(false).expect("снятие без файла — не ошибка");

        svc.stop().expect("стоп");
        assert!(stop.exists(), "index.stop создан");
    }

    /// Без флага и без heartbeat индексация не идёт; пустая БД даёт нулевой снимок.
    #[test]
    fn snapshot_of_idle_service_is_empty() {
        let _guard = FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("idle");
        let svc = service(&dir);
        assert!(!svc.process_flag(), "флаг процесса сброшен");
        assert!(!svc.running(), "нет ни флага, ни heartbeat");

        let snap = svc.snapshot().expect("снимок");
        assert!(!snap.running);
        assert!(snap.heartbeat.is_none(), "heartbeat во временном корне нет");
        assert_eq!(snap.stats.chunks, 0);
        assert!(snap.stats.by_kind.is_empty());
        assert!(snap.stats.errors.is_empty());
    }

    /// Второй запуск при поднятом флаге не стартует прогон и сообщает причину.
    #[test]
    fn start_reports_already_running_when_flag_is_set() {
        let _guard = FLAG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("already");
        let svc = service(&dir);
        INDEXING.store(true, Ordering::Relaxed);
        let outcome = svc.start(false);
        INDEXING.store(false, Ordering::Relaxed);
        assert_eq!(outcome.expect("итог"), StartOutcome::AlreadyRunning);
    }

    /// Отставание по проекту на пустой БД: нули, без ошибки (запрос читателя).
    #[test]
    fn project_status_of_empty_db_is_zero() {
        let dir = TempDir::new("lag");
        let svc = service(&dir);
        let lag = svc.project_status("P0001").expect("отставание");
        assert_eq!(lag.project, "P0001");
        assert_eq!(lag.total, 0);
        assert_eq!(lag.done, 0);
        assert_eq!(lag.pending, 0);
        assert_eq!(lag.errors, 0);
        assert!(!lag.building);
    }

    /// Конфиг сервиса на временную БД + (необязательно) корень анонимной зоны.
    fn cfg_with_agent(dir: &TempDir, agent_root: Option<&Path>) -> hds_core::config::Config {
        let agent = match agent_root {
            Some(root) => format!("agent:\n  enabled: true\n  root: '{}'\n", root.display()),
            None => String::new(),
        };
        serde_yaml::from_str(&format!(
            "db_path: '{}'\ndb:\n  read_only_conns: false\n{agent}",
            dir.path().join("index.db").display()
        ))
        .expect("yaml")
    }

    /// Простаивающий демон: нет lock, нет сигналов, корней нет, индекс не идёт.
    #[test]
    fn watch_snapshot_of_idle_daemon_is_empty() {
        let dir = TempDir::new("watch-idle");
        let cfg = cfg_with_agent(&dir, None);
        let snap = watch_snapshot(&cfg, dir.path(), false);
        assert!(!snap.running);
        assert!(!snap.stale);
        assert!(snap.pid.is_none());
        assert!(
            snap.lock.ends_with("watch.lock"),
            "путь lock: {}",
            snap.lock
        );
        assert!(!snap.stop_requested);
        assert!(!snap.paused);
        assert!(!snap.indexing);
        assert!(snap.roots.is_empty(), "index.roots не задан");
        assert!(!snap.agent_roots);
        assert!(snap.agent_root.is_none());
    }

    /// Состояние lock: пустой файл — устаревший; свой PID — живой демон.
    #[test]
    fn watch_snapshot_distinguishes_stale_and_live_lock() {
        let dir = TempDir::new("watch-lock");
        let cfg = cfg_with_agent(&dir, None);
        let lock = dir.path().join("watch.lock");

        std::fs::write(&lock, b"").expect("пустой lock");
        let stale = watch_snapshot(&cfg, dir.path(), false);
        assert!(stale.stale, "пустой lock устарел");
        assert!(!stale.running);
        assert!(stale.pid.is_none());

        std::fs::write(&lock, std::process::id().to_string()).expect("свой pid");
        let live = watch_snapshot(&cfg, dir.path(), true);
        assert!(live.running, "PID живого процесса — работающий демон");
        assert!(!live.stale);
        assert_eq!(live.pid, Some(std::process::id()));
        assert!(live.indexing, "признак индексации пробрасывается как есть");
    }

    /// Корни анонимной зоны: `agent.enabled` + проекты в каталоге агента.
    #[test]
    fn watch_snapshot_lists_agent_roots() {
        let dir = TempDir::new("watch-agent");
        let agent_root = dir.path().join("agent");
        let workspace = agent_root.join("P0001").join("workspace");
        std::fs::create_dir_all(&workspace).expect("проект агента");
        std::fs::write(workspace.join("note.txt"), b"x").expect("непустой workspace");
        let cfg = cfg_with_agent(&dir, Some(&agent_root));
        let snap = watch_snapshot(&cfg, dir.path(), false);
        assert!(snap.agent_roots, "корни заданы агентом");
        assert_eq!(
            snap.agent_root.as_deref(),
            Some(agent_root.to_str().unwrap())
        );
        assert_eq!(snap.roots.len(), 1, "один проект: {:?}", snap.roots);
        assert!(snap.roots[0].contains("P0001"), "{:?}", snap.roots);
    }

    /// `stop` при неработающем демоне: `ok`, `pending: false` и снятый `index.stop`.
    #[test]
    fn watch_stop_without_daemon_clears_signal() {
        let dir = TempDir::new("watch-stop");
        let svc = service(&dir);
        let stop = dir.path().join("index.stop");
        std::fs::write(&stop, b"").expect("висящий сигнал");

        let out = svc.watch(WatchAction::Stop).expect("стоп");
        assert!(out.ok);
        assert!(!out.pending);
        assert_eq!(out.message, WatchMessage::StopNotRunning);
        assert!(!stop.exists(), "висящий index.stop снят");
        let status = out.status.expect("статус в ответе");
        assert!(!status.running);
    }

    /// `start` без `index.roots` не запускает процесс и честно сообщает причину.
    #[test]
    fn watch_start_without_roots_is_refused() {
        let dir = TempDir::new("watch-noroots");
        let svc = service(&dir);
        let out = svc.watch(WatchAction::Start).expect("старт");
        assert!(!out.ok);
        assert!(!out.pending);
        assert_eq!(out.message, WatchMessage::StartNoRoots);
        assert!(
            !dir.path().join("watch.lock").exists(),
            "процесс не поднимали"
        );
    }

    /// `restart` без корней: остановка (уже не работает) → запуск отклонён,
    /// сообщение обёрнуто в «перезапуск: …» — как префикс в UI.
    #[test]
    fn watch_restart_without_roots_wraps_start_message() {
        let dir = TempDir::new("watch-restart");
        let svc = service(&dir);
        let out = svc.watch_timeout(WatchAction::Restart, RESTART_STOP_WAIT_SECS);
        assert!(!out.ok);
        assert_eq!(
            out.message,
            WatchMessage::Restarted {
                inner: Box::new(WatchMessage::StartNoRoots)
            }
        );
    }
}
