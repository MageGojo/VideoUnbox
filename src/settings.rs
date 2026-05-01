use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppSettings {
    pub api_key: String,
    pub download_path: String,
    #[serde(default)]
    pub wx_verbose_logs: bool,
}

impl AppSettings {
    fn settings_path() -> PathBuf {
        crate::platform::app_support_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::settings_path();
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::settings_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(raw) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, raw);
        }
    }

    pub fn set_api_key(&mut self, value: impl Into<String>) {
        self.api_key = value.into().trim().to_string();
        self.save();
    }

    pub fn api_key(&self) -> Option<String> {
        let key = self.api_key.trim();
        if key.is_empty() {
            None
        } else {
            Some(key.to_string())
        }
    }

    pub fn set_download_path(&mut self, value: impl Into<String>) {
        self.download_path = value.into().trim().to_string();
        self.save();
    }

    pub fn default_download_path() -> String {
        crate::platform::default_download_dir()
            .to_string_lossy()
            .to_string()
    }

    pub fn effective_download_path(&self) -> String {
        if self.download_path.is_empty() {
            Self::default_download_path()
        } else {
            self.download_path.clone()
        }
    }

    pub fn set_wx_verbose_logs(&mut self, enabled: bool) {
        self.wx_verbose_logs = enabled;
        self.save();
    }
}
