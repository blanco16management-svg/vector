//! Network: adapters, ping, DNS, adapter tuning, and what is paused while a game runs.
use super::{
    backup, hw, power,
    reg::{self, Value},
    shell::{powershell, quote, run},
    svc,
};
use crate::settings::Settings;
use anyhow::{Context, Result, bail, ensure};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, HANDLE},
        NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp, WiFi::*},
        Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN, SOCKET_ADDRESS},
    },
    core::{GUID, PWSTR},
};

const INTERFACES: &str = r"HKLM\SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces";
const QUICK: Duration = Duration::from_secs(20);

// ---------- Adapters ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Adapter {
    /// "{GUID}", as in the registry.
    pub id: String,
    pub name: String,
    /// "Wi-Fi", "Ethernet" or "Mobile".
    pub kind: &'static str,
    pub speed_mbps: u32,
    pub gateway: String,
    pub dns: Vec<String>,
    pub ssid: Option<String>,
    pub signal: Option<u8>,
}

impl Adapter {
    fn wifi(&self) -> bool {
        self.kind == "Wi-Fi"
    }
}

/// Connected adapters with an internet gateway, without VPNs and virtual machines. Wi-Fi name and signal included.
pub fn adapters() -> Vec<Adapter> {
    let mut list = active();
    if list.iter().any(Adapter::wifi) {
        with_wlan(|h| {
            for a in list.iter_mut().filter(|a| a.wifi()) {
                if let Some(id) = guid(&a.id) {
                    (a.ssid, a.signal) = wifi_status(h, &id);
                }
            }
        });
    }
    list
}

pub(crate) fn active() -> Vec<Adapter> {
    const WIFI: u32 = 71;
    const MOBILE: [u32; 2] = [243, 244];
    const SKIP: [u32; 2] = [24, 131]; // loopback, tunnel
    const VIRTUAL: [&str; 10] = ["virtualbox", "vmware", "hyper-v", "virtual", "vpn", "tap-", "wintun", "wireguard", "loopback", "bluetooth"];
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut len = 16 * 1024u32;
    let mut buf: Vec<u64>;
    loop {
        buf = vec![0; (len as usize).div_ceil(8)];
        match unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(buf.as_mut_ptr() as _), &mut len) } {
            r if r == ERROR_SUCCESS.0 => break,
            r if r == ERROR_BUFFER_OVERFLOW.0 => continue,
            _ => return vec![],
        }
    }
    let mut list = vec![];
    let mut next = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // SAFETY: Windows filled `buf` with a linked list that stays valid as long as `buf` does.
    while let Some(a) = unsafe { next.as_ref() } {
        next = a.Next;
        let text = |p: PWSTR| if p.is_null() { String::new() } else { unsafe { p.to_string() }.unwrap_or_default() };
        let description = text(a.Description).to_lowercase();
        if a.OperStatus != IfOperStatusUp || SKIP.contains(&a.IfType) || VIRTUAL.iter().any(|v| description.contains(v)) {
            continue;
        }
        let mut gateway = None;
        let mut g = a.FirstGatewayAddress;
        while let (None, Some(x)) = (gateway, unsafe { g.as_ref() }) {
            gateway = ipv4(&x.Address);
            g = x.Next;
        }
        let Some(gateway) = gateway else { continue };
        let mut dns = vec![];
        let mut d = a.FirstDnsServerAddress;
        while let Some(x) = unsafe { d.as_ref() } {
            dns.extend(ipv4(&x.Address).map(|ip| ip.to_string()));
            d = x.Next;
        }
        list.push(Adapter {
            id: unsafe { a.AdapterName.to_string() }.unwrap_or_default(),
            name: text(a.FriendlyName),
            kind: if a.IfType == WIFI { "Wi-Fi" } else if MOBILE.contains(&a.IfType) { "Mobile" } else { "Ethernet" },
            speed_mbps: if a.TransmitLinkSpeed == u64::MAX { 0 } else { (a.TransmitLinkSpeed / 1_000_000) as u32 },
            gateway: gateway.to_string(),
            dns,
            ssid: None,
            signal: None,
        });
    }
    list
}

fn ipv4(a: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    let s = unsafe { a.lpSockaddr.as_ref() }?;
    // SAFETY: the family says this is an IPv4 address.
    (s.sa_family == AF_INET).then(|| Ipv4Addr::from(unsafe { (*(a.lpSockaddr as *const SOCKADDR_IN)).sin_addr.S_un.S_addr }.to_ne_bytes()))
}

fn guid(id: &str) -> Option<GUID> {
    GUID::try_from(id.trim_matches(['{', '}'])).ok()
}

// ---------- Wi-Fi ----------

fn with_wlan<T>(f: impl FnOnce(HANDLE) -> T) -> Option<T> {
    let h = open_wlan()?;
    let r = f(h);
    unsafe { WlanCloseHandle(h, None) };
    Some(r)
}

fn open_wlan() -> Option<HANDLE> {
    let (mut version, mut h) = (0, HANDLE::default());
    (unsafe { WlanOpenHandle(2, None, &mut version, &mut h) } == 0).then_some(h)
}

fn wlan_interfaces(h: HANDLE) -> Vec<GUID> {
    let mut p = std::ptr::null_mut();
    if unsafe { WlanEnumInterfaces(h, None, &mut p) } != 0 || p.is_null() {
        return vec![];
    }
    unsafe {
        let first = &raw const (*p).InterfaceInfo as *const WLAN_INTERFACE_INFO;
        let list = (0..(*p).dwNumberOfItems as usize).map(|i| (*first.add(i)).InterfaceGuid).collect();
        WlanFreeMemory(p as _);
        list
    }
}

fn wlan_query<T: Copy>(h: HANDLE, id: &GUID, what: WLAN_INTF_OPCODE) -> Option<T> {
    let (mut size, mut p) = (0, std::ptr::null_mut());
    if unsafe { WlanQueryInterface(h, id, what, None, &mut size, &mut p, None) } != 0 || p.is_null() {
        return None;
    }
    unsafe {
        let v = (size as usize >= size_of::<T>()).then(|| *(p as *const T));
        WlanFreeMemory(p);
        v
    }
}

/// Windows 11 24H2 hides the network name when location is off. The signal strength still works then.
fn wifi_status(h: HANDLE, id: &GUID) -> (Option<String>, Option<u8>) {
    if let Some(c) = wlan_query::<WLAN_CONNECTION_ATTRIBUTES>(h, id, wlan_intf_opcode_current_connection) {
        let a = c.wlanAssociationAttributes;
        let name = &a.dot11Ssid.ucSSID[..(a.dot11Ssid.uSSIDLength as usize).min(32)];
        return (Some(String::from_utf8_lossy(name).into_owned()).filter(|s| !s.is_empty()), Some(a.wlanSignalQuality.min(100) as u8));
    }
    let rssi = wlan_query::<i32>(h, id, wlan_intf_opcode_rssi).filter(|r| (-120..0).contains(r));
    (None, rssi.map(|r| (2 * (r + 100)).clamp(0, 100) as u8)) // Windows' own scale: -100 dBm is 0, -50 dBm is 100
}

/// Background scans off and streaming mode on while a game runs. Both belong to a handle that Vector holds: Windows puts
/// them back by itself when the handle closes, so a crash can never leave Wi-Fi changed. True when scans are paused.
pub fn wifi_scan_paused(pause: bool) -> bool {
    static HELD: Mutex<Option<isize>> = Mutex::new(None);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let set = |h, id: &GUID, what, on: bool| {
        let v = on as i32;
        unsafe { WlanSetInterface(h, id, what, 4, &raw const v as _, None) == 0 }
    };
    match (pause, held.take()) {
        (true, Some(h)) => {
            *held = Some(h);
            true
        }
        (true, None) => {
            let Some(h) = open_wlan() else { return false };
            let mut paused = false;
            for id in wlan_interfaces(h) {
                paused |= set(h, &id, wlan_intf_opcode_background_scan_enabled, false);
                set(h, &id, wlan_intf_opcode_media_streaming_mode, true);
            }
            if paused {
                *held = Some(h.0 as isize);
            } else {
                unsafe { WlanCloseHandle(h, None) };
            }
            paused
        }
        (false, Some(h)) => {
            unsafe { WlanCloseHandle(HANDLE(h as _), None) };
            false
        }
        (false, None) => {
            // Very old versions could leave automatic connection off after a crash.
            with_wlan(|h| {
                for id in wlan_interfaces(h) {
                    set(h, &id, wlan_intf_opcode_autoconf_enabled, true);
                }
            });
            false
        }
    }
}

// ---------- Ping ----------

/// Round-trip times in milliseconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ping {
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub jitter: f64,
    pub sent: u32,
    pub lost: u32,
    pub samples: Vec<f64>,
}

impl Ping {
    fn from(samples: Vec<f64>, sent: u32) -> Ping {
        let n = samples.len() as f64;
        if samples.is_empty() {
            return Ping { sent, lost: sent, ..Default::default() };
        }
        let steps: f64 = samples.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        Ping {
            avg: samples.iter().sum::<f64>() / n,
            min: samples.iter().copied().fold(f64::MAX, f64::min),
            max: samples.iter().copied().fold(0.0, f64::max),
            jitter: if samples.len() > 1 { steps / (n - 1.0) } else { 0.0 },
            sent,
            lost: sent - samples.len() as u32,
            samples,
        }
    }
}

/// Pings a host. `on_sample` gets every answer (None = lost) and stops the test by returning false.
pub fn ping(host: &str, count: u32, interval_ms: u64, on_sample: &mut dyn FnMut(Option<f64>) -> bool) -> Result<Ping> {
    let ip = resolve(host)?;
    let icmp = unsafe { IcmpCreateFile() }.context("Windows couldn't start the ping")?;
    let (mut samples, mut sent) = (vec![], 0);
    while sent < count {
        let started = Instant::now();
        let sample = echo(icmp, ip);
        sent += 1;
        samples.extend(sample);
        if !on_sample(sample) || sent == count {
            break;
        }
        std::thread::sleep(Duration::from_millis(interval_ms).saturating_sub(started.elapsed()));
    }
    let _ = unsafe { IcmpCloseHandle(icmp) };
    Ok(Ping::from(samples, sent))
}

fn resolve(host: &str) -> Result<Ipv4Addr> {
    let v4 = |a: SocketAddr| if let IpAddr::V4(ip) = a.ip() { Some(ip) } else { None };
    (host, 0u16).to_socket_addrs().with_context(|| format!("Can't find {host}"))?.find_map(v4).with_context(|| format!("{host} has no IPv4 address"))
}

fn echo(icmp: HANDLE, ip: Ipv4Addr) -> Option<f64> {
    const DATA: [u8; 32] = [b'v'; 32];
    let mut reply = [0u64; 16]; // the reply, our data and 8 bytes for an ICMP error
    let started = Instant::now();
    let n = unsafe {
        IcmpSendEcho(icmp, u32::from_ne_bytes(ip.octets()), DATA.as_ptr() as _, DATA.len() as u16, None, reply.as_mut_ptr() as _, size_of_val(&reply) as u32, 1000)
    };
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let r = unsafe { &*(reply.as_ptr() as *const ICMP_ECHO_REPLY) };
    // Windows only counts whole milliseconds: our own clock adds the decimals.
    (n > 0 && r.Status == 0).then(|| ms.clamp(r.RoundTripTime as f64, r.RoundTripTime as f64 + 1.0))
}

// ---------- DNS ----------

pub struct Provider {
    pub key: &'static str,
    pub name: &'static str,
    pub primary: &'static str,
    pub secondary: &'static str,
}

pub const PROVIDERS: [Provider; 3] = [
    Provider { key: "cloudflare", name: "Cloudflare", primary: "1.1.1.1", secondary: "1.0.0.1" },
    Provider { key: "google", name: "Google", primary: "8.8.8.8", secondary: "8.8.4.4" },
    Provider { key: "quad9", name: "Quad9", primary: "9.9.9.9", secondary: "149.112.112.112" },
];

fn is_provider(ip: &str) -> bool {
    PROVIDERS.iter().any(|p| p.primary == ip)
}

#[derive(Clone, Debug, PartialEq)]
pub struct DnsResult {
    pub name: String,
    pub ip: String,
    /// None = no answer.
    pub ms: Option<f64>,
    /// In use right now.
    pub current: bool,
}

/// Times your own DNS against the public ones, fastest first. Takes a second or two.
pub fn dns_test() -> Vec<DnsResult> {
    let in_use: Vec<String> = active().into_iter().flat_map(|a| a.dns).collect();
    let own = own_dns(&in_use).into_iter().filter(|ip| !PROVIDERS.iter().any(|p| p.primary == ip || p.secondary == ip)).take(2);
    let list: Vec<(String, String)> =
        own.map(|ip| ("Your network's DNS".to_owned(), ip)).chain(PROVIDERS.iter().map(|p| (p.name.into(), p.primary.into()))).collect();
    let times: Vec<_> = std::thread::scope(|s| {
        let jobs: Vec<_> = list.iter().map(|(_, ip)| s.spawn(|| dns_speed(ip))).collect();
        jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
    });
    let mut results: Vec<_> = list.into_iter().zip(times).map(|((name, ip), ms)| DnsResult { name, current: in_use.contains(&ip), ip, ms }).collect();
    results.sort_by(|a, b| a.ms.unwrap_or(f64::MAX).total_cmp(&b.ms.unwrap_or(f64::MAX)));
    results
}

/// The servers from before Vector changed anything. Empty when the router handed them out and they aren't known any more.
fn own_dns(in_use: &[String]) -> Vec<String> {
    let data = backup::view();
    if data.extras("dns.").next().is_some() && in_use.iter().any(|ip| is_provider(ip)) {
        return data.extras("dns.").flat_map(|(_, v)| servers(v)).map(str::to_owned).collect();
    }
    in_use.to_vec()
}

fn servers(list: &str) -> impl Iterator<Item = &str> {
    list.split([',', ' ']).filter(|s| !s.is_empty())
}

/// Median time of real lookups.
fn dns_speed(server: &str) -> Option<f64> {
    const NAMES: [&str; 8] =
        ["store.steampowered.com", "epicgames.com", "roblox.com", "discord.com", "google.com", "cloudflare.com", "microsoft.com", "wikipedia.org"];
    const LIMIT: Duration = Duration::from_secs(1);
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect((server, 53)).ok()?;
    socket.set_read_timeout(Some(LIMIT)).ok()?;
    let (mut times, mut misses) = (vec![], 0);
    for (i, name) in NAMES.iter().enumerate() {
        let id = (std::process::id() as u16).wrapping_mul(31).wrapping_add(i as u16);
        let started = Instant::now();
        socket.send(&dns_query(name, id)).ok()?;
        let mut buf = [0u8; 1500];
        // A late answer to the previous question doesn't count for this one.
        let answered = loop {
            match socket.recv(&mut buf) {
                Ok(n) if n >= 2 && buf[..2] == id.to_be_bytes() => break true,
                Ok(_) if started.elapsed() < LIMIT => continue,
                _ => break false,
            }
        };
        if answered {
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        } else {
            misses += 1;
            if misses == 2 {
                break;
            }
        }
    }
    times.sort_by(f64::total_cmp);
    times.get(times.len() / 2).copied()
}

fn dns_query(name: &str, id: u16) -> Vec<u8> {
    let mut q = id.to_be_bytes().to_vec();
    q.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]); // one question, recursion wanted
    for label in name.split('.') {
        q.push(label.len() as u8);
        q.extend(label.as_bytes());
    }
    q.extend([0, 0, 1, 0, 1]); // type A, class IN
    q
}

/// The automatic test found that your own DNS is already the fastest.
static OWN_IS_FASTEST: AtomicBool = AtomicBool::new(false);

/// The provider picked in settings, or None for "auto".
fn chosen() -> Option<&'static Provider> {
    let key = Settings::load().dns;
    PROVIDERS.iter().find(|p| p.key == key)
}

pub(crate) fn dns_on() -> bool {
    let picked = chosen();
    let list = active();
    let uses = |a: &Adapter| a.dns.iter().any(|ip| picked.map_or_else(|| is_provider(ip), |p| p.primary == ip));
    (picked.is_none() && OWN_IS_FASTEST.load(Relaxed)) || (!list.is_empty() && list.iter().all(uses))
}

pub(crate) fn apply_dns() -> Result<()> {
    let provider = match chosen() {
        Some(p) => p,
        None => {
            let results = dns_test();
            let best = results.first().filter(|r| r.ms.is_some()).context("No DNS server answered")?;
            let own = results.iter().find(|r| !is_provider(&r.ip)).and_then(|r| r.ms);
            // Only worth leaving your own DNS when another one is clearly faster.
            let faster = own.is_none_or(|own| own - best.ms.unwrap_or(own) >= 2.0);
            let provider = PROVIDERS.iter().find(|p| faster && p.primary == best.ip);
            let Some(p) = provider else {
                if backup::view().extras("dns.").next().is_some() {
                    revert_dns()?;
                }
                OWN_IS_FASTEST.store(true, Relaxed);
                return Ok(());
            };
            p
        }
    };
    OWN_IS_FASTEST.store(false, Relaxed);
    for a in active() {
        let old = reg::text(&format!(r"{INTERFACES}\{}", a.id), "NameServer").unwrap_or_default();
        backup::update(|d| {
            d.set_once(&format!("dns.{}", a.id), &old);
            d.set_once(&format!("dnsname.{}", a.id), &a.name);
            Ok(())
        })?;
        set_dns(&a.id, &format!("{},{}", provider.primary, provider.secondary))?;
    }
    flush_dns();
    Ok(())
}

pub(crate) fn revert_dns() -> Result<()> {
    let data = backup::view();
    let saved: Vec<_> = data.extras("dns.").collect();
    if saved.is_empty() {
        // Set by hand, not by Vector: back to what the router hands out.
        for a in active().iter().filter(|a| a.dns.iter().any(|ip| is_provider(ip))) {
            set_dns(&a.id, "")?;
        }
    }
    for (key, old) in saved {
        let id = &key["dns.".len()..];
        // An adapter that was removed from the PC has nothing left to restore.
        if reg::key_exists(&format!(r"{INTERFACES}\{id}")) {
            set_dns(id, &servers(old).collect::<Vec<_>>().join(","))?;
        }
        backup::update(|d| {
            d.extra.shift_remove(key);
            d.extra.shift_remove(&format!("dnsname.{id}"));
            Ok(())
        })?;
    }
    OWN_IS_FASTEST.store(false, Relaxed);
    flush_dns();
    Ok(())
}

/// Comma-separated servers, or "" to take them from the router again.
fn set_dns(id: &str, servers: &str) -> Result<()> {
    let guid = guid(id).context("Unknown network adapter")?;
    let mut text: Vec<u16> = servers.encode_utf16().chain([0]).collect();
    let s = DNS_INTERFACE_SETTINGS { Version: DNS_INTERFACE_SETTINGS_VERSION1, Flags: DNS_SETTING_NAMESERVER as u64, NameServer: PWSTR(text.as_mut_ptr()), ..Default::default() };
    unsafe { SetInterfaceDnsSettings(guid, &s) }.ok().context("Windows couldn't change the DNS server")
}

fn flush_dns() {
    let _ = run("ipconfig", &["/flushdns"], QUICK);
}

// ---------- Small packets right away ----------

pub(crate) fn interface_keys() -> Vec<String> {
    active().iter().map(|a| format!(r"{INTERFACES}\{}", a.id)).collect()
}

// ---------- Receive window, and network work spread over the CPU cores ----------

const AUTO_TUNING: [&str; 5] = ["disabled", "highlyrestricted", "restricted", "normal", "experimental"];
const RSS: [&str; 2] = ["disabled", "enabled"];

/// (receive window auto-tuning, receive side scaling), by the names netsh uses.
fn tcp_now() -> Option<(&'static str, &'static str)> {
    let ask = |q, p| hw::wmi_number(r"ROOT\StandardCimv2", q, p).map(|v| v as usize);
    let tuning = ask("SELECT AutoTuningLevelLocal FROM MSFT_NetTCPSetting WHERE SettingName='Internet'", "AutoTuningLevelLocal")?;
    let rss = ask("SELECT ReceiveSideScaling FROM MSFT_NetOffloadGlobalSetting", "ReceiveSideScaling")?;
    Some((AUTO_TUNING.get(tuning)?, RSS.get(rss)?))
}

pub(crate) fn tcp_on() -> bool {
    tcp_now() == Some(("normal", "enabled"))
}

pub(crate) fn apply_tcp() -> Result<()> {
    let (tuning, rss) = tcp_now().context("Windows doesn't report its network settings")?;
    backup::update(|d| {
        d.set_once("tcp.autotuning", tuning);
        d.set_once("tcp.rss", rss);
        Ok(())
    })?;
    set_tcp("autotuninglevel", "normal")?;
    set_tcp("rss", "enabled")
}

fn set_tcp(what: &str, value: &str) -> Result<()> {
    run("netsh", &["int", "tcp", "set", "global", &format!("{what}={value}")], QUICK).map(drop)
}

pub(crate) fn revert_tcp() -> Result<()> {
    for (key, what, known) in [("tcp.autotuning", "autotuninglevel", &AUTO_TUNING[..]), ("tcp.rss", "rss", &RSS[..])] {
        if let Some(old) = backup::extra(key) {
            if known.contains(&old.as_str()) {
                set_tcp(what, &old)?;
            }
            backup::remove_extra(key)?;
        }
    }
    Ok(())
}

// ---------- Adapter settings, any brand ----------

#[derive(PartialEq)]
enum On {
    Any,
    Wifi,
    Wired,
}

struct Rule {
    /// Registry keywords, the same in every language. A leading * marks Microsoft's standard ones; the rest
    /// cover Intel, Realtek, Killer, Qualcomm, MediaTek and Broadcom.
    keywords: &'static [&'static str],
    /// The first value the driver offers is used.
    wanted: &'static [&'static str],
    on: On,
    label: &'static str,
}

const RULES: [Rule; 9] = [
    Rule { keywords: &["*PacketCoalescing"], wanted: &["0"], on: On::Any, label: "Packets are delivered right away" },
    Rule { keywords: &["RoamAggressiveness", "RoamingAggressiveness", "RoamTrigger"], wanted: &["0"], on: On::Wifi, label: "Stays on the same access point" },
    Rule { keywords: &["MIMOPowerSaveMode", "SMPSMode"], wanted: &["3"], on: On::Wifi, label: "All antennas stay on" },
    Rule { keywords: &["uAPSDSupport", "UAPSD", "WmmUapsd"], wanted: &["0"], on: On::Wifi, label: "Wi-Fi sleep between packets off" },
    Rule { keywords: &["RoamingPreferredBandType"], wanted: &["4", "2"], on: On::Wifi, label: "Prefers 5 and 6 GHz" },
    Rule {
        keywords: &["PowerSaveMode", "*PowerSaveMode", "PowerSavingMode", "*PowerSavingMode", "PSPXlinkMode", "MinPowerConsumption", "WiFiPowerSave"],
        wanted: &["0"],
        on: On::Any,
        label: "Adapter power saving off",
    },
    Rule { keywords: &["*EEE", "EEE", "EEELinkAdvertisement", "AdvancedEEE", "EnableGreenEthernet", "GreenEthernet"], wanted: &["0"], on: On::Wired, label: "Energy-efficient Ethernet off" },
    Rule { keywords: &["*InterruptModeration"], wanted: &["0"], on: On::Wired, label: "Lower delay per packet" },
    Rule {
        keywords: &["GigaLite", "ULPMode", "SipsEnabled", "ReduceSpeedOnPowerDown", "*SelectiveSuspend", "S5WakeOnLan_PowerSave", "AutoPowerSaveModeEnabled"],
        wanted: &["0"],
        on: On::Any,
        label: "Extra power-saving modes off",
    },
];

fn rule_for(keyword: &str, wifi: bool) -> Option<&'static Rule> {
    RULES.iter().find(|r| (r.on == On::Any || (r.on == On::Wifi) == wifi) && r.keywords.iter().any(|k| k.eq_ignore_ascii_case(keyword)))
}

struct NicSetting {
    adapter: String,
    keyword: String,
    current: String,
    default: String,
    target: &'static str,
    label: &'static str,
}

/// The settings of the connected adapters that a rule covers. Read from the driver's own registry key, which is where
/// Device Manager gets them too: fast, and the same in every language.
fn nic_settings() -> Vec<NicSetting> {
    const CLASS: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";
    let adapters = active();
    let mut list = vec![];
    for key in reg::subkeys(CLASS).iter().map(|k| format!(r"{CLASS}\{k}")) {
        let id = reg::text(&key, "NetCfgInstanceId").unwrap_or_default();
        let Some(a) = adapters.iter().find(|a| a.id.eq_ignore_ascii_case(&id)) else { continue };
        for keyword in reg::subkeys(&format!(r"{key}\Ndi\Params")) {
            let Some(rule) = rule_for(&keyword, a.wifi()) else { continue };
            // Only settings with a fixed list of choices: free text could mean anything on an unknown driver.
            let params = format!(r"{key}\Ndi\Params\{keyword}");
            let choices = reg::value_names(&format!(r"{params}\Enum"));
            let Some(target) = rule.wanted.iter().find(|w| choices.iter().any(|c| c == *w)) else { continue };
            let default = reg::text(&params, "Default").unwrap_or_default();
            let current = reg::text(&key, &keyword).unwrap_or_else(|| default.clone());
            list.push(NicSetting { adapter: a.name.clone(), keyword, current, default, target, label: rule.label });
        }
    }
    list
}

/// What adapter tuning changes on this PC, for people to read.
pub fn nic_tuning_labels() -> Vec<&'static str> {
    let found: Vec<_> = nic_settings().iter().map(|s| s.label).collect();
    RULES.iter().map(|r| r.label).filter(|l| found.contains(l)).collect()
}

pub(crate) fn nic_available() -> bool {
    !nic_settings().is_empty()
}

pub(crate) fn nic_on() -> bool {
    let s = nic_settings();
    !s.is_empty() && s.iter().all(|s| s.current == s.target)
}

pub(crate) fn nic_backed(d: &backup::Data) -> bool {
    d.extras("nic.").next().is_some() || d.extras("wifi.").next().is_some()
}

pub(crate) fn apply_nic() -> Result<()> {
    let change: Vec<_> = nic_settings().into_iter().filter(|s| s.current != s.target).collect();
    if !change.is_empty() {
        backup::update(|d| {
            change.iter().for_each(|s| d.set_once(&format!("nic.{}|{}", s.adapter, s.keyword), &s.current));
            Ok(())
        })?;
        write_nic(&change.iter().map(|s| (s.adapter.as_str(), s.keyword.as_str(), s.target)).collect::<Vec<_>>())?;
    }
    power::wifi_full_power()
}

/// (adapter, keyword, value)
fn write_nic(changes: &[(&str, &str, &str)]) -> Result<()> {
    let mut adapters: Vec<&str> = vec![];
    let mut script = String::new();
    for (adapter, keyword, value) in changes {
        // One setting a driver refuses must not stop the others.
        let (a, k, v) = (quote(adapter), quote(keyword), quote(value));
        script += &format!("try{{Set-NetAdapterAdvancedProperty -Name {a} -RegistryKeyword {k} -RegistryValue {v} -NoRestart}}catch{{}};");
        if !adapters.contains(adapter) {
            adapters.push(adapter);
        }
    }
    for a in adapters {
        script += &format!("Get-NetAdapter -Name {} -ErrorAction SilentlyContinue|Restart-NetAdapter;", quote(a));
    }
    powershell(&script, Duration::from_secs(90))?;
    // The adapter restarts: what comes next needs the connection again.
    let until = Instant::now() + QUICK;
    while active().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

pub(crate) fn revert_nic() -> Result<()> {
    let data = backup::view();
    let defaults = if nic_backed(&data) { vec![] } else { nic_settings() };
    let mut changes = old_nic_values(&data);
    changes.extend(defaults.iter().filter(|s| s.current != s.default).map(|s| (s.adapter.as_str(), s.keyword.as_str(), s.default.as_str())));
    if !changes.is_empty() {
        write_nic(&changes)?;
    }
    backup::update(|d| {
        d.extra.retain(|k, _| !k.starts_with("nic.") && !k.starts_with("wifi."));
        Ok(())
    })
}

fn old_nic_values(data: &backup::Data) -> Vec<(&str, &str, &str)> {
    let mut list: Vec<_> = data.extras("nic.").filter_map(|(k, v)| k["nic.".len()..].split_once('|').map(|(adapter, key)| (adapter, key, v))).collect();
    // The first version only knew one Wi-Fi adapter. Its record is the older one, so it goes last and wins.
    if let Some(adapter) = data.extra.get("wifi.adapter") {
        list.extend(data.extras("wifi.").filter(|(k, _)| *k != "wifi.adapter").map(|(k, v)| (adapter.as_str(), &k["wifi.".len()..], v)));
    }
    list
}

// ---------- While playing: uploads of other apps limited ----------

/// (megabits per second, programs)
const GUARDED: [(u32, &[&str]); 4] = [
    (1, &["qbittorrent.exe", "uTorrent.exe", "BitTorrent.exe", "transmission-qt.exe", "deluge.exe"]),
    (2, &["OneDrive.exe", "Dropbox.exe", "GoogleDriveFS.exe", "iCloudDrive.exe", "MEGAsync.exe"]),
    (3, &["steam.exe", "steamwebhelper.exe", "EpicGamesLauncher.exe", "EpicWebHelper.exe", "Battle.net.exe", "EADesktop.exe", "UbisoftConnect.exe", "GalaxyClient.exe"]),
    (5, &["chrome.exe", "msedge.exe", "firefox.exe", "opera.exe", "brave.exe"]),
];
// The store that only lives in memory: a restart clears it, so nothing sticks if Vector crashes.
const GUARD_CLEAR: &str = "Get-NetQosPolicy -PolicyStore ActiveStore -ErrorAction SilentlyContinue|Where-Object{$_.Name -like 'RoWet guard*'}|\
    ForEach-Object{Remove-NetQosPolicy -Name $_.Name -PolicyStore ActiveStore -Confirm:$false -ErrorAction SilentlyContinue};";

/// Limits how much cloud sync, launchers, torrents and browsers may upload.
pub fn guard_on() -> Result<()> {
    let mut script = GUARD_CLEAR.to_owned();
    for (mbps, programs) in GUARDED {
        let list: Vec<_> = programs.iter().map(|p| quote(p)).collect();
        script += &format!(
            "{}|ForEach-Object{{New-NetQosPolicy -Name ('RoWet guard '+$_) -AppPathNameMatchCondition $_ -ThrottleRateActionBitsPerSecond {} \
             -PolicyStore ActiveStore -NetworkProfile All -ErrorAction SilentlyContinue|Out-Null}};",
            list.join(","),
            mbps * 1_000_000
        );
    }
    powershell(&script, Duration::from_secs(60)).map(drop)
}

pub fn guard_off() -> Result<()> {
    powershell(GUARD_CLEAR, Duration::from_secs(60)).map(drop)
}

// ---------- While playing: background downloads paused ----------

const PAUSABLE: [&str; 4] = ["wuauserv", "UsoSvc", "BITS", "DoSvc"]; // Windows Update, its planner, background downloads, update sharing

/// Stops the update and download services that are running. Returns the ones it stopped.
pub fn pause_services() -> Vec<String> {
    PAUSABLE.iter().filter(|s| svc::running(s) == Some(true) && svc::stop(s, Duration::ZERO).is_ok()).map(|s| s.to_string()).collect()
}

pub fn resume_services(services: &[String]) {
    for s in services.iter().filter(|s| PAUSABLE.contains(&s.as_str())) {
        let _ = svc::start(s);
    }
}

// ---------- A fast lane for one game ----------

const QOS: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\QoS";
const QOS_PREFIX: &str = "RoWet - "; // the old app's name: policies it made must still be found
/// Undo records of the one switch all games share: ours, and the old version's.
const QOS_IDS: [&str; 2] = ["game-net", "robrun-qos"];

fn policy(exe_name: &str) -> String {
    let stem = exe_name.len().checked_sub(4).and_then(|n| exe_name.split_at_checked(n)).filter(|(_, ext)| ext.eq_ignore_ascii_case(".exe"));
    format!("{QOS_PREFIX}{}", stem.map_or(exe_name, |(stem, _)| stem))
}

pub(crate) fn priority_on(exe_name: &str) -> bool {
    reg::key_exists(&format!(r"{QOS}\{}", policy(exe_name)))
}

pub(crate) fn set_priority(exe_name: &str, on: bool) -> Result<()> {
    ensure!(!exe_name.is_empty() && !exe_name.contains(['\\', '/', '*', '?', '[', ']']), "Not a program name");
    if on == priority_on(exe_name) {
        return Ok(());
    }
    if !on {
        return remove_policies(&[policy(exe_name)]);
    }
    // Windows ignores priority marks on home networks unless this is set.
    backup::set_tracked(QOS_IDS[0], r"HKLM\SYSTEM\CurrentControlSet\Services\Tcpip\QoS", "Do not use NLA", &Value::Str("1".into()))?;
    let (name, exe) = (quote(&policy(exe_name)), quote(exe_name));
    powershell(&format!("New-NetQosPolicy -Name {name} -AppPathNameMatchCondition {exe} -DSCPAction 46 -NetworkProfile All -IPProtocolMatchCondition Both|Out-Null"), QUICK * 2)?;
    if !priority_on(exe_name) {
        bail!("Windows didn't keep the network priority");
    }
    Ok(())
}

fn policies() -> Vec<String> {
    reg::subkeys(QOS).into_iter().filter(|n| n.starts_with(QOS_PREFIX)).collect()
}

/// Every game, also the ones the old version set up.
pub(crate) fn remove_all_priorities() -> Result<()> {
    remove_policies(&policies())
}

pub(crate) fn is_priority_id(id: &str) -> bool {
    QOS_IDS.contains(&id)
}

fn remove_policies(names: &[String]) -> Result<()> {
    if !names.is_empty() {
        let list: Vec<_> = names.iter().map(|n| quote(n)).collect();
        powershell(&format!("{}|ForEach-Object{{Remove-NetQosPolicy -Name $_ -Confirm:$false}}", list.join(",")), QUICK * 2)?;
    }
    if policies().is_empty() {
        for id in QOS_IDS {
            backup::restore(id)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_numbers() {
        let p = Ping::from(vec![20.0, 24.0, 22.0], 4);
        assert_eq!((p.avg, p.min, p.max, p.jitter, p.sent, p.lost), (22.0, 20.0, 24.0, 3.0, 4, 1));
        let none = Ping::from(vec![], 3);
        assert_eq!((none.lost, none.avg), (3, 0.0));
    }

    #[test]
    fn dns_question() {
        assert_eq!(dns_query("ab.c", 0x0102), [1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 2, b'a', b'b', 1, b'c', 0, 0, 1, 0, 1]);
    }

    #[test]
    fn policy_names_match_the_old_app() {
        assert_eq!(policy("ROB RUN.exe"), "RoWet - ROB RUN");
        assert_eq!(policy("å"), "RoWet - å");
    }

    #[test]
    fn adapter_rules() {
        assert_eq!(rule_for("*packetcoalescing", false).unwrap().wanted, ["0"]);
        assert!(rule_for("MIMOPowerSaveMode", true).is_some() && rule_for("MIMOPowerSaveMode", false).is_none());
        assert!(rule_for("*EEE", false).is_some() && rule_for("*EEE", true).is_none());
        assert!(rule_for("MACAddress", true).is_none());
    }

    #[test]
    fn old_adapter_backup() {
        let d: backup::Data = serde_json::from_str(
            r#"{"Extra":{"wifi.*PacketCoalescing":"1","wifi.adapter":"Wi-Fi","nic.Wi-Fi|*PacketCoalescing":"0","nic.powerplan":"1"}}"#,
        )
        .unwrap();
        assert!(nic_backed(&d));
        assert_eq!(old_nic_values(&d), [("Wi-Fi", "*PacketCoalescing", "0"), ("Wi-Fi", "*PacketCoalescing", "1")]);
    }
}
