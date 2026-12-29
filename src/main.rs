mod config;
mod prompt;
mod watch;

use anyhow::{bail, Context, Result};
use config::Config;
use futures_util::StreamExt;
use prompt::PromptGate;
use std::{
    collections::HashMap,
    env,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, time};
use tracing::{error, info, warn};
use watch::{Action, WatchState};
use zbus::{
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
    Connection, MatchRule, MessageStream, Proxy,
};

const DEVICE: &str = "org.bluez.Device1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const FRESH_RSSI: Duration = Duration::from_secs(5);
type Properties = HashMap<String, OwnedValue>;
type SessionEntry = (String, u32, String, String, OwnedObjectPath);

struct DetectionState {
    watch: WatchState,
    prompt: PromptGate,
}

fn eligible_session(
    owner: u32,
    uid: u32,
    seat: &str,
    active: bool,
    class: &str,
    kind: &str,
) -> bool {
    owner == uid
        && !seat.is_empty()
        && active
        && class == "user"
        && matches!(kind, "wayland" | "x11")
}

async fn session_proxy<'a>(connection: &'a Connection, path: &'a str) -> Result<Proxy<'a>> {
    Ok(Proxy::new(
        connection,
        "org.freedesktop.login1",
        path,
        "org.freedesktop.login1.Session",
    )
    .await?)
}

async fn active_session(
    connection: &Connection,
    uid: u32,
) -> Result<Option<(String, OwnedObjectPath)>> {
    let manager = Proxy::new(
        connection,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let sessions: Vec<SessionEntry> = manager.call("ListSessions", &()).await?;
    for (id, owner, _, seat, path) in sessions {
        if owner != uid || seat.is_empty() {
            continue;
        }
        let session = session_proxy(connection, path.as_str()).await?;
        let active: bool = session.get_property("Active").await?;
        let class: String = session.get_property("Class").await?;
        let kind: String = session.get_property("Type").await?;
        if eligible_session(owner, uid, &seat, active, &class, &kind) {
            return Ok(Some((id, path)));
        }
    }
    Ok(None)
}

async fn apply_detection(
    connection: &Connection,
    state: &mut DetectionState,
    rssi: i16,
    flags: u8,
    rssi_seen: Instant,
    advertisement_seen: Instant,
) -> Result<()> {
    let Some((id, path)) = active_session(connection, rustix::process::getuid().as_raw()).await?
    else {
        return Ok(());
    };
    let session = session_proxy(connection, path.as_str()).await?;
    let locked = session.get_property("LockedHint").await?;
    if let Some(action) = state.watch.detection(Instant::now(), rssi, flags, locked) {
        if action == Action::Unlock {
            let now = Instant::now();
            let age = now
                .duration_since(rssi_seen)
                .max(now.duration_since(advertisement_seen));
            if age > FRESH_RSSI {
                return Ok(());
            }
            if state
                .prompt
                .unlock(path.as_str(), rssi_seen.min(advertisement_seen))
                .await?
            {
                info!(session = id, rssi, ?action, "GNOME unlock requested");
            }
            return Ok(());
        }
        let verb = match action {
            Action::Unlock => "Unlock",
            Action::Lock => "Lock",
        };
        session
            .call::<_, _, ()>(verb, &())
            .await
            .context("Cannot lock/unlock own session; check logind/Polkit policy")?;
        info!(session = id, rssi, ?action, "Session command succeeded");
    }
    Ok(())
}

async fn signal_stream(connection: &Connection, rule: MatchRule<'static>) -> Result<MessageStream> {
    Ok(MessageStream::for_match_rule(rule, connection, Some(256)).await?)
}

async fn resume_events(connection: Connection, tx: mpsc::Sender<&'static str>) -> Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.login1")?
        .path("/org/freedesktop/login1")?
        .interface("org.freedesktop.login1.Manager")?
        .member("PrepareForSleep")?
        .build();
    let mut stream = signal_stream(&connection, rule).await?;
    while let Some(message) = stream.next().await {
        let sleeping: bool = message?.body().deserialize()?;
        if !sleeping {
            tx.send("system resume").await?;
        }
    }
    bail!("logind resume signal stream ended")
}

async fn gnome_display_events(
    connection: &Connection,
    tx: &mpsc::Sender<&'static str>,
) -> Result<()> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.gnome.Mutter.DisplayConfig")?
        .path("/org/gnome/Mutter/DisplayConfig")?
        .interface(PROPERTIES)?
        .member("PropertiesChanged")?
        .build();
    let mut stream = signal_stream(connection, rule).await?;
    let display = Proxy::new(
        connection,
        "org.gnome.Mutter.DisplayConfig",
        "/org/gnome/Mutter/DisplayConfig",
        "org.gnome.Mutter.DisplayConfig",
    )
    .await?;
    let _: i32 = display.get_property("PowerSaveMode").await?;
    info!("Watching GNOME display power changes");
    while let Some(message) = stream.next().await {
        let message = message?;
        let (interface, changed, invalidated): (String, Properties, Vec<String>) =
            message.body().deserialize()?;
        if interface != "org.gnome.Mutter.DisplayConfig" {
            continue;
        }
        let mode = if invalidated.iter().any(|name| name == "PowerSaveMode") {
            Some(display.get_property::<i32>("PowerSaveMode").await?)
        } else {
            changed
                .get("PowerSaveMode")
                .and_then(|v| i32::try_from(v).ok())
        };
        if mode == Some(0) {
            tx.send("GNOME screen activated").await?;
        }
    }
    bail!("GNOME display signal stream ended")
}

async fn gnome_events(tx: mpsc::Sender<&'static str>) {
    loop {
        let result = async {
            let connection = Connection::session().await?;
            gnome_display_events(&connection, &tx).await
        }
        .await;
        if let Err(error) = result {
            warn!(%error, "GNOME wake monitoring unavailable; retrying in 5s (continuous scan remains active)");
        }
        time::sleep(Duration::from_secs(5)).await;
    }
}

#[derive(Default)]
struct DeviceReport {
    rssi: Option<(i16, Instant)>,
}

impl DeviceReport {
    fn update(
        &mut self,
        changed: &Properties,
        invalidated: &[String],
        now: Instant,
    ) -> Option<(i16, u8, Instant)> {
        if invalidated.iter().any(|name| name == "RSSI") {
            self.rssi = None;
        }
        if let Some(value) = changed.get("RSSI") {
            self.rssi = i16::try_from(value)
                .ok()
                .filter(|rssi| (-127..=20).contains(rssi))
                .map(|rssi| (rssi, now));
        }
        // Never unlock from cached manufacturer data or an old RSSI observation.
        let manufacturer = changed.get("ManufacturerData")?;
        let data: HashMap<u16, Vec<u8>> = manufacturer.try_clone().ok()?.try_into().ok()?;
        let flags = watch::nearby_flags(data.get(&0x004c)?)?;
        let (rssi, seen) = self.rssi?;
        (now.duration_since(seen) <= FRESH_RSSI).then_some((rssi, flags, seen))
    }
}

async fn handle_report(
    connection: &Connection,
    path: &str,
    properties: &Properties,
    invalidated: &[String],
    irk: &[u8; 16],
    reports: &mut HashMap<String, DeviceReport>,
    state: &mut DetectionState,
) -> Result<()> {
    let Some(address) = path
        .rsplit('/')
        .next()
        .and_then(|part| part.strip_prefix("dev_"))
    else {
        return Ok(());
    };
    if !watch::is_my_watch(irk, &address.replace('_', ":")) {
        return Ok(());
    }
    let now = Instant::now();
    if let Some((rssi, flags, seen)) =
        reports
            .entry(path.to_owned())
            .or_default()
            .update(properties, invalidated, now)
    {
        apply_detection(connection, state, rssi, flags, seen, now).await?;
    }
    Ok(())
}

async fn run(config: Config) -> Result<()> {
    let connection = Connection::system().await?;
    let hci = env::var("APPLE_WATCH_UNLOCK_ADAPTER").unwrap_or_else(|_| "hci0".to_owned());
    if !hci.starts_with("hci")
        || hci.len() <= 3
        || !hci[3..].bytes().all(|byte| byte.is_ascii_digit())
    {
        bail!("APPLE_WATCH_UNLOCK_ADAPTER must be an adapter name such as hci0");
    }
    let path = format!("/org/bluez/{hci}");
    let adapter = Proxy::new(
        &connection,
        "org.bluez",
        path.as_str(),
        "org.bluez.Adapter1",
    )
    .await?;
    if !adapter.get_property::<bool>("Powered").await? {
        bail!("Bluetooth adapter {hci} is powered off");
    }
    let changes_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.bluez")?
        .path_namespace(path.as_str())?
        .interface(PROPERTIES)?
        .member("PropertiesChanged")?
        .build()
        .to_owned();
    let added_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.bluez")?
        .interface("org.freedesktop.DBus.ObjectManager")?
        .member("InterfacesAdded")?
        .build();
    let mut changes = signal_stream(&connection, changes_rule).await?;
    let mut added = signal_stream(&connection, added_rule).await?;
    let filter = HashMap::from([
        ("Transport", Value::from("le")),
        ("DuplicateData", Value::from(true)),
        // A proximity filter disables BlueZ RSSI delta suppression.
        ("RSSI", Value::from(-127i16)),
    ]);
    adapter
        .call::<_, _, ()>("SetDiscoveryFilter", &(filter,))
        .await?;
    adapter.call::<_, _, ()>("StartDiscovery", &()).await?;
    info!(
        adapter = hci,
        unlock_rssi = config.settings.unlock_rssi,
        lock_rssi = config.settings.lock_rssi,
        lock_grace_seconds = config.settings.lock_grace.as_secs(),
        presence_timeout_seconds = config.settings.presence_timeout.as_secs(),
        "Rust daemon started; continuous LE discovery active"
    );

    let (tx, mut wake) = mpsc::channel(8);
    let mut resume = tokio::spawn(resume_events(connection.clone(), tx.clone()));
    let gnome = tokio::spawn(gnome_events(tx));
    let mut reports = HashMap::new();
    let mut state = DetectionState {
        watch: WatchState::new(config.settings),
        prompt: PromptGate::default(),
    };
    let mut last_wake: Option<Instant> = None;
    let mut tick = time::interval(Duration::from_secs(1));
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let result = async {
        loop {
            tokio::select! {
                message = changes.next() => {
                    let message = message.context("BlueZ property stream ended")??;
                    let (interface, properties, invalidated): (String, Properties, Vec<String>) = message.body().deserialize()?;
                    if interface == DEVICE {
                        if let Some(device_path) = message.header().path() {
                            if let Err(error) = handle_report(&connection, device_path.as_str(), &properties, &invalidated, &config.irk, &mut reports, &mut state).await {
                                error!(%error, "Failed to handle Watch detection");
                            }
                        }
                    }
                }
                message = added.next() => {
                    let message = message.context("BlueZ object stream ended")??;
                    let (device_path, interfaces): (OwnedObjectPath, HashMap<String, Properties>) = message.body().deserialize()?;
                    if device_path.as_str().starts_with(&format!("{path}/")) {
                        if let Some(properties) = interfaces.get(DEVICE) {
                            if let Err(error) = handle_report(&connection, device_path.as_str(), properties, &[], &config.irk, &mut reports, &mut state).await {
                                error!(%error, "Failed to handle new Watch advertisement");
                            }
                        }
                    }
                }
                Some(reason) = wake.recv() => {
                    let now = Instant::now();
                    if last_wake.is_some_and(|last| now.duration_since(last) < Duration::from_secs(2)) {
                        continue;
                    }
                    last_wake = Some(now);
                    reports.clear();
                    state.watch.reset();
                    info!(reason, "Refreshing LE discovery; waiting for a fresh Watch advertisement");
                    if let Err(error) = adapter.call::<_, _, ()>("StopDiscovery", &()).await {
                        warn!(%error, "Could not stop discovery after wake; attempting to start it again");
                    }
                    adapter.call::<_, _, ()>("StartDiscovery", &()).await?;
                }
                _ = tick.tick() => {
                    state.watch.tick(Instant::now());
                }
                result = &mut resume => {
                    result.context("logind wake monitor panicked")??;
                    bail!("logind wake monitor stopped");
                }
                result = tokio::signal::ctrl_c() => {
                    result?;
                    break;
                }
                _ = terminate.recv() => break,
            }
        }
        Ok::<_, anyhow::Error>(())
    }.await;
    resume.abort();
    gnome.abort();
    if let Err(error) = adapter.call::<_, _, ()>("StopDiscovery", &()).await {
        warn!(%error, "Failed to stop owned discovery session");
    }
    result
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
    if env::args().len() != 1 {
        bail!("Usage: apple-watch-unlock (no arguments)");
    }
    if rustix::process::getuid().is_root() {
        bail!("Run as the logged-in user, not root");
    }
    run(Config::load()?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    struct TestBus(std::process::Child);

    impl Drop for TestBus {
        fn drop(&mut self) {
            self.0.kill().expect("Failed to terminate private test bus");
            self.0.wait().expect("Failed to reap private test bus");
        }
    }

    struct MockDisplay;

    #[zbus::interface(name = "org.gnome.Mutter.DisplayConfig")]
    impl MockDisplay {
        #[zbus(property)]
        fn power_save_mode(&self) -> i32 {
            0
        }
    }

    #[tokio::test]
    async fn wake_monitors_handle_screen_on_invalidation_and_resume() {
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
        let server = zbus::connection::Builder::address(address.trim())
            .unwrap()
            .name("org.gnome.Mutter.DisplayConfig")
            .unwrap()
            .name("org.freedesktop.login1")
            .unwrap()
            .serve_at("/org/gnome/Mutter/DisplayConfig", MockDisplay)
            .unwrap()
            .build()
            .await
            .unwrap();
        let client = zbus::connection::Builder::address(address.trim())
            .unwrap()
            .build()
            .await
            .unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let monitor = tokio::spawn({
            let client = client.clone();
            let tx = tx.clone();
            async move { gnome_display_events(&client, &tx).await }
        });
        let resume = tokio::spawn(resume_events(client, tx));

        // Wait until AddMatch has registered both subscriptions, without timing assumptions.
        let debug = Proxy::new(
            &server,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus.Debug.Stats",
        )
        .await
        .unwrap();
        time::timeout(Duration::from_secs(3), async {
            loop {
                let rules: HashMap<String, Vec<String>> =
                    debug.call("GetAllMatchRules", &()).await.unwrap();
                let rules: Vec<_> = rules.values().flatten().collect();
                if rules.iter().any(|rule| rule.contains("PrepareForSleep"))
                    && rules.iter().any(|rule| {
                        rule.contains("org.gnome.Mutter.DisplayConfig")
                            && rule.contains("PropertiesChanged")
                    })
                {
                    break;
                }
                time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        for mode in [-1i32, 3] {
            server
                .emit_signal(
                    None::<&str>,
                    "/org/gnome/Mutter/DisplayConfig",
                    PROPERTIES,
                    "PropertiesChanged",
                    &(
                        "org.gnome.Mutter.DisplayConfig",
                        Properties::from([("PowerSaveMode".into(), mode.into())]),
                        Vec::<String>::new(),
                    ),
                )
                .await
                .unwrap();
        }
        server
            .emit_signal(
                None::<&str>,
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "PrepareForSleep",
                &(true,),
            )
            .await
            .unwrap();
        assert!(time::timeout(Duration::from_millis(100), rx.recv())
            .await
            .is_err());

        server
            .emit_signal(
                None::<&str>,
                "/org/gnome/Mutter/DisplayConfig",
                PROPERTIES,
                "PropertiesChanged",
                &(
                    "org.gnome.Mutter.DisplayConfig",
                    Properties::from([("PowerSaveMode".into(), 0i32.into())]),
                    Vec::<String>::new(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(
            time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap(),
            Some("GNOME screen activated")
        );
        server
            .emit_signal(
                None::<&str>,
                "/org/gnome/Mutter/DisplayConfig",
                PROPERTIES,
                "PropertiesChanged",
                &(
                    "org.gnome.Mutter.DisplayConfig",
                    Properties::new(),
                    vec!["PowerSaveMode"],
                ),
            )
            .await
            .unwrap();
        assert_eq!(
            time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap(),
            Some("GNOME screen activated")
        );
        server
            .emit_signal(
                None::<&str>,
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "PrepareForSleep",
                &(false,),
            )
            .await
            .unwrap();
        assert_eq!(
            time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap(),
            Some("system resume")
        );
        monitor.abort();
        resume.abort();
    }

    fn advertisement(rssi: Option<i16>, flags: u8) -> Properties {
        let data = HashMap::from([(0x004cu16, vec![0x10u8, 5, 1, flags, 0, 0, 0])]);
        let mut properties = Properties::from([(
            "ManufacturerData".into(),
            Value::from(data).try_into().unwrap(),
        )]);
        if let Some(rssi) = rssi {
            properties.insert("RSSI".into(), OwnedValue::from(rssi));
        }
        properties
    }

    #[test]
    fn reports_require_fresh_rssi_and_fresh_manufacturer_data() {
        let now = Instant::now();
        let mut report = DeviceReport::default();
        assert_eq!(report.update(&advertisement(None, 0x80), &[], now), None);
        assert_eq!(
            report.update(&advertisement(Some(-70), 0x80), &[], now),
            Some((-70, 0x80, now))
        );
        assert_eq!(
            report.update(
                &Properties::from([("RSSI".into(), OwnedValue::from(-70i16))]),
                &[],
                now
            ),
            None
        );
        assert_eq!(
            report.update(
                &advertisement(None, 0x80),
                &[],
                now + Duration::from_secs(6)
            ),
            None
        );
        assert_eq!(
            report.update(
                &advertisement(None, 0x80),
                &["RSSI".into()],
                now + Duration::from_secs(6)
            ),
            None
        );
        assert_eq!(
            report.update(
                &advertisement(Some(127), 0x80),
                &[],
                now + Duration::from_secs(7)
            ),
            None
        );
    }
}
#[test]
fn selects_only_own_active_graphical_user_session() {
    assert!(eligible_session(
        1000, 1000, "seat0", true, "user", "wayland"
    ));
    assert!(eligible_session(1000, 1000, "seat0", true, "user", "x11"));
    for (owner, seat, active, class, kind) in [
        (1001, "seat0", true, "user", "wayland"),
        (1000, "seat0", false, "user", "wayland"),
        (1000, "", true, "user", "wayland"),
        (1000, "seat0", true, "greeter", "wayland"),
        (1000, "seat0", true, "user", "tty"),
    ] {
        assert!(!eligible_session(owner, 1000, seat, active, class, kind));
    }
}
