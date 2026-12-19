//! Configuration loading for `suyori-plugin-enrichment-aniskip`.

use std::env;
use std::time::Duration;

use thiserror::Error;
use url::Url;

/// Default AniSkip API base URL.
pub const DEFAULT_API_BASE_URL: &str = "https://api.aniskip.com";
/// Default outbound HTTP timeout in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// Default HTTP `User-Agent` header.
pub const DEFAULT_USER_AGENT: &str = concat!(
    "suyori-plugin-enrichment-aniskip/",
    env!("CARGO_PKG_VERSION")
);

/// Environment variable overriding the AniSkip API base URL.
pub const ENV_ANISKIP_API_BASE: &str = "ANISKIP_API_BASE";
/// Environment variable overriding the outbound HTTP timeout in milliseconds.
pub const ENV_ANISKIP_TIMEOUT_MS: &str = "ANISKIP_TIMEOUT_MS";
/// Environment variable overriding the outbound HTTP `User-Agent` header.
pub const ENV_ANISKIP_USER_AGENT: &str = "ANISKIP_USER_AGENT";

/// Errors raised while loading or validating [`AniSkipConfig`].
#[derive(Debug, Error)]
pub enum AniSkipConfigError {
    /// Configured URL is invalid or uses an unsupported scheme.
    #[error("invalid URL for `{field}`: {reason}")]
    InvalidUrl {
        /// Configuration field name.
        field: &'static str,
        /// Safe diagnostic description.
        reason: String,
    },

    /// Integer configuration field could not be parsed or was zero.
    #[error("invalid integer for `{field}`: {reason}")]
    InvalidInteger {
        /// Configuration field name.
        field: &'static str,
        /// Parse or range failure description.
        reason: String,
    },

    /// String configuration value is empty or malformed.
    #[error("invalid value for `{field}`: {reason}")]
    InvalidValue {
        /// Configuration field name.
        field: &'static str,
        /// Validation failure description.
        reason: String,
    },
}

/// Runtime configuration for `suyori-plugin-enrichment-aniskip`.
#[derive(Debug, Clone)]
pub struct AniSkipConfig {
    /// AniSkip API base URL (e.g. `https://api.aniskip.com`).
    pub api_base_url: String,
    /// Outbound HTTP request timeout.
    pub request_timeout: Duration,
    /// HTTP `User-Agent` header sent on AniSkip API requests.
    pub user_agent: String,
}

impl Default for AniSkipConfig {
    fn default() -> Self {
        Self {
            api_base_url: DEFAULT_API_BASE_URL.to_owned(),
            request_timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            user_agent: DEFAULT_USER_AGENT.to_owned(),
        }
    }
}

impl AniSkipConfig {
    /// Override the AniSkip API base URL (useful for tests or mirrors).
    pub fn with_api_base_url(mut self, url: impl Into<String>) -> Self {
        self.api_base_url = url.into();
        self
    }

    /// Override the outbound HTTP request timeout.
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    /// Override the HTTP `User-Agent` header.
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    /// Load configuration from process environment variables.
    pub fn from_env() -> Result<Self, AniSkipConfigError> {
        let mut cfg = Self::default();

        if let Some(url) = non_empty_env(ENV_ANISKIP_API_BASE) {
            cfg.api_base_url = url;
        }
        if let Some(raw_timeout) = non_empty_env(ENV_ANISKIP_TIMEOUT_MS) {
            let ms =
                raw_timeout
                    .parse::<u64>()
                    .map_err(|err| AniSkipConfigError::InvalidInteger {
                        field: ENV_ANISKIP_TIMEOUT_MS,
                        reason: err.to_string(),
                    })?;
            if ms == 0 {
                return Err(AniSkipConfigError::InvalidInteger {
                    field: ENV_ANISKIP_TIMEOUT_MS,
                    reason: "must be greater than zero".into(),
                });
            }
            cfg.request_timeout = Duration::from_millis(ms);
        }
        if let Some(ua) = non_empty_env(ENV_ANISKIP_USER_AGENT) {
            cfg.user_agent = ua;
        }

        cfg.validate()?;
        Ok(cfg)
    }

    /// Validate that `api_base_url` is a valid HTTP/HTTPS URL with a host and `user_agent` is non-empty.
    pub fn validate(&self) -> Result<Url, AniSkipConfigError> {
        let parsed = validate_http_url(&self.api_base_url, ENV_ANISKIP_API_BASE)?;
        if self.request_timeout.is_zero() {
            return Err(AniSkipConfigError::InvalidInteger {
                field: ENV_ANISKIP_TIMEOUT_MS,
                reason: "must be greater than zero".into(),
            });
        }
        if self.user_agent.trim().is_empty()
            || reqwest::header::HeaderValue::from_str(&self.user_agent).is_err()
        {
            return Err(AniSkipConfigError::InvalidValue {
                field: ENV_ANISKIP_USER_AGENT,
                reason: "User-Agent must be a valid nonempty HTTP header".into(),
            });
        }
        Ok(parsed)
    }

    /// Extract the egress host hint for the plugin manifest.
    pub fn egress_host_hint(&self) -> Option<String> {
        Url::parse(&self.api_base_url)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
    }
}

/// Validate that a URL uses `http` or `https` and includes a host.
pub(crate) fn validate_http_url(raw: &str, field: &'static str) -> Result<Url, AniSkipConfigError> {
    let parsed = Url::parse(raw).map_err(|err| AniSkipConfigError::InvalidUrl {
        field,
        reason: err.to_string(),
    })?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(AniSkipConfigError::InvalidUrl {
                field,
                reason: format!("unsupported scheme `{other}`"),
            });
        }
    }
    if parsed.host_str().is_none() {
        return Err(AniSkipConfigError::InvalidUrl {
            field,
            reason: "URL must contain a host".into(),
        });
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(AniSkipConfigError::InvalidUrl {
            field,
            reason: "base URL must not include credentials, a query or a fragment".into(),
        });
    }
    Ok(parsed)
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}
