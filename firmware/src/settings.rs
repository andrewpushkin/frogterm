//! The settings: the text of a `config.toml` in NVS (namespace `frogterm`,
//! blob `config`), written by the settings page and read at every wake.
//! `make settings` sends a file over the serial port (`serial`); flashing
//! never touches them.

use anyhow::{Context, Result};
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use frogterm_core::config::Config;

const BLOB: &str = "config";

/// The stored settings text, if there is one.
pub fn load_text(nvs: &EspNvs<NvsDefault>) -> Option<String> {
    let len = nvs.blob_len(BLOB).ok()??;
    let mut buf = vec![0u8; len];
    let bytes = nvs.get_blob(BLOB, &mut buf).ok()??;
    Some(String::from_utf8_lossy(bytes).into_owned())
}

pub fn save_text(nvs: &EspNvs<NvsDefault>, text: &str) -> Result<()> {
    nvs.set_blob(BLOB, text.as_bytes()).context("store the settings in NVS")
}

/// The stored settings if the device can run on them (the reason is logged
/// otherwise; never the text, which holds secrets).
pub fn load(nvs: &EspNvs<NvsDefault>) -> Option<Config> {
    let Some(text) = load_text(nvs) else {
        log::warn!("no settings stored");
        return None;
    };
    Config::usable(&text, true).map_err(|e| log::warn!("the stored settings cannot be used: {e:#}")).ok()
}

/// A settings file sent over the serial port (`make settings`): stored if
/// the device can run on it (it counts from the next wake that reads the
/// settings), else the stored settings stay.
pub fn store_typed(part: &EspDefaultNvsPartition, text: &str) {
    if let Err(e) = Config::usable(text, true) {
        log::warn!("serial: settings refused: {e:#}; the stored ones stay");
        return;
    }
    match EspNvs::new(part.clone(), "frogterm", true).context("open NVS").and_then(|nvs| save_text(&nvs, text)) {
        Ok(()) => log::info!("serial: settings stored ({} bytes); they count from the next wake", text.len()),
        Err(e) => log::warn!("serial: settings not stored: {e:#}"),
    }
}

/// Left held 10 s: the calendar and weather boxes on or off in the stored
/// settings (the chirp says it was seen). False if they could not be changed.
pub fn toggle_boxes(part: &EspDefaultNvsPartition) -> bool {
    let changed = EspNvs::new(part.clone(), "frogterm", true).context("open NVS").and_then(|nvs| {
        let (text, shown) = frogterm_core::config::toggle_show_boxes(&load_text(&nvs).unwrap_or_default())?;
        save_text(&nvs, &text)?;
        Ok(shown)
    });
    match changed {
        Ok(shown) => {
            log::info!("the calendar and weather boxes {}", if shown { "on" } else { "off" });
            crate::board::play(frogterm_core::beep::PRESS);
            true
        }
        Err(e) => {
            log::warn!("boxes on/off: {e:#}");
            false
        }
    }
}

/// Host part of a URL, for logs (links contain secrets).
pub fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or("?")
}
