//! Off-by-default test hook (`probe_controls = true` under `[mod]` in the mod's toml): logs which
//! game controls read as held whenever that set changes, plus the raw pad the mod sees. Used to
//! measure which controls a pad button drives (a DualSense reaches mods only through the game's
//! controls, never through XInput).

use alloc::string::String;
use core::fmt::Write;

use viper::controls::{self, Control};
use viper::Game;

const NAMES: &[&str] = &[
    "INPUT_JUMP",
    "INPUT_DIVE",
    "INPUT_AIM",
    "INPUT_ACCURATE_AIM",
    "INPUT_ATTACK",
    "INPUT_ATTACK2",
    "INPUT_SPRINT",
    "INPUT_DUCK",
    "INPUT_COVER",
    "INPUT_ENTER",
    "INPUT_VEH_ACCELERATE",
    "INPUT_VEH_BRAKE",
    "INPUT_VEH_HANDBRAKE",
    "INPUT_VEH_ATTACK",
    "INPUT_VEH_ATTACK2",
    "INPUT_VEH_PASSENGER_ATTACK",
    "INPUT_VEH_GUN_TRIGGER",
    "INPUT_VEH_AIM",
    "INPUT_VEH_PASSENGER_AIM",
    "INPUT_FRONTEND_RB",
    "INPUT_FRONTEND_LB",
    "INPUT_FRONTEND_RT",
    "INPUT_FRONTEND_LT",
    "INPUT_FRONTEND_ACCEPT",
];

pub struct Probe {
    last: u64,
    last_aiming: bool,
}

impl Probe {
    pub const fn new() -> Self {
        Self { last: u64::MAX, last_aiming: false }
    }

    pub fn tick(&mut self, g: &Game<'_>) {
        let mut mask = 0u64;
        for (i, n) in NAMES.iter().enumerate() {
            let c = Control::named(n);
            if controls::pressed(g, c) || controls::value(g, c) > 0.15 {
                mask |= 1 << i;
            }
        }
        let aiming = g.is_aiming();
        if mask == self.last && aiming == self.last_aiming {
            return;
        }
        self.last = mask;
        self.last_aiming = aiming;
        let pad = viper::pad::read_game_pad(viper_rt::sys::now_ms());
        let mut s = String::new();
        for (i, n) in NAMES.iter().enumerate() {
            if mask & (1 << i) != 0 {
                let _ = write!(s, " {}={:.2}", &n[6..], controls::value(g, Control::named(n)));
            }
        }
        viper::log!(
            "probe: aiming={} pad=0x{:04x} lt={} rt={} held:{}",
            aiming,
            pad.buttons,
            pad.left_trigger,
            pad.right_trigger,
            s
        );
    }
}
