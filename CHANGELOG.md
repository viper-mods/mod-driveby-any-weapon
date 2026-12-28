# Changelog

## v0.3.4

- **Added: "Require Equip Before Firing" safety toggle (`require_equip_before_fire`, default `false`):**
  - When enabled (in-game Mod Menu, `mods/viper_driveby_any_weapon.toml` under `[mod]`, or the
    VIper Launcher Settings UI), entering a vehicle starts holstered/unarmed and pressing `RB`
    (`INPUT_VEH_ATTACK`) / `LB` (`INPUT_VEH_AIM`) will NOT auto-draw or accidentally fire a weapon
    until you explicitly equip one in the vehicle (`X` / `Square` / `Tab` / scroll wheel or the mod
    menu).
  - While holstered in this mode, the aim reticle stays hidden until a weapon is equipped.
- **Added: VIper Launcher Configuration UI (`viper_driveby_any_weapon.ui.html`)** for toggling
  `enabled`, `require_equip_before_fire`, and `show_reticle` directly from the Installed Mods tab.

## v0.3.4-beta.1

- **Added: "Require Equip Before Firing" safety toggle (`require_equip_before_fire`, default `false`):**
  - When enabled (in-game Mod Menu, `mods/viper_driveby_any_weapon.toml` under `[mod]`, or the new
    VIper Launcher configuration page `viper_driveby_any_weapon.ui.html`), entering a vehicle starts
    holstered/unarmed and pressing `RB` (`INPUT_VEH_ATTACK`) / `LB` (`INPUT_VEH_AIM`) will NOT
    auto-draw or accidentally fire a weapon until you explicitly equip one in the vehicle (via
    `X` / `Square` / `Tab` / scroll wheel `INPUT_VEH_SELECT_NEXT_WEAPON`, weapon wheel, or the mod
    menu).
  - While holstered in this mode, the aim reticle also stays hidden until you equip a weapon, giving
    instant visual feedback that the safety is on.
- **Added: VIper Launcher Configuration UI (`viper_driveby_any_weapon.ui.html`)** for toggling
  `enabled`, `require_equip_before_fire`, and `show_reticle` directly from the Installed Mods tab.

## v0.3.3

- **Native drive-by aiming, firing, recoil, and muzzle flash animations in cars AND motorcycles for all firearms (rifles, shotguns, SMGs, Uzis, machine guns, snipers, launchers):**
  - Unblocked native RAGE9 drive-by animations for 2H firearms in vehicles (`BuildWeaponAnimQuery`
    `0x142C7A710`, `InVehicle_CanUseWeapon` `0x141466850`, `CanStartDriveBy` `0x1417A0950`,
    `Ped_HasUsableDriveByGun` `0x14158F000`, `SeatWeaponAllowlist` `0x14385A970`,
    `DriveByMoveBuilder`/`2` `0x143608CA0`/`0x143606AC0`, `IsPedHoldingTwoHandedWeapon` `0x140C455C0`,
    `DriveBy_CanUseClipSet` `0x141466E70`, `RequiresAimBeforeFire` `0x14089EB10`,
    `UpdatePedVehWeaponFlag` `0x141A6F630`) — player-only, in-vehicle-only, zero shared `CWeaponInfo`
    mutation (NPCs and on-foot animations stay 100% untouched).
  - Full motorcycle (`vtype=7`) native drive-by support: bridged motorcycle vehicle drive-by
    controls (`CTaskPlayerDriveBy::ChooseDriveByState` `0x144AC7B60`, `CanDoDriveBy` `0x144AC8A50`,
    `IsPlayerFiringInVehicle` `0x14089F280`, `IsPlayerAimingInVehicle` `0x14089E730`,
    `IsPlayerAimingInVehicleRaw` `0x14089F3F0`, `CanFireInner` `0x1446CF9F0`, and
    `GetFireTriggerAxis` `0x14089ED30` for continuous full-auto Uzis/SMGs/machine guns).
  - Confirmed end-to-end in-game on both cars and motorcycles (shotguns, Uzis, SMGs, rifles, and
    machine guns aim one-handed off the handlebars and fire natively with full recoil and muzzle flash).

## v0.3.3-beta.14

- **Fixed: Motorcycle (`vtype=7`) Uzis, SMGs, and machine guns firing single-shot like a pistol (`GetFireTriggerAxis` `0x14089ED30`):**
  - `v0.3.3-beta.13` confirmed native motorcycle firing & recoil worked for shotguns (`a2=126`,
    `ai=0/1947`, `s2=1`), while full-auto weapons (Uzis, SMGs, machine guns) still fired
    single-shot like a semi-auto pistol.
  - Disassembly of the 5 callers of `GetFireTriggerAxis` (`0x14089ED30`) revealed that the weapon's
    own continuous-trigger controller (`0x142C81146`) and trigger-pressure query (`0x142C7D4B3`)
    call `GetFireTriggerAxis` directly (bypassing `IsPlayerFiringInVehicle` `0x14089F280`). On
    motorcycles (`vtype=7`), `GetFireTriggerAxis` reads `GetVehFireControl(7)` (`0xA3`) and returns
    `0.0`, causing full-auto weapons to see the trigger as released after every shot.
  - Added a player-only, in-vehicle-only detour on `GetFireTriggerAxis` (`0x14089ED30`, 16-byte
    verified prologue, zero RIP-relative bytes) returning `1.0` while `PLAYER_FIRE_INPUT` is held.

## v0.3.3-beta.13

- **Fixed: Motorcycle (`vtype=7`) native firing + gun recoil animation (`IsPlayerAimingInVehicleRaw` `0x14089F3F0` & `CanFireInner` `0x1446CF9F0`):**
  - `v0.3.3-beta.12` achieved the motorcycle aiming breakthrough: `s2=1`, `cds=0/336`, `cdd=0/58`,
    `ai=80/1563`, `fi=32` — the rider lifted their right arm off the handlebars and aimed the gun
    one-handed, yet `CTaskAimGunVehicleDriveBy` did not enter `State_3_Fire` (so fallback spawned
    bullets without native gun recoil/muzzle flash).
  - Disassembly revealed two remaining gates on motorcycles:
    1. `CPlayerPedTargeting::Update` (`0x14089E410` -> `0x14089E41E`) calls `IsPlayerAimingInVehicleRaw`
       (`0x14089F3F0`) directly (bypassing `IsPlayerAimingInVehicle` `0x14089E730`), leaving
       `[aim_ctrl + 0xCB3] & 2` and `[aim_ctrl + 0xCB2] & 0x10` cleared on `vtype=7`.
    2. `CTaskAimGunVehicleDriveBy::CanFireInner` (`0x1446CF9F0`) gates `State_2_Aim -> State_3_Fire`
       and blocks with `0x1E0` (`0x140D1C240` inline 2H check at `0x140D1C2B0`) or `0x1C5` (seat flag
       `+0x35 & 0x10`).
  - Added player-only, in-vehicle-only detours on `IsPlayerAimingInVehicleRaw` (`0x14089F3F0`,
    14-byte verified prologue) and `CanFireInner` (`0x1446CF9F0`, 15-byte verified prologue,
    unblocking `0x1C5`/`0x1E0 -> 1` while preserving `0x1DF` out-of-ammo).

## v0.3.3-beta.12

- **Fixed: Motorcycle (`vtype=7`) `IsPlayerAimingInVehicle` (`0x14089E730`) reading wrong aim control (`[control + 0x2CD8]` vs car `[control + 0x2EEC]`):**
  - `v0.3.3-beta.11` telemetry confirmed a major breakthrough: `ChooseDriveByState` transitioned
    `1 -> 2` (`cds=178/515`), `CanDoDriveBy` passed natively all 203 times (`cdd=0/203`), and
    `IsPlayerFiringInVehicle` bridged fire input (`fi=24`).
  - Disassembly of `IsPlayerAimingInVehicle` (`0x14089E730` -> `0x14089F3F0` -> `GetVehAimControl`
    `0x140D2F570`, jump table `0x14674C3F4`) revealed that just like `GetVehFireControl`,
    motorcycles (`vtype=7`) read `[control + 0x2CD8]` instead of car `[control + 0x2EEC]`. As a
    result, all 45 callers — including `CTaskAimGunVehicleDriveBy::WantsToAim` (`0x14178FFF0` ->
    `0x14179007A`) and `UpdatePedVehWeaponFlag` (`0x141A6F768`, `0x141A6F89D`) — received `0`,
    causing `CTaskAimGunVehicleDriveBy` (`0x1446D1750`) to immediately exit to Outro (`State 1`).
  - Added a player-only, in-vehicle-only detour on `IsPlayerAimingInVehicle` (`0x14089E730`,
    16-byte verified prologue, zero RIP-relative bytes) bridging `PLAYER_AIM_INPUT || PLAYER_FIRE_INPUT`,
    plus a read-only `s2` telemetry counter on `CTaskPlayerDriveBy::State_2_OnEnter` (`0x144ACB540`,
    18-byte verified prologue).

## v0.3.3-beta.11

- **Fixed: Motorcycle (`vtype=7`) drive-by fire input mismatch (`0x14089F1C0(7) = 0xA3` vs car `0x128`) causing `IsPlayerFiringInVehicle` (`0x14089F280`) & `ChooseDriveByState` (`0x144AC7B60`) to see `0` while firing:**
  - `v0.3.3-beta.10` telemetry (`cds=0/133, cdd=0/0, oh=0/100 why=0x11`) proved that `ChooseDriveByState`
    (`0x144AC7B60`) ran 133 times on the motorcycle yet NEVER reached `CanDoDriveBy` (`cdd=0/0`),
    and `why=0x11` (`0x10`) proved both `IsPlayerAimingInVehicle` (`0x14089E730`) and
    `IsPlayerFiringInVehicle` (`0x14089F280`) returned `0` even while the player held Fire.
  - Disassembly of `GetVehFireControl` (`0x14089F1C0`, table at `0x14619597C`) showed cars (`vtype=0`)
    read control `0x128` (`INPUT_VEH_ATTACK`) whereas motorcycles (`vtype=7`) read control `0xA3`.
  - Added a player-only, in-vehicle-only detour on `IsPlayerFiringInVehicle` (`0x14089F280`, 14-byte
    verified prologue, zero RIP-relative bytes) and bridged the player's live in-vehicle firearm
    aim/fire input into `IsPlayerFiringInVehicle` (20 callers including `CTaskAimGunVehicleDriveBy::WantsToFire`
    `0x14179014B`), `ChooseDriveByState` (`0x144AC7B60`, transitioning `1 -> 2` -> `CTaskVehicleGun`),
    and `UpdatePedVehWeaponFlag` (`0x141A6F630`).

## v0.3.3-beta.10

- **Fixed: Hooked the actual vehicle `CTaskPlayerDriveBy::ChooseDriveByState` (`0x144AC7B60`) & `CanDoDriveBy` (`0x144AC8A50`) instead of the mount-only (`+0x8E8`) task:**
  - `v0.3.3-beta.9` telemetry (`cds=0/0, cuc=0/0, oh=0/45 why=0x1`) immediately revealed that
    `0x1447008C0` / `0x144706CB0` is the **mount (`+0x8E8`)** drive-by task, NOT the vehicle
    (`+0x898`) drive-by task.
  - Traced the vehicle `+0x898` `CTaskVehicleGun` creator (`0x144ACB540`) -> `CTaskPlayerDriveBy::UpdateFSM`
    (`0x145F34810`) -> `State_1_Idle_OnUpdate` (`0x144ACAD60`) -> **`ChooseDriveByState` (`0x144AC7B60`)**
    -> **`CanDoDriveBy` (`0x144AC8A50`)** (which returns `1` -> State `2` `CTaskVehicleGun`, taking
    the right hand off the motorcycle handlebars to aim/fire).
  - Replaced the mount hook with player-only, in-vehicle-only detours on:
    1. `CTaskPlayerDriveBy::ChooseDriveByState` (`0x144AC7B60`, 16-byte verified prologue): forces
       `1 -> 2` (`State_DriveBy` -> `CTaskVehicleGun`) when aiming/firing a firearm in a vehicle.
    2. `CTaskPlayerDriveBy::CanDoDriveBy` (`0x144AC8A50`, 15-byte verified prologue): unblocks
       `0 -> 1` for player firearms in vehicles (bypassing `[wmgr+0x88] != [wmgr+0x90]` / driver gates).

## v0.3.3-beta.9

- **Fixed: `CTaskPlayerDriveBy::ChooseDriveByState` (`0x144706CB0`) & `DriveBy_CanUseClipSet` (`0x141466E70`) keeping motorcycle riders stuck in State 1 (both hands on handlebars):**
  - Live `v0.3.3-beta.8` telemetry on a motorcycle (`vtype=7`, `us=0/0`, `oh=0/45`, `af=0/0`, `th=92`)
    proved that `CTaskVehicleGun` (`0x14179F3F0`) never started on bikes (`th=92` came from the camera
    helper `0x140BA4260`), leaving `CTaskPlayerDriveBy` (`0x1447008C0`) stuck in State 1 (idle / hands
    on handlebars).
  - Traced `CTaskVehicleGun` ctor (`0x141098690`) -> `CTaskPlayerDriveBy::State_1_OnUpdate`
    (`0x144701820`) -> `ChooseDriveByState` (`0x144706CB0`) -> `DriveBy_CanUseClipSet` (`0x141466E70`),
    which both Gate 4 (`0x142E61AA0`) and Gate 5 (`0x144707120`) call before transitioning to State 2
    (`CTaskVehicleGun`).
  - Added two player-only, in-vehicle-only detours (verified prologues, zero RIP-relative bytes):
    1. `DriveBy_CanUseClipSet` (`0x141466E70`, 17-byte prologue): unblocks 2H firearms that pass
       `DriveBy_HasSeatClips`.
    2. `ChooseDriveByState` (`0x144706CB0`, 16-byte prologue): when the local player is in a vehicle
       holding a firearm and actively aiming/firing yet `ChooseDriveByState` returns `-1`, returns `2`
       (`State_DriveBy` -> starts `CTaskVehicleGun` so the right hand comes off the handlebars).
  - Also updated `UpdatePedVehWeaponFlag` (`0x141A6F630`) hook to fall back from `[wmgr + 0x90]` to
    `[wmgr + 0x88]` (matching `0x144707180`) and added `why`, `cuc`, and `cds` diagnostic counters.

## v0.3.3-beta.8

- **Fixed: `IsPedHoldingTwoHandedWeapon` (`0x140C455C0`) flagging 2H firearms inside `TaskPlayerDriveBy` & `TaskAimGunVehicleDriveBy`:**
  - Disassembly of all `cmp word ptr [WeaponAnimInfo + 0x118], 0` 2H-weapon checks revealed
    `IsPedHoldingTwoHandedWeapon` (`0x140C455C0`), which returns `1` whenever `([+0x1C] & ~1) == 2`.
    It is called directly by `TaskPlayerDriveBy` (`0x1417A0360`), `TaskAimGunVehicleDriveBy`
    (`0x1446CDF04`), `0x140BA4355` (returns `0` immediately when 2H), and `0x14473D273`.
  - Added a player-only, in-vehicle-only detour on `0x140C455C0` (18-byte verified prologue,
    zero RIP-relative bytes, tagged `CPed*` masked with `& !0xF`) that overrides `1 -> 0` so all
    drive-by tasks treat 2H firearms identically to 1H pistols while seated/riding.
  - Added raw invocation counters (`us=unblocked/calls`, `oh=forced/calls`, `af=unblocked/raw_ones`,
    `th=two_handed_overridden`) to the one-shot fallback diagnostic line.

## v0.3.3-beta.7

- **Fixed: `RequiresAimBeforeFire` (`0x14089EB10`) suppressing both `IsPlayerAimingInVehicle` (`0x14089E730`) and `IsPlayerFiringInVehicle` (`0x14089F280`) for 2H firearms on motorcycles (`vtype=7`):**
  - Live `v0.3.3-beta.6` telemetry from a motorcycle (`vtype=7`, `c71=0x20`, `mode=1`,
    `seat724=0xf5e3e048`, `db_e4=0x74d02303`, `seat_override=false`, `brw=452`, `cu=10`,
    `m1=1`, `m2=8`) revealed `oh=0` and `p54f=0x0` even while holding fire — proving that
    both `IsPlayerAimingInVehicle` (`0x14089E730`, 45 callers) and `IsPlayerFiringInVehicle`
    (`0x14089F280`, 20 callers) were returning `0` on bikes.
  - Disassembly of `0x14089E920`, `0x14089F280`, and `0x14089EB10` showed that `0x14089EB10`
    checks `[CWeaponInfo + 0x351] & 0x20` and `[CWeaponInfo + 0x362] & 0x20` (`0x14089EB33..0x14089EB45`)
    and returns `1` for 2H firearms before checking the player's drive-by control mode
    (`0x1404E2710`). On bikes (`0x14089EFC0 == 1`), that immediately forces both
    `IsPlayerAimingInVehicle` and `IsPlayerFiringInVehicle` to return `0`, keeping both hands
    on the handlebars and preventing native drive-by shots.
  - Added a player-only, in-vehicle-only detour on `0x14089EB10` (16-byte verified prologue,
    zero RIP-relative bytes, zero `CWeaponInfo` mutation) that overrides `1 -> 0` for 2H firearms
    carrying `+0x351 & 0x20` or `+0x362 & 0x20`, restoring native aim/fire input on bikes.

## v0.3.3-beta.6

- **Fixed: missing twin MoVE builder (`0x143606AC0`) & 2H vehicle-weapon hand-flag (`0x141A6F630`) blocking bike drive-by animations:**
  - Disassembly of all 12 callers of `WeaponAnim_LookupSet` (`0x1409C9560`) and all `CWeaponInfo + 0x351`
    hand-pose checks revealed two unhooked RAGE9 gates that still treated rifles/shotguns as 2H on bikes:
    1. **`DriveByMoveBuilder2` (`0x143606AC0`)** — the exact twin of `DriveByMoveBuilder` (`0x143608CA0`,
       which fixed cars in `beta.2`), called from 3 clipset/MoVE resolution sites (`0x1436069E5`,
       `0x14360835D`, `0x143608E66`). It checks the same `CWeaponInfo` bits (`+0x351 & 0x80`,
       `+0x348 & 0x10`, `+0x34C & 0x20`) at `0x143606B8E..0x143606BB5` and leaves `*outHasGunAnim = 0`
       for 2H weapons, preventing its callers (`0x143608387`, `0x143608E73`) from clearing the extra
       query tag `[outQuery + 0x10]` to match 1H pistols.
    2. **`UpdatePedVehWeaponFlag` (`0x141A6F630`)** — called every tick by `TaskPlayerInVehicle`
       (`0x141A6F5F1`), `TaskAimGunVehicleDriveBy` (`0x1446C0EAB`, `0x1446C101B`), and
       `TaskInVehicleSeat` (`0x14158E450`, `0x14158EF86`). For 1H weapons, it sets
       `PedComponent71 + 0x54F |= 1` when aiming/firing; for 2H weapons, it aborts early at
       `0x141A6F7B6` (`cmp eax, 2`) without setting the flag.
  - Added player-only, in-vehicle-only detours on both `0x143606AC0` and `0x141A6F630` (17-byte
    verified prologues, zero RIP-relative bytes, zero `CWeaponInfo` mutation; cars, NPCs, and
    on-foot behavior stay 100% untouched).
  - Expanded one-shot fallback diagnostic logging with `vtype` (`CVehicle::m_vehicleType` `+0xFA`),
    `p54f`, and all hook counters for immediate root-cause visibility if any bike edge case remains.

## v0.3.3-beta.5

- **Fixed: motorcycles / bikes with `CSeatInfo + 0x28 == NULL` skipping `table_driveby_hook` (`0x1451E0E80`):**
  - Disassembly of all 4 direct `call 0x1451E0E80` sites (`0x1417A08ED`, `0x14360A691`,
    `0x14360A991`, `0x1446CF034`) revealed that every single one guarded the call with
    `mov rcx, [rax + 0x28]; test rcx, rcx; je abort` (`0x1417A08E8`, `0x14360A688`, `0x14360A988`,
    `0x1446CF02B`). On motorcycles where `CSeatInfo + 0x28` (`seatInfo->driveByLayoutTable`) is
    `NULL`, all 4 sites jumped straight to `abort` without ever reaching `table_driveby_hook`,
    so the drive-by MoVE clipset was never streamed or loaded and both hands stayed glued to the
    handlebars.
  - Added byte-verified NOP patching of those 4 `je` guards (only after all 4 `call 0x1451E0E80`
    sites are redirected to `table_driveby_hook`) and guarded `table_driveby_hook` against
    `layout_table == 0` so NPCs/non-player vehicles return `0` (taking the identical `test rax, rax;
    je abort` path right after the call) while the player's bike receives the verified
    `DriveBySeatEntry*` and streams/plays the drive-by animation.
  - Added compact one-shot per-vehicle bike/seat diagnostic logging (`comp71_flags`, `mode_544`,
    `seat_724`, `db_e4`, `tbl_borrowed`, `seat_override`) for instant telemetry if any further
    bike edge case remains.

## v0.3.3-beta.4

- **Fixed: motorcycles / bikes keeping both hands glued to the handlebars (bypassed `GetSeatDriveByEntry`):**
  - Disassembly of `0x1451E0E80` (`CVehicleDriveByLayout::LookupSeatEntry`) revealed 4 direct
    call sites that bypassed our `GetSeatDriveByEntry` (`0x1451E0D00`) hook completely:
    - `0x1446CF034`: `TaskPlayerDriveBy` drive-by clipset streamer (`0x1446CEEF0` -> `0x143677C10`)
    - `0x14360A691` & `0x14360A991`: MoVE drive-by animation clipset loaders
    - `0x1417A08ED`: pre-drive-by seat capability check (right above `CanStartDriveBy`)
  - On cars, those 4 direct callers succeeded natively via the car's own layout table; on bikes
    whose layout table returned `NULL` or a driver-disabled entry, all 4 callers aborted before
    streaming or starting the drive-by MoVE clipset, leaving both hands locked on the handlebars.
  - Redirected all 4 direct `call 0x1451E0E80` sites via `viper_rt::hooks::redirect_with_tail_jumps`
    to an O(1) player-vehicle-scoped hook (`table_driveby_hook`, keyed on `PLAYER_VEH`) that lends
    the verified `DriveBySeatEntry*` whenever the player's bike/seat entry is missing, driver-disabled,
    or borrowed. Cars, NPCs, and on-foot behavior remain 100% untouched.

## v0.3.3-beta.3

- **Fixed: native aiming & shooting animations on motorcycles / bikes (cars already working in `beta.2`):**
  - Expanded `seat_driveby_hook` (`0x1451E0D00`) from only `0x579F_FAC8` to all three RAGE9
    vehicle drive-by layout hashes verified in `IsVehicleDriveByLayout` (`0x1452DD750`):
    `0x579F_FAC8` (standard), `0x9B59_E553` (mode 2), and `0x77F4_B616` (mode 3).
  - Fixed `is_valid_driver_driveby_info` to accept either primary (`+0x10`) OR alternate (`+0x14`)
    MoVE clipset hashes (matching `GetDriveByClipSet` `0x140323F60`), preventing bikes/open seats
    using `+0x14` from being misclassified as invalid and overwritten with a car entry.
  - Fixed `scan_metadata_driveby_entries` stopping at `visited >= 64` (which previously only
    scanned car layouts and exited before ever reaching motorcycle/bike `CVehicleDriveByInfo`
    entries in `CVehicleMetadataMgr`): raised the one-shot scan cap to 1024 entries and also
    included `table + 0x30` (`0x9B59_E553`) and `table + 0x38` (`0x77F4_B616`) slots.
  - Keyed the 8-slot lock-free layout cache by `(seat_layout_hash, layout_hash)` and prevented
    `seat_driveby_hook` from prematurely lending a car entry to a bike before its one-shot
    verified bike scan completes.

## v0.3.3-beta.2

- **Full 1-handed drive-by animation pipeline for 2H weapons & bikes (disassembly-verified):**
  - Added a detour on `BuildWeaponAnimQuery` (`0x142C7A710`, 16-byte prologue): previously,
    `0x142C7A799` read `weaponAnimInfo + 0x20` directly and wrote the raw rifle/shotgun key into
    `[out + 0x14]` while `[out + 0x0C]` held the borrowed pistol anim set. Now, whenever
    `lookup_hook` lends `PISTOL_ANIM_KEY` (`0xDF1F5308`) for the local player in a vehicle,
    `[out + 0x14]` is also rewritten to `PISTOL_ANIM_KEY` so the 1H pistol aim/fire/recoil clips
    resolve consistently.
  - Added a detour on `DriveByMoveBuilder` (`0x143608CA0`, 16-byte prologue): whenever
    `lookup_hook` lends `PISTOL_ANIM_KEY` during MoVE clipset construction, forces
    `*out_has_gun_anim = 1` if 2H `CWeaponInfo` bits (`+0x348/+0x34C/+0x351`) suppressed it,
    without mutating shared `CWeaponInfo` structs.
  - Added detours on `InVehicle_CanUseWeapon` (`0x141466850`, 19-byte prologue, bypassing 2H flags
    `0x71`/`0x55` for firearms that pass `DriveBy_HasSeatClips`) and `CanStartDriveBy`
    (`0x1417A0950`, 16-byte prologue, unblocking bike/seat flag `0x2B` when `Ped_HasUsableDriveByGun`
    holds) so `TaskPlayerInVehicle` enters native `TaskPlayerDriveBy` (191) ->
    `TaskAimGunVehicleDriveBy` (18) instead of dropping to un-animated fallback bullets.
  - All hot paths remain O(1) zero-syscall; NPCs and on-foot animations remain 100% untouched.

## v0.3.3-beta.1

- **Native aiming, leaning, firing, recoil & muzzle-flash animations for all weapons in cars & bikes:**
  - Added a detour on `Ped_HasUsableDriveByGun` (`0x14158F000`, verified 20-byte prologue) that
    bypasses ONLY `CWeaponInfo::HasFlag(0xD7)` (`CanBeUsedInDriveby`, `0x14158F180`) for the local
    player in a vehicle without mutating shared `CWeaponInfo` structs, while preserving every
    subsequent `DriveBy_HasSeatClips` and ped-state check. This lets `TaskPlayerInVehicle`
    (`0x141a700d8`) transition natively into State 9 (`TaskPlayerDriveBy` -> `TaskAimGunVehicleDriveBy`)
    for rifles, shotguns, snipers, machine guns, and heavy weapons instead of falling through to
    un-animated fallback bullets.
  - Added a detour on `SeatWeaponAllowlist` (`sub_14385A970`, verified 19-byte prologue) for the
    local player in a vehicle so each vehicle's own `CVehicleDriveByInfo` and MoVE clipset
    (`veh@driveby@bike@...` on bikes, `veh@driveby@std@...` on cars) can pass straight through to
    the clip database (`0xCDF20891`).
  - Replaced the single global `CACHED_DRIVEBY_ENTRY` with a per-seat-layout-hash (`PedComponent71 + 0x724`)
    verified cache so cars and bikes never poison each other's drive-by layout cache (fixing the bug
    where entering a car first prevented bikes from finding a verified bike drive-by entry).
  - All hot paths remain O(1) with zero `VirtualQueryEx` syscalls and zero FPS impact; NPCs and
    on-foot animations remain completely untouched.

## v0.3.2

- **Promoted `v0.3.2-beta.1` through `v0.3.2-beta.5` to Stable:**
  - Full drive-by support on motorcycles/bikes with any firearm (pistols, SMGs, shotguns, rifles,
    snipers, machine guns), including paired `DriveBy_HasSeatClips` and `GetSeatDriveByEntry`
    detours, cold-start `CVehicleMetadataMgr` bootstrapping, and seamless full-auto/buckshot
    fallback firing on bike seats without native drive-by clipsets.
  - Eliminated per-call `VirtualQueryEx` syscalls from `seat_driveby_hook` for an O(1) zero-syscall
    hot path with no FPS impact, cached held-weapon firearm/group checks, and reduced idle XInput
    polling while driving normally.

## v0.3.2-beta.5

- **Fixed: massive FPS drop introduced in `v0.3.2-beta.3`/`beta.4`.**
  - Eliminated per-call `VirtualQueryEx` (`sys::query`) kernel syscalls from the hot
    `GetSeatDriveByEntry` (`0x1451E0D00`) detour (`seat_driveby_hook`), which previously ran
    two `VirtualQueryEx` calls on every single ped/vehicle query across all world peds and worker
    threads (causing severe Windows VAD lock contention even on foot or in normal cars).
  - Made `seat_driveby_hook` an O(1) zero-syscall fast path: non-standard layout hashes and
    non-player peds exit immediately, and `real` entries returned by RAGE9 are validated via
    zero-syscall canonical pointer checks.
  - Guarded cold-start `CVehicleMetadataMgr` bootstrapping (`BOOTSTRAP_SCAN_DONE`) and
    per-vehicle `DriveBy_HasSeatClips` forced-borrow retries (`BORROW_RETRY_TRIED`) so neither
    can ever repeat on hot paths.
  - Cached the held weapon's firearm/group lookup in `State` (O(1) per tick) and reduced idle
    `XInputGetState` polling from 100Hz to 20Hz while driving normally.

## v0.3.2-beta.4

- **Fixed: missing aiming & shooting animations on bikes/motorcycles.**
  - Fixed a critical hex constant typo in `seat_driveby_hook` (`LAYOUT_HASH_STANDARD_SEAT` was
    `0x57A0_02C8` instead of the real RAGE9 hash `0x579F_FAC8` = `1470102216` used by
    `GetSeatDriveByEntry`, `GetSeatDriveByLayoutHash`, and `TaskPlayerDriveBy`), which had
    prevented `seat_driveby_hook` from ever matching or lending a verified drive-by layout on bikes
    in `v0.3.2-beta.3`.
  - Added cold-start `CVehicleMetadataMgr` bootstrapping (`0x1451E0DB0` signature-verified) with live
    `DriveBy_HasSeatClips` verification so bikes get native aiming, shooting, recoil, and muzzle
    flash animations immediately even if the player spawns onto a bike without ever entering a car
    first.
  - Tightened `CVehicleDriveByInfo` validation to also require a non-zero primary MoVE clipset hash
    (`+0x10`) and clear both `TaskPlayerDriveBy` abort flags (`+0x18 & 0x0400_0008 != 0x08` and
    `+0x1A & 0x40 == 0`).

## v0.3.2-beta.3

- **Native bike drive-by aiming & shooting animations + true full-auto/buckshot feel:**
  - Added a detour on `GetSeatDriveByEntry` (`sub_1451E0D00`, inner helper behind
    `GetSeatDriveByInfo` `0x1451E0CE0` and `GetSeatDriveByLayoutHash` `0x1450E18B0`) that caches a
    verified, driver-enabled, clip-bearing `CVehicleDriveByInfo` entry from static
    `vehiclelayouts.meta` memory and lends it to the seated/mounted player when a bike seat has no
    drive-by info, disables driver drive-by, or fails `DriveBy_HasSeatClips`. This feeds the game's
    own `TaskPlayerDriveBy` (191) and MoVE clipset resolver (`sub_143605AC0`) so bikes get real
    aiming/shooting animations and native full-auto firing.
  - Fixed a bug in fallback firing where weapon group names (`"Submachine Guns"`, `"Shotguns"`,
    `"Assault Rifles"`, etc.) did not match VIper's actual catalog group strings (`"SMG"`,
    `"Machine gun"`, `"Rifle"`, `"Shotgun"`, `"Pistol"`, `"Revolver"`, `"Sniper"`, `"Heavy"`),
    which had caused SMGs, machine guns, rifles and shotguns to all fall through to the 200ms
    single-bullet default (making every gun feel like a slow pistol).
  - Tuned fallback firing for any bike/seat that still falls back: true full-auto cadence for SMGs
    (75ms / ~800 RPM), machine guns (90ms), and rifles (105ms), 7-pellet conical buckshot spread
    for shotguns (480ms, 1 shell consumed per blast), 100Hz tick loop (10ms), and snappy 40ms
    override grace window (while keeping zero double-shots with native drive-by).

## v0.3.2-beta.2

- **Fixed: shooting ANY weapon (pistols, SMGs/uzis, sawed-off shotguns, rifles, snipers) from
  motorcycles and bikes.** In `v0.3.2-beta.1`, overriding `DriveBy_HasSeatClips` allowed equipping
  firearms on bikes, but on bike seats without native drive-by clipsets in the clip database
  (`0xCDF20891`), `Ped_HasUsableDriveByGun` (`0x14158F000`) and `TaskAimGunVehicleDriveBy` still
  refused to fire — even for pistols and uzis. Now, while keeping the game's own native drive-by
  100% primary on every seat that supports it (cars, etc.), when a seat/bike rejects native
  drive-by clips and native firing does not trigger, holding the drive-by fire button (RB/R1/LMB
  for driver, or passenger attack for passengers; never RT/R2 gas) seamlessly fires the held
  weapon's real bullets (`SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY`, ignoring your bike)
  using real ammo and weapon-appropriate fire rate and damage, with zero double-shots.

## v0.3.2-beta.1

- **Fixed: shooting any weapon (including sawed-off shotguns, rifles and pistols) from motorcycles
  and bikes.** Previously, lending the pistol's animation key in `WeaponAnim_LookupSet` was not
  enough on bikes and seats where `DriveBy_HasSeatClips` still rejected firearms via the seat's
  driver-disable flag, seat weapon-set allowlist, or bike clip table. Added a paired detour on
  `DriveBy_HasSeatClips` (local player in a vehicle/mount only, firearms only) and expanded the
  in-vehicle check to cover both seated (`0x20`) and mounted (`0x800`) vehicle flags matching
  `sub_144E589B0`.

## v0.3.1

- **Fixed: getting into a car empty-handed or after holding a tool (flashlight, binoculars, melee)
  no longer locks out rifles, shotguns and snipers.** Previously the drive-by animation hook turned
  itself off when your hands were empty or after holding a non-firearm, so pressing the drive-by
  button or cycling weapons in a car could fall back to the empty-handed middle finger. Now
  non-firearms never overwrite your remembered drive-by gun, the hook stays armed whenever your
  hands are empty so the game's in-vehicle weapon wheel and weapon-cycle button work with every
  firearm, and pressing aim/fire empty-handed falls back to your owned firearm.
- Selecting a rifle/shotgun/sniper from the mod menu while already seated in a car now arms the
  animation hook before drawing it so it appears in hand immediately.

## v0.3.0

- **Fixed: the gun now shows in Jason's hand, and no more middle finger.** The game only lets you
  hold a gun in a car if it has drive-by animations for it (pistols do, an assault rifle doesn't).
  For any other gun it put the weapon away when you got in, so the drive-by button only played the
  empty-handed gesture (the middle finger), and the mod fired invisible extra bullets from the
  window; its 3D gun out of the window never appeared. Now the mod lends the pistol's drive-by
  animation to every gun, for you only and only in a vehicle: the gun stays in your hand, and the
  game's own drive-by aims and fires it, with its own ammo and damage. NPCs and on-foot animations
  are unchanged.
- Aim or shoot from a car with empty hands to draw your drive-by weapon (the one picked in the
  menu, else the gun you got in with). Getting in with a gun out keeps it out.
- Removed what the game now does itself: the mod's own bullets, the window gun prop, and the
  Fire Button, Fire Rate, Bullet Damage, Infinite Ammo and Show Gun Out Window settings. Shoot
  with the game's drive-by button (as the driver: R1 / RB aims and fires, L1 / LB only aims).
- The reticle and its settings stay.

## v0.2.9

- **Fixed: double presses in mod menus.** With several mods installed, one tap of an arrow key,
  Enter, the D-pad or A / Cross could count twice (moving two rows, or selecting and then closing
  the menu). Built on VIper 08494111, which stops the controller copy that older mods needed from
  being read a second time; one updated mod with a menu fixes it for every mod menu.

## v0.2.8

- **New controller chord: View + D-pad down** (hold it, 600 ms) opens the mod menus, instead of L3 + R3, which also is the game's focus mode. Change it with `pad_menu_chord` under `[viper]` in this mod's settings (for example `"L3+R3"` for the old one), and `pad_menu_hold_ms` for the hold time. Every mod uses the same chord. Arrow keys and controller buttons count once in menus. New: `game_language` under `[viper]` runs the game in any of its 13 languages, Japanese included (VIper 3b3fe10f).

## v0.2.7

- **Controller menus work alongside every other mod**: **L3 + R3** opens the newest mod's "VIper Mods" picker even when older mods are installed, and while any mod menu is open the game gets no controller or menu-key input at all (B no longer punches, D-pad up no longer opens the phone) until you let go of the buttons. Native DualSense under every runtime, LARP included (VIper 707533a1).

## v0.2.6

- **Controller menus**: this mod's menu now works with a controller, a native DualSense included. Press **L3 + R3** to open it (with several mods, pick it in the "VIper Mods" list); the D-pad or left stick moves, A / Cross selects, B / Circle goes back, LB / RB change pages, and L3 + R3 closes it. `[viper] pad_menu = false` in its settings turns this off (VIper aa18256e).

## v0.2.5

- **Fix: R2 (the accelerator) no longer fires the gun when the fire button is R1.** In a car the
  game reports R2 / RT as two actions at once: accelerate and a second "passenger attack" action.
  The R1 check counted that second action as R1, so pressing the gas shot the gun. Now that
  action only counts while the gas is not pressed, and the same goes for L1 against L2 (brake).
  R1 while holding R2 still shoots, and holding R1 still fires automatic weapons.
- The log (`mods/viper-driveby-any-weapon.log`) now has a line each time the buttons the fire
  check reads change: which game actions were seen and whether that fires.
- Built on VIper 8711262f.
## v0.2.4

- **Fix: no more crash when the menu opens.** The previous release was built on a VIper menu change (text that shrinks to fit) that made the game crash with a "device removed" error whenever this mod's menu opened. The menu is back to the VIper 0.2.24 one; your keys and settings are kept (VIper 8711262f).

## v0.2.3

- Built on VIper framework 9d713180: menu text that is too long now shrinks, then ends in "…".
- Shorter page titles so they fit: "Drive-By Any Weapon" and "Reticle Calibration" (the selected
  weapon and the reticle offsets are still shown on their rows).

## v0.2.2

- Repository created from the VIper monorepo (`mods/examples/driveby-any-weapon`). Same behaviour as the
  store's v0.2.2.
