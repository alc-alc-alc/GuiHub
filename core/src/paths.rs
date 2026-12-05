use directories::ProjectDirs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub log_file: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Self {
        if let Some(project) = ProjectDirs::from("org", "GuiHub", "guihub") {
            let config_dir = project.config_dir().to_path_buf();
            let data_dir = project.data_dir().to_path_buf();
            let cache_dir = project.cache_dir().to_path_buf();
            Self {
                log_file: data_dir.join("guihub.log"),
                config_dir,
                data_dir,
                cache_dir,
            }
        } else {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let config_dir = home.join(".config/guihub");
            let data_dir = home.join(".local/share/guihub");
            let cache_dir = home.join(".cache/guihub");
            Self {
                log_file: data_dir.join("guihub.log"),
                config_dir,
                data_dir,
                cache_dir,
            }
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_have_expected_app_names() {
        let paths = AppPaths::discover();
        assert_eq!(paths.config_file().file_name().unwrap(), "config.toml");
        assert_eq!(paths.log_file.file_name().unwrap(), "guihub.log");
    }
}
