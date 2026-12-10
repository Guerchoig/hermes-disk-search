//! HTTP-фасад хоста: реализация [`Backend`] для [`ClusterBackend`] (чат,
//! эмбеддинги, реранк, `/props`, проксирование) и внутренний API `/internal/*`
//! (статус, загрузка/выгрузка ролей, устройства, стоп, транскрибация,
//! анонимизация).
//!
//! `ARCHITECTURE_REFACTOR_PLAN.md` §3 «Шаг 11»: часть бывшего `host.rs` —
//! маршруты фасада `:8010–8012`. Сама HTTP-машина и разбор команд живут в
//! `crate::facade` (A5) — здесь только их привязка к ролям и диспетчеру.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use hds_diarize::{
    decode_to_wav, leading_silence_samples, read_wav, render_md, write_wav, Diarizer,
};

use crate::asr_filter::{drop_silent_segments, FilterOutcome};
use crate::config;
use crate::diar::{self, Backend as DiarBackend};
use crate::dispatch::{self, Verdict};
use crate::error::{EngineError, Result};
use crate::facade::{Backend, ChatRequest, Usage};
use crate::pause::read_heartbeat;
use crate::status::{device_line, StatusInput, StatusReport};
use crate::whisper::{language_from_body, DiarizationParams};

use super::cards_lines;
use super::roles::{
    busy_err, default_diarization_model, default_whisper_model, pick_required, transcribe_need_mib,
    whisper_device, ClusterBackend, TranscribeGuard, WhisperCell, DISPATCH_BUDGET,
    LOAD_STEP_BUDGET, OBSERVE_BUDGET,
};

impl Backend for ClusterBackend {
    fn chat(&self, req: &ChatRequest) -> Result<(String, Usage)> {
        // M4 T2: чат — KEEP_LOADED и в типичном случае уже загружен. `prepare` и
        // `ensure_loaded` берут ЭКСКЛЮЗИВНЫЙ доступ, поэтому при загруженной роли
        // идём сразу в разделяемую генерацию: иначе 5 параллельных RAG вставали
        // строго по очереди, а слоты движка простаивали (замер 08.10.2026,
        // `tools/parity/out/m4_slots_*.json`). Пауза индексации сохраняется —
        // её держит сам lease, без обращения к кластеру.
        //
        // M6 T2 §3.6: наружу один вход (порт 8010), а запрос уходит в свободную
        // реплику — least-busy, при равенстве round-robin (здесь, внутри хоста).
        let role = self.pick_chat_role().unwrap_or_else(|| "chat".to_string());
        let ready = self.role_loaded(&role);
        let _lease = if ready {
            self.pause.lease(&format!("запрос роли {role}")).ok()
        } else {
            self.prepare(&role)?
        };
        let id = if ready {
            self.id_of(&role)?
        } else {
            self.ensure_loaded(&role)?
        };
        let out = self.cl()?.with_shared(|c| {
            c.chat_complete(
                id,
                &req.prompt,
                req.n_predict,
                req.temperature,
                req.reasoning(),
            )
        })?;
        self.note_used(&role);
        if !out.ok {
            return Err(EngineError::Other(format!(
                "чат-инстанс вернул ошибку: {}",
                if out.error.is_empty() {
                    "без текста ошибки"
                } else {
                    &out.error
                }
            )));
        }
        Ok((
            out.text,
            Usage {
                prompt_tokens: out.metrics.prompt_tokens,
                completion_tokens: out.metrics.decoded_tokens,
            },
        ))
    }

    fn embeddings(&self, body_json: &str) -> Result<String> {
        // M4 T2: та же схема, что у чата — при загруженной роли разделяемая
        // генерация (несколько запросов эмбеддингов не выстраиваются в очередь).
        let ready = self.role_loaded("embedding");
        let _lease = if ready {
            self.pause.lease("запрос роли embedding").ok()
        } else {
            self.prepare("embedding")?
        };
        let id = if ready {
            self.id_of("embedding")?
        } else {
            self.ensure_loaded("embedding")?
        };
        let out = self
            .cl()?
            .with_shared(|c| c.embeddings_json(id, body_json, true))?;
        self.note_used("embedding");
        out.ensure_ok()
            .map_err(|e| EngineError::Other(e.to_string()))?;
        Ok(out.json)
    }

    fn rerank(&self, body_json: &str) -> Result<String> {
        // M4 T2: см. `chat`/`embeddings`.
        let ready = self.role_loaded("rerank");
        let _lease = if ready {
            self.pause.lease("запрос роли rerank").ok()
        } else {
            self.prepare("rerank")?
        };
        let id = if ready {
            self.id_of("rerank")?
        } else {
            self.ensure_loaded("rerank")?
        };
        let out = self.cl()?.with_shared(|c| c.rerank_json(id, body_json))?;
        self.note_used("rerank");
        out.ensure_ok()
            .map_err(|e| EngineError::Other(e.to_string()))?;
        Ok(out.json)
    }

    /// `/props` как у `llama-server`. В режиме `facade` спрашиваем сам апстрим:
    /// Python-версия (`hds/llama_server.py::probe`) считает инстанс «своим» именно
    /// по `model_path` из `/props`, поэтому прокси-режим обязан его отдавать.
    fn props(&self, role: &str) -> Option<Value> {
        if let Some(base) = self.upstream_for(role) {
            let url = format!("{}/props", base.trim_end_matches('/'));
            if let Ok((200, json)) =
                crate::http::client_json("GET", &url, None, Duration::from_secs(15))
            {
                return Some(json);
            }
        }
        let id = self.ids.get(role).copied()?;
        // L1: состояние роли читаем с бюджетом — при занятом движке честно сообщаем
        // «busy» (кто держит и сколько), а не висим вместе с ним.
        let (state, busy) = match self.cluster.as_ref() {
            Some(cl) => match cl.try_with("props", OBSERVE_BUDGET, |x| {
                x.instance_by_id(id)
                    .ok()
                    .flatten()
                    .map(|i| i.state_name.clone())
            }) {
                Ok(state) => (state.unwrap_or_default(), Value::Null),
                Err(b) => (String::new(), json!(b.to_string())),
            },
            None => (String::new(), Value::Null),
        };
        Some(json!({
            "model_path": self.model_path.get(role).cloned().unwrap_or_default(),
            "n_ctx": self.n_ctx.get(role).copied().unwrap_or(0),
            "total_slots": self.parallel.max(1),
            "state": state,
            "busy": busy,
        }))
    }

    fn upstream(&self, role: &str) -> Option<String> {
        self.upstream_for(role)
    }

    /// `/internal/status` — готовый `StatusReport` (те же поля, что у разового
    /// `llm_host status --local --json`) + человеческие строки + факты о процессе.
    ///
    /// Прогноза здесь нет: резидент знает **фактическое** последнее решение
    /// диспетчера (`decision`), а не «что было бы, если запрос придёт сейчас».
    fn internal_status(&self) -> Result<Value> {
        // L1 (`W4_REPORT.md` §14): статус обязан отвечать быстро. Если движок занят,
        // отдаём пустые списки и строку «кто держит и сколько» вместо ожидания
        // за зависшим вызовом.
        let mut busy: Option<String> = None;
        let devices = match self.cluster.as_ref() {
            Some(cl) => match cl.try_with("status:devices", OBSERVE_BUDGET, |x| x.devices()) {
                Ok(Ok(devices)) => devices,
                Ok(Err(e)) => {
                    self.log.note(&format!("[internal] devices: {e}"));
                    Vec::new()
                }
                Err(b) => {
                    busy = Some(b.to_string());
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        let instances = match self.cluster.as_ref() {
            Some(cl) => match cl.try_with("status:instances", OBSERVE_BUDGET, |x| x.instances()) {
                Ok(Ok(instances)) => instances,
                Ok(Err(e)) => {
                    self.log.note(&format!("[internal] instances: {e}"));
                    Vec::new()
                }
                Err(b) => {
                    busy = Some(b.to_string());
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        let vram = self.vram_probe.as_ref().and_then(|p| p.snapshot());
        let decision = self.last_plan.lock().ok().and_then(|p| p.clone());
        let report = StatusReport::build(StatusInput {
            config: &self.cfg,
            runtime_root: &self.runtime_root,
            engine_dir: self.engine_dir.as_deref(),
            devices: &devices,
            instances: &instances,
            vram,
            vram_source: self.cfg.gpu.vram_source,
            baseline_used_mib: self.baseline_used_mib,
            paused: self.pause.is_paused(),
            pause_file: self.pause.path(),
            heartbeat: read_heartbeat(&self.pause_dir),
            planned: &self.planned,
            needs: &self.needs,
            decision: decision.as_ref(),
            forecast: None,
        });
        let mut json = report.json();
        if let Value::Object(map) = &mut json {
            // M6 T3 §3.3: VRAM по картам — «карта, бэкенд, свободно, роли».
            let cards = cards_lines(&devices, &self.role_cards, &|c| self.card_free_mib(c));
            let mut lines = report.lines();
            lines.extend(cards.iter().cloned());
            map.insert("lines".to_string(), json!(lines));
            map.insert("cards".to_string(), json!(cards));
            map.insert("mode".to_string(), json!(self.mode.as_str()));
            map.insert("pid".to_string(), json!(self.pid));
            map.insert(
                "uptime_sec".to_string(),
                json!(self.started.elapsed().as_secs()),
            );
            map.insert(
                "pid_file".to_string(),
                json!(self.pid_path.display().to_string()),
            );
            map.insert(
                "log_file".to_string(),
                json!(self.log_path.display().to_string()),
            );
            map.insert(
                "dispatcher_enabled".to_string(),
                json!(self.dispatch_enabled),
            );
            map.insert(
                "instances_by_role".to_string(),
                json!(self
                    .ids
                    .iter()
                    .map(|(r, id)| format!("{r}={id}"))
                    .collect::<Vec<_>>()),
            );
            map.insert(
                "dispatcher_log".to_string(),
                json!(self.decisions.lock().map(|d| d.clone()).unwrap_or_default()),
            );
            // L1: наблюдаемость движка — занят ли он, кем и что было долгим вызовом.
            map.insert(
                "engine_busy".to_string(),
                busy.map_or(Value::Null, |b| json!(b)),
            );
            map.insert(
                "engine_last_slow".to_string(),
                self.cluster
                    .as_ref()
                    .and_then(|cl| cl.last_slow())
                    .map_or(Value::Null, |(what, ms)| json!({ "what": what, "ms": ms })),
            );
        }
        Ok(json)
    }

    /// `/internal/devices` — устройства движка (bridge-индексы, память, бэкенд).
    fn internal_devices(&self) -> Result<Value> {
        let cl = self.cl()?;
        let devices = cl
            .try_with("devices", OBSERVE_BUDGET, |c| c.devices())
            .map_err(busy_err)??;
        Ok(json!({
            "lines": devices.iter().map(device_line).collect::<Vec<_>>(),
            "devices": devices
                .iter()
                .map(|d| json!({
                    "bridge_device_index": d.bridge_device_index,
                    "backend": d.backend,
                    "name": d.name,
                    // M6 T1: описание устройства (имя GPU) — по нему пункт `gpu_roles`
                    // в `hds check` определяет вендора и iGPU/UMA.
                    "description": d.description,
                    "memory_free_mib": d.memory_free_mib(),
                    "memory_total_mib": d.memory_total as f64 / (1024.0 * 1024.0),
                }))
                .collect::<Vec<_>>(),
        }))
    }

    /// `/internal/load` — поднять роль (инстансы создаются при старте `llm-host`).
    ///
    /// Перед загрузкой спрашиваем диспетчер (`prepare`): он поставит паузу индексации,
    /// вытеснит простые роли по приоритетам и, если памяти всё равно нет, вернёт
    /// понятный отчёт вместо невнятной ошибки движка (`invalid vector subscript`
    /// при нехватке VRAM — наблюдено живым прогоном, §9.10 `W2_REPORT.md`).
    fn internal_load(&self, role: &str) -> Result<Value> {
        let known = self.known_roles();
        let id = self.id_of(role).map_err(|_| {
            EngineError::Other(format!(
                "роль '{role}' не поднята в этом процессе; известные роли: {}",
                if known.is_empty() {
                    "нет".to_string()
                } else {
                    known.join(", ")
                }
            ))
        })?;
        let _lease = self.prepare(role)?;
        let cl = self.cl()?;
        cl.try_with(&format!("load:{role}"), LOAD_STEP_BUDGET, |c| c.load(id))
            .map_err(busy_err)??;
        let inst =
            cl.wait_loaded_stepwise(&format!("wait_loaded:{role}"), id, Duration::from_secs(300))?;
        self.note_used(role);
        self.log.line(&format!(
            "[internal] роль '{role}': загружена ({}), id={id}",
            inst.state_name
        ));
        Ok(json!({ "role": role, "id": id, "state": inst.state_name, "loaded": inst.is_loaded() }))
    }

    /// `/internal/unload` — выгрузить роль, не удаляя инстанс (вернётся по запросу).
    fn internal_unload(&self, role: &str) -> Result<Value> {
        let cl = self.cl()?;
        let id = self.id_of(role)?;
        cl.try_with(&format!("unload:{role}"), OBSERVE_BUDGET, |c| c.unload(id))
            .map_err(busy_err)??;
        let state = cl
            .with(|c| {
                c.instance_by_id(id)
                    .ok()
                    .flatten()
                    .map(|i| i.state_name.clone())
            })
            .unwrap_or_default();
        self.log.line(&format!(
            "[internal] роль '{role}': выгружена ({state}), id={id}"
        ));
        Ok(json!({ "role": role, "id": id, "state": state, "loaded": false }))
    }

    /// `/internal/stop` — попросить процесс завершиться: `Host::wait` увидит флаг и
    /// выполнит обычную уборку (`facade::serve` → stop → снятие инстансов →
    /// отпускание своей паузы → освобождение pid-файла).
    fn internal_stop(&self) -> Result<Value> {
        self.stop.store(true, Ordering::Relaxed);
        self.log
            .line("[internal] получена команда stop: завершаюсь после ответа");
        Ok(json!({ "stopping": true, "pid": self.pid }))
    }

    /// W3 + T1 (PLAN_AUTO_TRANSCRIBE): транскрибация аудио/видео через bridge-API
    /// движка (роль `whisper`).
    ///
    /// Тело: `{"path": ..., "mode": "subtitle|speech|transcript", "custom": "4.5",
    /// "gpu": 0, "model": ...}`. Транскрибатор создаётся лениво и переиспользуется.
    ///
    /// Для автотранскрибации (§5.1) добавляются `{"diarization": true,
    /// "diarization_model": "...gguf", "diarization_backend": "sortformer",
    /// "diarization_feed_ms": 10800001, "return_text": true}`.
    ///
    /// W4 (`PLAN_DIARIZATION_NEMOTRON.md`): backend выбирается телом
    /// `diarization_backend` → конфигом `diarization.backend` → авто (решение №10).
    /// * `nemotron3` — свой путь ([`Self::transcribe_nemotron3`]): ffmpeg → полный WAV →
    ///   ASR по срезу → диаризация по полному WAV → `.md`; sortformer-модель не нужна;
    /// * `sortformer` — прежний путь движка без изменений (`mode: transcript`);
    /// * `off` — обычный ASR без меток (`transcript` превращается в `speech`).
    ///
    /// `return_text: true` добавляет в ответ `text` — полный текст вывода (для
    /// `transcript`/`nemotron3` это `.md` с метками `SPEAKER_NN`/`UNASSIGNED`).
    fn internal_transcribe(&self, body: &Value) -> Result<Value> {
        let engine_dir = self.engine_dir.as_ref().ok_or_else(|| {
            EngineError::Other("движок не загружен — транскрибация недоступна".to_string())
        })?;
        let path = body
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| EngineError::Other("нет поля path".to_string()))?;
        let mode = body
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("subtitle");
        let custom = body
            .get("custom")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| "4.5".to_string());
        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
            .or_else(default_whisper_model)
            .ok_or_else(|| {
                EngineError::Other("не найдена whisper-модель (index.whisper_model)".to_string())
            })?;

        // §5.1: диаризация включается только явным флагом; `return_text` — просьба
        // вернуть полный текст вывода (для `transcript` — `.md` с метками спикеров).
        let diarization = body
            .get("diarization")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let return_text = body
            .get("return_text")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // W1: язык ASR. Тело `language` ("" = авто) → дефолт продукта `ru`.
        // Без фиксации языка whisper выдаёт английские галлюцинации на тишине
        // (`docs/archive/DIARIZATION_NEMOTRON_HANDOFF.md` п. 5, спайк §8).
        let language = language_from_body(body);
        // W4: backend диаризации. Тело `diarization_backend` сильнее конфига
        // (решение владельца 21.10.2026), иначе — `diarization.backend`, а при
        // отсутствии секции — авто: nemotron3 при валидной модели, иначе
        // sortformer (решение №10).
        let diar_backend = self.pick_diar_backend(body);
        // F9 (ревью M6): `diarization_required` тела сильнее `diarization.required`
        // хоста — клиент (`hds-index`) может попросить деградацию вместо отказа.
        let diar_required = pick_required(body, self.diar.required);

        // Бюджет VRAM (критерий приёмки W3): не создавать whisper на GPU, если
        // «модель + буфер + резерв» не влезает — тогда CPU-fallback с сообщением.
        //
        // M6 T2 §3.5/§3.6: карту под файл выбирает **хост** по свободной VRAM
        // (числа — в логе); `whisper`/`whisper-2`/… дают по экземпляру на карту,
        // один файл — одна карта (split отвергнут). Явный `gpu` в теле запроса
        // (`index.whisper_gpu`/`auto_transcribe.whisper_gpu`) сильнее выбора.
        let model_mib = std::fs::metadata(&model)
            .map(|m| m.len() >> 20)
            .unwrap_or(0);
        let explicit_gpu = body.get("gpu").and_then(|v| v.as_i64()).map(|v| v as i32);
        let mut gpu = match explicit_gpu {
            Some(v) => v,
            None => self.pick_whisper_card(model_mib),
        };
        let (dev, fallback) =
            whisper_device(gpu, model_mib, self.gpu.reserve_mb, self.card_free_mib(gpu));
        if let Some(reason) = fallback {
            self.log.line(&format!(
                "[whisper] {reason} — транскрибация на CPU (VRAM-бюджет)"
            ));
        }
        gpu = dev;

        // Один транскрибатор на карту (клетки в `Arc`: держим блокировку только
        // своей карты, поэтому разные файлы на разных картах идут параллельно).
        let cell: Arc<WhisperCell> = {
            let mut map = self.whisper.lock().unwrap();
            match map.get(&gpu) {
                Some(existing) => Arc::clone(existing),
                None => {
                    self.log.line(&format!(
                        "[whisper] создаю транскрибатор: модель {} ({})",
                        model.display(),
                        if gpu >= 0 {
                            format!("bridge-карта {gpu}")
                        } else {
                            "CPU".to_string()
                        }
                    ));
                    let api = crate::bridge_audio::BridgeAudio::load(engine_dir)?;
                    let w = crate::whisper::Whisper::new(api, &model, gpu, -1)?;
                    let cell = Arc::new(WhisperCell(Mutex::new(w)));
                    map.insert(gpu, Arc::clone(&cell));
                    cell
                }
            }
        };
        // Диаризацию собираем после финального решения об устройстве whisper: по
        // умолчанию отдаём движку имя его устройства (как референс — `CUDA0`).
        // W4: sortformer — только когда backend выбран явно/авто как sortformer;
        // Nemotron-3 идёт своим путём (модель движка не нужна, VRAM не занимает).
        if diarization {
            match diar_backend {
                DiarBackend::Sortformer => self
                    .log
                    .line("[diar] backend=sortformer (legacy) — путь движка без изменений"),
                DiarBackend::Off => self
                    .log
                    .line("[diar] backend=off — обычный ASR без меток спикеров"),
                DiarBackend::Nemotron3 => {}
            }
        }
        let diar = if diarization && diar_backend == DiarBackend::Sortformer {
            let diar_model = body
                .get("diarization_model")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .or_else(default_diarization_model)
                .ok_or_else(|| {
                    EngineError::Other(
                        "диаризация включена, но sortformer-модель не найдена: задайте \
                         auto_transcribe.diarization_model или установите модель \
                         (installers\\fetch_diarization_model.ps1). Fallback в speech запрещён \
                         (PLAN_AUTO_TRANSCRIBE §0 п.6)."
                            .to_string(),
                    )
                })?;
            if !diar_model.is_file() {
                return Err(EngineError::Other(format!(
                    "sortformer-модель не найдена: {}",
                    diar_model.display()
                )));
            }
            let backend = body
                .get("diarization_backend")
                .and_then(|v| v.as_str())
                .unwrap_or("sortformer");
            let feed_ms = body
                .get("diarization_feed_ms")
                .and_then(|v| v.as_f64())
                .unwrap_or(10_800_001.0);
            let device = body
                .get("diarization_device")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| self.engine_device_name(gpu));
            let mut d = DiarizationParams::new(&diar_model);
            d.backend = backend.to_string();
            d.feed_ms = feed_ms;
            d.device = device;
            self.log.line(&format!(
                "[transcribe] диаризация: {} (backend {backend}, feed_ms {feed_ms}, device {})",
                diar_model.display(),
                d.device.as_deref().unwrap_or("авто")
            ));
            Some(d)
        } else {
            None
        };

        // §6 (T3.1): задание автотранскрибации — приоритет 2 из 3. Пока оно идёт:
        // * индексация на паузе (`index.pause` — аренда ниже);
        // * при нехватке VRAM первыми уступают индексные роли, затем чат;
        // * индексация и предохранитель простоя не выбивают транскрибатор (флаг).
        let _flag = TranscribeGuard::set(&self.transcribe_active);
        let need_mib = transcribe_need_mib(&model, diar.as_ref().map(|d| d.model_path.as_path()));
        let _lease = self.prepare_demand(config::TRANSCRIBE_ROLE, need_mib, true)?;
        self.log.line(&format!(
            "[transcribe] задание: нужно ≈{need_mib} МиБ VRAM, приоритет роли '{}' = {}",
            config::TRANSCRIBE_ROLE,
            self.gpu.priority_of(config::TRANSCRIBE_ROLE)
        ));

        self.log.line(&format!(
            "[transcribe] язык ASR: {}",
            language.as_deref().unwrap_or("авто")
        ));
        // W4: Nemotron-3 — свой путь (декод один раз, ASR по срезу, диаризация по
        // полному WAV). Ветка sortformer ниже остаётся нетронутой (регресс).
        if diarization && diar_backend == DiarBackend::Nemotron3 {
            return self.transcribe_nemotron3(
                &cell,
                path,
                mode,
                &custom,
                language.as_deref(),
                return_text,
                diar_required,
            );
        }
        // F9: legacy sortformer не деградирует (движок отказывает без модели) —
        // не даём клиенту ложного ожидания от `diarization_required: false`.
        if diarization && diar_backend == DiarBackend::Sortformer && !diar_required {
            self.log.note(
                "[diar] diarization_required: false, но backend=sortformer (legacy): движок \
                 деградации не умеет — без модели задание всё равно откажет",
            );
        }
        // `off` + `mode: transcript`: движку нельзя отдавать `transcript` (он
        // потребует sortformer-модель), поэтому просим сплошной текст.
        let engine_mode = if diarization && diar_backend == DiarBackend::Off && mode == "transcript"
        {
            "speech"
        } else {
            mode
        };
        let w = cell.0.lock().unwrap();
        let tr = w.transcribe_file(
            Path::new(path),
            engine_mode,
            &custom,
            diar.as_ref(),
            language.as_deref(),
        )?;
        drop(w);
        // активность роли whisper — для вытеснения по простою (ARB-5, W3)
        self.note_used("whisper");
        let segments: Vec<Value> = tr
            .segments
            .iter()
            .map(|s| json!({ "text": s.text, "t_start": s.t_start, "t_end": s.t_end }))
            .collect();
        // `backend` — аддитивный ключ (старые клиенты его не читают).
        let mut diar_info = json!({ "enabled": diar.is_some() });
        if diarization {
            diar_info["backend"] = json!(diar_backend.as_str());
        }
        let mut out = json!({
            "path": path,
            "mode": mode,
            "custom": custom,
            "out_ext": tr.out_ext,
            "diarization": diar_info,
            "segments": segments,
            "stats": tr.json.get("stats").cloned().unwrap_or(Value::Null),
        });
        if return_text {
            out["text"] = json!(tr.raw_text);
        }
        Ok(out)
    }

    /// P3 (§2.2): вход в lease анонимизации (`/internal/anon/enter`).
    ///
    /// Тело: `{"lease_timeout_sec": 120, "reserve_mb": 2048}` (оба необязательны).
    /// Ответ: `{"granted": true, "gpu_mem_limit_mb": N}` — лимит передаётся
    /// sidecar'у (`--gpu-mem-limit-mb` → ORT CUDA EP `gpu_mem_limit`), `0` —
    /// замера нет, размер аренды контролирует ORT.
    ///
    /// Ошибки: lease уже выдан; бюджет ожидания busy-chat истёк (503 `gpu_busy`).
    fn internal_anon_enter(&self, body: &Value) -> Result<Value> {
        if self.anon_lease.load(Ordering::Relaxed) {
            return Err(EngineError::Other(
                "lease 'anon' уже выдан — сначала /internal/anon/exit".to_string(),
            ));
        }
        let budget_sec = body
            .get("lease_timeout_sec")
            .and_then(|v| v.as_u64())
            .unwrap_or(120)
            .clamp(1, 3600);
        let need_mib = body
            .get("reserve_mb")
            .and_then(|v| v.as_u64())
            .unwrap_or(2048);
        let deadline = std::time::Instant::now() + Duration::from_secs(budget_sec);

        // Бюджетное ожидание busy-chat (§2.2): занятые инстансы не выгружаем,
        // ждём окончания сеанса; не дождались — gpu_busy.
        loop {
            let busy: Vec<String> = self
                .uses()
                .iter()
                .filter(|u| u.is_busy())
                .map(|u| {
                    format!(
                        "{} (запросов: {})",
                        u.role,
                        u.active_requests + u.queued_requests
                    )
                })
                .collect();
            if busy.is_empty() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err(EngineError::Other(format!(
                    "GPU занят ({}): бюджет ожидания {} с истёк — lease 'anon' не выдан",
                    busy.join(", "),
                    budget_sec
                )));
            }
            std::thread::sleep(Duration::from_millis(250));
        }

        // План входа (index.pause + вытеснение незанятых) — применяем с бюджетом.
        let plan = {
            let uses = self.uses();
            dispatch::plan_anon_enter(&self.gpu, self.free_mib(), &uses, need_mib)
        };
        for line in plan.lines() {
            self.log.line(&format!("[anon] {line}"));
        }
        let applied = self
            .cl()?
            .try_with("anon:enter", DISPATCH_BUDGET, |cluster| {
                dispatch::apply(cluster, &self.pause, &plan)
            });
        if let Err(busy) = applied {
            return Err(EngineError::Other(format!(
                "движок занят ({busy}) — lease 'anon' не выдан, повторите"
            )));
        }
        let verdict_ok = plan.verdict.is_ok() || matches!(plan.verdict, Verdict::Unknown);
        if !verdict_ok {
            // Пауза поставлена действием плана, но lease не выдан — снимаем здесь
            // же (чужую паузу `resume` не трогает, R30).
            let _ = self.pause.resume();
            return Err(EngineError::Other(format!(
                "не хватает VRAM для анонимизации: {} — повторите после окончания сеанса chat",
                plan.shortage().unwrap_or("вытеснение не помогло")
            )));
        }
        // Лимит для ORT: свободная VRAM после вытеснения минус системный резерв.
        let limit = self
            .free_mib()
            .map(|f| f.saturating_sub(self.gpu.reserve_mb))
            .unwrap_or(0);
        self.anon_lease.store(true, Ordering::Relaxed);
        self.log.line(&format!(
            "[anon] lease выдан (резерв {} МиБ, лимит ORT {} МиБ) — ждём /internal/anon/exit",
            need_mib, limit
        ));
        Ok(json!({"granted": true, "gpu_mem_limit_mb": limit}))
    }

    /// P3 (§2.2): выход из lease (`/internal/anon/exit`) — идемпотентен.
    ///
    /// Снимает нашу `index.pause` (чужую не трогает) и флаг блокировки загрузки;
    /// вытесненные роли возвращаются по потребности (LOAD_ON_DEMAND).
    fn internal_anon_exit(&self) -> Result<Value> {
        let was = self.anon_lease.swap(false, Ordering::Relaxed);
        match self.pause.resume() {
            Ok(true) => self.log.line("[anon] lease снят: index.pause отпущена"),
            _ => self.log.line(&format!(
                "[anon] lease снят (был активен: {was}); index.pause чужая или уже снята"
            )),
        }
        Ok(json!({"ok": true, "was_active": was}))
    }
}

/// W4: выбор backend и nemotron3-ветка — это данные **живой машины**
/// (`ClusterBackend`), а не ответы фасада, поэтому отдельный `impl`.
impl ClusterBackend {
    /// Backend диаризации для запроса: тело → конфиг → авто (решение владельца).
    ///
    /// Тело `diarization_backend` сильнее конфига — так `hds-index` может просить
    /// конкретный backend на один запрос, не меняя конфиг. Неизвестное значение
    /// не ломает задание: предупреждение в лог и решение по умолчанию.
    fn pick_diar_backend(&self, body: &Value) -> DiarBackend {
        let raw = body
            .get("diarization_backend")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match raw {
            Some(v) => match DiarBackend::parse(v) {
                Some(b) => b,
                None => {
                    let fallback = self.resolved_diar_backend();
                    self.log.note(&format!(
                        "[diar] diarization_backend '{v}' неизвестен (nemotron3|sortformer|off) — \
                         беру {}",
                        fallback.as_str()
                    ));
                    fallback
                }
            },
            None => self.resolved_diar_backend(),
        }
    }

    /// Backend по умолчанию: конфиг, а если секции нет — авто (решение №10).
    ///
    /// Авто: `nemotron3`, когда файл модели есть **и** проходит sha256; иначе
    /// `sortformer` + предупреждение в лог. Решение кэшируется (`OnceLock`),
    /// поэтому 400 МБ хешируются не чаще одного раза за процесс.
    fn resolved_diar_backend(&self) -> DiarBackend {
        *self.diar_auto.get_or_init(|| {
            if let Some(b) = self.diar.backend {
                // F2/F5: видно, что backend взят из конфига хоста (а не из тела).
                self.log.line(&format!(
                    "[diar] backend={} (diarization.backend)",
                    b.as_str()
                ));
                return b;
            }
            let cfg = self.diar.nemotron_config();
            let ok = !cfg.model.as_os_str().is_empty()
                && cfg.model.is_file()
                && hds_diarize::verify_model(&cfg.model).is_ok();
            if ok {
                self.log.line(&format!(
                    "[diar] секция diarization не задана: backend=nemotron3 (модель {} проходит \
                     sha256)",
                    cfg.model.display()
                ));
                DiarBackend::Nemotron3
            } else {
                self.log.note(
                    "[diar] секция diarization не задана, модель Nemotron-3 не найдена или не \
                     прошла sha256 — backend=sortformer (legacy)",
                );
                DiarBackend::Sortformer
            }
        })
    }

    /// Диаризация полного WAV моделью Nemotron-3 → turns + имя устройства.
    ///
    /// ORT-сессия живёт в хосте (создаётся при первом задании): загрузка модели —
    /// основная цена старта, а задания идут последовательно. `Mutex` держится на
    /// время прогона — параллельные файлы ждут освобождения сессии.
    fn run_nemotron(
        &self,
        samples: &[i16],
        sample_rate: u32,
    ) -> Result<(Vec<hds_diarize::Turn>, String)> {
        let cfg = self.diar.nemotron_config();
        let mut guard = self.nemotron.lock().unwrap();
        if guard.is_none() {
            self.log.line(&format!(
                "[diar] nemotron3: модель {}, EP {}, блок {:.0} мин, порог {:.2}/{:.2}",
                cfg.model.display(),
                cfg.device.as_str(),
                cfg.chunk_min,
                cfg.onset,
                cfg.offset
            ));
            let d = Diarizer::load(&cfg).map_err(|e| {
                EngineError::Other(format!("модель Nemotron-3 ({}): {e}", cfg.model.display()))
            })?;
            *guard = Some(d);
        }
        let d = guard.as_mut().expect("только что создан");
        let turns = d
            .run_i16(samples, sample_rate)
            .map_err(|e| EngineError::Other(format!("диаризация Nemotron-3: {e}")))?;
        Ok((turns, d.device().as_str().to_string()))
    }

    /// Nemotron-3 (W4): ffmpeg → полный WAV → ASR по срезу → диаризация по
    /// полному WAV → постфильтр → сшивка → `.md`.
    ///
    /// Инварианты варианта A (`PLAN_DIARIZATION_NEMOTRON.md` §3.4):
    /// * декодирование **одно**, этот же WAV идёт в диаризацию;
    /// * обрезка ведущей тишины — только вход ASR (PCM-срез, без второго декода);
    /// * `trim_offset` прибавляется к таймкодам ASR ровно один раз (в
    ///   [`diar::merge_absolute`] и в постфильтре);
    /// * `turns`, `segments[]` ответа, `.md` и `.srt` — сразу в абсолютной шкале.
    #[allow(clippy::too_many_arguments)]
    fn transcribe_nemotron3(
        &self,
        cell: &Arc<WhisperCell>,
        src: &str,
        mode: &str,
        custom: &str,
        language: Option<&str>,
        return_text: bool,
        diar_required: bool,
    ) -> Result<Value> {
        let started = Instant::now();
        let ffmpeg = diar::find_ffmpeg(self.ffmpeg.as_deref()).ok_or_else(|| {
            EngineError::Other(
                "диаризация nemotron3: не найден ffmpeg (index.ffmpeg_cmd → PATH → стандартные \
                 каталоги); установите ffmpeg"
                    .to_string(),
            )
        })?;
        let tmp = diar::TempDir::new("hds_nemotron")
            .map_err(|e| EngineError::Other(format!("временный каталог задания: {e}")))?;
        let full = tmp.path().join("full.wav");

        // [decode] один проход: этот WAV — эталон шкалы для ASR и диаризации.
        let t0 = Instant::now();
        decode_to_wav(&ffmpeg, Path::new(src), &full)
            .map_err(|e| EngineError::Other(format!("декодирование {src}: {e}")))?;
        let decode_sec = t0.elapsed().as_secs_f64();
        let wav =
            read_wav(&full).map_err(|e| EngineError::Other(format!("{}: {e}", full.display())))?;
        self.log.line(&format!(
            "[diar] декод: {:.1} с аудио за {decode_sec:.2} с ({})",
            wav.samples.len() as f64 / wav.sample_rate as f64,
            ffmpeg.display()
        ));
        // F8 (ревью M5): предел длительности — понятная ошибка **до** ASR и
        // диаризации, а не через час работы. Проверка дешёвая (длина сэмплов).
        if wav.duration_sec() > hds_diarize::MAX_DIAR_SEC {
            return Err(EngineError::Other(format!(
                "запись {:.1} ч превышает предел диаризации {:.1} ч (WAV/RIFF на этом пути; \
                 RF64 пока не поддерживается): разделите файл на части",
                wav.duration_sec() / 3600.0,
                hds_diarize::MAX_DIAR_SEC / 3600.0
            )));
        }

        // [trim] ведущая тишина — только для ASR (диаризация её не видит).
        let t0 = Instant::now();
        let rate = wav.sample_rate;
        let total_samples = wav.samples.len();
        let cut = if self.diar.asr.trim_leading_silence {
            leading_silence_samples(&wav.samples, rate, &self.diar.trim_config())
        } else {
            0
        };
        let trim_offset = cut as f64 / rate as f64;
        let asr_input = if cut == 0 {
            full.clone()
        } else {
            let p = tmp.path().join("asr_trim.wav");
            write_wav(&p, &wav.samples[cut..], rate)
                .map_err(|e| EngineError::Other(format!("срез WAV: {e}")))?;
            p
        };
        self.log.line(&format!(
            "[diar] обрезка ASR: {trim_offset:.3} с ведущей тишины, срез {:.1} с ({:.2} с)",
            total_samples.saturating_sub(cut) as f64 / rate as f64,
            t0.elapsed().as_secs_f64()
        ));
        // W7 (RSS ≤ 1.5 ГБ на 77 мин): на время ASR полный PCM не держим — его
        // нагрузка (модель и буферы движка) и так доминирует в пике процесса;
        // постфильтр и диаризация читают WAV заново (~0.1 с на 77 мин).
        drop(wav);

        // [asr] движку — срез; режим `subtitle` нужен ради таймкодов.
        let t0 = Instant::now();
        let tr = {
            let w = cell.0.lock().unwrap();
            w.transcribe_file(&asr_input, diar::ASR_MODE_SUBTITLE, custom, None, language)?
        };
        // активность роли whisper — для вытеснения по простою (ARB-5, W3)
        self.note_used("whisper");
        let asr_sec = t0.elapsed().as_secs_f64();
        self.log.line(&format!(
            "[diar] ASR: {} сегментов за {asr_sec:.1} с (язык {})",
            tr.segments.len(),
            language.unwrap_or("авто")
        ));
        // W7: полный WAV нужен постфильтру и диаризации — читаем заново.
        let t0 = Instant::now();
        let wav =
            read_wav(&full).map_err(|e| EngineError::Other(format!("{}: {e}", full.display())))?;
        self.log.line(&format!(
            "[diar] повторное чтение WAV для постфильтра и диаризации: {:.2} с",
            t0.elapsed().as_secs_f64()
        ));
        // [filter] «реплики из тишины» — по полному WAV, offset один раз.
        let filtered = if self.diar.asr.drop_silent_segments {
            drop_silent_segments(&tr.segments, &wav, trim_offset, &self.diar.filter_config())
        } else {
            FilterOutcome {
                kept: tr.segments.clone(),
                dropped: Vec::new(),
            }
        };
        if !filtered.dropped.is_empty() {
            for s in filtered.dropped.iter().take(5) {
                self.log.line(&format!(
                    "[diar] отброшено (тишина): [{:.2}-{:.2}] {}",
                    s.t_start + trim_offset,
                    s.t_end + trim_offset,
                    s.text
                ));
            }
            self.log.line(&format!(
                "[diar] постфильтр: отброшено {} из {} сегментов",
                filtered.filtered_count(),
                tr.segments.len()
            ));
        }

        // [diar] Nemotron-3 — по полному WAV; сбой при `required: false` не валит
        // задание (пишем `.md` без меток, `diarization.enabled: false`).
        let t0 = Instant::now();
        let (turns, device, diar_error) = match self.run_nemotron(&wav.samples, wav.sample_rate) {
            Ok((turns, device)) => (turns, device, None),
            Err(e) => {
                let msg = e.to_string();
                if diar_required {
                    return Err(e);
                }
                self.log.note(&format!(
                    "диаризация nemotron3 не удалась ({msg}) — пишу .md без меток \
                     (diarization_required: false)"
                ));
                (Vec::new(), "нет".to_string(), Some(msg))
            }
        };
        let diar_sec = t0.elapsed().as_secs_f64();
        let num_speakers = diar::speaker_count(&turns);
        self.log.line(&format!(
            "[diar] nemotron3: EP={device}, {num_speakers} спикеров, {} turn'ов, {diar_sec:.1} с",
            turns.len()
        ));

        // [merge] сегменты (шкала среза) + turns (абсолютная) → блоки `.md`.
        let blocks = diar::merge_absolute(&filtered.kept, &turns, trim_offset);
        let text = render_md(&blocks, diar::MD_UNASSIGNED);
        let total_sec = started.elapsed().as_secs_f64();
        let stats = diar::NemotronStats {
            num_speakers,
            num_turns: turns.len(),
            filtered_segments: filtered.filtered_count(),
            timings: diar::NemotronTimings {
                decode: decode_sec,
                asr: asr_sec,
                diar: diar_sec,
                total: total_sec,
            },
        };
        let segments: Vec<Value> = filtered
            .kept
            .iter()
            .map(|s| {
                json!({
                    "text": s.text,
                    "t_start": s.t_start + trim_offset,
                    "t_end": s.t_end + trim_offset,
                })
            })
            .collect();
        self.log.line(&format!(
            "[diar] итог: {} реплик, {num_speakers} спикеров, {total_sec:.1} с",
            blocks.len()
        ));
        let mut diar_info = json!({
            "enabled": diar_error.is_none(),
            "backend": DiarBackend::Nemotron3.as_str(),
            "num_speakers": num_speakers,
        });
        if let Some(err) = &diar_error {
            diar_info["error"] = json!(err);
        }
        let mode_out = effective_mode(mode);
        if mode_out != mode {
            self.log.line(&format!(
                "[diar] mode '{mode}' → '{mode_out}' (диаризация всегда .md)"
            ));
        }
        let mut out = json!({
            "path": src,
            "mode": mode_out,
            "custom": custom,
            "out_ext": "md",
            "diarization": diar_info,
            "segments": segments,
            "stats": stats.to_json(tr.json.get("stats")),
        });
        if return_text {
            out["text"] = json!(text);
        }
        Ok(out)
    }
}

/// F10 (ревью L1): фактический режим ответа nemotron-ветки.
///
/// Диаризация всегда даёт `.md` с метками (`out_ext: "md"`), поэтому `mode` в
/// ответе — `transcript`, даже если клиент просил `speech` (раньше в ответе
/// возвращался запрошенный режим, и потребитель API не мог отличить фактический
/// формат от запрошенного). Расхождение пишется в лог вызывающим.
pub(super) fn effective_mode(_requested: &str) -> &'static str {
    "transcript"
}
