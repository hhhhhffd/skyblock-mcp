use std::{env, path::PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::Url;

const MIN_SECRET_LEN: usize = 32;

pub struct Config {
    pub api_key: String,
    /// Player used when a tool call does not name one.
    pub ign: String,
    /// Profile used for `ign` when a tool call does not name one.
    pub profile: Option<String>,
    pub secret: String,
    /// Where watch events are delivered.
    pub webhook: Webhook,
    pub bind_addr: String,
    /// Extra `Host` values accepted besides loopback (the public tunnel hostname).
    pub allowed_hosts: Vec<String>,
    pub networth_url: String,
    pub data_dir: PathBuf,
}

/// `WEBHOOK_MODE`: where watch events go.
pub enum Webhook {
    /// Served as SSE on `/<webhook_secret>/webhook`. Without `webhook_secret` watches cannot be
    /// created, since their events would have nowhere to go.
    Sse { webhook_secret: Option<String> },
    /// POSTed to a Discord webhook. The URL is a secret and is never logged.
    Discord(Url),
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let secret = checked_secret("MCP_SECRET_PATH", required("MCP_SECRET_PATH")?)?;
        let webhook = match optional("WEBHOOK_MODE").as_deref().map(str::trim) {
            None | Some("secret") => {
                let webhook_secret = optional("WEBHOOK_SECRET_PATH")
                    .map(|value| checked_secret("WEBHOOK_SECRET_PATH", value))
                    .transpose()?;
                if webhook_secret.as_deref() == Some(secret.as_str()) {
                    bail!("WEBHOOK_SECRET_PATH must differ from MCP_SECRET_PATH");
                }
                Webhook::Sse { webhook_secret }
            }
            Some("discord") => {
                Webhook::Discord(parse_discord_url(&required("WEBHOOK_DISCORD_URL")?)?)
            }
            Some(_) => bail!("WEBHOOK_MODE must be secret or discord"),
        };
        Ok(Self {
            api_key: required("HYPIXEL_API_KEY")?,
            ign: required("SKYBLOCK_IGN")?,
            profile: optional("SKYBLOCK_PROFILE"),
            secret,
            webhook,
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

/// Checks the Discord webhook URL. The error never repeats it, since it is a secret.
fn parse_discord_url(value: &str) -> Result<Url> {
    let url =
        Url::parse(value.trim()).map_err(|_| anyhow!("WEBHOOK_DISCORD_URL is not a valid URL"))?;
    if url.scheme() != "https" || url.host_str().is_none() {
        bail!("WEBHOOK_DISCORD_URL must be an https URL");
    }
    Ok(url)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discord_url_must_be_https() {
        assert!(parse_discord_url("https://discord.com/api/webhooks/1/token").is_ok());
        for value in [
            "http://discord.com/api/webhooks/1/token",
            "not a url",
            "https://",
        ] {
            let error = parse_discord_url(value).unwrap_err().to_string();
            assert!(
                !error.contains("webhooks"),
                "error repeats the URL: {error}"
            );
        }
    }
}
