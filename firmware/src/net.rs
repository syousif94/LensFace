//! Wi-Fi: always bring up the setup hotspot first, then join the saved network if there is one.
//!
//! The hotspot is open (no password) and named `LensedFace-XXXX` from the MAC. Its DHCP server hands
//! out the hotspot's own address as DNS, so the captive-portal DNS in `dns.rs` catches every lookup.

use crate::state::{Cmd, NetCmd, Shared};
use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::ipv4::{self, Ipv4Addr, Mask, RouterConfiguration, Subnet};
use esp_idf_svc::netif::{EspNetif, NetifConfiguration, NetifStack};
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi, PmfConfiguration,
    ScanMethod, ScanSortMethod, WifiDriver,
};
use face_core::AlertIcon;
use log::{info, warn};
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

pub fn ap_ssid(wifi: &Wifi) -> String {
    let mac = wifi.wifi().ap_netif().get_mac().unwrap_or([0; 6]);
    format!("LensedFace-{:02X}{:02X}", mac[4], mac[5])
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

fn client_config(ssid: &str, pass: &str) -> ClientConfiguration {
    ClientConfiguration {
        ssid: ssid.try_into().unwrap_or_default(),
        password: pass.try_into().unwrap_or_default(),
        auth_method: if pass.is_empty() { AuthMethod::None } else { AuthMethod::WPA2Personal },
        // ESP-IDF's own default; WPA2/WPA3 routers time out auth for clients without PMF
        pmf_cfg: PmfConfiguration::Capable { required: false },
        scan_method: ScanMethod::CompleteScan(ScanSortMethod::Signal),
        ..Default::default()
    }
}

/// Runs forever on its own thread: (re)connects when asked and when the link drops.
pub fn spawn(wifi: Arc<Mutex<Wifi>>, shared: Arc<Shared>) -> Result<()> {
    let (tx, rx) = channel();
    *shared.net_tx.lock().unwrap() = Some(tx);
    let ap = ap_ssid(&wifi.lock().unwrap());
    {
        let mut n = shared.net.lock().unwrap();
        n.ap_ssid = ap.clone();
        n.ap_ip = AP_IP.to_string();
    }
    std::thread::Builder::new().name("net".into()).stack_size(8192).spawn(move || {
        let mut first = true;
        loop {
            let (ssid, pass) = {
                let s = shared.settings.lock().unwrap();
                (s.ssid.clone(), s.pass.clone())
            };
            let ap_always = shared.face_config().ap_always;
            let connected = bring_up(&wifi, &shared, &ap, &ssid, &pass, first);
            first = false;

            // Optionally drop the hotspot once we're on the home network.
            if connected && !ap_always {
                let mut w = wifi.lock().unwrap();
                if w.set_configuration(&Configuration::Client(client_config(&ssid, &pass))).is_ok() {
                    let _ = w.start();
                    let _ = w.connect().and_then(|_| w.wait_netif_up());
                    shared.net.lock().unwrap().ap_on = false;
                }
            }

            // Wait for a request to reconnect, or check the link every 15 s.
            let mut down_since: Option<Instant> = None;
            loop {
                match rx.recv_timeout(Duration::from_secs(15)) {
                    Ok(NetCmd::Reconnect) => break,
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
                    Ok(NetCmd::Scan) => {
                        let list = scan(&wifi).unwrap_or_else(|e| {
                            warn!("scan failed: {e}");
                            Vec::new()
                        });
                        info!("scan: {} networks", list.len());
                        *shared.scan.lock().unwrap() = Some(list);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if ssid.is_empty() {
                    continue;
                }
                let up = wifi.lock().unwrap().is_connected().unwrap_or(false);
                if up {
                    down_since = None;
                    crate::ota::auto(&shared);
                } else {
                    shared.net.lock().unwrap().sta_ip = None;
                    let since = *down_since.get_or_insert_with(Instant::now);
                    // after a minute offline, retry (and bring the hotspot back if it was off)
                    if since.elapsed() > Duration::from_secs(60) {
                        break;
                    }
                }
            }
        }
    })?;
    Ok(())
}

/// Start AP (+ STA if credentials exist) and try to connect. Returns true when the STA got an IP.
fn bring_up(wifi: &Arc<Mutex<Wifi>>, shared: &Shared, ap: &str, ssid: &str, pass: &str, first: bool) -> bool {
    let mut w = wifi.lock().unwrap();
    let _ = w.disconnect();
    let conf = if ssid.is_empty() {
        // STA stays idle but enabled so the device can scan for networks
        Configuration::Mixed(ClientConfiguration::default(), ap_config(ap))
    } else {
        Configuration::Mixed(client_config(ssid, pass), ap_config(ap))
    };
    if let Err(e) = w.set_configuration(&conf).and_then(|_| w.start()) {
        warn!("wifi start failed: {e}");
        shared.net.lock().unwrap().error = Some(format!("Wi-Fi start failed: {e}"));
        return false;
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
    let mut res = Ok(());
    for attempt in 1..=3 {
        res = w.connect().and_then(|_| w.wait_netif_up());
        match &res {
            Ok(()) => break,
            Err(e) => {
                warn!("join {ssid} attempt {attempt} failed: {e}");
                let _ = w.disconnect();
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    shared.net.lock().unwrap().connecting = false;
    match res {
        Ok(()) => {
            let ip = w.wifi().sta_netif().get_ip_info().map(|i| i.ip.to_string()).unwrap_or_default();
            info!("connected to {ssid}, ip {ip}");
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
