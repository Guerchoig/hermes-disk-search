//! Проверки GPU: наблюдаемость и карта ролей по устройствам.
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 10»: часть бывшего `diag.rs` —
//! `check_gpu_observability`, разбор `gpu.devices`/`llm.<role>.device`,
//! подсказка по пресету и живая проверка `check_gpu_roles_live`.
//! Поведение и тексты пунктов не менялись — это механический перенос.

use std::time::{SystemTime, UNIX_EPOCH};

use hds_core::config::{dig, Config};
use hds_core::http;
use serde_json::Value;

use super::Check;
use super::{role_addr, PROBE_TIMEOUT};

/// `gpu-observability` (L1, `W4_REPORT.md` §15): видно ли, **кто держит VRAM** и не
/// завис ли движок.
///
/// Источник — heartbeat резидента (`data/llm-host.heartbeat.json`, его пишет отдельный
/// поток `llm-host`), поэтому проверка работает **даже когда HTTP резидента молчит**
/// (ровно тот случай, который в инциденте §14 выглядел как «резидент не отвечает»).
/// Отдельно смотрим свежесть лога резидента: heartbeat живой, а лог молчит — движок
/// держит вызов.
pub fn check_gpu_observability(cfg: &Config) -> Check {
    // M2 T2: файлы резидента — в каталоге состояния (server — ProgramData /
    // Application Support), не в корне проекта.
    let data_root = hds_core::config::state_dir(cfg).join("data");
    let hb_path = data_root.join("llm-host.heartbeat.json");
    let log_path = data_root.join("logs").join("llm-host.log");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let log_age = std::fs::metadata(&log_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| now.saturating_sub(d.as_secs()));

    let title = "GPU: кто держит VRAM и занят ли движок";
    let hb: Option<serde_json::Value> = std::fs::read_to_string(&hb_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let Some(hb) = hb else {
        return Check::new("gpu-observability", "warn", title)
            .msg(format!(
                "heartbeat {} не найден — резидент не запущен или это сборка до L1",
                hb_path.display()
            ))
            .fix("запустите `llm_host run` (наблюдаемость L1, `W4_REPORT.md` §15)");
    };

    let ts = hb.get("ts_unix").and_then(|v| v.as_u64()).unwrap_or(0);
    let age = now.saturating_sub(ts);
    let busy = hb
        .get("busy")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let ours = hb.get("vram_ours_mib").and_then(|v| v.as_u64());
    let foreign = hb.get("vram_foreign_mib").and_then(|v| v.as_u64());
    let fresh = age <= 30;

    let mut check = Check::new(
        "gpu-observability",
        if fresh { "ok" } else { "warn" },
        title,
    )
    .msg(format!(
        "heartbeat {} с назад; движок: {}; VRAM: наш процесс {} МиБ, чужие {} МиБ; лог резидента {} с назад",
        age,
        busy.clone().unwrap_or_else(|| "свободен".into()),
        ours.map(|v| v.to_string())
            .unwrap_or_else(|| "—".into()),
        foreign
            .map(|v| v.to_string())
            .unwrap_or_else(|| "—".into()),
        log_age
            .map(|v| v.to_string())
            .unwrap_or_else(|| "?".into()),
    ));
    if !fresh {
        check = check.fix(
            "резидент не пишет heartbeat: `llm_host status` покажет диагноз, \
             `llm_host stop --force` снимает зависший (`W4_REPORT.md` §14)",
        );
    }
    if busy.is_some() {
        check =
            check.fix("движок занят: если это долго — `llm_host stop --force` и `llm_host run`");
    }
    check
}

/// Разобрать раскладку `gpu.devices` из YAML (`Value` из `config.yaml`).
///
/// Возвращает `(назначения, предупреждения)`: назначения — `{индекс карты → роли}`,
/// предупреждения — кривые записи и неизвестные роли (как в llm-host `config.rs`,
/// но из YAML `hds_core::Config`: `hds-index` не зависит от `hds-llama`).
pub(super) fn gpu_layout_from_yaml(cfg: &Config) -> (Vec<(i32, Vec<String>)>, Vec<String>) {
    let mut out = Vec::new();
    let mut warns = Vec::new();
    let roles = ["chat", "embedding", "rerank", "whisper"];
    if let Some(list) = dig(cfg, "gpu.devices").and_then(|v| v.as_sequence()) {
        for (i, item) in list.iter().enumerate() {
            let index = item.get("index").and_then(|v| v.as_i64());
            let assigned: Vec<String> = item
                .get("roles")
                .and_then(|v| v.as_sequence())
                .map(|seq| {
                    seq.iter()
                        .filter_map(|r| r.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            match index {
                Some(ix) if ix >= 0 && !assigned.is_empty() => {
                    for r in &assigned {
                        if !roles.contains(&r.as_str()) {
                            warns.push(format!(
                                "gpu.devices[{i}]: неизвестная роль «{r}» — ожидается одна из: {}",
                                roles.join(", ")
                            ));
                        }
                    }
                    out.push((ix as i32, assigned));
                }
                _ => warns.push(format!(
                    "gpu.devices[{i}]: запись пропущена — нужны поля index (число ≥ 0) \
                     и непустой список roles"
                )),
            }
        }
    }
    (out, warns)
}

/// Карта роли из конфига с приоритетами M6 §3.1 (как в `hds-llama::config`):
/// `llm.<role>.device` → `llm_server.<role>.device` → `gpu.devices[].roles`.
/// Возвращает `(индекс, число источников)`.
pub(super) fn role_device_from_cfg(cfg: &Config, role: &str) -> (Option<i32>, usize) {
    let mut sources = 0usize;
    let mut index: Option<i32> = None;
    // M6-1 (код-ревью M6, 10.10.2026): новый ключ `llm.<role>.device` приоритетнее
    // `llm_server.<role>.device` — зеркально `hds-llama::config::build_role`.
    // Раньше читался только старый ключ: роль по `llm.<role>.device` «исчезала» из
    // пункта `gpu_roles`, а двойное назначение с `gpu.devices` не ловилось.
    let explicit = dig(cfg, &format!("llm.{role}.device"))
        .and_then(|v| v.as_i64())
        .or_else(|| dig(cfg, &format!("llm_server.{role}.device")).and_then(|v| v.as_i64()));
    if let Some(ix) = explicit.filter(|v| *v >= 0) {
        sources += 1;
        index = Some(ix as i32);
    }
    let (layout, _) = gpu_layout_from_yaml(cfg);
    for (n, ix) in layout
        .iter()
        .filter(|(_, rs)| rs.iter().any(|r| r == role))
        .map(|(ix, _)| *ix)
        .enumerate()
    {
        sources += 1;
        if n == 0 && index.is_none() {
            index = Some(ix);
        }
    }
    (index, sources)
}

/// Вендор ускорителя по описанию движка (имя GPU): nvidia | amd | intel | apple | прочее.
pub(super) fn device_vendor(desc: &str) -> &'static str {
    let d = desc.to_lowercase();
    if d.contains("nvidia") || d.contains("geforce") {
        "nvidia"
    } else if d.contains("amd") || d.contains("radeon") {
        "amd"
    } else if d.contains("intel") {
        "intel"
    } else if d.contains("apple") {
        "apple"
    } else {
        "unknown"
    }
}

/// Похоже ли устройство на iGPU/UMA по описанию (эвристика по именам вендоров:
/// `AMD Radeon(TM) Graphics`, `Intel(R) UHD/Iris Graphics` — интегрированные).
pub(super) fn looks_like_igpu(desc: &str) -> bool {
    let d = desc.to_lowercase();
    d.contains("(tm) graphics") || d.contains("uhd graphics") || d.contains("iris")
}

/// Живые устройства фасада (`GET :8010/internal/devices`) — `None`, если резидент
/// не ответил (пункт `gpu_roles` честно сообщает об этом).
pub(super) fn fetch_devices_json(cfg: &Config) -> Option<Value> {
    let (host, port) = role_addr(cfg, "chat");
    http::request(
        &host,
        port,
        "GET",
        "/internal/devices",
        &[],
        None,
        PROBE_TIMEOUT,
    )
    .ok()
    .filter(|r| (200..300).contains(&r.status))
    .and_then(|r| r.json().ok())
}

/// Ускорители из JSON устройств (`backend != CPU`).
pub(super) fn accelerators_of(dev_json: &Value) -> Vec<&Value> {
    dev_json
        .get("devices")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|d| {
                    d.get("backend")
                        .and_then(|v| v.as_str())
                        .map(|b| !b.eq_ignore_ascii_case("CPU"))
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// M6 T4 §3.4: подсказка о пресете раскладки — сколько ускорителей/бэкендов
/// нашлось и какой пресет уместен. Информация для оператора (в `msg` пункта
/// `gpu_roles`), **статус пункта не меняет**. `accelerators` — живые ускорители
/// (пусто, если резидент недоступен).
pub(super) fn preset_hint_text(
    preset: Option<&str>,
    autodetect: bool,
    accelerators: &[&Value],
) -> String {
    let n = accelerators.len();
    let mut vendors: Vec<&str> = accelerators
        .iter()
        .filter_map(|d| d.get("description").and_then(|v| v.as_str()))
        .map(device_vendor)
        .filter(|v| *v != "unknown")
        .collect();
    vendors.sort_unstable();
    vendors.dedup();
    let family = if n == 0 {
        "неизвестно".to_string()
    } else if vendors.is_empty() {
        "unknown".to_string()
    } else {
        vendors.join(" + ")
    };
    let suggest = if vendors.len() > 1 {
        "нет (смешанные вендоры, §2 — не поддерживаются)".to_string()
    } else {
        match vendors.first().copied() {
            Some("nvidia") => {
                if n >= 2 {
                    "nvidia-n".to_string()
                } else {
                    "nvidia-one".to_string()
                }
            }
            Some("amd") => "amd-n".to_string(),
            Some("apple") => "apple".to_string(),
            _ => "не определён".to_string(),
        }
    };
    let set = match preset {
        Some(p) if !p.is_empty() => format!("задан gpu.preset={p}"),
        _ => "не задан".to_string(),
    };
    let auto = if autodetect {
        "gpu.autodetect=true"
    } else {
        "gpu.autodetect=false (по умолчанию)"
    };
    let counted = if n == 0 {
        "ускорителей в движке не видно (резидент не ответил — смотрите `llm-host devices`)"
            .to_string()
    } else {
        format!("ускорителей в движке {n} ({family})")
    };
    format!(
        "пресет раскладки: {set}; {counted}; уместен gpu.preset={suggest}; {auto} — раскладка \
         только по явному ключу, `gpu.devices` сильнее пресета (§3.4)"
    )
}

/// M6 T1 (`PLAN_M6_GPU_MULTIVENDOR.md` §3.1/§3.5/§5): пункт `gpu_roles` —
/// раскладка ролей по картам и границы поддержки.
///
/// Проверяет по конфигу: «одна роль — ровно одна карта» (двойное назначение —
/// warn с числами), наличие карт. По живым устройствам фасада
/// (`GET /internal/devices`): backend/свободная VRAM карты каждой роли, warn на
/// недоступную карту, смешанные вендоры (§2: не поддерживаются) и iGPU/UMA.
pub(super) fn check_gpu_roles(cfg: &Config) -> Check {
    let (_, mut warns) = gpu_layout_from_yaml(cfg);
    // «Одна роль — ровно одна карта» + карты явно не на CPU, если их нет.
    let mut role_lines: Vec<String> = Vec::new();
    for role in ["chat", "embedding", "rerank", "whisper"] {
        let (ix, sources) = role_device_from_cfg(cfg, role);
        match (ix, sources) {
            (Some(ix), 1) => role_lines.push(format!("{role} → карта {ix}")),
            (Some(_), n) if n > 1 => warns.push(format!(
                "{role}: роль назначена более чем на одну карту ({n} источника: \
                 llm_server.{role}.device и/или gpu.devices) — одна роль работает \
                 ровно на одной карте (§3.1)"
            )),
            _ => {}
        }
    }

    // M6 T4 §3.4: пресет/автодетект раскладки — подсказка в пункте (статус не меняет).
    let preset = dig(cfg, "gpu.preset")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase());
    let autodetect = dig(cfg, "gpu.autodetect")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let preset_active = preset
        .as_deref()
        .map(|p| !p.is_empty() && p != "none" && p != "off")
        .unwrap_or(false);

    let empty_layout = role_lines.is_empty()
        && !warns
            .iter()
            .any(|w| w.contains("роль назначена") || w.contains("gpu.devices"));
    if empty_layout && warns.is_empty() && !preset_active && !autodetect {
        // Компат: раскладки/пресета нет — все роли на карте device_index.
        let di = dig(cfg, "gpu.device_index")
            .and_then(|v| v.as_i64())
            .unwrap_or(1);
        let live = fetch_devices_json(cfg);
        let acc: Vec<&Value> = live.as_ref().map(accelerators_of).unwrap_or_default();
        let hint = preset_hint_text(preset.as_deref(), autodetect, &acc);
        return Check::new(
            "gpu_roles",
            "ok",
            "раскладка ролей по картам не задана (gpu.devices) — все роли на карте gpu.device_index",
        )
        .msg(format!(
            "gpu.device_index={di} (0 = CPU, 1..N = ускорители движка); \
             раскладка задаётся списком gpu.devices: [{{ index: 1, roles: [chat] }}, …]; {hint}"
        ));
    }

    // Контекст раскладки из конфига (для случая, когда роли не расписаны
    // по картам, но задан пресет — его раскладку разрешает llm-host по числу карт).
    let ctx = if !role_lines.is_empty() {
        role_lines.join("; ")
    } else if preset_active {
        format!(
            "пресет gpu.preset={} — раскладку разрешает llm-host по числу карт",
            preset.as_deref().unwrap_or("")
        )
    } else {
        "раскладка из конфига прочитана".to_string()
    };

    self::check_gpu_roles_live(cfg, role_lines, warns, ctx, preset, autodetect)
}

/// Часть пункта `gpu_roles` с живыми устройствами (отделена для читаемости).
pub(super) fn check_gpu_roles_live(
    cfg: &Config,
    role_lines: Vec<String>,
    warns: Vec<String>,
    ctx: String,
    preset: Option<String>,
    autodetect: bool,
) -> Check {
    // Живые устройства фасада (`/internal/devices`).
    let Some(dev_json) = fetch_devices_json(cfg) else {
        let (host, port) = role_addr(cfg, "chat");
        let hint = preset_hint_text(preset.as_deref(), autodetect, &[]);
        let mut check = Check::new(
            "gpu_roles",
            "warn",
            "раскладка ролей по картам задана, но устройства резидента недоступны",
        )
        .msg(format!(
            "{ctx}; {hint}; резидент не отвечает на GET {host}:{port}/internal/devices — \
             проверить карты/бэкенды можно `llm-host devices`"
        ));
        for w in &warns {
            check = check.fix(w.clone());
        }
        return check;
    };

    let devices: Vec<Value> = dev_json
        .get("devices")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let accelerators: Vec<&Value> = accelerators_of(&dev_json);

    let mut lines: Vec<String> = Vec::new();
    let mut fixes: Vec<String> = warns;
    // Для каждой роли: карта существует? backend? свободная VRAM?
    for line in role_lines {
        let role = line.split(" → ").next().unwrap_or("").to_string();
        let ix = role_device_from_cfg(cfg, &role).0.unwrap_or(0);
        if ix == 0 {
            if let Some(cpu) = devices
                .iter()
                .find(|d| d.get("backend").and_then(|v| v.as_str()) == Some("CPU"))
            {
                let free = cpu
                    .get("memory_free_mib")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                lines.push(format!("{line} (CPU, свободно {free:.0} МиБ)"));
            } else {
                lines.push(format!("{line} (CPU)"));
            }
            continue;
        }
        match accelerators.get((ix - 1) as usize) {
            Some(acc) => {
                let backend = acc.get("backend").and_then(|v| v.as_str()).unwrap_or("?");
                let desc = acc
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let free = acc
                    .get("memory_free_mib")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                // M6-4 (код-ревью M6): при пустом описании устройства не печатаем
                // «CUDA ,» — склеиваем backend/desc без лишнего пробела.
                let dev_txt = if desc.trim().is_empty() {
                    backend.to_string()
                } else {
                    format!("{backend} {desc}")
                };
                lines.push(format!(
                    "{line} ({dev_txt}, свободно {free:.0} МиБ — замер движка, R29 \
                     недостоверен для бюджета)"
                ));
                if looks_like_igpu(desc) {
                    fixes.push(format!(
                        "карта {ix} ({desc}) похожа на iGPU/UMA — UMA не поддерживается в \
                         проде (§2); назначайте роли на дискретные карты"
                    ));
                }
            }
            None => fixes.push(format!(
                "{line}: карта {ix} не найдена — ускорителей в движке {}; проверьте индексы \
                 `llm-host devices` (с Vulkan-бэкендом порядок ускорителей меняется!)",
                accelerators.len()
            )),
        }
    }

    // §2: смешанные вендоры не поддерживаются.
    let mut vendors: Vec<&str> = accelerators
        .iter()
        .filter_map(|d| d.get("description").and_then(|v| v.as_str()))
        .map(device_vendor)
        .filter(|v| *v != "unknown")
        .collect();
    vendors.sort_unstable();
    vendors.dedup();
    if vendors.len() > 1 {
        fixes.push(format!(
            "смешанные вендоры ускорителей ({}) не поддерживаются (§2): прод — карты \
             одного семейства (NVIDIA или AMD под Windows; либо один Mac/Metal)",
            vendors.join(" + ")
        ));
    }

    let status = if fixes.is_empty() { "ok" } else { "warn" };
    // M6 T4 §3.4: подсказка о пресете — с числами (§5), статус не меняет.
    let hint = preset_hint_text(preset.as_deref(), autodetect, &accelerators);
    let msg = if lines.is_empty() {
        hint
    } else {
        format!("{}; {hint}", lines.join("; "))
    };
    Check::new(
        "gpu_roles",
        status,
        "раскладка ролей по картам (gpu.devices)",
    )
    .msg(msg)
    .fix(fixes.join("; "))
}
