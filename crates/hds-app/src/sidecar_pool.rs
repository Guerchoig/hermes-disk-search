//! Пул общих sidecar-воркеров: переиспользование Python-процесса между запросами.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 15» (и §1.2, проблема 3: «sidecar
//! запускается/останавливается на каждый запрос — нет pooling»). До шага
//! контекст держал **один** слот: воркер поднимался лениво и заменялся, если
//! вышел по idle-таймауту. Под нагрузкой этого мало — `hds_search` работает с
//! воркером через `Mutex` внутри [`Sidecar`], поэтому параллельные запросы
//! выстраивались в очередь к одному процессу.
//!
//! Здесь — пул: [`SidecarPool::acquire`] выдаёт свободного воркера (или
//! поднимает нового, пока не исчерпан лимит [`MAX_LIVE`]), а RAII-обёртка
//! [`PooledSidecar`] при разрушении возвращает его в пул
//! ([`SidecarPool::release`]). Свойства, которые обязаны сохраниться
//! (HANDOFF §7, шаг 15):
//!
//! * воркер по-прежнему **ленивый**: пул пуст, пока не пришёл первый запрос;
//! * idle-таймаут воркера (60 с в [`Sidecar::spawn`]) и остановка по EOF stdin
//!   не отменяются — простаивающий процесс выходит сам, а пул выбрасывает
//!   мёртвых при выдаче, то есть процесс не живёт дольше, чем раньше;
//! * простаивающих держим не больше [`MAX_IDLE`] — лишние закрываются сразу;
//! * контексты с разным фильтром проектов делят **один** пул
//!   ([`crate::AppContext::with_filter`]), поэтому «воркер на запрос» не
//!   возвращается.
//!
//! Пул параметризован типом воркера ([`PoolWorker`]): боевой [`Sidecar`] требует
//! Python и NER, а тесты пула проверяют учёт, лимиты и RAII на поддельном
//! воркере — без интерпретатора.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use hds_core::error::{CoreError, Result};
use hds_index::Sidecar;

/// Максимум одновременно живых воркеров процесса (включая простаивающих).
///
/// Каждый воркер — отдельный Python-процесс (~100 МиБ), поэтому параллелизм
/// ограничен: 4 покрывают одновременные запросы к `hds ui`/`hds mcp-http`, не
/// давая интерпретаторам съесть память.
pub const MAX_LIVE: usize = 4;

/// Сколько простаивающих воркеров держим для переиспользования.
///
/// Остальные закрываются сразу после возврата: держать больше — только память.
pub const MAX_IDLE: usize = 2;

/// Воркер, которым управляет пул.
///
/// Трейт отделяет учёт от конкретного [`Sidecar`]: тесты пула не поднимают
/// Python (как `Anonymizer`/`TextExtractor` в `hds-agent::mirror`).
pub trait PoolWorker: Send + 'static {
    /// Живой ли процесс (idle-таймаут или падение уже убили его?).
    fn is_alive(&self) -> bool;
    /// Штатная остановка (`shutdown` → EOF stdin).
    fn shutdown(&self);
}

impl PoolWorker for Sidecar {
    fn is_alive(&self) -> bool {
        Sidecar::is_alive(self)
    }

    fn shutdown(&self) {
        Sidecar::shutdown(self);
    }
}

/// Учёт пула: простаивающие воркеры и число живых процессов.
struct Inner<W> {
    /// Свободные воркеры (последний — самый «свежий»).
    idle: Vec<W>,
    /// Сколько процессов живо: в [`Inner::idle`] плюс выданные в [`PooledSidecar`].
    live: usize,
}

/// Пул sidecar-воркеров процесса.
pub struct SidecarPool<W: PoolWorker = Sidecar> {
    /// Как поднять воркера (боевой — [`spawn_sidecar`], тесты — свой).
    spawn: Box<dyn Fn() -> Result<W> + Send + Sync>,
    max_live: usize,
    max_idle: usize,
    inner: Mutex<Inner<W>>,
    /// Сигнал ожидающим [`SidecarPool::acquire`], что воркер освободился.
    ready: Condvar,
}

impl SidecarPool<Sidecar> {
    /// Пул боевых воркеров извлечения для корня проекта.
    ///
    /// Python ищется при первом обращении (лениво) — как раньше в
    /// [`crate::AppContext::sidecar`].
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self::with_spawn(move || spawn_sidecar(&root))
    }
}

impl<W: PoolWorker> SidecarPool<W> {
    /// Пул с фабрикой воркеров и лимитами по умолчанию.
    pub fn with_spawn<F>(spawn: F) -> SidecarPool<W>
    where
        F: Fn() -> Result<W> + Send + Sync + 'static,
    {
        SidecarPool::with_limits(spawn, MAX_LIVE, MAX_IDLE)
    }

    /// Пул с явными лимитами (тесты, диагностика).
    pub fn with_limits<F>(spawn: F, max_live: usize, max_idle: usize) -> SidecarPool<W>
    where
        F: Fn() -> Result<W> + Send + Sync + 'static,
    {
        let max_live = max_live.max(1);
        let max_idle = max_idle.min(max_live);
        SidecarPool {
            spawn: Box::new(spawn),
            max_live,
            max_idle,
            inner: Mutex::new(Inner {
                idle: Vec::new(),
                live: 0,
            }),
            ready: Condvar::new(),
        }
    }

    /// Лимит одновременно живых воркеров.
    pub fn max_live(&self) -> usize {
        self.max_live
    }

    /// Сколько простаивающих воркеров держим.
    pub fn max_idle(&self) -> usize {
        self.max_idle
    }

    /// Сколько процессов живо сейчас (простаивают + выданы).
    pub fn live(&self) -> usize {
        self.lock_inner().map(|g| g.live).unwrap_or(0)
    }

    /// Сколько воркеров простаивает (готовы к выдаче).
    pub fn idle(&self) -> usize {
        self.lock_inner().map(|g| g.idle.len()).unwrap_or(0)
    }

    /// Взять воркера: свободного из пула, иначе — нового (если лимит не исчерпан),
    /// иначе — ждать, пока кто-нибудь вернёт своего.
    ///
    /// Ожидание вместо ошибки сохраняет прежнее поведение (`AppContext::sidecar`
    /// сериализовал запросы на одном воркере): под нагрузкой запросы идут по мере
    /// освобождения процессов, а не падают.
    pub fn acquire(self: &Arc<Self>) -> Result<PooledSidecar<W>> {
        let mut inner = self.lock_inner()?;
        loop {
            // Простаивающие: мёртвых (idle-таймаут 60 с / падение) выбрасываем —
            // процесс уже не жив, `Drop` воркера ничего не держит.
            while let Some(worker) = inner.idle.pop() {
                if worker.is_alive() {
                    return Ok(PooledSidecar::new(Arc::clone(self), worker));
                }
                inner.live = inner.live.saturating_sub(1);
            }
            if inner.live < self.max_live {
                inner.live += 1;
                drop(inner);
                match (self.spawn)() {
                    Ok(worker) => return Ok(PooledSidecar::new(Arc::clone(self), worker)),
                    Err(error) => {
                        // Слот не занимаем: следующий вызов попробует снова.
                        let mut inner = self.lock_inner()?;
                        inner.live = inner.live.saturating_sub(1);
                        drop(inner);
                        self.ready.notify_one();
                        return Err(error);
                    }
                }
            }
            inner = self
                .ready
                .wait(inner)
                .map_err(|_| CoreError::Other("sidecar: блокировка отравлена".into()))?;
        }
    }

    /// Вернуть воркера в пул (зовёт [`PooledSidecar`] при разрушении).
    ///
    /// Возвращает только живого и только пока простаивающих меньше
    /// [`SidecarPool::max_idle`]; остальных закрывает — пул не держит процесс
    /// дольше, чем это делал один слот.
    pub fn release(&self, worker: W) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(_) => {
                // Блокировка отравлена: пул больше не обслуживает, но процесс
                // закрываем, чтобы не оставить висящий Python.
                worker.shutdown();
                return;
            }
        };
        if worker.is_alive() && inner.idle.len() < self.max_idle {
            inner.idle.push(worker);
            drop(inner);
            self.ready.notify_one();
            return;
        }
        inner.live = inner.live.saturating_sub(1);
        drop(inner);
        worker.shutdown();
        self.ready.notify_one();
    }

    /// Заблокировать учёт с человеческой ошибкой вместо паники на отравлении.
    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, Inner<W>>> {
        self.inner
            .lock()
            .map_err(|_| CoreError::Other("sidecar: блокировка отравлена".into()))
    }
}

/// Воркер, выданный пулом; возвращается в пул при разрушении (RAII).
///
/// `Deref` до воркера: вызывающий работает с ним как с `&Sidecar`
/// (`hds_search::search(…, &pooled, …)`), а учёт пула остаётся внутри.
pub struct PooledSidecar<W: PoolWorker = Sidecar> {
    pool: Arc<SidecarPool<W>>,
    worker: Option<W>,
}

impl<W: PoolWorker> PooledSidecar<W> {
    fn new(pool: Arc<SidecarPool<W>>, worker: W) -> PooledSidecar<W> {
        PooledSidecar {
            pool,
            worker: Some(worker),
        }
    }

    /// Сам воркер (нужен там, где ждут именно `&W`, например `&Sidecar`).
    pub fn worker(&self) -> &W {
        self.worker.as_ref().expect("воркер выдан пулом")
    }
}

impl<W: PoolWorker> std::ops::Deref for PooledSidecar<W> {
    type Target = W;

    fn deref(&self) -> &W {
        self.worker()
    }
}

impl<W: PoolWorker> Drop for PooledSidecar<W> {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.pool.release(worker);
        }
    }
}

/// Поднять боевого воркера извлечения (текст ошибки — как в `AppContext`).
///
/// Публичная точка запуска: ею пользуются и пул ([`SidecarPool::new`]), и
/// пакетные операции интерфейсов (переиндексация/фоновая индексация в
/// `hds-mcp::tools`), где воркер нужен на один прогон, а не из пула.
pub fn spawn_sidecar(root: &Path) -> Result<Sidecar> {
    let py = hds_extract::discover_python(root).ok_or_else(|| {
        CoreError::Other(format!(
            "не найден интерпретатор воркера в {}",
            root.display()
        ))
    })?;
    Sidecar::spawn(&py, root, false)
}

#[cfg(test)]
mod tests {
    //! Учёт пула, лимиты и RAII — на поддельном воркере: Python и NER не нужны.

    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    /// Поддельный воркер: помнит свой номер, умеет «умирать», считает остановки.
    struct FakeWorker {
        id: usize,
        alive: Arc<AtomicBool>,
        stops: Arc<AtomicUsize>,
    }

    impl PoolWorker for FakeWorker {
        fn is_alive(&self) -> bool {
            self.alive.load(Ordering::SeqCst)
        }

        fn shutdown(&self) {
            self.stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Пул поддельных воркеров: счётчики создания/остановки видны тесту.
    struct Fake {
        pool: Arc<SidecarPool<FakeWorker>>,
        spawned: Arc<AtomicUsize>,
        stops: Arc<AtomicUsize>,
    }

    impl Fake {
        fn new(max_live: usize, max_idle: usize) -> Fake {
            let spawned = Arc::new(AtomicUsize::new(0));
            let stops = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&spawned);
            let stop_counter = Arc::clone(&stops);
            let pool = Arc::new(SidecarPool::with_limits(
                move || {
                    let id = counter.fetch_add(1, Ordering::SeqCst) + 1;
                    Ok(FakeWorker {
                        id,
                        alive: Arc::new(AtomicBool::new(true)),
                        stops: Arc::clone(&stop_counter),
                    })
                },
                max_live,
                max_idle,
            ));
            Fake {
                pool,
                spawned,
                stops,
            }
        }

        fn spawns(&self) -> usize {
            self.spawned.load(Ordering::SeqCst)
        }

        fn stops(&self) -> usize {
            self.stops.load(Ordering::SeqCst)
        }
    }

    /// Пул и обёртка обязаны быть `Send + Sync`: их держат в `Arc` внутри
    /// `AppContext`, который делят потоки запросов (компиляционная проверка).
    #[test]
    fn pool_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SidecarPool>();
        assert_send_sync::<PooledSidecar>();
        assert_send_sync::<SidecarPool<FakeWorker>>();
        assert_send_sync::<PooledSidecar<FakeWorker>>();
    }

    /// Воркер переиспользуется: второй запрос не поднимает новый Python.
    #[test]
    fn acquire_spawns_once_and_reuses_worker() {
        let fake = Fake::new(4, 2);
        let first = fake.pool.acquire().expect("воркер");
        let id = first.id;
        drop(first);
        assert_eq!(fake.pool.idle(), 1, "воркер вернулся в пул");
        let second = fake.pool.acquire().expect("воркер");
        assert_eq!(second.id, id, "тот же процесс");
        assert_eq!(fake.spawns(), 1, "второй Python не поднимали");
        assert_eq!(fake.pool.live(), 1);
    }

    /// Мёртвого воркера не храним: при возврате закрываем, при выдаче — заменяем.
    #[test]
    fn dead_worker_is_not_reused() {
        let fake = Fake::new(4, 2);
        let worker = fake.pool.acquire().expect("воркер");
        worker.alive.store(false, Ordering::SeqCst);
        drop(worker);
        assert_eq!(fake.pool.idle(), 0, "мёртвого в пул не кладём");
        assert_eq!(fake.stops(), 1, "процесс закрыт");
        assert_eq!(fake.pool.live(), 0);
        let next = fake.pool.acquire().expect("воркер");
        assert_eq!(next.id, 2, "поднят новый процесс");
        assert_eq!(fake.spawns(), 2);
    }

    /// Воркер мог выйти по idle-таймауту (60 с), пока лежал в пуле, — при
    /// выдаче это обнаруживается и заменяется свежим.
    #[test]
    fn worker_dead_in_idle_slot_is_replaced() {
        let fake = Fake::new(4, 2);
        let worker = fake.pool.acquire().expect("воркер");
        let alive = Arc::clone(&worker.alive);
        drop(worker);
        assert_eq!(fake.pool.idle(), 1);
        alive.store(false, Ordering::SeqCst);
        let next = fake.pool.acquire().expect("воркер");
        assert_eq!(next.id, 2, "мёртвый выброшен из пула");
        assert_eq!(fake.spawns(), 2);
    }

    /// Простаивающих держим не больше `max_idle`, остальные процессы закрываются.
    #[test]
    fn release_keeps_at_most_max_idle() {
        let fake = Fake::new(4, 1);
        let a = fake.pool.acquire().expect("a");
        let b = fake.pool.acquire().expect("b");
        let c = fake.pool.acquire().expect("c");
        assert_eq!(fake.pool.live(), 3);
        drop(a);
        assert_eq!(fake.pool.idle(), 1);
        drop(b);
        drop(c);
        assert_eq!(fake.pool.idle(), 1, "простаивающих не больше max_idle");
        assert_eq!(fake.pool.live(), 1);
        assert_eq!(fake.stops(), 2, "лишние закрыты сразу");
    }

    /// На лимите `acquire` ждёт освобождения, а не падает и не поднимает
    /// сверхлимитный процесс.
    #[test]
    fn acquire_waits_for_release_at_limit() {
        let fake = Fake::new(1, 1);
        let held = fake.pool.acquire().expect("воркер");
        let held_id = held.id;
        let pool = Arc::clone(&fake.pool);
        let (tx, rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let worker = pool.acquire().expect("воркер");
            tx.send(worker.id).expect("канал");
            worker
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "пока воркер занят, acquire ждёт"
        );
        drop(held);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5))
                .expect("воркер освободился"),
            held_id,
            "ожидавший получил тот же процесс"
        );
        let worker = waiter.join().expect("поток");
        drop(worker);
        assert_eq!(fake.spawns(), 1, "сверх лимита не поднимали");
    }

    /// Сбой запуска не занимает слот: следующий вызов пробует снова.
    #[test]
    fn spawn_error_does_not_leak_slot() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let pool: Arc<SidecarPool<FakeWorker>> = Arc::new(SidecarPool::with_limits(
            move || {
                let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    return Err(CoreError::Other("нет питона".into()));
                }
                Ok(FakeWorker {
                    id: n,
                    alive: Arc::new(AtomicBool::new(true)),
                    stops: Arc::new(AtomicUsize::new(0)),
                })
            },
            2,
            1,
        ));
        let error = match pool.acquire() {
            Ok(_) => panic!("первый запуск должен падать"),
            Err(error) => error,
        };
        assert!(
            error.message().contains("нет питона"),
            "{}",
            error.message()
        );
        assert_eq!(pool.live(), 0, "слот свободен после ошибки");
        let worker = pool.acquire().expect("второй запуск");
        assert_eq!(worker.id, 2);
        assert_eq!(pool.live(), 1);
    }

    /// Живая проба (нужен портативный Python): пул переиспользует настоящий
    /// процесс `hds-extract` — второй `acquire` возвращает тот же PID.
    ///
    /// Запуск явно: `cargo test -p hds-app live_pool_reuses_python -- --ignored`.
    /// Без интерпретатора проба просто пропускается (unit-тесты выше покрывают
    /// учёт пула без Python).
    #[test]
    #[ignore = "нужен портативный Python (sidecar/python)"]
    fn live_pool_reuses_python() {
        let root = hds_core::config::project_root();
        let pool = Arc::new(SidecarPool::new(root));
        let first = match pool.acquire() {
            Ok(worker) => worker,
            Err(_) => return,
        };
        let pid = first.pid();
        drop(first);
        assert_eq!(pool.idle(), 1, "живой воркер вернулся в пул");
        let second = pool.acquire().expect("воркер из пула");
        assert_eq!(second.pid(), pid, "тот же процесс переиспользован");
        assert_eq!(pool.live(), 1);
    }
}
