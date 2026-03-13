use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Per-million-token rates in USD. Loaded from ~/.agentops/pricing.json.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    /// Substring matched against transcript model name (e.g. "opus", "sonnet")
    #[serde(rename = "match")]
    pub pattern: String,
    /// Display name (e.g. "Claude Opus 4")
    pub name: String,
    /// Input tokens, $/million
    pub input: f64,
    /// Output tokens, $/million
    pub output: f64,
    /// Cache write tokens, $/million
    pub cache_write: f64,
    /// Cache read tokens, $/million
    pub cache_read: f64,
}

impl Profile {
    pub fn estimate(&self, input: u64, output: u64, cache_write: u64, cache_read: u64) -> f64 {
        (input as f64 * self.input
            + output as f64 * self.output
            + cache_write as f64 * self.cache_write
            + cache_read as f64 * self.cache_read)
            / 1_000_000.0
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PricingConfig {
    /// Informational note included in the file for the user
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub profiles: Vec<Profile>,
    /// Which profile pattern to use when no model name matches
    pub default_profile: String,
}

impl PricingConfig {
    /// Find the best profile for a model name. Substring match, first wins.
    /// Falls back to default_profile, then first profile.
    pub fn profile_for(&self, model: Option<&str>) -> Option<&Profile> {
        if let Some(m) = model {
            let m_lower = m.to_lowercase();
            if let Some(p) = self.profiles.iter().find(|p| m_lower.contains(&p.pattern)) {
                return Some(p);
            }
        }
        // Fall back to default
        self.profiles
            .iter()
            .find(|p| p.pattern == self.default_profile)
            .or_else(|| self.profiles.first())
    }
}

fn default_config() -> PricingConfig {
    PricingConfig {
        note: Some(
            "Estimated pricing per million tokens. Edit to match your contract. \
             These are NOT official billing numbers."
                .to_string(),
        ),
        profiles: vec![
            Profile {
                pattern: "opus".to_string(),
                name: "Claude Opus".to_string(),
                input: 15.0,
                output: 75.0,
                cache_write: 18.75,
                cache_read: 1.50,
            },
            Profile {
                pattern: "sonnet".to_string(),
                name: "Claude Sonnet".to_string(),
                input: 3.0,
                output: 15.0,
                cache_write: 3.75,
                cache_read: 0.30,
            },
            Profile {
                pattern: "haiku".to_string(),
                name: "Claude Haiku".to_string(),
                input: 0.80,
                output: 4.0,
                cache_write: 1.0,
                cache_read: 0.08,
            },
        ],
        default_profile: "sonnet".to_string(),
    }
}

fn config_path() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME environment variable not set")?;
    Ok(PathBuf::from(home)
        .join(".agentops")
        .join("pricing.json"))
}

/// Load pricing config. Creates default file if missing.
pub fn load() -> Result<PricingConfig> {
    let path = config_path()?;
    if !path.exists() {
        write_default(&path)?;
    }
    let contents = std::fs::read_to_string(&path)
        .with_context(|| format!("could not read {}", path.display()))?;
    let config: PricingConfig = serde_json::from_str(&contents)
        .with_context(|| format!("could not parse {}", path.display()))?;
    Ok(config)
}

fn write_default(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let config = default_config();
    let json = serde_json::to_string_pretty(&config)?;
    std::fs::write(path, json)
        .with_context(|| format!("could not write default pricing to {}", path.display()))?;
    Ok(())
}
