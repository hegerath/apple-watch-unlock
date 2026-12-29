use crate::watch::parse_irk;
use anyhow::{anyhow, bail, Context, Result};
use std::{
    env,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy)]
pub struct WatchSettings {
    pub unlock_rssi: i16,
    pub lock_rssi: i16,
    pub lock_grace: Duration,
    pub presence_timeout: Duration,
}

impl Default for WatchSettings {
    fn default() -> Self {
        Self {
            unlock_rssi: -80,
            lock_rssi: -85,
            lock_grace: Duration::from_secs(30),
            presence_timeout: Duration::from_secs(60),
        }
    }
}

pub struct Config {
    pub irk: [u8; 16],
    pub settings: WatchSettings,
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_path(
            env::var_os("XDG_CONFIG_HOME").as_deref(),
            env::var_os("HOME").as_deref(),
        )?;
        Self::read(&path)
    }

    fn read(path: &Path) -> Result<Self> {
        let value = fs::read_to_string(path)
            .with_context(|| format!("Failed to read config file {}", path.display()))?;
        Self::parse(&value).with_context(|| format!("Invalid config file {}", path.display()))
    }

    fn parse(value: &str) -> Result<Self> {
        let table = value.parse::<toml::Table>().map_err(|error| {
            // TOML's full diagnostic may disclose the IRK; expose only its location.
            let Some(span) = error.span() else {
                return anyhow!("Invalid TOML syntax");
            };
            let position = span.start;
            let line = value.as_bytes()[..position.min(value.len())]
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
                + 1;
            anyhow!("Invalid TOML syntax at line {line}")
        })?;
        if table.keys().any(|key| {
            !matches!(
                key.as_str(),
                "IRK" | "UNLOCK_RSSI" | "LOCK_RSSI" | "LOCK_GRACE" | "PRESENCE_TIMEOUT"
            )
        }) {
            bail!("Unknown setting; expected IRK, UNLOCK_RSSI, LOCK_RSSI, LOCK_GRACE or PRESENCE_TIMEOUT");
        }
        let irk = table
            .get("IRK")
            .and_then(toml::Value::as_str)
            .context("IRK is required and must be a quoted hexadecimal string")?;
        let irk = parse_irk(irk)?;
        let defaults = WatchSettings::default();
        let unlock_rssi = integer(&table, "UNLOCK_RSSI", i64::from(defaults.unlock_rssi))?;
        let lock_rssi = integer(&table, "LOCK_RSSI", i64::from(defaults.lock_rssi))?;
        if !(-127..=20).contains(&unlock_rssi) || !(-127..=20).contains(&lock_rssi) {
            bail!("UNLOCK_RSSI and LOCK_RSSI must be between -127 and 20 dBm");
        }
        if lock_rssi >= unlock_rssi {
            bail!("LOCK_RSSI must be lower than UNLOCK_RSSI");
        }
        let lock_grace = integer(
            &table,
            "LOCK_GRACE",
            i64::try_from(defaults.lock_grace.as_secs())?,
        )?;
        let presence_timeout = integer(
            &table,
            "PRESENCE_TIMEOUT",
            i64::try_from(defaults.presence_timeout.as_secs())?,
        )?;
        if lock_grace < 0 {
            bail!("LOCK_GRACE must be a non-negative number of seconds");
        }
        if presence_timeout <= 0 {
            bail!("PRESENCE_TIMEOUT must be a positive number of seconds");
        }
        Ok(Self {
            irk,
            settings: WatchSettings {
                unlock_rssi: i16::try_from(unlock_rssi)?,
                lock_rssi: i16::try_from(lock_rssi)?,
                lock_grace: Duration::from_secs(u64::try_from(lock_grace)?),
                presence_timeout: Duration::from_secs(u64::try_from(presence_timeout)?),
            },
        })
    }
}

fn integer(table: &toml::Table, name: &str, default: i64) -> Result<i64> {
    match table.get(name) {
        Some(value) => value
            .as_integer()
            .with_context(|| format!("{name} must be an integer")),
        None => Ok(default),
    }
}

fn config_path(config_home: Option<&OsStr>, home: Option<&OsStr>) -> Result<PathBuf> {
    let directory = match config_home.filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(home.context("HOME is not set")?).join(".config"),
    };
    Ok(directory.join("apple-watch-unlock.cfg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const IRK: &str = "IRK = \"00112233445566778899aabbccddeeff\"\n";

    #[test]
    fn reads_all_settings_and_keeps_defaults_for_omitted_values() {
        let example = include_str!("../apple-watch-unlock.cfg")
            .replace("YOUR_IRK_HEX", "00112233445566778899aabbccddeeff");
        let example = Config::parse(&example).unwrap();
        assert_eq!(example.settings.unlock_rssi, -65);
        assert_eq!(example.settings.lock_rssi, -70);
        assert_eq!(example.settings.lock_grace, Duration::from_secs(10));
        assert_eq!(example.settings.presence_timeout, Duration::from_secs(60));
        let defaults = Config::parse(IRK).unwrap();
        assert_eq!(
            defaults.irk,
            parse_irk("00112233445566778899aabbccddeeff").unwrap()
        );
        assert_eq!(defaults.settings.unlock_rssi, -80);
        assert_eq!(defaults.settings.lock_rssi, -85);
        assert_eq!(defaults.settings.lock_grace, Duration::from_secs(30));
        assert_eq!(defaults.settings.presence_timeout, Duration::from_secs(60));
        let config = Config::parse(&format!(
            "{IRK}UNLOCK_RSSI = -65\nLOCK_RSSI = -75\nLOCK_GRACE = 0\nPRESENCE_TIMEOUT = 120\n"
        ))
        .unwrap();
        assert_eq!(config.settings.unlock_rssi, -65);
        assert_eq!(config.settings.lock_rssi, -75);
        assert_eq!(config.settings.lock_grace, Duration::ZERO);
        assert_eq!(config.settings.presence_timeout, Duration::from_secs(120));
    }

    #[test]
    fn changes_on_disk_take_effect_only_when_loaded_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("apple-watch-unlock.cfg");
        assert!(Config::read(&path).is_err());
        fs::write(&path, IRK).unwrap();
        let config = Config::read(&path).unwrap();
        let mut running = crate::watch::WatchState::new(config.settings);
        fs::write(&path, format!("{IRK}UNLOCK_RSSI = -60\nLOCK_RSSI = -70\n")).unwrap();
        let mut restarted = crate::watch::WatchState::new(Config::read(&path).unwrap().settings);
        let now = std::time::Instant::now();
        assert_eq!(
            running.detection(now, -70, 0x80, true),
            Some(crate::watch::Action::Unlock)
        );
        assert_eq!(restarted.detection(now, -70, 0x80, true), None);
        running.reset();
        assert_eq!(
            running.detection(now, -70, 0x80, true),
            Some(crate::watch::Action::Unlock)
        );
    }

    #[test]
    fn rejects_invalid_settings_without_disclosing_the_key() {
        for setting in [
            "UNLOCK_RSSI = -128",
            "LOCK_RSSI = 21",
            "LOCK_RSSI = -80",
            "LOCK_GRACE = -1",
            "PRESENCE_TIMEOUT = 0",
            "PRESENCE_TIMEOUT = -1",
            "LOCK_GRACE = 1.5",
            "UNLOCK_RSSI = \"00112233445566778899aabbccddeeff\"",
            "UNLOCK_RSSI = -70\nUNLOCK_RSSI = -60",
            "UNKNOWN = 1",
            "[",
        ] {
            let error = Config::parse(&format!("{IRK}{setting}"))
                .err()
                .expect(setting);
            assert!(!format!("{error:#}").contains("00112233445566778899aabbccddeeff"));
        }
        for invalid in ["", "IRK = 42", "IRK = \"invalid\"", "IRK = \"unterminated"] {
            assert!(Config::parse(invalid).is_err());
        }
    }

    #[test]
    fn resolves_xdg_path_and_default_home_path() {
        assert_eq!(
            config_path(Some(OsStr::new("/config")), None).unwrap(),
            PathBuf::from("/config/apple-watch-unlock.cfg")
        );
        assert_eq!(
            config_path(Some(OsStr::new("")), Some(OsStr::new("/home/test"))).unwrap(),
            PathBuf::from("/home/test/.config/apple-watch-unlock.cfg")
        );
        assert!(config_path(None, None).is_err());
    }
}
