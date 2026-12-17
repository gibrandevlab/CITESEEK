// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::env;

use crate::embedding_provider::ProviderKind;

/// Runtime configuration loaded from environment variables.
#[derive(Clone, Debug)]
pub struct Config {
    pub llm_api_key: String,
    pub llm_base_url: String,
    pub llm_model: String,
    pub embed_base_url: String,
    pub embed_api_key: String,
    pub embed_model: String,
    /// Embedding backend selection: `native`, `ollama`, or `api`.
    pub embed_provider: ProviderKind,
    /// Base URL of a local Ollama server (used by the `ollama` provider).
    pub ollama_url: String,
    pub contact_email: String,
    pub openalex_api_key: String,
    pub openalex_base_url: String,
    pub crossref_base_url: String,
    pub openrouter_api_keys: Vec<String>,
    pub semantic_scholar_api_key: String,
    pub semantic_scholar_base_url: String,
    pub arxiv_base_url: String,
    pub ncbi_api_key: String,
    pub pubmed_base_url: String,
    pub europe_pmc_base_url: String,
    pub doaj_base_url: String,
    pub data_dir: String,
    pub workspace_root: String,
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
            embed_provider: match lookup("EMBED_PROVIDER")
                .map(|value| value.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some(raw) if !raw.is_empty() => ProviderKind::parse(raw).unwrap_or_else(|| {
                    tracing::warn!(
                        value = raw,
                        "EMBED_PROVIDER tidak dikenal; memakai provider api"
                    );
                    ProviderKind::Api
                }),
                _ => ProviderKind::Api,
            },
            ollama_url: get("OLLAMA_BASE_URL", "http://localhost:11434")
                .trim_end_matches('/')
                .to_string(),
            contact_email: get("CONTACT_EMAIL", ""),
            openalex_api_key: get("OPENALEX_API_KEY", ""),
            openalex_base_url: get("OPENALEX_BASE_URL", "https://api.openalex.org"),
            crossref_base_url: get("CROSSREF_BASE_URL", "https://api.crossref.org"),
            openrouter_api_keys: lookup("OPENROUTER_API_KEYS")
                .map(|value| parse_api_keys(&value))
                .unwrap_or_default(),
            semantic_scholar_api_key: get("SEMANTIC_SCHOLAR_API_KEY", ""),
            semantic_scholar_base_url: get(
                "SEMANTIC_SCHOLAR_BASE_URL",
                "https://api.semanticscholar.org",
            ),
            arxiv_base_url: get("ARXIV_BASE_URL", "https://export.arxiv.org"),
            ncbi_api_key: get("NCBI_API_KEY", ""),
            pubmed_base_url: get("PUBMED_BASE_URL", "https://eutils.ncbi.nlm.nih.gov"),
            europe_pmc_base_url: get("EUROPE_PMC_BASE_URL", "https://www.ebi.ac.uk"),
            doaj_base_url: get("DOAJ_BASE_URL", "https://doaj.org"),
            data_dir: lookup("DATA_DIR")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| {
                    crate::paths::default_data_dir()
                        .unwrap_or_else(|_| std::path::PathBuf::from("data"))
                        .to_string_lossy()
                        .to_string()
                }),
            workspace_root: lookup("CITESEEK_WORKSPACE_ROOT")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| {
                    crate::workspace::default_workspace_root()
                        .to_string_lossy()
                        .to_string()
                }),
            python_bin: get("PYTHON_BIN", "python3"),
            bind_addr: get("BIND_ADDR", "127.0.0.1:8787"),
        }
    }

    /// API keys for chat calls. The shared pool wins when configured so a
    /// comma-separated list can be rotated across requests.
    pub fn llm_api_keys(&self) -> Vec<String> {
        if !self.openrouter_api_keys.is_empty() {
            return self.openrouter_api_keys.clone();
        }
        if self.llm_api_key.is_empty() {
            Vec::new()
        } else {
            vec![self.llm_api_key.clone()]
        }
    }

    /// API keys for embedding calls, with the same pool precedence as chat.
    pub fn embed_api_keys(&self) -> Vec<String> {
        if !self.openrouter_api_keys.is_empty() {
            return self.openrouter_api_keys.clone();
        }
        if self.embed_api_key.is_empty() {
            Vec::new()
        } else {
            vec![self.embed_api_key.clone()]
        }
    }

    /// Variables that must be present before the LLM-backed features can work.
    pub fn missing_required(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if self.llm_api_keys().is_empty() {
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

fn parse_api_keys(raw: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for key in raw.split(',') {
        let key = key.trim();
        if !key.is_empty() && !keys.iter().any(|existing: &String| existing == key) {
            keys.push(key.to_string());
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn defaults_are_safe_for_local_startup() {
        let config = Config::from_lookup(|_| None);
        assert_eq!(config.bind_addr, "127.0.0.1:8787");
        assert_eq!(config.embed_model, "bge-m3");
        assert_eq!(
            config.data_dir,
            crate::paths::default_data_dir()
                .unwrap()
                .to_string_lossy()
        );
        assert_eq!(config.python_bin, "python3");
        assert_eq!(config.openalex_base_url, "https://api.openalex.org");
    }

    #[test]
    fn blank_values_fall_back_to_defaults() {
        let config = Config::from_lookup(|key| match key {
            "BIND_ADDR" => Some("   ".to_string()),
            "EMBED_MODEL" => Some(" other ".to_string()),
            _ => None,
        });
        assert_eq!(config.bind_addr, "127.0.0.1:8787");
        assert_eq!(config.embed_model, "other");
    }

    #[test]
    fn embedding_provider_selection_comes_from_env() {
        use crate::embedding_provider::ProviderKind;

        assert_eq!(
            Config::from_lookup(|_| None).embed_provider,
            ProviderKind::Api
        );
        assert_eq!(
            Config::from_lookup(|key| match key {
                "EMBED_PROVIDER" => Some(" Native ".to_string()),
                _ => None,
            })
            .embed_provider,
            ProviderKind::Native
        );
        assert_eq!(
            Config::from_lookup(|key| match key {
                "EMBED_PROVIDER" => Some("ollama".to_string()),
                "OLLAMA_BASE_URL" => Some("http://127.0.0.1:11434/".to_string()),
                _ => None,
            })
            .ollama_url,
            "http://127.0.0.1:11434"
        );
        // Unknown values fall back to the historical HTTP API provider.
        assert_eq!(
            Config::from_lookup(|key| match key {
                "EMBED_PROVIDER" => Some("bogus".to_string()),
                _ => None,
            })
            .embed_provider,
            ProviderKind::Api
        );
    }

    #[test]
    fn openrouter_api_keys_support_comma_separated_pool() {
        let config = Config::from_lookup(|key| match key {
            "OPENROUTER_API_KEYS" => Some(" key-a, key-b , key-a, ".to_string()),
            "LLM_API_KEY" => Some("single-key".to_string()),
            _ => None,
        });
        assert_eq!(
            config.llm_api_keys(),
            vec!["key-a".to_string(), "key-b".to_string()]
        );
        assert_eq!(config.embed_api_keys(), config.llm_api_keys());
    }

    #[test]
    fn dedicated_keys_used_when_pool_is_absent() {
        let config = Config::from_lookup(|key| match key {
            "LLM_API_KEY" => Some("llm-key".to_string()),
            "EMBED_API_KEY" => Some("embed-key".to_string()),
            _ => None,
        });
        assert_eq!(config.llm_api_keys(), vec!["llm-key".to_string()]);
        assert_eq!(config.embed_api_keys(), vec!["embed-key".to_string()]);
    }
}
