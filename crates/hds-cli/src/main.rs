//! `hds` — бинарь CLI ядра (задача B7). Свой разбор argv (`clap` недоступен offline).
//!
//! Подкоманды: `index`, `status`, `check`, `reindex`, `reindex-fts`, `forget`,
//! `stop`, `clip-index`, `db-move`, `watch` (нужен `db-move` для перезапуска).

use std::process::exit;

use hds_cli::cmd;

/// Текст помощи; строка `hds anon` присутствует только в сборках с фичей
/// `anonymize` (B-5): в урезанной серверной сборке команды нет — нет и строки.
fn usage() -> String {
    let text = usage_text();
    if cfg!(feature = "anonymize") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with("anon ") {
            continue;
        }
        out.push_str(line);
    }
    out
}

/// Полный текст помощи (со строкой `hds anon`).
fn usage_text() -> String {
    "использование: hds <команда> [аргументы]\n\
     \x20 index        [--roots a;b] [--kinds t,p] [--full] [--rechunk] [--limit N]\n\
     \x20              [--no-prune] [--confirm-delete] [--progress-sec N] [--quiet]\n\
     \x20 status       [--json]\n\
     \x20 search       <запрос> [--kinds t,p] [--limit N] [--json]\n\
     \x20 ask          <вопрос> [--limit N] [--json]\n\
     \x20 check\n\
     \x20 reindex      <path> [--no-force]\n\
     \x20 reindex-fts  [--progress-sec N]\n\
     \x20 forget       <path>\n\
     \x20 stop\n\
     \x20 clip-index\n\
     \x20 transcribe-check [--file <медиа>] [--json]  (alias: whisper-check)\n\
     \x20 db-move      --to <path> [--force]\n\
     \x20 watch        [--roots a;b]\n\
     \x20 transcribe-watch            (демон автотранскрибации: inbox_dir → out_dir)\n\
     \x20 transcribe-once <медиафайл>  (один файл «здесь и сейчас», без очереди)\n\
     \x20 transcribe-stop              (мягкая остановка демона автотранскрибации)\n\
     \x20 mcp          [--http --host H --port N --path /mcp] (stdio или streamable-http)\n\
     \x20 mcp-http     check|start|stop|status|restart|run [--host --port --path]\n\
     \x20 cline-sync   [--json] [--dry-run] [--server-url URL --token T [--mcp-path /mcp]]\n\
     \x20              (настройки Cline: локально из config.yaml или на внешний сервер с Bearer)\n\
     \x20 ui           [--host H] [--port N] (веб-интерфейс; по умолчанию 127.0.0.1:8765)
     \x20 anon         anonymize|values|deanon|deanon-values|inspect|warmup|check\n     \x20 agent        init|token|project|run (анонимная зона: сброс индекса, токен,\n\
     \x20              реестр проектов и один ход агента — A3.3)\n     \x20 user         add|list|del|passwd|grant|revoke (M1: доступ — data/access.yaml)
     \x20 token        list|new|revoke [--user U | --sha <префикс хэша>] [--ttl-days N]
     \x20 login        --login L --password P [--url http://host:port] (токен на stdout)\n\
      \x20 service      run|install|uninstall|start|stop|status|root [role] (M2 T4; роли\n\
      \x20              watch|mcp-http|ui|llm-host|transcribe; Windows — SCM, macOS — LaunchDaemon)\n\
      \x20 config init  [--profile server] [--roots a;b] [--exclude-paths p1;p2]\n\
      \x20              [--parallel N] [--gpu-device N | --gpu-preset NAME]\n\
      \x20              [--mcp-host H --mcp-port N] [--ui-host H --ui-port N]\n\
      \x20              [--access-enabled true|false] [--enable-transcribe]\n\
      \x20              [--media-inbox DIR --media-out DIR --source-disposal delete|keep|move]\n\
      \x20              [--path config.yaml] [--template FILE] [--force] [--print] [--merge-defaults]\n\
      \x20              (рендер config.example.yaml по профилю; вызывают установщики)"
        .to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    exit(run(&args));
}

/// Диспетчер подкоманд (код возврата — как у Python-версии).
fn run(args: &[String]) -> i32 {
    let (cmd_name, rest) = match args.split_first() {
        Some((c, r)) => (c.as_str(), r),
        None => {
            eprintln!("{}", usage());
            return 2;
        }
    };
    match cmd_name {
        "index" => cmd::index::cmd_index(cmd::index::IndexOpts {
            roots: flag_val(rest, "--roots"),
            kinds: flag_val(rest, "--kinds"),
            full: has(rest, "--full"),
            rechunk: has(rest, "--rechunk"),
            limit: flag_u64(rest, "--limit").map(|v| v as usize),
            no_prune: has(rest, "--no-prune"),
            confirm_delete: has(rest, "--confirm-delete"),
            progress_sec: flag_u64(rest, "--progress-sec").unwrap_or(3),
            quiet: has(rest, "--quiet"),
        }),
        "status" => cmd::status::cmd_status(has(rest, "--json")),
        "search" => match rest.first() {
            Some(q) if !q.starts_with("--") => cmd::search::cmd_search(
                q.clone(),
                flag_val(rest, "--kinds"),
                flag_u64(rest, "--limit").map(|v| v as usize).unwrap_or(8),
                has(rest, "--json"),
            ),
            _ => {
                eprintln!("search: нужен текст запроса");
                2
            }
        },
        "check" => cmd::check::cmd_check(has(rest, "--json")),
        "ask" => match rest.first() {
            Some(q) if !q.starts_with("--") => cmd::ask::cmd_ask(
                q.clone(),
                flag_u64(rest, "--limit").map(|v| v as usize).unwrap_or(8),
                has(rest, "--json"),
            ),
            _ => {
                eprintln!("ask: нужен текст вопроса");
                2
            }
        },
        "reindex" => match rest.first() {
            Some(p) => cmd::reindex::cmd_reindex(p, has(rest, "--no-force")),
            None => {
                eprintln!("reindex: нужен путь к файлу/папке");
                2
            }
        },
        "reindex-fts" => {
            cmd::reindex_fts::cmd_reindex_fts(flag_u64(rest, "--progress-sec").unwrap_or(3))
        }
        "forget" => match rest.first() {
            Some(p) => cmd::forget::cmd_forget(p),
            None => {
                eprintln!("forget: нужен путь к файлу");
                2
            }
        },
        "stop" => cmd::stop::cmd_stop(),
        "clip-index" => cmd::clip_index::cmd_clip_index(),
        "transcribe-check" | "whisper-check" => cmd::transcribe_check::cmd_transcribe_check(
            flag_val(rest, "--file"),
            has(rest, "--json"),
        ),
        "db-move" => match flag_val(rest, "--to") {
            Some(to) => cmd::db_move::cmd_db_move(&to, has(rest, "--force")),
            None => {
                eprintln!("db-move: нужен --to <новый путь к index.db>");
                2
            }
        },
        "watch" => cmd::watch::cmd_watch(flag_val(rest, "--roots")),
        "transcribe-watch" => cmd::transcribe::cmd_transcribe_watch_cli(rest),
        "transcribe-once" => match rest.first() {
            Some(p) if !p.starts_with("--") => cmd::transcribe::cmd_transcribe_once(p),
            _ => {
                eprintln!("transcribe-once: нужен путь к медиафайлу");
                2
            }
        },
        "transcribe-stop" => cmd::transcribe::cmd_transcribe_stop(),
        "mcp" => cmd::mcp::cmd_mcp(
            has(rest, "--http"),
            flag_val(rest, "--host"),
            flag_u64(rest, "--port").map(|v| v as u16),
            flag_val(rest, "--path"),
        ),
        "cline-sync" => cmd::cline_sync::cmd_cline_sync(
            has(rest, "--json"),
            has(rest, "--dry-run"),
            flag_val(rest, "--server-url"),
            flag_val(rest, "--token"),
            flag_val(rest, "--mcp-path"),
        ),
        "user" => match rest.first() {
            Some(s) if !s.starts_with("--") => cmd::auth::cmd_user(s, &rest[1..], None),
            _ => {
                eprintln!("user: нужна подкоманда (add|list|del|passwd|grant|revoke)");
                2
            }
        },
        "token" => match rest.first() {
            Some(s) if !s.starts_with("--") => cmd::auth::cmd_token(s, &rest[1..], None),
            _ => {
                eprintln!("token: нужна подкоманда (list|new|revoke)");
                2
            }
        },
        "login" => cmd::auth::cmd_login(rest),
        "service" => match rest.first() {
            Some(s) if !s.starts_with("--") => cmd::service::cmd_service(s, &rest[1..]),
            _ => {
                eprintln!(
                    "service: нужна подкоманда (run|install|uninstall|start|stop|status|root)"
                );
                2
            }
        },
        "ui" => cmd::ui::cmd_ui(
            flag_val(rest, "--host"),
            flag_u64(rest, "--port").map(|v| v as u16),
        ),
        // `config init` — единственный генератор config.yaml (desktop и server):
        // рендер единого шаблона `config.example.yaml` по профилю + проверка YAML
        // + merge дефолтов. Вызывается установщиками, YAML руками они не строят.
        "config" => match rest.first() {
            Some(s) if !s.starts_with("--") => cmd::config::cmd_config(
                s,
                cmd::config::InitOpts {
                    profile: flag_val(rest, "--profile"),
                    template: flag_val(rest, "--template"),
                    roots: flag_val(rest, "--roots"),
                    exclude_paths: flag_val(rest, "--exclude-paths"),
                    parallel: flag_i64(rest, "--parallel"),
                    gpu_device: flag_val(rest, "--gpu-device"),
                    gpu_preset: flag_val(rest, "--gpu-preset"),
                    mcp_host: flag_val(rest, "--mcp-host"),
                    mcp_port: flag_u64(rest, "--mcp-port").map(|v| v as u16),
                    ui_host: flag_val(rest, "--ui-host"),
                    ui_port: flag_u64(rest, "--ui-port").map(|v| v as u16),
                    access_enabled: flag_bool(rest, "--access-enabled"),
                    enable_transcribe: has(rest, "--enable-transcribe"),
                    media_inbox: flag_val(rest, "--media-inbox"),
                    media_out: flag_val(rest, "--media-out"),
                    source_disposal: flag_val(rest, "--source-disposal"),
                    path: flag_val(rest, "--path"),
                    force: has(rest, "--force"),
                    print: has(rest, "--print"),
                    merge_defaults: has(rest, "--merge-defaults"),
                },
            ),
            _ => {
                eprintln!("config: нужна подкоманда (init)");
                2
            }
        },
        "mcp-http" => match rest.first() {
            Some(s) if !s.starts_with("--") => cmd::mcp_http::cmd_mcp_http(
                s,
                flag_val(rest, "--host"),
                flag_u64(rest, "--port").map(|v| v as u16),
                flag_val(rest, "--path"),
            ),
            _ => {
                eprintln!("mcp-http: нужна подкоманда (check|start|stop|status|restart|run)");
                2
            }
        },
        #[cfg(feature = "anonymize")]
        "anon" => cmd::anonymize::cmd_anon(rest),
        // B-5: урезанная сборка (без фичи `anonymize`) команды не содержит —
        // сообщаем это явно, а не «неизвестная подкоманда».
        #[cfg(not(feature = "anonymize"))]
        "anon" => {
            eprintln!("anon: команда недоступна в этой сборке (нет фичи `anonymize`)");
            2
        }
        "agent" => cmd::agent::cmd_agent(rest),
        "--help" | "-h" | "help" => {
            println!("{}", usage());
            0
        }
        other => {
            eprintln!("неизвестная подкоманда '{other}'");
            eprintln!("{}", usage());
            2
        }
    }
}

/// Есть ли флаг `name` среди аргументов.
fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Значение флага `--name value` или `--name=value`.
fn flag_val(args: &[String], name: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(name) {
            if let Some(v) = rest.strip_prefix('=') {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Числовое значение флага.
fn flag_u64(args: &[String], name: &str) -> Option<u64> {
    flag_val(args, name).and_then(|v| v.trim().parse().ok())
}

/// Знаковое числовое значение флага (`--parallel 0` — «не задано»).
fn flag_i64(args: &[String], name: &str) -> Option<i64> {
    flag_val(args, name).and_then(|v| v.trim().parse().ok())
}

/// Булево значение флага: `true|false|1|0|yes|no` (`None` — флага нет/не разобрать).
fn flag_bool(args: &[String], name: &str) -> Option<bool> {
    let v = flag_val(args, name)?;
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod usage_tests {
    use super::usage;

    /// `hds anon` — только в сборках с фичей `anonymize` (B-5): в штатной поставке
    /// (`server,anonymize`) и в desktop-сборке строка помощи на месте.
    #[cfg(feature = "anonymize")]
    #[test]
    fn usage_lists_anon_with_feature() {
        let text = usage();
        assert!(
            text.lines().any(|l| l.trim_start().starts_with("anon ")),
            "сборка с анонимизацией: строка `anon` обязана быть в помощи"
        );
    }

    /// Урезанная серверная сборка (`--no-default-features --features server`)
    /// команды не содержит — строки помощи тоже нет.
    #[cfg(not(feature = "anonymize"))]
    #[test]
    fn usage_has_no_anon_without_feature() {
        let text = usage();
        assert!(
            !text.lines().any(|l| l.trim_start().starts_with("anon ")),
            "урезанная сборка: строки `anon` быть не должно"
        );
    }

    /// Гейт `anon` не должен задевать остальные команды.
    #[test]
    fn usage_lists_core_commands() {
        let text = usage();
        for cmd in [
            "index",
            "search",
            "ask",
            "check",
            "service",
            "agent",
            "config init",
        ] {
            assert!(text.contains(cmd), "нет команды `{cmd}` в помощи");
        }
    }
}
