//! Живость и завершение процесса — минимальным FFI, без внешних крейтов.
//! Перенесено из `hds-llama/src/resident.rs` (там же — почему kernel32 объявляется
//! напрямую: `windows-sys` не подключаем, крейт должен остаться листом).

/// Жив ли процесс с таким pid.
pub fn pid_alive(pid: u32) -> bool {
    platform::alive(pid)
}

/// Завершить процесс (Windows — вместе с потомками: `taskkill /T /F`).
pub fn terminate(pid: u32) -> bool {
    platform::terminate(pid)
}

/// Проверка «процесс с таким pid жив» — минимальным FFI, без новых зависимостей.
///
/// На машине заказчика `crates.io` недоступен (грабли W2 §9.7 п.13), поэтому
/// вместо включения фич `windows-sys::Win32_System_Threading` объявляем две
/// функции kernel32 напрямую (kernel32 линкуется к процессу всегда).
#[cfg(windows)]
mod platform {
    use std::os::raw::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn GetExitCodeProcess(handle: *mut c_void, code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    /// `PROCESS_QUERY_LIMITED_INFORMATION`: прав достаточно, чтобы спросить
    /// состояние процесса (работает и для системных процессов).
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    /// `STILL_ACTIVE` — процесс ещё работает.
    const STILL_ACTIVE: u32 = 259;

    pub fn alive(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false; // нет такого процесса или нет прав
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }

    /// Завершить процесс вместе с потомками (`taskkill /T /F`).
    pub fn terminate(pid: u32) -> bool {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW: без мигающей консоли
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

#[cfg(unix)]
mod platform {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    /// `kill(pid, 0)` — проверка существования процесса без отправки сигнала.
    pub fn alive(pid: u32) -> bool {
        pid != 0 && unsafe { kill(pid as i32, 0) == 0 }
    }

    /// Завершить процесс (`kill -9`).
    pub fn terminate(pid: u32) -> bool {
        std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

#[cfg(not(any(windows, unix)))]
mod platform {
    /// На прочих платформах считаем процесс живым (лучше перестраховаться:
    /// второй владелец GPU опаснее, чем «не смог запуститься»).
    pub fn alive(_pid: u32) -> bool {
        true
    }

    /// Завершить процесс мы не умеем — сообщаем честно (вызывающий покажет ошибку).
    pub fn terminate(_pid: u32) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_pid_is_alive() {
        assert!(pid_alive(std::process::id()));
    }

    #[test]
    fn zero_pid_is_not_alive() {
        assert!(!pid_alive(0));
    }
}
