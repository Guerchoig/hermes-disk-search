//! Поиск и запуск исполняемых файлов проекта: общий код интерфейсов.
//!
//! До переноса эти четыре функции жили в `hds-ui/src/lib.rs` и использовались
//! там же демонами (автотранскрибация, индексация) и перезапуском `llm-host`.
//! Шаг 16 плана («`IndexService`») запускает демон индексации из `hds-app`,
//! поэтому хелперы переехали сюда **дословно**: сигнатуры, порядок поиска и
//! тексты ошибок не менялись. `hds-ui` реэкспортирует их как `crate::{…}`,
//! чтобы `transcribe.rs` и перезапуск резидента не правились.
//!
//! Границы: здесь только «где лежит бинарь» и «запустить/дождаться файла-сигнала».
//! Управление чужими процессами (`tasklist`/`taskkill`, pid-файл резидента)
//! остаётся у интерфейса — это не use case прикладного слоя.

use std::path::{Path, PathBuf};

use hds_core::config::project_root;

/// Найти исполняемый файл по списку имён: рядом с текущим exe, затем `bin/`,
/// `target/release`, `target/debug` (dev-дерево).
pub fn find_exe(names: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(d) = cur.parent() {
            dirs.push(d.to_path_buf());
        }
    }
    let root = project_root();
    dirs.push(root.join("bin"));
    dirs.push(root.join("target").join("release"));
    dirs.push(root.join("target").join("debug"));
    for d in dirs {
        for n in names {
            let c = d.join(n);
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

/// Путь к бинарю `hds(.exe)`: UI обычно запущен внутри него (`hds ui`), поэтому
/// сначала проверяем текущий процесс, затем — поиск рядом / `bin` / `target`.
pub fn hds_exe() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["hds.exe", "hds"]
    } else {
        &["hds", "hds.exe"]
    };
    if let Ok(cur) = std::env::current_exe() {
        if let Some(n) = cur.file_name().and_then(|n| n.to_str()) {
            if names.contains(&n) {
                return Some(cur);
            }
        }
    }
    find_exe(names)
}

/// Запустить процесс **detached** (без окна, без наследования stdio) — общий путь для
/// резидента `llm-host` и обоих демонов (автотранскрибации и индексации).
pub fn spawn_detached(exe: &Path, args: &[&str], cwd: &Path) -> Result<u32, String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map(|c| c.id()).map_err(|e| e.to_string())
}

/// Жив ли демон по своему lock-файлу: `!lock_is_stale` (порт проверки из UI).
///
/// `watch.lock`, `sync.lock`, `transcribe.lock` — все проверялись одинаково:
/// pid из файла либо пустой/мёртвый. Логика — домена, здесь только фасад.
pub fn daemon_alive(lock: &Path) -> bool {
    !hds_index::watch::lock_is_stale(lock)
}

/// Дождаться нужного состояния файла-сигнала — не дольше `secs` секунд.
pub fn wait_file(path: &Path, want_present: bool, secs: u64) -> bool {
    for _ in 0..secs.saturating_mul(4).max(1) {
        if path.exists() == want_present {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    path.exists() == want_present
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Временный каталог с уборкой (тесты `hds-app` не пишут в репозиторий).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let p = std::env::temp_dir().join(format!(
                "hds-app-process-{tag}-{}-{:?}",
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

    /// `wait_file` с нулевым таймаутом — одна проверка без сна: так тест не тормозит
    /// прогон, а оба состояния файла-сигнала проверяются.
    #[test]
    fn wait_file_reports_presence_and_absence() {
        let dir = TempDir::new("wait");
        let present = dir.path().join("watch.lock");
        let missing = dir.path().join("index.stop");
        std::fs::write(&present, b"").expect("файл-сигнал");

        assert!(wait_file(&present, true, 0), "файл есть — ждать нечего");
        assert!(wait_file(&missing, false, 0), "файла нет — это и ждали");
        assert!(!wait_file(&missing, true, 0), "появления файла нет");
        assert!(!wait_file(&present, false, 0), "исчезновения файла не было");
    }

    /// `find_exe` не находит заведомо отсутствующее имя (и не паникует, если
    /// `target/{release,debug}` в дереве нет).
    #[test]
    fn find_exe_returns_none_for_unknown_name() {
        assert!(find_exe(&["hds-definitely-not-a-binary-16-1"]).is_none());
    }
}
