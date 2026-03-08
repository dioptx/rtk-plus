use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub tracking: TrackingConfig,
    #[serde(default)]
    pub display: DisplayConfig,
    #[serde(default)]
    pub filters: FilterConfig,
    #[serde(default)]
    pub tee: crate::tee::TeeConfig,
    #[serde(default)]
    pub telemetry: TelemetryConfig,
    #[serde(default)]
    pub hooks: HooksConfig,
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct HooksConfig {
    /// Commands to exclude from auto-rewrite (e.g. ["curl", "playwright"]).
    /// Survives `rtk init -g` re-runs since config.toml is user-owned.
    #[serde(default)]
    pub exclude_commands: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TrackingConfig {
    pub enabled: bool,
    pub history_days: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_path: Option<PathBuf>,
}

impl Default for TrackingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            history_days: 90,
            database_path: None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DisplayConfig {
    pub colors: bool,
    pub emoji: bool,
    pub max_width: usize,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            colors: true,
            emoji: true,
            max_width: 120,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct FilterConfig {
    pub ignore_dirs: Vec<String>,
    pub ignore_files: Vec<String>,
}

impl Default for FilterConfig {
    fn default() -> Self {
        Self {
            ignore_dirs: vec![
                ".git".into(),
                "node_modules".into(),
                "target".into(),
                "__pycache__".into(),
                ".venv".into(),
                "vendor".into(),
            ],
            ignore_files: vec!["*.lock".into(), "*.min.js".into(), "*.min.css".into()],
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TelemetryConfig {
    pub enabled: bool,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Check if telemetry is enabled in config. Returns None if config can't be loaded.
pub fn telemetry_enabled() -> Option<bool> {
    Config::load().ok().map(|c| c.telemetry.enabled)
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = get_config_path()?;

        if path.exists() {
            let content = std::fs::read_to_string(&path)?;
            let config: Config = toml::from_str(&content)?;
            Ok(config)
        } else {
            Ok(Config::default())
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = get_config_path()?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let content = toml::to_string_pretty(self)?;
        std::fs::write(&path, content)?;
        Ok(())
    }

    pub fn create_default() -> Result<PathBuf> {
        let config = Config::default();
        config.save()?;
        get_config_path()
    }
}

fn get_config_path() -> Result<PathBuf> {
    let config_dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    Ok(config_dir.join("rtk").join("config.toml"))
}

pub fn show_config() -> Result<()> {
    let path = get_config_path()?;
    println!("Config: {}", path.display());
    println!();

    if path.exists() {
        let config = Config::load()?;
        println!("{}", toml::to_string_pretty(&config)?);
    } else {
        println!("(default config, file not created)");
        println!();
        let config = Config::default();
        println!("{}", toml::to_string_pretty(&config)?);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_default() {
        let config = Config::default();

        // TrackingConfig defaults
        assert!(config.tracking.enabled);
        assert_eq!(config.tracking.history_days, 90);

        // DisplayConfig defaults
        assert!(config.display.colors);
        assert!(config.display.emoji);
        assert_eq!(config.display.max_width, 120);
    }

    #[test]
    fn test_tracking_config_default() {
        let tracking = TrackingConfig::default();

        assert!(tracking.enabled);
        assert_eq!(tracking.history_days, 90);
        assert!(tracking.database_path.is_none());
    }

    #[test]
    fn test_display_config_default() {
        let display = DisplayConfig::default();

        assert!(display.colors);
        assert!(display.emoji);
        assert_eq!(display.max_width, 120);
    }

    #[test]
    fn test_filter_config_default() {
        let filter = FilterConfig::default();

        assert!(
            filter.ignore_dirs.contains(&".git".to_string()),
            "ignore_dirs should contain .git"
        );
        assert!(
            filter.ignore_dirs.contains(&"node_modules".to_string()),
            "ignore_dirs should contain node_modules"
        );
        assert!(
            filter.ignore_dirs.contains(&"target".to_string()),
            "ignore_dirs should contain target"
        );

        assert!(
            filter.ignore_files.contains(&"*.lock".to_string()),
            "ignore_files should contain *.lock"
        );
    }

    #[test]
    fn test_config_serialization_roundtrip() {
        let config = Config::default();

        let toml_str =
            toml::to_string_pretty(&config).expect("Failed to serialize default config to TOML");
        let deserialized: Config =
            toml::from_str(&toml_str).expect("Failed to deserialize config from TOML");

        // Tracking
        assert_eq!(deserialized.tracking.enabled, config.tracking.enabled);
        assert_eq!(
            deserialized.tracking.history_days,
            config.tracking.history_days
        );
        assert_eq!(
            deserialized.tracking.database_path,
            config.tracking.database_path
        );

        // Display
        assert_eq!(deserialized.display.colors, config.display.colors);
        assert_eq!(deserialized.display.emoji, config.display.emoji);
        assert_eq!(deserialized.display.max_width, config.display.max_width);

        // Filters
        assert_eq!(deserialized.filters.ignore_dirs, config.filters.ignore_dirs);
        assert_eq!(
            deserialized.filters.ignore_files,
            config.filters.ignore_files
        );
    }

    #[test]
    fn test_config_deserialization_from_toml_string() {
        let toml_input = r#"
[tracking]
enabled = false
history_days = 30

[display]
colors = false
emoji = false
max_width = 80

[filters]
ignore_dirs = [".git", "dist"]
ignore_files = ["*.log"]
"#;

        let config: Config = toml::from_str(toml_input).expect("Failed to deserialize TOML string");

        assert!(!config.tracking.enabled);
        assert_eq!(config.tracking.history_days, 30);
        assert!(config.tracking.database_path.is_none());

        assert!(!config.display.colors);
        assert!(!config.display.emoji);
        assert_eq!(config.display.max_width, 80);

        assert_eq!(config.filters.ignore_dirs, vec![".git", "dist"]);
        assert_eq!(config.filters.ignore_files, vec!["*.log"]);
    }

    #[test]
    fn test_config_with_custom_database_path() {
        let toml_input = r#"
[tracking]
enabled = true
history_days = 60
database_path = "/tmp/custom/rtk.db"

[display]
colors = true
emoji = true
max_width = 120

[filters]
ignore_dirs = [".git"]
ignore_files = []
"#;

        let config: Config =
            toml::from_str(toml_input).expect("Failed to deserialize TOML with custom db path");

        assert_eq!(
            config.tracking.database_path,
            Some(PathBuf::from("/tmp/custom/rtk.db"))
        );

        // Roundtrip: serialize back and verify database_path is present
        let serialized =
            toml::to_string_pretty(&config).expect("Failed to serialize config with db path");
        assert!(
            serialized.contains("database_path"),
            "Serialized TOML should contain database_path when set"
        );
        assert!(
            serialized.contains("/tmp/custom/rtk.db"),
            "Serialized TOML should contain the custom database path value"
        );

        // Deserialize again and verify
        let roundtripped: Config =
            toml::from_str(&serialized).expect("Failed to roundtrip config with db path");
        assert_eq!(
            roundtripped.tracking.database_path,
            Some(PathBuf::from("/tmp/custom/rtk.db"))
        );
    }

    #[test]
    fn test_default_config_omits_database_path() {
        let config = Config::default();

        let serialized =
            toml::to_string_pretty(&config).expect("Failed to serialize default config");

        // database_path is None, and skip_serializing_if means it should be absent
        assert!(
            !serialized.contains("database_path"),
            "Default config TOML should not contain database_path (it is None and skip_serializing_if)"
        );
    }

    #[test]
    fn test_hooks_config_deserialize() {
        let toml = r#"
[hooks]
exclude_commands = ["curl", "gh"]
"#;
        let config: Config = toml::from_str(toml).expect("valid toml");
        assert_eq!(config.hooks.exclude_commands, vec!["curl", "gh"]);
    }

    #[test]
    fn test_hooks_config_default_empty() {
        let config = Config::default();
        assert!(config.hooks.exclude_commands.is_empty());
    }

    #[test]
    fn test_config_without_hooks_section_is_valid() {
        let toml = r#"
[tracking]
enabled = true
history_days = 90
"#;
        let config: Config = toml::from_str(toml).expect("valid toml");
        assert!(config.hooks.exclude_commands.is_empty());
    }
}
