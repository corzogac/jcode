//! Carry the active agentic mode's prompt text to the server for this session.
//!
//! `--mode <name>` and `/mode <name>` set `JCODE_MODE_SYSTEM_PROMPT_APPEND` in the
//! client process. A headless `jcode run` builds its prompt in that same process,
//! but interactive sessions build theirs on the shared server, which never sees
//! the client's environment. So the client sends the text as the session-local
//! `system_prompt_append` (the same channel Jarvis uses). It is not persisted and
//! is re-sent after a reconnect, resume or clear.

use crate::protocol::SessionToolConfig;

/// The mode prompt as the server should append it, or `None` when no mode text is set.
pub(crate) fn mode_prompt_append() -> Option<String> {
    let text = jcode_env::var("JCODE_MODE_SYSTEM_PROMPT_APPEND").ok()?;
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let name = jcode_env::var("JCODE_AGENT_MODE")
        .ok()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "custom".to_string());
    Some(format!("# Agentic Mode ({name})\n\n{text}"))
}

/// Whether this client needs a session-local tool/prompt configuration on the server.
pub(crate) fn session_config_wanted() -> bool {
    crate::tui::jarvis::enabled() || mode_prompt_append().is_some()
}

/// Add the mode prompt to a session configuration, once.
pub(crate) fn with_mode_prompt(config: SessionToolConfig) -> SessionToolConfig {
    match mode_prompt_append() {
        Some(mode) => merge(config, &mode),
        None => config,
    }
}

fn merge(mut config: SessionToolConfig, mode: &str) -> SessionToolConfig {
    config.system_prompt_append = Some(match config.system_prompt_append.take() {
        Some(existing) if existing.contains(mode) => existing,
        // The mode text goes first so per-feature additions (Jarvis) follow it.
        Some(existing) => format!("{mode}\n\n{existing}"),
        None => mode.to_owned(),
    });
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_sets_prepends_and_does_not_duplicate() {
        let cfg = merge(SessionToolConfig::default(), "# Agentic Mode (x)\n\nscope");
        assert_eq!(
            cfg.system_prompt_append.as_deref(),
            Some("# Agentic Mode (x)\n\nscope")
        );

        let cfg = SessionToolConfig {
            system_prompt_append: Some("## Jarvis".into()),
            ..Default::default()
        };
        let cfg = merge(cfg, "# Agentic Mode (x)\n\nscope");
        assert_eq!(
            cfg.system_prompt_append.as_deref(),
            Some("# Agentic Mode (x)\n\nscope\n\n## Jarvis")
        );

        let again = merge(cfg.clone(), "# Agentic Mode (x)\n\nscope");
        assert_eq!(again.system_prompt_append, cfg.system_prompt_append);
    }
}
