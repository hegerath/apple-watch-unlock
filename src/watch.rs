use crate::config::WatchSettings;
use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;
use anyhow::{bail, Context, Result};
use std::time::Instant;

pub fn parse_irk(value: &str) -> Result<[u8; 16]> {
    let hex: String = value
        .trim()
        .chars()
        .filter(|c| *c != ' ' && *c != ':')
        .collect();
    if hex.len() != 32 || !hex.is_ascii() {
        bail!("IRK must contain exactly 16 bytes of hexadecimal data");
    }
    let mut key = [0; 16];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).context("Invalid IRK hex")?;
    }
    Ok(key)
}

pub fn is_my_watch(irk: &[u8; 16], address: &str) -> bool {
    let parts: Vec<_> = address.split(':').collect();
    if parts.len() != 6 || parts.iter().any(|part| part.len() != 2) {
        return false;
    }
    let mut mac = [0; 6];
    for (byte, part) in mac.iter_mut().zip(parts) {
        let Ok(value) = u8::from_str_radix(part, 16) else {
            return false;
        };
        *byte = value;
    }
    if mac[0] >> 6 != 0b01 {
        return false;
    }
    let mut block = aes::cipher::Block::<Aes128>::default();
    block[13..].copy_from_slice(&mac[..3]);
    Aes128::new(irk.into()).encrypt_block(&mut block);
    mac[3..] == block[13..]
}

// BlueZ's manufacturer data excludes the two-byte company identifier.
pub fn nearby_flags(mut data: &[u8]) -> Option<u8> {
    while data.len() >= 2 {
        let kind = data[0];
        let length = usize::from(data[1]);
        let payload = data.get(2..2 + length)?;
        if kind == 0x10 && (length == 5 || length == 6) {
            return payload.get(1).copied();
        }
        data = &data[2 + length..];
    }
    None
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Unlock,
    Lock,
}

#[derive(Default)]
pub struct WatchState {
    settings: WatchSettings,
    last_seen: Option<Instant>,
    leaving_since: Option<Instant>,
}

impl WatchState {
    pub fn new(settings: WatchSettings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    pub fn detection(
        &mut self,
        now: Instant,
        rssi: i16,
        flags: u8,
        locked: bool,
    ) -> Option<Action> {
        self.last_seen = Some(now);
        let unlocked_watch = flags & 0x80 != 0 && flags & 0x20 == 0;
        let on_wrist = flags & (0x80 | 0x20) != 0;
        if !on_wrist {
            self.leaving_since = None;
            return None;
        }
        if unlocked_watch && rssi >= self.settings.unlock_rssi {
            self.leaving_since = None;
            return locked.then_some(Action::Unlock);
        }
        if rssi < self.settings.lock_rssi {
            let since = *self.leaving_since.get_or_insert(now);
            if now.duration_since(since) >= self.settings.lock_grace && !locked {
                return Some(Action::Lock);
            }
        } else {
            self.leaving_since = None;
        }
        None
    }

    pub fn tick(&mut self, now: Instant) {
        if self
            .last_seen
            .is_some_and(|seen| now.duration_since(seen) >= self.settings.presence_timeout)
        {
            self.last_seen = None;
            self.leaving_since = None;
            tracing::info!(
                timeout_seconds = self.settings.presence_timeout.as_secs(),
                "Watch not seen; auto-lock monitoring paused"
            );
        }
    }

    pub fn reset(&mut self) {
        self.last_seen = None;
        self.leaving_since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    const LOCK_GRACE: Duration = Duration::from_secs(30);
    const PRESENCE_TIMEOUT: Duration = Duration::from_secs(60);

    #[test]
    fn applies_custom_thresholds_and_timing_after_wake_reset() {
        let now = Instant::now();
        let mut state = WatchState::new(WatchSettings {
            unlock_rssi: -60,
            lock_rssi: -70,
            lock_grace: Duration::from_secs(5),
            presence_timeout: Duration::from_secs(10),
        });
        assert_eq!(state.detection(now, -61, 0x80, true), None);
        assert_eq!(state.detection(now, -60, 0x80, true), Some(Action::Unlock));
        assert_eq!(state.detection(now, -70, 0x20, false), None);
        assert_eq!(state.detection(now, -71, 0x20, false), None);
        assert_eq!(
            state.detection(now + Duration::from_secs(4), -71, 0x20, false),
            None
        );
        assert_eq!(
            state.detection(now + Duration::from_secs(5), -71, 0x20, false),
            Some(Action::Lock)
        );
        state.tick(now + Duration::from_secs(15));
        assert_eq!(
            state.detection(now + Duration::from_secs(15), -71, 0x20, false),
            None
        );
        state.reset();
        assert_eq!(
            state.detection(now + Duration::from_secs(16), -61, 0x80, true),
            None
        );
        assert_eq!(
            state.detection(now + Duration::from_secs(16), -60, 0x80, true),
            Some(Action::Unlock)
        );
        assert_eq!(
            state.detection(now + Duration::from_secs(16), -71, 0x20, false),
            None
        );
        assert_eq!(
            state.detection(now + Duration::from_secs(21), -71, 0x20, false),
            Some(Action::Lock)
        );
    }

    #[test]
    fn irk_accepts_separators_but_rejects_invalid_input() {
        assert_eq!(
            parse_irk(" 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\n").unwrap(),
            parse_irk("00112233445566778899aabbccddeeff").unwrap()
        );
        for invalid in [
            "",
            "YOUR_IRK_HEX",
            "0011",
            "z0112233445566778899aabbccddeeff",
            "é".repeat(16).as_str(),
        ] {
            assert!(parse_irk(invalid).is_err());
        }
    }

    #[test]
    fn resolves_bluetooth_spec_address_vector() {
        // Bluetooth Core ah example, converted to the daemon's displayed-address byte order.
        let key = parse_irk("ec0234a357c8ad05341010a60a397d9b").unwrap();
        assert!(is_my_watch(&key, "70:81:94:0D:FB:AA"));
        assert!(!is_my_watch(&key, "70:81:94:0D:FB:AB"));
        assert!(!is_my_watch(&[0; 16], "70:81:94:0D:FB:AA"));
        for invalid in ["C0:81:94:0D:FB:AA", "70:81:94", "GG:81:94:0D:FB:AA"] {
            assert!(!is_my_watch(&key, invalid));
        }
    }

    #[test]
    fn parses_nearby_tlv_without_confusing_other_apple_messages() {
        assert_eq!(nearby_flags(&[0x10, 5, 1, 0x80, 0, 0, 0]), Some(0x80));
        assert_eq!(
            nearby_flags(&[2, 1, 7, 0x10, 6, 1, 0x20, 0, 0, 0, 0]),
            Some(0x20)
        );
        assert_eq!(nearby_flags(&[0x10, 5, 1, 0x80]), None);
        assert_eq!(nearby_flags(&[2, 5, 1, 0x80, 0, 0, 0]), None);
    }

    #[test]
    fn unlock_requires_proximity_unlocked_watch_and_locked_session() {
        let now = Instant::now();
        let mut state = WatchState::default();
        assert_eq!(state.detection(now, -80, 0x80, true), Some(Action::Unlock));
        for (rssi, flags, locked) in [
            (-81, 0x80, true),
            (-70, 0xa0, true),
            (-70, 0, true),
            (-70, 0x80, false),
        ] {
            assert_eq!(state.detection(now, rssi, flags, locked), None);
        }
    }

    #[test]
    fn locks_only_after_grace_and_cancels_on_return_or_off_wrist() {
        let now = Instant::now();
        let mut state = WatchState::default();
        assert_eq!(state.detection(now, -86, 0x20, false), None);
        assert_eq!(
            state.detection(now + Duration::from_secs(29), -86, 0x20, false),
            None
        );
        assert_eq!(
            state.detection(now + LOCK_GRACE, -86, 0x20, false),
            Some(Action::Lock)
        );
        state.detection(now + LOCK_GRACE, -85, 0x20, false);
        assert_eq!(state.detection(now + LOCK_GRACE, -86, 0x20, false), None);
        state.detection(now + LOCK_GRACE, -90, 0, false);
        assert_eq!(
            state.detection(now + Duration::from_secs(61), -86, 0x20, false),
            None
        );
    }

    #[test]
    fn absence_and_wake_do_not_lock_or_reuse_old_grace_period() {
        let now = Instant::now();
        let mut state = WatchState::default();
        state.detection(now, -90, 0x80, false);
        state.tick(now + PRESENCE_TIMEOUT);
        assert_eq!(
            state.detection(now + PRESENCE_TIMEOUT, -90, 0x80, false),
            None
        );
        state.reset();
        assert_eq!(
            state.detection(now + Duration::from_secs(120), -90, 0x80, false),
            None
        );
    }
}
