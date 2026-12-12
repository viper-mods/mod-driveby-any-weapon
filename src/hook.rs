//! Lets the game's own drive-by use any weapon.
//!
//! How the game decides (game 1.0.2.1, measured on the Mac headless game 2026-12-12):
//! - In a car, `TaskPlayerInVehicle` (task 156) only starts its drive-by (task 191 with the gun
//!   task 18 under it) while `Ped_HasUsableDriveByGun` holds, and the in-vehicle weapon picker
//!   (`InVehicle_PickWeaponState`) puts away, or refuses to draw, any weapon the seat has no
//!   drive-by animations for. Both ask `DriveBy_HasSeatClips(ped, weaponAnimInfo)` (game
//!   0x141466E70).
//! - That check first turns the weapon's animation key (`weaponAnimInfo + 0x20`) into an
//!   animation set with `WeaponAnim_LookupSet(out, ped, weaponAnimInfo, 0)` (game 0x1409C9560),
//!   then asks the game's clip database for that set in the current seat. A pistol (key
//!   0xDF1F5308) has seat clips: the check is 1. The assault rifle (key 0x99099ECD) has none: 0,
//!   so a seated player's rifle is put away and RB only plays the empty-handed gesture (task 76,
//!   the middle finger).
//! - The weapon anim info is shared by every ped holding that weapon (an NPC's rifle has the same
//!   pointer), so it must not be changed. `WeaponAnim_LookupSet` reads only `+0x20` of it.
//!
//! The fix: a detour on `WeaponAnim_LookupSet`. For the player only, only while seated in a
//! vehicle, and only when the game itself finds no seat clips for the weapon, the lookup is made
//! with the pistol's key in a stand-in block. The game then keeps the weapon in the player's hand,
//! starts its own drive-by task with it and plays its own pistol drive-by animations; the shots
//! are the weapon's own (the clip empties, the game's damage). Every other ped, and the player on
//! foot, are untouched.

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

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
const SEAT_CLIPS_SIG: [u8; 17] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x80, 0x01,
    0x00, 0x00,
];
/// `PedComponent71* GetPedComponent71(u32 entityId)`: byte +0x10 bit 0x20 = in a vehicle (what
/// the in-vehicle task itself tests before it reads the vehicle at +0x898).
const COMP71_RVA: u32 = 0x04DD_7540;
const COMP71_SIG: [u8; 16] = [
    0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x06, 0x00, 0x75, 0x3A, 0x81,
    0xE1,
];
const COMP71_FLAGS: usize = 0x10;
const COMP71_IN_VEHICLE: u8 = 0x20;
const ENTITY_ID: usize = 0x9C;
/// The pistol's animation key: its set has drive-by clips for every seat we tried.
const PISTOL_ANIM_KEY: u32 = 0xDF1F_5308;
const ANIM_KEY: usize = 0x20;

static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static PLAYER: AtomicUsize = AtomicUsize::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
/// Lookups answered with the pistol's set (for the log).
static BORROWED: AtomicU32 = AtomicU32::new(0);
/// Threads inside our own seat-clip check (its inner lookup must see the weapon's real key).
static IN_CHECK: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

#[repr(C, align(16))]
struct KeyBlock([u32; 16]);

fn bytes_match(rva: u32, sig: &[u8]) -> bool {
    let addr = game_addr(rva);
    let Some(r) = sys::query(addr) else { return false };
    if !r.readable() || addr + sig.len() > r.base + r.size {
        return false;
    }
    // SAFETY: committed, readable, in range.
    unsafe { core::slice::from_raw_parts(addr as *const u8, sig.len()) == sig }
}

/// Installs the detour once. Returns a line for the log.
pub fn install() -> &'static str {
    if READY.load(Ordering::Acquire) {
        return "already installed";
    }
    if !bytes_match(SEAT_CLIPS_RVA, &SEAT_CLIPS_SIG) || !bytes_match(COMP71_RVA, &COMP71_SIG) {
        return "not installed: this game build differs (seat-clip check or ped component not where expected)";
    }
    // SAFETY: the prologue is checked by detour_prologue; the replacement has the same ABI.
    let r = unsafe {
        hooks::detour_prologue(
            hooks::game_base(),
            hooks::game_size(),
            LOOKUP_RVA,
            &LOOKUP_PROLOGUE,
            lookup_hook as *const c_void,
            Some(&ORIGINAL),
        )
    };
    match r {
        Ok(Some(_)) => {
            READY.store(true, Ordering::Release);
            "installed"
        }
        Ok(None) => "not installed: the weapon animation lookup is already hooked (another copy of this mod?)",
        Err(_) => "not installed: the weapon animation lookup's code differs from this game build",
    }
}

/// The player's ped (0 = none) and whether borrowing is on. Called from the mod's tick.
pub fn set_player(ped: usize, enabled: bool) {
    PLAYER.store(ped, Ordering::Release);
    ENABLED.store(enabled, Ordering::Release);
}

pub fn borrowed() -> u32 {
    BORROWED.load(Ordering::Relaxed)
}

fn in_vehicle(ped: usize) -> bool {
    // SAFETY: `ped` is the live player ped the game passed in; the accessor's bytes were checked.
    unsafe {
        let comp71: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(COMP71_RVA));
        let c = comp71(rd::<u32>(ped + ENTITY_ID));
        c != 0 && rd::<u8>(c + COMP71_FLAGS) & COMP71_IN_VEHICLE != 0
    }
}

/// Whether the game itself has seat clips for `info` (our hook passes the real key through while
/// this thread is inside the check).
fn game_has_seat_clips(ped: usize, info: usize, tid: u32) -> Option<bool> {
    let slot = IN_CHECK
        .iter()
        .find(|s| s.compare_exchange(0, tid, Ordering::AcqRel, Ordering::Relaxed).is_ok())?;
    // SAFETY: the check's bytes were verified at install; same arguments the game passes it.
    let ok = unsafe {
        let check: extern "C" fn(usize, usize) -> u8 = core::mem::transmute(game_addr(SEAT_CLIPS_RVA));
        check(ped, info) != 0
    };
    slot.store(0, Ordering::Release);
    Some(ok)
}

extern "C" fn lookup_hook(out: *mut u32, ped: usize, info: usize, extra: usize) -> usize {
    // SAFETY: ORIGINAL is published before the entry is patched.
    let original: extern "C" fn(*mut u32, usize, usize, usize) -> usize =
        unsafe { core::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    if ENABLED.load(Ordering::Acquire) && ped != 0 && info != 0 && ped == PLAYER.load(Ordering::Acquire) {
        let tid = sys::thread_id();
        // SAFETY: `info` is the game's weapon anim info for this call.
        let key = unsafe { rd::<u32>(info + ANIM_KEY) };
        if key != PISTOL_ANIM_KEY
            && !IN_CHECK.iter().any(|s| s.load(Ordering::Acquire) == tid)
            && in_vehicle(ped)
            && game_has_seat_clips(ped, info, tid) == Some(false)
        {
            let mut stand_in = KeyBlock([0; 16]);
            stand_in.0[ANIM_KEY / 4] = PISTOL_ANIM_KEY;
            BORROWED.fetch_add(1, Ordering::Relaxed);
            return original(out, ped, &stand_in as *const KeyBlock as usize, extra);
        }
    }
    original(out, ped, info, extra)
}
