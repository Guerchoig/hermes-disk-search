//! Область инструментов маршрута MCP (TR-4.4).
//!
//! Вынесено из [`crate::server`] отдельным модулем: `schema` фильтрует инструменты
//! по `Scope`, а `server` вызывает `schema` — общий тип не должен принадлежать ни
//! одной из сторон, иначе модули ссылаются друг на друга.

/// Область инструментов маршрута (TR-4.4).
///
/// Обычный `/mcp` — [`Scope::global`]: все инструменты как раньше. Маршрут
/// агента `/mcp/agent/<P>` — [`Scope::agent`]: только поиск фрагментов и статус
/// индекса **своего** проекта, без `ask_my_files` и управления индексацией.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    /// Проект анонимной зоны (`P0001`); `None` — обычный маршрут.
    pub agent_project: Option<String>,
}

impl Scope {
    /// Обычный маршрут (desktop/stdio/`/mcp`).
    pub fn global() -> Scope {
        Scope::default()
    }

    /// Маршрут агента проекта `P` (TR-4.3).
    pub fn agent(project: &str) -> Scope {
        Scope {
            agent_project: Some(project.to_string()),
        }
    }

    /// Это маршрут агента?
    pub fn is_agent(&self) -> bool {
        self.agent_project.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::Scope;

    #[test]
    fn global_scope_is_not_agent() {
        let scope = Scope::global();
        assert!(!scope.is_agent());
        assert_eq!(scope.agent_project, None);
    }

    #[test]
    fn agent_scope_carries_project() {
        let scope = Scope::agent("P0001");
        assert!(scope.is_agent());
        assert_eq!(scope.agent_project.as_deref(), Some("P0001"));
    }
}
