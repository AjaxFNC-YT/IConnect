use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub computer_id: String,
    pub toolbar: bool,
    pub muted: bool,
    pub always_on_top: bool,
    pub share_clipboard: bool,
    pub scroll_speed: f32,
    pub reverse_scroll: bool,
    pub control_is_command: bool,
    pub volume: f32,
    pub software_decoding: bool,
    pub screen_height: Option<f32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            computer_id: format!("{}-{}", computer_name(), &uuid::Uuid::new_v4().simple().to_string()[..8]),
            toolbar: true,
            muted: false,
            always_on_top: false,
            share_clipboard: true,
            scroll_speed: 1.0,
            reverse_scroll: false,
            control_is_command: true,
            volume: 1.0,
            software_decoding: false,
            screen_height: None,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let path = config_dir().join("settings.json");
        match std::fs::read(&path).map(|bytes| serde_json::from_slice(&bytes)) {
            Ok(Ok(settings)) => return settings,
            Ok(Err(error)) => tracing::warn!("ignoring damaged {}: {error}", path.display()),
            Err(_) => {}
        }
        let settings = Self::default();
        settings.save();
        settings
    }

    pub fn save(&self) {
        let write = || -> Result<()> {
            let dir = config_dir();
            std::fs::create_dir_all(&dir)?;
            let temporary = dir.join("settings.json.new");
            std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&temporary, dir.join("settings.json")).context("replacing settings.json")
        };
        if let Err(error) = write() {
            tracing::warn!("couldn't save settings: {error:#}");
        }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_default().join("iconnect")
}

pub fn data_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_default().join("iconnect")
}

pub fn computer_name() -> String {
    let name =
        if cfg!(windows) { std::env::var("COMPUTERNAME").ok() } else { std::fs::read_to_string("/etc/hostname").ok() };
    name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| "IConnect".into())
}
