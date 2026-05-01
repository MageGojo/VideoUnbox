use std::path::PathBuf;

pub fn app_support_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("VideoUnbox");
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("VideoUnbox");
        }
        if let Ok(userprofile) = std::env::var("USERPROFILE") {
            return PathBuf::from(userprofile)
                .join("AppData")
                .join("Roaming")
                .join("VideoUnbox");
        }
        return PathBuf::from(".").join("VideoUnbox");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(xdg_data_home) = std::env::var("XDG_DATA_HOME") {
            return PathBuf::from(xdg_data_home).join("VideoUnbox");
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("VideoUnbox");
    }

    #[allow(unreachable_code)]
    PathBuf::from(".").join("VideoUnbox")
}

pub fn default_download_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(userprofile) = std::env::var("USERPROFILE") {
            return PathBuf::from(userprofile)
                .join("Downloads")
                .join("VideoUnbox");
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Downloads").join("VideoUnbox");
        }
    }

    PathBuf::from(".").join("Downloads").join("VideoUnbox")
}
