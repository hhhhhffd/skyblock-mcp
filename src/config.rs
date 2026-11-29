use std::{env, path::PathBuf};

use anyhow::{Context, Result, bail};

const MIN_SECRET_LEN: usize = 32;

pub struct Config {
    pub api_key: String,
    /// Player used when a tool call does not name one.
    pub ign: String,
    /// Profile used for `ign` when a tool call does not name one.
    pub profile: Option<String>,
    pub secret: String,
    /// Secret segment of the SSE webhook `/<events_secret>/webhook`. Without it watches cannot be
    /// created, since their events would have nowhere to go.
    pub events_secret: Option<String>,
    pub bind_addr: String,
    /// Extra `Host` values accepted besides loopback (the public tunnel hostname).
    pub allowed_hosts: Vec<String>,
    pub networth_url: String,
    pub data_dir: PathBuf,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let secret = checked_secret("MCP_SECRET_PATH", required("MCP_SECRET_PATH")?)?;
        let events_secret = optional("EVENTS_SECRET_PATH")
            .map(|value| checked_secret("EVENTS_SECRET_PATH", value))
            .transpose()?;
        if events_secret.as_deref() == Some(secret.as_str()) {
            bail!("EVENTS_SECRET_PATH must differ from MCP_SECRET_PATH");
        }
        Ok(Self {
            api_key: required("HYPIXEL_API_KEY")?,
            ign: required("SKYBLOCK_IGN")?,
            profile: optional("SKYBLOCK_PROFILE"),
            secret,
            events_secret,
            bind_addr: optional("BIND_ADDR").unwrap_or_else(|| "127.0.0.1:8787".into()),
            allowed_hosts: optional("MCP_ALLOWED_HOSTS")
                .map(|v| v.split(',').map(|h| h.trim().to_string()).collect())
                .unwrap_or_default(),
            networth_url: optional("NETWORTH_URL")
                .unwrap_or_else(|| "http://127.0.0.1:8788".into()),
            data_dir: optional("DATA_DIR").unwrap_or_else(|| "data".into()).into(),
        })
    }
}

/// Checks a secret URL segment: long enough to be unguessable and safe inside a path.
fn checked_secret(name: &str, value: String) -> Result<String> {
    if value.len() < MIN_SECRET_LEN
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!(
            "{name} must be at least {MIN_SECRET_LEN} characters of [A-Za-z0-9_-] \
             (generate with `openssl rand -hex 32`)"
        );
    }
    Ok(value)
}

fn optional(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn required(name: &str) -> Result<String> {
    optional(name).with_context(|| format!("environment variable {name} is not set"))
}
