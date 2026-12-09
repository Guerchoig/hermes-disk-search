# Архив служебных документов

Сюда перенесены handoff-промты, code-review и журналы этапов (шаг **V2-37**,
[`ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md`](../../ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_G.md), база `b8ee0896`).
Корень репозитория держим под рабочие документы: карту проекта, статус, планы и релиз-ноты.

**Правило:** файлы архива фиксируют состояние на дату и **не переписываются**. Имена при переносе не
менялись, поэтому старая ссылка из `STATUS.md`, `RELEASE_NOTES_*` или `PLAN_M*.md` ищется здесь по тому же
имени: `Get-ChildItem docs\archive -Filter 'AGENT_*'`.

| Префикс | Что внутри | Файлов |
|---|---|---:|
| `AGENT_*` | фазы A0…A6 «ИИ-агент в анонимной зоне»: промты, ревью, журналы, отчёты | 30 |
| `M[1-9]_*` | этапы M1…M9 серверной части: `*_HANDOFF_PROMPT.md`, `*_CODE_REVIEW.md` | 26 |
| `ARCHITECTURE_REFACTOR_{HANDOFF,STEPS,PLAN_STEPS}_*` | журналы первого прохода архитектурного рефакторинга (шаги 1–17) | 16 |
| `PYTHON_SIDECAR_TRANSCRIBE_*` | этапы P1…P6 Python-сайдкара расшифровки | 7 |
| `DIARIZATION_NEMOTRON_*` | разделение по говорящим (Nemotron-3): план-фиксы, ревью, W3/W4 | 5 |
| `TRANSCRIBE_SERVICE_HANDOFF_PROMPT*` | служба расшифровки: передача работы | 2 |
| `PHASE_{A,C}_HANDOFF_PROMPT.md` | промты фаз A и C текущего прохода | 2 |
| `ANONYMIZER_SIDECAR_HANDOFF_PROMPT.md`, `DOCS_UNIFIED_README_HANDOFF_PROMPT.md` | передача по анонимайзеру и по объединению документации | 2 |
| `Анализ_рефакторинга_анонимизации.md` | разбор анонимизации (кириллическое имя сохранено) | 1 |

**Что осталось в корне** (по решению V2-37): `README*.md`, `PROJECT_MAP.md`, `STATUS.md`, `RELEASING.md`,
`NOTICE.md`, `MIGRATION_PLAN_RUST.md`, `RELEASE_NOTES_*`, `PLAN_*.md`,
`ARCHITECTURE_REFACTOR_{PLAN,PLAN_V2,BACKLOG,DEFECTS}.md` и планы фаз `ARCHITECTURE_REFACTOR_PLAN_V2_PHASE_*`.

**Известный долг.** В замороженных документах (`STATUS.md`, `RELEASE_NOTES_0.25.0/0.26.0/0.27.0.md`,
`PLAN_M1…M9`, `PLAN_SERVER_MULTIUSER.md`, `PLAN_DIARIZATION_NEMOTRON*.md`, `PLAN_TRANSCRIBE_SERVICE.md`)
остались ссылки на прежние пути — они не правятся по правилу «не переписываем»; искать файлы в этом
каталоге. То же в 18 комментариях кода (`//!`/`///`, `Cargo.toml`, `.ps1`), где документы названы по имени
без пути: `git grep -n 'AGENT_A4_STAGES.md' -- crates`. Функциональных ссылок на архивированные файлы нет
(`include_str!`/`env!` на `*.md` отсутствуют). Записи в бэклоге — **B-15** (ссылки) и **B-16** (комментарии).
