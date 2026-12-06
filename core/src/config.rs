use crate::{paths::AppPaths, theme::ThemeKind};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_account: Option<String>,
    /// Public identifier for the user's GitHub OAuth App (not a secret).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub github_client_id: Option<String>,
    pub theme: ThemeKind,
    pub ascii: bool,
    pub refresh_interval_secs: u64,
    pub git_executable: String,
    pub default_branch: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: None,
            current_account: None,
            github_client_id: None,
            theme: ThemeKind::Dark,
            ascii: false,
            refresh_interval_secs: 5,
            git_executable: "git".to_owned(),
            default_branch: "main".to_owned(),
        }
    }
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not read config: {0}")]
    Read(#[from] std::io::Error),
    #[error("invalid TOML config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("could not serialize config: {0}")]
    Serialize(#[from] toml::ser::Error),
}

impl Config {
    pub fn load(paths: &AppPaths) -> Result<Self, ConfigError> {
        match fs::read_to_string(paths.config_file()) {
            Ok(contents) => Ok(toml::from_str(&contents)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<(), ConfigError> {
        self.save_to(&paths.config_file())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self)?;
        let temporary = path.with_extension("toml.tmp");
        {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(serialized.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(temporary, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let config = Config {
            language: Some("ru".into()),
            github_client_id: Some("test-public-client-id".into()),
            ascii: true,
            ..Config::default()
        };
        config.save_to(&path).unwrap();
        let loaded: Config = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(config, loaded);
    }

    #[test]
    fn missing_config_uses_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths {
            config_dir: dir.path().into(),
            data_dir: dir.path().into(),
            cache_dir: dir.path().into(),
            log_file: dir.path().join("guihub.log"),
        };
        assert_eq!(Config::load(&paths).unwrap(), Config::default());
    }
}
