//! Rotating desktop user agents, mirroring `utils/user_agents.py`.

pub const USER_AGENTS: &[&str] = &[
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36",
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:128.0) Gecko/20100101 Firefox/128.0",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15",
];

pub const DEFAULT_USER_AGENT: &str = USER_AGENTS[0];

/// Deterministic pick based on a caller-provided seed, so tests stay stable.
pub fn user_agent_for(seed: usize) -> &'static str {
    USER_AGENTS[seed % USER_AGENTS.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_deterministic() {
        assert_eq!(user_agent_for(0), USER_AGENTS[0]);
        assert_eq!(user_agent_for(USER_AGENTS.len()), USER_AGENTS[0]);
        assert!(user_agent_for(3).contains("Firefox"));
    }

    #[test]
    fn default_is_first() {
        assert_eq!(DEFAULT_USER_AGENT, USER_AGENTS[0]);
    }
}
