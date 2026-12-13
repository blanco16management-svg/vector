//! The Vector power plan, and what is only switched on while a game runs: full CPU speed, do not disturb, precise timer.
use super::{
    backup,
    reg::{self, Value},
};
use anyhow::{bail, Context, Result};
use windows::{
    core::GUID,
    Win32::{
        Foundation::{LocalFree, HLOCAL, WIN32_ERROR},
        System::Power::*,
    },
};

const VECTOR: GUID = GUID::from_u128(0x4f2b1d9e_6c3a_4e8b_9a71_52d0c0ffee01);
const HIGH_PERFORMANCE: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);
const BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);

const CPU: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
const CPU_MIN: GUID = GUID::from_u128(0x893dee8e_2bef_41e0_89c6_b55d0929964c);
const CPU_MAX: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec);
const CPU_BOOST: GUID = GUID::from_u128(0xbe337238_0d82_4146_a960_4f3749d470c7);
const CPU_PREFERENCE: GUID = GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6863);
const CPU_PREFERENCE_1: GUID = GUID::from_u128(0x36687f9e_e3a5_4dbf_b1dc_15eb381c6864); // the other core type on hybrid CPUs
const CPU_UNPARKED: GUID = GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318583);
const CPU_UNPARKED_1: GUID = GUID::from_u128(0x0cc5b647_c1df_4637_891a_dec35c318584);
const WIFI: GUID = GUID::from_u128(0x19cbb8fa_5279_450e_9fac_8a3d5fedd0c1);
const WIFI_SAVING: GUID = GUID::from_u128(0x12bbebe6_58d6_4636_95bb_3217ef867c1a);
const BATTERY_SAVER: GUID = GUID::from_u128(0xde830923_a562_41af_a086_e3a2c6bad2da);
const BATTERY_SAVER_AT: GUID = GUID::from_u128(0xe69653ca_cf7f_4f05_aa73_cb833fa90ad4);

/// (group, setting, on the charger, on battery). Settings this PC doesn't have are ignored by Windows.
const PLAN: [(GUID, GUID, u32, u32); 11] = [
    (CPU, CPU_MIN, 5, 5), // games get 100 while they run, see full_speed_on
    (CPU, CPU_MAX, 100, 100),
    (CPU, CPU_BOOST, 2, 1), // aggressive, enabled
    (CPU, CPU_PREFERENCE, 15, 50),
    (CPU, CPU_PREFERENCE_1, 15, 50),
    (CPU, CPU_UNPARKED, 100, 50),
    (CPU, CPU_UNPARKED_1, 100, 50),
    (GUID::from_u128(0x2a737441_1930_4402_8d77_b2bebba308a3), GUID::from_u128(0x48e6b7a6_50f5_4782_a5d4_53bb8f07e226), 0, 1), // USB selective suspend
    (GUID::from_u128(0x501a4d13_42af_4429_9fd1_a8218c268e20), GUID::from_u128(0xee12f906_d277_404b_b6da_e5fa1a576df5), 0, 1), // PCIe link power saving
    (WIFI, WIFI_SAVING, 0, 0),
    (GUID::from_u128(0x0012ee47_9041_4b5d_9b77_535fba8b1442), GUID::from_u128(0x6738e2c4_e8a5_4a42_b16a_e040e769756e), 0, 600), // disk sleep
];

const FULL_SPEED: [(GUID, u32); 6] = [(CPU_MIN, 100), (CPU_BOOST, 2), (CPU_PREFERENCE, 0), (CPU_PREFERENCE_1, 0), (CPU_UNPARKED, 100), (CPU_UNPARKED_1, 100)];

fn check(code: WIN32_ERROR, what: &str) -> Result<()> {
    code.ok().with_context(|| format!("Windows couldn't {what}"))
}

fn active() -> Result<GUID> {
    let mut p = std::ptr::null_mut();
    check(unsafe { PowerGetActiveScheme(None, &mut p) }, "read the power plan")?;
    if p.is_null() {
        bail!("No active power plan");
    }
    unsafe {
        let id = *p;
        LocalFree(Some(HLOCAL(p as _)));
        Ok(id)
    }
}

fn activate(plan: &GUID) -> Result<()> {
    check(unsafe { PowerSetActiveScheme(None, Some(plan)) }, "switch the power plan")
}

fn exists(plan: &GUID) -> bool {
    (0..).map_while(scheme_at).any(|id| id == *plan)
}

fn scheme_at(index: u32) -> Option<GUID> {
    let (mut id, mut size) = (GUID::zeroed(), size_of::<GUID>() as u32);
    unsafe { PowerEnumerate(None, None, None, ACCESS_SCHEME, index, Some(&raw mut id as *mut u8), &mut size) }.is_ok().then_some(id)
}

fn read_ac(plan: &GUID, group: &GUID, setting: &GUID) -> Option<u32> {
    let mut v = 0;
    unsafe { PowerReadACValueIndex(None, Some(plan), Some(group), Some(setting), &mut v) }.is_ok().then_some(v)
}
fn read_dc(plan: &GUID, group: &GUID, setting: &GUID) -> Option<u32> {
    let mut v = 0;
    (unsafe { PowerReadDCValueIndex(None, Some(plan), Some(group), Some(setting), &mut v) } == 0).then_some(v)
}
fn write_ac(plan: &GUID, group: &GUID, setting: &GUID, v: u32) {
    let _ = unsafe { PowerWriteACValueIndex(None, plan, Some(group), Some(setting), v) };
}
fn write_dc(plan: &GUID, group: &GUID, setting: &GUID, v: u32) {
    let _ = unsafe { PowerWriteDCValueIndex(None, plan, Some(group), Some(setting), v) };
}

fn text(id: &GUID) -> String {
    format!("{id:?}").to_lowercase()
}
fn parse(s: &str) -> Option<GUID> {
    GUID::try_from(s.trim().trim_matches(['{', '}'])).ok()
}

// ---------- The plan ----------

pub fn plan_active() -> bool {
    active().is_ok_and(|id| id == VECTOR)
}

pub fn plan_exists() -> bool {
    exists(&VECTOR)
}

pub fn apply_plan() -> Result<()> {
    let current = active()?;
    if current != VECTOR {
        backup::set_extra_once("power.prev", &text(&current))?;
    }
    if !exists(&VECTOR) {
        // Copied from the current plan, so the screen and sleep times carry over.
        let mut id = VECTOR;
        let copied = [current, BALANCED, HIGH_PERFORMANCE].iter().any(|source| {
            let mut target = &raw mut id;
            unsafe { PowerDuplicateScheme(None, source, &mut target) }.is_ok() && exists(&VECTOR)
        });
        if !copied {
            bail!("Windows couldn't create the power plan");
        }
        let wide = |s: &str| s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        unsafe {
            let _ = PowerWriteFriendlyName(None, &VECTOR, None, None, &wide("Vector Performance"));
            let _ = PowerWriteDescription(None, &VECTOR, None, None, &wide("Full performance on the charger, lighter on battery. Made by Vector."));
        }
    }
    for (group, setting, ac, dc) in &PLAN {
        write_ac(&VECTOR, group, setting, *ac);
        write_dc(&VECTOR, group, setting, *dc);
    }
    activate(&VECTOR)
}

pub fn revert_plan() -> Result<()> {
    if plan_active() {
        let previous = backup::extra("power.prev").and_then(|s| parse(&s));
        let target = previous.into_iter().chain([BALANCED, HIGH_PERFORMANCE]).find(exists).unwrap_or(BALANCED);
        activate(&target)?;
    }
    if exists(&VECTOR) {
        check(unsafe { PowerDeleteScheme(None, &VECTOR) }, "remove the power plan")?;
    }
    backup::remove_extra("power.prev")
}

/// Wi-Fi at full power on the charger. This is also what Windows itself defaults to, so there is nothing to undo.
pub(crate) fn wifi_full_power() -> Result<()> {
    let plan = active()?;
    write_ac(&plan, &WIFI, &WIFI_SAVING, 0);
    activate(&plan)
}

// ---------- While playing ----------

/// Full CPU speed on the charger. Battery values stay as they are, so an unplugged laptop never drains or overheats.
/// Returns the text `full_speed_restore` needs.
pub fn full_speed_on() -> Result<String> {
    let plan = active()?;
    let mut saved = text(&plan);
    for (setting, value) in &FULL_SPEED {
        let Some(ac) = read_ac(&plan, &CPU, setting) else { continue };
        let dc = read_dc(&plan, &CPU, setting).unwrap_or(ac);
        saved += &format!(";{}={ac},{dc}", text(setting));
        write_ac(&plan, &CPU, setting, *value);
    }
    activate(&plan)?;
    Ok(saved)
}

pub fn full_speed_restore(saved: &str) -> Result<()> {
    let (plan, values) = parse_saved(saved).context("Not a saved power state")?;
    for (setting, ac, dc) in values {
        write_ac(&plan, &CPU, &setting, ac);
        write_dc(&plan, &CPU, &setting, dc);
    }
    // Only re-apply the plan that was changed, in case another one was picked meanwhile.
    if active()? == plan { activate(&plan) } else { Ok(()) }
}

/// (the plan, and every changed setting with its old charger and battery value)
type Saved = (GUID, Vec<(GUID, u32, u32)>);

fn parse_saved(saved: &str) -> Option<Saved> {
    let mut parts = saved.split(';');
    let plan = parse(parts.next()?)?;
    let value = |p: &str| {
        let (setting, v) = p.split_once('=')?;
        let (ac, dc) = v.split_once(',')?;
        Some((parse(setting)?, ac.parse().ok()?, dc.parse().ok()?))
    };
    Some((plan, parts.filter_map(value).collect()))
}

/// Lets battery saver start at 10 % instead of earlier. Returns the old threshold, or None when nothing was changed.
pub fn hold_battery_saver() -> Option<u32> {
    let plan = active().ok()?;
    let old = read_dc(&plan, &BATTERY_SAVER, &BATTERY_SAVER_AT).filter(|v| *v > 10)?;
    write_dc(&plan, &BATTERY_SAVER, &BATTERY_SAVER_AT, 10);
    activate(&plan).ok()?;
    Some(old)
}

pub fn restore_battery_saver(threshold: u32) -> Result<()> {
    let plan = active()?;
    write_dc(&plan, &BATTERY_SAVER, &BATTERY_SAVER_AT, threshold);
    activate(&plan)
}

const NOTIFICATIONS: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
const TOASTS: &str = "NOC_GLOBAL_SETTING_TOASTS_ENABLED";

/// Turns notifications off. Returns the previous value for `dnd_restore` (-1 = wasn't set).
pub fn dnd_on() -> i32 {
    let old = reg::dword(NOTIFICATIONS, TOASTS).map_or(-1, |v| v as i32);
    let _ = reg::set(NOTIFICATIONS, TOASTS, &Value::Dword(0));
    old
}

pub fn dnd_restore(previous: i32) {
    let _ = if previous < 0 { reg::delete(NOTIFICATIONS, TOASTS) } else { reg::set(NOTIFICATIONS, TOASTS, &Value::Dword(previous as u32)) };
}

/// Asks Windows for its most precise clock (0.5 ms) for as long as this process wants it.
pub fn precise_timer(on: bool) {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSetTimerResolution(desired: u32, set: u8, current: *mut u32) -> i32;
    }
    unsafe { NtSetTimerResolution(5000, on as u8, &mut 0) };
}

// ---------- Battery ----------

fn status() -> Option<SYSTEM_POWER_STATUS> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s) }.ok().map(|_| s)
}

pub fn on_battery() -> bool {
    status().is_some_and(|s| s.ACLineStatus == 0)
}

/// None on a PC without a battery.
pub fn battery_percent() -> Option<u8> {
    status().map(|s| s.BatteryLifePercent).filter(|p| *p <= 100)
}

pub fn has_battery() -> bool {
    status().is_some_and(|s| !matches!(s.BatteryFlag, 128 | 255))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_ids_and_saved_state() {
        assert_eq!(text(&VECTOR), "4f2b1d9e-6c3a-4e8b-9a71-52d0c0ffee01");
        assert_eq!(parse(&text(&VECTOR)), Some(VECTOR));
        assert_eq!(parse("{381B4222-F694-41F0-9685-FF5BB260DF2E}"), Some(BALANCED));
        assert_eq!(parse("nonsense"), None);
        let saved = format!("{};{}=5,7;broken;{}=1", text(&BALANCED), text(&CPU_MIN), text(&CPU_MAX));
        assert_eq!(parse_saved(&saved), Some((BALANCED, vec![(CPU_MIN, 5, 7)])));
        assert_eq!(parse_saved(""), None);
    }
}
