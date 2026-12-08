//! Ход проекта и кольцо событий вкладки «Агент»: `Item`, `Turn`, насос событий.
//!
//! V2-34 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md`): вынесено из
//! `agent_session.rs` без изменения поведения. Публичные имена (`Item`, `Turn`)
//! реэкспортирует `mod.rs`, поэтому `hds_app::agent_session::*` видит их как
//! прежде.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use hds_agent::gateway::GatewayEvent;

use super::{AgentApi, AskState, POLL, RING};
/// Событие кольца. `text` — деанонимизированный вид (лента A5.3), `raw` — «как
/// видит модель» (метки).
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub seq: u64,
    pub kind: String,
    pub ts: f64,
    pub text: Option<Value>,
    pub raw: Option<Value>,
}

impl Item {
    pub(super) fn to_json(&self) -> Value {
        json!({
            "seq": self.seq,
            "kind": self.kind,
            "ts": self.ts,
            "text": self.text,
            "raw": self.raw,
        })
    }
}

fn now_ts() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Один ход проекта: занятость, кольцо событий, сессия и насос.
pub struct Turn {
    /// Ход идёт: второй `message` получает 409 (В-A5.2-3).
    pub(super) busy: AtomicBool,
    /// Процесс открыт (`start` уже отправлен) — повторный `open` дублировал бы
    /// историю (A0 §3.6).
    pub(super) opened: AtomicBool,
    /// Насосу пора выходить (`stop`, сброс состояния тестов), а висящий вопрос —
    /// снять (иначе поток чтения воркера не прочитает `abort`).
    pub(super) stop: AtomicBool,
    /// Ход остановлен пользователем (`abort`): новые вопросы агента не
    /// публикуются, а сразу отклоняются (D-1). SDK после ошибки прерванного
    /// `ask_user` делает ещё итерацию и спрашивает снова — без этого гейта UI
    /// видел бы второй вопрос, а `busy` не снимался бы до таймаута воркера
    /// (30 мин). Сбрасывается следующим `message`.
    pub(super) aborted: AtomicBool,
    pub(super) events: Mutex<VecDeque<Item>>,
    pub(super) session: Mutex<Option<String>>,
    pub(super) pump: Mutex<Option<JoinHandle<()>>>,
    /// Сквозной номер события (общий счётчик процесса): номер выдаёт кольцо, а
    /// не `AgentApi` — так событие можно положить из потока чтения воркера
    /// (`ask_user`), не имея ссылки на состояние вкладки.
    seq: Arc<AtomicU64>,
    /// Будильник кольца (A5.3 §4.2): счётчик + `Condvar`. Поток SSE ждёт его до
    /// 15 с, затем читает кольцо по `after` — насос и кольцо не меняются.
    notify: Arc<(Mutex<u64>, Condvar)>,
    /// Вопрос агента: одно состояние на проект, а не на ход — шлюз переживает
    /// ходы (`get_or_open`), и `UiAskUser` первого хода должен видеть тот же
    /// `AskState`, что `POST /api/agent/answer`.
    ask: Mutex<Option<Arc<AskState>>>,
}

impl Turn {
    pub(super) fn new(seq: Arc<AtomicU64>) -> Turn {
        Turn {
            busy: AtomicBool::new(false),
            opened: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            aborted: AtomicBool::new(false),
            events: Mutex::new(VecDeque::with_capacity(RING)),
            session: Mutex::new(None),
            pump: Mutex::new(None),
            seq,
            notify: Arc::new((Mutex::new(0), Condvar::new())),
            ask: Mutex::new(None),
        }
    }

    /// Добавить событие в кольцо; старые вытесняются (500 — граница §4.2).
    /// После вставки будит поток SSE. Возвращает выданный номер.
    pub(super) fn push(&self, kind: &str, text: Option<Value>, raw: Option<Value>) -> u64 {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
            while events.len() >= RING {
                events.pop_front();
            }
            events.push_back(Item {
                seq,
                kind: kind.to_string(),
                ts: now_ts(),
                text,
                raw,
            });
        }
        let (lock, cv) = &*self.notify;
        if let Ok(mut counter) = lock.lock() {
            *counter = counter.wrapping_add(1);
        }
        cv.notify_all();
        seq
    }

    /// Дождаться нового события (будильник из [`Turn::push`]) не дольше
    /// `timeout`. `true` — что-то пришло, `false` — истёк таймаут (пора послать
    /// heartbeat). Ошибка/отравление замка — тоже «ждать дальше».
    pub fn wait_for_change(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.notify;
        let mut seen = match lock.lock() {
            Ok(guard) => guard,
            Err(e) => e.into_inner(),
        };
        let start = *seen;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return *seen != start;
            }
            let (guard, _) = match cv.wait_timeout(seen, left) {
                Ok(pair) => pair,
                Err(e) => e.into_inner(),
            };
            seen = guard;
            if *seen != start {
                return true;
            }
        }
    }

    /// `true` — ход остановлен пользователем (вопрос снимается, а не висит).
    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Состояние вопроса проекта (заводится при первом обращении).
    pub(super) fn ask_state(&self) -> Arc<AskState> {
        let mut guard = self.ask.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(guard.get_or_insert_with(|| Arc::new(AskState::default())))
    }

    /// Номер висящего вопроса агента, если он ждёт ответа.
    pub fn pending_ask(&self) -> Option<u64> {
        self.ask_state().pending()
    }

    /// Снять висящий вопрос (перед `abort`/`stop`): поток чтения воркера
    /// проснётся с ошибкой, `done` на `abort` будет прочитан насосом, и `busy`
    /// снимется (грабля §6 п.5). Событие `ask_cancelled` кладёт `UiAskUser`.
    pub fn cancel_ask(&self) -> Option<u64> {
        self.ask_state().cancel()
    }

    /// Занятость хода (ответ `/events` и проверка «второй ход»).
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Выставить «ход идёт» — только для интеграционных тестов маршрутов
    /// (A5.6: 409 «ход идёт, остановить не удалось» без живого воркера).
    #[doc(hidden)]
    pub fn set_busy_for_tests(&self, busy: bool) {
        self.busy.store(busy, Ordering::SeqCst);
    }

    /// Сессия воркера, если она уже выдана.
    pub fn session(&self) -> Option<String> {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Номер последнего события в кольце (0 — событий нет).
    pub fn last_seq(&self) -> u64 {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .back()
            .map(|i| i.seq)
            .unwrap_or(0)
    }
}

/// Насос событий проекта: `next_event` под замком реестра, события в кольцо.
///
/// Замок держится только на время одного опроса (≤ [`POLL`]) — следующая
/// реплика ждёт освобождения не дольше периода опроса.
pub(super) fn pump_loop(api: &AgentApi, turn: &Turn, project: &str) {
    loop {
        if turn.stop.load(Ordering::SeqCst) {
            break;
        }
        let event = {
            let mut registry = match api.registry.lock() {
                Ok(registry) => registry,
                Err(_) => break,
            };
            match registry.get_mut(project) {
                Some(gateway) => gateway.next_event(POLL),
                // Проект выгружен (LRU или простой): насос завершается, кольцо и
                // `session_id` остаются — сессия возобновится следующим ходом.
                None => break,
            }
        };
        match event {
            Ok(GatewayEvent::Agent { raw, text, .. }) => {
                api.push(turn, "agent", Some(text), Some(raw));
            }
            Ok(GatewayEvent::Redacted { hits }) => {
                let labels: Vec<Value> = hits
                    .iter()
                    .map(|h| json!({ "label": h.label, "source": h.source.as_str() }))
                    .collect();
                api.push(turn, "redacted", Some(json!({ "hits": labels })), None);
            }
            Ok(GatewayEvent::TurnEnd {
                ok,
                reason,
                text,
                error,
                tools,
                raw,
            }) => {
                api.push(
                    turn,
                    "turn_end",
                    Some(json!({
                        "ok": ok,
                        "reason": reason,
                        "text": text,
                        "error": error,
                        "tools": tools,
                    })),
                    Some(raw),
                );
                turn.busy.store(false, Ordering::SeqCst);
            }
            Ok(GatewayEvent::Done { ok, result, error }) => {
                api.push(
                    turn,
                    "done",
                    Some(json!({ "ok": ok, "result": result, "error": error })),
                    None,
                );
                turn.busy.store(false, Ordering::SeqCst);
            }
            // Готовность канала — не событие ленты (A5.3 покажет отдельно).
            Ok(GatewayEvent::Ready { .. }) => {}
            Err(e) if e.is_timeout() => {}
            Err(e) => {
                // Закрытый канал на простое — не ошибка пользователю; сбой
                // посреди хода — событие и снятие `busy`.
                if !turn.busy.load(Ordering::SeqCst) {
                    break;
                }
                api.push(turn, "error", Some(json!({ "error": e.to_string() })), None);
                turn.busy.store(false, Ordering::SeqCst);
                break;
            }
        }
    }
}
