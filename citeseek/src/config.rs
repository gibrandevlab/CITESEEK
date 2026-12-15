use std::env;

/// Runtime configuration loaded from environment variables.
#[derive(Clone, Debug)]
pub struct Config {
    pub llm_api_key: String,
    pub llm_base_url: String,
    pub llm_model: String,
    pub embed_base_url: String,
    pub embed_api_key: String,
    pub embed_model: String,
    pub contact_email: String,
    pub openalex_api_key: String,
    pub semantic_scholar_api_key: String,
    pub ncbi_api_key: String,
    pub database_path: String,
    pub data_dir: String,
    pub python_bin: String,
    pub bind_addr: String,
}

impl Config {
    pub fn from_env() -> Self {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Build the config from an arbitrary key lookup so tests can avoid mutating
    /// process environment variables.
    pub fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let get = |key: &str, default: &str| {
            lookup(key)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_string())
        };

        Self {
            llm_api_key: get("LLM_API_KEY", ""),
            llm_base_url: get("LLM_BASE_URL", "https://api.openai.com/v1"),
            llm_model: get("LLM_MODEL", ""),
            embed_base_url: get("EMBED_BASE_URL", "http://localhost:11434/v1"),
            embed_api_key: get("EMBED_API_KEY", ""),
            embed_model: get("EMBED_MODEL", "bge-m3"),
            contact_email: get("CONTACT_EMAIL", ""),
            openalex_api_key: get("OPENALEX_API_KEY", ""),
            semantic_scholar_api_key: get("SEMANTIC_SCHOLAR_API_KEY", ""),
            ncbi_api_key: get("NCBI_API_KEY", ""),
            database_path: get("DATABASE_PATH", "citeseek.db"),
            data_dir: get("DATA_DIR", "data"),
            python_bin: get("PYTHON_BIN", "python3"),
            bind_addr: get("BIND_ADDR", "127.0.0.1:8000"),
        }
    }

    /// Variables that must be present before the LLM-backed features can work.
    pub fn missing_required(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.llm_api_key.is_empty() {
            missing.push("LLM_API_KEY");
        }
        if self.llm_model.is_empty() {
            missing.push("LLM_MODEL");
        }
        if self.contact_email.is_empty() {
            missing.push("CONTACT_EMAIL");
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn defaults_are_safe_for_local_startup() {
        let config = Config::from_lookup(|_| None);
        assert_eq!(config.bind_addr, "127.0.0.1:8000");
        assert_eq!(config.embed_model, "bge-m3");
        assert_eq!(config.database_path, "citeseek.db");
        assert_eq!(config.data_dir, "data");
        assert_eq!(config.python_bin, "python3");
    }

    #[test]
    fn blank_values_fall_back_to_defaults() {
        let config = Config::from_lookup(|key| match key {
            "BIND_ADDR" => Some("   ".to_string()),
            "EMBED_MODEL" => Some(" other ".to_string()),
            _ => None,
        });
        assert_eq!(config.bind_addr, "127.0.0.1:8000");
        assert_eq!(config.embed_model, "other");
    }
}
