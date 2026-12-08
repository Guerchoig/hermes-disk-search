//! Карточка «Сервисы»: состояние ролей служб и действия над ними (V2-19).
//! Перенесено из `lib.rs` без изменения поведения
//! (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_D.md` §4).

use hds_core::config::{self, load, Config};
use serde_json::{json, Value};

use crate::{
    control_reply, hds_exe, json_ok, service_state_json, wait_stopped, Reply, RESTART_STOP_TIMEOUT,
};

// --- T2 (M7, PLAN_M7_UI_CONTROL.md §3.2/§3.5): /api/services -----------------

/// Действия `POST /api/services` (контракт §3.2).
const SERVICE_ACTIONS: [&str; 5] = ["install", "uninstall", "start", "stop", "restart"];

/// `GET /api/services` для явного профиля (тесты — без чтения боевого `config.yaml`).
///
/// desktop: `services` пуст, `hint` объясняет почему (служб нет). server: 4 роли
/// с живым состоянием (`hds_core::service::status` — SCM `sc query`/`qc`, launchd).
pub fn services_json_profile(profile: config::Profile) -> Value {
    if !profile.is_server() {
        return json!({
            "profile": profile.as_str(),
            "services": [],
            "hint": "службы доступны только в server-профиле: desktop использует автозапуск задачами Планировщика"
        });
    }
    let services: Vec<Value> = hds_core::service::ROLES
        .iter()
        .map(|r| service_state_json(r))
        .collect();
    json!({ "profile": profile.as_str(), "services": services, "hint": "" })
}

/// `GET /api/services` — профиль берётся из конфига.
pub fn services_json() -> Value {
    services_json_with(&load())
}

/// То же с уже прочитанным конфигом (V2-25). Нечитаемый конфиг — `Config::Null`,
/// а значит профиль `desktop` (прежняя семантика `unwrap_or(Config::Null)`).
pub(crate) fn services_json_with(cfg: &hds_core::error::Result<Config>) -> Value {
    let profile = match cfg {
        Ok(c) => config::profile(c),
        Err(_) => config::profile(&Config::Null),
    };
    services_json_profile(profile)
}

/// `POST /api/services {role, action}` — валидация входа и выполнение (контракт §3.2).
///
/// Неизвестная роль/действие → `400 {error, hint}` (до профиля, без SCM). Дальше —
/// профиль/права (§3.5); сам POST уже под admin-гейтом/CSRF/аудитом `admin_op`.
pub fn services_action_json(body: &str) -> Reply {
    services_action_json_with(body, &load())
}

/// То же с уже прочитанным конфигом (V2-25). Валидация роли/действия идёт **до**
/// разбора конфига: неизвестная роль → `400` даже при битом YAML.
pub(crate) fn services_action_json_with(
    body: &str,
    cfg: &hds_core::error::Result<Config>,
) -> Reply {
    let v = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let role_raw = v.get("role").and_then(|x| x.as_str()).unwrap_or("").trim();
    let action = v
        .get("action")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim();
    let Some(role) = hds_core::service::parse_role(role_raw) else {
        return (
            400,
            "application/json",
            json!({
                "error": format!("неизвестная роль: '{role_raw}'"),
                "hint": format!("роли: {}", hds_core::service::ROLES.join("|"))
            })
            .to_string(),
        );
    };
    if !SERVICE_ACTIONS.contains(&action) {
        return (
            400,
            "application/json",
            json!({
                "error": format!("неизвестное действие: '{action}'"),
                "hint": "install|uninstall|start|stop|restart"
            })
            .to_string(),
        );
    }
    let profile = match cfg {
        Ok(c) => config::profile(c),
        Err(_) => config::profile(&Config::Null),
    };
    services_action_profile(profile, role, action)
}

/// `POST /api/services` для явного профиля (тесты desktop без SCM).
///
/// desktop → `{ok:false, msg, hint}` (действия отклоняются); server → `control`
/// по роли с путём к `hds.exe` из [`hds_exe`].
pub fn services_action_profile(profile: config::Profile, role: &str, action: &str) -> Reply {
    if !profile.is_server() {
        return json_ok(json!({
            "ok": false,
            "msg": "управление службами доступно только в server-профиле",
            "hint": "desktop-профиль: автозапуск задачами Планировщика, OS-служб нет",
            "state": Value::Null
        }));
    }
    let Some(exe) = hds_exe() else {
        return json_ok(json!({
            "ok": false,
            "msg": "не найден бинарь hds (рядом с UI / bin / target/{release,debug})",
            "state": Value::Null
        }));
    };
    match action {
        "install" | "uninstall" | "start" | "stop" => {
            let r = hds_core::service::control(action, role, &exe);
            json_ok(control_reply(action, role, &r))
        }
        "restart" => services_restart(role, &exe),
        other => json_ok(json!({
            "ok": false,
            "msg": format!("действие не поддержано: {other}"),
            "state": Value::Null
        })),
    }
}

/// `restart` = stop + start; для роли `ui` (UI сам себя) — отложенный detached helper.
///
/// M8 T0 (M7-2, код-ревью M7): `sc.exe stop`/`launchctl kill` асинхронны — перед `start`
/// ждём фактического останова (bounded), иначе `start` мог вернуть 1053/1062 («служба не в
/// том состоянии») при удачном стопе. Диагностика таймаута — в `hint`.
fn services_restart(role: &str, exe: &std::path::Path) -> Reply {
    if role == "ui" {
        return services_restart_ui();
    }
    let stop = hds_core::service::control("stop", role, exe);
    if !stop.ok() {
        return json_ok(control_reply("stop", role, &stop));
    }
    let stopped = wait_stopped(role, RESTART_STOP_TIMEOUT);
    let start = hds_core::service::control("start", role, exe);
    let mut body = control_reply(if start.ok() { "restart" } else { "start" }, role, &start);
    if !stopped {
        body["hint"] = json!(
            "служба не перешла в stopped за отведённое время — проверьте состояние и повторите restart"
        );
    }
    json_ok(body)
}

/// Перезапуск обслуживающей роли `ui`: синхронный `stop` убил бы процесс до отдачи
/// ответа, поэтому запускаем detached helper и отвечаем сразу (страница не виснет).
#[cfg(windows)]
fn services_restart_ui() -> Reply {
    if spawn_deferred_restart("ui") {
        json_ok(json!({
            "ok": true,
            "msg": "перезапуск службы ui запланирован (detached helper, ~2 c)",
            "state": Value::Null
        }))
    } else {
        json_ok(json!({
            "ok": false,
            "msg": "не удалось запланировать перезапуск службы ui",
            "hint": "перезапустите извне: hds service stop ui && hds service start ui",
            "state": Value::Null
        }))
    }
}

/// Перезапуск `ui` на прочих платформах — честный отказ (служб/`launchctl` нет смысла
/// дёргать из самого процесса).
#[cfg(not(windows))]
fn services_restart_ui() -> Reply {
    json_ok(json!({
        "ok": false,
        "msg": "перезапуск службы ui из самого UI не поддержан на этой платформе",
        "hint": "используйте launchctl/службу извне",
        "state": Value::Null
    }))
}

/// Отложенный перезапуск службы: detached `cmd` (переживёт остановку UI) —
/// пауза → `sc stop` → пауза → `sc start`. `ping` как пауза (в DETACHED нет консоли
/// для `timeout`), вывод глушится. Возвращает `true`, если процесс запущен.
#[cfg(windows)]
fn spawn_deferred_restart(role: &str) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    let name = hds_core::service::service_name(role);
    let script = format!(
        "ping -n 3 127.0.0.1 >nul & sc.exe stop {name} & ping -n 3 127.0.0.1 >nul & sc.exe start {name}"
    );
    std::process::Command::new("cmd.exe")
        .args(["/C", &script])
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}
