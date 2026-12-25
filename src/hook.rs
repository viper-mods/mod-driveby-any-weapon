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
use viper_rt::win32;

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
/// `DriveBySeatEntry* LookupSeatDriveByTable(void* layoutTable, CVehicle* veh)` (`0x1451E0E80`).
/// Four direct `call rel32` sites bypass `GetSeatDriveByEntry` (`0x1451E0D00`):
/// - `0x1417A08ED`: seat drive-by capability check
/// - `0x14360A691` & `0x14360A991`: MoVE drive-by animation clipset loaders
/// - `0x1446CF034`: `TaskPlayerDriveBy` clipset streamer (`0x1446CEEF0`)
const TABLE_DRIVEBY_RVA: u32 = 0x051E_0E80;
const TABLE_DRIVEBY_CALL_SITES: [u32; 4] = [0x017A_08ED, 0x0360_A691, 0x0360_A991, 0x046C_F034];
/// Verified `je abort` guards (`test rcx, rcx; je ...`) immediately preceding each of the 4
/// `call 0x1451E0E80` sites. When a bike's `CSeatInfo + 0x28` (`layoutTable`) is `NULL`, these
/// skipped `table_driveby_hook` completely. After all 4 calls are redirected to `table_driveby_hook`,
/// NOPing these guards lets `table_driveby_hook(0, veh)` return `0` for NPCs (taking the exact same
/// `test rax, rax; je abort` right after the call) while lending a verified entry for the player's bike.
const TABLE_NULL_GUARD_1: (u32, &[u8]) = (0x017A_08E8, &[0x74, 0xDD]);
const TABLE_NULL_GUARD_2: (u32, &[u8]) = (0x0360_A688, &[0x0F, 0x84, 0x3F, 0x01, 0x00, 0x00]);
const TABLE_NULL_GUARD_3: (u32, &[u8]) = (0x0360_A988, &[0x0F, 0x84, 0x46, 0x01, 0x00, 0x00]);
const TABLE_NULL_GUARD_4: (u32, &[u8]) = (0x046C_F02B, &[0x0F, 0x84, 0xAD, 0x00, 0x00, 0x00]);
/// `bool SeatWeaponAllowlist(CPed* ped, CVehicle* veh, u32 animSet, u32 layoutId)` (`0x14385A970`).
/// Called by `DriveBy_HasSeatClips` (`0x141466FB6`) and `0x1436C9DDD`.
const SEAT_ALLOWLIST_RVA: u32 = 0x0385_A970;
/// sub rsp, 0x48; movabs r10, 0x700000007; lea rax, [rsp+0x24] (19 bytes, no RIP-relative bytes).
const SEAT_ALLOWLIST_PROLOGUE: [u8; 19] = [
    0x48, 0x83, 0xEC, 0x48, 0x49, 0xBA, 0x07, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00, 0x48, 0x8D,
    0x44, 0x24, 0x24,
];
/// `bool Ped_HasUsableDriveByGun(CPed* ped)` (`0x14158F000`).
/// Called by `TaskPlayerInVehicle` (`0x141A700D8`) to enter State 9 (`TaskPlayerDriveBy`).
/// Checks `CWeaponInfo::HasFlag(0xD7)` (`0x14158F180`) BEFORE `DriveBy_HasSeatClips`, blocking
/// rifles/shotguns/snipers/heavy weapons that lack flag `0xD7` from ever starting native drive-by.
const USABLE_GUN_RVA: u32 = 0x0158_F000;
/// push r15/r14/r12/rsi/rdi/rbp/rbx; sub rsp, 0x20; mov esi, [rcx+0x9C] (20 bytes, no RIP-rel).
const USABLE_GUN_PROLOGUE: [u8; 20] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0xB1,
    0x9C, 0x00, 0x00, 0x00,
];
/// Inner helpers verified inside `Ped_HasUsableDriveByGun` (`0x14158F000..0x14158F16F`).
const PED_INTEL_RVA: u32 = 0x04F3_A1D0;
const PED_WMGR_RVA: u32 = 0x050E_1520;
const PED_DRIVEBY_COMP_RVA: u32 = 0x04D9_F7C0;
const DRIVEBY_STATE_FLAG_RVA: u32 = 0x0527_2F60;
const PED_BLOCK_FLAG_RVA: u32 = 0x0098_B620;
const WEAPON_HAS_FLAG_RVA: u32 = 0x050E_1330;
const WEAPON_FLAG_FIREARM: u32 = 0x19;
const PED_BLOCK_FLAG_HASH: u32 = 0x981F_195B;
const DRIVEBY_COMP_INVALID_LAYOUT: u32 = 0x438A_CF8C;
/// `void BuildWeaponAnimQuery(void* out, CPed* ped)` (`0x142C7A710`).
/// Calls `WeaponAnim_LookupSet` at `0x142C7A776` (`[out+0x0C]`), then reads `weaponAnimInfo+0x20`
/// directly into `[out+0x14]` (`0x142C7A799`), bypassing `lookup_hook`.
const BUILD_ANIM_QUERY_RVA: u32 = 0x02C7_A710;
/// push r14/rsi/rdi/rbp/rbx; sub rsp, 0x30; mov rsi, rcx; mov rdi, rdx (16 bytes, no RIP-rel).
const BUILD_ANIM_QUERY_PROLOGUE: [u8; 16] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xD7,
];
/// `bool InVehicle_CanUseWeapon(CPed* ped, CWeaponInfo* info, void* flags)` (`0x141466850`).
/// Rejects 2H/restricted firearms via `CWeaponInfo::HasFlag(0x71)` / `HasFlag(0x55)` before
/// `DriveBy_HasSeatClips` (`0x141466A93`).
const CAN_USE_WEAPON_RVA: u32 = 0x0146_6850;
/// push r15..rbx; sub rsp, 0xD8 (19 bytes, no RIP-rel).
const CAN_USE_WEAPON_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8,
    0x00, 0x00, 0x00,
];
/// `bool CanStartDriveBy(CPed* ped, u32 seatIdx, CVehicle* veh, i32 weaponIdx, u8 checkSeat)` (`0x1417A0950`).
/// Called at `TaskPlayerInVehicle` (`0x141A7001B`) BEFORE `Ped_HasUsableDriveByGun` (`0x141A700D8`).
const CAN_START_DRIVEBY_RVA: u32 = 0x017A_0950;
/// push r15/r14/r12/rsi/rdi/rbp/rbx; sub rsp, 0x40; test rcx, rcx (17 bytes, no RIP-rel).
const CAN_START_DRIVEBY_PROLOGUE: [u8; 17] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x48, 0x85,
    0xC9,
];
/// `bool DriveByMoveBuilder(void* ctx, void* outQuery, u8* outHasGunAnim)` (`0x143608CA0`).
/// At `0x143608D8E..0x143608DAD`, checks `CWeaponInfo` bits `+0x351 & 0x80`, `+0x348 & 0x10`,
/// `+0x34C & 0x20` before setting `*outHasGunAnim = 1`, then calls `WeaponAnim_LookupSet`.
const MOVE_BUILDER_RVA: u32 = 0x0360_8CA0;
/// push r15..rbx; sub rsp, 0x38 (16 bytes, no RIP-rel).
const MOVE_BUILDER_PROLOGUE: [u8; 16] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38,
];
/// `bool DriveByMoveBuilder2(void* ctx, void* outQuery, u8* outHasGunAnim)` (`0x143606AC0`).
/// Twin of `0x143608CA0` with 3 callers (`0x1436069E5`, `0x14360835D`, `0x143608E66`). Checks the
/// exact same `CWeaponInfo` bits (`+0x351 & 0x80`, `+0x348 & 0x10`, `+0x34C & 0x20`) at
/// `0x143606B8E..0x143606BB5` before setting `*outHasGunAnim = 1`.
const MOVE_BUILDER2_RVA: u32 = 0x0360_6AC0;
/// push r15/r14/r12/rsi/rdi/rbp/rbx; sub rsp, 0x140 (17 bytes, no RIP-rel).
const MOVE_BUILDER2_PROLOGUE: [u8; 17] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x40, 0x01, 0x00,
    0x00,
];
/// `void UpdatePedVehWeaponFlag(CPed* ped)` (`0x141A6F630`).
/// Called by `TaskPlayerInVehicle` (`0x141A6F5F1`), `TaskAimGunVehicleDriveBy` (`0x1446C0EAB`,
/// `0x1446C101B`), and `TaskInVehicleSeat` (`0x14158E450`, `0x14158EF86`). Sets
/// `PedComponent71 + 0x54F |= 1` when aiming/firing in a vehicle, but aborts at `0x141A6F7B6`
/// (`cmp eax, 2`) for 2H weapons.
const VEH_WEAPON_FLAG_RVA: u32 = 0x01A6_F630;
/// push rsi/rdi/rbp/rbx; sub rsp, 0x38; mov rdi, rcx; mov ecx, [rcx+0x9C] (17 bytes, no RIP-rel).
const VEH_WEAPON_FLAG_PROLOGUE: [u8; 17] = [
    0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38, 0x48, 0x89, 0xCF, 0x8B, 0x89, 0x9C, 0x00, 0x00,
    0x00,
];
/// Helpers verified inside `UpdatePedVehWeaponFlag` (`0x141A6F737..0x141A6F77B`).
const PED_PLAYER_INFO_RVA: u32 = 0x04DA_6540;
const PLAYER_AIMING_A_RVA: u32 = 0x0089_E730;
const PLAYER_AIMING_B_RVA: u32 = 0x0089_F280;
/// `bool RequiresAimBeforeFire(void* aimCtrl)` (`0x14089EB10`).
/// Called by both `IsPlayerAimingInVehicle` (`0x14089E920` -> `0x14089E994`) and
/// `IsPlayerFiringInVehicle` (`0x14089F280` -> `0x14089F30F`). Checks `[CWeaponInfo + 0x351] & 0x20`
/// and `[CWeaponInfo + 0x362] & 0x20` (`0x14089EB33..0x14089EB45`) and returns `1` for 2H guns,
/// causing both `IsPlayerAimingInVehicle` and `IsPlayerFiringInVehicle` to return `0` on bikes
/// (verified in `v0.3.3-beta.6` log: `vtype=7`, `oh=0`, `p54f=0x0` while holding fire).
const AIM_FIRE_BLOCK_RVA: u32 = 0x0089_EB10;
/// push r14/rsi/rdi/rbx; sub rsp, 0x28; mov rsi, [rcx+8]; mov rdi, rcx (16 bytes, no RIP-rel).
const AIM_FIRE_BLOCK_PROLOGUE: [u8; 16] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x71, 0x08, 0x48, 0x89, 0xCF,
];
/// `WeaponAnimInfo* GetEquippedWeaponAnimInfo(CPed* ped, u8 slot)` (`0x144EDCC30`).
const EQUIPPED_ANIM_INFO_RVA: u32 = 0x04ED_CC30;
/// `bool IsPedHoldingTwoHandedWeapon(CPed* taggedPed)` (`0x140C455C0`).
/// Masks `rcx & !0xF`, reads `WeaponAnimInfo + 0x110/+0x118`, and returns `1` when
/// `([+0x1C] & ~1) == 2` (2H weapon). Called by `TaskPlayerDriveBy` (`0x1417A0360`),
/// `TaskAimGunVehicleDriveBy` (`0x1446CDF04`), `0x140BA4355`, and `0x14473D273`.
const IS_TWO_HANDED_RVA: u32 = 0x00C4_55C0;
/// sub rsp, 0x28; and rcx, -0x10; mov rax, [rcx+0x20]; mov edx, [rcx+0x9C] (18 bytes, no RIP-rel).
const IS_TWO_HANDED_PROLOGUE: [u8; 18] = [
    0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0xE1, 0xF0, 0x48, 0x8B, 0x41, 0x20, 0x8B, 0x91, 0x9C, 0x00,
    0x00, 0x00,
];
/// `DriveBy_CanUseClipSet(CPed*, WeaponAnimInfo*) -> u8` (`0x141466E70`, game 1.0.2.1):
/// called by both `CTaskPlayerDriveBy::ChooseDriveByState` gates (`0x142E61AA0`, `0x144707120`),
/// `InVehicle_CanUseWeapon` (`0x141466A93`), and `Ped_HasUsableDriveByGun` (`0x14158F07D`).
/// Clean 17-byte prologue with zero RIP-relative bytes (`0x141466E70..0x141466E81`).
const CAN_USE_CLIPSET_RVA: u32 = 0x0146_6E70;
const CAN_USE_CLIPSET_PROLOGUE: [u8; 17] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x80, 0x01,
    0x00, 0x00,
];
/// `CTaskPlayerDriveBy::ChooseDriveByState(CTask*, CPed*) -> i32` (`0x144AC7B60`, game 1.0.2.1):
/// called every frame by `CTaskPlayerDriveBy::State_1_Idle_OnUpdate` (`0x144ACAD60` -> `0x144ACAFA0`,
/// vehicle `+0x898`). Returns `1` (stay idle / hands on handlebars) or `2` (`State_DriveBy` ->
/// `0x144ACB540` spawns `CTaskVehicleGun`).
/// Clean 16-byte prologue with zero RIP-relative bytes (`0x144AC7B60..0x144AC7B70`).
const CHOOSE_DRIVEBY_STATE_RVA: u32 = 0x04AC_7B60;
const CHOOSE_DRIVEBY_STATE_PROLOGUE: [u8; 16] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC,
    0x68,
];
/// `CTaskPlayerDriveBy::CanDoDriveBy(CTask*, CPed*, CVehicle*) -> u8` (`0x144AC8A50`, game 1.0.2.1):
/// called at `0x144AC815D` inside `ChooseDriveByState`; returning `1` transitions immediately to
/// State `2` (`CTaskVehicleGun` aim/shoot).
/// Clean 15-byte prologue with zero RIP-relative bytes (`0x144AC8A50..0x144AC8A5F`).
const CAN_DO_DRIVEBY_RVA: u32 = 0x04AC_8A50;
const CAN_DO_DRIVEBY_PROLOGUE: [u8; 15] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x28, 0x01, 0x00, 0x00,
];
/// `IsPlayerFiringInVehicle(AimCtrl*, u8 checkBlock) -> u8` (`0x14089F280`, game 1.0.2.1):
/// called by 20 sites including `CTaskAimGunVehicleDriveBy::WantsToFire` (`0x14179014B`) and
/// `UpdatePedVehWeaponFlag` (`0x141A6F776`). On motorcycles (`vtype=7`), `0x14089F1C0(7)` reads
/// control `0xA3` instead of car `0x128`, returning `0` while the player's drive-by fire button
/// is held (`why=0x11`, `cds=0/133`).
/// Clean 14-byte prologue with zero RIP-relative bytes (`0x14089F280..0x14089F28E`).
const IS_PLAYER_FIRING_PROLOGUE: [u8; 14] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x40,
];
/// `IsPlayerAimingInVehicle(AimCtrl*, u8, u32, u8, u8, u8) -> u8` (`0x14089E730`, game 1.0.2.1):
/// called by 45 sites including `CTaskAimGunVehicleDriveBy::WantsToAim` (`0x14178FFF0` ->
/// `0x14179007A`), `UpdatePedVehWeaponFlag` (`0x141A6F768`, `0x141A6F89D`), and
/// `IsPlayerFiringInVehicle` (`0x14089F3B1`). On motorcycles (`vtype=7`), `GetVehAimControl`
/// (`0x140D2F570`) reads `[control + 0x2CD8]` instead of car `[control + 0x2EEC]`, returning `0`
/// even while aiming/firing so `CTaskAimGunVehicleDriveBy` immediately exits to Outro (`State 1`).
/// Clean 16-byte prologue with zero RIP-relative bytes (`0x14089E730..0x14089E740`).
const IS_PLAYER_AIMING_PROLOGUE: [u8; 16] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC,
    0x28,
];
/// `CTaskPlayerDriveBy::State_2_OnEnter(CTask*, CPed*)` (`0x144ACB540`, game 1.0.2.1):
/// allocates and starts `CTaskVehicleGun` (`0x141098690`). Read-only player-entry telemetry
/// counter (`s2=N`) confirming whether `State_2` actually started on motorcycles.
/// Clean 18-byte prologue with zero RIP-relative bytes (`0x144ACB540..0x144ACB552`).
const STATE2_ENTER_RVA: u32 = 0x04AC_B540;
const STATE2_ENTER_PROLOGUE: [u8; 18] = [
    0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x38, 0x04, 0x00, 0x00, 0xC6, 0x81, 0x35, 0x01,
    0x00, 0x00, 0x00,
];
/// `IsPlayerAimingInVehicleRaw(AimCtrl*, u8 checkBlock) -> u8` (`0x14089F3F0`, game 1.0.2.1):
/// called directly every frame by `CPlayerPedTargeting::Update` (`0x14089E410` -> `0x14089E41E`)
/// to populate `[aim_ctrl + 0xCB3] & 2` and `[aim_ctrl + 0xCB2] & 0x10` (bypassing our
/// `IsPlayerAimingInVehicle` `0x14089E730` hook). On motorcycles (`vtype=7`), calls
/// `GetVehAimControl` (`0x140D2F570`) which reads `[control + 0x2CD8]` instead of car `0x2EEC`.
/// Clean 14-byte prologue with zero RIP-relative bytes (`0x14089F3F0..0x14089F3FE`).
const AIMING_RAW_RVA: u32 = 0x0089_F3F0;
const AIMING_RAW_PROLOGUE: [u8; 14] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8B, 0x59, 0x08,
];
/// `CTaskAimGunVehicleDriveBy::CanFireInner(CTask*, CPed*) -> u32` (`0x1446CF9F0`, game 1.0.2.1):
/// called by `CanFire` (`0x1446CF9A0`) in `State_1_Intro`, `State_2_Aim`, and `State_3_Fire`.
/// Returns `1` to allow entering/staying in `State_3_Fire` (native shot + recoil animation),
/// `0x1C5` if blocked by seat flag `[seatInfo + 0x35] & 0x10`, `0x1E0` if blocked by `0x140D1C240`
/// (which has an inline 2H check at `0x140D1C2B0`), or `0x1DF` if out of ammo.
/// Clean 15-byte prologue with zero RIP-relative bytes (`0x1446CF9F0..0x1446CF9FF`).
const CAN_FIRE_INNER_RVA: u32 = 0x046C_F9F0;
const CAN_FIRE_INNER_PROLOGUE: [u8; 15] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCF,
];
/// `GetFireTriggerAxis(AimCtrl*) -> f32` (`0x14089ED30`, game 1.0.2.1):
/// called by 5 sites including the weapon's continuous full-auto trigger controller (`0x142C81146`),
/// weapon trigger pressure query (`0x142C7D4B3`), `IsTriggerHalfPressed` (`0x14089EA9E`), and
/// `IsPlayerFiringInVehicle` (`0x14089F299`). On motorcycles (`vtype=7`), reads `GetVehFireControl(7)`
/// (`0xA3`) and returns `0.0`, causing full-auto Uzis/SMGs/MGs to release the trigger after each
/// shot and fire single-shot like a semi-auto pistol.
/// Clean 16-byte prologue with zero RIP-relative bytes (`0x14089ED30..0x14089ED40`).
const FIRE_TRIGGER_AXIS_RVA: u32 = 0x0089_ED30;
const FIRE_TRIGGER_AXIS_PROLOGUE: [u8; 16] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8, 0x29, 0x74, 0x24,
    0x30,
];
/// Vehicle drive-by layout hashes verified in `IsVehicleDriveByLayout` (`0x1452DD750`),
/// `GetSeatDriveByEntry` (`0x1451E0D00`), and `GetSeatDriveByLayoutHash` (`0x1450E18B0`):
/// - `0x579F_FAC8` (`1470102216`): standard seated vehicle drive-by
/// - `0x9B59_E553`: mode-2 (`PedComponent71 + 0x544 == 2`) vehicle/bike/mount drive-by (`table + 0x30`)
/// - `0x77F4_B616`: mode-3 (`PedComponent71 + 0x544 == 3`) leaning/hanging drive-by (`table + 0x38`)
pub(crate) const LAYOUT_HASH_STANDARD_SEAT: u32 = 0x579F_FAC8;
pub(crate) const LAYOUT_HASH_MODE2_SEAT: u32 = 0x9B59_E553;
pub(crate) const LAYOUT_HASH_MODE3_SEAT: u32 = 0x77F4_B616;

/// Pure check matching `IsVehicleDriveByLayout` (`0x1452DD750`).
pub(crate) const fn is_vehicle_driveby_layout_hash(layout_hash: u32) -> bool {
    layout_hash == LAYOUT_HASH_STANDARD_SEAT
        || layout_hash == LAYOUT_HASH_MODE2_SEAT
        || layout_hash == LAYOUT_HASH_MODE3_SEAT
}
/// `CVehicleMetadataMgr` layout table lookup helper (`0x1451E0DB0`), used to verify the
/// `LAYOUT_MGR_RVA` / `LAYOUT_POOL_BASE_RVA` globals for cold-start bike bootstrapping.
const LAYOUT_LOOKUP_RVA: u32 = 0x051E_0DB0;
const LAYOUT_LOOKUP_SIG: [u8; 17] = [
    0x56, 0x57, 0x85, 0xC9, 0x0F, 0x84, 0xBF, 0x00, 0x00, 0x00, 0x4C, 0x8B, 0x05, 0x47, 0xED,
    0xE0, 0x04,
];
/// Global pointer to the seat drive-by layout manager (`0x149FEFB08`, loaded at `0x1451E0DBA`).
const LAYOUT_MGR_RVA: u32 = 0x09FE_FB08;
/// Global pool base for 32-bit layout table offsets (`0x14AB83EC0`, loaded at `0x1451E0DE9`).
const LAYOUT_POOL_BASE_RVA: u32 = 0x0AB8_3EC0;
/// Offset of `CVehicleDriveByInfo*` inside the entry returned by `sub_1451E0D00`.
const ENTRY_INFO_OFFSET: usize = 0x10;
/// Offset of the seat layout ID (`u32`) inside `CVehicleDriveByInfo`.
const DRIVEBY_INFO_LAYOUT_ID_OFFSET: usize = 0x08;
/// Offset of the primary MoVE clipset hash (`u32`) inside `CVehicleDriveByInfo` (`0x140323FA2`).
const DRIVEBY_INFO_CLIPSET_OFFSET: usize = 0x10;
/// Offset of the alternate MoVE clipset hash (`u32`) inside `CVehicleDriveByInfo` (`0x140323F80`).
const DRIVEBY_INFO_ALT_CLIPSET_OFFSET: usize = 0x14;
/// Offset of the `u32` seat drive-by flags inside `CVehicleDriveByInfo`:
/// - `*(u32*)(info + 0x18) & 0x0400_0008 == 0x08` aborts `TaskPlayerDriveBy` (`0x140FE21CD`)
/// - `*(u8*)(info + 0x19) & 0x40` disables driver drive-by (`0x141466F89`)
/// - `*(u8*)(info + 0x1A) & 0x40` aborts `TaskPlayerDriveBy` (`0x140FE220A`)
const DRIVEBY_INFO_FLAGS_U32_OFFSET: usize = 0x18;
const DRIVEBY_INFO_DRIVER_DISABLE_BIT: u8 = 0x40;
const DRIVEBY_INFO_TASK_BLOCK_MASK: u32 = 0x0400_0008;
const DRIVEBY_INFO_TASK_BLOCK_VAL: u32 = 0x0000_0008;
const DRIVEBY_INFO_TASK_BLOCK_B_BIT: u8 = 0x40;
/// `PedComponent71* GetPedComponent71(u32 entityId)`: dword +0x10 bit 0x20 = seated in a vehicle,
/// bit 0x800 = mounted seat (matching `sub_144E589B0` in game 1.0.2.1).
const COMP71_RVA: u32 = 0x04DD_7540;
const COMP71_SIG: [u8; 16] = [
    0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x06, 0x00, 0x75, 0x3A, 0x81,
    0xE1,
];
const COMP71_FLAGS: usize = 0x10;
const COMP71_SEAT_LAYOUT_HASH: usize = 0x724;
const COMP71_IN_VEHICLE: u32 = 0x20;
const COMP71_ON_MOUNT: u32 = 0x800;
const ENTITY_ID: usize = 0x9C;
/// The pistol's animation key: its set has drive-by clips for standard vehicle seats.
const PISTOL_ANIM_KEY: u32 = 0xDF1F_5308;
const ANIM_KEY: usize = 0x20;
/// Number of distinct `(seat_layout_hash, layout_hash)` pairs cached with their own live-verified
/// `DriveBySeatEntry*` (keeps cars, bikes, boats, etc. isolated so a car entry never poisons a bike).
const LAYOUT_CACHE_SLOTS: usize = 8;

static ORIGINAL_LOOKUP: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SEAT_CLIPS: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SEAT_DRIVEBY: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SEAT_ALLOWLIST: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_USABLE_GUN: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_BUILD_ANIM_QUERY: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CAN_USE_WEAPON: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CAN_START_DRIVEBY: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_MOVE_BUILDER: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_MOVE_BUILDER2: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_VEH_WEAPON_FLAG: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_AIM_FIRE_BLOCK: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_IS_TWO_HANDED: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CAN_USE_CLIPSET: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CHOOSE_DRIVEBY_STATE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CAN_DO_DRIVEBY: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_IS_PLAYER_FIRING: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_IS_PLAYER_AIMING: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_STATE2_ENTER: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_AIMING_RAW: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CAN_FIRE_INNER: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_FIRE_TRIGGER_AXIS: AtomicUsize = AtomicUsize::new(0);
static PLAYER: AtomicUsize = AtomicUsize::new(0);
static PLAYER_VEH: AtomicUsize = AtomicUsize::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static PLAYER_AIM_INPUT: AtomicBool = AtomicBool::new(false);
static PLAYER_FIRE_INPUT: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
/// Direct `sub_1451E0E80` call sites (`0x1446CF034`, `0x14360A691/991`, `0x1417A08ED`) that
/// borrowed a verified `DriveBySeatEntry*` for the player's bike/vehicle.
static TABLE_DRIVEBY_BORROWED: AtomicU32 = AtomicU32::new(0);
/// Lookups answered with the pistol's set (for the log).
static BORROWED: AtomicU32 = AtomicU32::new(0);
/// `DriveBy_HasSeatClips` calls overridden to `1` on seats/bikes that rejected even the pistol set.
static SEAT_OVERRIDES: AtomicU32 = AtomicU32::new(0);
/// `SeatWeaponAllowlist` (`0x14385A970`) calls passed for the local player in a vehicle.
static ALLOWLIST_OVERRIDES: AtomicU32 = AtomicU32::new(0);
/// `Ped_HasUsableDriveByGun` (`0x14158F000`) calls unblocked when `CWeaponInfo` lacked flag `0xD7`.
static USABLE_GUN_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
/// `BuildWeaponAnimQuery` (`0x142C7A710`) calls where `[out+0x14]` was synced to `PISTOL_ANIM_KEY`.
static QUERY_KEYS_SYNCED: AtomicU32 = AtomicU32::new(0);
/// `InVehicle_CanUseWeapon` (`0x141466850`) calls unblocked for 2H firearms.
static CAN_USE_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
/// `CanStartDriveBy` (`0x1417A0950`) calls unblocked for seats/bikes with a usable drive-by gun.
static CAN_START_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
/// `DriveByMoveBuilder` (`0x143608CA0`) calls where `*outHasGunAnim` was forced to `1` for 2H guns.
static MOVE_GUN_ANIM_FORCED: AtomicU32 = AtomicU32::new(0);
/// `DriveByMoveBuilder2` (`0x143606AC0`) calls where `*outHasGunAnim` was forced to `1` for 2H guns.
static MOVE2_GUN_ANIM_FORCED: AtomicU32 = AtomicU32::new(0);
/// `UpdatePedVehWeaponFlag` (`0x141A6F630`) calls where `PedComponent71 + 0x54F |= 1` was restored for 2H guns.
static ONEHAND_FLAG_FORCED: AtomicU32 = AtomicU32::new(0);
/// `RequiresAimBeforeFire` (`0x14089EB10`) calls unblocked (`1 -> 0`) for 2H firearms in vehicles.
static AIM_FIRE_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
/// `IsPedHoldingTwoHandedWeapon` (`0x140C455C0`) calls overridden (`1 -> 0`) for player in vehicle.
static TWO_HANDED_OVERRIDDEN: AtomicU32 = AtomicU32::new(0);
/// `DriveBy_CanUseClipSet` (`0x141466E70`) calls unblocked (`0 -> 1`) for player firearms in vehicles.
static CAN_USE_CLIPSET_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
static CAN_USE_CLIPSET_ZEROS: AtomicU32 = AtomicU32::new(0);
/// `CTaskPlayerDriveBy::ChooseDriveByState` (`0x144AC7B60`) calls forced (`1 -> 2`) when aiming/firing.
static CHOOSE_STATE_FORCED: AtomicU32 = AtomicU32::new(0);
static CHOOSE_STATE_CALLS: AtomicU32 = AtomicU32::new(0);
/// `CTaskPlayerDriveBy::CanDoDriveBy` (`0x144AC8A50`) calls unblocked (`0 -> 1`) for player firearms.
static CAN_DO_DRIVEBY_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
static CAN_DO_DRIVEBY_CALLS: AtomicU32 = AtomicU32::new(0);
/// `IsPlayerFiringInVehicle` (`0x14089F280`) calls bridged (`0 -> 1`) from player's live fire input on bikes.
static FIRING_BRIDGED: AtomicU32 = AtomicU32::new(0);
/// `IsPlayerAimingInVehicle` (`0x14089E730`) calls bridged (`0 -> 1`) from player's live aim/fire input on bikes.
static AIMING_BRIDGED: AtomicU32 = AtomicU32::new(0);
static AIMING_CALLS: AtomicU32 = AtomicU32::new(0);
/// `CTaskPlayerDriveBy::State_2_OnEnter` (`0x144ACB540`) entries for the local player ped.
static STATE2_ENTERS: AtomicU32 = AtomicU32::new(0);
/// `IsPlayerAimingInVehicleRaw` (`0x14089F3F0`) calls bridged (`0 -> 1`) for `CPlayerPedTargeting::Update`.
static AIMING_RAW_BRIDGED: AtomicU32 = AtomicU32::new(0);
/// `CanFireInner` (`0x1446CF9F0`) telemetry + `0x1C5`/`0x1E0` -> `1` unblocks for native bike firing/recoil.
static CAN_FIRE_CALLS: AtomicU32 = AtomicU32::new(0);
static CAN_FIRE_UNBLOCKED: AtomicU32 = AtomicU32::new(0);
static CAN_FIRE_LAST_BLOCK: AtomicU32 = AtomicU32::new(0);
/// `GetFireTriggerAxis` (`0x14089ED30`) calls bridged (`0.0 -> 1.0`) for full-auto bike weapons.
static TRIGGER_AXIS_BRIDGED: AtomicU32 = AtomicU32::new(0);
/// Raw call counters for player-in-vehicle diagnostics (`Ped_HasUsableDriveByGun`, `UpdatePedVehWeaponFlag`, `RequiresAimBeforeFire==1`).
static USABLE_GUN_CALLS: AtomicU32 = AtomicU32::new(0);
static VEH_WFLAG_CALLS: AtomicU32 = AtomicU32::new(0);
static VEH_WFLAG_WHY: AtomicU32 = AtomicU32::new(0);
static AIM_FIRE_RAW_ONES: AtomicU32 = AtomicU32::new(0);
/// Reentrancy guard for `can_start_driveby_hook`.
static IN_CAN_START: AtomicBool = AtomicBool::new(false);
/// Timestamp (`sys::now_ms()`) of the most recent `seat_clips_hook` override for the current vehicle.
static LAST_SEAT_OVERRIDE_MS: AtomicU64 = AtomicU64::new(0);
/// Most recent driver-enabled seat drive-by entry observed from `sub_1451E0D00`.
static CANDIDATE_DRIVEBY_ENTRY: AtomicUsize = AtomicUsize::new(0);
/// Fallback driver-enabled, clip-bearing `DriveBySeatEntry*` from static `vehiclelayouts.meta`.
static CACHED_DRIVEBY_ENTRY: AtomicUsize = AtomicUsize::new(0);
/// Per-vehicle-session `DriveBySeatEntry*` live-verified for the player's current vehicle seat
/// layout hash (`PedComponent71 + 0x724`), preventing car entries from poisoning bikes.
static SESSION_DRIVEBY_ENTRY: AtomicUsize = AtomicUsize::new(0);
/// Lock-free per-layout-hash cache: `(seat_layout_hash, live_verified_entry)`.
static LAYOUT_CACHE_KEYS: [AtomicU32; LAYOUT_CACHE_SLOTS] = [const { AtomicU32::new(0) }; LAYOUT_CACHE_SLOTS];
static LAYOUT_CACHE_VALS: [AtomicUsize; LAYOUT_CACHE_SLOTS] = [const { AtomicUsize::new(0) }; LAYOUT_CACHE_SLOTS];
/// Whether `CACHED_DRIVEBY_ENTRY` has been live-verified by `DriveBy_HasSeatClips` returning `1`.
static CACHED_VERIFIED: AtomicBool = AtomicBool::new(false);
/// Whether `LAYOUT_LOOKUP_RVA` (`0x1451E0DB0`) matched so `CVehicleMetadataMgr` scanning is safe.
static LAYOUT_MGR_OK: AtomicBool = AtomicBool::new(false);
/// Whether we already ran the one-shot `CVehicleMetadataMgr` bootstrap scan in `ensure_cached_driveby_entry`.
static BOOTSTRAP_SCAN_DONE: AtomicBool = AtomicBool::new(false);
/// Whether we already ran the one-shot `CVehicleMetadataMgr` verified scan for the current vehicle session.
static SESSION_SCAN_DONE: AtomicBool = AtomicBool::new(false);
/// Set for the current bike/vehicle session when its own seat entry failed `DriveBy_HasSeatClips`,
/// instructing `seat_driveby_hook` to lend `SESSION_DRIVEBY_ENTRY` (or `CACHED_DRIVEBY_ENTRY`).
static BORROW_DRIVEBY_INFO: AtomicBool = AtomicBool::new(false);
/// Whether `seat_clips_hook` already tried a one-shot forced-borrow retry for the current vehicle.
static BORROW_RETRY_TRIED: AtomicBool = AtomicBool::new(false);
/// Number of times a bike/seat borrowed a verified `DriveBySeatEntry*` for native drive-by animations.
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

/// Pure check: whether a `CVehicleDriveByInfo*` is non-null, has a non-zero layout ID and primary
/// MoVE clipset hash, allows driver drive-by (`+0x19 & 0x40 == 0`), and clears both
/// `TaskPlayerDriveBy` abort flags (`+0x18 & 0x0400_0008 != 0x08` and `+0x1A & 0x40 == 0`).
pub(crate) const fn is_valid_driver_driveby_info(
    info: usize,
    flags_u32: u32,
    layout_id: u32,
    clip_set_hash: u32,
) -> bool {
    let driver_disabled = ((flags_u32 >> 8) as u8 & DRIVEBY_INFO_DRIVER_DISABLE_BIT) != 0;
    let task_blocked_a = (flags_u32 & DRIVEBY_INFO_TASK_BLOCK_MASK) == DRIVEBY_INFO_TASK_BLOCK_VAL;
    let task_blocked_b = ((flags_u32 >> 16) as u8 & DRIVEBY_INFO_TASK_BLOCK_B_BIT) != 0;
    info != 0
        && layout_id != 0
        && clip_set_hash != 0
        && !driver_disabled
        && !task_blocked_a
        && !task_blocked_b
}

/// Pure decision for whether `seat_driveby_hook` should substitute a cached verified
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
        && is_vehicle_driveby_layout_hash(layout_hash)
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

/// Pure decision for whether `seat_allowlist_hook` (`0x14385A970`) should allow a weapon anim set
/// on the player's current vehicle seat so the vehicle's own `CVehicleDriveByInfo` + MoVE clipset
/// can proceed directly to the clip database (`0xCDF20891`).
pub(crate) const fn should_override_allowlist(
    enabled: bool,
    ped_matches: bool,
    anim_set: u32,
    in_vehicle: bool,
    real_result: u8,
) -> bool {
    real_result == 0 && enabled && ped_matches && anim_set != 0 && in_vehicle
}

/// Pure decision for whether `ped_has_usable_gun_hook` (`0x14158F000`) should run its flag-`0xD7`-free
/// check for the local player in a vehicle.
pub(crate) const fn should_unblock_usable_gun(
    enabled: bool,
    ped_matches: bool,
    in_vehicle: bool,
    real_result: u8,
) -> bool {
    real_result == 0 && enabled && ped_matches && in_vehicle
}

/// Pure decision for whether `build_anim_query_hook` (`0x142C7A710`) should rewrite `[out+0x14]`
/// to `PISTOL_ANIM_KEY` after `lookup_hook` lent `PISTOL_ANIM_KEY` during the call.
pub(crate) const fn should_sync_query_anim_key(
    enabled: bool,
    ped_matches: bool,
    borrowed_delta: bool,
    cur_key: u32,
) -> bool {
    enabled && ped_matches && borrowed_delta && cur_key != PISTOL_ANIM_KEY
}

/// Pure decision for whether `driveby_move_builder_hook` (`0x143608CA0`) should set
/// `*out_has_gun_anim = 1` after `lookup_hook` lent `PISTOL_ANIM_KEY` during the call.
pub(crate) const fn should_force_move_gun_anim(
    enabled: bool,
    builder_ok: u8,
    borrowed_delta: bool,
    cur_has_gun_anim: u8,
) -> bool {
    enabled && builder_ok != 0 && borrowed_delta && cur_has_gun_anim == 0
}

fn readable_range(addr: usize, len: usize) -> bool {
    if addr == 0 || len == 0 {
        return false;
    }
    let Some(r) = sys::query(addr) else {
        return false;
    };
    r.readable() && addr.checked_add(len).is_some_and(|end| end <= r.base + r.size)
}

fn bytes_match(rva: u32, sig: &[u8]) -> bool {
    let addr = game_addr(rva);
    if !readable_range(addr, sig.len()) {
        return false;
    }
    // SAFETY: committed, readable, in range.
    unsafe { core::slice::from_raw_parts(addr as *const u8, sig.len()) == sig }
}

/// Replaces `expected` bytes at `rva` with `0x90` NOPs (idempotent if already NOPed).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn nop_verified(rva: u32, expected: &[u8]) -> bool {
    let addr = game_addr(rva);
    if !readable_range(addr, expected.len()) {
        return false;
    }
    // SAFETY: committed, readable, in range.
    let cur = unsafe { core::slice::from_raw_parts(addr as *const u8, expected.len()) };
    if cur.iter().all(|&b| b == 0x90) {
        return true;
    }
    if cur != expected {
        return false;
    }
    let Some(api) = win32::api() else {
        return false;
    };
    let mut old_prot: u32 = 0;
    // SAFETY: changing page protection on verified code bytes, writing NOPs, restoring & flushing I-cache.
    unsafe {
        if (api.virtual_protect)(
            addr as *const c_void,
            expected.len(),
            win32::PAGE_EXECUTE_READWRITE,
            &mut old_prot,
        ) == 0
        {
            return false;
        }
        core::ptr::write_bytes(addr as *mut u8, 0x90, expected.len());
        let mut _tmp: u32 = 0;
        let _ = (api.virtual_protect)(addr as *const c_void, expected.len(), old_prot, &mut _tmp);
        let _ = (api.flush_instruction_cache)(
            (-1isize) as win32::Handle,
            addr as *const c_void,
            expected.len(),
        );
    }
    true
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
fn nop_verified(_rva: u32, _expected: &[u8]) -> bool {
    false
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
    // SAFETY: SEAT_ALLOWLIST_PROLOGUE is 19 bytes with no RIP-relative instructions; same ABI.
    let allowlist_ok = bytes_match(SEAT_ALLOWLIST_RVA, &SEAT_ALLOWLIST_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    SEAT_ALLOWLIST_RVA,
                    &SEAT_ALLOWLIST_PROLOGUE,
                    seat_allowlist_hook as *const c_void,
                    Some(&ORIGINAL_SEAT_ALLOWLIST),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: USABLE_GUN_PROLOGUE is 20 bytes with no RIP-relative instructions; same ABI.
    let usable_gun_ok = bytes_match(USABLE_GUN_RVA, &USABLE_GUN_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    USABLE_GUN_RVA,
                    &USABLE_GUN_PROLOGUE,
                    ped_has_usable_gun_hook as *const c_void,
                    Some(&ORIGINAL_USABLE_GUN),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: BUILD_ANIM_QUERY_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let query_ok = bytes_match(BUILD_ANIM_QUERY_RVA, &BUILD_ANIM_QUERY_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    BUILD_ANIM_QUERY_RVA,
                    &BUILD_ANIM_QUERY_PROLOGUE,
                    build_anim_query_hook as *const c_void,
                    Some(&ORIGINAL_BUILD_ANIM_QUERY),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: CAN_USE_WEAPON_PROLOGUE is 19 bytes with no RIP-relative instructions; same ABI.
    let can_use_ok = bytes_match(CAN_USE_WEAPON_RVA, &CAN_USE_WEAPON_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    CAN_USE_WEAPON_RVA,
                    &CAN_USE_WEAPON_PROLOGUE,
                    in_vehicle_can_use_weapon_hook as *const c_void,
                    Some(&ORIGINAL_CAN_USE_WEAPON),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: CAN_START_DRIVEBY_PROLOGUE is 17 bytes with no RIP-relative instructions; same ABI.
    let can_start_ok = bytes_match(CAN_START_DRIVEBY_RVA, &CAN_START_DRIVEBY_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    CAN_START_DRIVEBY_RVA,
                    &CAN_START_DRIVEBY_PROLOGUE,
                    can_start_driveby_hook as *const c_void,
                    Some(&ORIGINAL_CAN_START_DRIVEBY),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: MOVE_BUILDER_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let move_ok = bytes_match(MOVE_BUILDER_RVA, &MOVE_BUILDER_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    MOVE_BUILDER_RVA,
                    &MOVE_BUILDER_PROLOGUE,
                    driveby_move_builder_hook as *const c_void,
                    Some(&ORIGINAL_MOVE_BUILDER),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: MOVE_BUILDER2_PROLOGUE is 17 bytes with no RIP-relative instructions; same ABI.
    let move2_ok = bytes_match(MOVE_BUILDER2_RVA, &MOVE_BUILDER2_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    MOVE_BUILDER2_RVA,
                    &MOVE_BUILDER2_PROLOGUE,
                    driveby_move_builder2_hook as *const c_void,
                    Some(&ORIGINAL_MOVE_BUILDER2),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: VEH_WEAPON_FLAG_PROLOGUE is 17 bytes with no RIP-relative instructions; same ABI.
    let veh_wflag_ok = bytes_match(VEH_WEAPON_FLAG_RVA, &VEH_WEAPON_FLAG_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    VEH_WEAPON_FLAG_RVA,
                    &VEH_WEAPON_FLAG_PROLOGUE,
                    update_ped_veh_weapon_flag_hook as *const c_void,
                    Some(&ORIGINAL_VEH_WEAPON_FLAG),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: AIM_FIRE_BLOCK_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let aim_fire_ok = bytes_match(AIM_FIRE_BLOCK_RVA, &AIM_FIRE_BLOCK_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    AIM_FIRE_BLOCK_RVA,
                    &AIM_FIRE_BLOCK_PROLOGUE,
                    aim_fire_block_hook as *const c_void,
                    Some(&ORIGINAL_AIM_FIRE_BLOCK),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: IS_TWO_HANDED_PROLOGUE is 18 bytes with no RIP-relative instructions; same ABI.
    let two_handed_ok = bytes_match(IS_TWO_HANDED_RVA, &IS_TWO_HANDED_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    IS_TWO_HANDED_RVA,
                    &IS_TWO_HANDED_PROLOGUE,
                    is_two_handed_hook as *const c_void,
                    Some(&ORIGINAL_IS_TWO_HANDED),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: CAN_USE_CLIPSET_PROLOGUE is 17 bytes with no RIP-relative instructions; same ABI.
    let can_use_clipset_ok = bytes_match(CAN_USE_CLIPSET_RVA, &CAN_USE_CLIPSET_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    CAN_USE_CLIPSET_RVA,
                    &CAN_USE_CLIPSET_PROLOGUE,
                    driveby_can_use_clipset_hook as *const c_void,
                    Some(&ORIGINAL_CAN_USE_CLIPSET),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: CHOOSE_DRIVEBY_STATE_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let choose_state_ok = bytes_match(CHOOSE_DRIVEBY_STATE_RVA, &CHOOSE_DRIVEBY_STATE_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    CHOOSE_DRIVEBY_STATE_RVA,
                    &CHOOSE_DRIVEBY_STATE_PROLOGUE,
                    choose_driveby_state_hook as *const c_void,
                    Some(&ORIGINAL_CHOOSE_DRIVEBY_STATE),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: CAN_DO_DRIVEBY_PROLOGUE is 15 bytes with no RIP-relative instructions; same ABI.
    let can_do_driveby_ok = bytes_match(CAN_DO_DRIVEBY_RVA, &CAN_DO_DRIVEBY_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    CAN_DO_DRIVEBY_RVA,
                    &CAN_DO_DRIVEBY_PROLOGUE,
                    can_do_driveby_hook as *const c_void,
                    Some(&ORIGINAL_CAN_DO_DRIVEBY),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: IS_PLAYER_FIRING_PROLOGUE is 14 bytes with no RIP-relative instructions; same ABI.
    let is_firing_ok = bytes_match(PLAYER_AIMING_B_RVA, &IS_PLAYER_FIRING_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    PLAYER_AIMING_B_RVA,
                    &IS_PLAYER_FIRING_PROLOGUE,
                    is_player_firing_hook as *const c_void,
                    Some(&ORIGINAL_IS_PLAYER_FIRING),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: IS_PLAYER_AIMING_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let is_aiming_ok = bytes_match(PLAYER_AIMING_A_RVA, &IS_PLAYER_AIMING_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    PLAYER_AIMING_A_RVA,
                    &IS_PLAYER_AIMING_PROLOGUE,
                    is_player_aiming_hook as *const c_void,
                    Some(&ORIGINAL_IS_PLAYER_AIMING),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: STATE2_ENTER_PROLOGUE is 18 bytes with no RIP-relative instructions; same ABI.
    let state2_ok = bytes_match(STATE2_ENTER_RVA, &STATE2_ENTER_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    STATE2_ENTER_RVA,
                    &STATE2_ENTER_PROLOGUE,
                    state2_enter_hook as *const c_void,
                    Some(&ORIGINAL_STATE2_ENTER),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: AIMING_RAW_PROLOGUE is 14 bytes with no RIP-relative instructions; same ABI.
    let aiming_raw_ok = bytes_match(AIMING_RAW_RVA, &AIMING_RAW_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    AIMING_RAW_RVA,
                    &AIMING_RAW_PROLOGUE,
                    aiming_raw_hook as *const c_void,
                    Some(&ORIGINAL_AIMING_RAW),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: CAN_FIRE_INNER_PROLOGUE is 15 bytes with no RIP-relative instructions; same ABI.
    let can_fire_ok = bytes_match(CAN_FIRE_INNER_RVA, &CAN_FIRE_INNER_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    CAN_FIRE_INNER_RVA,
                    &CAN_FIRE_INNER_PROLOGUE,
                    can_fire_inner_hook as *const c_void,
                    Some(&ORIGINAL_CAN_FIRE_INNER),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: FIRE_TRIGGER_AXIS_PROLOGUE is 16 bytes with no RIP-relative instructions; same ABI.
    let trigger_axis_ok = bytes_match(FIRE_TRIGGER_AXIS_RVA, &FIRE_TRIGGER_AXIS_PROLOGUE)
        && matches!(
            unsafe {
                hooks::detour_prologue(
                    hooks::game_base(),
                    hooks::game_size(),
                    FIRE_TRIGGER_AXIS_RVA,
                    &FIRE_TRIGGER_AXIS_PROLOGUE,
                    fire_trigger_axis_hook as *const c_void,
                    Some(&ORIGINAL_FIRE_TRIGGER_AXIS),
                )
            },
            Ok(Some(_))
        );
    // SAFETY: all 4 call sites verified to be `E8 rel32` targeting `0x1451E0E80` with
    // `(rcx = layoutTable, rdx = CVehicle*) -> DriveBySeatEntry*`.
    let table_calls = [
        hooks::CallSite {
            call_rva: TABLE_DRIVEBY_CALL_SITES[0],
            original_rva: TABLE_DRIVEBY_RVA,
            replacement: table_driveby_hook as *const c_void,
        },
        hooks::CallSite {
            call_rva: TABLE_DRIVEBY_CALL_SITES[1],
            original_rva: TABLE_DRIVEBY_RVA,
            replacement: table_driveby_hook as *const c_void,
        },
        hooks::CallSite {
            call_rva: TABLE_DRIVEBY_CALL_SITES[2],
            original_rva: TABLE_DRIVEBY_RVA,
            replacement: table_driveby_hook as *const c_void,
        },
        hooks::CallSite {
            call_rva: TABLE_DRIVEBY_CALL_SITES[3],
            original_rva: TABLE_DRIVEBY_RVA,
            replacement: table_driveby_hook as *const c_void,
        },
    ];
    let table_ok = unsafe {
        hooks::redirect_with_tail_jumps(hooks::game_base(), hooks::game_size(), &table_calls, &[])
    }
    .is_ok();
    // Only NOP the 4 `test rcx, rcx; je abort` null-table guards AFTER all 4 `call 0x1451E0E80`
    // sites are redirected to `table_driveby_hook` (which safely handles `layout_table == 0`).
    let guards_ok = table_ok
        && nop_verified(TABLE_NULL_GUARD_1.0, TABLE_NULL_GUARD_1.1)
        && nop_verified(TABLE_NULL_GUARD_2.0, TABLE_NULL_GUARD_2.1)
        && nop_verified(TABLE_NULL_GUARD_3.0, TABLE_NULL_GUARD_3.1)
        && nop_verified(TABLE_NULL_GUARD_4.0, TABLE_NULL_GUARD_4.1);
    LAYOUT_MGR_OK.store(
        bytes_match(LAYOUT_LOOKUP_RVA, &LAYOUT_LOOKUP_SIG),
        Ordering::Release,
    );
    READY.store(true, Ordering::Release);
    match (
        seat_res,
        driveby_ok,
        allowlist_ok,
        usable_gun_ok,
        query_ok
            && can_use_ok
            && can_start_ok
            && move_ok
            && move2_ok
            && veh_wflag_ok
            && aim_fire_ok
            && two_handed_ok
            && can_use_clipset_ok
            && choose_state_ok
            && can_do_driveby_ok
            && is_firing_ok
            && is_aiming_ok
            && state2_ok
            && aiming_raw_ok
            && can_fire_ok
            && trigger_axis_ok
            && guards_ok,
    ) {
        (Ok(Some(_)), true, true, true, true) => {
            "installed (full 23-hook + 4-guard native car+bike drive-by anim pipeline)"
        }
        (Ok(Some(_)), true, true, true, false) => {
            "installed (lookup + seat-clips + seat-driveby + allowlist + usable-gun)"
        }
        (Ok(Some(_)), true, _, _, _) => "installed (lookup + seat-clips + seat-driveby)",
        (Ok(Some(_)), false, _, _, _) => "installed (lookup + seat-clips)",
        (Ok(None), true, _, _, _) => "installed (lookup + seat-driveby; seat-clips already hooked)",
        (Ok(None), false, _, _, _) => "installed (lookup only; seat-clips already hooked)",
        (Err(_), _, _, _, _) => "installed (lookup only; seat-clips prologue mismatch)",
    }
}

/// The player's ped (0 = none) and whether borrowing/seat-override is on. Called from the mod's tick.
pub fn set_player(ped: usize, enabled: bool) {
    PLAYER.store(ped, Ordering::Release);
    ENABLED.store(enabled, Ordering::Release);
}

/// The player's current vehicle pointer (`0` when on foot). Used by `table_driveby_hook` for an
/// O(1) zero-syscall check on direct `sub_1451E0E80` clipset-streamer calls.
pub fn set_player_vehicle(veh: usize) {
    PLAYER_VEH.store(veh, Ordering::Release);
}

/// Updates the player's live drive-by aim/fire input state (only `true` while in a vehicle holding
/// a firearm with the mod menu closed), bridging motorcycle (`vtype=7`) fire input into
/// `IsPlayerFiringInVehicle` (`0x14089F280`), `ChooseDriveByState` (`0x144AC7B60`), and
/// `UpdatePedVehWeaponFlag` (`0x141A6F630`).
pub fn set_player_driveby_input(aim: bool, fire: bool) {
    PLAYER_AIM_INPUT.store(aim, Ordering::Release);
    PLAYER_FIRE_INPUT.store(fire, Ordering::Release);
}

pub fn table_driveby_borrowed() -> u32 {
    TABLE_DRIVEBY_BORROWED.load(Ordering::Relaxed)
}

/// Compact diagnostic snapshot `(veh_type, comp71_flags, mode_544, seat_layout_724, db_e4, p54f)`
/// for the player ped + vehicle, used for one-shot per-vehicle logging when diagnosing bike/seat edge cases.
pub fn diag_snapshot(ped: usize, veh: usize) -> (u8, u32, u32, u32, u32, u8) {
    let veh_type = if is_canonical_user_ptr(veh) {
        // SAFETY: `veh` is the live player vehicle (`CVehicle::m_vehicleType` at `+0xFA`).
        unsafe { rd::<u8>(veh + 0xFA) }
    } else {
        0xFF
    };
    if !is_canonical_user_ptr(ped) {
        return (veh_type, 0, 0, 0, 0, 0);
    }
    // SAFETY: `ped` is the live player ped; `COMP71_SIG` and `PED_DRIVEBY_COMP_RVA` verified.
    unsafe {
        let entity_id = rd::<u32>(ped + ENTITY_ID);
        let comp71: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(COMP71_RVA));
        let c = comp71(entity_id);
        let (flags, mode, seat_hash, p54f) = if is_canonical_user_ptr(c) {
            (
                rd::<u32>(c + COMP71_FLAGS),
                rd::<u32>(c + 0x544),
                rd::<u32>(c + COMP71_SEAT_LAYOUT_HASH),
                rd::<u8>(c + 0x54F),
            )
        } else {
            (0, 0, 0, 0)
        };
        let get_db_comp: extern "C" fn(u32) -> usize =
            core::mem::transmute(game_addr(PED_DRIVEBY_COMP_RVA));
        let db_comp = get_db_comp(entity_id);
        let db_e4 = if is_canonical_user_ptr(db_comp) {
            let db = rd::<usize>(db_comp + 0x1EB0);
            if is_canonical_user_ptr(db) {
                rd::<u32>(db + 0xE4)
            } else {
                0
            }
        } else {
            0
        };
        (veh_type, flags, mode, seat_hash, db_e4, p54f)
    }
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

pub fn allowlist_overrides() -> u32 {
    ALLOWLIST_OVERRIDES.load(Ordering::Relaxed)
}

pub fn usable_gun_unblocked() -> u32 {
    USABLE_GUN_UNBLOCKED.load(Ordering::Relaxed)
}

pub fn query_keys_synced() -> u32 {
    QUERY_KEYS_SYNCED.load(Ordering::Relaxed)
}

pub fn can_use_unblocked() -> u32 {
    CAN_USE_UNBLOCKED.load(Ordering::Relaxed)
}

pub fn can_start_unblocked() -> u32 {
    CAN_START_UNBLOCKED.load(Ordering::Relaxed)
}

pub fn move_gun_anim_forced() -> u32 {
    MOVE_GUN_ANIM_FORCED.load(Ordering::Relaxed)
}

pub fn move2_gun_anim_forced() -> u32 {
    MOVE2_GUN_ANIM_FORCED.load(Ordering::Relaxed)
}

pub fn onehand_flag_forced() -> u32 {
    ONEHAND_FLAG_FORCED.load(Ordering::Relaxed)
}

pub fn aim_fire_unblocked() -> u32 {
    AIM_FIRE_UNBLOCKED.load(Ordering::Relaxed)
}

pub fn two_handed_overridden() -> u32 {
    TWO_HANDED_OVERRIDDEN.load(Ordering::Relaxed)
}

pub fn can_use_clipset_unblocked() -> u32 {
    CAN_USE_CLIPSET_UNBLOCKED.load(Ordering::Relaxed)
}

pub fn choose_state_forced() -> u32 {
    CHOOSE_STATE_FORCED.load(Ordering::Relaxed)
}

pub fn can_do_driveby_unblocked() -> u32 {
    CAN_DO_DRIVEBY_UNBLOCKED.load(Ordering::Relaxed)
}

pub fn firing_bridged() -> u32 {
    FIRING_BRIDGED.load(Ordering::Relaxed)
}

pub fn aiming_bridged() -> u32 {
    AIMING_BRIDGED.load(Ordering::Relaxed)
}

pub fn aiming_calls() -> u32 {
    AIMING_CALLS.load(Ordering::Relaxed)
}

pub fn state2_enters() -> u32 {
    STATE2_ENTERS.load(Ordering::Relaxed)
}

pub fn aiming_raw_bridged() -> u32 {
    AIMING_RAW_BRIDGED.load(Ordering::Relaxed)
}

pub fn can_fire_diag() -> (u32, u32, u32) {
    (
        CAN_FIRE_UNBLOCKED.load(Ordering::Relaxed),
        CAN_FIRE_CALLS.load(Ordering::Relaxed),
        CAN_FIRE_LAST_BLOCK.load(Ordering::Relaxed),
    )
}

pub fn trigger_axis_bridged() -> u32 {
    TRIGGER_AXIS_BRIDGED.load(Ordering::Relaxed)
}

pub fn raw_diag_counts() -> (u32, u32, u32, u32, u32, u32, u32) {
    (
        USABLE_GUN_CALLS.load(Ordering::Relaxed),
        VEH_WFLAG_CALLS.load(Ordering::Relaxed),
        AIM_FIRE_RAW_ONES.load(Ordering::Relaxed),
        CAN_USE_CLIPSET_ZEROS.load(Ordering::Relaxed),
        CHOOSE_STATE_CALLS.load(Ordering::Relaxed),
        VEH_WFLAG_WHY.load(Ordering::Relaxed),
        CAN_DO_DRIVEBY_CALLS.load(Ordering::Relaxed),
    )
}

/// Timestamp (`sys::now_ms()`) of the last `seat_clips_hook` override, or `0` if none since reset.
pub fn last_seat_override_ms() -> u64 {
    LAST_SEAT_OVERRIDE_MS.load(Ordering::Acquire)
}

/// Clears the per-vehicle seat-override & borrowed-layout flags (called on vehicle exit or change).
pub fn reset_seat_override() {
    LAST_SEAT_OVERRIDE_MS.store(0, Ordering::Release);
    BORROW_DRIVEBY_INFO.store(false, Ordering::Release);
    BORROW_RETRY_TRIED.store(false, Ordering::Release);
    SESSION_DRIVEBY_ENTRY.store(0, Ordering::Release);
    SESSION_SCAN_DONE.store(false, Ordering::Release);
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

/// Returns `(in_vehicle, seat_layout_hash)` from `PedComponent71` (`+0x10` flags, `+0x724` layout hash).
fn ped_vehicle_layout(ped: usize) -> (bool, u32) {
    // SAFETY: `ped` is the live player ped the game passed in; `COMP71_SIG` verified at install.
    unsafe {
        let comp71: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(COMP71_RVA));
        let c = comp71(rd::<u32>(ped + ENTITY_ID));
        if c == 0 {
            return (false, 0);
        }
        let flags = rd::<u32>(c + COMP71_FLAGS);
        if !is_in_vehicle_flags(flags) {
            return (false, 0);
        }
        (true, rd::<u32>(c + COMP71_SEAT_LAYOUT_HASH))
    }
}

/// Mixes `seat_layout_hash` (`PedComponent71 + 0x724`) and `layout_hash` (`0x579FFAC8` /
/// `0x9B59E553` / `0x77F4B616`) into a non-zero cache key.
#[inline]
const fn layout_cache_key(seat_layout_hash: u32, layout_hash: u32) -> u32 {
    let k = seat_layout_hash ^ layout_hash.rotate_left(13);
    if k == 0 {
        seat_layout_hash | 1
    } else {
        k
    }
}

/// O(1) lookup in the per-`(seat_layout_hash, layout_hash)` verified `DriveBySeatEntry*` cache.
fn layout_cache_get(seat_layout_hash: u32, layout_hash: u32) -> usize {
    if seat_layout_hash == 0 {
        return 0;
    }
    let key = layout_cache_key(seat_layout_hash, layout_hash);
    for i in 0..LAYOUT_CACHE_SLOTS {
        if LAYOUT_CACHE_KEYS[i].load(Ordering::Acquire) == key {
            return LAYOUT_CACHE_VALS[i].load(Ordering::Acquire);
        }
    }
    0
}

/// Stores a live-verified `DriveBySeatEntry*` for `(seat_layout_hash, layout_hash)`.
fn layout_cache_put(seat_layout_hash: u32, layout_hash: u32, entry: usize) {
    if seat_layout_hash == 0 || entry == 0 {
        return;
    }
    let key = layout_cache_key(seat_layout_hash, layout_hash);
    for i in 0..LAYOUT_CACHE_SLOTS {
        let k = LAYOUT_CACHE_KEYS[i].load(Ordering::Acquire);
        if k == key {
            LAYOUT_CACHE_VALS[i].store(entry, Ordering::Release);
            return;
        }
        if k == 0
            && LAYOUT_CACHE_KEYS[i]
                .compare_exchange(0, key, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            LAYOUT_CACHE_VALS[i].store(entry, Ordering::Release);
            return;
        }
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

/// Fast, zero-syscall canonical user-mode pointer check (aligned, above 64 KB null-guard page).
#[inline]
pub(crate) const fn is_canonical_user_ptr(addr: usize) -> bool {
    addr >= 0x1_0000 && addr < 0x0000_8000_0000_0000 && (addr & 0x7) == 0
}

/// Zero-syscall validation for a `DriveBySeatEntry*` just returned by RAGE9's own
/// `GetSeatDriveByEntry` (`0x1451E0D00`). RAGE9's own `GetSeatDriveByInfo` (`0x1451E0CE0`)
/// dereferences `*(entry + 0x10)` directly with only a null check, so calling `VirtualQueryEx`
/// (`sys::query`) on this hot path is both unnecessary and catastrophically slow under kernel
/// VAD lock contention.
#[inline]
fn is_entry_valid_driver_info_fast(entry: usize) -> bool {
    if !is_canonical_user_ptr(entry) {
        return false;
    }
    // SAFETY: `entry` was just returned by RAGE9's own `GetSeatDriveByEntry` from static
    // `vehiclelayouts.meta` memory.
    let info = unsafe { rd::<usize>(entry + ENTRY_INFO_OFFSET) };
    if !is_canonical_user_ptr(info) {
        return false;
    }
    // SAFETY: `info` is RAGE9's own `CVehicleDriveByInfo*` inside static `vehiclelayouts.meta`.
    let layout_id = unsafe { rd::<u32>(info + DRIVEBY_INFO_LAYOUT_ID_OFFSET) };
    let primary_clip = unsafe { rd::<u32>(info + DRIVEBY_INFO_CLIPSET_OFFSET) };
    let alt_clip = unsafe { rd::<u32>(info + DRIVEBY_INFO_ALT_CLIPSET_OFFSET) };
    let flags_u32 = unsafe { rd::<u32>(info + DRIVEBY_INFO_FLAGS_U32_OFFSET) };
    is_valid_driver_driveby_info(info, flags_u32, layout_id, primary_clip | alt_clip)
}

/// Checked validation using `VirtualQueryEx`, used ONLY during the one-shot cold-start
/// `CVehicleMetadataMgr` scan (`scan_metadata_driveby_entries`).
fn is_entry_valid_driver_info_checked(entry: usize) -> bool {
    if !readable_range(entry, ENTRY_INFO_OFFSET + 8) {
        return false;
    }
    // SAFETY: `entry` is readable and points into static `vehiclelayouts.meta`.
    let info = unsafe { rd::<usize>(entry + ENTRY_INFO_OFFSET) };
    if !readable_range(info, DRIVEBY_INFO_FLAGS_U32_OFFSET + 4) {
        return false;
    }
    // SAFETY: `info` is readable `CVehicleDriveByInfo*` inside static `vehiclelayouts.meta`.
    let layout_id = unsafe { rd::<u32>(info + DRIVEBY_INFO_LAYOUT_ID_OFFSET) };
    let primary_clip = unsafe { rd::<u32>(info + DRIVEBY_INFO_CLIPSET_OFFSET) };
    let alt_clip = unsafe { rd::<u32>(info + DRIVEBY_INFO_ALT_CLIPSET_OFFSET) };
    let flags_u32 = unsafe { rd::<u32>(info + DRIVEBY_INFO_FLAGS_U32_OFFSET) };
    is_valid_driver_driveby_info(info, flags_u32, layout_id, primary_clip | alt_clip)
}

/// Visits valid driver-enabled `DriveBySeatEntry*` pointers in `CVehicleMetadataMgr` (matching
/// `sub_1451E0DB0` + `sub_1451E0E80`, plus `table + 0x30` mode-2 and `table + 0x38` mode-3 slots),
/// stopping as soon as `visitor` returns `true`. Runs at most once per unique vehicle seat layout
/// so bikes/motorcycles find a real bike `CVehicleDriveByInfo` beyond the first 64 car layouts.
fn scan_metadata_driveby_entries<F: FnMut(usize) -> bool>(mut visitor: F) -> bool {
    if !LAYOUT_MGR_OK.load(Ordering::Acquire) {
        return false;
    }
    let mgr_slot = game_addr(LAYOUT_MGR_RVA);
    let pool_slot = game_addr(LAYOUT_POOL_BASE_RVA);
    if !readable_range(mgr_slot, 8) || !readable_range(pool_slot, 8) {
        return false;
    }
    // SAFETY: `LAYOUT_LOOKUP_SIG` verified `0x1451E0DB0` loads these exact globals.
    let mgr = unsafe { rd::<usize>(mgr_slot) };
    let pool_base = unsafe { rd::<usize>(pool_slot) };
    if !readable_range(mgr, 0x20) || pool_base == 0 {
        return false;
    }
    // SAFETY: `mgr + 0x14` is `u32 count`, `mgr + 0x18` is `u32* offsets` (per `0x1451E0DD8`).
    let count = unsafe { rd::<u32>(mgr + 0x14) } as usize;
    let offsets = unsafe { rd::<usize>(mgr + 0x18) };
    if count == 0 || count > 4096 || !readable_range(offsets, count * 4) {
        return false;
    }
    let mut visited = 0usize;
    for i in 0..count {
        // SAFETY: `offsets + i*4` is within the verified readable range.
        let off = unsafe { rd::<u32>(offsets + i * 4) };
        if off == 0 {
            continue;
        }
        let table = pool_base.wrapping_add(off as usize);
        if !readable_range(table, 0x70) {
            continue;
        }
        // `0x1451E0E6E`: active/loaded flag at `table + 0x19`.
        let active = unsafe { rd::<u8>(table + 0x19) };
        if active == 0 {
            continue;
        }
        // Check `table + 0x28` (standard), `table + 0x30` (mode-2 `0x9B59E553`), and
        // `table + 0x38` (mode-3 `0x77F4B616`).
        let slot_entries = [
            unsafe { rd::<usize>(table + 0x28) },
            unsafe { rd::<usize>(table + 0x30) },
            unsafe { rd::<usize>(table + 0x38) },
        ];
        for &entry in &slot_entries {
            if is_entry_valid_driver_info_checked(entry) {
                visited += 1;
                if visitor(entry) {
                    return true;
                }
                if visited >= 1024 {
                    return false;
                }
            }
        }
        // `0x1451E0EA1`: seat-keyed `(u64, DriveBySeatEntry*)` pairs at `table + 0x60` (count `u16` at `+0x68`).
        let pair_count = (unsafe { rd::<u16>(table + 0x68) } as usize).min(16);
        let pairs = unsafe { rd::<usize>(table + 0x60) };
        if pair_count > 0 && readable_range(pairs, pair_count * 16) {
            for j in 0..pair_count {
                let entry = unsafe { rd::<usize>(pairs + j * 16 + 8) };
                if entry != slot_entries[0] && is_entry_valid_driver_info_checked(entry) {
                    visited += 1;
                    if visitor(entry) {
                        return true;
                    }
                    if visited >= 1024 {
                        return false;
                    }
                }
            }
        }
    }
    false
}

/// Returns a cached `DriveBySeatEntry*`, bootstrapping from `CANDIDATE_DRIVEBY_ENTRY` or a
/// one-shot `CVehicleMetadataMgr` scan on cold start if needed. Always O(1) after the first call.
fn ensure_cached_driveby_entry() -> usize {
    let cached = CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire);
    if cached != 0 {
        return cached;
    }
    let cand = CANDIDATE_DRIVEBY_ENTRY.load(Ordering::Acquire);
    if cand != 0 {
        let _ = CACHED_DRIVEBY_ENTRY.compare_exchange(0, cand, Ordering::AcqRel, Ordering::Relaxed);
        return CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire);
    }
    if BOOTSTRAP_SCAN_DONE.swap(true, Ordering::AcqRel) {
        return 0;
    }
    let mut found = 0usize;
    scan_metadata_driveby_entries(|entry| {
        found = entry;
        true
    });
    if found != 0 {
        let _ = CACHED_DRIVEBY_ENTRY.compare_exchange(0, found, Ordering::AcqRel, Ordering::Relaxed);
        return CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire);
    }
    0
}

extern "C" fn seat_driveby_hook(ped: usize, layout_hash: u32, seat_info: usize) -> usize {
    // SAFETY: ORIGINAL_SEAT_DRIVEBY is published before the entry is patched.
    let original: extern "C" fn(usize, u32, usize) -> usize =
        unsafe { core::mem::transmute(ORIGINAL_SEAT_DRIVEBY.load(Ordering::Relaxed)) };
    let real = original(ped, layout_hash, seat_info);

    // O(1) fast exit for non-vehicle drive-by layout hashes (zero memory reads, zero syscalls).
    if !is_vehicle_driveby_layout_hash(layout_hash) {
        return real;
    }

    let is_player = ped != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if !is_player {
        // Harvest a driver-enabled standard-seat entry from ambient NPCs until one is live-verified,
        // using zero-syscall pointer checks. Once verified, non-player peds do 0 pointer reads.
        if real != 0
            && layout_hash == LAYOUT_HASH_STANDARD_SEAT
            && !CACHED_VERIFIED.load(Ordering::Relaxed)
            && is_entry_valid_driver_info_fast(real)
        {
            CANDIDATE_DRIVEBY_ENTRY.store(real, Ordering::Release);
        }
        return real;
    }

    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled {
        return real;
    }

    // Fast path when forced borrowing is active for the player's current bike/seat.
    let force = BORROW_DRIVEBY_INFO.load(Ordering::Acquire);
    if force {
        let session = SESSION_DRIVEBY_ENTRY.load(Ordering::Acquire);
        let cached = if session != 0 {
            session
        } else {
            CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire)
        };
        if cached != 0 && in_vehicle(ped) {
            return cached;
        }
    }

    let real_valid = is_entry_valid_driver_info_fast(real);
    if real_valid {
        if !CACHED_VERIFIED.load(Ordering::Relaxed) && layout_hash == LAYOUT_HASH_STANDARD_SEAT {
            CANDIDATE_DRIVEBY_ENTRY.store(real, Ordering::Release);
        }
        return real;
    }

    let (in_veh, seat_layout_hash) = ped_vehicle_layout(ped);
    if in_veh {
        let by_layout = layout_cache_get(seat_layout_hash, layout_hash);
        let session = SESSION_DRIVEBY_ENTRY.load(Ordering::Acquire);
        let cached = if by_layout != 0 {
            by_layout
        } else if session != 0 {
            session
        } else {
            ensure_cached_driveby_entry()
        };
        if should_borrow_driveby_entry(enabled, true, layout_hash, true, cached, force, false) {
            DRIVEBY_INFO_BORROWED.fetch_add(1, Ordering::Relaxed);
            return cached;
        }
    }
    real
}

/// Redirected handler for the 4 direct `call 0x1451E0E80` sites (`0x1417A08ED`, `0x14360A691`,
/// `0x14360A991`, `0x1446CF034`) that stream/load the drive-by MoVE clipset and check seat
/// drive-by capability without going through `GetSeatDriveByEntry` (`0x1451E0D00`).
extern "C" fn table_driveby_hook(layout_table: usize, veh: usize) -> usize {
    // SAFETY: `TABLE_DRIVEBY_RVA` (`0x1451E0E80`) is unmodified; only its 4 direct call sites
    // are redirected, so calling `game_addr(TABLE_DRIVEBY_RVA)` invokes the stock function.
    // Guard against `layout_table == 0` (reached when our verified `je` null guards are NOPed on
    // bikes whose `CSeatInfo + 0x28` is `NULL`).
    let real = if is_canonical_user_ptr(layout_table) {
        let original: extern "C" fn(usize, usize) -> usize =
            unsafe { core::mem::transmute(game_addr(TABLE_DRIVEBY_RVA)) };
        original(layout_table, veh)
    } else {
        0
    };

    let enabled = ENABLED.load(Ordering::Relaxed);
    let pveh = PLAYER_VEH.load(Ordering::Relaxed);
    if !enabled || veh == 0 || veh != pveh {
        return real;
    }

    let force = BORROW_DRIVEBY_INFO.load(Ordering::Acquire);
    if !force && is_entry_valid_driver_info_fast(real) {
        return real;
    }

    let session = SESSION_DRIVEBY_ENTRY.load(Ordering::Acquire);
    let cached = if session != 0 {
        session
    } else {
        ensure_cached_driveby_entry()
    };
    if cached != 0 {
        TABLE_DRIVEBY_BORROWED.fetch_add(1, Ordering::Relaxed);
        return cached;
    }
    real
}

extern "C" fn seat_allowlist_hook(ped: usize, veh: usize, anim_set: u32, layout_id: u32) -> u8 {
    // SAFETY: ORIGINAL_SEAT_ALLOWLIST is published before the entry is patched.
    let original: extern "C" fn(usize, usize, u32, u32) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_SEAT_ALLOWLIST.load(Ordering::Relaxed)) };
    let real = original(ped, veh, anim_set, layout_id);
    if real != 0 {
        return real;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    let ped_matches = ped != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if enabled && ped_matches && anim_set != 0 && in_vehicle(ped) {
        if should_override_allowlist(enabled, ped_matches, anim_set, true, real) {
            ALLOWLIST_OVERRIDES.fetch_add(1, Ordering::Relaxed);
            return 1;
        }
    }
    real
}

/// Runs the exact `Ped_HasUsableDriveByGun` (`0x14158F000`) validation for `ped`, skipping ONLY
/// `CWeaponInfo::HasFlag(0xD7)` (`0x14158F180`), while preserving every safety, seat-clip, and
/// ped-state check. Never mutates shared `CWeaponInfo` structs (NPCs stay 100% untouched).
unsafe fn ped_has_usable_gun_without_d7(ped: usize) -> u8 {
    let entity_id = rd::<u32>(ped + ENTITY_ID);
    let get_intel: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(PED_INTEL_RVA));
    let get_wmgr: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(PED_WMGR_RVA));
    let intel = get_intel(entity_id);
    let wmgr = get_wmgr(entity_id);
    if !is_canonical_user_ptr(intel) || !is_canonical_user_ptr(wmgr) {
        return 0;
    }
    if rd::<u8>(intel + 0x17C0) == 0 {
        return 0;
    }
    let slot = rd::<usize>(wmgr + 0x88);
    if !is_canonical_user_ptr(slot) {
        return 0;
    }
    let winfo = rd::<usize>(slot + 0x20);
    if !is_canonical_user_ptr(winfo) {
        return 0;
    }
    let anim_info = rd::<usize>(winfo + 0x28);
    if !is_canonical_user_ptr(anim_info) {
        return 0;
    }
    // Call hooked `DriveBy_HasSeatClips(ped, anim_info)` so seat-clip & pistol-key borrowing apply.
    let has_seat_clips: extern "C" fn(usize, usize) -> u8 =
        core::mem::transmute(game_addr(SEAT_CLIPS_RVA));
    if has_seat_clips(ped, anim_info) == 0 {
        return 0;
    }
    // Exact tail checks from `0x14158F08A..0x14158F15F`.
    let get_db_comp: extern "C" fn(u32) -> usize =
        core::mem::transmute(game_addr(PED_DRIVEBY_COMP_RVA));
    let comp = get_db_comp(entity_id);
    if !is_canonical_user_ptr(comp) {
        return 0;
    }
    let db = rd::<usize>(comp + 0x1EB0);
    if !is_canonical_user_ptr(db) {
        return 0;
    }
    let layout = rd::<u32>(db + 0xE4);
    if layout == 0 || layout == DRIVEBY_COMP_INVALID_LAYOUT {
        return 0;
    }
    let state_a = rd::<usize>(db + 0x20);
    let state_b = rd::<usize>(db + 0x48);
    if !is_canonical_user_ptr(state_a) || !is_canonical_user_ptr(state_b) {
        return 0;
    }
    let query_state: extern "C" fn(usize, u32, u32) -> u8 =
        core::mem::transmute(game_addr(DRIVEBY_STATE_FLAG_RVA));
    let a1 = query_state(state_a + 0x18, 2, 0x13);
    let b1 = query_state(state_b + 0x18, 2, 0x13);
    let a0 = query_state(state_a + 0x18, 2, 0);
    let b0 = query_state(state_b + 0x18, 2, 0);
    if a1 != b1 && (a0 ^ b0) != 0 {
        return 0;
    }
    let check_block: extern "C" fn(u32, u32, u32) -> u8 =
        core::mem::transmute(game_addr(PED_BLOCK_FLAG_RVA));
    check_block(entity_id, PED_BLOCK_FLAG_HASH, 0) ^ 1
}

extern "C" fn ped_has_usable_gun_hook(ped: usize) -> u8 {
    // SAFETY: ORIGINAL_USABLE_GUN is published before the entry is patched.
    let original: extern "C" fn(usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_USABLE_GUN.load(Ordering::Relaxed)) };
    let ped_matches = ped != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if ped_matches && ENABLED.load(Ordering::Relaxed) {
        USABLE_GUN_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    let real = original(ped);
    if real != 0 {
        return real;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    if enabled && ped_matches && in_vehicle(ped) {
        if should_unblock_usable_gun(enabled, ped_matches, true, real) {
            // SAFETY: all helper RVAs & struct offsets verified against GTA VI 1.0.2.1 `0x14158F000`.
            let ok = unsafe { ped_has_usable_gun_without_d7(ped) };
            if ok != 0 {
                USABLE_GUN_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
                return 1;
            }
        }
    }
    real
}

extern "C" fn build_anim_query_hook(out: usize, ped: usize) {
    // SAFETY: ORIGINAL_BUILD_ANIM_QUERY is published before the entry is patched.
    let original: extern "C" fn(usize, usize) =
        unsafe { core::mem::transmute(ORIGINAL_BUILD_ANIM_QUERY.load(Ordering::Relaxed)) };
    let enabled = ENABLED.load(Ordering::Relaxed);
    let ped_matches = enabled && ped != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if !ped_matches {
        original(out, ped);
        return;
    }
    let before = BORROWED.load(Ordering::Relaxed);
    original(out, ped);
    let borrowed_delta = BORROWED.load(Ordering::Relaxed) != before;
    if borrowed_delta && is_canonical_user_ptr(out) {
        // SAFETY: `out` is the query struct just populated by `0x142C7A710` (`+0x14` = animKey).
        let cur_key = unsafe { rd::<u32>(out + 0x14) };
        if should_sync_query_anim_key(enabled, ped_matches, borrowed_delta, cur_key) {
            // SAFETY: `out + 0x14` is writable stack/caller memory just written at `0x142C7A7BD`.
            unsafe { core::ptr::write_unaligned((out + 0x14) as *mut u32, PISTOL_ANIM_KEY) };
            QUERY_KEYS_SYNCED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

extern "C" fn in_vehicle_can_use_weapon_hook(ped: usize, weapon_info: usize, flags: usize) -> u8 {
    // SAFETY: ORIGINAL_CAN_USE_WEAPON is published before the entry is patched.
    let original: extern "C" fn(usize, usize, usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_CAN_USE_WEAPON.load(Ordering::Relaxed)) };
    let real = original(ped, weapon_info, flags);
    if real != 0 {
        return real;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    let ped_matches = ped != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if enabled && ped_matches && is_canonical_user_ptr(weapon_info) && in_vehicle(ped) {
        // SAFETY: `weapon_info` is the live `CWeaponInfo*` just checked by `0x141466850`;
        // `0x1450E1330` is `CWeaponInfo::HasFlag` (flag `0x19` = firearm, verified at `0x14146694A`).
        let ok = unsafe {
            let has_flag: extern "C" fn(usize, u32) -> u8 =
                core::mem::transmute(game_addr(WEAPON_HAS_FLAG_RVA));
            if has_flag(weapon_info, WEAPON_FLAG_FIREARM) == 0 {
                false
            } else {
                let anim_info = rd::<usize>(weapon_info + 0x28);
                if !is_canonical_user_ptr(anim_info) || rd::<u32>(anim_info + ANIM_KEY) == 0 {
                    false
                } else {
                    let has_seat_clips: extern "C" fn(usize, usize) -> u8 =
                        core::mem::transmute(game_addr(SEAT_CLIPS_RVA));
                    has_seat_clips(ped, anim_info) != 0
                }
            }
        };
        if ok {
            CAN_USE_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
            return 1;
        }
    }
    real
}

extern "C" fn can_start_driveby_hook(
    ped: usize,
    seat_idx: u32,
    veh: usize,
    weapon_idx: i32,
    check_seat: u8,
) -> u8 {
    // SAFETY: ORIGINAL_CAN_START_DRIVEBY is published before the entry is patched.
    let original: extern "C" fn(usize, u32, usize, i32, u8) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_CAN_START_DRIVEBY.load(Ordering::Relaxed)) };
    let real = original(ped, seat_idx, veh, weapon_idx, check_seat);
    if real != 0 {
        return real;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    let ped_matches = ped != 0 && veh != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if enabled && ped_matches && in_vehicle(ped) && !IN_CAN_START.swap(true, Ordering::AcqRel) {
        // SAFETY: `USABLE_GUN_RVA` is hooked `Ped_HasUsableDriveByGun(ped)`.
        let usable = unsafe {
            let has_usable: extern "C" fn(usize) -> u8 =
                core::mem::transmute(game_addr(USABLE_GUN_RVA));
            has_usable(ped) != 0
        };
        IN_CAN_START.store(false, Ordering::Release);
        if usable {
            CAN_START_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
            return 1;
        }
    }
    real
}

extern "C" fn driveby_move_builder_hook(
    ctx: usize,
    out_query: usize,
    out_has_gun_anim: *mut u8,
) -> u8 {
    // SAFETY: ORIGINAL_MOVE_BUILDER is published before the entry is patched.
    let original: extern "C" fn(usize, usize, *mut u8) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_MOVE_BUILDER.load(Ordering::Relaxed)) };
    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || out_has_gun_anim.is_null() {
        return original(ctx, out_query, out_has_gun_anim);
    }
    let before = BORROWED.load(Ordering::Relaxed);
    let res = original(ctx, out_query, out_has_gun_anim);
    let borrowed_delta = BORROWED.load(Ordering::Relaxed) != before;
    if res != 0 && borrowed_delta {
        // SAFETY: `out_has_gun_anim` is the caller's non-null bool out-param written at `0x143608DAD`.
        let cur = unsafe { *out_has_gun_anim };
        if should_force_move_gun_anim(enabled, res, borrowed_delta, cur) {
            unsafe { *out_has_gun_anim = 1 };
            MOVE_GUN_ANIM_FORCED.fetch_add(1, Ordering::Relaxed);
        }
    }
    res
}

extern "C" fn driveby_move_builder2_hook(
    ctx: usize,
    out_query: usize,
    out_has_gun_anim: *mut u8,
) -> u8 {
    // SAFETY: ORIGINAL_MOVE_BUILDER2 is published before the entry is patched.
    let original: extern "C" fn(usize, usize, *mut u8) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_MOVE_BUILDER2.load(Ordering::Relaxed)) };
    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || out_has_gun_anim.is_null() {
        return original(ctx, out_query, out_has_gun_anim);
    }
    let before = BORROWED.load(Ordering::Relaxed);
    let res = original(ctx, out_query, out_has_gun_anim);
    let borrowed_delta = BORROWED.load(Ordering::Relaxed) != before;
    if res != 0 && borrowed_delta {
        // SAFETY: `out_has_gun_anim` is the caller's non-null bool out-param written at `0x143606BB5`.
        let cur = unsafe { *out_has_gun_anim };
        if should_force_move_gun_anim(enabled, res, borrowed_delta, cur) {
            unsafe { *out_has_gun_anim = 1 };
            MOVE2_GUN_ANIM_FORCED.fetch_add(1, Ordering::Relaxed);
        }
    }
    res
}

/// Detour on `UpdatePedVehWeaponFlag` (`0x141A6F630`): when the local player is in a vehicle
/// holding a 2H firearm (not unarmed `+0x351 & 0x80`) and actively aiming/firing, `0x141A6F7B6`
/// (`cmp eax, 2`) aborts before setting `PedComponent71 + 0x54F |= 1`. Restores that flag using
/// the exact same aiming/firing helpers (`0x144DA6540` -> `+0x10A8`, `0x14089E730`/`0x14089F280`).
extern "C" fn update_ped_veh_weapon_flag_hook(ped: usize) {
    // SAFETY: ORIGINAL_VEH_WEAPON_FLAG is published before the entry is patched.
    let original: extern "C" fn(usize) =
        unsafe { core::mem::transmute(ORIGINAL_VEH_WEAPON_FLAG.load(Ordering::Relaxed)) };
    original(ped);

    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || ped == 0 || ped != PLAYER.load(Ordering::Relaxed) {
        return;
    }
    VEH_WFLAG_CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: `ped` is the live player ped; all helper RVAs & offsets verified in `0x141A6F630`.
    unsafe {
        let entity_id = rd::<u32>(ped + ENTITY_ID);
        let comp71: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(COMP71_RVA));
        let c = comp71(entity_id);
        if !is_canonical_user_ptr(c) || !is_in_vehicle_flags(rd::<u32>(c + COMP71_FLAGS)) {
            return;
        }
        if (rd::<u8>(c + 0x54F) & 1) != 0 {
            return;
        }
        let get_wmgr: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(PED_WMGR_RVA));
        let wmgr = get_wmgr(entity_id);
        if !is_canonical_user_ptr(wmgr) {
            return;
        }
        let eq_sel = rd::<usize>(wmgr + 0x90);
        let eq = if is_canonical_user_ptr(eq_sel) {
            eq_sel
        } else {
            rd::<usize>(wmgr + 0x88)
        };
        if !is_canonical_user_ptr(eq) {
            VEH_WFLAG_WHY.fetch_or(1, Ordering::Relaxed);
            return;
        }
        let winfo = rd::<usize>(eq + 0x20);
        if !is_canonical_user_ptr(winfo) {
            VEH_WFLAG_WHY.fetch_or(2, Ordering::Relaxed);
            return;
        }
        let anim_info = rd::<usize>(winfo + 0x28);
        if !is_canonical_user_ptr(anim_info) {
            VEH_WFLAG_WHY.fetch_or(4, Ordering::Relaxed);
            return;
        }
        let winfo2 = rd::<usize>(anim_info + 0x10);
        if !is_canonical_user_ptr(winfo2) || (rd::<u8>(winfo2 + 0x351) & 0x80) != 0 {
            VEH_WFLAG_WHY.fetch_or(8, Ordering::Relaxed);
            return;
        }
        let get_pinfo: extern "C" fn(u32) -> usize =
            core::mem::transmute(game_addr(PED_PLAYER_INFO_RVA));
        let pinfo = get_pinfo(entity_id);
        if !is_canonical_user_ptr(pinfo) {
            return;
        }
        let aim_ctrl = rd::<usize>(pinfo + 0x10A8);
        if !is_canonical_user_ptr(aim_ctrl) {
            return;
        }
        let check_a: extern "C" fn(usize, u8, u8, u32, u8, u8) -> u8 =
            core::mem::transmute(game_addr(PLAYER_AIMING_A_RVA));
        let check_b: extern "C" fn(usize, u8) -> u8 =
            core::mem::transmute(game_addr(PLAYER_AIMING_B_RVA));
        if PLAYER_AIM_INPUT.load(Ordering::Relaxed)
            || PLAYER_FIRE_INPUT.load(Ordering::Relaxed)
            || check_a(aim_ctrl, 1, 1, 0, 1, 0) != 0
            || check_b(aim_ctrl, 1) != 0
        {
            let flag_ptr = (c + 0x54F) as *mut u8;
            *flag_ptr |= 1;
            ONEHAND_FLAG_FORCED.fetch_add(1, Ordering::Relaxed);
        } else {
            VEH_WFLAG_WHY.fetch_or(0x10, Ordering::Relaxed);
        }
    }
}

/// Detour on `RequiresAimBeforeFire` (`0x14089EB10`): when the local player is in a vehicle
/// holding a 2H firearm (`CWeaponInfo + 0x351 & 0x20` or `+0x362 & 0x20`), `0x14089EB10` returns
/// `1` before checking the player's drive-by control mode, causing both `IsPlayerAimingInVehicle`
/// (`0x14089E730`) and `IsPlayerFiringInVehicle` (`0x14089F280`) to return `0` on bikes.
extern "C" fn aim_fire_block_hook(aim_ctrl: usize) -> u8 {
    // SAFETY: ORIGINAL_AIM_FIRE_BLOCK is published before the entry is patched.
    let original: extern "C" fn(usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_AIM_FIRE_BLOCK.load(Ordering::Relaxed)) };
    let real = original(aim_ctrl);
    if real == 0 {
        return 0;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || !is_canonical_user_ptr(aim_ctrl) {
        return real;
    }
    // SAFETY: `aim_ctrl + 8` is `CPed*` (verified at `0x14089EB19`).
    let ped = unsafe { rd::<usize>(aim_ctrl + 8) };
    if ped == 0 || ped != PLAYER.load(Ordering::Relaxed) || !in_vehicle(ped) {
        return real;
    }
    AIM_FIRE_RAW_ONES.fetch_add(1, Ordering::Relaxed);
    // SAFETY: `0x144EDCC30` (`GetEquippedWeaponAnimInfo`) and `0x1450E1330` (`HasFlag`) verified.
    let should_unblock = unsafe {
        let get_anim: extern "C" fn(usize, u8) -> usize =
            core::mem::transmute(game_addr(EQUIPPED_ANIM_INFO_RVA));
        let anim = get_anim(ped, 0);
        if !is_canonical_user_ptr(anim) {
            false
        } else {
            let winfo = rd::<usize>(anim + 0x10);
            if !is_canonical_user_ptr(winfo) {
                false
            } else {
                let has_flag: extern "C" fn(usize, u32) -> u8 =
                    core::mem::transmute(game_addr(WEAPON_HAS_FLAG_RVA));
                has_flag(winfo, WEAPON_FLAG_FIREARM) != 0
                    && ((rd::<u8>(winfo + 0x351) & 0x20) != 0
                        || (rd::<u8>(winfo + 0x362) & 0x20) != 0)
            }
        }
    };
    if should_unblock {
        AIM_FIRE_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    real
}

/// Detour on `IsPedHoldingTwoHandedWeapon` (`0x140C455C0`): for the local player in a vehicle,
/// returns `0` so `TaskPlayerDriveBy` (`0x1417A0360`), `TaskAimGunVehicleDriveBy` (`0x1446CDF04`),
/// `0x140BA4355`, and `0x14473D273` treat 2H firearms identically to 1H pistols.
extern "C" fn is_two_handed_hook(tagged_ped: usize) -> u8 {
    // SAFETY: ORIGINAL_IS_TWO_HANDED is published before the entry is patched.
    let original: extern "C" fn(usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_IS_TWO_HANDED.load(Ordering::Relaxed)) };
    let real = original(tagged_ped);
    if real == 0 {
        return 0;
    }
    let ped = tagged_ped & !0xFusize;
    if ENABLED.load(Ordering::Relaxed) && ped != 0 && ped == PLAYER.load(Ordering::Relaxed) && in_vehicle(ped) {
        TWO_HANDED_OVERRIDDEN.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    real
}

/// Detour on `DriveBy_CanUseClipSet` (`0x141466E70`): called by both gates of
/// `CTaskPlayerDriveBy::ChooseDriveByState` (`0x142E61AA0`, `0x144707120`), `InVehicle_CanUseWeapon`
/// (`0x141466A93`), and `Ped_HasUsableDriveByGun` (`0x14158F07D`). If a bike/vehicle seat's
/// `0x141466F89` driver-disable flag or `0x141075FB0` clipset lookup rejects a 2H firearm that
/// already passes `DriveBy_HasSeatClips`, unblock it for the local player in a vehicle.
extern "C" fn driveby_can_use_clipset_hook(ped: usize, anim_info: usize) -> u8 {
    // SAFETY: ORIGINAL_CAN_USE_CLIPSET is published before the entry is patched.
    let original: extern "C" fn(usize, usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_CAN_USE_CLIPSET.load(Ordering::Relaxed)) };
    let real = original(ped, anim_info);
    if real != 0 {
        return real;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || ped == 0 || ped != PLAYER.load(Ordering::Relaxed) || !is_canonical_user_ptr(anim_info) {
        return 0;
    }
    if !in_vehicle(ped) {
        return 0;
    }
    CAN_USE_CLIPSET_ZEROS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: `anim_info + 0x10` is `CWeaponInfo*` (`0x141466F70`), `WEAPON_HAS_FLAG_RVA` & `SEAT_CLIPS_RVA` verified.
    let ok = unsafe {
        let winfo = rd::<usize>(anim_info + 0x10);
        if !is_canonical_user_ptr(winfo) || rd::<u32>(anim_info + ANIM_KEY) == 0 {
            false
        } else {
            let has_flag: extern "C" fn(usize, u32) -> u8 =
                core::mem::transmute(game_addr(WEAPON_HAS_FLAG_RVA));
            if has_flag(winfo, WEAPON_FLAG_FIREARM) == 0 {
                false
            } else {
                let has_seat_clips: extern "C" fn(usize, usize) -> u8 =
                    core::mem::transmute(game_addr(SEAT_CLIPS_RVA));
                has_seat_clips(ped, anim_info) != 0
            }
        }
    };
    if ok {
        CAN_USE_CLIPSET_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    0
}

/// Detour on `CTaskPlayerDriveBy::ChooseDriveByState` (`0x144AC7B60`): called every frame by
/// `CTaskPlayerDriveBy::State_1_Idle_OnUpdate` (`0x144ACAD60` -> `0x144ACAFA0`, vehicle `+0x898`).
/// Returns `1` (stay idle / hands on handlebars) or `2` (`State_DriveBy` -> `0x144ACB540` spawns
/// `CTaskVehicleGun`). When the local player is in a vehicle holding a firearm and actively
/// aiming/firing yet `ChooseDriveByState` returned `1`, return `2` so `CTaskVehicleGun` starts
/// natively (taking the right hand off the handlebars to aim/fire).
extern "C" fn choose_driveby_state_hook(task: usize, ped: usize) -> i32 {
    // SAFETY: ORIGINAL_CHOOSE_DRIVEBY_STATE is published before the entry is patched.
    let original: extern "C" fn(usize, usize) -> i32 =
        unsafe { core::mem::transmute(ORIGINAL_CHOOSE_DRIVEBY_STATE.load(Ordering::Relaxed)) };
    let real = original(task, ped);
    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || ped == 0 || ped != PLAYER.load(Ordering::Relaxed) {
        return real;
    }
    CHOOSE_STATE_CALLS.fetch_add(1, Ordering::Relaxed);
    if real != 1 || !in_vehicle(ped) {
        return real;
    }
    // SAFETY: `ped` is the live player ped; all helper RVAs & offsets verified in `0x141A6F630`/`0x144AC8A50`.
    let should_start = unsafe {
        let entity_id = rd::<u32>(ped + ENTITY_ID);
        let get_wmgr: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(PED_WMGR_RVA));
        let wmgr = get_wmgr(entity_id);
        if !is_canonical_user_ptr(wmgr) {
            false
        } else {
            let eq_hand = rd::<usize>(wmgr + 0x88);
            let eq = if is_canonical_user_ptr(eq_hand) {
                eq_hand
            } else {
                rd::<usize>(wmgr + 0x90)
            };
            if !is_canonical_user_ptr(eq) {
                false
            } else {
                let wobj = rd::<usize>(eq + 0x20);
                let anim_info = if is_canonical_user_ptr(wobj) {
                    rd::<usize>(wobj + 0x28)
                } else {
                    0
                };
                let winfo = if is_canonical_user_ptr(anim_info) {
                    rd::<usize>(anim_info + 0x10)
                } else {
                    0
                };
                if !is_canonical_user_ptr(winfo) || (rd::<u8>(winfo + 0x351) & 0x80) != 0 {
                    false
                } else {
                    let has_flag: extern "C" fn(usize, u32) -> u8 =
                        core::mem::transmute(game_addr(WEAPON_HAS_FLAG_RVA));
                    if has_flag(winfo, WEAPON_FLAG_FIREARM) == 0 {
                        false
                    } else {
                        let get_pinfo: extern "C" fn(u32) -> usize =
                            core::mem::transmute(game_addr(PED_PLAYER_INFO_RVA));
                        let pinfo = get_pinfo(entity_id);
                        let aim_ctrl = if is_canonical_user_ptr(pinfo) {
                            rd::<usize>(pinfo + 0x10A8)
                        } else {
                            0
                        };
                        if PLAYER_AIM_INPUT.load(Ordering::Relaxed)
                            || PLAYER_FIRE_INPUT.load(Ordering::Relaxed)
                        {
                            true
                        } else if !is_canonical_user_ptr(aim_ctrl) {
                            false
                        } else {
                            let check_a: extern "C" fn(usize, u8, u8, u32, u8, u8) -> u8 =
                                core::mem::transmute(game_addr(PLAYER_AIMING_A_RVA));
                            let check_b: extern "C" fn(usize, u8) -> u8 =
                                core::mem::transmute(game_addr(PLAYER_AIMING_B_RVA));
                            check_a(aim_ctrl, 1, 1, 0, 1, 0) != 0 || check_b(aim_ctrl, 1) != 0
                        }
                    }
                }
            }
        }
    };
    if should_start {
        CHOOSE_STATE_FORCED.fetch_add(1, Ordering::Relaxed);
        return 2;
    }
    real
}

/// Detour on `CTaskPlayerDriveBy::CanDoDriveBy` (`0x144AC8A50`): called at `0x144AC815D` inside
/// `ChooseDriveByState` (`0x144AC7B60`). When the local player is in a vehicle holding a firearm
/// (`HasFlag(0x19) != 0`, not unarmed `+0x351 & 0x80`) yet `CanDoDriveBy` returns `0` (e.g. due
/// to `[wmgr + 0x88] != [wmgr + 0x90]` or driver/bike gate), return `1` so `ChooseDriveByState`
/// transitions to State `2` (`CTaskVehicleGun`).
extern "C" fn can_do_driveby_hook(task: usize, ped: usize, veh: usize) -> u8 {
    // SAFETY: ORIGINAL_CAN_DO_DRIVEBY is published before the entry is patched.
    let original: extern "C" fn(usize, usize, usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_CAN_DO_DRIVEBY.load(Ordering::Relaxed)) };
    let real = original(task, ped, veh);
    let enabled = ENABLED.load(Ordering::Relaxed);
    if !enabled || ped == 0 || ped != PLAYER.load(Ordering::Relaxed) {
        return real;
    }
    CAN_DO_DRIVEBY_CALLS.fetch_add(1, Ordering::Relaxed);
    if real != 0 || veh == 0 || !in_vehicle(ped) {
        return real;
    }
    // SAFETY: `ped` is the live player ped; helper RVAs & offsets verified in `0x144AC8A50`.
    let has_firearm = unsafe {
        let entity_id = rd::<u32>(ped + ENTITY_ID);
        let get_wmgr: extern "C" fn(u32) -> usize = core::mem::transmute(game_addr(PED_WMGR_RVA));
        let wmgr = get_wmgr(entity_id);
        if !is_canonical_user_ptr(wmgr) {
            false
        } else {
            let eq_hand = rd::<usize>(wmgr + 0x88);
            let eq = if is_canonical_user_ptr(eq_hand) {
                eq_hand
            } else {
                rd::<usize>(wmgr + 0x90)
            };
            let wobj = if is_canonical_user_ptr(eq) {
                rd::<usize>(eq + 0x20)
            } else {
                0
            };
            let anim_info = if is_canonical_user_ptr(wobj) {
                rd::<usize>(wobj + 0x28)
            } else {
                0
            };
            let winfo = if is_canonical_user_ptr(anim_info) {
                rd::<usize>(anim_info + 0x10)
            } else {
                0
            };
            if !is_canonical_user_ptr(winfo) || (rd::<u8>(winfo + 0x351) & 0x80) != 0 {
                false
            } else {
                let has_flag: extern "C" fn(usize, u32) -> u8 =
                    core::mem::transmute(game_addr(WEAPON_HAS_FLAG_RVA));
                has_flag(winfo, WEAPON_FLAG_FIREARM) != 0
            }
        }
    };
    if has_firearm {
        CAN_DO_DRIVEBY_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    0
}

/// Detour on `IsPlayerFiringInVehicle` (`0x14089F280`): on motorcycles (`vtype=7`),
/// `GetVehFireControl` (`0x14089F1C0`) reads control `0xA3` instead of car `0x128`, returning `0`
/// even while the player holds their drive-by fire button (`oh=0/100 why=0x11`, `cds=0/133`).
/// Bridges the player's live in-vehicle firearm fire input (`PLAYER_FIRE_INPUT`) so all 20 callers
/// (including `CTaskAimGunVehicleDriveBy::WantsToFire` `0x14179014B`) fire natively on bikes.
extern "C" fn is_player_firing_hook(aim_ctrl: usize, check_block: u8) -> u8 {
    // SAFETY: ORIGINAL_IS_PLAYER_FIRING is published before the entry is patched.
    let original: extern "C" fn(usize, u8) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_IS_PLAYER_FIRING.load(Ordering::Relaxed)) };
    let real = original(aim_ctrl, check_block);
    if real != 0 {
        return real;
    }
    if !ENABLED.load(Ordering::Relaxed)
        || !PLAYER_FIRE_INPUT.load(Ordering::Relaxed)
        || !is_canonical_user_ptr(aim_ctrl)
    {
        return 0;
    }
    // SAFETY: `aim_ctrl + 8` is `CPed*` (verified at `0x14089F29E`).
    let ped = unsafe { rd::<usize>(aim_ctrl + 8) };
    if ped != 0 && ped == PLAYER.load(Ordering::Relaxed) && in_vehicle(ped) {
        FIRING_BRIDGED.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    0
}

/// Detour on `IsPlayerAimingInVehicle` (`0x14089E730`): on motorcycles (`vtype=7`),
/// `GetVehAimControl` (`0x140D2F570`) reads `[control + 0x2CD8]` instead of car `[control + 0x2EEC]`,
/// returning `0` while aiming or firing so `CTaskAimGunVehicleDriveBy::WantsToAim` (`0x14178FFF0`),
/// `UpdatePedVehWeaponFlag` (`0x141A6F630`), and 42 other callers see the player as not aiming and
/// exit drive-by to Outro (`State 1`). Bridges `PLAYER_AIM_INPUT || PLAYER_FIRE_INPUT` for the
/// local player in a vehicle.
extern "C" fn is_player_aiming_hook(
    aim_ctrl: usize,
    a2: u8,
    a3: u32,
    a4: u8,
    a5: u8,
    a6: u8,
) -> u8 {
    // SAFETY: ORIGINAL_IS_PLAYER_AIMING is published before the entry is patched.
    let original: extern "C" fn(usize, u8, u32, u8, u8, u8) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_IS_PLAYER_AIMING.load(Ordering::Relaxed)) };
    let real = original(aim_ctrl, a2, a3, a4, a5, a6);
    if real != 0 {
        return real;
    }
    if !ENABLED.load(Ordering::Relaxed) || !is_canonical_user_ptr(aim_ctrl) {
        return 0;
    }
    // SAFETY: `aim_ctrl + 8` is `CPed*` (verified at `0x14089E740`).
    let ped = unsafe { rd::<usize>(aim_ctrl + 8) };
    if ped != 0 && ped == PLAYER.load(Ordering::Relaxed) && in_vehicle(ped) {
        AIMING_CALLS.fetch_add(1, Ordering::Relaxed);
        if PLAYER_AIM_INPUT.load(Ordering::Relaxed) || PLAYER_FIRE_INPUT.load(Ordering::Relaxed) {
            AIMING_BRIDGED.fetch_add(1, Ordering::Relaxed);
            return 1;
        }
    }
    0
}

/// Read-only telemetry hook on `CTaskPlayerDriveBy::State_2_OnEnter` (`0x144ACB540`): counts how
/// many times the local player actually enters `State_2` (`CTaskVehicleGun`).
extern "C" fn state2_enter_hook(task: usize, ped: usize) {
    if ped != 0 && ped == PLAYER.load(Ordering::Relaxed) {
        STATE2_ENTERS.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: ORIGINAL_STATE2_ENTER is published before the entry is patched.
    let original: extern "C" fn(usize, usize) =
        unsafe { core::mem::transmute(ORIGINAL_STATE2_ENTER.load(Ordering::Relaxed)) };
    original(task, ped);
}

/// Detour on `IsPlayerAimingInVehicleRaw` (`0x14089F3F0`): bridges `PLAYER_AIM_INPUT || PLAYER_FIRE_INPUT`
/// for `CPlayerPedTargeting::Update` (`0x14089E410`) so `[aim_ctrl + 0xCB3] & 2` and
/// `[aim_ctrl + 0xCB2] & 0x10` stay set on motorcycles (`vtype=7`).
extern "C" fn aiming_raw_hook(aim_ctrl: usize, check_block: u8) -> u8 {
    // SAFETY: ORIGINAL_AIMING_RAW is published before the entry is patched.
    let original: extern "C" fn(usize, u8) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_AIMING_RAW.load(Ordering::Relaxed)) };
    let real = original(aim_ctrl, check_block);
    if real != 0 {
        return real;
    }
    if !ENABLED.load(Ordering::Relaxed)
        || !(PLAYER_AIM_INPUT.load(Ordering::Relaxed) || PLAYER_FIRE_INPUT.load(Ordering::Relaxed))
        || !is_canonical_user_ptr(aim_ctrl)
    {
        return 0;
    }
    // SAFETY: `aim_ctrl + 8` is `CPed*` (verified at `0x14089F3FA`).
    let ped = unsafe { rd::<usize>(aim_ctrl + 8) };
    if ped != 0 && ped == PLAYER.load(Ordering::Relaxed) && in_vehicle(ped) {
        AIMING_RAW_BRIDGED.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    0
}

/// Detour on `CTaskAimGunVehicleDriveBy::CanFireInner` (`0x1446CF9F0`): unblocks `0x1C5` (seat
/// flag `+0x35 & 0x10`) and `0x1E0` (`0x140D1C240` inline 2H check) -> `1` for the local player
/// in a vehicle so `CTaskAimGunVehicleDriveBy` transitions into `State_3_Fire` (native firing +
/// recoil animation), while preserving `0x1DF` (out-of-ammo).
extern "C" fn can_fire_inner_hook(task: usize, ped: usize) -> u32 {
    // SAFETY: ORIGINAL_CAN_FIRE_INNER is published before the entry is patched.
    let original: extern "C" fn(usize, usize) -> u32 =
        unsafe { core::mem::transmute(ORIGINAL_CAN_FIRE_INNER.load(Ordering::Relaxed)) };
    let real = original(task, ped);
    if !ENABLED.load(Ordering::Relaxed) || ped == 0 || ped != PLAYER.load(Ordering::Relaxed) {
        return real;
    }
    CAN_FIRE_CALLS.fetch_add(1, Ordering::Relaxed);
    if real == 1 {
        return 1;
    }
    CAN_FIRE_LAST_BLOCK.store(real, Ordering::Relaxed);
    if (real == 0x1C5 || real == 0x1E0) && in_vehicle(ped) {
        CAN_FIRE_UNBLOCKED.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    real
}

/// Detour on `GetFireTriggerAxis` (`0x14089ED30`): returns `1.0` when the local player is holding
/// their in-vehicle firearm fire trigger on a motorcycle (`vtype=7`), fixing continuous full-auto
/// trigger hold in `0x142C81146` (and `0x142C7D4B3`, `0x14089EA9E`, `0x14089F299`) so Uzis, SMGs,
/// and machine guns fire full-auto instead of single-shot like a pistol.
extern "C" fn fire_trigger_axis_hook(aim_ctrl: usize) -> f32 {
    // SAFETY: ORIGINAL_FIRE_TRIGGER_AXIS is published before the entry is patched.
    let original: extern "C" fn(usize) -> f32 =
        unsafe { core::mem::transmute(ORIGINAL_FIRE_TRIGGER_AXIS.load(Ordering::Relaxed)) };
    let real = original(aim_ctrl);
    if real >= 0.5 {
        return real;
    }
    if !ENABLED.load(Ordering::Relaxed)
        || !PLAYER_FIRE_INPUT.load(Ordering::Relaxed)
        || !is_canonical_user_ptr(aim_ctrl)
    {
        return real;
    }
    // SAFETY: `aim_ctrl + 8` is `CPed*` (verified at `0x14089ED40`).
    let ped = unsafe { rd::<usize>(aim_ctrl + 8) };
    if ped != 0 && ped == PLAYER.load(Ordering::Relaxed) && in_vehicle(ped) {
        TRIGGER_AXIS_BRIDGED.fetch_add(1, Ordering::Relaxed);
        return 1.0;
    }
    real
}

extern "C" fn seat_clips_hook(ped: usize, info: usize) -> u8 {
    // SAFETY: ORIGINAL_SEAT_CLIPS is published before the entry is patched.
    let original: extern "C" fn(usize, usize) -> u8 =
        unsafe { core::mem::transmute(ORIGINAL_SEAT_CLIPS.load(Ordering::Relaxed)) };
    let real = original(ped, info);
    if real != 0 {
        // A seat's `CVehicleDriveByInfo` just passed `DriveBy_HasSeatClips` natively: mark the
        // active or candidate entry as live-verified so matching seats can reuse it immediately.
        if !CACHED_VERIFIED.load(Ordering::Relaxed) {
            let active_cached = CACHED_DRIVEBY_ENTRY.load(Ordering::Acquire);
            if active_cached != 0 && ped == PLAYER.load(Ordering::Relaxed) {
                CACHED_VERIFIED.store(true, Ordering::Release);
            } else {
                let cand = CANDIDATE_DRIVEBY_ENTRY.load(Ordering::Acquire);
                if cand != 0 {
                    CACHED_DRIVEBY_ENTRY.store(cand, Ordering::Release);
                    CACHED_VERIFIED.store(true, Ordering::Release);
                }
            }
        }
        return real;
    }
    let enabled = ENABLED.load(Ordering::Relaxed);
    let ped_matches = ped != 0 && info != 0 && ped == PLAYER.load(Ordering::Relaxed);
    if enabled && ped_matches {
        let tid = sys::thread_id();
        // SAFETY: `info` is the game's weapon anim info for this call.
        let key = unsafe { rd::<u32>(info + ANIM_KEY) };
        let in_chk = thread_in_check(tid);
        if !in_chk && key != 0 {
            let (in_veh, seat_layout_hash) = ped_vehicle_layout(ped);
            if in_veh {
                // 1. Try a previously verified entry for THIS exact seat_layout_hash (or fallback
                //    cached entry) via a one-shot native retry.
                let preferred = {
                    let by_std = layout_cache_get(seat_layout_hash, LAYOUT_HASH_STANDARD_SEAT);
                    if by_std != 0 {
                        by_std
                    } else {
                        let by_m2 = layout_cache_get(seat_layout_hash, LAYOUT_HASH_MODE2_SEAT);
                        if by_m2 != 0 {
                            by_m2
                        } else {
                            ensure_cached_driveby_entry()
                        }
                    }
                };
                if preferred != 0
                    && !BORROW_DRIVEBY_INFO.load(Ordering::Acquire)
                    && !BORROW_RETRY_TRIED.swap(true, Ordering::AcqRel)
                {
                    SESSION_DRIVEBY_ENTRY.store(preferred, Ordering::Release);
                    BORROW_DRIVEBY_INFO.store(true, Ordering::Release);
                    let retry = original(ped, info);
                    if retry != 0 {
                        CACHED_VERIFIED.store(true, Ordering::Release);
                        layout_cache_put(seat_layout_hash, LAYOUT_HASH_STANDARD_SEAT, preferred);
                        layout_cache_put(seat_layout_hash, LAYOUT_HASH_MODE2_SEAT, preferred);
                        DRIVEBY_INFO_BORROWED.fetch_add(1, Ordering::Relaxed);
                        return retry;
                    }
                    SESSION_DRIVEBY_ENTRY.store(0, Ordering::Release);
                    BORROW_DRIVEBY_INFO.store(false, Ordering::Release);
                }
                // 2. One-shot per-vehicle-session verified scan over `CVehicleMetadataMgr`: even if
                //    a car entry was already verified earlier, a bike/boat/mount gets its OWN
                //    live-verified `DriveBySeatEntry*` confirmed by RAGE9's `DriveBy_HasSeatClips`.
                if !SESSION_SCAN_DONE.swap(true, Ordering::AcqRel) {
                    let mut verified_entry = 0usize;
                    scan_metadata_driveby_entries(|entry| {
                        SESSION_DRIVEBY_ENTRY.store(entry, Ordering::Release);
                        BORROW_DRIVEBY_INFO.store(true, Ordering::Release);
                        if original(ped, info) != 0 {
                            verified_entry = entry;
                            true
                        } else {
                            false
                        }
                    });
                    if verified_entry != 0 {
                        SESSION_DRIVEBY_ENTRY.store(verified_entry, Ordering::Release);
                        layout_cache_put(seat_layout_hash, LAYOUT_HASH_STANDARD_SEAT, verified_entry);
                        layout_cache_put(seat_layout_hash, LAYOUT_HASH_MODE2_SEAT, verified_entry);
                        if !CACHED_VERIFIED.load(Ordering::Relaxed) {
                            CACHED_DRIVEBY_ENTRY.store(verified_entry, Ordering::Release);
                            CACHED_VERIFIED.store(true, Ordering::Release);
                        }
                        BORROW_DRIVEBY_INFO.store(true, Ordering::Release);
                        DRIVEBY_INFO_BORROWED.fetch_add(1, Ordering::Relaxed);
                        return 1;
                    }
                    SESSION_DRIVEBY_ENTRY.store(0, Ordering::Release);
                    BORROW_DRIVEBY_INFO.store(false, Ordering::Release);
                }
                // 3. Last-resort override: keep the gun in hand so the fallback shooter can fire.
                if should_override_seat_clips(enabled, ped_matches, key, in_chk, true, real) {
                    SEAT_OVERRIDES.fetch_add(1, Ordering::Relaxed);
                    LAST_SEAT_OVERRIDE_MS.store(sys::now_ms(), Ordering::Release);
                    return 1;
                }
            }
        }
    }
    real
}
