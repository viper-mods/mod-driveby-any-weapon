//! Lets the game's own drive-by use any weapon in cars, motorcycles, bikes and other vehicles.
//!
//! How the game decides (game 1.0.2.1, measured on the Mac headless game 2026-12-12 and verified
//! against the 1.0.2.1 binary):
//! - In a vehicle, `TaskPlayerInVehicle` (task 156) only starts its drive-by (task 191 with the gun
//!   task 18 under it) while `Ped_HasUsableDriveByGun` and `TaskPlayerInVehicle_CanDriveBy` hold,
//!   and the in-vehicle weapon picker (`InVehicle_PickWeaponState`) puts away, or refuses to draw,
//!   any weapon the seat has no drive-by animations for. All of them ask
//!   `DriveBy_HasSeatClips(ped, weaponAnimInfo)` (game `0x141466E70`, directly or via
//!   `DriveByInfo_IsSeatAllowed` / `sub_142E61AA0` / `sub_141466850`).
//! - `DriveBy_HasSeatClips` first turns the weapon's animation key (`weaponAnimInfo + 0x20`) into
//!   an animation set with `WeaponAnim_LookupSet(out, ped, weaponAnimInfo, 0)` (game `0x1409C9560`),
//!   then checks:
//!   1. The seat's driver-disable flag (`*(u8*)(seatAnimInfo + 0x19) & 0x40`),
//!   2. The vehicle/seat weapon-anim-set allowlist (`sub_14385A970` -> `sub_140BD29F0`), and
//!   3. The clip database (`0xCDF20891`) for that set in the current seat.
//! - On cars, a pistol (key `0xDF1F5308`) passes all three checks while rifles/shotguns do not.
//! - On bikes/motorcycles, `DriveBy_HasSeatClips` can still return `0` even after lending the
//!   pistol key (due to the bike seat's driver-disable flag, seat allowlist, or missing bike seat
//!   clip), blocking shooting any firearm (including sawed-off shotguns) from the bike.
//! - The weapon anim info is shared by every ped holding that weapon (an NPC's rifle has the same
//!   pointer), so it must not be changed. `WeaponAnim_LookupSet` reads only `+0x20` of it.
//!
//! The fix:
//! 1. A detour on `WeaponAnim_LookupSet`: for the player only, only while seated/mounted in a
//!    vehicle (`PedComponent71` flags `0x20 | 0x800`, matching `sub_144E589B0`), and only when the
//!    game itself finds no seat clips for the weapon, the lookup is made with the pistol's key in a
//!    stand-in block.
//! 2. A detour on `GetSeatDriveByEntry` (`sub_1451E0D00`, `0x1451E0D00`, inner helper behind
//!    `GetSeatDriveByInfo` `0x1451E0CE0` and `GetSeatDriveByLayoutHash` `0x1450E18B0`): caches a
//!    verified, driver-enabled, clip-bearing `CVehicleDriveByInfo` entry from static
//!    `vehiclelayouts.meta` memory whenever any ped passes `DriveBy_HasSeatClips`, and lends it
//!    to the seated/mounted player when their bike/seat has no drive-by info, sets the driver-
//!    disable flag (`0x40`), or fails `DriveBy_HasSeatClips`. That lets `sub_1450E18B0`,
//!    `WeaponAnim_LookupSet`, `DriveBy_HasSeatClips`, the MoVE clipset resolver (`sub_143605AC0`),
//!    and `TaskPlayerDriveBy` (191) run natively on bikes with real aiming/shooting animations and
//!    full-auto firing.
//! 3. A paired detour on `DriveBy_HasSeatClips`: promotes verified seat entries into the cache; if
//!    a bike/seat still rejects a firearm, enables drive-by info borrowing and retries natively
//!    once. Only if it still returns `0` (e.g. before any car seat has been cached) does it
//!    override to `1` so the gun stays in hand and the mod's fallback shooter can fire seamlessly.
//!    Every other ped, and the player on foot, are untouched.

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use viper_rt::engine::rd;
use viper_rt::hooks;
use viper_rt::link::game_addr;
use viper_rt::sys;

/// `u32* WeaponAnim_LookupSet(u32* out, CPed* ped, WeaponAnimInfo* info, X* extra)`.
const LOOKUP_RVA: u32 = 0x009C_9560;
/// push r15/r14/r13/r12/rsi/rdi/rbp/rbx; sub rsp, 0x148 (no RIP-relative bytes).
const LOOKUP_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC,
    0x48, 0x01, 0x00, 0x00,
];
/// `bool DriveBy_HasSeatClips(CPed* ped, WeaponAnimInfo* info)`.
const SEAT_CLIPS_RVA: u32 = 0x0146_6E70;
/// push r15/r14/r12/rsi/rdi/rbp/rbx; sub rsp, 0x180 (17 bytes, no RIP-relative bytes).
const SEAT_CLIPS_PROLOGUE: [u8; 17] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x80, 0x01,
    0x00, 0x00,
];
/// `DriveBySeatEntry* GetSeatDriveByEntry(CPed* ped, u32 layoutHash, SeatInfo* seat)` (`0x1451E0D00`).
/// Called by `GetSeatDriveByInfo` (`0x1451E0CE0`, which returns `*(entry + 0x10)`),
/// `GetSeatDriveByLayoutHash` (`0x1450E18B0`), and `TaskPlayerDriveBy` (`sub_140FE2110`).
const SEAT_DRIVEBY_RVA: u32 = 0x051E_0D00;
/// push r14/rsi/rdi/rbp/rbx; sub rsp, 0x20; mov ebp, [rcx+0x9C] (16 bytes, no RIP-relative bytes).
const SEAT_DRIVEBY_PROLOGUE: [u8; 16] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0xA9, 0x9C, 0x00, 0x00, 0x00,
];
/// Standard seated vehicle drive-by layout hash (`1470102216`).
const LAYOUT_HASH_STANDARD_SEAT: u32 = 0x57A0_02C8;
/// Offset of `CVehicleDriveByInfo*` inside the entry returned by `sub_1451E0D00`.
const ENTRY_INFO_OFFSET: usize = 0x10;
/// Offset of the seat layout ID (`u32`) inside `CVehicleDriveByInfo`.
const DRIVEBY_INFO_LAYOUT_ID_OFFSET: usize = 0x08;
/// Offset of the seat drive-by flags (`u8`) inside `CVehicleDriveByInfo`; bit `0x40` = driver disabled.
const DRIVEBY_INFO_FLAGS_OFFSET: usize = 0x19;
const DRIVEBY_INFO_DRIVER_DISABLE_BIT: u8 = 0x40;
/// `PedComponent71* GetPedComponent71(u32 entityId)`: dword +0x10 bit 0x20 = seated in a vehicle,
/// bit 0x800 = mounted seat (matching `sub_144E589B0` in game 1.0.2.1).
const COMP71_RVA: u32 = 0x04DD_7540;
const COMP71_SIG: [u8; 16] = [
    0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x06, 0x00, 0x75, 0x3A, 0x81,
    0xE1,
];
const COMP71_FLAGS: usize = 0x10;
const COMP71_IN_VEHICLE: u32 = 0x20;
const COMP71_ON_MOUNT: u32 = 0x800;
const ENTITY_ID: usize = 0x9C;
/// The pistol's animation key: its set has drive-by clips for standard vehicle seats.
const PISTOL_ANIM_KEY: u32 = 0xDF1F_5308;
const ANIM_KEY: usize = 0x20;

static ORIGINAL_LOOKUP: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SEAT_CLIPS: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SEAT_DRIVEBY: AtomicUsize = AtomicUsize::new(0);
static PLAYER: AtomicUsize = AtomicUsize::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
/// Lookups answered with the pistol's set (for the log).
static BORROWED: AtomicU32 = AtomicU32::new(0);
/// `DriveBy_HasSeatClips` calls overridden to `1` on seats/bikes that rejected even the pistol set.
static SEAT_OVERRIDES: AtomicU32 = AtomicU32::new(0);
/// Timestamp (`sys::now_ms()`) of the most recent `seat_clips_hook` override for the current vehicle.
static LAST_SEAT_OVERRIDE_MS: AtomicU64 = AtomicU64::new(0);
/// Most recent driver-enabled seat drive-by entry observed from `sub_1451E0D00` (promoted to
/// `CACHED_DRIVEBY_ENTRY` only after `DriveBy_HasSeatClips` proves it has working drive-by clips).
static CANDIDATE_DRIVEBY_ENTRY: AtomicUsize = AtomicUsize::new(0);
/// Verified, driver-enabled, clip-bearing `DriveBySeatEntry*` from static `vehiclelayouts.meta`.
static CACHED_DRIVEBY_ENTRY: AtomicUsize = AtomicUsize::new(0);
/// Set for the current bike/vehicle session when its own seat entry failed `DriveBy_HasSeatClips`,
/// instructing `seat_driveby_hook` to lend `CACHED_DRIVEBY_ENTRY` for real drive-by animations.
static BORROW_DRIVEBY_INFO: AtomicBool = AtomicBool::new(false);
/// Number of times a bike/seat borrowed `CACHED_DRIVEBY_ENTRY` for native drive-by animations.
static DRIVEBY_INFO_BORROWED: AtomicU32 = AtomicU32::new(0);
/// Threads inside our own seat-clip check (its inner lookup must see the weapon's real key).
static IN_CHECK: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

#[repr(C, align(16))]
struct KeyBlock([u32; 16]);

/// Pure check matching `sub_144E589B0`: seated in a vehicle (`0x20`) or mounted (`0x800`).
pub(crate) const fn is_in_vehicle_flags(flags: u32) -> bool {
    (flags & (COMP71_IN_VEHICLE | COMP71_ON_MOUNT)) != 0
}

/// Pure decision for whether `lookup_hook` should lend the pistol animation key.
pub(crate) const fn should_borrow_pistol_key(
    enabled: bool,
    ped_matches: bool,
    key: u32,
    in_check: bool,
    in_vehicle: bool,
    game_has_clips: Option<bool>,
) -> bool {
    enabled
        && ped_matches
        && key != 0
        && key != PISTOL_ANIM_KEY
        && !in_check
        && in_vehicle
        && matches!(game_has_clips, Some(false))
}

/// Pure check: whether a `CVehicleDriveByInfo*` is non-null, driver-enabled (bit `0x40` clear),
/// and has a non-zero layout ID.
pub(crate) const fn is_valid_driver_driveby_info(info: usize, flags: u8, layout_id: u32) -> bool {
    info != 0 && (flags & DRIVEBY_INFO_DRIVER_DISABLE_BIT) == 0 && layout_id != 0
}

/// Pure decision for whether `seat_driveby_hook` should substitute the cached verified car/seat
/// `DriveBySeatEntry*` for the player's current vehicle seat (enabling real aiming/shooting
/// animations on bikes/seats whose own layout lacks drive-by clips or disables driver drive-by).
pub(crate) const fn should_borrow_driveby_entry(
    enabled: bool,
    ped_matches: bool,
    layout_hash: u32,
    in_vehicle: bool,
    cached_entry: usize,
    force_borrow: bool,
    real_entry_valid: bool,
) -> bool {
    enabled
        && ped_matches
        && layout_hash == LAYOUT_HASH_STANDARD_SEAT
        && in_vehicle
        && cached_entry != 0
        && (force_borrow || !real_entry_valid)
}

/// Pure decision for whether `seat_clips_hook` should override a `0` result from
/// `DriveBy_HasSeatClips` (e.g. on motorcycles/bikes whose seat flags, allowlist, or clip table
/// reject firearms even after lending the pistol key).
pub(crate) const fn should_override_seat_clips(
    enabled: bool,
    ped_matches: bool,
    key: u32,
    in_check: bool,
    in_vehicle: bool,
    real_result: u8,
) -> bool {
    real_result == 0 && enabled && ped_matches && key != 0 && !in_check && in_vehicle
}

fn bytes_match(rva: u32, sig: &[u8]) -> bool {
    let addr = game_addr(rva);
    let Some(r) = sys::query(addr) else { return false };
    if !r.readable() || addr + sig.len() > r.base + r.size {
        return false;
    }
    // SAFETY: committed, readable, in range.
    unsafe { core::slice::from_raw_parts(addr as *const u8, sig.len()) == sig }
}

/// Installs the detours once. Returns a line for the log.
pub fn install() -> &'static str {
    if READY.load(Ordering::Acquire) {
        return "already installed";
    }
    if !bytes_match(SEAT_CLIPS_RVA, &SEAT_CLIPS_PROLOGUE) || !bytes_match(COMP71_RVA, &COMP71_SIG) {
        return "not installed: this game build differs (seat-clip check or ped component not where expected)";
    }
    // SAFETY: the prologue is checked by detour_prologue; the replacement has the same ABI.
    let lookup_res = unsafe {
        hooks::detour_prologue(
            hooks::game_base(),
            hooks::game_size(),
            LOOKUP_RVA,
            &LOOKUP_PROLOGUE,
            lookup_hook as *const c_void,
            Some(&ORIGINAL_LOOKUP),
        )
    };
    match lookup_res {
        Ok(Some(_)) => {}
        Ok(None) => {
            return "not installed: the weapon animation lookup is already hooked (another copy of this mod?)"
        }
        Err(_) => {
            return "not installed: the weapon animation lookup's code differs from this game build"
        }
    }

    // SAFETY: SEAT_CLIPS_PROLOGUE is 17 bytes with no RIP-relative instructions; same ABI.
    let seat_res = unsafe {
        hooks::detour_prologue(
            hooks::game_base(),
            hooks::game_size(),
            SEAT_CLIPS_RVA,
            &SEAT_CLIPS_PROLOGUE,
            seat_clips_hook as *const c_void,
            Some(&ORIGINAL_SEAT_CLIPS),
        )
    };
    // SAFETY: SEAT_DRIVEBY_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let driveby_ok = bytes_match(SEAT_DRIVEBY_RVA, &SEAT_DRIVEBY_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    SEAT_DRIVEBY_RVA,
                    &SEAT_DRIVEBY_PROLOGUE,
                    seat_driveby_hook as *const c_void,
                    Some(&ORIGINAL_SEAT_DRIVEBY),
                )
            },
            Ok(Some(_))
        );
    READY.store(true, Ordering::Release);
    match (seat_res, driveby_ok) {
        (Ok(Some(_)), true) => "installed (lookup + seat-clips + seat-driveby)",
        (Ok(Some(_)), false) => "installed (lookup + seat-clips)",
        (Ok(None), true) => "installed (lookup + seat-driveby; seat-clips already hooked)",
        (Ok(None), false) => "installed (lookup only; seat-clips already hooked)",
        (Err(_), _) => "installed (lookup only; seat-clips prologue mismatch)",
    }
}

/// The player's ped (0 = none) and whether borrowing/seat-override is on. Called from the mod's tick.
pub fn set_player(ped: usize, enabled: bool) {
    PLAYER.store(ped, Ordering::Release);
    ENABLED.store(enabled, Ordering::Release);
}

pub fn borrowed() -> u32 {
    BORROWED.load(Ordering::Relaxed)
}

pub fn seat_overrides() -> u32 {
    SEAT_OVERRIDES.load(Ordering::Relaxed)
}

pub fn driveby_info_borrowed() -> u32 {
    DRIVEBY_INFO_BORROWED.load(Ordering::Relaxed)
}

/// Timestamp (`sys::now_ms()`) of the last `seat_clips_hook` override, or `0` if none since reset.
pub fn last_seat_override_ms() -> u64 {
    LAST_SEAT_OVERRIDE_MS.load(Ordering::Acquire)
}

/// Clears the per-vehicle seat-override & borrowed-layout flags (called on vehicle exit or change).
pub fn reset_seat_override() {
    LAST_SEAT_OVERRIDE_MS.store(0, Ordering::Release);
    BORROW_DRIVEBY_INFO.store(false, Ordering::Release);
}

/// Pure check: whether `seat_clips_hook` had to override `DriveBy_HasSeatClips` during the current
/// vehicle session (indicating the seat/bike has no native drive-by clips even for pistols).
pub(crate) const fn is_seat_override_active(last_override_ms: u64, entered_veh_ms: u64) -> bool {
    last_override_ms != 0 && last_override_ms >= entered_veh_ms
}

fn in_vehicle(ped: usize) -> bool {
    // SAFETY: `ped` is the live player ped the game passed in; the accessor's bytes were checked.
    unsafe {
        let comp71: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(COMP71_RVA));
        let c = comp71(rd::<u32>(ped + ENTITY_ID));
        c != 0 && is_in_vehicle_flags(rd::<u32>(c + COMP71_FLAGS))
    }
}

fn thread_in_check(tid: u32) -> bool {
    IN_CHECK.iter().any(|s| s.load(Ordering::Acquire) == tid)
}

/// Whether the game itself has seat clips for `info` (our hook passes the real key through while
/// this thread is inside the check, and calls the unhooked `DriveBy_HasSeatClips` trampoline).
fn game_has_seat_clips(ped: usize, info: usize, tid: u32) -> Option<bool> {
    let slot = IN_CHECK
        .iter()
        .find(|s| s.compare_exchange(0, tid, Ordering::AcqRel, Ordering::Relaxed).is_ok())?;
    let target = ORIGINAL_SEAT_CLIPS.load(Ordering::Acquire);
    let check_addr = if target != 0 {
        target
    } else {
        game_addr(SEAT_CLIPS_RVA)
    };
    // SAFETY: the check's bytes were verified at install; same arguments the game passes it.
    let ok = unsafe {
        let check: extern "C" fn(usize, usize) -> u8 = core::mem::transmute(check_addr);
        check(ped, info) != 0
    };
    slot.store(0, Ordering::Release);
    Some(ok)
}

extern "C" fn lookup_hook(out: *mut u32, ped: usize, info: usize, extra: usize) -> usize {
    // SAFETY: ORIGINAL_LOOKUP is published before the entry is patched.
    let original: extern "C" fn(*mut u32, usize, usize, usize) -> usize =
        unsafe { core::mem::transmute(ORIGINAL_LOOKUP.load(Ordering::Acquire)) };
    let enabled = ENABLED.load(Ordering::Acquire);
    let ped_matches = ped != 0 && info != 0 && ped == PLAYER.load(Ordering::Acquire);
    if enabled && ped_matches {
        let tid = sys::thread_id();
        // SAFETY: `info` is the game's weapon anim info for this call.
        let key = unsafe { rd::<u32>(info + ANIM_KEY) };
        let in_chk = thread_in_check(tid);
        if key != 0 && key != PISTOL_ANIM_KEY && !in_chk && in_vehicle(ped) {
            let has_clips = game_has_seat_clips(ped, info, tid);
            if should_borrow_pistol_key(enabled, ped_matches, key, in_chk, true, has_clips) {
                let mut stand_in = KeyBlock([0; 16]);
                stand_in.0[ANIM_KEY / 4] = PISTOL_ANIM_KEY;
                BORROWED.fetch_add(1, Ordering::Relaxed);
                return original(out, ped, &stand_in as *const KeyBlock as usize, extra);
            }
        }
    }
    original(out, ped, info, extra)
}

fn is_entry_valid_driver_info(entry: usize) -> bool {
    if entry == 0 {
        return false;
    }
    // SAFETY: `entry` was returned by the game's `sub_1451E0D00` from static `vehiclelayouts.meta`.
    let info = unsafe { rd::<usize>(entry + ENTRY_INFO_OFFSET) };
    if info == 0 {
        return false;
    }
    // SAFETY: `info` is the seat's `CVehicleDriveByInfo*` inside static `vehiclelayouts.meta`.
    let flags = unsafe { rd::<u8>(info + DRIVEBY_INFO_FLAGS_OFFSET) };
    let layout_id = unsafe { rd::<u32>(info + DRIVEBY_INFO_LAYOUT_ID_OFFSET) };
    is_valid_driver_driveby_info(info, flags, layout_id)
}

extern "C" fn seat_driveby_hook(ped: usize, layout_hash: u32, seat_info: usize) -> usize {
    // SAFETY: ORIGINAL_SEAT_DRIVEBY is published before the entry is patched.
    let original: extern "C" fn(usize, u32, usize) -> usize =
        unsafe { core::mem::transmute(ORIGINAL_SEAT_DRIVEBY.load(Ordering::Acquire)) };
    let real = original(ped, layout_hash, seat_info);
    let real_valid = is_entry_valid_driver_info(real);

    // Record any driver-enabled standard-seat entry as a candidate; `seat_clips_hook` only
    // promotes it to `CACHED_DRIVEBY_ENTRY` once `DriveBy_HasSeatClips` proves it has clips.
    if layout_hash == LAYOUT_HASH_STANDARD_SEAT
        && real_valid
        && CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire) == 0
    {
        CANDIDATE_DRIVEBY_ENTRY.store(real, Ordering::Release);
    }

    let enabled = ENABLED.load(Ordering::Acquire);
    let ped_matches = ped != 0 && ped == PLAYER.load(Ordering::Acquire);
    if enabled && ped_matches && layout_hash == LAYOUT_HASH_STANDARD_SEAT {
        let cached = CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire);
        let force = BORROW_DRIVEBY_INFO.load(Ordering::Acquire);
        if cached != 0 && (force || !real_valid) && in_vehicle(ped) {
            if should_borrow_driveby_entry(
                enabled,
                ped_matches,
                layout_hash,
                true,
                cached,
                force,
                real_valid,
            ) {
                if !real_valid {
                    DRIVEBY_INFO_BORROWED.fetch_add(1, Ordering::Relaxed);
                }
                return cached;
            }
        }
    }
    real
}

extern "C" fn seat_clips_hook(ped: usize, info: usize) -> u8 {
    // SAFETY: ORIGINAL_SEAT_CLIPS is published before the entry is patched.
    let original: extern "C" fn(usize, usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_SEAT_CLIPS.load(Ordering::Acquire)) };
    let real = original(ped, info);
    if real != 0 {
        // This seat's `CVehicleDriveByInfo` just passed `DriveBy_HasSeatClips` natively: promote
        // the candidate entry into the permanent verified cache so bikes can borrow it later.
        if CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire) == 0 {
            let cand = CANDIDATE_DRIVEBY_ENTRY.load(Ordering::Acquire);
            if cand != 0 {
                let _ = CACHED_DRIVEBY_ENTRY.compare_exchange(
                    0,
                    cand,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
            }
        }
        return real;
    }
    let enabled = ENABLED.load(Ordering::Acquire);
    let ped_matches = ped != 0 && info != 0 && ped == PLAYER.load(Ordering::Acquire);
    if enabled && ped_matches {
        let tid = sys::thread_id();
        // SAFETY: `info` is the game's weapon anim info for this call.
        let key = unsafe { rd::<u32>(info + ANIM_KEY) };
        let in_chk = thread_in_check(tid);
        if !in_chk && key != 0 && in_vehicle(ped) {
            // First try borrowing our verified car/seat `CVehicleDriveByInfo` so the game's own
            // `TaskPlayerDriveBy` (191) can run natively with real aiming/shooting animations!
            if CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire) != 0
                && !BORROW_DRIVEBY_INFO.load(Ordering::Acquire)
            {
                BORROW_DRIVEBY_INFO.store(true, Ordering::Release);
                let retry = original(ped, info);
                if retry != 0 {
                    DRIVEBY_INFO_BORROWED.fetch_add(1, Ordering::Relaxed);
                    return retry;
                }
            }
            if should_override_seat_clips(enabled, ped_matches, key, in_chk, true, real) {
                SEAT_OVERRIDES.fetch_add(1, Ordering::Relaxed);
                LAST_SEAT_OVERRIDE_MS.store(sys::now_ms(), Ordering::Release);
                return 1;
            }
        }
    }
    real
}
