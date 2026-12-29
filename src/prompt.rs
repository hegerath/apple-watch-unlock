use anyhow::{bail, Context, Result};
use rustix::time::{clock_gettime, ClockId};
use std::time::{Duration, Instant};
use tracing::{info, warn};
use zbus::{Connection, Proxy};

const SHELL: &str = "org.gnome.Shell";
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct PromptGate {
    connection: Option<Connection>,
    unavailable: bool,
}

impl PromptGate {
    pub async fn unlock(&mut self, session_path: &str, observation: Instant) -> Result<bool> {
        let clock = clock_gettime(ClockId::Monotonic);
        let micros = u64::try_from(clock.tv_sec)?
            .checked_mul(1_000_000)
            .and_then(|seconds| {
                u64::try_from(clock.tv_nsec)
                    .ok()
                    .and_then(|nanos| seconds.checked_add(nanos / 1_000))
            })
            .context("Monotonic clock overflow")?;
        let seen = micros
            .checked_sub(u64::try_from(observation.elapsed().as_micros())?)
            .context("Watch observation predates monotonic clock")?;
        let result = tokio::time::timeout(TIMEOUT, async {
            if self.connection.is_none() {
                self.connection = Some(Connection::session().await?);
            }
            let connection = self
                .connection
                .as_ref()
                .context("Session bus unavailable")?;
            request(connection, session_path, seen).await
        })
        .await
        .context("GNOME unlock request timed out")
        .and_then(|result| result);

        match result {
            Ok(unlocked) => {
                if self.unavailable {
                    info!("GNOME unlock integration restored");
                    self.unavailable = false;
                }
                Ok(unlocked)
            }
            Err(error) => {
                if !self.unavailable {
                    warn!(%error, "GNOME unlock integration unavailable; Watch unlocking paused");
                    self.unavailable = true;
                }
                self.connection = None;
                Ok(false)
            }
        }
    }
}

async fn request(connection: &Connection, session_path: &str, seen: u64) -> Result<bool> {
    let bus = Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .await?;
    let owner: String = bus.call("GetNameOwner", &(SHELL,)).await?;
    let owner_uid: u32 = bus
        .call("GetConnectionUnixUser", &(owner.as_str(),))
        .await?;
    if owner_uid != rustix::process::getuid().as_raw() {
        bail!("GNOME Shell belongs to a different user");
    }
    let prompt = Proxy::new(
        connection,
        owner.as_str(),
        "/org/watchunlock/Prompt",
        "org.watchunlock.Prompt1",
    )
    .await?;
    Ok(prompt.call("RequestUnlock", &(session_path, seen)).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::sync::{Arc, Mutex};

    struct TestBus(std::process::Child);

    impl Drop for TestBus {
        fn drop(&mut self) {
            self.0.kill().expect("Failed to terminate private test bus");
            self.0.wait().expect("Failed to reap private test bus");
        }
    }

    struct MockPrompt(Arc<Mutex<Vec<(String, u64)>>>);

    #[zbus::interface(name = "org.watchunlock.Prompt1")]
    impl MockPrompt {
        fn request_unlock(&self, path: String, seen: u64) -> bool {
            self.0.lock().unwrap().push((path.clone(), seen));
            path == "/session/own"
        }
    }

    #[tokio::test]
    async fn request_uses_shell_owner_and_preserves_session_and_observation() {
        let mut bus = TestBus(
            std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("Tests require dbus-daemon"),
        );
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let server = zbus::connection::Builder::address(address.trim())
            .unwrap()
            .name(SHELL)
            .unwrap()
            .serve_at("/org/watchunlock/Prompt", MockPrompt(calls.clone()))
            .unwrap()
            .build()
            .await
            .unwrap();
        let client = zbus::connection::Builder::address(address.trim())
            .unwrap()
            .build()
            .await
            .unwrap();

        assert!(request(&client, "/session/own", 123).await.unwrap());
        assert!(!request(&client, "/session/other", 456).await.unwrap());
        assert_eq!(
            *calls.lock().unwrap(),
            vec![("/session/own".into(), 123), ("/session/other".into(), 456)]
        );
        drop(server);
        assert!(request(&client, "/session/own", 789).await.is_err());
    }
}
