//! Every Windows improvement Vector can make, with how to check, apply and undo it.
//! Ids never change: undo records from older versions are found by them.
use super::{
    backup::{self, Data},
    games, hw, net, nvidia, power,
    reg::{self, Value},
    shell, svc,
};
use crate::settings::Level::{self, Balanced, Max, Safe};
use anyhow::{Context, Result, ensure};
use std::{path::PathBuf, time::Duration};
use windows::{
    Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SPI_GETFILTERKEYS, SPI_GETSTICKYKEYS, SPI_GETTOGGLEKEYS, SPI_SETFILTERKEYS, SPI_SETKEYBOARDDELAY, SPI_SETKEYBOARDSPEED, SPI_SETMOUSE,
            SPI_SETSTICKYKEYS, SPI_SETTOGGLEKEYS, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SYSTEM_PARAMETERS_INFO_ACTION, SendMessageTimeoutW, SystemParametersInfoW, WM_SETTINGCHANGE,
        },
    },
    core::HSTRING,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    Performance,
    Graphics,
    Power,
    Memory,
    Network,
    Privacy,
    Quiet,
}

impl Area {
    pub const ALL: [Area; 7] = [Area::Performance, Area::Graphics, Area::Power, Area::Memory, Area::Network, Area::Privacy, Area::Quiet];

    pub fn name(self) -> &'static str {
        match self {
            Area::Performance => "Performance",
            Area::Graphics => "Graphics",
            Area::Power => "Power",
            Area::Memory => "Memory and storage",
            Area::Network => "Network",
            Area::Privacy => "Privacy",
            Area::Quiet => "Fewer interruptions",
        }
    }
}

/// A registry value, and what Windows uses when it isn't there.
struct Set {
    path: String,
    name: &'static str,
    value: Value,
    default: Option<Value>,
}

enum Kind {
    Registry {
        values: fn() -> Vec<Set>,
        /// Makes Windows notice the change, after applying and after undoing.
        after: fn(),
    },
    Custom {
        check: fn() -> bool,
        apply: fn() -> Result<()>,
        revert: fn() -> Result<()>,
        /// Is there something to undo?
        backed: fn(&Data) -> bool,
    },
}

pub struct Tweak {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub area: Area,
    /// The lowest level that includes it.
    pub level: Level,
    /// False for changes of taste: offered, but never made by "optimize".
    pub in_level: bool,
    /// Only works after a restart.
    pub restart: bool,
    /// Only fully visible after signing out and in.
    pub sign_out: bool,
    /// Lowers security.
    pub security: bool,
    /// Uses more battery.
    pub battery: bool,
    /// The connection drops for a few seconds.
    pub drops_network: bool,
    gate: fn() -> bool,
    why: &'static str,
    kind: Kind,
}

impl Tweak {
    pub fn available(&self) -> bool {
        (self.gate)()
    }

    /// Why it can't be used on this PC. Empty when it always can.
    pub fn unavailable_reason(&self) -> &'static str {
        self.why
    }

    pub fn is_on(&self) -> bool {
        match &self.kind {
            Kind::Registry { values, .. } => {
                let list = values();
                !list.is_empty() && list.iter().all(|s| reg::get(&s.path, s.name).as_ref().or(s.default.as_ref()).is_some_and(|v| v.matches(&s.value)))
            }
            Kind::Custom { check, .. } => check(),
        }
    }

    pub fn has_backup(&self) -> bool {
        self.backed(&backup::view())
    }

    pub(super) fn backed(&self, data: &Data) -> bool {
        match &self.kind {
            Kind::Registry { .. } => data.has_registry(self.id),
            Kind::Custom { backed, .. } => backed(data),
        }
    }

    pub fn apply(&self) -> Result<()> {
        match &self.kind {
            Kind::Registry { values, after } => {
                let list = values();
                backup::snapshot(self.id, list.iter().map(|s| (s.path.as_str(), s.name)))?;
                list.iter().try_for_each(|s| reg::set(&s.path, s.name, &s.value))?;
                after();
                Ok(())
            }
            Kind::Custom { apply, .. } => apply(),
        }
    }

    /// Puts the original values back, or Windows' defaults when it was already on before Vector.
    pub fn revert(&self) -> Result<()> {
        match &self.kind {
            Kind::Registry { values, after } => {
                if !backup::restore(self.id)? {
                    for s in values() {
                        match &s.default {
                            Some(v) => reg::set(&s.path, s.name, v)?,
                            None => reg::delete(&s.path, s.name)?,
                        }
                    }
                }
                after();
                Ok(())
            }
            Kind::Custom { revert, .. } => revert(),
        }
    }

    const fn new(id: &'static str, area: Area, level: Level, title: &'static str, desc: &'static str, kind: Kind) -> Tweak {
        Tweak {
            id,
            title,
            desc,
            area,
            level,
            in_level: true,
            restart: false,
            sign_out: false,
            security: false,
            battery: false,
            drops_network: false,
            gate: || true,
            why: "",
            kind,
        }
    }
    const fn optional(mut self) -> Tweak {
        self.in_level = false;
        self
    }
    const fn restart(mut self) -> Tweak {
        self.restart = true;
        self
    }
    const fn sign_out(mut self) -> Tweak {
        self.sign_out = true;
        self
    }
    const fn security(mut self) -> Tweak {
        self.security = true;
        self
    }
    const fn only(mut self, gate: fn() -> bool, why: &'static str) -> Tweak {
        self.gate = gate;
        self.why = why;
        self
    }
}

pub fn all() -> &'static [Tweak] {
    ALL
}

pub fn get(id: &str) -> Option<&'static Tweak> {
    ALL.iter().find(|t| t.id == id)
}

const fn registry(values: fn() -> Vec<Set>) -> Kind {
    Kind::Registry { values, after: || {} }
}
const fn registry_then(values: fn() -> Vec<Set>, after: fn()) -> Kind {
    Kind::Registry { values, after }
}
const fn custom(check: fn() -> bool, apply: fn() -> Result<()>, revert: fn() -> Result<()>, backed: fn(&Data) -> bool) -> Kind {
    Kind::Custom { check, apply, revert, backed }
}

/// Windows has no value here by default.
fn num(path: impl Into<String>, name: &'static str, value: u32) -> Set {
    Set { path: path.into(), name, value: Value::Dword(value), default: None }
}
fn num_or(path: impl Into<String>, name: &'static str, value: u32, default: u32) -> Set {
    Set { default: Some(Value::Dword(default)), ..num(path, name, value) }
}
fn str_or(path: impl Into<String>, name: &'static str, value: &str, default: &str) -> Set {
    Set { path: path.into(), name, value: Value::Str(value.into()), default: Some(Value::Str(default.into())) }
}

const MULTIMEDIA: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile";
const GAME_TASK: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Games";
const SUGGESTIONS: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const EXPLORER: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const GAME_CONFIG: &str = r"HKCU\System\GameConfigStore";
const GAME_BAR: &str = r"HKCU\Software\Microsoft\GameBar";
const FILE_SYSTEM: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\FileSystem";
const DEVICE_GUARD: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\DeviceGuard";
const DEVICE_GUARD_POLICY: &str = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DeviceGuard";
const DESKTOP: &str = r"HKCU\Control Panel\Desktop";
const MOUSE: &str = r"HKCU\Control Panel\Mouse";
const KEYBOARD: &str = r"HKCU\Control Panel\Keyboard";

const NEEDS_11: &str = "Needs Windows 11";
const OFFLINE: &str = "No network connected";

static ALL: &[Tweak] = &[
    // ---------- Performance ----------
    Tweak::new("game-mode", Area::Performance, Safe, "Game Mode",
        "Windows gives a running game priority and holds back update installs and restart prompts.",
        registry(|| vec![num(GAME_BAR, "AutoGameModeEnabled", 1), num(GAME_BAR, "AllowAutoGameMode", 1)])),
    Tweak::new("game-dvr-off", Area::Performance, Balanced, "Stop background screen recording",
        "Xbox Game Bar can record your screen all the time in case you want a clip. Turning it off saves graphics power, but recording clips stops working.",
        registry(|| vec![
            num_or(GAME_CONFIG, "GameDVR_Enabled", 0, 1),
            num(r"HKCU\Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", 0),
            num(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\GameDVR", "AllowGameDVR", 0),
        ])),
    Tweak::new("mmcss-games", Area::Performance, Balanced, "Give games the processor first",
        "Windows reserves more processor time for games and less for background work.",
        registry(|| vec![
            num_or(MULTIMEDIA, "SystemResponsiveness", 10, 20),
            num_or(GAME_TASK, "GPU Priority", 8, 8),
            num_or(GAME_TASK, "Priority", 6, 2),
            str_or(GAME_TASK, "Scheduling Category", "High", "Medium"),
            str_or(GAME_TASK, "SFIO Priority", "High", "Normal"),
        ])),
    Tweak::new("timer-res", Area::Performance, Balanced, "Steadier frame timing",
        "Lets a game keep Windows' precise clock, so frames arrive at more even intervals. Works after a restart.",
        registry(|| vec![num(r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\kernel", "GlobalTimerResolutionRequests", 1)]))
        .restart().only(hw::windows_11, NEEDS_11),
    Tweak::new("mouse-accel-off", Area::Performance, Balanced, "Consistent mouse movement",
        "Turns off mouse acceleration, so the pointer moves the same distance however fast you move your hand. It can feel different for a few days.",
        custom(|| reg::text(MOUSE, "MouseSpeed").as_deref() == Some("0"), mouse_apply, mouse_revert, |d| d.has_registry("mouse-accel-off"))),
    Tweak::new("keyboard-fast", Area::Performance, Balanced, "Faster key repeat",
        "Held keys start repeating sooner and repeat as fast as Windows allows.",
        custom(keyboard_on, keyboard_apply, keyboard_revert, |d| d.has_registry("keyboard-fast"))),
    Tweak::new("reduce-animations", Area::Performance, Safe, "Fewer window animations",
        "Windows open, close and switch without the sliding effects.",
        registry_then(|| vec![
            str_or(r"HKCU\Control Panel\Desktop\WindowMetrics", "MinAnimate", "0", "1"),
            num(EXPLORER, "TaskbarAnimations", 0),
            num(r"HKCU\Software\Microsoft\Windows\DWM", "EnableAeroPeek", 0),
        ], announce)).sign_out(),
    Tweak::new("snappy-menus", Area::Performance, Safe, "Menus open right away",
        "Removes the short wait before menus and previews open.",
        registry_then(|| vec![str_or(DESKTOP, "MenuShowDelay", "50", "400"), str_or(MOUSE, "MouseHoverTime", "100", "400")], announce)),
    Tweak::new("startup-delay-off", Area::Performance, Safe, "Faster start after sign-in",
        "Windows waits a few seconds before it starts your startup apps. This skips the wait.",
        registry(|| vec![num(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize", "StartupDelayInMSec", 0)])),
    Tweak::new("vbs-off", Area::Performance, Max, "Turn off Memory Integrity",
        "Frees some processor power in games, but removes a layer of protection against harmful drivers. Windows Hello may need setting up again, and it works after a restart.",
        registry(|| vec![
            num(format!(r"{DEVICE_GUARD}\Scenarios\HypervisorEnforcedCodeIntegrity"), "Enabled", 0),
            num(DEVICE_GUARD, "EnableVirtualizationBasedSecurity", 0),
            num(r"HKLM\SYSTEM\CurrentControlSet\Control\Lsa", "LsaCfgFlags", 0),
            num(DEVICE_GUARD_POLICY, "EnableVirtualizationBasedSecurity", 0),
            num(DEVICE_GUARD_POLICY, "LsaCfgFlags", 0),
        ])).restart().security(),
    Tweak::new("defender-games", Area::Performance, Max, "Skip virus scans in game folders",
        "Games load with less disk work because Windows Security no longer checks their folders. Anything harmful in those folders would go unnoticed.",
        custom(|| backup::extra(DEFENDER).is_some(), defender_apply, defender_revert, |d| d.extra.contains_key(DEFENDER)))
        .security().only(|| svc::running("WinDefend") == Some(true) && !game_folders().is_empty(), "Needs Windows Security and at least one installed game"),

    // ---------- Graphics ----------
    Tweak::new("hags", Area::Graphics, Balanced, "Graphics card schedules its own work",
        "Takes a little work off the processor and can lower delay in games. Works after a restart.",
        registry(|| vec![num(r"HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers", "HwSchMode", 2)]))
        .restart().only(hw::gpu_scheduling_supported, "Your graphics card doesn't support this"),
    Tweak::new("windowed-opt", Area::Graphics, Safe, "Faster windowed games",
        "Games in a window or borderless window get the same short delay as in full screen.",
        custom(|| dx_is(FLIP_MODEL, "1"), || dx_set(FLIP_MODEL, "1"), || dx_revert(FLIP_MODEL), |d| d.has_registry("windowed-opt") || d.extra.contains_key(&dx_key(FLIP_MODEL))))
        .only(hw::windows_11, NEEDS_11),
    Tweak::new("vrr-windowed", Area::Graphics, Safe, "Variable refresh in windowed games",
        "Games in a window also use G-SYNC, FreeSync or Adaptive-Sync, which prevents tearing. Does nothing on screens without it.",
        custom(|| dx_is(VARIABLE_REFRESH, "1"), || dx_set(VARIABLE_REFRESH, "1"), || dx_revert(VARIABLE_REFRESH), |d| d.extra.contains_key(&dx_key(VARIABLE_REFRESH)))),
    Tweak::new("nvidia-profile", Area::Graphics, Balanced, "NVIDIA driver tuned for games",
        "Turns on low latency mode, a larger shader cache and sharper textures at a distance. These are the same settings as in NVIDIA Control Panel.",
        custom(nvidia::profile_on, nvidia::apply_profile, nvidia::revert_profile, |d| d.extras("nv.").next().is_some()))
        .only(nvidia::present, "No NVIDIA graphics card found"),
    Tweak::new("games-gpu", Area::Graphics, Safe, "Games use the fast graphics card",
        "This PC has more than one graphics chip. Every installed game is set to use the fast one.",
        custom(games::all_gpu_high, || games::set_all_gpu_high("games-gpu"), || games::revert_all_gpu_high("games-gpu"), |d| d.has_registry("games-gpu")))
        .only(|| hw::several_gpus() && games::has_gpu_targets(), "Needs two graphics cards and at least one installed game"),
    Tweak::new("transparency-off", Area::Graphics, Balanced, "Solid Start menu and taskbar",
        "Turns off see-through effects, which saves a little graphics power.",
        registry_then(|| vec![num_or(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", 0, 1)], announce)).optional(),
    Tweak::new("mpo-off", Area::Graphics, Max, "Fix flickering screens",
        "Turns off a display feature called multiplane overlay. Only use it if you see black flashes or stutter, for example with two screens. Works after a restart.",
        registry(|| vec![num(r"HKLM\SOFTWARE\Microsoft\Windows\Dwm", "OverlayTestMode", 5)])).optional().restart(),
    Tweak::new("fse-classic", Area::Graphics, Max, "Exclusive full screen for older games",
        "Can help older DirectX 9 and 11 games. Switching between windows gets slower, and Vector's overlay can't show on top.",
        registry(|| vec![
            num_or(GAME_CONFIG, "GameDVR_FSEBehaviorMode", 2, 0),
            num(GAME_CONFIG, "GameDVR_FSEBehavior", 2),
            num_or(GAME_CONFIG, "GameDVR_HonorUserFSEBehaviorMode", 1, 0),
            num_or(GAME_CONFIG, "GameDVR_DXGIHonorFSEWindowsCompatible", 1, 0),
        ])).optional(),

    // ---------- Power ----------
    Tweak::new("power-plan", Area::Power, Safe, "Vector power plan",
        "Fast and responsive on the charger, and easy on the battery when unplugged.",
        custom(power::plan_active, power::apply_plan, power::revert_plan, |d| d.extra.contains_key("power.prev") || power::plan_exists())),
    Tweak {
        battery: true,
        ..Tweak::new("power-throttling-off", Area::Power, Max, "Background apps at full speed",
            "Windows slows down apps in the background to save power. Turn this on if voice chat or recording stutters next to a game. Uses more battery and works after a restart.",
            registry(|| vec![num(r"HKLM\SYSTEM\CurrentControlSet\Control\Power\PowerThrottling", "PowerThrottlingOff", 1)])).optional().restart()
    },

    // ---------- Memory and storage ----------
    Tweak::new("background-apps-off", Area::Memory, Balanced, "Store apps stop when you close them",
        "Saves memory and processor time. Some apps, such as Phone Link, only notify you while they are open.",
        registry(|| vec![num(r"HKCU\Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications", "GlobalUserDisabled", 1)])).optional(),
    Tweak::new("svc-unused", Area::Memory, Max, "Stop rarely used services",
        "Turns off offline map updates, link tracking between network drives, compatibility suggestions and the store demo mode.",
        registry_then(|| disabled(&UNUSED), || follow_start_type(&UNUSED)))
        .only(|| !disabled(&UNUSED).is_empty(), "These services aren't on this PC"),
    Tweak::new("sysmain-off", Area::Memory, Max, "No preloading of apps",
        "Windows guesses which apps you will open and loads them in advance. With a fast SSD and plenty of memory that mostly causes extra background work.",
        registry_then(|| disabled(&SYSMAIN), || follow_start_type(&SYSMAIN)))
        .only(|| hw::system_ssd() && hw::plenty_of_ram() && !disabled(&SYSMAIN).is_empty(), "Needs an SSD and 16 GB of memory"),
    Tweak::new("spooler-off", Area::Memory, Max, "Turn off printing",
        "Stops the print service, since no printer was found. Print to PDF also stops working until you turn this off again.",
        registry_then(|| disabled(&SPOOLER), || follow_start_type(&SPOOLER))).optional()
        .only(|| !hw::has_printer() && !disabled(&SPOOLER).is_empty(), "A printer is installed"),
    Tweak::new("paging-exec", Area::Memory, Max, "Keep Windows itself in memory",
        "Core parts of Windows always stay in memory instead of being moved to the disk. Works after a restart.",
        registry(|| vec![num_or(r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management", "DisablePagingExecutive", 1, 0)]))
        .restart().only(hw::plenty_of_ram, "Needs 16 GB of memory"),
    Tweak::new("ntfs-lastaccess", Area::Memory, Balanced, "Fewer disk writes when reading files",
        "Windows stops noting when each file was last opened, so reading many files causes less disk work.",
        registry(|| vec![num_or(FILE_SYSTEM, "NtfsDisableLastAccessUpdate", 0x8000_0001, 0x8000_0002)])),
    Tweak::new("ntfs-8dot3", Area::Memory, Max, "No old-style short file names",
        "Windows stops making an extra short name for every new file. Only very old programs need them.",
        registry(|| vec![num_or(FILE_SYSTEM, "NtfsDisable8dot3NameCreation", 1, 2)])),
    Tweak::new("ssd-trim", Area::Memory, Safe, "Keep the SSD fast",
        "Windows tells the SSD which space is free, so it stays fast as it fills up. Normally on, but some tools turn it off.",
        registry(|| vec![num_or(FILE_SYSTEM, "DisableDeleteNotification", 0, 0)])).only(hw::system_ssd, "No SSD found"),

    // ---------- Network ----------
    Tweak {
        drops_network: true,
        ..Tweak::new("wifi-tune", Area::Network, Balanced, "Network adapter set for low delay",
            "Turns off power saving in your Wi-Fi or Ethernet adapter and keeps it on the fastest band. The connection drops for about five seconds while it changes.",
            custom(net::nic_on, net::apply_nic, net::revert_nic, net::nic_backed))
            .only(net::nic_available, "The connected adapter has no settings to tune")
    },
    Tweak::new("net-throttle-off", Area::Network, Balanced, "Full network speed during media",
        "Windows slows the network a little while music or video plays. This removes the limit.",
        registry(|| vec![num_or(MULTIMEDIA, "NetworkThrottlingIndex", u32::MAX, 10)])),
    Tweak::new("nagle-off", Area::Network, Balanced, "Send small packets right away",
        "Windows can wait to bundle small packets together. Sending them at once lowers delay in some games.",
        registry(|| net::interface_keys().iter().flat_map(|k| [num(k.as_str(), "TcpAckFrequency", 1), num(k.as_str(), "TCPNoDelay", 1)]).collect()))
        .only(connected, OFFLINE),
    Tweak::new("delivery-opt-off", Area::Network, Safe, "Don't upload updates to other PCs",
        "Windows can send update files to strangers' PCs over your connection. Updates still download as usual.",
        registry(|| vec![num(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization", "DODownloadMode", 0)])),
    Tweak::new("tcp-tune", Area::Network, Safe, "Healthy download settings",
        "Makes sure Windows can use your full download speed and share network work between processor cores. Normally on, but some tools turn it off.",
        custom(net::tcp_on, net::apply_tcp, net::revert_tcp, |d| d.extras("tcp.").next().is_some())).only(connected, OFFLINE),
    Tweak::new("fast-dns", Area::Network, Balanced, "Fastest name lookup (DNS)",
        "Tests your own DNS server against Cloudflare, Google and Quad9 and uses the fastest. Sites and logins can open quicker, and the provider you use sees the names you look up.",
        custom(net::dns_on, net::apply_dns, net::revert_dns, |d| d.extras("dns.").next().is_some())).optional().only(connected, OFFLINE),

    // ---------- Privacy ----------
    Tweak::new("telemetry-off", Area::Privacy, Balanced, "Send less usage data to Microsoft",
        "Sets data collection to the lowest level your edition of Windows allows and stops the service behind it. Fully in effect after a restart.",
        registry_then(|| {
            let mut v = disabled(&TRACKING);
            v.push(num(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection", "AllowTelemetry", 0));
            v
        }, || follow_start_type(&TRACKING))).restart(),
    Tweak::new("ads-id-off", Area::Privacy, Safe, "No advertising ID",
        "Apps can't follow you with an advertising ID, and Microsoft doesn't use your data for personal offers.",
        registry(|| vec![
            num_or(r"HKCU\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", 0, 1),
            num_or(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Privacy", "TailoredExperiencesWithDiagnosticDataEnabled", 0, 1),
        ])),
    Tweak::new("activity-off", Area::Privacy, Safe, "No activity history",
        "Windows stops keeping a history of the apps and files you use.",
        registry(|| ["PublishUserActivities", "UploadUserActivities"].map(|n| num(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\System", n, 0)).into())),
    Tweak::new("copilot-off", Area::Privacy, Safe, "Turn off Copilot in Windows",
        "Hides the Copilot button and turns off its built-in shortcuts. The Copilot app can be removed separately.",
        registry(|| vec![num(r"HKCU\Software\Policies\Microsoft\Windows\WindowsCopilot", "TurnOffWindowsCopilot", 1), num(EXPLORER, "ShowCopilotButton", 0)])).sign_out(),
    Tweak::new("bing-search-off", Area::Privacy, Safe, "Start search stays on this PC",
        "Searching in Start only shows your own apps, files and settings, without web results.",
        registry(|| vec![
            num(r"HKCU\Software\Policies\Microsoft\Windows\Explorer", "DisableSearchBoxSuggestions", 1),
            num(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Search", "BingSearchEnabled", 0),
        ])).sign_out(),

    // ---------- Fewer interruptions ----------
    Tweak::new("ads-off", Area::Quiet, Safe, "No suggested apps or ads",
        "Removes recommendations from Start and the lock screen, and stops apps from installing themselves.",
        registry_then(|| {
            let mut v = quiet(&[
                "SubscribedContent-338388Enabled", "SubscribedContent-338389Enabled", "SubscribedContent-338387Enabled", "SubscribedContent-353694Enabled",
                "SubscribedContent-353696Enabled", "SystemPaneSuggestionsEnabled", "SilentInstalledAppsEnabled", "SoftLandingEnabled", "RotatingLockScreenOverlayEnabled",
            ]);
            v.push(num(EXPLORER, "Start_IrisRecommendations", 0));
            v
        }, announce)).sign_out(),
    Tweak::new("tips-off", Area::Quiet, Safe, "No tips or setup reminders",
        "Stops Windows tips, the request to finish setting up your PC after updates, and the Game Bar message when a game starts.",
        registry(|| {
            let mut v = quiet(&["SubscribedContent-310093Enabled", "SubscribedContent-338393Enabled", "SubscribedContent-353698Enabled"]);
            v.push(num(r"HKCU\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement", "ScoobeSystemSettingEnabled", 0));
            v.push(num(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\Windows.SystemToast.Suggested", "Enabled", 0));
            v.push(num(GAME_BAR, "ShowStartupPanel", 0));
            v
        })),
    Tweak::new("widgets-off", Area::Quiet, Safe, "Turn off Widgets",
        "Removes the news and weather board, and the process that keeps it ready in the background.",
        registry(|| vec![num(r"HKLM\SOFTWARE\Policies\Microsoft\Dsh", "AllowNewsAndInterests", 0)])).sign_out().only(hw::windows_11, NEEDS_11),
    Tweak::new("shortcut-popups-off", Area::Quiet, Safe, "No Sticky Keys prompt",
        "Pressing Shift five times or holding a key no longer opens an accessibility prompt. The features still work from Settings.",
        custom(popups_off, popups_apply, popups_revert, |d| d.has_registry("shortcut-popups-off"))),
    Tweak::new("update-restart-off", Area::Quiet, Balanced, "No restart while you're signed in",
        "Windows still installs updates, but waits for you to restart the PC.",
        registry(|| vec![num(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU", "NoAutoRebootWithLoggedOnUsers", 1)])),
];

fn quiet(names: &[&'static str]) -> Vec<Set> {
    names.iter().map(|n| num(SUGGESTIONS, n, 0)).collect()
}

fn connected() -> bool {
    !net::active().is_empty()
}

/// Tells open windows that settings changed.
fn announce() {
    for what in ["ImmersiveColorSet", "Policy"] {
        let what = HSTRING::from(what);
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG, 500, None) };
    }
}

// ---------- Services ----------

/// (name, Windows' own start type: 2 = automatic, 3 = when needed)
type Service = (&'static str, u32);
const UNUSED: [Service; 4] = [("MapsBroker", 2), ("TrkWks", 2), ("PcaSvc", 2), ("RetailDemo", 3)];
const SYSMAIN: [Service; 1] = [("SysMain", 2)];
const SPOOLER: [Service; 1] = [("Spooler", 2)];
const TRACKING: [Service; 2] = [("DiagTrack", 2), ("dmwappushservice", 3)];
const DISABLED: u32 = 4;

fn service_key(name: &str) -> String {
    format!(r"HKLM\SYSTEM\CurrentControlSet\Services\{name}")
}

/// The services that exist on this PC, set to never start.
fn disabled(services: &[Service]) -> Vec<Set> {
    services.iter().map(|(name, default)| num_or(service_key(name), "Start", DISABLED, *default)).filter(|s| reg::dword(&s.path, "Start").is_some()).collect()
}

/// Disabled ones stop and automatic ones start again right away. One that refuses simply follows at the next restart.
fn follow_start_type(services: &[Service]) {
    for (name, _) in services {
        let _ = match reg::dword(&service_key(name), "Start") {
            Some(DISABLED) => svc::stop(name, Duration::from_secs(5)),
            Some(2) => svc::start(name),
            _ => Ok(()),
        };
    }
}

// ---------- DirectX switches: several share one "a=1;b=2;" value ----------

const DIRECTX: &str = r"HKCU\Software\Microsoft\DirectX\UserGpuPreferences";
const DX_GLOBAL: &str = "DirectXUserGlobalSettings";
const FLIP_MODEL: &str = "SwapEffectUpgradeEnable";
const VARIABLE_REFRESH: &str = "VRROptimizeEnable";

/// Extra in the undo data: the key's old value, "" when it wasn't there.
fn dx_key(key: &str) -> String {
    format!("dxkv.{key}")
}

fn dx_is(key: &str, value: &str) -> bool {
    reg::text(DIRECTX, DX_GLOBAL).is_some_and(|s| reg::kv_get(&s, key) == Some(value))
}

fn dx_set(key: &str, value: &str) -> Result<()> {
    let now = reg::text(DIRECTX, DX_GLOBAL).unwrap_or_default();
    backup::set_extra_once(&dx_key(key), reg::kv_get(&now, key).unwrap_or_default())?;
    reg::kv_write(DIRECTX, DX_GLOBAL, key, Some(value))
}

fn dx_revert(key: &str) -> Result<()> {
    let data = backup::view();
    reg::kv_write(DIRECTX, DX_GLOBAL, key, dx_original(&data, key))?;
    backup::update(|d| {
        d.extra.shift_remove(&dx_key(key));
        if key == FLIP_MODEL {
            d.registry.shift_remove("windowed-opt");
        }
        Ok(())
    })
}

/// The old version recorded the whole value for "windowed-opt". Only its own key may go back, the rest belongs to other switches.
fn dx_original<'a>(data: &'a Data, key: &str) -> Option<&'a str> {
    let whole = data.registry.get("windowed-opt").filter(|_| key == FLIP_MODEL).and_then(|l| l.first());
    let old = match whole {
        Some(s) => s.data.as_deref().and_then(|s| reg::kv_get(s, key)),
        None => data.extra.get(&dx_key(key)).map(String::as_str),
    };
    old.filter(|v| !v.is_empty())
}

// ---------- Mouse and keyboard ----------

fn system_parameter(action: SYSTEM_PARAMETERS_INFO_ACTION, number: u32, data: Option<&mut [u32]>, save: bool) -> Result<()> {
    let flags = if save { SPIF_UPDATEINIFILE | SPIF_SENDCHANGE } else { Default::default() };
    unsafe { SystemParametersInfoW(action, number, data.map(|d| d.as_mut_ptr() as _), flags) }.context("Windows refused the change")
}

fn number(path: &str, name: &str, default: u32) -> u32 {
    reg::text(path, name).and_then(|s| s.trim().parse().ok()).unwrap_or(default)
}

fn mouse_apply() -> Result<()> {
    backup::snapshot("mouse-accel-off", ["MouseSpeed", "MouseThreshold1", "MouseThreshold2"].map(|n| (MOUSE, n)))?;
    system_parameter(SPI_SETMOUSE, 0, Some(&mut [0, 0, 0]), true)
}

fn mouse_revert() -> Result<()> {
    let mut v = if backup::restore("mouse-accel-off")? {
        [number(MOUSE, "MouseThreshold1", 6), number(MOUSE, "MouseThreshold2", 10), number(MOUSE, "MouseSpeed", 1)]
    } else {
        [6, 10, 1]
    };
    system_parameter(SPI_SETMOUSE, 0, Some(&mut v), true)
}

fn keyboard_on() -> bool {
    number(KEYBOARD, "KeyboardDelay", 1) == 0 && number(KEYBOARD, "KeyboardSpeed", 0) == 31
}

fn keyboard_apply() -> Result<()> {
    backup::snapshot("keyboard-fast", ["KeyboardDelay", "KeyboardSpeed"].map(|n| (KEYBOARD, n)))?;
    set_keyboard(0, 31)
}

fn keyboard_revert() -> Result<()> {
    if backup::restore("keyboard-fast")? { set_keyboard(number(KEYBOARD, "KeyboardDelay", 1), number(KEYBOARD, "KeyboardSpeed", 31)) } else { set_keyboard(1, 31) }
}

fn set_keyboard(delay: u32, speed: u32) -> Result<()> {
    system_parameter(SPI_SETKEYBOARDDELAY, delay.min(3), None, true)?;
    system_parameter(SPI_SETKEYBOARDSPEED, speed.min(31), None, true)
}

struct Popup {
    read: SYSTEM_PARAMETERS_INFO_ACTION,
    write: SYSTEM_PARAMETERS_INFO_ACTION,
    /// The structure is this many numbers: its size, the flags, and timings for Filter Keys.
    len: usize,
    key: &'static str,
}
const POPUPS: [Popup; 3] = [
    Popup { read: SPI_GETSTICKYKEYS, write: SPI_SETSTICKYKEYS, len: 2, key: r"HKCU\Control Panel\Accessibility\StickyKeys" },
    Popup { read: SPI_GETTOGGLEKEYS, write: SPI_SETTOGGLEKEYS, len: 2, key: r"HKCU\Control Panel\Accessibility\ToggleKeys" },
    Popup { read: SPI_GETFILTERKEYS, write: SPI_SETFILTERKEYS, len: 6, key: r"HKCU\Control Panel\Accessibility\Keyboard Response" },
];
const HOTKEY: u32 = 4;

impl Popup {
    fn saved(&self) -> Option<u32> {
        reg::text(self.key, "Flags")?.trim().parse().ok()
    }

    fn change(&self, flags: impl Fn(u32) -> u32) -> Result<()> {
        let mut data = [0u32; 6];
        let size = self.len as u32 * 4;
        data[0] = size;
        system_parameter(self.read, size, Some(&mut data), false)?;
        data[1] = flags(data[1]);
        system_parameter(self.write, size, Some(&mut data), true) // also writes the registry
    }
}

fn popups_off() -> bool {
    POPUPS.iter().all(|p| p.saved().is_some_and(|f| f & HOTKEY == 0))
}

fn popups_apply() -> Result<()> {
    backup::snapshot("shortcut-popups-off", POPUPS.iter().map(|p| (p.key, "Flags")))?;
    POPUPS.iter().try_for_each(|p| p.change(|f| f & !HOTKEY))
}

fn popups_revert() -> Result<()> {
    let restored = backup::restore("shortcut-popups-off")?;
    POPUPS.iter().try_for_each(|p| match p.saved().filter(|_| restored) {
        Some(flags) => p.change(|_| flags),
        None => p.change(|f| f | HOTKEY),
    })
}

// ---------- Windows Security ----------

/// Extra in the undo data: the folders Vector excluded, joined with "|".
const DEFENDER: &str = "defender.paths";
const DEFENDER_WAIT: Duration = Duration::from_secs(60);

fn game_folders() -> Vec<PathBuf> {
    games::roots(&games::installed()).into_iter().filter(|p| p.is_dir()).collect()
}

fn quoted<'a>(paths: impl Iterator<Item = &'a str>) -> String {
    paths.map(shell::quote).collect::<Vec<_>>().join(",")
}

fn defender_apply() -> Result<()> {
    let folders: Vec<String> = game_folders().iter().map(|p| p.to_string_lossy().trim_end_matches('\\').to_owned()).collect();
    ensure!(!folders.is_empty(), "No game folders found");
    // Folders you excluded yourself stay yours: undo must not remove those.
    let script = format!(
        "$have=@((Get-MpPreference).ExclusionPath);$new=@({}|Where-Object{{$have -notcontains $_}});if($new){{Add-MpPreference -ExclusionPath $new;$new}}",
        quoted(folders.iter().map(String::as_str))
    );
    let added = shell::powershell(&script, DEFENDER_WAIT).context("Windows Security refused the change")?;
    backup::update(|d| {
        let mut all: Vec<&str> = added.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let old = d.extra.get(DEFENDER).cloned().unwrap_or_default();
        all.extend(old.split('|').filter(|s| !s.is_empty()));
        d.extra.insert(DEFENDER.into(), all.join("|"));
        Ok(())
    })
}

fn defender_revert() -> Result<()> {
    let Some(saved) = backup::extra(DEFENDER) else { return Ok(()) };
    if !saved.is_empty() {
        // The record stays if this fails, so the folders are never forgotten.
        shell::powershell(&format!("Remove-MpPreference -ExclusionPath {}", quoted(saved.split('|'))), DEFENDER_WAIT).context("Windows Security refused the change")?;
    }
    backup::remove_extra(DEFENDER)
}

#[cfg(test)]
mod tests {
    use super::{super::reg::tests::TestKey, super::testing, *};

    #[test]
    fn catalog_is_complete_and_readable() {
        let ids = "game-mode game-dvr-off hags windowed-opt mmcss-games timer-res vbs-off defender-games mouse-accel-off power-plan power-throttling-off \
            background-apps-off nvidia-profile games-gpu reduce-animations snappy-menus startup-delay-off transparency-off vrr-windowed mpo-off fse-classic wifi-tune \
            net-throttle-off nagle-off delivery-opt-off tcp-tune fast-dns telemetry-off ads-id-off activity-off ads-off widgets-off copilot-off bing-search-off \
            svc-unused sysmain-off spooler-off paging-exec ntfs-lastaccess ntfs-8dot3 ssd-trim shortcut-popups-off tips-off update-restart-off keyboard-fast";
        for id in ids.split_whitespace() {
            assert_eq!(all().iter().filter(|t| t.id == id).count(), 1, "{id}");
        }
        assert_eq!(all().len(), ids.split_whitespace().count());
        for t in all() {
            assert!(t.title.chars().count() <= 45 && !t.title.ends_with('.'), "{}", t.title);
            assert!(t.desc.ends_with('.') && t.desc.chars().count() <= 190, "{}: {}", t.id, t.desc.chars().count());
            assert!(!t.desc.contains(['—', '–', '%', '!']), "{}", t.id);
            assert!(Area::ALL.contains(&t.area));
        }
    }

    #[test]
    fn registry_paths_open() {
        for t in all() {
            if let Kind::Registry { values, .. } = &t.kind {
                for s in values() {
                    assert!(reg::read(&s.path, s.name).is_ok(), "{} {}", s.path, s.name);
                    assert!(s.default.is_none_or(|d| std::mem::discriminant(&d) == std::mem::discriminant(&s.value)));
                }
            }
        }
    }

    fn test_path() -> String {
        format!(r"HKCU\Software\VectorTest\{}-tweak", std::process::id())
    }

    #[test]
    fn registry_tweak_goes_on_and_back() {
        testing::data_dir();
        let key = TestKey::new("tweak");
        assert_eq!(key.0, test_path());
        let t = Tweak::new("t-tweak", Area::Quiet, Safe, "", "", registry(|| vec![num(test_path(), "a", 1), num_or(test_path(), "b", 2, 9), num_or(test_path(), "c", 3, 3)]));
        reg::set(&key.0, "a", &Value::Dword(7)).unwrap();
        assert!(!t.is_on() && !t.has_backup());
        t.apply().unwrap();
        assert!(t.is_on() && t.has_backup());
        t.apply().unwrap(); // a second time must not replace the originals
        t.revert().unwrap();
        assert!(!t.has_backup());
        assert_eq!((reg::dword(&key.0, "a"), reg::dword(&key.0, "b")), (Some(7), None));
        // Nothing recorded any more: Windows' defaults.
        t.revert().unwrap();
        assert_eq!((reg::dword(&key.0, "a"), reg::dword(&key.0, "b")), (None, Some(9)));
    }

    #[test]
    fn old_directx_record_only_gives_back_its_own_key() {
        let d: Data = serde_json::from_str(
            r#"{"Registry":{"windowed-opt":[{"Path":"x","Name":"y","Existed":true,"Kind":1,"Data":"VRROptimizeEnable=0;SwapEffectUpgradeEnable=0;"}]},
                "Extra":{"dxkv.VRROptimizeEnable":""}}"#,
        )
        .unwrap();
        assert_eq!(dx_original(&d, FLIP_MODEL), Some("0"));
        assert_eq!(dx_original(&d, VARIABLE_REFRESH), None);
    }
}
