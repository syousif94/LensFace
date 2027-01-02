//! Wi-Fi: always bring up the setup hotspot first, then join the saved network if there is one.
//! A link that drops is rejoined at once, then at growing intervals. The hotspot goes away once the
//! face is on the saved network (unless it is set to stay) and whenever the screen sleeps.
//!
//! The hotspot is open (no password) and has the face's name: `LensFace-XXXX` from the MAC, until
//! the user calls it something else. Its DHCP server hands
//! out the hotspot's own address as DNS, so the captive-portal DNS in `dns.rs` catches every lookup.

use crate::state::{Cmd, NetCmd, Shared};
use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::ipv4::{self, Ipv4Addr, Mask, RouterConfiguration, Subnet};
use esp_idf_svc::netif::{EspNetif, IpEvent, NetifConfiguration, NetifStack};
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi, PmfConfiguration,
    ScanMethod, ScanSortMethod, WifiDriver, WifiEvent,
};
use face_core::AlertIcon;
use log::{info, warn};
use esp_idf_svc::sys::EspError;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub type Wifi = BlockingWifi<EspWifi<'static>>;
pub const AP_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 71, 1);

pub fn create(modem: Modem<'static>, sysloop: EspSystemEventLoop, nvs: EspDefaultNvsPartition) -> Result<Wifi> {
    let driver = WifiDriver::new(modem, sysloop.clone(), Some(nvs))?;
    let ap_conf = NetifConfiguration {
        ip_configuration: Some(ipv4::Configuration::Router(RouterConfiguration {
            subnet: Subnet { gateway: AP_IP, mask: Mask(24) },
            dhcp_enabled: true,
            dns: Some(AP_IP),
            secondary_dns: Some(AP_IP),
        })),
        ..NetifConfiguration::wifi_default_router()
    };
    let wifi = EspWifi::wrap_all(driver, EspNetif::new(NetifStack::Sta)?, EspNetif::new_with_conf(&ap_conf)?)?;
    Ok(BlockingWifi::wrap(wifi, sysloop)?)
}

/// The name a face has until it is given another.
fn default_name(wifi: &Wifi) -> String {
    let mac = wifi.wifi().ap_netif().get_mac().unwrap_or([0; 6]);
    format!("LensFace-{:02X}{:02X}", mac[4], mac[5])
}

/// Signal strength of the joined network. Only call once Wi-Fi has started.
pub fn sta_rssi() -> Option<i8> {
    use esp_idf_svc::sys::{esp_wifi_sta_get_ap_info, wifi_ap_record_t, ESP_OK};
    let mut ap = wifi_ap_record_t::default();
    (unsafe { esp_wifi_sta_get_ap_info(&mut ap) } == ESP_OK).then_some(ap.rssi)
}

fn ap_config(ssid: &str) -> AccessPointConfiguration {
    AccessPointConfiguration {
        ssid: ssid.try_into().unwrap_or_default(),
        auth_method: AuthMethod::None,
        channel: 6,
        max_connections: 4,
        ..Default::default()
    }
}

fn client_config(ssid: &str, pass: &str, channel: Option<u8>) -> ClientConfiguration {
    ClientConfiguration {
        ssid: ssid.try_into().unwrap_or_default(),
        password: pass.try_into().unwrap_or_default(),
        auth_method: if pass.is_empty() { AuthMethod::None } else { AuthMethod::WPA2Personal },
        // ESP-IDF's own default; WPA2/WPA3 routers time out auth for clients without PMF
        pmf_cfg: PmfConfiguration::Capable { required: false },
        // With the channel of the last join, start there and take the first match, which skips most of
        // a 2-3 s scan (the other channels are still tried if it has moved). Without one, look
        // everywhere for the strongest.
        channel,
        scan_method: if channel.is_some() { ScanMethod::FastScan } else { ScanMethod::CompleteScan(ScanSortMethod::Signal) },
        ..Default::default()
    }
}

/// Channel of the joined network.
fn sta_channel() -> Option<u8> {
    use esp_idf_svc::sys::{esp_wifi_sta_get_ap_info, wifi_ap_record_t, ESP_OK};
    let mut ap = wifi_ap_record_t::default();
    (unsafe { esp_wifi_sta_get_ap_info(&mut ap) } == ESP_OK).then_some(ap.primary)
}

/// Keep the joined network's channel for the next join.
fn remember_channel(shared: &Shared) {
    let Some(ch) = sta_channel() else { return };
    let changed = {
        let mut s = shared.settings.lock().unwrap();
        s.channel.replace(ch) != Some(ch)
    };
    if changed {
        if let Err(e) = shared.store.save_channel(ch) {
            warn!("can't save the Wi-Fi channel: {e}");
        }
    }
}

/// A join on the remembered channel that lands on a signal weaker than this is redone with a full
/// scan, in case a nearer access point of the same network is on another channel.
const WEAK_DBM: i8 = -72;
/// Seconds between tries to rejoin a network that dropped; the first try is immediate.
const RETRY_SECS: [u64; 5] = [3, 5, 10, 15, 30];
/// The same once those run out, while the screen is asleep.
const RETRY_ASLEEP_SECS: u64 = 60;
/// Offline for this long, the setup hotspot comes back.
const HOTSPOT_AFTER: Duration = Duration::from_secs(60);

/// Drops and failed joins reported by the driver, so a join can stop waiting as soon as one fails.
static DROPS: AtomicU32 = AtomicU32::new(0);
const JOIN_TIMEOUT: Duration = Duration::from_secs(15);

/// Join the configured network and wait for an address. Unlike `BlockingWifi::connect`, a refusal
/// ends the wait at once, not after the whole timeout.
fn join(w: &mut Wifi) -> Result<(), EspError> {
    // let the report of an earlier disconnect arrive first
    std::thread::sleep(Duration::from_millis(30));
    let drops = DROPS.load(Ordering::Acquire);
    let began = Instant::now();
    w.wifi_mut().connect()?;
    while !w.is_up()? {
        if DROPS.load(Ordering::Acquire) != drops || began.elapsed() > JOIN_TIMEOUT {
            return Err(EspError::from_infallible::<{ esp_idf_svc::sys::ESP_ERR_TIMEOUT }>());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Hotspot on or off, and how deeply the radio dozes, without touching the link to the saved network.
struct Radio {
    max_sleep: Option<bool>,
}

impl Radio {
    fn set(&mut self, shared: &Shared, hotspot: bool, asleep: bool) {
        use esp_idf_svc::sys::*;
        // the hotspot keeps the radio on all the time, so it can't stay while the face sleeps
        let ap = hotspot && !asleep;
        let mut n = shared.net.lock().unwrap();
        if n.ap_on != ap {
            let mode = if ap { wifi_mode_t_WIFI_MODE_APSTA } else { wifi_mode_t_WIFI_MODE_STA };
            match esp!(unsafe { esp_wifi_set_mode(mode) }) {
                Ok(()) => {
                    n.ap_on = ap;
                    info!("setup hotspot {}", if ap { "on" } else { "off" });
                }
                Err(e) => warn!("can't switch the hotspot: {e}"),
            }
        }
        drop(n);
        if self.max_sleep != Some(asleep) {
            // Awake: the radio wakes for every beacon the router marks. Asleep: for every third beacon
            // (ESP-IDF's default listen interval), about 0.3 s apart, which keeps the link for a
            // fraction of the power.
            let ps = if asleep { wifi_ps_type_t_WIFI_PS_MAX_MODEM } else { wifi_ps_type_t_WIFI_PS_MIN_MODEM };
            match esp!(unsafe { esp_wifi_set_ps(ps) }) {
                Ok(()) => self.max_sleep = Some(asleep),
                Err(e) => warn!("can't set Wi-Fi power saving: {e}"),
            }
        }
    }
}

/// Runs forever on its own thread: joins when asked, and rejoins as soon as the link drops.
pub fn spawn(wifi: Arc<Mutex<Wifi>>, shared: Arc<Shared>, sysloop: EspSystemEventLoop) -> Result<()> {
    let (tx, rx) = channel();
    *shared.net_tx.lock().unwrap() = Some(tx.clone());
    // The driver doesn't rejoin by itself; it reports the drop and this thread reacts at once.
    let t = tx.clone();
    let dropped = sysloop.subscribe::<WifiEvent, _>(move |e| {
        if matches!(e, WifiEvent::StaDisconnected(_)) {
            DROPS.fetch_add(1, Ordering::AcqRel);
            let _ = t.send(NetCmd::Dropped);
        }
    })?;
    let got_ip = sysloop.subscribe::<IpEvent, _>(move |e| {
        if matches!(e, IpEvent::DhcpIpAssigned(_)) {
            let _ = tx.send(NetCmd::GotIp);
        }
    })?;
    std::mem::forget((dropped, got_ip));
    let default = default_name(&wifi.lock().unwrap());
    {
        let mut n = shared.net.lock().unwrap();
        n.default_name = default;
        n.ap_ip = AP_IP.to_string();
    }
    shared.apply_name();
    std::thread::Builder::new().name("net".into()).stack_size(8192).spawn(move || {
        let mut first = true;
        let mut radio = Radio { max_sleep: None };
        loop {
            let (ssid, pass, hint) = {
                let s = shared.settings.lock().unwrap();
                (s.ssid.clone(), s.pass.clone(), s.channel)
            };
            // read each time round: the face may have been renamed
            let ap = shared.net.lock().unwrap().ap_ssid.clone();
            let mut online = bring_up(&wifi, &shared, &ap, &ssid, &pass, hint, first);
            first = false;
            if online {
                remember_channel(&shared);
            }
            // The hotspot stays as the way in after a failed join or a long time offline.
            let mut fallback = !online;
            let mut down_since = (!online).then(Instant::now);
            let mut tries = 0;
            let mut retry_at = (!online).then(|| Instant::now() + Duration::from_secs(RETRY_SECS[0]));

            loop {
                let asleep = shared.asleep.load(Ordering::Acquire);
                radio.set(&shared, ssid.is_empty() || fallback || shared.face_config().ap_always, asleep);
                let idle = Duration::from_secs(if asleep { 60 } else { 15 });
                let wait = retry_at.map_or(idle, |t| t.saturating_duration_since(Instant::now()).min(idle));
                match rx.recv_timeout(wait) {
                    Ok(NetCmd::Reconnect) => break,
                    Ok(NetCmd::Renamed) => {
                        // whoever renamed it is told so before the network goes away for a moment
                        std::thread::sleep(Duration::from_millis(600));
                        break;
                    }
                    Ok(NetCmd::SaveMemories) => {
                        let m = shared.settings.lock().unwrap().memories.clone();
                        if let Err(e) = shared.store.save_memories(&m) {
                            warn!("can't save memories: {e}");
                        }
                        continue;
                    }
                    Ok(NetCmd::SavePlanner) => {
                        let p = shared.settings.lock().unwrap().planner.clone();
                        if let Err(e) = shared.store.save_planner(&p) {
                            warn!("can't save the notes: {e}");
                        }
                        continue;
                    }
                    Ok(NetCmd::SaveZone) => {
                        let zone = shared.settings.lock().unwrap().zone;
                        if let Err(e) = zone.map_or(Ok(()), |z| shared.store.save_zone(z)) {
                            warn!("can't save the time zone: {e}");
                        }
                        continue;
                    }
                    Ok(NetCmd::SaveModels) => {
                        let models = shared.settings.lock().unwrap().models.clone();
                        if let Err(e) = shared.store.save_models(&models) {
                            warn!("can't save the voice: {e}");
                        }
                        continue;
                    }
                    Ok(NetCmd::Scan) => {
                        let list = scan(&wifi).unwrap_or_else(|e| {
                            warn!("scan failed: {e}");
                            Vec::new()
                        });
                        info!("scan: {} networks", list.len());
                        *shared.scan.lock().unwrap() = Some(list);
                        continue;
                    }
                    // the radio is set at the top of the loop
                    Ok(NetCmd::Power) => continue,
                    Ok(NetCmd::Dropped | NetCmd::GotIp) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if ssid.is_empty() {
                    continue;
                }
                let (linked, ip) = {
                    let w = wifi.lock().unwrap();
                    let up = w.is_up().unwrap_or(false);
                    (w.is_connected().unwrap_or(false), up.then(|| w.wifi().sta_netif().get_ip_info().map(|i| i.ip.to_string()).unwrap_or_default()))
                };
                if let Some(ip) = ip {
                    if !online {
                        online = true;
                        info!("back on {ssid}, ip {ip}");
                        remember_channel(&shared);
                        let failed = {
                            let mut n = shared.net.lock().unwrap();
                            n.sta_ip = Some(ip.clone());
                            n.error.take().is_some()
                        };
                        // replaces the "Can't join" alert, which otherwise stays up
                        if failed {
                            shared.push(Cmd::Alert(AlertIcon::Wifi, "Wi-Fi connected".into(), format!("http://{ip}"), Some(6.0)));
                        }
                    }
                    (fallback, down_since, tries, retry_at) = (false, None, 0, None);
                    continue;
                }
                if online {
                    online = false;
                    warn!("lost {ssid}");
                    shared.net.lock().unwrap().sta_ip = None;
                }
                if down_since.get_or_insert_with(Instant::now).elapsed() > HOTSPOT_AFTER {
                    fallback = true;
                }
                if linked {
                    // joined and waiting for an address; that arrives as an event
                    retry_at = None;
                } else if retry_at.map_or(true, |t| t <= Instant::now()) {
                    let secs = RETRY_SECS.get(tries).copied().unwrap_or(if asleep { RETRY_ASLEEP_SECS } else { RETRY_SECS[RETRY_SECS.len() - 1] });
                    tries += 1;
                    info!("rejoining {ssid}, try {tries}");
                    if let Err(e) = wifi.lock().unwrap().wifi_mut().connect() {
                        warn!("rejoin: {e}");
                    }
                    retry_at = Some(Instant::now() + Duration::from_secs(secs));
                }
            }
        }
    })?;
    Ok(())
}

/// Start the hotspot and, with a saved network, join it. Returns true when the face got an address.
fn bring_up(wifi: &Arc<Mutex<Wifi>>, shared: &Shared, ap: &str, ssid: &str, pass: &str, mut hint: Option<u8>, first: bool) -> bool {
    let mut w = wifi.lock().unwrap();
    let _ = w.disconnect();
    if ssid.is_empty() {
        // STA stays idle but enabled so the device can scan for networks
        let conf = Configuration::Mixed(ClientConfiguration::default(), ap_config(ap));
        if let Err(e) = w.set_configuration(&conf).and_then(|_| w.start()) {
            warn!("wifi start failed: {e}");
            shared.net.lock().unwrap().error = Some(format!("Wi-Fi start failed: {e}"));
            return false;
        }
    }
    {
        let mut n = shared.net.lock().unwrap();
        n.ap_on = true;
        n.sta_ssid = ssid.to_string();
        n.sta_ip = None;
        n.error = None;
    }
    if ssid.is_empty() {
        info!("no saved network; setup hotspot {ap} at {AP_IP}");
        shared.push(Cmd::Alert(AlertIcon::Wifi, "Set me up".into(), format!("Join Wi-Fi {ap}"), None));
        return false;
    }

    shared.net.lock().unwrap().connecting = true;
    if !first {
        shared.push(Cmd::Loading(format!("Joining {ssid}...")));
    }
    let began = Instant::now();
    let mut attempt = 1;
    let res = loop {
        let conf = Configuration::Mixed(client_config(ssid, pass, hint), ap_config(ap));
        let joined = w.set_configuration(&conf).and_then(|_| w.start()).and_then(|_| join(&mut w));
        match joined {
            Ok(()) if hint.is_some() && sta_rssi().is_some_and(|r| r < WEAK_DBM) => {
                info!("weak signal on channel {}; looking on every channel", hint.unwrap_or(0));
                hint = None;
                let _ = w.disconnect();
            }
            Ok(()) => break Ok(()),
            Err(e) if attempt == 3 => break Err(e),
            Err(e) => {
                warn!("join {ssid} attempt {attempt} failed: {e}");
                let _ = w.disconnect();
                attempt += 1;
            }
        }
    };
    shared.net.lock().unwrap().connecting = false;
    match res {
        Ok(()) => {
            let ip = w.wifi().sta_netif().get_ip_info().map(|i| i.ip.to_string()).unwrap_or_default();
            info!("connected to {ssid} in {:.1} s, ip {ip}", began.elapsed().as_secs_f32());
            shared.net.lock().unwrap().sta_ip = Some(ip.clone());
            shared.push(Cmd::Alert(AlertIcon::Wifi, "Wi-Fi connected".into(), format!("http://{ip}"), Some(6.0)));
            true
        }
        Err(e) => {
            warn!("connect to {ssid} failed: {e}");
            shared.net.lock().unwrap().error = Some(format!("Couldn't join {ssid}"));
            shared.push(Cmd::Alert(AlertIcon::Wifi, format!("Can't join {ssid}"), format!("Set up via {ap}"), None));
            false
        }
    }
}

/// Scan for networks (deduplicated by SSID, strongest first).
pub fn scan(wifi: &Arc<Mutex<Wifi>>) -> Result<Vec<(String, i8, bool)>> {
    let mut w = wifi.lock().unwrap();
    let mut list: Vec<(String, i8, bool)> = w
        .scan()?
        .into_iter()
        .filter(|a| !a.ssid.is_empty())
        .map(|a| (a.ssid.to_string(), a.signal_strength, !matches!(a.auth_method, Some(AuthMethod::None) | None)))
        .collect();
    list.sort_by(|a, b| b.1.cmp(&a.1));
    let mut seen = std::collections::HashSet::new();
    list.retain(|a| seen.insert(a.0.clone()));
    Ok(list)
}
