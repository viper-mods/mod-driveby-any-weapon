//! Drive-By Any Weapon (`viper_driveby_any_weapon` v0.2.2): equip and fire ANY weapon
//! (rifles, shotguns, snipers, launchers, SMGs, pistols) from inside any vehicle in GTA VI,
//! with a bigger, customizable Scaleform aim reticle, configurable controller/mouse fire button
//! (R1/RB + Left Click by default), and a visible 3D gun shooting out the window!
//!
//! How it works:
//! - Resolves GTA VI's native handlers dynamically at runtime:
//!   - `WEAPON::SET_CURRENT_PED_VEHICLE_WEAPON` (`0x3D3C62558A3AA67C`)
//!   - `WEAPON::SET_CURRENT_PED_WEAPON` (`0xAB6883F352096D4D`)
//!   - `MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY` (`0xF485D0741C588BD1`)
//!   - `MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS` (`0x389F90D37989AB34`, fallback)
//!   - `ENTITY::ATTACH_ENTITY_TO_ENTITY` (`0x54F86920946442C7`)
//!   - `ENTITY::DETACH_ENTITY` (`0x4071352C9B321629`)
//!   - `ENTITY::SET_ENTITY_COLLISION` (`0xF6BAC47309907DF6`)
//! - **Customizable Drive-By Aim Reticle**: embeds an AS3 Scaleform vector reticle (`reticle.gfx`)
//!   centered dynamically using the live game UI resolution (`ui_size()`) with X/Y calibration
//!   offsets, configurable size (Small -> XXL), style (Circle + Dot, Circle + Crosshair, Bracket +
//!   Dot), color (White, Cyan, Red, Green, Yellow), and recoil/muzzle flash pulse feedback.
//! - **Controller-Friendly Fire Button**: defaults to `R1 / RB + Left Click` so controller players
//!   never fight `R2 / RT` (accelerate), with options for `L1 / LB + Left Click`, `R1 / RB Only`,
//!   `L1 / LB Only`, and `Game Default (Attack)`.
//! - **Visible 3D Gun Out the Car Window**: resolves the 3D weapon prop model (live right-hand
//!   object via verified `EquipComponent` + cached weapon->model map + loaded fallback pool),
//!   spawns it with collision disabled, attaches it directly to the vehicle at the player's window
//!   (zero lag at any driving speed), smoothly tracks camera yaw & pitch with recoil kick, and
//!   fires raycast-aimed bullets cleanly clear of the vehicle straight into the center reticle.

#![no_std]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

mod probe;

use viper::controls::{self, Control};
use viper::facial::SkeletonBufferView;
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::native_mesh::{ped_skeleton, skeleton_bone_index};
use viper::query::Hits;
use viper::weapons::{HANDS, UNARMED};
use viper::{
    DeathState, Flow, Game, Mod, Model, Movie, MovieArg, Ped, Result, Vec3, Vehicle, Weapon,
    WeaponModel,
};
use viper_rt::command::{self as raw, Args, Handle};
use viper_rt::engine::{self, Pool};
use viper_rt::layout::game as g_layout;
use viper_rt::link::game_addr;
use viper_rt::math;
use viper_rt::sys;
use viper_rt::ui;
use viper_rt::win32;

viper::register!(register);

const MOD_VERSION: &str = "0.2.7";

static RETICLE_GFX: &[u8] = include_bytes!("../movie/reticle.gfx");

// GTA VI native hashes verified in game_scarlett_master.exe (build 1.0.2.1; resolved dynamically at runtime).
const HASH_SET_VEH_WEAPON: u64 = 0x3D3C_6255_8A3A_A67C;
const HASH_SET_PED_WEAPON: u64 = 0xAB68_83F3_5209_6D4D;
const HASH_SHOOT_IGNORE_ENTITY: u64 = 0xF485_D074_1C58_8BD1;
const HASH_SHOOT_BASIC: u64 = 0x389F_90D3_7989_AB34;
const HASH_ATTACH_ENTITY_TO_ENTITY: u64 = 0x54F8_6920_9464_42C7;
const HASH_DETACH_ENTITY: u64 = 0x4071_352C_9B32_1629;
const HASH_SET_ENTITY_COLLISION: u64 = 0xF6BA_C473_0990_7DF6;

// Verified EquipComponent lookup (`EquipComponent* (u32 entityId)`) in game_scarlett_master.exe 1.0.2.1.
const EQUIP_COMPONENT_RVA: u32 = 0x050E_1520;
const EQUIP_COMPONENT_SIG: [u8; 16] = [
    0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D,
    0x00, 0x00, 0x06, 0x00, 0x75, 0x3A, 0x81, 0xE1,
];
const C25_CURRENT_RIGHT: usize = 0x88;

const CTRL_VEH_ATTACK: Control = Control::named("INPUT_VEH_ATTACK");
const CTRL_VEH_ATTACK2: Control = Control::named("INPUT_VEH_ATTACK2");
const CTRL_VEH_PASSENGER_ATTACK: Control = Control::named("INPUT_VEH_PASSENGER_ATTACK");
const CTRL_VEH_GUN_TRIGGER: Control = Control::named("INPUT_VEH_GUN_TRIGGER");
const CTRL_VEH_AIM: Control = Control::named("INPUT_VEH_AIM");
const CTRL_VEH_PASSENGER_AIM: Control = Control::named("INPUT_VEH_PASSENGER_AIM");
const CTRL_FRONTEND_RB: Control = Control::named("INPUT_FRONTEND_RB");
const CTRL_FRONTEND_LB: Control = Control::named("INPUT_FRONTEND_LB");
const CTRL_VEH_BRAKE: Control = Control::named("INPUT_VEH_BRAKE");

/// What the fire check read this tick.
struct FireSeen {
    veh_attack: bool,
    passenger_attack: bool,
    gun_trigger: bool,
    frontend_rb: bool,
    pad_rb: bool,
    /// R2/RT (or W): the gas pedal.
    accelerate: bool,
    veh_aim: bool,
    passenger_aim: bool,
    frontend_lb: bool,
    pad_lb: bool,
    /// L2/LT (or S): brake / reverse.
    brake: bool,
    lmb: bool,
}

impl FireSeen {
    fn bits(&self) -> u32 {
        [
            self.veh_attack,
            self.passenger_attack,
            self.gun_trigger,
            self.frontend_rb,
            self.pad_rb,
            self.accelerate,
            self.veh_aim,
            self.passenger_aim,
            self.frontend_lb,
            self.pad_lb,
            self.brake,
            self.lmb,
        ]
        .iter()
        .enumerate()
        .fold(0, |m, (i, &b)| m | ((b as u32) << i))
    }

    fn describe(&self) -> String {
        let names = [
            "VEH_ATTACK(R1)",
            "VEH_PASSENGER_ATTACK",
            "VEH_GUN_TRIGGER",
            "FRONTEND_RB",
            "xinput_RB",
            "VEH_ACCELERATE(R2)",
            "VEH_AIM(L1)",
            "VEH_PASSENGER_AIM",
            "FRONTEND_LB",
            "xinput_LB",
            "VEH_BRAKE(L2)",
            "left_click",
        ];
        let bits = self.bits();
        let mut out = String::new();
        for (i, n) in names.iter().enumerate() {
            if bits & (1 << i) != 0 {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(n);
            }
        }
        out
    }
}

/// R1 / RB. `VEH_PASSENGER_ATTACK` and `VEH_GUN_TRIGGER` count only while the gas pedal is up:
/// R2 drives `VEH_PASSENGER_ATTACK` together with `VEH_ACCELERATE`, and R2 must never fire here.
fn r1_down(s: &FireSeen) -> bool {
    s.veh_attack || s.frontend_rb || s.pad_rb || (!s.accelerate && (s.passenger_attack || s.gun_trigger))
}

/// L1 / LB. `VEH_PASSENGER_AIM` counts only while the brake is up (L2 drives both).
fn l1_down(s: &FireSeen) -> bool {
    s.veh_aim || s.frontend_lb || s.pad_lb || (!s.brake && s.passenger_aim)
}

const VK_LBUTTON: i32 = 0x01;

const PAGE_MAIN: u32 = 0;
const PAGE_OWNED_GROUPS: u32 = 1;
const PAGE_OWNED_WEAPONS: u32 = 2;
const PAGE_ALL_GROUPS: u32 = 3;
const PAGE_ALL_WEAPONS: u32 = 4;
const PAGE_RETICLE_CAL: u32 = 5;

const ROW_ENABLE: usize = 0;
const ROW_FIRE_BUTTON: usize = 1;
const ROW_NEXT: usize = 2;
const ROW_PREV: usize = 3;
const ROW_OWNED: usize = 4;
const ROW_ALL: usize = 5;
const ROW_SHOW_GUN: usize = 6;
const ROW_SHOW_RETICLE: usize = 7;
const ROW_RETICLE_SIZE: usize = 8;
const ROW_RETICLE_STYLE: usize = 9;
const ROW_RETICLE_COLOR: usize = 10;
const ROW_RETICLE_CAL: usize = 11;
const ROW_INF_AMMO: usize = 12;
const ROW_FIRE_RATE: usize = 13;
const ROW_DAMAGE: usize = 14;

const CAL_ROW_X_DEC: usize = 0;
const CAL_ROW_X_INC: usize = 1;
const CAL_ROW_Y_DEC: usize = 2;
const CAL_ROW_Y_INC: usize = 3;
const CAL_ROW_RESET: usize = 4;

const RETICLE_OFFSET_MIN: i32 = -200;
const RETICLE_OFFSET_MAX: i32 = 200;
const RETICLE_OFFSET_STEP: i32 = 10;

const FIRE_BUTTON_LABELS: &[&str] = &[
    "R1 / RB + Left Click",
    "L1 / LB + Left Click",
    "R1 / RB Only",
    "L1 / LB Only",
    "Game Default (Attack)",
];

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

const FIRE_RATE_LABELS: &[&str] = &["Smart (by weapon)", "Fast (100ms)", "Medium (180ms)", "Heavy (550ms)"];
const FIRE_RATE_MS: &[u64] = &[0, 100, 180, 550];
const DAMAGE_PRESETS: &[i32] = &[50, 100, 200, 500];

// Common GTA weapon prop names checked as fallback if the selected weapon's model isn't cached yet.
const FALLBACK_WEAPON_MODELS: &[&str] = &[
    "w_ar_carbinerifle",
    "w_ar_assaultrifle",
    "w_ar_specialcarbine",
    "w_sb_smg",
    "w_sb_microsmg",
    "w_sg_pumpshotgun",
    "w_pi_pistol",
    "w_pi_combatpistol",
    "w_pi_heavypistol",
    "w_sr_sniperrifle",
];

fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        let c = b.to_ascii_lowercase() as u32;
        h = h.wrapping_add(c);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn plausible(p: usize) -> bool {
    p >= 0x10000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0
}

fn verify_equip_component() -> Option<usize> {
    let addr = game_addr(EQUIP_COMPONENT_RVA);
    let r = sys::query(addr)?;
    if !r.readable() || addr + EQUIP_COMPONENT_SIG.len() > r.base + r.size {
        return None;
    }
    // SAFETY: verified committed and readable via VirtualQuery.
    let bytes: [u8; 16] = unsafe { engine::rd(addr) };
    (bytes == EQUIP_COMPONENT_SIG).then_some(addr)
}

/// Reads the live `CObject` model hash of the gun currently held in `ped`'s right hand.
fn hand_object_model(equip_comp_fn: usize, ped_ptr: usize) -> Option<u64> {
    if equip_comp_fn == 0 || !plausible(ped_ptr) {
        return None;
    }
    // SAFETY: `equip_comp_fn` prologue verified; `ped_ptr` is a live CPed; all pointers checked with `plausible`.
    unsafe {
        let c25_of: extern "C" fn(u32) -> usize = core::mem::transmute(equip_comp_fn);
        let ent_id = engine::rd::<u32>(ped_ptr + g_layout::entity::ID);
        let c25 = c25_of(ent_id);
        let rec = if plausible(c25) {
            engine::rd::<usize>(c25 + C25_CURRENT_RIGHT)
        } else {
            0
        };
        if !plausible(rec) {
            return None;
        }
        let h = engine::rd::<u32>(rec + 0x18);
        let pool = engine::rd::<usize>(game_addr(g_layout::OBJECT_POOL));
        if (h & 0x1FFFF) == 0x1FFFF || !plausible(pool) {
            return None;
        }
        let idx = (h & 0x1FFFF) as usize;
        let flags_arr = engine::rd::<usize>(pool + 40);
        if !plausible(flags_arr) {
            return None;
        }
        let flags = engine::rd::<u32>(flags_arr + 4 * idx);
        if (engine::rd::<u32>(pool + 48) & !flags) != 0 || (flags & 0x7FE_0000) != (h & 0xFFFE_0000)
        {
            return None;
        }
        let base = engine::rd::<usize>(pool);
        let stride = engine::rd::<u32>(pool + 8) as usize;
        if !plausible(base) || stride == 0 {
            return None;
        }
        let obj = base + stride * idx;
        if !plausible(obj) {
            return None;
        }
        let m = engine::model_of(obj);
        (m != 0).then_some(m)
    }
}

/// Checks if a prop model hash is currently loaded in memory and ready for `Game::spawn_object`.
fn is_prop_model_ready(model_hash: u64) -> bool {
    if model_hash == 0 {
        return false;
    }
    engine::lookup_model(model_hash).is_some_and(|info| {
        info.kind != g_layout::archetype::TYPE_PED
            && info.kind != g_layout::archetype::TYPE_VEHICLE
            && (engine::model_loaded(info.id) || engine::object_model_in_use(model_hash).is_some())
    })
}

/// Computes the world-space position of the ped's head bone (`BONE_HEAD`), if available.
fn head_world_pos(me: &Ped<'_>) -> Option<Vec3> {
    let skel = ped_skeleton(me);
    if !plausible(skel) {
        return None;
    }
    let idx = skeleton_bone_index(skel, g_layout::native_mesh::BONE_HEAD)? as usize;
    // SAFETY: `skel` is a live `crSkeleton` returned by `ped_skeleton(me)` and verified plausible.
    let view = unsafe { SkeletonBufferView::from_skeleton(skel)? };
    let obj = view.read_object(view.bone_to_slot(idx)?)?;
    if !obj.trans[0].is_finite() || !obj.trans[1].is_finite() || !obj.trans[2].is_finite() {
        return None;
    }
    let ped_pos = me.position().ok()?;
    let [right, fwd, up] = me.basis().ok()?;
    Some(ped_pos + right * obj.trans[0] + fwd * obj.trans[1] + up * obj.trans[2])
}

struct Natives {
    resolved: bool,
    set_veh_weapon: Option<usize>,
    set_ped_weapon: Option<usize>,
    shoot_ignore: Option<usize>,
    shoot_basic: Option<usize>,
    attach_entity: Option<usize>,
    detach_entity: Option<usize>,
    set_collision: Option<usize>,
    equip_comp_fn: usize,
}

impl Natives {
    const fn new() -> Self {
        Self {
            resolved: false,
            set_veh_weapon: None,
            set_ped_weapon: None,
            shoot_ignore: None,
            shoot_basic: None,
            attach_entity: None,
            detach_entity: None,
            set_collision: None,
            equip_comp_fn: 0,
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
        self.set_veh_weapon = find(HASH_SET_VEH_WEAPON);
        self.set_ped_weapon = find(HASH_SET_PED_WEAPON);
        self.shoot_ignore = find(HASH_SHOOT_IGNORE_ENTITY);
        self.shoot_basic = find(HASH_SHOOT_BASIC);
        self.attach_entity = find(HASH_ATTACH_ENTITY_TO_ENTITY);
        self.detach_entity = find(HASH_DETACH_ENTITY);
        self.set_collision = find(HASH_SET_ENTITY_COLLISION);
        self.equip_comp_fn = verify_equip_component().unwrap_or(0);
        viper::log!(
            "driveby-any-weapon v{MOD_VERSION}: resolved set_veh={} set_ped={} shoot_ignore={} shoot_basic={} attach={} detach={} collision={} equip_comp={}",
            self.set_veh_weapon.is_some(),
            self.set_ped_weapon.is_some(),
            self.shoot_ignore.is_some(),
            self.shoot_basic.is_some(),
            self.attach_entity.is_some(),
            self.detach_entity.is_some(),
            self.set_collision.is_some(),
            self.equip_comp_fn != 0
        );
    }

    fn equip_in_vehicle(&mut self, ped: Handle, weapon_hash: u32) {
        self.ensure();
        if let Some(handler) = self.set_veh_weapon {
            let mut a = Args::new();
            // WEAPON::SET_CURRENT_PED_VEHICLE_WEAPON (3 slots, 1 ret): (Ped:2, Hash:1) -> BOOL
            a.handle(ped).u32(weapon_hash);
            // SAFETY: handler resolved by hash; 3-slot layout matches natives.json.
            unsafe { raw::invoke(handler, &a, 1) };
        }
        if let Some(handler) = self.set_ped_weapon {
            let mut a = Args::new();
            // WEAPON::SET_CURRENT_PED_WEAPON (8 slots, 0 ret):
            // (Ped:2, Hash:1, equipNow:1, attachPoint:1, p4:1, p5:1, i6:1)
            a.handle(ped)
                .u32(weapon_hash)
                .bool(true)
                .i32(0)
                .bool(false)
                .bool(false)
                .i32(0);
            // SAFETY: handler resolved by hash; 8-slot layout matches natives.json.
            unsafe { raw::invoke(handler, &a, 0) };
        }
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
            // SAFETY: handler resolved by hash; 16-slot layout matches natives.json.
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
            // SAFETY: handler resolved by hash; 12-slot layout matches natives.json.
            unsafe { raw::invoke(handler, &a, 0) };
            return true;
        }
        false
    }

    fn set_entity_collision(&mut self, ent: Handle, enabled: bool) {
        self.ensure();
        if let Some(handler) = self.set_collision {
            let mut a = Args::new();
            a.handle(ent).bool(enabled).bool(false).bool(false);
            // SAFETY: verified SET_ENTITY_COLLISION (0xF6BA_C473_0990_7DF6) handler.
            unsafe { raw::invoke(handler, &a, 0) };
        }
    }

    fn attach_to_entity(
        &mut self,
        entity: Handle,
        target: Handle,
        bone_idx: i32,
        pos_offset: Vec3,
        rot_deg: Vec3,
    ) -> bool {
        self.ensure();
        let Some(handler) = self.attach_entity else {
            return false;
        };
        let mut a = Args::new();
        // ENTITY::ATTACH_ENTITY_TO_ENTITY (14 slots, 0 ret; verified at 0x143c05b90):
        // (entity1:2, entity2:2, boneIndex:1, pos:2, rotDeg:2,
        //  useSoftPinning:1, collision:1, isPed:1, fixedRot:1, rotationOrder:1)
        a.handle(entity)
            .handle(target)
            .i32(bone_idx)
            .vec3(pos_offset)
            .vec3(rot_deg)
            .bool(false) // useSoftPinning = false
            .bool(false) // collision = false
            .bool(false) // isPed = false
            .bool(true)  // fixedRot = true
            .i32(2);     // rotationOrder = 2 (YXZ)
        // SAFETY: verified ATTACH_ENTITY_TO_ENTITY (0x54F8_6920_9464_42C7) 14-slot layout.
        unsafe { raw::invoke(handler, &a, 0) };
        true
    }

    fn detach_entity(&mut self, ent: Handle) {
        self.ensure();
        if let Some(handler) = self.detach_entity {
            let mut a = Args::new();
            a.handle(ent).bool(false).bool(false);
            // SAFETY: verified DETACH_ENTITY (0x4071_352C_9B32_1629) handler.
            unsafe { raw::invoke(handler, &a, 0) };
        }
    }
}

#[derive(Clone, Copy)]
struct WindowProp {
    ptr: usize,
    slot: u32,
    handle: Handle,
    model_hash: u64,
    veh_ptr: usize,
    veh_slot: u32,
    ped_ptr: usize,
    ped_slot: u32,
}

impl WindowProp {
    fn is_alive(&self) -> bool {
        Pool::Objects.slot_of(self.ptr) == Some(self.slot)
    }
}

struct State {
    enabled: bool,
    fire_button_idx: usize,
    show_gun: bool,
    show_reticle: bool,
    reticle_size_idx: usize,
    reticle_style_idx: usize,
    reticle_color_idx: usize,
    reticle_offset_x: i32,
    reticle_offset_y: i32,
    last_ui_size: (f32, f32),
    reticle_dirty: bool,
    reticle_movie: Option<Movie>,
    inf_ammo: bool,
    selected_weapon: Option<Weapon>,
    last_held_weapon: Option<Weapon>,
    fallback_owned_weapon: Option<Weapon>,
    fire_rate_idx: usize,
    damage_idx: usize,
    last_custom_shot_ms: u64,
    last_native_fired_ms: u32,
    last_native_seen_at_ms: u64,
    was_in_vehicle: bool,
    menu_open: bool,
    logged_first_shot: bool,
    /// Last time (ms) the selected fire button read as down (see [`State::is_fire_held`]).
    fire_last_down_ms: u64,
    fire_latched: bool,
    /// Last [`FireSeen::bits`] logged.
    fire_seen_sig: core::cell::Cell<u32>,
    /// Shots in the current hold, for a one-time "automatic fire works" log line.
    burst_shots: u32,
    logged_auto_burst: bool,
    window_prop: Option<WindowProp>,
    weapon_model_cache: BTreeMap<u32, u64>,
    natives: Natives,
    catalog: Vec<WeaponModel>,
    open_groups: Vec<String>,
    open_weapons: Vec<WeaponModel>,
}

impl State {
    fn new() -> Self {
        Self {
            enabled: true,
            fire_button_idx: 0, // R1 / RB + Left Click
            show_gun: true,
            show_reticle: true,
            reticle_size_idx: 2,  // Large (36px)
            reticle_style_idx: 0, // Circle + Dot
            reticle_color_idx: 0, // White
            reticle_offset_x: 0,
            reticle_offset_y: 0,
            last_ui_size: (0.0, 0.0),
            reticle_dirty: true,
            reticle_movie: None,
            inf_ammo: true,
            selected_weapon: None,
            last_held_weapon: None,
            fallback_owned_weapon: None,
            fire_rate_idx: 0, // Smart
            damage_idx: 1,    // 100
            last_custom_shot_ms: 0,
            last_native_fired_ms: 0,
            last_native_seen_at_ms: 0,
            was_in_vehicle: false,
            menu_open: false,
            logged_first_shot: false,
            fire_last_down_ms: 0,
            fire_seen_sig: core::cell::Cell::new(0),
            fire_latched: false,
            burst_shots: 0,
            logged_auto_burst: false,
            window_prop: None,
            weapon_model_cache: BTreeMap::new(),
            natives: Natives::new(),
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

    fn damage(&self) -> i32 {
        DAMAGE_PRESETS[self.damage_idx % DAMAGE_PRESETS.len()]
    }

    fn smart_cooldown_ms(&self, w: Weapon) -> u64 {
        let override_ms = FIRE_RATE_MS[self.fire_rate_idx % FIRE_RATE_MS.len()];
        if override_ms > 0 {
            return override_ms;
        }
        let grp = self
            .find_model(w)
            .map(|m| Self::group_of(m).to_ascii_lowercase())
            .unwrap_or_default();
        if grp.contains("heavy") || grp.contains("launcher") || grp.contains("rocket") {
            1000
        } else if grp.contains("sniper") {
            750
        } else if grp.contains("shotgun") {
            500
        } else if grp.contains("smg") || grp.contains("mg") || grp.contains("rifle") {
            120
        } else {
            220
        }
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
            if me.has_weapon(w).unwrap_or(false) {
                let _ = me.select_weapon(w);
            }
            if me.vehicle().ok().flatten().is_some() {
                if let Ok(h) = me.entity().handle() {
                    self.natives.equip_in_vehicle(h, w.hash());
                }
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

    // --- Visible 3D window gun prop management --------------------------------------------------

    fn despawn_prop(&mut self, g: Option<&Game<'_>>, reason: &str) {
        let Some(prop) = self.window_prop.take() else {
            return;
        };
        if prop.is_alive() {
            self.natives.detach_entity(prop.handle);
            let deleted = g
                .and_then(|game| game.entity_from_handle(prop.handle).ok())
                .is_some_and(|ent| ent.delete().is_ok());
            if !deleted && prop.is_alive() {
                // SAFETY: verified live in Pool::Objects with matching generation slot.
                unsafe { engine::delete_object(prop.ptr) };
            }
            viper::log!(
                "driveby-any-weapon: removed window gun prop model={:#x} ({reason})",
                prop.model_hash
            );
        }
    }

    /// Passively observes the player's currently held weapon object model so any weapon held on
    /// foot or in a vehicle is remembered for 3D drive-by rendering.
    fn observe_hand_model(&mut self, me: &Ped<'_>) -> Option<u64> {
        let ped_ptr = me.entity().address();
        let hand_model = hand_object_model(self.natives.equip_comp_fn, ped_ptr)?;
        if let Ok(Some(held)) = me.weapon_in_hand() {
            self.weapon_model_cache.insert(held.hash(), hand_model);
        }
        Some(hand_model)
    }

    /// Resolves a loaded 3D weapon prop model hash for `weapon`, falling back gracefully if the
    /// exact weapon drawable hasn't been streamed in yet.
    fn resolve_window_gun_model(
        &mut self,
        weapon: Option<Weapon>,
        hand_model: Option<u64>,
    ) -> Option<u64> {
        // 1. Exact cached model for the selected weapon (if currently loaded).
        if let Some(w) = weapon {
            if let Some(&cached) = self.weapon_model_cache.get(&w.hash()) {
                if is_prop_model_ready(cached) {
                    return Some(cached);
                }
            }
        }
        // 2. Currently drawn weapon in the player's hand (guaranteed loaded).
        if let Some(m) = hand_model {
            if is_prop_model_ready(m) {
                return Some(m);
            }
        }
        // 3. Any previously seen weapon model that is currently loaded in memory.
        for &m in self.weapon_model_cache.values() {
            if is_prop_model_ready(m) {
                return Some(m);
            }
        }
        // 4. Fallback to any loaded standard GTA weapon prop model.
        for &name in FALLBACK_WEAPON_MODELS {
            let h = joaat(name) as u64;
            if is_prop_model_ready(h) {
                return Some(h);
            }
        }
        None
    }

    /// Computes the window gun prop's local position and Euler rotation (YXZ degrees) relative to
    /// the vehicle, smoothly tracking the camera aim direction with recoil kick.
    fn compute_window_pose(
        &self,
        me: &Ped<'_>,
        veh: &Vehicle<'_>,
        cam_fwd: Vec3,
        now: u64,
    ) -> Option<(Vec3, Vec3)> {
        let veh_pos = veh.position().ok()?;
        let [veh_right, veh_fwd, veh_up] = veh.basis().ok()?;
        let ped_pos = me.position().ok()?;
        let delta = ped_pos - veh_pos;
        let seat_local = Vec3::new(
            delta.dot(veh_right),
            delta.dot(veh_fwd),
            delta.dot(veh_up),
        );

        let mut shoulder_z = if let Some(head_pos) = head_world_pos(me) {
            (head_pos - veh_pos).dot(veh_up) - 0.14
        } else {
            seat_local.z + 0.50
        };

        let raw_aim = Vec3::new(
            cam_fwd.dot(veh_right),
            cam_fwd.dot(veh_fwd),
            cam_fwd.dot(veh_up),
        );
        let aim_len = raw_aim.length();
        if aim_len < 1e-4 {
            return None;
        }
        let aim_local = raw_aim * (1.0 / aim_len);

        // Anchor outside the player's side window (left for driver, right for passenger, dynamic for bikes).
        let base_x = if seat_local.x < -0.15 {
            if aim_local.x > 0.35 {
                shoulder_z += (aim_local.x - 0.35) * 0.32;
            }
            seat_local.x - 0.36
        } else if seat_local.x > 0.15 {
            if aim_local.x < -0.35 {
                shoulder_z += (-0.35 - aim_local.x) * 0.32;
            }
            seat_local.x + 0.36
        } else if aim_local.x >= 0.0 {
            0.32
        } else {
            -0.32
        };

        // Subtle backward recoil kick for 120ms after firing.
        let since_shot = now.saturating_sub(self.last_custom_shot_ms);
        let recoil_back = if since_shot < 120 {
            0.07 * (1.0 - (since_shot as f32 / 120.0))
        } else {
            0.0
        };

        let local_pos = Vec3::new(base_x, seat_local.y + 0.14, shoulder_z)
            + aim_local * (0.22 - recoil_back);

        // Weapon models have their barrel along local +X and sights along +Z.
        // `look_rotation` gives yaw=0 for +Y, so adding +90 deg aligns local +X with `aim_local`,
        // and `roll = -pitch` tilts local +X up/down along `aim_local.z` while keeping sights upright.
        let look = math::look_rotation(Vec3::ZERO, aim_local);
        let yaw_deg = look.yaw.to_degrees() + 90.0;
        let roll_deg = -look.pitch.to_degrees();
        let rot_deg = Vec3::new(0.0, roll_deg, yaw_deg);

        Some((local_pos, rot_deg))
    }

    fn sync_window_prop(
        &mut self,
        g: &Game<'_>,
        me: &Ped<'_>,
        veh: &Vehicle<'_>,
        weapon: Option<Weapon>,
        hand_model: Option<u64>,
        cam_fwd: Vec3,
        now: u64,
    ) {
        if !self.enabled || !self.show_gun {
            self.despawn_prop(Some(g), "disabled");
            return;
        }
        let Some(desired_model) = self.resolve_window_gun_model(weapon, hand_model) else {
            self.despawn_prop(Some(g), "no_model_ready");
            return;
        };
        let Some((local_pos, rot_deg)) = self.compute_window_pose(me, veh, cam_fwd, now) else {
            return;
        };

        let ped_ent = me.entity();
        let veh_ent = veh.entity();
        let ped_ptr = ped_ent.address();
        let ped_slot = ped_ent.slot();
        let veh_ptr = veh_ent.address();
        let veh_slot = veh_ent.slot();
        let Ok(veh_h) = veh_ent.handle() else { return };

        // Update existing prop attachment in-place if alive and matching vehicle/ped/model.
        if let Some(prop) = self.window_prop {
            if prop.is_alive()
                && prop.model_hash == desired_model
                && prop.veh_ptr == veh_ptr
                && prop.veh_slot == veh_slot
                && prop.ped_ptr == ped_ptr
                && prop.ped_slot == ped_slot
            {
                self.natives
                    .attach_to_entity(prop.handle, veh_h, 0, local_pos, rot_deg);
                return;
            }
            self.despawn_prop(Some(g), "weapon_or_vehicle_changed");
        }

        let Ok(spawn_pos) = me.position() else { return };
        let heading = veh.heading().unwrap_or(0.0);
        let Ok(obj) = g.spawn_object(Model::from_hash(desired_model), spawn_pos, heading) else {
            return;
        };
        let Ok(obj_h) = obj.handle() else {
            let _ = obj.delete();
            return;
        };

        self.natives.set_entity_collision(obj_h, false);
        if !self
            .natives
            .attach_to_entity(obj_h, veh_h, 0, local_pos, rot_deg)
        {
            let _ = obj.delete();
            return;
        }

        self.window_prop = Some(WindowProp {
            ptr: obj.address(),
            slot: obj.slot(),
            handle: obj_h,
            model_hash: desired_model,
            veh_ptr,
            veh_slot,
            ped_ptr,
            ped_slot,
        });
        viper::log!(
            "driveby-any-weapon: attached window gun prop model={:#x}",
            desired_model
        );
    }

    // --- Main tick & firing helpers -------------------------------------------------------------

    fn is_real_weapon(w: Weapon) -> bool {
        w != UNARMED && w != HANDS && w.hash() != 0
    }

    fn resolve_active_weapon(&mut self, g: &Game<'_>, me: &Ped<'_>) -> Option<Weapon> {
        if let Some(w) = self.selected_weapon.filter(|&w| Self::is_real_weapon(w)) {
            return Some(w);
        }
        if let Ok(Some(w)) = me.weapon_in_hand() {
            if Self::is_real_weapon(w) {
                self.last_held_weapon = Some(w);
                return Some(w);
            }
        }
        if let Some(w) = self.last_held_weapon.filter(|&w| Self::is_real_weapon(w)) {
            return Some(w);
        }
        if let Some(w) = self.fallback_owned_weapon.filter(|&w| Self::is_real_weapon(w)) {
            if me.has_weapon(w).unwrap_or(false) {
                return Some(w);
            }
            self.fallback_owned_weapon = None;
        }
        let owned = self.owned_weapons(g);
        let picked = owned
            .into_iter()
            .map(|m| m.weapon)
            .find(|&w| Self::is_real_weapon(w));
        self.fallback_owned_weapon = picked;
        picked
    }

    /// Whether the selected fire button is down right now.
    ///
    /// Measured on a pad that reaches the game through the runtime (as a native DualSense does,
    /// which never shows up in XInput), driver seat: R1/RB = `INPUT_VEH_ATTACK`, L1/LB =
    /// `INPUT_VEH_AIM`, R2/RT = `INPUT_VEH_ACCELERATE` + `INPUT_VEH_PASSENGER_ATTACK`, L2/LT =
    /// `INPUT_VEH_BRAKE` + `INPUT_VEH_PASSENGER_AIM`. Up to 0.2.4 R1 also counted
    /// `VEH_PASSENGER_ATTACK`, so the accelerator fired the gun in the R1 modes. The "passenger"
    /// actions now count only while the matching pedal action is up (see [`r1_down`]).
    fn fire_button_down(&self, g: &Game<'_>) -> bool {
        let lmb = win32::focused_window().is_some() && win32::async_key_down(VK_LBUTTON);
        let pad = viper::pad::read_game_pad(sys::now_ms());
        let seen = FireSeen {
            veh_attack: controls::pressed(g, CTRL_VEH_ATTACK),
            passenger_attack: controls::pressed(g, CTRL_VEH_PASSENGER_ATTACK),
            gun_trigger: controls::pressed(g, CTRL_VEH_GUN_TRIGGER),
            frontend_rb: controls::pressed(g, CTRL_FRONTEND_RB),
            pad_rb: pad.is_button_down(viper::PadButton::Rb),
            accelerate: controls::pressed(g, controls::VEH_ACCELERATE)
                || controls::value(g, controls::VEH_ACCELERATE) > 0.05,
            veh_aim: controls::pressed(g, CTRL_VEH_AIM),
            passenger_aim: controls::pressed(g, CTRL_VEH_PASSENGER_AIM),
            frontend_lb: controls::pressed(g, CTRL_FRONTEND_LB),
            pad_lb: pad.is_button_down(viper::PadButton::Lb),
            brake: controls::pressed(g, CTRL_VEH_BRAKE)
                || controls::value(g, CTRL_VEH_BRAKE) > 0.05,
            lmb,
        };
        let idx = self.fire_button_idx % FIRE_BUTTON_LABELS.len();
        let down = match idx {
            // 0: R1 / RB + Left Click (default: never fights the R2/RT gas pedal)
            0 => r1_down(&seen) || lmb,
            // 1: L1 / LB + Left Click
            1 => l1_down(&seen) || lmb,
            // 2: R1 / RB Only
            2 => r1_down(&seen),
            // 3: L1 / LB Only
            3 => l1_down(&seen),
            // 4: Game Default (Attack)
            _ => {
                seen.veh_attack
                    || seen.passenger_attack
                    || seen.gun_trigger
                    || controls::pressed(g, CTRL_VEH_ATTACK2)
                    || controls::pressed(g, controls::ATTACK)
            }
        };
        // One line per change of what the fire check sees (press and release), so a log shows
        // which game action a button drove and whether it fired.
        let sig = seen.bits();
        if sig != self.fire_seen_sig.get() {
            self.fire_seen_sig.set(sig);
            if sig != 0 {
                viper::log!(
                    "driveby-any-weapon v{MOD_VERSION}: buttons seen ({}) -> {} (fire button {})",
                    seen.describe(),
                    if down { "fire" } else { "no fire" },
                    FIRE_BUTTON_LABELS[idx]
                );
            }
        }
        down
    }

    /// Whether the fire button is held, with a short release hold-over: the game's action reads
    /// can drop out for a tick while the button is still held (the game consumes the press for
    /// its own drive-by, or a read lands between input updates), which turned a held trigger
    /// into one shot. Holding now fires continuously at the weapon's rate (automatic fire).
    fn is_fire_held(&mut self, g: &Game<'_>) -> bool {
        if self.menu_open {
            self.fire_latched = false;
            return false;
        }
        let now = sys::now_ms();
        let down = self.fire_button_down(g);
        if down {
            self.fire_last_down_ms = now;
        }
        self.fire_latched = fire_hold(down, self.fire_latched, self.fire_last_down_ms, now);
        self.fire_latched
    }

    /// Computes a clean muzzle origin outside the vehicle's collision and the exact 3D world point
    /// under the screen-center reticle (via synchronous raycast ignoring the player's vehicle).
    fn compute_muzzle_and_target(
        &self,
        g: &Game<'_>,
        me: &Ped<'_>,
        veh: &Vehicle<'_>,
        cam_pos: Vec3,
        cam_fwd: Vec3,
    ) -> Option<(Vec3, Vec3)> {
        let ray_from = cam_pos + cam_fwd * 1.5;
        let ray_to = cam_pos + cam_fwd * 250.0;
        let veh_ent = veh.entity();
        let target = g
            .raycast(ray_from, ray_to, Hits::EVERYTHING, Some(&veh_ent))
            .ok()
            .flatten()
            .filter(|hit| hit.position.distance(cam_pos) > 3.5)
            .map(|hit| hit.position)
            .unwrap_or(ray_to);

        let veh_pos = veh.position().ok()?;
        let [veh_right, veh_fwd, veh_up] = veh.basis().ok()?;
        let ped_pos = me.position().ok()?;
        let delta = ped_pos - veh_pos;
        let seat_local = Vec3::new(
            delta.dot(veh_right),
            delta.dot(veh_fwd),
            delta.dot(veh_up),
        );
        let head_z = if let Some(head_pos) = head_world_pos(me) {
            (head_pos - veh_pos).dot(veh_up)
        } else {
            seat_local.z + 0.65
        };

        let aim_local = Vec3::new(
            cam_fwd.dot(veh_right),
            cam_fwd.dot(veh_fwd),
            cam_fwd.dot(veh_up),
        );
        let aiming_across = (seat_local.x < -0.15 && aim_local.x > 0.25)
            || (seat_local.x > 0.15 && aim_local.x < -0.25);

        let base_origin = if aiming_across {
            // Aiming across the cabin: clear the roof so bullets never hit the car's interior/pillars.
            veh_pos
                + veh_right * seat_local.x
                + veh_fwd * seat_local.y
                + veh_up * (head_z + 0.52)
        } else if let Some(prop_pos) = self
            .window_prop
            .filter(|p| p.is_alive())
            .and_then(|p| g.entity_from_handle(p.handle).ok())
            .and_then(|e| e.position().ok())
        {
            prop_pos
        } else {
            let side_x = if seat_local.x < -0.15 {
                seat_local.x - 0.58
            } else if seat_local.x > 0.15 {
                seat_local.x + 0.58
            } else if aim_local.x >= 0.0 {
                0.55
            } else {
                -0.55
            };
            veh_pos
                + veh_right * side_x
                + veh_fwd * (seat_local.y + 0.14)
                + veh_up * (head_z - 0.08)
        };

        let to_target = target - base_origin;
        let dist = to_target.length();
        let shot_dir = if dist > 1e-3 {
            to_target * (1.0 / dist)
        } else {
            cam_fwd
        };
        let push = if aiming_across { 0.65 } else { 0.55 };
        let muzzle = base_origin + shot_dir * push;

        Some((muzzle, target))
    }

    fn tick(&mut self, g: &Game<'_>) {
        self.natives.ensure();

        let Ok(me) = g.player() else {
            self.was_in_vehicle = false;
            self.despawn_prop(Some(g), "no_player");
            self.sync_reticle(g, false);
            return;
        };

        // Always cache the player's currently held weapon & 3D model (on foot or in vehicle)
        // so holstering a rifle/shotgun upon entering a car never leaves `active_weapon` empty.
        let hand_model = self.observe_hand_model(&me);
        if let Ok(Some(held)) = me.weapon_in_hand() {
            if Self::is_real_weapon(held) {
                self.last_held_weapon = Some(held);
            }
        }

        let alive = me.death_state().ok() == Some(DeathState::Alive);
        let cutscene = g.cutscene_active();

        if !self.enabled || !alive || cutscene {
            self.was_in_vehicle = false;
            self.despawn_prop(
                Some(g),
                if !self.enabled {
                    "disabled"
                } else if cutscene {
                    "cutscene"
                } else {
                    "not_alive"
                },
            );
            self.sync_reticle(g, false);
            return;
        }

        let Ok(Some(veh)) = me.vehicle() else {
            self.was_in_vehicle = false;
            self.despawn_prop(Some(g), "exited_vehicle");
            self.sync_reticle(g, false);
            return;
        };

        let now = viper_rt::sys::now_ms();

        // Track native firing so we don't double-fire when using Game Default (Attack).
        let native_fired = me.last_fired_ms().unwrap_or(0);
        if native_fired != 0 && native_fired != self.last_native_fired_ms {
            self.last_native_fired_ms = native_fired;
            self.last_native_seen_at_ms = now;
            self.pulse_reticle(g);
        }

        // Just entered a vehicle: re-equip selected driveby weapon if any.
        if !self.was_in_vehicle {
            self.was_in_vehicle = true;
            if let Some(w) = self.selected_weapon {
                if let Ok(h) = me.entity().handle() {
                    self.natives.equip_in_vehicle(h, w.hash());
                }
            }
        }

        // Show & sync the customizable Scaleform aim reticle while inside a vehicle.
        self.sync_reticle(g, self.show_reticle);

        let cam = g.gameplay_camera();
        let [_cam_right, cam_fwd, _cam_up] = math::basis_of(cam.rotation);

        let active_weapon = self.resolve_active_weapon(g, &me);

        // Spawn/update the visible 3D gun prop sticking out the car window.
        self.sync_window_prop(g, &me, &veh, active_weapon, hand_model, cam_fwd, now);

        if !self.is_fire_held(g) {
            self.burst_shots = 0;
            return;
        }

        // In Game Default mode, if vanilla drive-by fired within the last 200ms, let it handle it.
        if self.fire_button_idx % FIRE_BUTTON_LABELS.len() == 4
            && now.saturating_sub(self.last_native_seen_at_ms) < 200
        {
            return;
        }

        let Some(weapon) = active_weapon else {
            return;
        };

        let cooldown = self.smart_cooldown_ms(weapon);
        if now.saturating_sub(self.last_custom_shot_ms) < cooldown {
            return;
        }

        // Optional ammo check & deduction when infinite ammo is OFF.
        if !self.inf_ammo && me.has_weapon(weapon).unwrap_or(false) {
            if let Ok(ammo) = me.ammo(weapon) {
                if ammo == 0 {
                    return;
                }
                let _ = me.set_ammo(weapon, ammo.saturating_sub(1));
            }
        }

        let Ok(owner) = me.entity().handle() else { return };
        let ignore_veh = veh.entity().handle().unwrap_or(owner);

        let Some((muzzle, target)) =
            self.compute_muzzle_and_target(g, &me, &veh, cam.position, cam_fwd)
        else {
            return;
        };

        if self.natives.shoot_bullet(
            muzzle,
            target,
            self.damage(),
            weapon.hash(),
            owner,
            ignore_veh,
        ) {
            self.last_custom_shot_ms = now;
            self.pulse_reticle(g);
            self.burst_shots = self.burst_shots.saturating_add(1);
            if self.burst_shots == 3 && !self.logged_auto_burst {
                self.logged_auto_burst = true;
                viper::log!(
                    "driveby-any-weapon v{MOD_VERSION}: automatic fire, 3 shots in one hold ({}ms apart)",
                    cooldown
                );
            }
            if !self.logged_first_shot {
                self.logged_first_shot = true;
                viper::log!(
                    "driveby-any-weapon v{MOD_VERSION}: fired weapon={:#010x} btn={} dist={:.1}m ui={}x{}",
                    weapon.hash(),
                    FIRE_BUTTON_LABELS[self.fire_button_idx % FIRE_BUTTON_LABELS.len()],
                    muzzle.distance(target),
                    self.last_ui_size.0 as i32,
                    self.last_ui_size.1 as i32
                );
            }
        }
    }
}

/// Fire is released only after the button has read as up for [`FIRE_RELEASE_HOLD_MS`].
const FIRE_RELEASE_HOLD_MS: u64 = 90;

fn fire_hold(down: bool, was_held: bool, last_down_ms: u64, now_ms: u64) -> bool {
    down || (was_held && now_ms.saturating_sub(last_down_ms) <= FIRE_RELEASE_HOLD_MS)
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
        let fire_btn_label = FIRE_BUTTON_LABELS[st.fire_button_idx % FIRE_BUTTON_LABELS.len()];
        let size_label = RETICLE_SIZE_LABELS[st.reticle_size_idx % RETICLE_SIZE_LABELS.len()];
        let style_label = RETICLE_STYLE_LABELS[st.reticle_style_idx % RETICLE_STYLE_LABELS.len()];
        let color_label = RETICLE_COLOR_LABELS[st.reticle_color_idx % RETICLE_COLOR_LABELS.len()];
        let cal_label = format!("X:{:+} Y:{:+}", st.reticle_offset_x, st.reticle_offset_y);
        let rate_label = FIRE_RATE_LABELS[st.fire_rate_idx % FIRE_RATE_LABELS.len()];

        let rows = alloc::vec![
            Row::toggle("Drive-By Any Weapon", st.enabled)
                .description("Allow equipping & firing rifles, shotguns, snipers, launchers in vehicles"),
            Row::action("Drive-By Fire Button")
                .detail(fire_btn_label)
                .description("Choose shoot button in vehicles (R1/RB + Left Click avoids R2/RT gas pedal)"),
            Row::action("Next Owned Drive-By Weapon")
                .description("Cycles forward through all weapons in your inventory"),
            Row::action("Previous Owned Drive-By Weapon")
                .description("Cycles backward through all weapons in your inventory"),
            Row::submenu("Select Owned Weapon")
                .detail(cur_label.clone())
                .description("Pick any weapon you currently own for vehicle drive-bys"),
            Row::submenu("Select Any Catalog Weapon")
                .description("Pick any GTA VI weapon (grants it with ammo if unowned)"),
            Row::toggle("Show Gun Out Window", st.show_gun)
                .description("Visibly aim the 3D weapon prop out your car window and shoot from its barrel"),
            Row::toggle("Show Aim Reticle", st.show_reticle)
                .description("Draw a high-visibility drive-by aiming circle at the center of the screen"),
            Row::action("Reticle Size")
                .detail(size_label)
                .description("Cycle drive-by reticle circle radius (Small 16px up to XXL 68px)"),
            Row::action("Reticle Style")
                .detail(style_label)
                .description("Cycle reticle shape: Circle + Dot, Circle + Crosshair, or Bracket + Dot"),
            Row::action("Reticle Color")
                .detail(color_label)
                .description("Cycle reticle color: White, Cyan, Red, Green, or Yellow"),
            Row::submenu("Reticle Calibration (X / Y)")
                .detail(cal_label)
                .description("Fine-tune reticle X/Y position (-200..+200px in 10px steps) or reset to center"),
            Row::toggle("Infinite Drive-By Ammo", st.inf_ammo)
                .description("Do not consume inventory ammo when firing non-driveby weapons from vehicles"),
            Row::action("Drive-By Fire Rate")
                .detail(rate_label)
                .description("Cycle firing cadence for custom vehicle drive-by shots"),
            Row::action("Drive-By Bullet Damage")
                .detail(format!("{}", st.damage()))
                .description("Cycle damage per shot for custom vehicle drive-by shots"),
        ];
        Page::new(
            PAGE_MAIN,
            "Drive-By Any Weapon",
            rows,
        )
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
                        st.despawn_prop(Some(g), "toggled_off");
                        st.sync_reticle(g, false);
                    }
                }
                let _ = g.store().set("driveby.enabled", on);
                let _ = g.notify(if on {
                    "Drive-By Any Weapon: ON"
                } else {
                    "Drive-By Any Weapon: OFF"
                });
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_FIRE_BUTTON,
            } => {
                let idx = {
                    let mut st = self.state.borrow_mut();
                    st.fire_button_idx = (st.fire_button_idx + 1) % FIRE_BUTTON_LABELS.len();
                    st.logged_first_shot = false;
                    st.fire_button_idx
                };
                let _ = g.store().set("driveby.fire_button_idx", idx as i64);
                self.refresh_main(g, menu);
                let _ = g.notify(&format!(
                    "Drive-By fire button: {}",
                    FIRE_BUTTON_LABELS[idx]
                ));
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
                row: ROW_SHOW_GUN,
                on,
            } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.show_gun = on;
                    if !on {
                        st.despawn_prop(Some(g), "show_gun_off");
                    }
                }
                let _ = g.store().set("driveby.show_gun", on);
                let _ = g.notify(if on {
                    "Show Gun Out Window: ON"
                } else {
                    "Show Gun Out Window: OFF"
                });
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
            Event::Toggled {
                page: PAGE_MAIN,
                row: ROW_INF_AMMO,
                on,
            } => {
                self.state.borrow_mut().inf_ammo = on;
                let _ = g.store().set("driveby.inf_ammo", on);
                let _ = g.notify(if on {
                    "Infinite Drive-By Ammo: ON"
                } else {
                    "Infinite Drive-By Ammo: OFF"
                });
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_FIRE_RATE,
            } => {
                let idx = {
                    let mut st = self.state.borrow_mut();
                    st.fire_rate_idx = (st.fire_rate_idx + 1) % FIRE_RATE_LABELS.len();
                    st.fire_rate_idx
                };
                let _ = g.store().set("driveby.fire_rate_idx", idx as i64);
                self.refresh_main(g, menu);
                let _ = g.notify(&format!("Drive-By fire rate: {}", FIRE_RATE_LABELS[idx]));
            }
            Event::Selected {
                page: PAGE_MAIN,
                row: ROW_DAMAGE,
            } => {
                let (idx, dmg) = {
                    let mut st = self.state.borrow_mut();
                    st.damage_idx = (st.damage_idx + 1) % DAMAGE_PRESETS.len();
                    (st.damage_idx, st.damage())
                };
                let _ = g.store().set("driveby.damage_idx", idx as i64);
                self.refresh_main(g, menu);
                let _ = g.notify(&format!("Drive-By damage: {dmg}"));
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

    let s_start = Rc::clone(&state);
    m.on_start(move |g| {
        {
            let mut st = s_start.borrow_mut();
            let store = g.store();
            st.enabled = store.get_bool("driveby.enabled").unwrap_or(true);
            if let Some(idx) = store.get_i64("driveby.fire_button_idx") {
                if idx >= 0 {
                    st.fire_button_idx = (idx as usize) % FIRE_BUTTON_LABELS.len();
                }
            }
            st.show_gun = store.get_bool("driveby.show_gun").unwrap_or(true);
            st.show_reticle = store.get_bool("driveby.show_reticle").unwrap_or(true);
            st.inf_ammo = store.get_bool("driveby.inf_ammo").unwrap_or(true);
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
            if let Some(idx) = store.get_i64("driveby.fire_rate_idx") {
                if idx >= 0 {
                    st.fire_rate_idx = (idx as usize) % FIRE_RATE_LABELS.len();
                }
            }
            if let Some(idx) = store.get_i64("driveby.damage_idx") {
                if idx >= 0 {
                    st.damage_idx = (idx as usize) % DAMAGE_PRESETS.len();
                }
            }
            st.reticle_dirty = true;
            st.natives.ensure();
        }
        if probe_on {
            let mut p = probe::Probe::new();
            g.every(16, move |g| {
                p.tick(g);
                Ok(Flow::Continue)
            });
        }
        let s_tick = Rc::clone(&s_start);
        g.every(20, move |g| {
            s_tick.borrow_mut().tick(g);
            Ok(Flow::Continue)
        });
        Ok(())
    });

    let s_unload = Rc::clone(&state);
    m.on_unload(move |g| {
        let mut st = s_unload.borrow_mut();
        st.despawn_prop(Some(g), "unload");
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
                st.despawn_prop(Some(g), "toggled_off");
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
