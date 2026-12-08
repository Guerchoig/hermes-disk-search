//! Вопрос агента пользователю: состояние вопроса (`AskState`) и его мост в
//! шлюз (`UiAskUser`), A5.3 §4.3.
//!
//! V2-34 (`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_F.md`): вынесено из
//! `agent_session.rs` без изменения поведения. Публичные имена (`AskError`,
//! `AskState`, `UiAskUser`) реэкспортирует `mod.rs`, поэтому
//! `hds_app::agent_session::*` видит их как прежде.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use hds_agent::gateway::AskUser;

use super::Turn;
/// Внутреннее состояние вопроса: номер, висящий вопрос и ответ.
#[derive(Debug, Default)]
struct AskInner {
    next_id: u64,
    pending: Option<(u64, String)>,
    answer: Option<String>,
}

/// Отказ `POST /api/agent/answer`: нет вопроса / номер устарел.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskError {
    /// Висящего вопроса нет (уже отвечен, снят или не задавался).
    None,
    /// Номер не совпал: агент ждёт другой вопрос.
    Stale,
}

/// Итог ожидания ответа в [`AskState::wait`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AskWait {
    Answered(String),
    Cancelled,
    Timeout,
}

/// Состояние вопроса агента пользователю (`ask_user`, A5.3 §4.3).
///
/// Одно на проект (`Turn::ask_state`). `ask` вызывается **в потоке чтения
/// воркера** и блокирует его до ответа, поэтому здесь нет ни замка реестра, ни
/// замка фильтра — только собственный `Mutex` + `Condvar`.
#[derive(Debug, Default)]
pub struct AskState {
    inner: Mutex<AskInner>,
    cv: Condvar,
}

impl AskState {
    /// Задать вопрос: выдаёт номер и делает его висящим. `answer` — только
    /// через [`AskState::answer`] (номер должен совпасть).
    pub(super) fn post(&self, question: &str) -> u64 {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.next_id += 1;
        let id = inner.next_id;
        inner.answer = None;
        inner.pending = Some((id, question.to_string()));
        id
    }

    /// Номер висящего вопроса (`None` — вопроса нет).
    pub fn pending(&self) -> Option<u64> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
            .as_ref()
            .map(|(id, _)| *id)
    }

    /// Ответ пользователя: `None` — вопроса нет, `Stale` — номер не совпал.
    /// Ответ забирает ожидающий поток (`ask`), поэтому повторный ответ по тому
    /// же номеру снова получит `None`.
    pub fn answer(&self, id: u64, answer: &str) -> Result<(), AskError> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match inner.pending.as_ref() {
            None => Err(AskError::None),
            Some((pending, _)) if *pending != id => Err(AskError::Stale),
            Some(_) => {
                inner.pending = None;
                inner.answer = Some(answer.to_string());
                self.cv.notify_all();
                Ok(())
            }
        }
    }

    /// Снять висящий вопрос (`abort`/`stop`, сброс состояния тестов).
    /// `Some(id)` — что именно сняли.
    pub fn cancel(&self) -> Option<u64> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let id = inner.pending.take().map(|(id, _)| id);
        if id.is_some() {
            self.cv.notify_all();
        }
        id
    }

    /// Дождаться ответа не дольше `deadline`; `stopped` — выход по «Стоп».
    ///
    /// Проверка флага идёт кусочками по 250 мс: `notify_all` будит и по ответу,
    /// и по отмене, а «Стоп» приходит из другого потока без уведомления.
    pub(super) fn wait(&self, deadline: Instant, stopped: impl Fn() -> bool) -> AskWait {
        const SLICE: Duration = Duration::from_millis(250);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(text) = inner.answer.take() {
                return AskWait::Answered(text);
            }
            if inner.pending.is_none() || stopped() {
                inner.pending = None;
                return AskWait::Cancelled;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // По таймауту вопроса больше нет: поздний ответ не должен
                // «повиснуть» в состоянии до следующего хода.
                inner.pending = None;
                return AskWait::Timeout;
            }
            let step = left.min(SLICE);
            let (guard, _) = match self.cv.wait_timeout(inner, step) {
                Ok(pair) => pair,
                Err(e) => e.into_inner(),
            };
            inner = guard;
        }
    }
}

/// [`AskUser`] вкладки: вопрос — событием в ленту, ответ — из
/// `POST /api/agent/answer`. Вопрос приходит **уже деанонимизированным**
/// (разбирает шлюз, AG-1), поэтому в ленте видны значения.
pub struct UiAskUser {
    turn: Arc<Turn>,
    ask: Arc<AskState>,
    timeout: Duration,
}

impl UiAskUser {
    /// Новый обработчик вопроса: `timeout` — `agent.ask_timeout_sec` (600 с).
    pub fn new(turn: Arc<Turn>, ask: Arc<AskState>, timeout: Duration) -> UiAskUser {
        UiAskUser { turn, ask, timeout }
    }
}

impl AskUser for UiAskUser {
    fn ask(&self, question: &str) -> Result<Value, String> {
        // D-1: после `abort` SDK делает ещё итерацию и спрашивает снова. Вопрос
        // не публикуем (`ask_id` не выдаём, `ask` в ленту не кладём) — иначе UI
        // показывает второй вопрос, а `busy` висит до таймаута воркера.
        if self.turn.aborted.load(Ordering::SeqCst) {
            return Err("вопрос снят: ход остановлен".to_string());
        }
        let id = self.ask.post(question);
        self.turn.push(
            "ask",
            Some(json!({ "ask_id": id, "question": question })),
            None,
        );
        let deadline = Instant::now() + self.timeout;
        match self.ask.wait(deadline, || self.turn.is_stopped()) {
            AskWait::Answered(text) => Ok(json!({ "answer": text })),
            AskWait::Cancelled => {
                self.turn.push(
                    "ask_cancelled",
                    Some(json!({ "ask_id": id, "reason": "ход остановлен" })),
                    None,
                );
                Err("вопрос снят: ход остановлен".to_string())
            }
            AskWait::Timeout => {
                self.turn.push(
                    "ask_timeout",
                    Some(json!({
                        "ask_id": id,
                        "timeout_sec": self.timeout.as_secs(),
                    })),
                    None,
                );
                Err("вопрос без ответа: истёк таймаут".to_string())
            }
        }
    }
}
