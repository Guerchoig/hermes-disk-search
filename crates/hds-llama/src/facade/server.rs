//! HTTP-сервер фасада: [`ServerConfig`], [`handle`] (один запрос → ответ) и [`serve`]
//! (поток на порт роли). Внутренние маршруты `/internal/*` — только для CLI/loopback.
//!
//! Вынесено из `facade.rs` (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_E.md` §4 V2-29).

use serde_json::Value;

use super::backend::Backend;
use super::prompt::build_chat_request;
use super::response::{
    chat_response_json_tools, chat_sse, health_json, models_json, not_found_json, props_json,
    validate_embeddings, validate_rerank,
};
use super::route::{route, Route, PORTS};
use super::thinking::Thinking;
use crate::error::{EngineError, Result};
use crate::resident::unix_now;

/// Настройки фасада (из конфига: порты ролей, `chat.thinking`, `chat.max_tokens`,
/// `chat.temperature`, `llm_server.host`).
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub host: String,
    /// Порты по ролям (`chat`/`embedding`/`rerank`).
    pub ports: Vec<(String, u16)>,
    /// Алиасы для `/v1/models` (например `chat`, `chat-think`).
    pub aliases: Vec<String>,
    pub thinking: Thinking,
    pub max_tokens: i32,
    pub temperature: f32,
    /// Обслуживать `/internal/*` (CLI `llm-host`). `false` — отвечаем `403`:
    /// эти маршруты управляют ролями и остановкой процесса, поэтому их нельзя
    /// выставлять наружу (фасад слушает loopback, но лишняя страховка бесплатна).
    pub internal: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        ServerConfig {
            host: "127.0.0.1".to_string(),
            ports: PORTS.iter().map(|(r, p)| (r.to_string(), *p)).collect(),
            aliases: vec![
                "chat".to_string(),
                "chat-think".to_string(),
                "embedding".to_string(),
                "rerank".to_string(),
            ],
            thinking: Thinking::Off,
            max_tokens: 600,
            temperature: 0.2,
            internal: true,
        }
    }
}

impl ServerConfig {
    pub fn port_of(&self, role: &str) -> Option<u16> {
        self.ports.iter().find(|(r, _)| r == role).map(|(_, p)| *p)
    }

    /// Алиасы роли (у чата их два: `chat` и `chat-think`).
    pub fn aliases_of(&self, role: &str) -> Vec<String> {
        self.aliases
            .iter()
            .filter(|a| a.as_str() == role || a.starts_with(&format!("{role}-")))
            .cloned()
            .collect()
    }
}

/// Роль для `/props`: первая поднятая (обычно чат).
fn props_role(cfg: &ServerConfig, backend: &dyn Backend) -> Option<(String, Value)> {
    for (role, _) in &cfg.ports {
        if let Some(props) = backend.props(role) {
            return Some((role.clone(), props));
        }
    }
    None
}

/// Внутренний API управления (`/internal/*`) — для CLI `llm-host` (A6).
///
/// Отдельная ветка, потому что это не инференс: ответы — машинные отчёты
/// (готовый `StatusReport`, список устройств, результат load/unload), а не
/// OpenAI-совместимые формы, и доступны они только при `cfg.internal`.
fn handle_internal(
    req: &crate::http::Request,
    cfg: &ServerConfig,
    backend: &dyn Backend,
    r: Route,
) -> crate::http::Response {
    use crate::http::Response;
    if !cfg.internal {
        return Response::error(
            403,
            "внутренний API выключен (ServerConfig.internal = false): он управляет \
             ролями и остановкой llm-host",
            "forbidden",
        );
    }
    match r {
        Route::InternalStatus => match backend.internal_status() {
            Ok(v) => Response::ok(v),
            Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
        },
        Route::InternalDevices => match backend.internal_devices() {
            Ok(v) => Response::ok(v),
            Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
        },
        Route::InternalStop => match backend.internal_stop() {
            Ok(v) => Response::ok(v),
            Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
        },
        Route::InternalLoad | Route::InternalUnload => {
            let role = match internal_role(req) {
                Ok(r) => r,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            let res = if r == Route::InternalLoad {
                backend.internal_load(&role)
            } else {
                backend.internal_unload(&role)
            };
            match res {
                Ok(v) => Response::ok(v),
                // роль не найдена / состояние не позволяет — это не «не реализовано»
                Err(e) => Response::error(409, &e.to_string(), "server_error"),
            }
        }
        Route::InternalTranscribe => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.internal_transcribe(&body) {
                Ok(v) => Response::ok(v),
                Err(e) => Response::error(501, &e.to_string(), "not_implemented"),
            }
        }
        Route::InternalAnonEnter => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.internal_anon_enter(&body) {
                Ok(v) => Response::ok(v),
                // Владелец не умеет роль — не реализовано; занятый GPU — gpu_busy
                // (машина-код для lease-клиента: повторить позже).
                Err(e) => {
                    if e.to_string().contains("не умеет роль 'anon'") {
                        Response::error(501, &e.to_string(), "not_implemented")
                    } else {
                        Response::error(503, &e.to_string(), "gpu_busy")
                    }
                }
            }
        }
        Route::InternalAnonExit => match backend.internal_anon_exit() {
            Ok(v) => Response::ok(v),
            Err(e) => {
                if e.to_string().contains("не умеет роль 'anon'") {
                    Response::error(501, &e.to_string(), "not_implemented")
                } else {
                    Response::error(409, &e.to_string(), "server_error")
                }
            }
        },
        _ => Response::error(
            400,
            "маршрут не является внутренним",
            "invalid_request_error",
        ),
    }
}

/// Роль из тела внутреннего запроса (`{"role": "chat"}`); пустое тело — `chat`
/// (так `llm-host load` без аргумента работает с чатом, как `llama_server status`).
fn internal_role(req: &crate::http::Request) -> Result<String> {
    if req.body.trim().is_empty() {
        return Ok("chat".to_string());
    }
    let v = crate::http::parse_body(req)?;
    v.get("role")
        .and_then(|r| r.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| crate::error::EngineError::Other("в теле запроса нет поля role".to_string()))
}

/// Ответ внешнего владельца **как есть** (режим `llm_server.mode: facade`).
///
/// Ничего не пересобираем: апстрим — уже OpenAI-совместимый сервер, а любая
/// нормализация потеряла бы его поля (`reasoning_content`, `usage` и пр.).
fn proxy(req: &crate::http::Request, base: &str, r: Route) -> crate::http::Response {
    use crate::http::Response;
    let Some(path) = r.upstream_path() else {
        return Response::error(400, "маршрут не проксируется", "invalid_request_error");
    };
    let url = format!("{}/{}", base.trim_end_matches('/'), path);
    // чат отвечает минутами (RAG-контекст), остальные роли — заметно быстрее
    let timeout = if r == Route::Chat {
        std::time::Duration::from_secs(600)
    } else {
        std::time::Duration::from_secs(120)
    };
    match crate::http::client_json(&req.method, &url, Some(&req.body), timeout) {
        Ok((status, json)) if (200..300).contains(&status) => Response {
            status: 200,
            json,
            sse: None,
        },
        Ok((status, json)) => {
            let msg = json
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(|m| m.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("upstream {url} ответил статусом {status}"));
            Response::error(
                if status == 404 { 502 } else { status },
                &msg,
                "server_error",
            )
        }
        Err(e) => Response::error(
            503,
            &format!("upstream {url} недоступен: {e}"),
            "server_error",
        ),
    }
}

/// Обработать HTTP-запрос фасада (без сокетов — тестируется напрямую с подделкой backend).
pub fn handle(
    req: &crate::http::Request,
    cfg: &ServerConfig,
    backend: &dyn Backend,
) -> crate::http::Response {
    use crate::http::Response;
    let r = route(&req.method, &req.path);
    if r.is_internal() {
        return handle_internal(req, cfg, backend, r);
    }
    // режим `llm_server.mode: facade`: роли держит внешний процесс — проксируем как есть
    if let Some(base) = r.role().and_then(|role| backend.upstream(role)) {
        return proxy(req, &base, r);
    }
    match r {
        Route::NotFound => Response {
            status: 404,
            json: not_found_json(&req.path),
            sse: None,
        },
        // внутренние маршруты разобраны выше (`handle_internal`); эта ветка —
        // страховка на случай, если `Route` расширят и забудут обработку
        Route::InternalStatus
        | Route::InternalLoad
        | Route::InternalUnload
        | Route::InternalDevices
        | Route::InternalStop
        | Route::InternalTranscribe
        | Route::InternalAnonEnter
        | Route::InternalAnonExit => Response::error(
            400,
            "внутренний маршрут не обслуживается здесь",
            "invalid_request_error",
        ),
        Route::Health => Response::ok(health_json()),
        Route::Models => Response::ok(models_json(&cfg.aliases, unix_now() as i64)),
        Route::Props => match props_role(cfg, backend) {
            Some((role, props)) => {
                let mut body = props_json(
                    &role,
                    props
                        .get("model_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                    props.get("n_ctx").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    props
                        .get("total_slots")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(1) as i32,
                    &cfg.aliases_of(&role)
                        .first()
                        .cloned()
                        .unwrap_or_else(|| role.clone()),
                );
                // L1 (`W4_REPORT.md` §15): наблюдаемость роли сквозь штатный `/props` —
                // состояние инстанса и занятость движка («кто держит и сколько»), если
                // бэкенд их знает (резидентный `llm-host` знает; режим `facade` — нет).
                if let Value::Object(map) = &mut body {
                    for key in ["state", "busy"] {
                        if let Some(v) = props.get(key) {
                            map.insert(key.to_string(), v.clone());
                        }
                    }
                }
                Response::ok(body)
            }
            None => Response::error(
                503,
                "ни один инстанс фасада не поднят (инстансы стартуют вместе с llm-host)",
                "server_error",
            ),
        },
        Route::Chat => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            let want_stream = body
                .get("stream")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let cr = match build_chat_request(&body, cfg.thinking, cfg.max_tokens, cfg.temperature)
            {
                Ok(r) => r,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.chat(&cr) {
                Ok((text, usage)) => {
                    if want_stream {
                        Response::sse(chat_sse(
                            &cr.model,
                            &text,
                            cr.thinking,
                            usage,
                            cr.tools_enabled,
                        ))
                    } else {
                        Response::ok(chat_response_json_tools(
                            &cr.model,
                            &text,
                            cr.thinking,
                            usage,
                            cr.tools_enabled,
                        ))
                    }
                }
                Err(e) => Response::error(503, &e.to_string(), "server_error"),
            }
        }
        Route::Embeddings => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.embeddings(&body.to_string()) {
                Ok(engine_json) => match validate_embeddings(&engine_json) {
                    Ok(v) => Response::ok(v),
                    Err(e) => Response::error(502, &e.to_string(), "server_error"),
                },
                Err(e) => Response::error(503, &e.to_string(), "server_error"),
            }
        }
        Route::Rerank => {
            let body = match crate::http::parse_body(req) {
                Ok(v) => v,
                Err(e) => return Response::error(400, &e.to_string(), "invalid_request_error"),
            };
            match backend.rerank(&body.to_string()) {
                Ok(engine_json) => match validate_rerank(&engine_json) {
                    Ok(v) => Response::ok(v),
                    Err(e) => Response::error(502, &e.to_string(), "server_error"),
                },
                Err(e) => Response::error(503, &e.to_string(), "server_error"),
            }
        }
    }
}

/// Поднять фасад на портах ролей: поток на порт, общий обработчик.
///
/// `stop` создаёт **владелец** (резидентный `llm-host`): флаг нужен не только
/// `Host::stop`, но и маршруту `/internal/stop` — CLI просит хост завершиться
/// через тот же фасад, без сигналов и отдельного канала.
pub fn serve(
    cfg: &ServerConfig,
    backend: std::sync::Arc<dyn Backend>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<Vec<std::thread::JoinHandle<()>>> {
    use std::sync::Arc;
    let mut handles = Vec::new();
    // порты — своя копия: поток должен владеть и конфигом, и строкой роли
    for (role, port) in cfg.ports.clone() {
        let addr = format!("{}:{}", cfg.host, port);
        let listener = std::net::TcpListener::bind(&addr).map_err(|e| {
            EngineError::Other(format!(
                "порт {port} ({role}) не занялся: {e} — возможно, там ещё слушает llama-server \
                 (остановите старые роли или смените порт)"
            ))
        })?;
        let cfg_thread = ServerConfig {
            ports: vec![(role.clone(), port)],
            ..ServerConfig::clone(cfg)
        };
        let backend_thread = Arc::clone(&backend);
        let stop_thread = Arc::clone(&stop);
        println!("[facade] {role}: http://{addr} (эндпоинты /v1/... как у llama-server)");
        handles.push(std::thread::spawn(move || {
            let handler =
                move |req: &crate::http::Request| handle(req, &cfg_thread, &*backend_thread);
            if let Err(e) = crate::http::serve(listener, stop_thread, handler) {
                eprintln!("[facade] сервер роли '{role}' остановлен: {e}");
            }
        }));
    }
    Ok(handles)
}
