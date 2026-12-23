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
//! 2. A paired detour on `DriveBy_HasSeatClips`: calls the original function (so cars and any seat
//!    where pistol-clip borrowing succeeds behave identically). If the seat STILL rejects a firearm
//!    for the seated/mounted player (e.g. motorcycles/bikes whose seat flags, allowlist, or clip
//!    table reject it), it returns `1` so the game keeps the gun in hand and runs its own drive-by
//!    task with the weapon's real ammo and damage. Every other ped, and the player on foot, are
//!    untouched.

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
static PLAYER: AtomicUsize = AtomicUsize::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
/// Lookups answered with the pistol's set (for the log).
static BORROWED: AtomicU32 = AtomicU32::new(0);
/// `DriveBy_HasSeatClips` calls overridden to `1` on seats/bikes that rejected even the pistol set.
static SEAT_OVERRIDES: AtomicU32 = AtomicU32::new(0);
/// Timestamp (`sys::now_ms()`) of the most recent `seat_clips_hook` override for the current vehicle.
static LAST_SEAT_OVERRIDE_MS: AtomicU64 = AtomicU64::new(0);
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
    READY.store(true, Ordering::Release);
    match seat_res {
        Ok(Some(_)) => "installed (lookup + seat-clips)",
        Ok(None) => "installed (lookup only; seat-clips already hooked)",
        Err(_) => "installed (lookup only; seat-clips prologue mismatch)",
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

/// Timestamp (`sys::now_ms()`) of the last `seat_clips_hook` override, or `0` if none since reset.
pub fn last_seat_override_ms() -> u64 {
    LAST_SEAT_OVERRIDE_MS.load(Ordering::Acquire)
}

/// Clears the per-vehicle seat-override timestamp (called on vehicle exit or vehicle change).
pub fn reset_seat_override() {
    LAST_SEAT_OVERRIDE_MS.store(0, Ordering::Release);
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

extern "C" fn seat_clips_hook(ped: usize, info: usize) -> u8 {
    // SAFETY: ORIGINAL_SEAT_CLIPS is published before the entry is patched.
    let original: extern "C" fn(usize, usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_SEAT_CLIPS.load(Ordering::Acquire)) };
    let real = original(ped, info);
    if real != 0 {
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
            if should_override_seat_clips(enabled, ped_matches, key, in_chk, true, real) {
                SEAT_OVERRIDES.fetch_add(1, Ordering::Relaxed);
                LAST_SEAT_OVERRIDE_MS.store(sys::now_ms(), Ordering::Release);
                return 1;
            }
        }
    }
    real
}
