//! Drive-By Any Weapon (`viper_driveby_any_weapon`): the game's own drive-by with any weapon.
//!
//! The game lets a seated player hold and fire only weapons its seat has drive-by animations for
//! (pistols and the like). With anything else (an assault rifle) the weapon is put away when you
//! get in, and the drive-by button only plays the empty-handed gesture (the middle finger).
//!
//! This mod makes the game's own drive-by work with every weapon (see `hook`): for the player in
//! a vehicle, a weapon without drive-by animations borrows the pistol's. The weapon stays in your
//! hand, the game's drive-by task aims and fires it, and every shot is the weapon's own (its
//! ammo, its damage). Nothing is spawned or faked.
//!
//! In a vehicle, pressing the drive-by aim or fire button with empty hands draws your drive-by
//! weapon (the one picked in the menu, else the last gun you held), through the game's own draw.
//! An optional Scaleform reticle (size, style, color, X/Y calibration) marks the screen centre.

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

mod hook;
mod probe;

use viper::controls::{self, Control};
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::query::Hits;
use viper::weapons::{HANDS, UNARMED};
use viper::{DeathState, Flow, Game, Mod, Movie, MovieArg, Ped, Result, Vec3, Vehicle, Weapon, WeaponModel};
use viper_rt::command::{self as raw, Args, Handle};
use viper_rt::link::game_addr;
use viper_rt::math;
use viper_rt::sys;
use viper_rt::ui;
use viper_rt::win32;

#[cfg(not(test))]
viper::register!(register);

const MOD_VERSION: &str = env!("CARGO_PKG_VERSION");

static RETICLE_GFX: &[u8] = include_bytes!("../movie/reticle.gfx");

/// The game's drive-by buttons. Driver: RB = `VEH_ATTACK`, LB = `VEH_AIM`. Passenger seats use the
/// passenger actions, which for the driver are also the pedals (RT / LT), so they only count away
/// from the wheel.
const CTRL_VEH_ATTACK: Control = Control::named("INPUT_VEH_ATTACK");
const CTRL_VEH_AIM: Control = Control::named("INPUT_VEH_AIM");
const CTRL_VEH_PASSENGER_ATTACK: Control = Control::named("INPUT_VEH_PASSENGER_ATTACK");
const CTRL_VEH_PASSENGER_AIM: Control = Control::named("INPUT_VEH_PASSENGER_AIM");
const CTRL_VEH_GUN_TRIGGER: Control = Control::named("INPUT_VEH_GUN_TRIGGER");
const CTRL_VEH_SELECT_NEXT_WEAPON: Control = Control::named("INPUT_VEH_SELECT_NEXT_WEAPON");
const CTRL_VEH_SELECT_PREV_WEAPON: Control = Control::named("INPUT_VEH_SELECT_PREV_WEAPON");
const CTRL_SELECT_WEAPON: Control = Control::named("INPUT_SELECT_WEAPON");
const VK_LBUTTON: i32 = 0x01;

// Verified GTA VI 1.0.2.1 native hashes for fallback firing on seats/bikes with no native drive-by clips.
const HASH_SHOOT_IGNORE_ENTITY: u64 = 0xF485_D074_1C58_8BD1;
const HASH_SHOOT_BASIC: u64 = 0x389F_90D3_7989_AB34;

/// Short release hold-over so momentary action dropouts don't turn a held trigger into single-shot.
const FIRE_RELEASE_HOLD_MS: u64 = 90;
/// Never fire a fallback bullet within this window after native drive-by fired (prevents double-shots).
const NATIVE_SUPPRESS_MS: u64 = 350;
/// Grace window on a seat/bike where `DriveBy_HasSeatClips` had to be overridden (`0 -> 1`).
const OVERRIDE_GRACE_MS: u64 = 40;
/// Longer grace window on seats where `DriveBy_HasSeatClips` passed yet native drive-by still won't fire.
const FALLBACK_GRACE_MS: u64 = 450;
/// Shotgun buckshot pellet count in fallback firing (1 ammo consumed per trigger pull).
const SHOTGUN_PELLETS: u32 = 7;
/// Conical spread tangent (~3.2 degrees) for shotgun buckshot pellets in fallback firing.
const SHOTGUN_SPREAD_TAN: f32 = 0.055;

struct ShootNatives {
    resolved: bool,
    shoot_ignore: Option<usize>,
    shoot_basic: Option<usize>,
}

impl ShootNatives {
    const fn new() -> Self {
        Self {
            resolved: false,
            shoot_ignore: None,
            shoot_basic: None,
        }
    }

    fn ensure(&mut self) {
        if self.resolved {
            return;
        }
        self.resolved = true;
        // SAFETY: runs inside VIper's game hook on a verified patched image.
        let idx = unsafe { raw::index_running_game() };
        let find = |h: u64| {
            idx.binary_search_by_key(&h, |e| e.0)
                .ok()
                .map(|i| game_addr(idx[i].1))
        };
        self.shoot_ignore = find(HASH_SHOOT_IGNORE_ENTITY);
        self.shoot_basic = find(HASH_SHOOT_BASIC);
    }

    fn shoot_bullet(
        &mut self,
        from: Vec3,
        to: Vec3,
        damage: i32,
        weapon_hash: u32,
        owner: Handle,
        ignore_veh: Handle,
    ) -> bool {
        self.ensure();
        if let Some(handler) = self.shoot_ignore {
            let mut a = Args::new();
            // MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY (16 slots, 0 ret)
            a.vec3(from)
                .vec3(to)
                .i32(damage)
                .bool(true)
                .u32(weapon_hash)
                .handle(owner)
                .bool(true)
                .f32(-1.0)
                .bool(false)
                .handle(ignore_veh)
                .handle(Handle::NONE);
            // SAFETY: handler resolved by hash; 16-slot layout matches GTA VI 1.0.2.1 natives.
            unsafe { raw::invoke(handler, &a, 0) };
            return true;
        }
        if let Some(handler) = self.shoot_basic {
            let mut a = Args::new();
            // MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS (12 slots, 0 ret)
            a.vec3(from)
                .vec3(to)
                .i32(damage)
                .bool(true)
                .u32(weapon_hash)
                .handle(owner)
                .bool(true)
                .f32(-1.0)
                .bool(false);
            // SAFETY: handler resolved by hash; 12-slot layout matches GTA VI 1.0.2.1 natives.
            unsafe { raw::invoke(handler, &a, 0) };
            return true;
        }
        false
    }
}

/// How long after getting in (or pressing the drive-by button) the mod keeps asking the game to
/// draw the drive-by weapon: the draw is refused while the enter animation plays.
const DRAW_WINDOW_MS: u64 = 4000;
const DRAW_RETRY_MS: u64 = 400;
const HOLSTER_RETRY_MS: u64 = 200;

const PAGE_MAIN: u32 = 0;
const PAGE_OWNED_GROUPS: u32 = 1;
const PAGE_OWNED_WEAPONS: u32 = 2;
const PAGE_ALL_GROUPS: u32 = 3;
const PAGE_ALL_WEAPONS: u32 = 4;
const PAGE_RETICLE_CAL: u32 = 5;

const ROW_ENABLE: usize = 0;
const ROW_REQUIRE_EQUIP: usize = 1;
const ROW_NEXT: usize = 2;
const ROW_PREV: usize = 3;
const ROW_OWNED: usize = 4;
const ROW_ALL: usize = 5;
const ROW_SHOW_RETICLE: usize = 6;
const ROW_RETICLE_SIZE: usize = 7;
const ROW_RETICLE_STYLE: usize = 8;
const ROW_RETICLE_COLOR: usize = 9;
const ROW_RETICLE_CAL: usize = 10;

const CAL_ROW_X_DEC: usize = 0;
const CAL_ROW_X_INC: usize = 1;
const CAL_ROW_Y_DEC: usize = 2;
const CAL_ROW_Y_INC: usize = 3;
const CAL_ROW_RESET: usize = 4;

const RETICLE_OFFSET_MIN: i32 = -200;
const RETICLE_OFFSET_MAX: i32 = 200;
const RETICLE_OFFSET_STEP: i32 = 10;

const RETICLE_SIZE_LABELS: &[&str] = &[
    "Small (16px)",
    "Medium (24px)",
    "Large (36px)",
    "XL (50px)",
    "XXL (68px)",
];
const RETICLE_RADII: &[f64] = &[16.0, 24.0, 36.0, 50.0, 68.0];

const RETICLE_STYLE_LABELS: &[&str] = &[
    "Circle + Dot",
    "Circle + Crosshair",
    "Bracket + Dot",
];

const RETICLE_COLOR_LABELS: &[&str] = &["White", "Cyan", "Red", "Green", "Yellow"];
const RETICLE_COLORS: &[i32] = &[0xFFFFFF, 0x00E5FF, 0xFF3B3B, 0x39FF14, 0xFFE600];

struct State {
    enabled: bool,
    /// When `true`, entering a vehicle starts holstered/unarmed and pressing RB/LB will NOT
    /// auto-draw or fire a weapon until the player explicitly equips one in the vehicle
    /// (via weapon cycle X/Square/Tab/scroll, weapon wheel, or the mod menu).
    require_equip_before_fire: bool,
    /// Whether the player has explicitly equipped a weapon during the current vehicle session.
    veh_weapon_equipped: bool,
    /// Waiting for an initial `select_weapon(UNARMED)` on vehicle entry to finish holstering a
    /// weapon carried in from on foot.
    veh_holster_pending: bool,
    veh_holster_until_ms: u64,
    last_holster_try_ms: u64,
    show_reticle: bool,
    reticle_size_idx: usize,
    reticle_style_idx: usize,
    reticle_color_idx: usize,
    reticle_offset_x: i32,
    reticle_offset_y: i32,
    last_ui_size: (f32, f32),
    reticle_dirty: bool,
    reticle_movie: Option<Movie>,
    selected_weapon: Option<Weapon>,
    /// The last real weapon seen in the player's hand (on foot or seated).
    last_held_weapon: Option<Weapon>,
    /// What the player held on foot at the last tick before getting in (`None` = empty hands).
    held_on_foot: Option<Weapon>,
    last_native_fired_ms: u32,
    last_native_seen_at_ms: u64,
    was_in_vehicle: bool,
    last_veh_addr: usize,
    entered_veh_ms: u64,
    /// Until when (ms) the drive-by weapon is drawn when the hand is empty, and the last try.
    draw_until_ms: u64,
    last_draw_try_ms: u64,
    /// Fallback firing state for bikes/seats where the game has no native drive-by clipset.
    fire_latched: bool,
    fire_last_down_ms: u64,
    fire_hold_start_ms: u64,
    last_pad_poll_ms: u64,
    last_fallback_shot_ms: u64,
    fallback_shot_seq: u32,
    logged_fallback_shot: bool,
    shoot_natives: ShootNatives,
    /// O(1) cache for the currently held weapon's `(weapon, is_firearm, catalog_idx)`.
    cached_weapon_info: Option<(Weapon, bool, Option<usize>)>,
    /// Borrowed-animation count already logged.
    logged_borrowed: u32,
    /// Seat-clip override count already logged (e.g. motorcycles/bikes).
    logged_seat_overrides: u32,
    /// Borrowed seat drive-by info count already logged (enables native bike animations).
    logged_driveby_borrowed: u32,
    /// Seat weapon-allowlist overrides already logged.
    logged_allowlist_overrides: u32,
    /// `Ped_HasUsableDriveByGun` unblocks (non-0xD7 firearms) already logged.
    logged_usable_gun_unblocked: u32,
    /// `BuildWeaponAnimQuery` `[out+0x14]` pistol-key syncs already logged.
    logged_query_keys_synced: u32,
    /// `InVehicle_CanUseWeapon` 2H firearm unblocks already logged.
    logged_can_use_unblocked: u32,
    /// `CanStartDriveBy` seat/bike unblocks already logged.
    logged_can_start_unblocked: u32,
    /// `DriveByMoveBuilder` `*out_has_gun_anim = 1` overrides already logged.
    logged_move_gun_anim_forced: u32,
    /// `DriveByMoveBuilder2` (`0x143606AC0`) `*out_has_gun_anim = 1` overrides already logged.
    logged_move2_gun_anim_forced: u32,
    /// `UpdatePedVehWeaponFlag` (`0x141A6F630`) `PedComponent71 + 0x54F |= 1` restorations logged.
    logged_onehand_flag_forced: u32,
    /// `RequiresAimBeforeFire` (`0x14089EB10`) 2H firearm unblocks logged.
    logged_aim_fire_unblocked: u32,
    /// `IsPedHoldingTwoHandedWeapon` (`0x140C455C0`) 2H->1H overrides logged.
    logged_two_handed_overridden: u32,
    /// `DriveBy_CanUseClipSet` (`0x141466E70`) unblocks logged.
    logged_can_use_clipset_unblocked: u32,
    /// `CTaskPlayerDriveBy::ChooseDriveByState` (`0x144AC7B60`) `1 -> 2` transitions logged.
    logged_choose_state_forced: u32,
    /// `CTaskPlayerDriveBy::CanDoDriveBy` (`0x144AC8A50`) `0 -> 1` unblocks logged.
    logged_can_do_driveby_unblocked: u32,
    /// `IsPlayerFiringInVehicle` (`0x14089F280`) motorcycle fire-input bridges logged.
    logged_firing_bridged: u32,
    /// `IsPlayerAimingInVehicle` (`0x14089E730`) motorcycle aim-input bridges logged.
    logged_aiming_bridged: u32,
    /// `CanFireInner` (`0x1446CF9F0`) `0x1C5`/`0x1E0` -> `1` unblocks logged.
    logged_can_fire_unblocked: u32,
    /// `GetFireTriggerAxis` (`0x14089ED30`) full-auto trigger bridges (`0.0 -> 1.0`) logged.
    logged_trigger_axis_bridged: u32,
    /// Direct `sub_1451E0E80` clipset-streamer borrows already logged.
    logged_table_driveby_borrowed: u32,
    menu_open: bool,
    catalog: Vec<WeaponModel>,
    open_groups: Vec<String>,
    open_weapons: Vec<WeaponModel>,
}

impl State {
    fn new() -> Self {
        Self {
            enabled: true,
            require_equip_before_fire: false,
            veh_weapon_equipped: false,
            veh_holster_pending: false,
            veh_holster_until_ms: 0,
            last_holster_try_ms: 0,
            show_reticle: true,
            reticle_size_idx: 2,  // Large (36px)
            reticle_style_idx: 0, // Circle + Dot
            reticle_color_idx: 0, // White
            reticle_offset_x: 0,
            reticle_offset_y: 0,
            last_ui_size: (0.0, 0.0),
            reticle_dirty: true,
            reticle_movie: None,
            selected_weapon: None,
            last_held_weapon: None,
            held_on_foot: None,
            last_native_fired_ms: 0,
            last_native_seen_at_ms: 0,
            was_in_vehicle: false,
            last_veh_addr: 0,
            entered_veh_ms: 0,
            draw_until_ms: 0,
            last_draw_try_ms: 0,
            fire_latched: false,
            fire_last_down_ms: 0,
            fire_hold_start_ms: 0,
            last_pad_poll_ms: 0,
            last_fallback_shot_ms: 0,
            fallback_shot_seq: 0,
            logged_fallback_shot: false,
            shoot_natives: ShootNatives::new(),
            cached_weapon_info: None,
            logged_borrowed: 0,
            logged_seat_overrides: 0,
            logged_driveby_borrowed: 0,
            logged_allowlist_overrides: 0,
            logged_usable_gun_unblocked: 0,
            logged_query_keys_synced: 0,
            logged_can_use_unblocked: 0,
            logged_can_start_unblocked: 0,
            logged_move_gun_anim_forced: 0,
            logged_move2_gun_anim_forced: 0,
            logged_onehand_flag_forced: 0,
            logged_aim_fire_unblocked: 0,
            logged_two_handed_overridden: 0,
            logged_can_use_clipset_unblocked: 0,
            logged_choose_state_forced: 0,
            logged_can_do_driveby_unblocked: 0,
            logged_firing_bridged: 0,
            logged_aiming_bridged: 0,
            logged_can_fire_unblocked: 0,
            logged_trigger_axis_bridged: 0,
            logged_table_driveby_borrowed: 0,
            menu_open: false,
            catalog: Vec::new(),
            open_groups: Vec::new(),
            open_weapons: Vec::new(),
        }
    }

    fn ensure_catalog(&mut self, g: &Game<'_>) {
        if self.catalog.is_empty() {
            self.catalog = g.weapons();
        }
    }

    fn group_of(w: &WeaponModel) -> &str {
        if w.group.is_empty() {
            "Other"
        } else {
            &w.group
        }
    }

    fn find_model(&self, w: Weapon) -> Option<&WeaponModel> {
        self.catalog.iter().find(|m| m.weapon == w)
    }

    fn label_for(&self, w: Weapon) -> String {
        self.find_model(w)
            .map(|m| m.label())
            .unwrap_or_else(|| format!("{:#010x}", w.hash()))
    }

    fn owned_weapons(&mut self, g: &Game<'_>) -> Vec<WeaponModel> {
        self.ensure_catalog(g);
        let Ok(me) = g.player() else {
            return Vec::new();
        };
        self.catalog
            .iter()
            .filter(|w| me.has_weapon(w.weapon).unwrap_or(false))
            .cloned()
            .collect()
    }

    fn owned_by_group(&mut self, g: &Game<'_>) -> BTreeMap<String, Vec<WeaponModel>> {
        let owned = self.owned_weapons(g);
        let mut map: BTreeMap<String, Vec<WeaponModel>> = BTreeMap::new();
        for w in owned {
            let grp = Self::group_of(&w).to_string();
            map.entry(grp).or_default().push(w);
        }
        map
    }

    fn all_by_group(&mut self, g: &Game<'_>) -> BTreeMap<String, Vec<WeaponModel>> {
        self.ensure_catalog(g);
        let mut map: BTreeMap<String, Vec<WeaponModel>> = BTreeMap::new();
        for w in &self.catalog {
            let grp = Self::group_of(w).to_string();
            map.entry(grp).or_default().push(w.clone());
        }
        map
    }


    fn equip_selected(&mut self, g: &Game<'_>, w: Weapon) {
        self.selected_weapon = Some(w);
        let _ = g.store().set("driveby.weapon_hash", w.hash() as i64);
        if let Ok(me) = g.player() {
            if self.enabled && self.is_firearm(g, &me, w) {
                hook::set_player(me.entity().address(), true);
            }
            if me.has_weapon(w).unwrap_or(false) {
                let _ = me.select_weapon(w);
            }
            if me.vehicle().ok().flatten().is_some() {
                self.veh_holster_pending = false;
                self.veh_holster_until_ms = 0;
                self.veh_weapon_equipped = true;
                self.draw_until_ms = viper_rt::sys::now_ms() + DRAW_WINDOW_MS;
            }
        }
    }

    fn cycle_owned(&mut self, g: &Game<'_>, dir: i32) -> Result<()> {
        let owned = self.owned_weapons(g);
        if owned.is_empty() {
            let _ = g.notify("No owned weapons in inventory");
            return Ok(());
        }
        let cur = self
            .selected_weapon
            .or_else(|| g.player().ok().and_then(|p| p.weapon_in_hand().ok().flatten()));
        let cur_idx = cur
            .and_then(|cw| owned.iter().position(|w| w.weapon == cw))
            .unwrap_or(0);
        let len = owned.len() as isize;
        let next_idx = ((cur_idx as isize + dir as isize).rem_euclid(len)) as usize;
        let next = &owned[next_idx];
        let w = next.weapon;
        let label = next.label();
        self.equip_selected(g, w);
        let _ = g.notify(&format!(
            "Drive-By [{}/{}]: {}",
            next_idx + 1,
            owned.len(),
            label
        ));
        Ok(())
    }

    // --- Reticle overlay management -------------------------------------------------------------

    fn sync_reticle(&mut self, g: &Game<'_>, should_show: bool) {
        if !should_show {
            if let Some(mv) = self.reticle_movie.as_mut() {
                if mv.is_shown() {
                    mv.hide(g);
                }
            }
            return;
        }
        if self.reticle_movie.is_none() {
            match g.load_movie(RETICLE_GFX) {
                Ok(mv) => {
                    self.reticle_movie = Some(mv);
                    self.reticle_dirty = true;
                }
                Err(_) => return,
            }
        }
        let Some(mv) = self.reticle_movie.as_mut() else {
            return;
        };
        if !mv.ready(g) {
            return;
        }
        if !mv.is_shown() {
            if mv.show(g).is_ok() {
                self.reticle_dirty = true;
            }
        }
        // Query the game's actual Scaleform UI resolution (e.g. 1280x720, 1920x1080, 2560x1440,
        // 3840x2160) so the reticle always centers dead-on at any display resolution.
        // SAFETY: called on VIper's home thread inside the game hook.
        let (ui_w, ui_h) = unsafe { ui::ui_size() }.unwrap_or((1920.0, 1080.0));
        if (ui_w - self.last_ui_size.0).abs() > 0.5 || (ui_h - self.last_ui_size.1).abs() > 0.5 {
            self.last_ui_size = (ui_w, ui_h);
            self.reticle_dirty = true;
        }
        if self.reticle_dirty && mv.is_shown() {
            let scale = ((ui_h as f64) / 1080.0).clamp(0.25, 4.0);
            let cx = (ui_w as f64) * 0.5 + (self.reticle_offset_x as f64) * scale;
            let cy = (ui_h as f64) * 0.5 + (self.reticle_offset_y as f64) * scale;
            let radius = RETICLE_RADII[self.reticle_size_idx % RETICLE_RADII.len()];
            let style = (self.reticle_style_idx % RETICLE_STYLE_LABELS.len()) as i32;
            let color = RETICLE_COLORS[self.reticle_color_idx % RETICLE_COLORS.len()];
            if mv
                .call(
                    g,
                    "root.configure",
                    &[
                        MovieArg::Num(cx),
                        MovieArg::Num(cy),
                        MovieArg::Num(scale),
                        MovieArg::Num(radius),
                        MovieArg::Int(style),
                        MovieArg::Int(color),
                    ],
                )
                .is_ok()
            {
                self.reticle_dirty = false;
            }
        }
    }

    fn pulse_reticle(&self, g: &Game<'_>) {
        if let Some(mv) = self.reticle_movie.as_ref() {
            if mv.is_shown() {
                let _ = mv.call(g, "root.pulse", &[]);
            }
        }
    }

    // --- Main tick ------------------------------------------------------------------------------

    fn is_real_weapon(w: Weapon) -> bool {
        w != UNARMED && w != HANDS && w.hash() != 0
    }

    /// A weapon that shoots: it has an ammo type and isn't thrown.
    fn is_firearm(&mut self, g: &Game<'_>, me: &Ped<'_>, w: Weapon) -> bool {
        self.ensure_catalog(g);
        let thrown = self.find_model(w).is_some_and(|m| m.group == "Thrown");
        !thrown && me.ammo_type(w).ok().flatten().is_some()
    }

    /// The menu's pick, if the player owns it and it is a firearm.
    fn selected_owned(&mut self, g: &Game<'_>, me: &Ped<'_>) -> Option<Weapon> {
        let w = self.selected_weapon?;
        (Self::is_real_weapon(w) && me.has_weapon(w).unwrap_or(false) && self.is_firearm(g, me, w))
            .then_some(w)
    }

    /// First firearm the player owns in inventory (fallback when entering a car unarmed or after
    /// holding a non-firearm tool like a flashlight or binoculars).
    fn first_owned_firearm(&mut self, g: &Game<'_>, me: &Ped<'_>) -> Option<Weapon> {
        self.ensure_catalog(g);
        let mut fallback = None;
        for i in 0..self.catalog.len() {
            let w = self.catalog[i].weapon;
            if Self::is_real_weapon(w)
                && me.has_weapon(w).unwrap_or(false)
                && self.is_firearm(g, me, w)
            {
                fallback = Some(w);
                break;
            }
        }
        fallback
    }

    /// The weapon to draw for a drive-by: the menu's pick, else the firearm held when getting in,
    /// else the last firearm held, else the first owned firearm in inventory.
    fn driveby_weapon(&mut self, g: &Game<'_>, me: &Ped<'_>) -> Option<Weapon> {
        let selected = self.selected_owned(g, me);
        let held_foot = self
            .held_on_foot
            .filter(|&w| me.has_weapon(w).unwrap_or(false) && self.is_firearm(g, me, w));
        let last_held = self
            .last_held_weapon
            .filter(|&w| me.has_weapon(w).unwrap_or(false) && self.is_firearm(g, me, w));
        pick_driveby_weapon(selected, held_foot, last_held)
            .or_else(|| self.first_owned_firearm(g, me))
    }

    fn driveby_button_down(g: &Game<'_>, driver: bool) -> bool {
        controls::pressed(g, CTRL_VEH_ATTACK)
            || controls::pressed(g, CTRL_VEH_AIM)
            || (!driver
                && (controls::pressed(g, CTRL_VEH_PASSENGER_ATTACK)
                    || controls::pressed(g, CTRL_VEH_PASSENGER_AIM)))
    }

    fn equip_weapon_button_down(g: &Game<'_>) -> bool {
        controls::pressed(g, CTRL_VEH_SELECT_NEXT_WEAPON)
            || controls::pressed(g, CTRL_VEH_SELECT_PREV_WEAPON)
            || controls::pressed(g, CTRL_SELECT_WEAPON)
    }

    /// Cached O(1) firearm + catalog-index lookup for the weapon currently in the player's hand.
    fn cached_weapon_meta(&mut self, g: &Game<'_>, me: &Ped<'_>, w: Weapon) -> (bool, Option<usize>) {
        if let Some((cw, is_fa, idx)) = self.cached_weapon_info {
            if cw == w {
                return (is_fa, idx);
            }
        }
        self.ensure_catalog(g);
        let idx = self.catalog.iter().position(|m| m.weapon == w);
        let thrown = idx
            .and_then(|i| self.catalog.get(i))
            .is_some_and(|m| m.group == "Thrown");
        let is_fa = !thrown && me.ammo_type(w).ok().flatten().is_some();
        self.cached_weapon_info = Some((w, is_fa, idx));
        (is_fa, idx)
    }

    /// Whether the drive-by fire trigger (never RT/R2 gas pedal) is currently pressed.
    fn fire_button_down(
        &mut self,
        g: &Game<'_>,
        driver: bool,
        now: u64,
        seat_override_active: bool,
    ) -> bool {
        let attack = controls::pressed(g, CTRL_VEH_ATTACK)
            || controls::pressed(g, CTRL_VEH_GUN_TRIGGER)
            || (!driver && controls::pressed(g, CTRL_VEH_PASSENGER_ATTACK));
        if attack {
            return true;
        }
        if win32::focused_window().is_some() && win32::async_key_down(VK_LBUTTON) {
            return true;
        }
        // Avoid polling XInput (`XInputGetState` x4) 100x/sec when driving normally in a car;
        // poll at full rate only on seats with an active override or while a trigger pull is latched,
        // and at a light 20Hz cadence otherwise.
        if seat_override_active
            || self.fire_latched
            || now.saturating_sub(self.last_pad_poll_ms) >= 50
        {
            self.last_pad_poll_ms = now;
            let pad = viper::pad::read_game_pad(now);
            if pad.is_button_down(viper::PadButton::Rb) {
                return true;
            }
        }
        false
    }

    fn is_fire_held(
        &mut self,
        g: &Game<'_>,
        driver: bool,
        now: u64,
        seat_override_active: bool,
    ) -> bool {
        if self.menu_open {
            self.fire_latched = false;
            self.fire_hold_start_ms = 0;
            return false;
        }
        let down = self.fire_button_down(g, driver, now, seat_override_active);
        if down {
            self.fire_last_down_ms = now;
        }
        let held = fire_hold(down, self.fire_latched, self.fire_last_down_ms, now);
        if held && !self.fire_latched {
            self.fire_hold_start_ms = now;
        } else if !held {
            self.fire_hold_start_ms = 0;
        }
        self.fire_latched = held;
        held
    }

    fn compute_fallback_muzzle_and_target(
        &self,
        g: &Game<'_>,
        me: &Ped<'_>,
        veh: &Vehicle<'_>,
    ) -> Option<(Vec3, Vec3, Vec3, Vec3)> {
        let cam = g.gameplay_camera();
        let [cam_right, cam_fwd, cam_up] = math::basis_of(cam.rotation);
        let ray_from = cam.position + cam_fwd * 1.5;
        let ray_to = cam.position + cam_fwd * 250.0;
        let veh_ent = veh.entity();
        let target = g
            .raycast(ray_from, ray_to, Hits::EVERYTHING, Some(&veh_ent))
            .ok()
            .flatten()
            .filter(|hit| hit.position.distance(cam.position) > 3.0)
            .map(|hit| hit.position)
            .unwrap_or(ray_to);

        let ped_pos = me.position().ok()?;
        let [_right, _fwd, up] = me.basis().ok().unwrap_or([
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ]);
        // Chest/shoulder height, stepped slightly along the aim ray to clear rider & handlebars.
        let muzzle = ped_pos + up * 0.65 + cam_fwd * 0.85;
        Some((muzzle, target, cam_right, cam_up))
    }

    fn reset_vehicle_session(&mut self) {
        self.was_in_vehicle = false;
        self.last_veh_addr = 0;
        self.entered_veh_ms = 0;
        self.draw_until_ms = 0;
        self.veh_weapon_equipped = false;
        self.veh_holster_pending = false;
        self.veh_holster_until_ms = 0;
        self.last_holster_try_ms = 0;
        self.fire_latched = false;
        self.fire_hold_start_ms = 0;
        self.last_fallback_shot_ms = 0;
        self.last_native_seen_at_ms = 0;
        hook::set_player_vehicle(0);
        hook::set_player_driveby_input(false, false);
        hook::reset_seat_override();
    }

    fn tick(&mut self, g: &Game<'_>) {
        let Ok(me) = g.player() else {
            hook::set_player(0, false);
            self.reset_vehicle_session();
            self.sync_reticle(g, false);
            return;
        };
        let held = me.weapon_in_hand().ok().flatten().filter(|&w| Self::is_real_weapon(w));
        let held_meta = held.map(|w| self.cached_weapon_meta(g, &me, w));
        let held_is_firearm = held_meta.map(|(is_fa, _)| is_fa);
        // Only remember firearms so non-firearms (flashlight, binoculars, bat, grenade) never
        // overwrite the player's drive-by gun.
        if let (Some(w), Some(true)) = (held, held_is_firearm) {
            self.last_held_weapon = Some(w);
        }

        let alive = me.death_state().ok() == Some(DeathState::Alive);
        let cutscene = g.cutscene_active();
        // Keep the pistol-clip borrow hook armed whenever empty-handed or holding a firearm so the
        // game's own in-vehicle weapon wheel / cycle button can select rifles, shotguns and snipers
        // too; only disable it while actively holding a non-firearm (melee / thrown / tool).
        let allow_borrow = should_enable_borrow_hook(self.enabled, alive, held_is_firearm);
        hook::set_player(me.entity().address(), allow_borrow);

        let veh = me.vehicle().ok().flatten();
        let in_vehicle = veh.is_some();
        let Some(veh) = veh.filter(|_| self.enabled && alive && !cutscene) else {
            if !in_vehicle {
                self.held_on_foot = match (held, held_is_firearm) {
                    (Some(w), Some(true)) => Some(w),
                    _ => None,
                };
            }
            if self.was_in_vehicle {
                self.reset_vehicle_session();
            }
            self.sync_reticle(g, false);
            return;
        };

        let now = sys::now_ms();
        let veh_addr = veh.entity().address();
        hook::set_player_vehicle(veh_addr);
        if !self.was_in_vehicle || self.last_veh_addr != veh_addr {
            hook::reset_seat_override();
            self.was_in_vehicle = true;
            self.last_veh_addr = veh_addr;
            self.entered_veh_ms = now;
            self.veh_weapon_equipped = false;
            self.fire_latched = false;
            self.fire_hold_start_ms = 0;
            self.last_fallback_shot_ms = 0;
            self.last_native_seen_at_ms = 0;
            if self.require_equip_before_fire {
                // Start holstered/unarmed in vehicles so pressing RB (handbrake/attack) never
                // accidentally fires a gun until the player explicitly equips one.
                self.draw_until_ms = 0;
                if held.is_some() || self.held_on_foot.is_some() {
                    self.veh_holster_pending = true;
                    self.veh_holster_until_ms = now + DRAW_WINDOW_MS;
                    self.last_holster_try_ms = 0;
                } else {
                    self.veh_holster_pending = false;
                    self.veh_holster_until_ms = 0;
                }
            } else {
                self.veh_holster_pending = false;
                self.veh_holster_until_ms = 0;
                // Getting in with a gun out (the game puts away any gun without drive-by animations
                // for the seat) or with a drive-by weapon picked in the menu: draw it. Otherwise empty
                // hands stay empty until the drive-by button is pressed.
                if should_auto_draw_on_vehicle_entry(
                    false,
                    self.held_on_foot.is_some(),
                    self.selected_owned(g, &me).is_some(),
                ) {
                    self.draw_until_ms = now + DRAW_WINDOW_MS;
                }
            }
        }

        let driver = veh
            .driver()
            .ok()
            .flatten()
            .is_some_and(|d| d.entity().address() == me.entity().address());

        if self.require_equip_before_fire {
            if !self.menu_open && Self::equip_weapon_button_down(g) {
                self.veh_holster_pending = false;
                self.veh_holster_until_ms = 0;
                if held.is_some() {
                    self.veh_weapon_equipped = true;
                }
            }
            if self.veh_holster_pending {
                if held.is_none() {
                    self.veh_holster_pending = false;
                    self.veh_holster_until_ms = 0;
                    self.held_on_foot = None;
                } else if now < self.veh_holster_until_ms {
                    if self.last_holster_try_ms == 0
                        || now.saturating_sub(self.last_holster_try_ms) >= HOLSTER_RETRY_MS
                    {
                        self.last_holster_try_ms = now;
                        let _ = me.select_weapon(UNARMED);
                    }
                } else {
                    self.veh_holster_pending = false;
                    self.veh_holster_until_ms = 0;
                }
            } else if held.is_some() {
                self.veh_weapon_equipped = true;
                self.draw_until_ms = 0;
                self.held_on_foot = None;
            } else {
                self.veh_weapon_equipped = false;
            }
            // If the player explicitly picked a weapon from the mod menu while seated, allow the
            // draw window to finish equipping it.
            if !self.menu_open
                && held.is_none()
                && self.veh_weapon_equipped
                && now < self.draw_until_ms
                && now.saturating_sub(self.last_draw_try_ms) >= DRAW_RETRY_MS
            {
                self.last_draw_try_ms = now;
                if let Some(w) = self.driveby_weapon(g, &me) {
                    let _ = me.select_weapon(w);
                }
            }
        } else if !self.menu_open && held.is_none() {
            if should_auto_draw_on_driveby_button(false, Self::driveby_button_down(g, driver)) {
                self.draw_until_ms = now + DRAW_WINDOW_MS;
            }
            if now < self.draw_until_ms && now.saturating_sub(self.last_draw_try_ms) >= DRAW_RETRY_MS {
                self.last_draw_try_ms = now;
                if let Some(w) = self.driveby_weapon(g, &me) {
                    let _ = me.select_weapon(w);
                }
            }
        } else if held.is_some() {
            self.draw_until_ms = 0;
            self.held_on_foot = None;
        }

        let borrowed = hook::borrowed();
        if borrowed > 0 && self.logged_borrowed == 0 {
            self.logged_borrowed = borrowed;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: {} has no drive-by animations of its own here; using the pistol's",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let overrides = hook::seat_overrides();
        if overrides > 0 && self.logged_seat_overrides == 0 {
            self.logged_seat_overrides = overrides;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: seat/bike drive-by gate overridden for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let db_borrowed = hook::driveby_info_borrowed();
        if db_borrowed > 0 && self.logged_driveby_borrowed == 0 {
            self.logged_driveby_borrowed = db_borrowed;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: borrowed verified drive-by seat layout for {} (enabling native bike aiming/shooting animations)",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let allow_ov = hook::allowlist_overrides();
        if allow_ov > 0 && self.logged_allowlist_overrides == 0 {
            self.logged_allowlist_overrides = allow_ov;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: seat weapon allowlist unblocked for {} (keeping vehicle's own MoVE drive-by clipset)",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let gun_unblocked = hook::usable_gun_unblocked();
        if gun_unblocked > 0 && self.logged_usable_gun_unblocked == 0 {
            self.logged_usable_gun_unblocked = gun_unblocked;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: Ped_HasUsableDriveByGun unblocked for {} (bypassed CWeaponInfo flag 0xD7 -> native TaskPlayerDriveBy)",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let q_synced = hook::query_keys_synced();
        if q_synced > 0 && self.logged_query_keys_synced == 0 {
            self.logged_query_keys_synced = q_synced;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: BuildWeaponAnimQuery [out+0x14] synced to 1H pistol key for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let can_use = hook::can_use_unblocked();
        if can_use > 0 && self.logged_can_use_unblocked == 0 {
            self.logged_can_use_unblocked = can_use;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: InVehicle_CanUseWeapon unblocked for 2H firearm {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let can_start = hook::can_start_unblocked();
        if can_start > 0 && self.logged_can_start_unblocked == 0 {
            self.logged_can_start_unblocked = can_start;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: CanStartDriveBy unblocked for seat/bike with {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let move_forced = hook::move_gun_anim_forced();
        if move_forced > 0 && self.logged_move_gun_anim_forced == 0 {
            self.logged_move_gun_anim_forced = move_forced;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: DriveByMoveBuilder forced 1H gun anim flag for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let move2_forced = hook::move2_gun_anim_forced();
        if move2_forced > 0 && self.logged_move2_gun_anim_forced == 0 {
            self.logged_move2_gun_anim_forced = move2_forced;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: DriveByMoveBuilder2 (0x143606AC0) forced 1H gun anim flag for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let oh_forced = hook::onehand_flag_forced();
        if oh_forced > 0 && self.logged_onehand_flag_forced == 0 {
            self.logged_onehand_flag_forced = oh_forced;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: UpdatePedVehWeaponFlag (0x141A6F630) restored 1H vehicle weapon flag for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let af_unblocked = hook::aim_fire_unblocked();
        if af_unblocked > 0 && self.logged_aim_fire_unblocked == 0 {
            self.logged_aim_fire_unblocked = af_unblocked;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: RequiresAimBeforeFire (0x14089EB10) unblocked 2H bike/vehicle aim+fire for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let th_over = hook::two_handed_overridden();
        if th_over > 0 && self.logged_two_handed_overridden == 0 {
            self.logged_two_handed_overridden = th_over;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: IsPedHoldingTwoHandedWeapon (0x140C455C0) overridden 2H->1H in vehicle for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let cuc_unblocked = hook::can_use_clipset_unblocked();
        if cuc_unblocked > 0 && self.logged_can_use_clipset_unblocked == 0 {
            self.logged_can_use_clipset_unblocked = cuc_unblocked;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: DriveBy_CanUseClipSet (0x141466E70) unblocked for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let cds_forced = hook::choose_state_forced();
        if cds_forced > 0 && self.logged_choose_state_forced == 0 {
            self.logged_choose_state_forced = cds_forced;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: ChooseDriveByState (0x144AC7B60) started CTaskVehicleGun (state 2) for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let cdd_unblocked = hook::can_do_driveby_unblocked();
        if cdd_unblocked > 0 && self.logged_can_do_driveby_unblocked == 0 {
            self.logged_can_do_driveby_unblocked = cdd_unblocked;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: CanDoDriveBy (0x144AC8A50) unblocked for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let fi_bridged = hook::firing_bridged();
        if fi_bridged > 0 && self.logged_firing_bridged == 0 {
            self.logged_firing_bridged = fi_bridged;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: IsPlayerFiringInVehicle (0x14089F280) bridged fire input for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let ai_bridged = hook::aiming_bridged();
        if ai_bridged > 0 && self.logged_aiming_bridged == 0 {
            self.logged_aiming_bridged = ai_bridged;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: IsPlayerAimingInVehicle (0x14089E730) bridged aim input for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let (cf_unb, _, cf_blk) = hook::can_fire_diag();
        if cf_unb > 0 && self.logged_can_fire_unblocked == 0 {
            self.logged_can_fire_unblocked = cf_unb;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: CanFireInner (0x1446CF9F0) unblocked {:#x}->1 for {}",
                cf_blk,
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let ta_bridged = hook::trigger_axis_bridged();
        if ta_bridged > 0 && self.logged_trigger_axis_bridged == 0 {
            self.logged_trigger_axis_bridged = ta_bridged;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: GetFireTriggerAxis (0x14089ED30) bridged 0.0->1.0 full-auto trigger for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }
        let tbl_borrowed = hook::table_driveby_borrowed();
        if tbl_borrowed > 0 && self.logged_table_driveby_borrowed == 0 {
            self.logged_table_driveby_borrowed = tbl_borrowed;
            self.ensure_catalog(g);
            viper::log!(
                "driveby-any-weapon v{MOD_VERSION}: direct sub_1451E0E80 clipset streamer borrowed verified layout for {}",
                held.map(|w| self.label_for(w)).unwrap_or_else(|| String::from("the weapon"))
            );
        }

        // Track & pulse the reticle on the game's own native shots FIRST so fallback never double-fires.
        let fired = me.last_fired_ms().unwrap_or(0);
        if fired != 0 && fired != self.last_native_fired_ms {
            self.last_native_fired_ms = fired;
            self.last_native_seen_at_ms = now;
            self.pulse_reticle(g);
        }

        // Seamless fallback firing for motorcycles/bikes and any seat whose clip table has no
        // drive-by clips (where `DriveBy_HasSeatClips` had to be overridden so the gun stays in
        // hand, yet `Ped_HasUsableDriveByGun` / `TaskAimGunVehicleDriveBy` still cannot fire).
        let can_fire_in_veh = should_allow_vehicle_firing(
            self.require_equip_before_fire,
            self.veh_weapon_equipped,
            self.veh_holster_pending,
            held_is_firearm == Some(true),
        );
        if can_fire_in_veh {
          if let (Some(w), Some((true, catalog_idx))) = (held, held_meta) {
            let seat_override_active =
                hook::is_seat_override_active(hook::last_seat_override_ms(), self.entered_veh_ms);
            let aim_held = !self.menu_open
                && (controls::pressed(g, CTRL_VEH_AIM)
                    || (!driver && controls::pressed(g, CTRL_VEH_PASSENGER_AIM)));
            let fire_held = self.is_fire_held(g, driver, now, seat_override_active);
            hook::set_player_driveby_input(aim_held, fire_held);
            let hold_elapsed = if self.fire_hold_start_ms != 0 {
                now.saturating_sub(self.fire_hold_start_ms)
            } else {
                0
            };
            let group = catalog_idx
                .and_then(|i| self.catalog.get(i))
                .map(Self::group_of)
                .unwrap_or("Other");
            let cooldown = fallback_cooldown_ms(group);
            let damage = fallback_damage(group);
            let pellets = fallback_pellet_count(group);

            if should_fire_fallback(
                fire_held,
                hold_elapsed,
                now,
                self.last_native_seen_at_ms,
                self.last_fallback_shot_ms,
                cooldown,
                seat_override_active,
            ) {
                let has_ammo = match me.ammo(w) {
                    Ok(ammo) if ammo == 0 => false,
                    Ok(ammo) => {
                        let _ = me.set_ammo(w, ammo.saturating_sub(1));
                        true
                    }
                    Err(_) => true,
                };
                if has_ammo {
                    if let Ok(owner) = me.entity().handle() {
                        let ignore_veh = veh.entity().handle().unwrap_or(owner);
                        if let Some((muzzle, target, cam_right, cam_up)) =
                            self.compute_fallback_muzzle_and_target(g, &me, &veh)
                        {
                            let dist = muzzle.distance(target).clamp(5.0, 80.0);
                            let seq = self.fallback_shot_seq;
                            let mut fired_any = false;
                            for p in 0..pellets {
                                let pellet_target = if pellets > 1 {
                                    let (dx, dy) = shotgun_pellet_offset(p, seq);
                                    target + cam_right * (dx * dist) + cam_up * (dy * dist)
                                } else {
                                    target
                                };
                                if self.shoot_natives.shoot_bullet(
                                    muzzle,
                                    pellet_target,
                                    damage,
                                    w.hash(),
                                    owner,
                                    ignore_veh,
                                ) {
                                    fired_any = true;
                                }
                            }
                            if fired_any {
                                self.fallback_shot_seq = seq.wrapping_add(1);
                                self.last_fallback_shot_ms = now;
                                self.pulse_reticle(g);
                                if !self.logged_fallback_shot {
                                    self.logged_fallback_shot = true;
                                    let grp = self
                                        .find_model(w)
                                        .map(Self::group_of)
                                        .unwrap_or("Other");
                                    let (veh_type, c71_flags, mode_544, seat_724, db_e4, p54f) =
                                        hook::diag_snapshot(me.entity().address(), veh_addr);
                                    let (us_c, oh_c, af_r, cuc_z, cds_c, oh_why, cdd_c) = hook::raw_diag_counts();
                                    let (cf_u, cf_c, cf_b) = hook::can_fire_diag();
                                    viper::log!(
                                        "driveby-any-weapon v{MOD_VERSION}: seat/bike fallback fired {} (group={}, pellets={}, seat_override={}, cooldown={}ms, vtype={}, c71={:#x}, mode={}, seat724={:#x}, db_e4={:#x}, p54f={:#x}, brw={}, tbl_b={}, db_b={}, us={}/{}, cs={}, cu={}, m1={}, m2={}, oh={}/{} why={:#x}, af={}/{}, th={}, cuc={}/{}, cds={}/{}, cdd={}/{}, fi={}, ai={}/{}, a2={}, s2={}, cf={}/{} blk={:#x}, ta={})",
                                        self.label_for(w),
                                        grp,
                                        pellets,
                                        seat_override_active,
                                        cooldown,
                                        veh_type,
                                        c71_flags,
                                        mode_544,
                                        seat_724,
                                        db_e4,
                                        p54f,
                                        hook::borrowed(),
                                        hook::table_driveby_borrowed(),
                                        hook::driveby_info_borrowed(),
                                        hook::usable_gun_unblocked(),
                                        us_c,
                                        hook::can_start_unblocked(),
                                        hook::can_use_unblocked(),
                                        hook::move_gun_anim_forced(),
                                        hook::move2_gun_anim_forced(),
                                        hook::onehand_flag_forced(),
                                        oh_c,
                                        oh_why,
                                        hook::aim_fire_unblocked(),
                                        af_r,
                                        hook::two_handed_overridden(),
                                        hook::can_use_clipset_unblocked(),
                                        cuc_z,
                                        hook::choose_state_forced(),
                                        cds_c,
                                        hook::can_do_driveby_unblocked(),
                                        cdd_c,
                                        hook::firing_bridged(),
                                        hook::aiming_bridged(),
                                        hook::aiming_calls(),
                                        hook::aiming_raw_bridged(),
                                        hook::state2_enters(),
                                        cf_u,
                                        cf_c,
                                        cf_b,
                                        hook::trigger_axis_bridged()
                                    );
                                }
                            }
                        }
                    }
                }
            }
          }
        } else {
            self.fire_latched = false;
            self.fire_hold_start_ms = 0;
            hook::set_player_driveby_input(false, false);
        }
        let show_reticle_now = self.show_reticle
            && (!self.require_equip_before_fire
                || (self.veh_weapon_equipped && !self.veh_holster_pending && held.is_some()));
        self.sync_reticle(g, show_reticle_now);
    }
}

struct DriveByMenu {
    state: Rc<RefCell<State>>,
}

impl DriveByMenu {
    fn build_main(&self, g: &Game<'_>) -> Page {
        let mut st = self.state.borrow_mut();
        st.ensure_catalog(g);
        let cur_label = st
            .selected_weapon
            .map(|w| st.label_for(w))
            .unwrap_or_else(|| String::from("Follows Held Weapon"));
        let size_label = RETICLE_SIZE_LABELS[st.reticle_size_idx % RETICLE_SIZE_LABELS.len()];
        let style_label = RETICLE_STYLE_LABELS[st.reticle_style_idx % RETICLE_STYLE_LABELS.len()];
        let color_label = RETICLE_COLOR_LABELS[st.reticle_color_idx % RETICLE_COLOR_LABELS.len()];
        let cal_label = format!("X:{:+} Y:{:+}", st.reticle_offset_x, st.reticle_offset_y);

        let rows = alloc::vec![
            Row::toggle("Drive-By Any Weapon", st.enabled)
                .description("The game's own drive-by with rifles, shotguns, snipers and launchers too"),
            Row::toggle("Require Equip Before Firing", st.require_equip_before_fire)
                .description("Start holstered in vehicles so RB won't draw/shoot until you equip a gun (X/Square/Tab/scroll or menu)"),
            Row::action("Next Owned Drive-By Weapon")
                .description("Cycles forward through all weapons in your inventory"),
            Row::action("Previous Owned Drive-By Weapon")
                .description("Cycles backward through all weapons in your inventory"),
            Row::submenu("Select Owned Weapon")
                .detail(cur_label.clone())
                .description("The weapon drawn when you aim or shoot from a vehicle with empty hands"),
            Row::submenu("Select Any Catalog Weapon")
                .description("Pick any GTA VI weapon (grants it with ammo if unowned)"),
            Row::toggle("Show Aim Reticle", st.show_reticle)
                .description("Draw a high-visibility aiming circle at the center of the screen in vehicles"),
            Row::action("Reticle Size")
                .detail(size_label)
                .description("Cycle reticle circle radius (Small 16px up to XXL 68px)"),
            Row::action("Reticle Style")
                .detail(style_label)
                .description("Cycle reticle shape: Circle + Dot, Circle + Crosshair, or Bracket + Dot"),
            Row::action("Reticle Color")
                .detail(color_label)
                .description("Cycle reticle color: White, Cyan, Red, Green, or Yellow"),
            Row::submenu("Reticle Calibration (X / Y)")
                .detail(cal_label)
                .description("Fine-tune reticle X/Y position (-200..+200px in 10px steps) or reset to center"),
        ];
        Page::new(PAGE_MAIN, "Drive-By Any Weapon", rows)
    }

    fn build_groups(&self, g: &Game<'_>, owned_only: bool) -> Page {
        let mut st = self.state.borrow_mut();
        let groups = if owned_only {
            st.owned_by_group(g)
        } else {
            st.all_by_group(g)
        };
        st.open_groups.clear();
        let mut rows = Vec::new();
        for (grp, list) in &groups {
            st.open_groups.push(grp.clone());
            rows.push(Row::submenu(format!("{grp} ({})", list.len())));
        }
        if rows.is_empty() {
            rows.push(Row::action("No owned weapons found"));
        }
        let (page_id, title) = if owned_only {
            (PAGE_OWNED_GROUPS, "Owned Weapons by Category")
        } else {
            (PAGE_ALL_GROUPS, "All Catalog Weapons")
        };
        Page::new(page_id, title, rows)
    }

    fn build_weapons(&self, g: &Game<'_>, grp: &str, owned_only: bool) -> Page {
        let mut st = self.state.borrow_mut();
        let groups = if owned_only {
            st.owned_by_group(g)
        } else {
            st.all_by_group(g)
        };
        let list = groups.get(grp).cloned().unwrap_or_default();
        let selected = st.selected_weapon;
        st.open_weapons = list.clone();

        let rows: Vec<Row> = list
            .iter()
            .map(|w| {
                let detail = if selected == Some(w.weapon) {
                    "active"
                } else {
                    ""
                };
                Row::action(w.label())
                    .detail(detail)
                    .description("Equip for vehicle drive-by firing")
            })
            .collect();
        let page_id = if owned_only {
            PAGE_OWNED_WEAPONS
        } else {
            PAGE_ALL_WEAPONS
        };
        Page::new(page_id, format!("{grp} ({})", list.len()), rows)
    }

    fn build_calibration(&self) -> Page {
        let st = self.state.borrow();
        let ox = st.reticle_offset_x;
        let oy = st.reticle_offset_y;
        let rows = alloc::vec![
            Row::action("Reticle Offset X: Move Left (-10px)")
                .detail(format!("{ox:+} px"))
                .description("Shift aim reticle left by 10px (range -200 to +200px)"),
            Row::action("Reticle Offset X: Move Right (+10px)")
                .detail(format!("{ox:+} px"))
                .description("Shift aim reticle right by 10px (range -200 to +200px)"),
            Row::action("Reticle Offset Y: Move Up (-10px)")
                .detail(format!("{oy:+} px"))
                .description("Shift aim reticle up by 10px (range -200 to +200px)"),
            Row::action("Reticle Offset Y: Move Down (+10px)")
                .detail(format!("{oy:+} px"))
                .description("Shift aim reticle down by 10px (range -200 to +200px)"),
            Row::action("Reset Reticle Position")
                .detail("0, 0")
                .description("Reset aim reticle X/Y offsets back to exact screen center"),
        ];
        Page::new(
            PAGE_RETICLE_CAL,
            "Reticle Calibration",
            rows,
        )
    }

    fn refresh_main(&self, g: &Game<'_>, menu: &mut Menu) {
        let refreshed = self.build_main(g);
        if let Some(p) = menu.page_mut() {
            p.set_rows(refreshed.rows);
        }
    }

    fn refresh_calibration(&self, menu: &mut Menu) {
        let refreshed = self.build_calibration();
        if let Some(p) = menu.page_mut() {
            p.set_rows(refreshed.rows);
        }
    }
}


impl MenuHandler for DriveByMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        self.state.borrow_mut().menu_open = true;
        Ok(self.build_main(g))
    }

    fn closed(&mut self, _g: &Game<'_>) {
        self.state.borrow_mut().menu_open = false;
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Toggled {
                page: PAGE_MAIN,
                row: ROW_ENABLE,
                on,
            } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.enabled = on;
                    if !on {
                        st.sync_reticle(g, false);
                    }
                }
                let _ = g.store().set("driveby.enabled", on);
                let _ = g.settings().set("enabled", on);
                let _ = g.settings().save();
                let _ = g.notify(if on {
                    "Drive-By Any Weapon: ON"
                } else {
                    "Drive-By Any Weapon: OFF"
                });
            }
            Event::Toggled {
                page: PAGE_MAIN,
                row: ROW_REQUIRE_EQUIP,
                on,
            } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.require_equip_before_fire = on;
                    if on {
                        let currently_holding = g
                            .player()
                            .ok()
                            .and_then(|p| p.weapon_in_hand().ok().flatten())
                            .is_some_and(State::is_real_weapon);
                        st.veh_weapon_equipped = currently_holding;
                        st.veh_holster_pending = false;
                        st.draw_until_ms = 0;
                    } else {
                        st.veh_holster_pending = false;
                    }
                }
                let _ = g.store().set("driveby.require_equip_before_fire", on);
                let _ = g.settings().set("require_equip_before_fire", on);
                let _ = g.settings().save();
                let _ = g.notify(if on {
                    "Require Equip Before Firing: ON (vehicles start holstered)"
                } else {
                    "Require Equip Before Firing: OFF"
                });
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_NEXT,
            } => {
                let _ = self.state.borrow_mut().cycle_owned(g, 1);
                self.refresh_main(g, menu);
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_PREV,
            } => {
                let _ = self.state.borrow_mut().cycle_owned(g, -1);
                self.refresh_main(g, menu);
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_OWNED,
            } => {
                menu.push(self.build_groups(g, true));
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_ALL,
            } => {
                menu.push(self.build_groups(g, false));
            }
            Event::Toggled {
                page: PAGE_MAIN,
                row: ROW_SHOW_RETICLE,
                on,
            } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.show_reticle = on;
                    if !on {
                        st.sync_reticle(g, false);
                    } else {
                        st.reticle_dirty = true;
                    }
                }
                let _ = g.store().set("driveby.show_reticle", on);
                let _ = g.notify(if on {
                    "Drive-By Aim Reticle: ON"
                } else {
                    "Drive-By Aim Reticle: OFF"
                });
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_RETICLE_SIZE,
            } => {
                let idx = {
                    let mut st = self.state.borrow_mut();
                    st.reticle_size_idx = (st.reticle_size_idx + 1) % RETICLE_SIZE_LABELS.len();
                    st.reticle_dirty = true;
                    st.reticle_size_idx
                };
                let _ = g.store().set("driveby.reticle_size_idx", idx as i64);
                self.refresh_main(g, menu);
                let _ = g.notify(&format!("Reticle size: {}", RETICLE_SIZE_LABELS[idx]));
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_RETICLE_STYLE,
            } => {
                let idx = {
                    let mut st = self.state.borrow_mut();
                    st.reticle_style_idx = (st.reticle_style_idx + 1) % RETICLE_STYLE_LABELS.len();
                    st.reticle_dirty = true;
                    st.reticle_style_idx
                };
                let _ = g.store().set("driveby.reticle_style_idx", idx as i64);
                self.refresh_main(g, menu);
                let _ = g.notify(&format!("Reticle style: {}", RETICLE_STYLE_LABELS[idx]));
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_RETICLE_COLOR,
            } => {
                let idx = {
                    let mut st = self.state.borrow_mut();
                    st.reticle_color_idx = (st.reticle_color_idx + 1) % RETICLE_COLOR_LABELS.len();
                    st.reticle_dirty = true;
                    st.reticle_color_idx
                };
                let _ = g.store().set("driveby.reticle_color_idx", idx as i64);
                self.refresh_main(g, menu);
                let _ = g.notify(&format!("Reticle color: {}", RETICLE_COLOR_LABELS[idx]));
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_RETICLE_CAL,
            } => {
                menu.push(self.build_calibration());
            }
            Event::Selected {
                page: PAGE_RETICLE_CAL,
                row,
            } => {
                let (ox, oy) = {
                    let mut st = self.state.borrow_mut();
                    match row {
                        CAL_ROW_X_DEC => {
                            st.reticle_offset_x = (st.reticle_offset_x - RETICLE_OFFSET_STEP)
                                .clamp(RETICLE_OFFSET_MIN, RETICLE_OFFSET_MAX);
                        }
                        CAL_ROW_X_INC => {
                            st.reticle_offset_x = (st.reticle_offset_x + RETICLE_OFFSET_STEP)
                                .clamp(RETICLE_OFFSET_MIN, RETICLE_OFFSET_MAX);
                        }
                        CAL_ROW_Y_DEC => {
                            st.reticle_offset_y = (st.reticle_offset_y - RETICLE_OFFSET_STEP)
                                .clamp(RETICLE_OFFSET_MIN, RETICLE_OFFSET_MAX);
                        }
                        CAL_ROW_Y_INC => {
                            st.reticle_offset_y = (st.reticle_offset_y + RETICLE_OFFSET_STEP)
                                .clamp(RETICLE_OFFSET_MIN, RETICLE_OFFSET_MAX);
                        }
                        CAL_ROW_RESET => {
                            st.reticle_offset_x = 0;
                            st.reticle_offset_y = 0;
                        }
                        _ => {}
                    }
                    st.reticle_dirty = true;
                    (st.reticle_offset_x, st.reticle_offset_y)
                };
                let _ = g.store().set("driveby.reticle_offset_x", ox as i64);
                let _ = g.store().set("driveby.reticle_offset_y", oy as i64);
                self.refresh_calibration(menu);
                let _ = g.notify(&format!("Reticle position: X:{ox:+}px, Y:{oy:+}px"));
            }
            Event::Selected {
                page: PAGE_OWNED_GROUPS,
                row,
            } => {
                let grp_opt = self.state.borrow().open_groups.get(row).cloned();
                if let Some(grp) = grp_opt {
                    menu.push(self.build_weapons(g, &grp, true));
                }
            }
            Event::Selected {
                page: PAGE_ALL_GROUPS,
                row,
            } => {
                let grp_opt = self.state.borrow().open_groups.get(row).cloned();
                if let Some(grp) = grp_opt {
                    menu.push(self.build_weapons(g, &grp, false));
                }
            }
            Event::Selected {
                page: PAGE_OWNED_WEAPONS,
                row,
            } => {
                let w_opt = self.state.borrow().open_weapons.get(row).cloned();
                if let Some(w) = w_opt {
                    self.state.borrow_mut().equip_selected(g, w.weapon);
                    let _ = g.notify(&format!("Drive-By weapon: {}", w.label()));
                    let grp = State::group_of(&w).to_string();
                    let refreshed = self.build_weapons(g, &grp, true);
                    if let Some(p) = menu.page_mut() {
                        p.set_rows(refreshed.rows);
                    }
                }
            }
            Event::Selected {
                page: PAGE_ALL_WEAPONS,
                row,
            } => {
                let w_opt = self.state.borrow().open_weapons.get(row).cloned();
                if let Some(w) = w_opt {
                    if let Ok(me) = g.player() {
                        if !me.has_weapon(w.weapon).unwrap_or(false) {
                            let _ = me.give_weapon(w.weapon, 500);
                        }
                    }
                    self.state.borrow_mut().equip_selected(g, w.weapon);
                    let _ = g.notify(&format!("Drive-By weapon: {}", w.label()));
                    let grp = State::group_of(&w).to_string();
                    let refreshed = self.build_weapons(g, &grp, false);
                    if let Some(p) = menu.page_mut() {
                        p.set_rows(refreshed.rows);
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn register(m: &mut Mod) {
    let state = Rc::new(RefCell::new(State::new()));
    let probe_on = m.setting_bool("probe_controls").unwrap_or(false);
    let toml_enabled = m.setting_bool("enabled");
    let toml_require_equip = m.setting_bool("require_equip_before_fire");
    let toml_show_reticle = m.setting_bool("show_reticle");

    let s_start = Rc::clone(&state);
    m.on_start(move |g| {
        {
            let mut st = s_start.borrow_mut();
            let store = g.store();
            let last_toml_enabled = store.get_bool("driveby.toml_enabled");
            st.enabled = resolve_toml_bool_setting(
                toml_enabled,
                last_toml_enabled,
                store.get_bool("driveby.enabled"),
                true,
            );
            if let Some(v) = toml_enabled {
                if last_toml_enabled != Some(v) {
                    let _ = store.set("driveby.toml_enabled", v);
                    let _ = store.set("driveby.enabled", v);
                }
            }
            let last_toml_req = store.get_bool("driveby.toml_require_equip_before_fire");
            st.require_equip_before_fire = resolve_toml_bool_setting(
                toml_require_equip,
                last_toml_req,
                store.get_bool("driveby.require_equip_before_fire"),
                false,
            );
            if let Some(v) = toml_require_equip {
                if last_toml_req != Some(v) {
                    let _ = store.set("driveby.toml_require_equip_before_fire", v);
                    let _ = store.set("driveby.require_equip_before_fire", v);
                }
            }
            let last_toml_ret = store.get_bool("driveby.toml_show_reticle");
            st.show_reticle = resolve_toml_bool_setting(
                toml_show_reticle,
                last_toml_ret,
                store.get_bool("driveby.show_reticle"),
                true,
            );
            if let Some(v) = toml_show_reticle {
                if last_toml_ret != Some(v) {
                    let _ = store.set("driveby.toml_show_reticle", v);
                    let _ = store.set("driveby.show_reticle", v);
                }
            }
            if let Some(ox) = store.get_i64("driveby.reticle_offset_x") {
                st.reticle_offset_x = (ox as i32).clamp(RETICLE_OFFSET_MIN, RETICLE_OFFSET_MAX);
            }
            if let Some(oy) = store.get_i64("driveby.reticle_offset_y") {
                st.reticle_offset_y = (oy as i32).clamp(RETICLE_OFFSET_MIN, RETICLE_OFFSET_MAX);
            }
            if let Some(idx) = store.get_i64("driveby.reticle_size_idx") {
                if idx >= 0 {
                    st.reticle_size_idx = (idx as usize) % RETICLE_SIZE_LABELS.len();
                }
            }
            if let Some(idx) = store.get_i64("driveby.reticle_style_idx") {
                if idx >= 0 {
                    st.reticle_style_idx = (idx as usize) % RETICLE_STYLE_LABELS.len();
                }
            }
            if let Some(idx) = store.get_i64("driveby.reticle_color_idx") {
                if idx >= 0 {
                    st.reticle_color_idx = (idx as usize) % RETICLE_COLOR_LABELS.len();
                }
            }
            if let Some(h) = store.get_i64("driveby.weapon_hash") {
                if h > 0 {
                    st.selected_weapon = Some(Weapon::from_hash(h as u32));
                }
            }
            st.reticle_dirty = true;
        }
        viper::log!("driveby-any-weapon v{MOD_VERSION}: drive-by animation hook {}", hook::install());
        if probe_on {
            let mut p = probe::Probe::new();
            g.every(16, move |g| {
                p.tick(g);
                Ok(Flow::Continue)
            });
        }
        let s_tick = Rc::clone(&s_start);
        g.every(10, move |g| {
            s_tick.borrow_mut().tick(g);
            Ok(Flow::Continue)
        });
        Ok(())
    });

    let s_unload = Rc::clone(&state);
    m.on_unload(move |g| {
        hook::set_player(0, false);
        let mut st = s_unload.borrow_mut();
        if let Some(mv) = st.reticle_movie.take() {
            mv.release(g);
        }
        Ok(())
    });

    let s_next = Rc::clone(&state);
    m.unbound_action("next_driveby_weapon", move |g| {
        s_next.borrow_mut().cycle_owned(g, 1)
    });

    let s_prev = Rc::clone(&state);
    m.unbound_action("prev_driveby_weapon", move |g| {
        s_prev.borrow_mut().cycle_owned(g, -1)
    });

    let s_toggle = Rc::clone(&state);
    m.unbound_action("toggle_driveby_any_weapon", move |g| {
        let on = {
            let mut st = s_toggle.borrow_mut();
            st.enabled = !st.enabled;
            if !st.enabled {
                st.sync_reticle(g, false);
            }
            st.enabled
        };
        let _ = g.store().set("driveby.enabled", on);
        let _ = g.notify(if on {
            "Drive-By Any Weapon: ON"
        } else {
            "Drive-By Any Weapon: OFF"
        });
        Ok(())
    });

    let s_menu = Rc::clone(&state);
    m.mod_menu(DriveByMenu { state: s_menu });
}

/// Pure decision for whether entering a vehicle should automatically draw a drive-by weapon.
/// When `require_equip_before_fire` is `true`, vehicles always start holstered/unarmed.
pub const fn should_auto_draw_on_vehicle_entry(
    require_equip_before_fire: bool,
    has_foot_weapon: bool,
    has_selected_weapon: bool,
) -> bool {
    if require_equip_before_fire {
        return false;
    }
    has_foot_weapon || has_selected_weapon
}

/// Pure decision for whether pressing the drive-by aim/attack button (`RB`/`LB`) while empty-handed
/// should auto-draw a weapon. Disabled when `require_equip_before_fire` is `true` so pressing RB
/// never accidentally draws and fires a gun.
pub const fn should_auto_draw_on_driveby_button(
    require_equip_before_fire: bool,
    driveby_button_down: bool,
) -> bool {
    !require_equip_before_fire && driveby_button_down
}

/// Pure decision for whether in-vehicle firing (input bridging + fallback shooting) is allowed.
pub const fn should_allow_vehicle_firing(
    require_equip_before_fire: bool,
    veh_weapon_equipped: bool,
    veh_holster_pending: bool,
    has_held_firearm: bool,
) -> bool {
    if !has_held_firearm {
        return false;
    }
    if !require_equip_before_fire {
        return true;
    }
    veh_weapon_equipped && !veh_holster_pending
}

/// Pure precedence helper combining Launcher TOML settings (`mods/<stem>.toml`) with in-game
/// persisted store values: if the TOML value changed since last launch, TOML wins; otherwise the
/// in-game persisted store value wins.
pub const fn resolve_toml_bool_setting(
    toml_val: Option<bool>,
    last_toml_val: Option<bool>,
    stored_val: Option<bool>,
    default: bool,
) -> bool {
    match (toml_val, last_toml_val) {
        (Some(v), Some(prev)) if v != prev => v,
        (Some(v), None) => v,
        _ => match stored_val {
            Some(s) => s,
            None => match toml_val {
                Some(v) => v,
                None => default,
            },
        },
    }
}

/// Pure decision for whether the drive-by animation borrow hook should be enabled:
/// - Must be enabled and alive.
/// - `held_is_firearm = None` (empty hands): `true`, so the game's own in-vehicle weapon wheel /
///   cycle button and `select_weapon` can draw rifles, shotguns and snipers into the player's hand.
/// - `held_is_firearm = Some(true)`: `true`.
/// - `held_is_firearm = Some(false)` (melee / thrown / tool): `false`, preserving native rules.
pub const fn should_enable_borrow_hook(
    enabled: bool,
    alive: bool,
    held_is_firearm: Option<bool>,
) -> bool {
    if !enabled || !alive {
        return false;
    }
    match held_is_firearm {
        Some(false) => false,
        Some(true) | None => true,
    }
}

/// Pure priority selection for the drive-by weapon to draw when the hand is empty.
pub fn pick_driveby_weapon(
    selected_owned: Option<Weapon>,
    held_on_foot: Option<Weapon>,
    last_held_firearm: Option<Weapon>,
) -> Option<Weapon> {
    selected_owned.or(held_on_foot).or(last_held_firearm)
}

/// Pure release hold-over for the fire trigger so momentary action dropouts don't break auto-fire.
pub const fn fire_hold(down: bool, was_held: bool, last_down_ms: u64, now_ms: u64) -> bool {
    down || (was_held && now_ms.saturating_sub(last_down_ms) <= FIRE_RELEASE_HOLD_MS)
}

/// Pure weapon-group cadence (ms) for bike/seat fallback firing.
/// Matches VIper's exact `WEAPON_GROUPS` strings (`"SMG"`, `"Machine gun"`, `"Rifle"`, `"Shotgun"`,
/// `"Pistol"`, `"Revolver"`, `"Stun gun"`, `"Sniper"`, `"Heavy"`) as well as plural aliases.
pub fn fallback_cooldown_ms(group: &str) -> u64 {
    match group {
        "SMG" | "SMGs" | "Submachine Guns" => 75,
        "Machine gun" | "Machine Guns" => 90,
        "Rifle" | "Rifles" | "Assault Rifles" => 105,
        "Pistol" | "Pistols" | "Revolver" | "Handguns" | "Stun gun" => 220,
        "Shotgun" | "Shotguns" => 480,
        "Sniper" | "Snipers" | "Sniper Rifles" => 850,
        "Heavy" | "Heavy Weapons" => 1000,
        _ => 180,
    }
}

/// Pure weapon-group per-pellet/bullet damage for bike/seat fallback firing.
/// Shotguns fire `SHOTGUN_PELLETS` (7) buckshot pellets per shot (7 * 22 = 154 close-range punch).
pub fn fallback_damage(group: &str) -> i32 {
    match group {
        "SMG" | "SMGs" | "Submachine Guns" => 26,
        "Machine gun" | "Machine Guns" => 34,
        "Rifle" | "Rifles" | "Assault Rifles" => 42,
        "Pistol" | "Pistols" | "Handguns" | "Stun gun" => 35,
        "Revolver" => 65,
        "Shotgun" | "Shotguns" => 22,
        "Sniper" | "Snipers" | "Sniper Rifles" => 120,
        "Heavy" | "Heavy Weapons" => 150,
        _ => 40,
    }
}

/// Pure pellet count per trigger pull for bike/seat fallback firing.
pub fn fallback_pellet_count(group: &str) -> u32 {
    match group {
        "Shotgun" | "Shotguns" => SHOTGUN_PELLETS,
        _ => 1,
    }
}

/// Pure deterministic conical spread `(dx, dy)` in tangent units for shotgun buckshot pellets.
/// Pellet 0 hits dead-center; pellets 1..6 form a jittered hex ring within `SHOTGUN_SPREAD_TAN`.
pub fn shotgun_pellet_offset(pellet_idx: u32, shot_seq: u32) -> (f32, f32) {
    if pellet_idx == 0 {
        return (0.0, 0.0);
    }
    const RING: [(f32, f32); 6] = [
        (1.0, 0.0),
        (0.5, 0.866_025_4),
        (-0.5, 0.866_025_4),
        (-1.0, 0.0),
        (-0.5, -0.866_025_4),
        (0.5, -0.866_025_4),
    ];
    let slot = ((pellet_idx - 1) as usize + (shot_seq as usize % 6)) % 6;
    let (ux, uy) = RING[slot];
    // Vary radial distance between 0.55x and 1.0x of the cone radius per pellet/shot.
    let mix = shot_seq
        .wrapping_mul(2_654_435_761)
        .wrapping_add(pellet_idx.wrapping_mul(374_761_393));
    let frac = ((mix >> 24) as f32) / 255.0;
    let radius = SHOTGUN_SPREAD_TAN * (0.55 + 0.45 * frac);
    (ux * radius, uy * radius)
}

/// Pure decision for whether bike/seat fallback firing should emit a bullet this tick:
/// - Never fires if the trigger is not held.
/// - Never fires if native drive-by fired within `NATIVE_SUPPRESS_MS` (prevents double-shots).
/// - Respects per-weapon `cooldown_ms` between fallback shots.
/// - On a seat/bike where `DriveBy_HasSeatClips` was overridden (`seat_override_active == true`),
///   waits only `OVERRIDE_GRACE_MS` (100ms) for native fire before taking over; otherwise waits
///   `FALLBACK_GRACE_MS` (450ms) so normal cars always let native drive-by fire first.
pub const fn should_fire_fallback(
    fire_held: bool,
    hold_elapsed_ms: u64,
    now_ms: u64,
    last_native_seen_at_ms: u64,
    last_fallback_shot_ms: u64,
    cooldown_ms: u64,
    seat_override_active: bool,
) -> bool {
    if !fire_held {
        return false;
    }
    if last_native_seen_at_ms != 0 && now_ms.saturating_sub(last_native_seen_at_ms) < NATIVE_SUPPRESS_MS {
        return false;
    }
    if last_fallback_shot_ms != 0 && now_ms.saturating_sub(last_fallback_shot_ms) < cooldown_ms {
        return false;
    }
    let grace = if seat_override_active {
        OVERRIDE_GRACE_MS
    } else {
        FALLBACK_GRACE_MS
    };
    hold_elapsed_ms >= grace
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrow_hook_stays_armed_when_empty_handed_or_holding_firearm() {
        // Empty hands in a car must keep the hook armed so cycling weapons or drawing a rifle works.
        assert!(should_enable_borrow_hook(true, true, None));
        // Holding a firearm keeps it armed.
        assert!(should_enable_borrow_hook(true, true, Some(true)));
        // Holding a non-firearm (melee/thrown/tool) keeps the game's native rules.
        assert!(!should_enable_borrow_hook(true, true, Some(false)));
        // Disabled or dead always turns it off.
        assert!(!should_enable_borrow_hook(false, true, None));
        assert!(!should_enable_borrow_hook(false, true, Some(true)));
        assert!(!should_enable_borrow_hook(true, false, None));
        assert!(!should_enable_borrow_hook(true, false, Some(true)));
    }

    #[test]
    fn driveby_weapon_priority_prefers_menu_then_foot_then_last_firearm() {
        let rifle = Weapon::from_hash(0xa13b_cf8e);
        let pistol = Weapon::from_hash(0x7f02_43fe);
        let shotgun = Weapon::from_hash(0x1234_5678);

        assert_eq!(
            pick_driveby_weapon(Some(shotgun), Some(rifle), Some(pistol)),
            Some(shotgun)
        );
        assert_eq!(
            pick_driveby_weapon(None, Some(rifle), Some(pistol)),
            Some(rifle)
        );
        assert_eq!(
            pick_driveby_weapon(None, None, Some(pistol)),
            Some(pistol)
        );
        assert_eq!(pick_driveby_weapon(None, None, None), None);
    }

    #[test]
    fn is_real_weapon_rejects_unarmed_hands_and_zero() {
        assert!(!State::is_real_weapon(UNARMED));
        assert!(!State::is_real_weapon(HANDS));
        assert!(!State::is_real_weapon(Weapon::from_hash(0)));
        assert!(State::is_real_weapon(Weapon::from_hash(0xa13b_cf8e)));
    }

    #[test]
    fn in_vehicle_flags_accepts_seated_and_mounted_bike_flags() {
        assert!(hook::is_in_vehicle_flags(0x20));
        assert!(hook::is_in_vehicle_flags(0x800));
        assert!(hook::is_in_vehicle_flags(0x820));
        assert!(!hook::is_in_vehicle_flags(0));
        assert!(!hook::is_in_vehicle_flags(0x10));
    }

    #[test]
    fn borrow_pistol_key_only_when_native_seat_clips_missing() {
        let sawnoff_key = 0x1234_5678;
        let pistol_key = 0xDF1F_5308;

        // Rifle / sawed-off shotgun without seat clips borrows pistol key.
        assert!(hook::should_borrow_pistol_key(
            true,
            true,
            sawnoff_key,
            false,
            true,
            Some(false)
        ));
        // Already pistol key: no borrow needed.
        assert!(!hook::should_borrow_pistol_key(
            true,
            true,
            pistol_key,
            false,
            true,
            Some(false)
        ));
        // Native clips exist: keep native clips.
        assert!(!hook::should_borrow_pistol_key(
            true,
            true,
            sawnoff_key,
            false,
            true,
            Some(true)
        ));
        // Inside re-entrant check, on foot, NPC, or disabled: never borrow.
        assert!(!hook::should_borrow_pistol_key(
            true,
            true,
            sawnoff_key,
            true,
            true,
            Some(false)
        ));
        assert!(!hook::should_borrow_pistol_key(
            true,
            true,
            sawnoff_key,
            false,
            false,
            Some(false)
        ));
        assert!(!hook::should_borrow_pistol_key(
            true,
            false,
            sawnoff_key,
            false,
            true,
            Some(false)
        ));
        assert!(!hook::should_borrow_pistol_key(
            false,
            true,
            sawnoff_key,
            false,
            true,
            Some(false)
        ));
    }

    #[test]
    fn seat_clips_override_enables_bike_driveby_for_firearms_only_for_player() {
        let sawnoff_key = 0x1234_5678;
        let pistol_key = 0xDF1F_5308;

        // Bike/seat rejected even after pistol borrow (real_result == 0): override to allow drive-by.
        assert!(hook::should_override_seat_clips(
            true,
            true,
            sawnoff_key,
            false,
            true,
            0
        ));
        assert!(hook::should_override_seat_clips(
            true,
            true,
            pistol_key,
            false,
            true,
            0
        ));
        // Already allowed natively (real_result != 0): no override.
        assert!(!hook::should_override_seat_clips(
            true,
            true,
            sawnoff_key,
            false,
            true,
            1
        ));
        // Zero anim key, re-entrant check, on foot, NPC, or disabled: never override.
        assert!(!hook::should_override_seat_clips(
            true, true, 0, false, true, 0
        ));
        assert!(!hook::should_override_seat_clips(
            true,
            true,
            sawnoff_key,
            true,
            true,
            0
        ));
        assert!(!hook::should_override_seat_clips(
            true,
            true,
            sawnoff_key,
            false,
            false,
            0
        ));
        assert!(!hook::should_override_seat_clips(
            true,
            false,
            sawnoff_key,
            false,
            true,
            0
        ));
        assert!(!hook::should_override_seat_clips(
            false,
            true,
            sawnoff_key,
            false,
            true,
            0
        ));
    }

    #[test]
    fn seat_override_active_tracks_current_vehicle_session_only() {
        assert!(!hook::is_seat_override_active(0, 1000));
        assert!(!hook::is_seat_override_active(999, 1000));
        assert!(hook::is_seat_override_active(1000, 1000));
        assert!(hook::is_seat_override_active(1500, 1000));
    }

    #[test]
    fn fallback_firing_never_double_fires_with_native_and_engages_on_bikes() {
        // Not held: never fires.
        assert!(!should_fire_fallback(false, 500, 2000, 0, 0, 240, true));
        // Native drive-by fired 100ms ago: suppressed (no double-shots on cars or native bikes).
        assert!(!should_fire_fallback(true, 500, 2000, 1900, 0, 240, true));
        assert!(!should_fire_fallback(true, 500, 2000, 1900, 0, 240, false));
        // Bike with seat override active: waits 40ms grace, then fires immediately.
        assert!(!should_fire_fallback(true, 30, 2000, 0, 0, 220, true));
        assert!(should_fire_fallback(true, 40, 2000, 0, 0, 220, true));
        // Respects weapon cooldown between consecutive fallback shots.
        assert!(!should_fire_fallback(true, 200, 2200, 0, 2000, 220, true));
        assert!(should_fire_fallback(true, 220, 2220, 0, 2000, 220, true));
        // Car without seat override: waits full 450ms grace so native drive-by always wins first.
        assert!(!should_fire_fallback(true, 300, 2000, 0, 0, 105, false));
        assert!(should_fire_fallback(true, 450, 2000, 0, 0, 105, false));
    }

    #[test]
    fn fire_hold_and_weapon_group_tables_behave_expectedly() {
        assert!(fire_hold(true, false, 1000, 1000));
        assert!(fire_hold(false, true, 1000, 1090));
        assert!(!fire_hold(false, true, 1000, 1091));
        assert!(!fire_hold(false, false, 1000, 1000));

        // Exact VIper WEAPON_GROUPS strings must match (not fall through to default!).
        assert_eq!(fallback_cooldown_ms("SMG"), 75);
        assert_eq!(fallback_cooldown_ms("Machine gun"), 90);
        assert_eq!(fallback_cooldown_ms("Rifle"), 105);
        assert_eq!(fallback_cooldown_ms("Pistol"), 220);
        assert_eq!(fallback_cooldown_ms("Revolver"), 220);
        assert_eq!(fallback_cooldown_ms("Stun gun"), 220);
        assert_eq!(fallback_cooldown_ms("Shotgun"), 480);
        assert_eq!(fallback_cooldown_ms("Sniper"), 850);
        assert_eq!(fallback_cooldown_ms("Heavy"), 1000);

        assert_eq!(fallback_damage("SMG"), 26);
        assert_eq!(fallback_damage("Machine gun"), 34);
        assert_eq!(fallback_damage("Rifle"), 42);
        assert_eq!(fallback_damage("Pistol"), 35);
        assert_eq!(fallback_damage("Revolver"), 65);
        assert_eq!(fallback_damage("Shotgun"), 22);

        assert_eq!(fallback_pellet_count("Shotgun"), SHOTGUN_PELLETS);
        assert_eq!(fallback_pellet_count("Shotguns"), SHOTGUN_PELLETS);
        assert_eq!(fallback_pellet_count("SMG"), 1);
        assert_eq!(fallback_pellet_count("Pistol"), 1);
    }

    #[test]
    fn shotgun_buckshot_spread_has_center_pellet_and_bounded_cone() {
        assert_eq!(shotgun_pellet_offset(0, 0), (0.0, 0.0));
        assert_eq!(shotgun_pellet_offset(0, 42), (0.0, 0.0));
        for p in 1..SHOTGUN_PELLETS {
            let (dx, dy) = shotgun_pellet_offset(p, 7);
            let r2 = dx * dx + dy * dy;
            assert!(r2 > 0.0, "outer pellet {p} must spread off-center");
            assert!(
                r2 <= (SHOTGUN_SPREAD_TAN * SHOTGUN_SPREAD_TAN) + 1e-6,
                "outer pellet {p} exceeded spread cone"
            );
        }
    }

    #[test]
    fn driveby_seat_entry_validation_and_borrowing_rules() {
        // Exact RAGE9 standard seat layout hash (`1470102216` == `0x579F_FAC8`, NOT `0x57A0_02C8`).
        assert_eq!(hook::LAYOUT_HASH_STANDARD_SEAT, 1_470_102_216);
        assert_eq!(hook::LAYOUT_HASH_STANDARD_SEAT, 0x579F_FAC8);

        // Valid driver-enabled drive-by info: non-null, driver-disable bit 0x40 at +0x19 clear,
        // TaskPlayerDriveBy abort flags (+0x18 & 0x0400_0008 != 0x08, +0x1A & 0x40 == 0) clear,
        // non-zero layout ID, non-zero primary MoVE clipset hash.
        assert!(hook::is_valid_driver_driveby_info(0x1000, 0x0000_0000, 0xABCD, 0x1234));
        assert!(hook::is_valid_driver_driveby_info(0x1000, 0x0400_0008, 0xABCD, 0x1234));
        assert!(hook::is_valid_driver_driveby_info(0x1000, 0x0000_BF00, 0xABCD, 0x1234));
        // Invalid: null info, zero layout ID, zero clipset hash, driver-disable (+0x19 & 0x40),
        // or either TaskPlayerDriveBy abort flag (+0x18 & 0x0400_0008 == 0x08, +0x1A & 0x40).
        assert!(!hook::is_valid_driver_driveby_info(0, 0x0000_0000, 0xABCD, 0x1234));
        assert!(!hook::is_valid_driver_driveby_info(0x1000, 0x0000_0000, 0, 0x1234));
        assert!(!hook::is_valid_driver_driveby_info(0x1000, 0x0000_0000, 0xABCD, 0));
        assert!(!hook::is_valid_driver_driveby_info(0x1000, 0x0000_4000, 0xABCD, 0x1234));
        assert!(!hook::is_valid_driver_driveby_info(0x1000, 0x0000_0008, 0xABCD, 0x1234));
        assert!(!hook::is_valid_driver_driveby_info(0x1000, 0x0040_0000, 0xABCD, 0x1234));

        let std_hash = hook::LAYOUT_HASH_STANDARD_SEAT;
        let cached = 0x2000;
        // Bike with missing/driver-disabled entry borrows cached verified entry.
        assert!(hook::should_borrow_driveby_entry(
            true, true, std_hash, true, cached, false, false
        ));
        // Bike with non-null entry whose clip table failed (force_borrow=true) also borrows cached entry.
        assert!(hook::should_borrow_driveby_entry(
            true, true, std_hash, true, cached, true, true
        ));
        // Normal car with valid entry and no force_borrow keeps its own entry untouched.
        assert!(!hook::should_borrow_driveby_entry(
            true, true, std_hash, true, cached, false, true
        ));
        // All three RAGE9 vehicle drive-by layout hashes (`0x1452DD750`) must match.
        assert!(hook::is_vehicle_driveby_layout_hash(hook::LAYOUT_HASH_STANDARD_SEAT));
        assert!(hook::is_vehicle_driveby_layout_hash(hook::LAYOUT_HASH_MODE2_SEAT));
        assert!(hook::is_vehicle_driveby_layout_hash(hook::LAYOUT_HASH_MODE3_SEAT));
        assert!(!hook::is_vehicle_driveby_layout_hash(0x57A0_02C8));
        assert!(hook::should_borrow_driveby_entry(
            true,
            true,
            hook::LAYOUT_HASH_MODE2_SEAT,
            true,
            cached,
            false,
            false
        ));
        assert!(hook::should_borrow_driveby_entry(
            true,
            true,
            hook::LAYOUT_HASH_MODE3_SEAT,
            true,
            cached,
            false,
            false
        ));
        // Wrong layout hash (including the old beta.3 typo 0x57A0_02C8) must never match.
        assert!(!hook::should_borrow_driveby_entry(
            true, true, 0x57A0_02C8, true, cached, true, false
        ));
        // No cached entry yet, NPC, disabled, wrong layout hash, or on foot: never borrow.
        assert!(!hook::should_borrow_driveby_entry(
            true, true, std_hash, true, 0, true, false
        ));
        assert!(!hook::should_borrow_driveby_entry(
            true, false, std_hash, true, cached, true, false
        ));
        assert!(!hook::should_borrow_driveby_entry(
            false, true, std_hash, true, cached, true, false
        ));
        assert!(!hook::should_borrow_driveby_entry(
            true, true, 0x1234, true, cached, true, false
        ));
        assert!(!hook::should_borrow_driveby_entry(
            true, true, std_hash, false, cached, true, false
        ));

        // Canonical user-mode pointer filter (used on the zero-syscall hot path).
        assert!(!hook::is_canonical_user_ptr(0));
        assert!(!hook::is_canonical_user_ptr(0x1000));
        assert!(!hook::is_canonical_user_ptr(0x1_0001));
        assert!(!hook::is_canonical_user_ptr(0xFFFF_8000_0000_0000));
        assert!(hook::is_canonical_user_ptr(0x0000_7FF6_1234_5678));

        // Seat weapon allowlist & Ped_HasUsableDriveByGun unblock gates: player-only, in-vehicle-only.
        assert!(hook::should_override_allowlist(true, true, 0xDF1F_5308, true, 0));
        assert!(!hook::should_override_allowlist(true, true, 0xDF1F_5308, true, 1));
        assert!(!hook::should_override_allowlist(true, false, 0xDF1F_5308, true, 0));
        assert!(!hook::should_override_allowlist(true, true, 0, true, 0));
        assert!(!hook::should_override_allowlist(true, true, 0xDF1F_5308, false, 0));
        assert!(!hook::should_override_allowlist(false, true, 0xDF1F_5308, true, 0));

        assert!(hook::should_unblock_usable_gun(true, true, true, 0));
        assert!(!hook::should_unblock_usable_gun(true, true, true, 1));
        assert!(!hook::should_unblock_usable_gun(true, false, true, 0));
        assert!(!hook::should_unblock_usable_gun(true, true, false, 0));
        assert!(!hook::should_unblock_usable_gun(false, true, true, 0));

        // BuildWeaponAnimQuery [out+0x14] sync & DriveByMoveBuilder 1H gun-anim flag gates.
        assert!(hook::should_sync_query_anim_key(true, true, true, 0x1234_5678));
        assert!(!hook::should_sync_query_anim_key(true, true, true, 0xDF1F_5308));
        assert!(!hook::should_sync_query_anim_key(true, true, false, 0x1234_5678));
        assert!(!hook::should_sync_query_anim_key(true, false, true, 0x1234_5678));
        assert!(!hook::should_sync_query_anim_key(false, true, true, 0x1234_5678));

        assert!(hook::should_force_move_gun_anim(true, 1, true, 0));
        assert!(!hook::should_force_move_gun_anim(true, 1, true, 1));
        assert!(!hook::should_force_move_gun_anim(true, 0, true, 0));
        assert!(!hook::should_force_move_gun_anim(true, 1, false, 0));
        assert!(!hook::should_force_move_gun_anim(false, 1, true, 0));
    }

    #[test]
    fn require_equip_before_fire_prevents_auto_draw_and_accidental_rb_shots() {
        // Default OFF: preserves auto-draw on entry (with foot or menu weapon) and on RB/LB press.
        assert!(should_auto_draw_on_vehicle_entry(false, true, false));
        assert!(should_auto_draw_on_vehicle_entry(false, false, true));
        assert!(!should_auto_draw_on_vehicle_entry(false, false, false));
        assert!(should_auto_draw_on_driveby_button(false, true));
        assert!(!should_auto_draw_on_driveby_button(false, false));
        assert!(should_allow_vehicle_firing(false, false, true, true));
        assert!(!should_allow_vehicle_firing(false, true, false, false));

        // Safety ON: never auto-draw on entry or RB/LB press; must explicitly equip first.
        assert!(!should_auto_draw_on_vehicle_entry(true, true, true));
        assert!(!should_auto_draw_on_driveby_button(true, true));
        // Before equipping or while initial holster is pending: firing is blocked.
        assert!(!should_allow_vehicle_firing(true, false, false, true));
        assert!(!should_allow_vehicle_firing(true, true, true, true));
        // Once explicitly equipped and not holstering, holding a firearm allows firing.
        assert!(should_allow_vehicle_firing(true, true, false, true));
        assert!(!should_allow_vehicle_firing(true, true, false, false));
    }

    #[test]
    fn toml_bool_setting_resolution_honors_launcher_edits_and_ingame_toggles() {
        // Fresh install, nothing set: default.
        assert!(!resolve_toml_bool_setting(None, None, None, false));
        assert!(resolve_toml_bool_setting(None, None, None, true));
        // First time Launcher UI sets true: adopts true even if store had false.
        assert!(resolve_toml_bool_setting(Some(true), None, Some(false), false));
        // Launcher TOML unchanged since last launch, user toggled OFF in-game: store wins.
        assert!(!resolve_toml_bool_setting(Some(true), Some(true), Some(false), false));
        // User later edits Launcher UI from true -> false: TOML change wins.
        assert!(!resolve_toml_bool_setting(Some(false), Some(true), Some(true), false));
        // User later edits Launcher UI from false -> true: TOML change wins.
        assert!(resolve_toml_bool_setting(Some(true), Some(false), Some(false), false));
    }
}
