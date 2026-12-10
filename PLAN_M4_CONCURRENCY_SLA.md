# PLAN_M4_CONCURRENCY_SLA.md — детальный план M4 («Конкурентность и SLA ≤5 мин», Э4/W3)

> Дополняет `PLAN_SERVER_MULTIUSER.md` §2 (**W3** «Конкурентность, планирование и квоты»)
> и §5 (**этап Э4**). Структура — по образцу `PLAN_M2_SERVER_PROFILE.md` /
> `PLAN_M3_NETWORK_PERIMETER.md`. Промт для нового чата — `docs/archive/M4_HANDOFF_PROMPT.md`.
> Код-ревью предыдущего этапа — `docs/archive/M3_CODE_REVIEW.md`.
>
> **Основание:** M1 (доступ/токены/проекты), M2 (серверный профиль и службы) и M3
> (сетевая часть Э2: TLS-прокси, аудит, rate-limit, hardening) закрыты на ветке
> `server-multiuser`. Целевой сценарий — **5 пользователей на одной машине**, все ходят
> в тяжёлый RAG `ask_my_files`; **SLA — ≤5 минут на ответ** (`PLAN_SERVER_MULTIUSER.md`
> §2 W3, §5 Э4). Дорожная карта после M3 указывает именно Э4 (Э5/Э6/Э7/Э8–Э11 — позже).
>
> **Статус:** запланирован 08.10.2026. Ветка — **`server-multiuser`**.
>
> **Зависимости:** M1 (токен → пользователь → проекты — ключ для квот и fair-share),
> M2 (профиль `server`, каталог состояния), M3 (rate-limit/аудит/периметр — база для
> очереди и квот, а также источник хвостов трека **T0**).
>
> **Включает трек T0** — хвосты `docs/archive/M3_CODE_REVIEW.md`: §3 (F1–F10) и §5 (незакрытые
> F5–F10 из `docs/archive/M2_CODE_REVIEW.md`). Это условие «не потерять хвосты» — они закрываются
> **первыми** коммитами этапа, как это было в M2/M3.

## 1. Вводные (факты из кода, а не предположения)

| Факт | Где |
|---|---|
| `llm_server.parallel: 1` — слоты чата по умолчанию **одна**; бюджет VRAM уже умеет считать KV под `n_parallel`: `kv_cache_mib(meta, n_ctx, n_parallel, kv_bits)`, `estimate_need_mib`, `check_fit(free, need, reserve)` | `config.example.yaml:74`, `crates/hds-llama/src/budget.rs:25-105` |
| Роли и фасад: `chat :8010`, `embedding :8011`, `rerank :8012`; владелец портов — `bin\llm_host.exe`; арбитр VRAM (`gpu.policy`, `priorities`, `evict_idle_sec`, `abandoned_request_sec`, `pause_index_on_query`) уже работает | `crates/hds-llama/src/{host.rs,config.rs,facade.rs}`, `config.example.yaml:115-128` |
| MCP-сервер: поток на соединение (`std::thread::spawn`), лимит частоты + `max_inflight` есть, но **ключ — токен**, не пользователь; отдельного «встань в очередь и дождись» нет — при насыщении сразу `429` | `crates/hds-mcp/src/http.rs:385-520`, `crates/hds-core/src/ratelimit.rs` |
| RAG `ask` ходит в фасад с таймаутом из `chat.timeout` (сек); потолок ответа — `chat.rag_max_tokens`, бюджет контекста — `chat.max_context_chars` | `crates/hds-search/src/rag.rs:109-186` |
| **БД: `journal_mode`/`busy_timeout` не задаются нигде** (SQLite defaults: journal `DELETE`, без ожидания блокировки) — риск «database is locked» при 5 читателях + писателе | `crates/hds-core/src/db.rs` (поиск по `PRAGMA`/`busy_timeout` пуст) |
| Писатель БД — конвейер индексации/watcher; читатели — MCP/UI/CLI, каждый со своим соединением; `Connection` не шарится | `crates/hds-index/src/pipeline.rs`, `crates/hds-core/src/db.rs` |
| Квоты: `rate_limit.{requests_per_min, burst, login_per_min, max_inflight}` — общие, **пер-токен**; пользовательских квот нет | `crates/hds-core/src/ratelimit.rs:26-60` |
| Диагностика: `hds check` (`run_checks`) и `/api/diagnostics`; метрик очереди/слотов/времени ожидания нет | `crates/hds-index/src/diag.rs:747`, `crates/hds-ui/src/lib.rs:212` |
| Нагрузочной приёмки нет: `tools/parity/*` — спайки W0–W4 и паритетные скрипты; прогона «5 × `ask_my_files`» нет | `tools/parity/` |
| Индексация «уступает» частично: `gpu.policy: query_priority` + `pause_index_on_query: true` (файл `index.pause`) уже есть; приоритет **пользовательских** задач vs индексных — нет | `crates/hds-llama/src/{host.rs,config.rs}` |

## 2. Границы M4

**Входит:**
- **T0 — хвосты ревью** (`docs/archive/M3_CODE_REVIEW.md` §3 и §5) — закрыть до новой функциональности.
- **Конкурентность БД:** `journal_mode=WAL` + `busy_timeout` + read-only соединения
  читателей; один писатель (инвариант + тест); стресс-прогон «5 чтений + индексация».
- **Слоты чата под SLA:** `llm_server.parallel` 5–6 с расчётом VRAM существующим бюджетом,
  **явная** ошибка при нехватке (не молчаливая деградация — решение заказчика 29.09.2026),
  подобранный `ctx_per_slot` для RAG; фиксация в `config.example.yaml`/README.
- **Очередь и fair-share по пользователю:** серверная очередь тяжёлых RAG с приоритетом по
  пользователю (round-robin между пользователями, FIFO внутри), таймаут ожидания, метрики
  очереди; ключ лимитов — **пользователь**, а не токен.
- **Квоты:** предел одновременных RAG на пользователя (переносится с токена), частота — на
  пользователя; индексные задачи — приоритет ниже пользовательских.
- **Диагностика конкуренции:** слоты/очередь/время ожидания в `hds check` и
  `/api/diagnostics` (расширение пунктов M3).
- **Нагрузочная приёмка:** 5 одновременных `ask_my_files` → **p95 ≤ 5 мин**, отчёт.
- Тесты (юнит + сокет + стресс), обновление README/README_SERVER_MULTIUSER/STATUS и
  `PLAN_SERVER_MULTIUSER.md` §9.

**Не входит (M5+; фиксируем явно, чтобы не потерять):**
- **Внешняя чат-модель** `chat.provider: remote` (W9/**Э6**) — хвост Э2, названный в
  `PLAN_SERVER_MULTIUSER.md` §9 («осталось из Э2 — отправка во внешний API»). В M4 — только
  **задел**: контракт ключей (§3.5). Реализация — M5; это же и «ключевой рычаг SLA», если
  замеры M4 покажут, что 12 ГБ не тянут 5 слотов (см. §7).
- GPU multi-vendor (Э5/W4), управление службами/токенами из UI (Э7/W10), пакеты
  (Э8/Э9/W6/W7), эксплуатация `healthz`/бэкап/обновление (Э10/W8), общая нагрузочная
  приёмка Э11 (в M4 — только конкуренция RAG).
- **Десктоп-профиль не меняем:** очередь/квоты выключены, лимиты/аудит — как в M3
  (выключены по умолчанию); `profile: server` меняет только дефолты.

### 2.1. Хвосты, которые M4 обязан закрыть (иначе потеряются)

| Источник | Что | Куда |
|---|---|---|
| `docs/archive/M3_CODE_REVIEW.md` §3 F1–F5 | `token_issue` в аудите; `admin_op` с фактическим статусом; UI-`unauthorized` с method/path; доставка `503`/`413` (обрыв соединения); сокет-тесты T3/T4 | T0 |
| `docs/archive/M3_CODE_REVIEW.md` §3 F6–F10 | разбор JSON-RPC вместо подстроки; `/health` вне лимитов; пункт «периметр» в `hds check`; `Host` (поправить план либо прочитать); мелочи (версия в `/health`, заголовки лимитов, асимметрия аудита, read-timeout) | T0 |
| `docs/archive/M3_CODE_REVIEW.md` §5 (из `docs/archive/M2_CODE_REVIEW.md`) | **F5** PID-файлы (писать в `run`, чистить, проверять личность процесса), **F6** дубль `system_state_dir`, **F7** пароль в аргументах `hds login`, **F10.1–F10.4** (комментарий конфига, логи LaunchDaemon, тест `current_service_role`, кэш `access_path`) | T0 |
| `docs/archive/M3_CODE_REVIEW.md` §5 F9 (M2) | `install_server.ps1` снимает задачу автотранскрибации без замены | **вопрос заказчику** (T0.9) |
| M3 §5 (приёмка) | внешний HTTPS-обход (Cline/браузер через прокси) — на машине с доменом | чек-лист §5 |
| `PLAN_SERVER_MULTIUSER.md` §9 | «отправка во внешний API» (Э2 tail = W9/Э6) | **M5**, задел в §3.5 |

## 3. Технические решения (контракты)

### 3.1. Слоты чата и VRAM
- Слоты задаются `llm_server.parallel` (дефолт профиля `server` — **5**; `desktop` — как
  сейчас, `1`). Контекст слота — `llm_server.chat.ctx_per_slot` (для RAG — подобрать:
  16384…32768; KV считается `kv_cache_mib(meta, n_ctx, n_parallel, kv_bits)`).
- Перед стартом роли — расчёт `estimate_need_mib` + `check_fit(free, need, reserve)`:
  «модель + KV×parallel + compute-буфер + reserve» против свободной VRAM. **Не хватает —
  явная ошибка с числами** (МиБ нужно/свободно) и подсказкой «снизить `parallel`/`ctx_per_slot`»;
  молчаливая деградация запрещена (решение заказчика).
- В `hds check`/`/api/diagnostics` — фактическое число слотов и занятая/свободная VRAM.
- Значения по умолчанию и результаты замеров — в `config.example.yaml` и README
  (числа, а не «на глаз»).

### 3.2. Очередь и fair-share по пользователю
- Очередь живёт **в MCP-процессе** (`hds-mcp`), перед вызовом тяжёлого инструмента
  (`ask_my_files`), вместо нынешнего «сразу 429»:
  - ключ пользователя — из Bearer-токена (`AuthCtx.user`); без токена (desktop/stdio) —
    пользователь `local`;
  - политика: **round-robin между пользователями**, FIFO внутри пользователя; опция
    `queue.policy: rr | fifo`; персональный приоритет — опционально в `access.yaml`.
- Конфиг: `queue: { enabled, max_depth, wait_timeout_sec, policy }`.
  Дефолты: `server` — `enabled: true`, `max_depth: 20`, `wait_timeout_sec: 300`;
  `desktop` — `enabled: false` (поведение как сейчас).
- Ответы при переполнении/таймауте: `429` (очередь полна) / `503` (таймаут ожидания) с
  `Retry-After` и понятным текстом в `hint`; отмена клиентом освобождает место (проверять
  живость соединения / `gpu.abandoned_request_sec`).
- Слоты `max_inflight` (M3) остаются: они ограничивают **исполнение**, очередь — ожидание.
- Метрики (в `/api/diagnostics`, `hds check`, лог): глубина очереди, ожидание p50/p95,
  число отказов, «кто кого ждёт» (пер-пользователь).
- Ограничение (документируем): очередь — в MCP-процессе; `hds ui` (админский `ask`)
  лимитируется своими лимитами M3. Общая очередь на оба процесса — вне M4 (при
  необходимости — лимит на прокси/Э10).

### 3.3. Квоты и приоритеты
- Ключ лимитов и квот меняется с токена на **пользователя**: `user:<login>` (валидный
  токен) → `ip:<addr>` (иначе). Пер-токенные лимиты — опция `rate_limit.per_token: true`.
- Новые ключи: `rate_limit.max_inflight_per_user` (дефолт 2 на 5 пользователей),
  `rate_limit.requests_per_min_per_user` (дефолт — как `requests_per_min`).
- Индексация: пользовательские задачи всегда выше индексных (`gpu.policy: query_priority`
  + `pause_index_on_query` уже есть); добавить проверку, что тяжёлый RAG **не** ждёт
  индексного писателя БД (T1) и наоборот (индекс уступает).
- Отказы квот — те же `429` + `Retry-After` + `hint` («per-user concurrency limit»),
  отдельное событие аудита не вводим (аудит фиксирует `tool_call` со статусом).

### 3.4. БД под конкурентность
- При `connect` (все соединения): `PRAGMA journal_mode=WAL`, `PRAGMA busy_timeout=<ms>`
  (дефолт 5000), `PRAGMA synchronous=NORMAL` (WAL; обоснование — в комментарии + README).
- Читатели (MCP/UI/CLI/поиск) — **read-only** соединения; писатель — только конвейер
  индексации/watcher (`open_rw` vs `open_ro`).
- Ключи: `db: { busy_timeout_ms, journal_mode, read_only_conns }` (дефолты — серверные,
  desktop — прежнее поведение, WAL тоже допустим, но проверяем совместимость).
- Тест/стресс: 5 параллельных чтений + писатель → нет `SQLITE_BUSY`/«database is locked».
- Пометка для Э10: бэкап — только `VACUUM INTO`/`.backup` (WAL нельзя копировать файлом
  «на горячую»).

### 3.5. Задел под внешнюю чат-модель (не реализуем в M4)
```yaml
chat:
  provider: local          # local | remote  (реализация — M5/Э6)
  base_url: "https://api.example.com/v1"
  api_key: ""
  model: "gpt-4o-mini"
```
- Контракт фиксируем текстом (README §«Слоты и SLA» + этот раздел), чтобы не менять
  конфиг дважды; при `remote` (M5) `llm-host` не держит chat-роль в VRAM — это и есть
  «рычаг SLA» на слабом железе (W3, W9).

## 4. Треки

### T0. Хвосты ревью (`docs/archive/M3_CODE_REVIEW.md`) — 2–3 дн
- [ ] **T0.1 (F1):** `token_issue` в аудит при выдаче токена (login и любые будущие выдачи);
      либо явно вычеркнуть событие из плана и доков. Тест: логин → в JSONL есть `token_issue`.
- [ ] **T0.2 (F2):** `admin_op` пишется **после** маршрута с фактическим статусом; ограничить
      список аудируемых путей. Тест: POST на несуществующий `/api/*` → в аудите реальный `404`.
- [ ] **T0.3 (F3):** `ui_auth_gate` получает `method`/`path` (или аудит переносится в
      `route_with_access`) — события `unauthorized` в UI с реальным запросом. Тест.
- [ ] **T0.4 (F4):** `503`/`413` **доставляются**: перед закрытием дочитать/отбросить запрос
      (с потолком) или `shutdown(Write)` + вычитывание. Сокет-тесты: `max_conns: 1` → `503`+`Retry-After`;
      тело сверх лимита → `413` (оба сервера).
- [ ] **T0.5 (M3-F5 + M2-F5):** сокет-тесты T3/T4 (429/Retry-After/413/503/XFF/аудит) +
      PID-файлы: писать в `hds mcp-http run` (роль службы), удалять на выходе, при неудачном
      старте; хранить в PID-файле путь к exe/имя процесса и проверять личность перед `kill`.
- [ ] **T0.6 (F6/F7):** тяжесть запроса — по разобранному JSON-RPC (не подстрокой);
      `/health` исключить из rate-limit (или `probe` распознаёт `429` нашего приложения). Тесты.
- [ ] **T0.7 (F8):** пункт «периметр» в `hds check`/`/api/diagnostics`: host не loopback →
      предупреждение; `trusted_proxy: true` при не-loopback host → предупреждение о подделке IP;
      показывать фактическое состояние `rate_limit`/`audit`/`trusted_proxy`.
- [ ] **T0.8 (F9/F10 + хвосты M2-F6/F10):** `Host` — либо прочитать, либо поправить §3.1 плана M3
      (выбрать одно и зафиксировать); убрать `version` из публичного `/health` (или оставить
      только локально); `X-RateLimit-Remaining/Reset`; read-timeout в `read_request`; не эхоить
      путь в 404; асимметрия `tool_call` при `access.enabled: false`; дубль `system_state_dir`
      (сверка/тест); комментарий `profile:` в `config.example.yaml`; `StandardOutPath`/
      `StandardErrorPath` в macOS-плейсте; тест `current_service_role`; кэш пути `access.yaml`
      (M2-F10.4).
- [ ] **T0.9 (вопросы заказчику, не код):** (a) M2-F9 — нужна ли автотранскрибация в
      server-профиле (сейчас `install_server.ps1:69` снимает задачу и **не** заменяет службой);
      (b) M2-F7 — формат `hds login` без пароля в argv (`--password-stdin`/интерактивно):
      смена CLI-контракта.

### T1. БД под конкурентность — 1–1,5 дн
- [ ] `PRAGMA journal_mode=WAL` + `busy_timeout` + `synchronous` при `connect`; ключи `db.*`
      с серверными дефолтами и сохранением десктоп-поведения.
- [ ] Разделение соединений: `open_ro` (читатели: MCP/UI/CLI/поиск) и `open_rw` (писатель —
      конвейер индексации/watcher); инвариант закреплён тестом.
- [ ] Стресс-тест: 5 параллельных читателей + индексация → без `SQLITE_BUSY`/«database is locked»
      (проверять и в релизной сборке, по аналогии с `pipeline_incremental`).
- [ ] Пометка в README/Э10: бэкап только через `.backup`/`VACUUM INTO`.

### T2. Слоты чата и VRAM — 1–1,5 дн
- [ ] `llm_server.parallel` → серверный дефолт 5 (desktop — 1); подбор `ctx_per_slot` под RAG.
- [ ] Проверка fit на старте роли с **явной** ошибкой и числами (`estimate_need_mib`/`check_fit`);
      подсказка, как снизить `parallel`/`ctx_per_slot`.
- [ ] Замер VRAM и латентности при `parallel: 2 / 3 / 5` на 12 ГБ (NVML-сэмплер, как в W2) →
      числа в `config.example.yaml`/README; фиксация «что проходит, что нет».
- [ ] Отображение слотов/VRAM в `hds check`/`/api/diagnostics`.

### T3. Очередь и fair-share по пользователю — 2–3 дн
- [ ] Модуль очереди (в `hds-mcp` или `hds-core`, чтобы переиспользовать; чистая логика —
      тестируемая без сети): ключ пользователя, round-robin/FIFO, лимит глубины, таймаут.
- [ ] Интеграция в `serve_request` перед тяжёлым `ask_my_files`; `429`/`503` + `Retry-After`
      при переполнении/таймауте; освобождение слота при обрыве клиента.
- [ ] Конфиг `queue.*` (server — вкл., desktop — выкл.); журнал/аудит ожидания.
- [ ] Метрики очереди (глубина, ожидание p50/p95, отказы, пер-пользователь) в диагностике.
- [ ] Тесты: 5 «пользователей» (5 токенов) → замер распределения; один «жадный» пользователь
      не морит остальных (fair-share); переполнение/таймаут → корректные коды.

### T4. Квоты и приоритеты — 1–1,5 дн
- [ ] Ключ лимитов/квот = **пользователь** (`user:<login>`), иначе `ip:<addr>`; опция
      `rate_limit.per_token`.
- [ ] `rate_limit.max_inflight_per_user` (дефолт 2) и `requests_per_min_per_user`; проверка:
      3-й одновременный RAG одного пользователя → `429` с `hint` про пер-пользовательский предел.
- [ ] Индексация уступает запросам: проверка инварианта под нагрузкой (запрос не ждёт писателя
      БД; индекс встаёт на паузу) — совместно с T1/T3.
- [ ] Тесты: два токена одного пользователя делят одну квоту (регресс на дефект «квота
      удваивается», `docs/archive/M3_CODE_REVIEW.md` F10.3).

### T5. Нагрузочная приёмка 5 × `ask_my_files` — 1–2 дн
- [ ] Скрипт нагрузки (`tools/parity/load5.py` или расширение `measure_run.py`): 5 клиентов
      (5 токенов/пользователей) шлют `ask_my_files` одновременно; фиксирует латентность каждого
      (p50/p95), коды, глубину/ожидание очереди, VRAM/слоты.
- [ ] Прогон на реальном индексе и реальной карте (резидент снят/возвращён по `cline-rules/dev-machine.md`);
      отчёт `tools/parity/out/m4_load.json` + сводка **p95 ≤ 5 мин**.
- [ ] Прогон-регресс при `parallel: 2 / 3 / 5` и с индексацией параллельно (проверка «индекс уступает»).
- [ ] Чек-лист внешнего HTTPS (перенос из M3): `https://<домен>/mcp` из Cline (Authorization Bearer),
      `/ui` в браузере за прокси, XFF-IP в аудите, `429` от лимитов через прокси — на машине с
      доменом/сертификатом (в dev-песочнице подтверждаем только заголовки/порты).

### T6. Доклад — 0,5 дн
- [ ] `README.md` (§«Слоты и SLA», очередь/квоты, WAL), `README_SERVER_MULTIUSER.md`,
      `STATUS.md`, `PLAN_SERVER_MULTIUSER.md` §9 (статус M4), журнал исполнения в этом файле (§8a).
- [ ] Закрыть `docs/archive/M3_CODE_REVIEW.md` в части T0 (отметить закрытые находки), не удаляя историю.

## 5. Приёмка M4 (черновик)

- **SLA:** 5 одновременных `ask_my_files` (5 пользователей) → **p95 ≤ 5 мин**, без 5xx, без
  «database is locked», без «молчаливой» деградации; отчёт с числами.
- **Слоты/VRAM:** `llm_server.parallel` подобрано замером; при нехватке VRAM — **явная** ошибка
  с числами и подсказкой (проверено уменьшением свободной VRAM/увеличением `parallel`).
- **Fair-share:** «жадный» пользователь (несколько параллельных RAG) не блокирует остальных —
  проверено тестом/нагрузкой (ожидание пер-пользователь распределено).
- **Квоты:** превышение пер-пользовательского предела → `429`+`Retry-After`+`hint`;
  два токена одного пользователя **не** удваивают квоту.
- **Очередь:** переполнение → `429`, таймаут ожидания → `503`; клиент видит коды (а не обрыв —
  регресс-тест на F4); метрики очереди видны в диагностике.
- **БД:** WAL включён (видно в `PRAGMA journal_mode`), `busy_timeout` работает; читатели read-only,
  писатель один; стресс «5 чтений + индексация» без блокировок.
- **Обратная совместимость:** `profile: desktop` — поведение как в M3 (очередь/квоты выключены,
  лимиты/аудит выключены); `cargo test --workspace` зелёный; `fmt` и `clippy -D warnings` чисто.
- **T0 закрыт:** все пункты §4 T0 (кроме T0.9 — вопросы заказчику) выполнены и покрыты тестами;
  хвосты M2 (F5–F10) закрыты; хвост Э2 (внешняя модель) **явно** перенесён в M5 и записан в
  `STATUS.md`, чтобы не потерялся.

## 6. Порядок работ и коммиты

По зависимостям, один коммит на шаг (в T0 — по одному коммиту на находку/группу):

1. **T0** — `fix(audit): …`, `fix(ui): …`, `fix(http): …`, `fix(service): …`, `test(http): …`,
   `fix(check): …`, `chore(config): …`.
2. **T1** — `feat(db): WAL + busy_timeout + read-only connections`.
3. **T2** — `feat(llmhost): chat slots (parallel) + VRAM fit gate`.
4. **T3** — `feat(queue): per-user queue and fair-share for heavy RAG`.
5. **T4** — `feat(quotas): per-user inflight/rate limits`.
6. **T5** — `test(load): 5x ask_my_files acceptance (p95)`.
7. **T6** — `docs(server): concurrency and SLA (M4)`.

После каждого шага — `cargo test --workspace` + рантайм-проверка (правило этапа: сеть/лимиты/
конкуренция проверяются на живом сценарии, а не только юнитами).

## 7. Риски

| Риск | Митигация |
|---|---|
| `parallel: 5` не влезает в 12 ГБ (или p95 > 5 мин) | замеры T2 до включения дефолта; фолбэк — `parallel: 2–3` + очередь; если SLA недостижим локально — внешняя чат-модель (M5/Э6) как «рычаг», фиксируем это явно в STATUS |
| Рост очереди → «зависшие» запросы и таймауты MCP-клиента (300 с) | `wait_timeout_sec` < клиентского таймаута; при таймауте — `503`+`Retry-After`; метрика ожидания в диагностике |
| Fair-share нечестен из-за round-robin при разной длине RAG | политика `rr`+FIFO внутри; при необходимости — «бюджет времени» на пользователя; метрика p95 пер-пользователь |
| WAL ломает существующие сценарии (бэкап копированием, сетевые диски, старые БД) | включать WAL с проверкой `journal_mode` в тесте; бэкап — `.backup`/`VACUUM INTO`; откат ключом конфига |
| Read-only соединения ломают бэкфилл/CRUD `db.rs` | явное разделение `open_ro`/`open_rw` + тесты CRUD на rw-путь |
| Очередь только в MCP-процессе: UI-`ask` вне неё → несправедливость под нагрузкой | документируем; при необходимости — очередь в общем месте (файл/сокет) или лимит на прокси (Э10) |
| Тесты конкуренции нестабильны (тайминги, GPU) | помечать `#[ignore]`/скриптами, как `pipeline_parity`; приёмка — отдельным прогоном с отчётом |
| Замеры нагрузки требуют GPU → мешают резидент/чужие процессы | `cline-rules/dev-machine.md`: останавливать резидент, после — вернуть (`llm_host run`/задача Планировщика) |

## 8. Точки входа по файлам (шпаргалка)

- `crates/hds-core/src/{ratelimit.rs,db.rs,audit.rs,access.rs,config.rs}` — квоты, WAL/timeout,
  аудит (T0), ключ по пользователю, конфиг-ключи `db.*`/`queue.*`/`rate_limit.*`
- `crates/hds-mcp/src/{http.rs,server.rs,tools.rs,auth.rs}` — очередь, определение тяжёлого
  запроса (JSON-RPC), `/health` вне лимитов, коды 429/503/413
- `crates/hds-ui/src/lib.rs` — T0 (admin_op/unauthorized), лимиты по пользователю, диагностика
- `crates/hds-cli/src/cmd/{mcp_http.rs,ui.rs,service.rs}` — PID-файлы, службы (T0)
- `crates/hds-llama/src/{host.rs,config.rs,budget.rs,registry.rs}` — `parallel`, fit-gate, слоты
- `crates/hds-index/src/{diag.rs,pipeline.rs}` — диагностика очереди/слотов, писатель БД,
  приоритет индексации
- `crates/hds-search/src/rag.rs` — таймауты RAG, точка вызова чата (задел `provider: remote`)
- `installers/install_server.*`, `config.example.yaml` — новые ключи и серверные дефолты
- `tools/parity/` — скрипт нагрузки и отчёт (`out/m4_load.json`)
- `README.md`, `README_SERVER_MULTIUSER.md`, `STATUS.md`, `PLAN_SERVER_MULTIUSER.md`,
  `docs/archive/M3_CODE_REVIEW.md` (отметки T0)

## 8a. Журнал исполнения

_(заполняется по ходу этапа: шаг → коммит → что сделано/чем проверено рантаймом;
образец — `PLAN_M3_NETWORK_PERIMETER.md` §8a)_

| Шаг | Коммит | Что сделано / рантайм-проверки |
|---|---|---|
| T0 F1 | `258cb74` | `token_issue` в аудите при логине + поле `token` (префикс sha256, без самого токена) в `AuditEvent`; обновлены все конструкторы. Рантайм: живой логин → `data/logs/audit.jsonl` содержит `login_ok` + `token_issue` (отпечаток). Юнит: `hds-mcp/tests/audit.rs`. |
| T0 F2/F3 | `9d14980` | UI: `admin_op` пишется ПОСЛЕ маршрута с фактическим статусом (match обёрнут в замыкание, ранние `return` учтены); `unauthorized` — с реальными `method`/`path`. Рантайм: POST 404 → в логе `status: 404`; GET без токена → `method: GET, path: /api/status`. Тест `ui_auth.rs`. |
| T0 F4 | `f2cf449` | Дочитывание (`drain_body`, cap 8 МиБ) тела перед `413`, чтение запроса (таймаут 2 с) перед `503` в MCP и UI; `run_http_listener` в MCP для сокет-тестов. Сокет-тесты `http_socket.rs`/`ui_auth.rs` (двухфазная отправка — детектор RST; без дочитывания `413`-тест падает). |
| T0 F6/F7 | `1a6e80d` | «Тяжёлый» запрос определяется разбором JSON-RPC (`tools/call` + `name==ask_my_files`); `/health` исключён из rate-limit. Тесты: `heavy_request_is_jsonrpc_not_substring`, сокет-тест `health_is_exempt_from_rate_limit`. |
| T0 F5 (M2) | `f07fbea` | PID-файл `mcp-http`: `run` пишет (pid + имя образа), чистит на выходе; `stop`/`restart` убивают только СВОЙ процесс (проверка имени образа). Рантайм: `run`→stop убивает; чужой pid (powershell) НЕ убивается. Тест `mcp_http_pid.rs`. |
| T0 F8 | `d4af8b3` | Пункт «периметр» в `hds check`/`/api/diagnostics`: не-loopback host → предупреждение; `trusted_proxy` + не-loopback → «IP подделывается»; показ состояния host/trusted_proxy/rate_limit. Рантайм: `hds check` при `0.0.0.0`+`trusted_proxy: true` показывает оба предупреждения. Юнит `perimeter_check_statuses`. |
| T0 F10/F5 | `86df668` | `/health` без `version`; 404 без эха пути (MCP+UI); `429` c `X-RateLimit-Remaining/Reset`; `tool_call` аудитится и без `access.enabled`; read-timeout сокета `http.read_timeout_sec` (30 с) в обоих серверах. Сокет-тесты XFF (доверие) + заголовки лимитов. |
| T0 F6/F10 (M2) | `4ba31ec` | Хвосты M2: логи LaunchDaemon (`StandardOutPath/ErrorPath`), тест `role_from_args`, комментарий `profile:` в `config.example.yaml`, `access_path_from` (без повторной загрузки конфига), тест паритета `system_state_dir`. |
| T0 F9 | — | **Не реализовано:** `Host` не читается; по ревью правильнее поправить формулировку `PLAN_M3_NETWORK_PERIMETER.md` §3.1 (боевой план не переписываем — оставлено открытым). |
| T0.9 | — | **Вопросы заказчику (не код):** автотранскрибация в server-профиле (`install_server.ps1:69` снимает задачу без замены) и `hds login` без пароля в argv — см. `docs/archive/M3_CODE_REVIEW.md` §5 F7/F9. |
| T1 (премиса) | `df37fa8` | Тест-«замок»: `connect()` ставит `journal_mode=WAL` + `busy_timeout` (≥5000 мс). **Факт §1 плана («PRAGMA/busy_timeout не задаются нигде») неверен** — WAL/busy_timeout уже есть (порт Python). Значит T1 = read-only читатели + ключи `db.*` + стресс, а не «включить WAL». ⚠ read-only + WAL требует доступа к `-shm` (или `immutable=1`), и RO нельзя открывать через `connect()` (там DDL). |
| T1 | `0395ab7` | Ключи `db.{busy_timeout_ms,journal_mode,read_only_conns}` — дефолты по профилю (server: 5000/wal/true; desktop: 30000/false — прежнее поведение, `connect` сохранён как обёртка `open_rw` с дефолтами). Разделение соединений: `open_rw` (единственный писатель — конвейер индексации/watcher; DDL+WAL+synchronous+foreign_keys+busy_timeout из конфига) и `open_ro` (читатели MCP/UI/CLI-поиск/ask/status — read-only, без DDL; отсутствующая база → явная ошибка; грабля `-shm` задокументирована в коде). `hds check` показывает фактические PRAGMA. Стресс «5 читателей + писатель» без `SQLITE_BUSY`/«database is locked» — `hds-core/tests/db_concurrency.rs` (debug **и** release), RO-отказ записи, тест ключей/дефолтов. Рантайм: живой писатель (`hds index` в песочнице HDS_ROOT) + параллельные `hds status`/`hds search` — 0 «locked»; `hds check`: server → WAL/5000 мс, desktop → WAL/30000 мс. README: бэкап только `VACUUM INTO`/`.backup` (пометка Э10). |
| T2 | `c07a367` | Слоты чата и VRAM. **Два корневых дефекта, найденных замером:** (1) `n_parallel` вообще не выставлялся в `InstanceSpec` — до движка доходила единица, и 5 одновременных запросов шли строго по очереди (а наш `/props` показывал 5 — своё значение); (2) шлюз движка (`Gate`, `Mutex`) держался **всю генерацию** — даже с 5 слотами вызовы сериализовались бы. Правки: `registry::plan_role` передаёт слоты (у чата — `llm_server.parallel`, у индексных ролей явная 1: у них делится контекст слота, а батч эмбеддингов один); `Gate` → `RwLock` + разделяемый режим (`with_shared`/`try_with_shared`) для chat/embeddings/rerank, эксклюзив — для управления кластером; `Busy::holders` (страж брошенных запросов и heartbeat продолжают узнавать метку `engine`); быстрый путь запроса: роль загружена → сразу разделяемая генерация (пауза индексации — через lease, без обращения к кластеру); дефолт `llm_server.parallel` по профилю (server 5 / desktop 1) в `hds-llama::config` + хелперы `hds_core::config::{llm_parallel,llm_parallel_default}`; **fit-гейт** на старте (KV от контекста **слота** — прежняя формула завышала оценку в `parallel` раз; + compute-буфер): чат не влез — явная ошибка «нужно/свободно/резерв» + подсказка, индексные роли — громкое предупреждение; `hds check`: фактические слоты из `/props` рядом с настроенным `parallel` (расхождение → warn). Тесты: `gate` (параллельность 3×300 мс < 800 мс, эксклюзив видит разделяемых как `Busy` и наоборот, poison), `budget::kv_is_linear_in_total_tokens`, `config::parallel_defaults_by_profile`, `hds-core` дефолты; `cargo test --workspace` зелёный, clippy `-D warnings`/fmt чисты. **Замеры (рантайм, RTX 3060, 5 одновременных чат-запросов по 300 токенов, KV q8_0):** 2 слота × 32768 → VRAM 8129 МиБ, wall 33,7 с; 3 × 32768 → 8723 МиБ, 27,1 с; 5 × 16384 → 8553 МиБ, **21,3 с, все пять параллельно** (до правок те же 5 запросов — 43,4 с последовательно по 8,4 с); 5 × 32768 → **отказ гейта** (нужно 10668 + резерв 1024, свободно 11385 — не хватает 307 МиБ); 5 × 65536 (боевой контекст) → отказ (13388 + 1024 > 11385). Отчёты — `tools/parity/out/m4_slots_*.json` (гитигнор), числа — README (§«Слоты и SLA») и `config.example.yaml`. Рантайм-проверки: `hds check` в песочнице `HDS_ROOT`/`HDS_CONFIG` — пункт `chat` = «отвечает ('?'), слотов 5»; старт с невлезающим `parallel` — падение с числами и кодом 1. |
| T3 | `dd2e9af` | Очередь тяжёлых RAG и fair-share по пользователю. `hds-core::queue` (чистая логика + тесты): конфиг `queue.{enabled,max_depth,wait_timeout_sec,policy}` с дефолтами по профилю (server — вкл 20/240/`rr`, desktop — выкл = поведение M3; лимит исполнения берётся из `rate_limit.max_inflight` — единый источник дефолта), round-robin между пользователями + FIFO внутри (`QueuePolicy::{RoundRobin,Fifo}`, rotate курсора — жадный не забирает слоты подряд, пока ждут другие), `HeavyQueue::{acquire,stats,snapshot_json}`, RAII-`QueueTicket`, причины отказа `Full`/`Timeout`/`Aborted`, метрики (глубина, исполняется, ожидание p50/p95 — включая таймауты, отказы/таймауты/обрывы, пер-пользовательская картина), атомарный снапшот `<state_dir>/data/mcp-queue.json` (`spawn_snapshot_writer`, 2 с) + `SNAPSHOT_STALE_SEC`. Интеграция в `hds-mcp::http::serve_request`: тяжёлый `ask_my_files` **ждёт** слот (ключ из Bearer: `user:<login>` → `ip:<addr>` → `local`), `429`+`Retry-After`+`X-Queue-Depth` (глубина полна) / `503`+`Retry-After` (таймаут), обрыв клиента в ожидании освобождает место (`client_alive`: `peek` со срезом 150 мс, read-timeout восстанавливается), аудит `queue_wait` (ms = ожидание, фактический статус), `queue.enabled: false` (desktop) — прежний путь M3 (`max_inflight` → мгновенный 429). Диагностика: `hds-index::diag::check_queue`/`queue_check` — пункт `queue` показывает настройку и числа снапшота, warn при отсутствии/устаревании (>10 с) и при `wait_timeout_sec` ≥ таймаута клиента (300 с); автоматически попадает в `/api/diagnostics`. `config.example.yaml` — блок `queue:` с комментариями. Тесты: 9 юнит-тестов `hds-core::queue` (дефолты/мусорные значения, быстрый путь, `Full`/`Timeout`/`Aborted`, потоковый `rr` fair-share `[a,a,b,a]` против `fifo` `[a,a,a,b]`, поля снапшота, файловый roundtrip), сокет-тесты `crates/hds-mcp/tests/queue_socket.rs` (держатель слота — реальный `ask_my_files` на блокировке БД в песочнице: `503`+`Retry-After`+`X-Queue-Depth: 1` и `429` доходят до клиента, снапшот с `executing/ depth/ p50`, desktop-конфиг — мгновенный `429` без очереди), юнит `diag::tests::queue_check_statuses`. **Рантайм (живой прогон, реальный `index.db` read-only + резидент):** `tools/parity/out/m4_t3_live.ps1` — `execute>=1` виден в снапшоте, `REQ2 → 503 Retry-After=3 X-Queue-Depth=1`, `REQ3 → 429 Retry-After=5 X-Queue-Depth=1`, снапшот: `granted 1, rejected_full 1, timeouts 1, wait_p50/p95 3155 мс, per_user [{local: executing 1, waiting 1}]`, `hds check` при живой очереди — ok с числами и «кто ждёт», после остановки MCP — warn «статус устарел (124 с назад)»; грабля пробы — `HDS_ROOT` переопределяет `project_root()` (воркер не находится), для живой проверки нужен только `HDS_CONFIG`. `cargo test --workspace` зелёный, clippy `-D warnings`/`fmt` чисты. |
| T4 | `dd093fc` (+`9f1de05` docs) | Квоты и приоритеты по пользователю. **Ключ лимитов/квот сменился с токена на ПОЛЬЗОВАТЕЛЯ** (`user:<login>` по валидному Bearer, иначе `ip:<addr>`; новый `hds-mcp::http::limit_key`, `user_key` сделан `pub`) — «два токена одного пользователя» больше не удваивают квоту (регресс M3 F10.3); `rate_limit.per_token: true` возвращает пер-токенный ключ, но частота всё равно ограничивается агрегатом `requests_per_min_per_user`. Новые ключи `rate_limit.{max_inflight_per_user (дефолт 2), requests_per_min_per_user (дефолт = rpm), per_token}` + хелпер `Limiter::user_inflight_limit() = min(max_inflight_per_user, max_inflight)`. Пер-пользовательский предел исполнения: в очереди (`queue::can_admit`-ветка `acquire`) — новый `QueueReject::PerUser{limit}` → немедленный `429` + hint про `rate_limit.max_inflight_per_user` (учитывается, только если строже глобального `max_inflight`; уже стоящий в очереди запрос не перепроверяется); без очереди (desktop / `queue.enabled:false`) — `Limiter::{user_inflight_acquire,user_inflight_release}` + `too_many_user`. Метрики: `rejected_user` и `max_inflight_per_user` в снапшоте очереди; `hds check`/`/api/diagnostics` (пункт `queue`) показывают пер-пользовательский предел и отказы. `config.example.yaml` — ключи и пояснения. Тесты: `hds-core::ratelimit` (дефолты/мусор/`per_token`, общий bucket пользователя, пер-пользовательский параллелизм), `hds-core::queue::per_user_limit_rejects_immediately` (снапшот + `rejected_user`), сокет-тесты `crates/hds-mcp/tests/quota_socket.rs` (пер-пользовательский `429`+hint доходит до клиента на реальном сервере; **два токена одного пользователя делят квоту** — F10.3), `queue_socket.rs` обновлён под новый hint. Рантайм: сокет-тесты = живой HTTP-сервер + реальная очередь/лимитер (без GPU). |
| T5 | `1e4d5c5` | Нагрузочная приёмка. Harness `tools/parity/load5.py` (без сторонних зависимостей): собирает изолированный корпус (120 текстов)→песочный индекс (`hds index`, корень — junction-root `.venv`/`sidecar`/`hds`, боевая `index.pause` не трогается; **грабля**: `project_root()/index.pause` читается индексатором, поэтому песочнице нужен свой корень), поднимает песочный `llm_host` (заданные `parallel`/`ctx_per_slot`) и `hds mcp-http` (server-профиль, `access.enabled: true`, queue on) с 5 токенами/пользователями, шлёт **5 одновременных РЕАЛЬНЫХ `ask_my_files`** через `/mcp`, пишет латентности/коды/снапшот очереди/VRAM в `tools/parity/out/m4_load_<tag>.json`; флаги `--index-during` (`hds index --full` параллельно) и `--no-rerank`; убирает за собой системный state-каталог. **Прогоны (RTX 3060, 5 клиентов, реальный RAG, KV q8_0):** `parallel 5 / ctx 16384` → все `200`: p50 25,7 с, **p95 49,6 с**, wall 49,6 с, VRAM 8916→9669 МиБ (SLA ≤5 мин — **выполнен**); `parallel 2` → p50 42,3 / p95 58,1 с; `parallel 3` → p50 30,8 / p95 48,9 с (в обоих очередь реально ждёт: `executing`≤2/3, 3 запроса ждут, отказов/таймаутов 0); **индексация параллельно** → все `200`, но p95 315,1 с (**за порогом**), при этом индексатор реально уступает (одиночный проход 25 с → 333 с) и «database is locked» нет; `--no-rerank` → p95 315,2 с (**реранкер не причина**). Остаточный риск (см. §7/STATUS): при 5 занятых слотах чата + боевом наборе сервисов наблюдается **одиночный выброс ~305–315 с** на одном из запросов (загрузка/перепланирование on-demand роли `embedding`), тогда как 4 других отвечают за ~27 с; на пустой/меньшей нагрузке — p95 49–58 с. Чек-лист внешнего HTTPS (домен/сертификат) — на машине с прокси, вне dev-стенда. |
| T5 (стенд) | `1e4d5c5` | Отчёты прогонов: `tools/parity/out/m4_load_{p5_16384,p2_16384,p3_16384,p5_idx,p5_final,p5_norerank}.json` (гитигнор). |
| T6 | `— (этот коммит)` | Доклад: `README.md` §«Слоты и SLA» (квоты по пользователю, итоги WAL/нагрузки), `README_SERVER_MULTIUSER.md` §8 «Портрет отказов» (новые коды/hint) и §11 (квоты, T5-числа), `STATUS.md` (M4 целиком), `PLAN_SERVER_MULTIUSER.md` §9 (статус M4), журнал §8a; закрытие `docs/archive/M3_CODE_REVIEW.md` в части T0 (отметки «закрыто», история сохранена). |


## 9. Ссылки

- `PLAN_SERVER_MULTIUSER.md` — §2 **W3** (конкурентность/планирование/квоты), §5 **Э4**, §9.
- `docs/archive/M3_CODE_REVIEW.md` — находки M3 (F1–F10) и **незакрытые хвосты M2 (F5–F10)** — источник трека T0.
- `PLAN_M3_NETWORK_PERIMETER.md` — предыдущий этап (периметр), образец структуры и журнала.
- `PLAN_M2_SERVER_PROFILE.md` — профиль/службы; `PLAN_M1_ACCESS_PROJECTS.md` — токены/проекты.
- `README_SERVER_MULTIUSER.md` — сценарии доступа (куда добавить раздел о SLA/очереди).
- `tools/parity/` — спайки/замеры и место для нагрузочного отчёта M4.
- `docs/archive/M4_HANDOFF_PROMPT.md` — промт для нового чата.





