//! The Swave mod menu's way in (`SwaveModMenu.exe`, apps/swave-menu): a
//! line-based command server on 127.0.0.1 (port [`PORT`]; this machine only)
//! that the external menu attaches to. Off with `VICTORY_MOD_MENU=0`.
//!
//! Commands, one a line, each answered with one line (`ok ...` or `err ...`):
//! - `hello`: the server's name and version;
//! - `status`: `ok fps=<rendered a second> async=<on|off|none> panel=<0|1> fpsline=<0|1>`;
//! - `set <VAR> <value>`: a live setting of the F1 menu's (`VICTORY_FPS_LINE`,
//!   `VICTORY_PANEL`, `VICTORY_MENU_FRAMEGEN`);
//! - `async on|off`: the title's compute work on the compute queue or not;
//! - `shot`: one picture of the next frame into Pictures\Swave Mod Menu;
//! - `cheat <n>`: one of the title's own debug cheats (see [`CHEATS`]), run on
//!   the title's input thread at its next input poll;
//! - `repeat <n> on|off`: that cheat again every half second (god mode is
//!   heal on repeat, never wanted is wanted-down on repeat);
//! - `wanted max|clear`: six stars, or none;
//! - `time <h> [m]`: the clock set; `freeze on|off`: the clock held or not;
//! - `weather <0-167>|natural`: one weather type kept, or the natural cycle;
//! - `money keep on|off`, `money set <n>`: purchases paid back, cash set;
//! - `become lucia|jason`: request the game's own story-character switch.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};

/// The port the menu attaches to.
pub(crate) const PORT: u16 = 47823;

/// The external menu said hello: Insert is its key from then on (the built-in
/// trainer keeps F1).
static ATTACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The title's debug cheats (`CHEAT<n>` notifications), by number: the
/// handler's offset from the image start (game_scarlett_master.exe,
/// preferred base 0x140000000) and what it does.
pub const CHEATS: [(u8, u32, &str); 13] = [
    (2, 0x0301_19e0, "heal, armor, clean"),
    (3, 0x0301_1bc0, "wanted level up"),
    (4, 0x0301_1c00, "wanted level down"),
    (6, 0x0301_1cb0, "next weather"),
    (7, 0x0301_1ce0, "vehicle 1"),
    (8, 0x0301_3300, "vehicle 2"),
    (9, 0x0301_3330, "vehicle 3"),
    (10, 0x0301_3360, "vehicle 4"),
    (11, 0x0301_33b0, "vehicle 5"),
    (12, 0x0301_33e0, "vehicle 6"),
    (13, 0x0301_3410, "vehicle 7"),
    (14, 0x0301_3440, "vehicle 8"),
    (15, 0x0301_3470, "vehicle 9"),
];

/// The title's clock setter `(hours, minutes, seconds)` (what loading a save
/// calls), by offset from the image start.
pub const SET_CLOCK: u32 = 0x01ab_9b20;
/// The title's "weather now and kept" `(type, flags)`.
pub const SET_WEATHER: u32 = 0x0237_1e60;
/// Weather types the title knows (its own bound for [`SET_WEATHER`]).
pub const WEATHER_TYPES: u32 = 168;
/// The kept weather (-1: the natural cycle) and the forced one (-1: none).
pub const WEATHER_KEPT: u32 = 0x0ab4_61cc;
pub const WEATHER_FORCED: u32 = 0x0ab4_6418;

/// Continuous or boolean trainer toggles managed in the title loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Feature {
    GodMode = 0,
    InfAmmo = 1,
    InfStamina = 2,
    FastRun = 3,
    Bulletproof = 4,
    Fireproof = 5,
    ExplosionProof = 6,
    NoFallDamage = 7,
    NoRagdoll = 8,
    Noclip = 9,
    VehicleGod = 10,
    VehicleEngine = 11,
    VehiclePower = 12,
    SlowMo = 13,
    NoNpcs = 14,
    SkipCheckpoint = 15,
    RelationshipLock = 16,
    CriminalLock = 17,
}

impl Feature {
    pub const fn bit(self) -> u32 {
        1u32 << (self as u8)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "god" => Self::GodMode,
            "infammo" => Self::InfAmmo,
            "stamina" => Self::InfStamina,
            "fastrun" => Self::FastRun,
            "bulletproof" => Self::Bulletproof,
            "fireproof" => Self::Fireproof,
            "explosionproof" => Self::ExplosionProof,
            "nofall" => Self::NoFallDamage,
            "noragdoll" => Self::NoRagdoll,
            "noclip" => Self::Noclip,
            "vehgod" => Self::VehicleGod,
            "vehengine" => Self::VehicleEngine,
            "vehpower" => Self::VehiclePower,
            "slomo" => Self::SlowMo,
            "nonpcs" => Self::NoNpcs,
            "skipcp" => Self::SkipCheckpoint,
            "rellock" => Self::RelationshipLock,
            "crimlock" => Self::CriminalLock,
            _ => return None,
        })
    }
}

/// What the title's input thread does for the menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    /// The title function at this offset, with up to three integer arguments.
    Call(u32, [u64; 3]),
    /// A 32-bit value written at this offset.
    Write(u32, u32),
    /// The clock held where it is now (`true`) or let run.
    Freeze(bool),
    /// Cash kept from dropping (purchases paid back at once) or not.
    KeepMoney(bool),
    /// Cash set to this.
    SetMoney(i32),
    /// The game's registered story character ID.
    StorySwitch(u32),
    /// Removes worn clothing items (`tops_only` keeps lower garments & footwear).
    ClearClothes { tops_only: bool },
    /// Toggles a trainer feature managed by the title tick.
    Toggle(Feature, bool),
    /// Restores the last cleared set of clothing items.
    RestoreClothes,
    /// Toggles a single appearance item on or off by ID.
    ToggleClothItem(u32),
    /// Persists an appearance item ID as recognized clothing.
    RememberClothItem(u32),
    /// Switches the player ped to Mandy (fallback to model swap if unavailable in scene).
    BecomeMandy,
    /// Copies the nearest NPC's model and appearance into a saved person slot.
    SaveNearestPerson,
    /// Applies a saved person slot (`0`-based) onto the player ped.
    ApplySavedPerson(usize),
    /// Restores the player's own protagonist identity and look.
    BackToYourself,
    /// Teleports the player (or active vehicle) to the map waypoint.
    TeleportWaypoint,
    /// Spawns any vehicle by its 64-bit model hash.
    SpawnVehicleHash(u64),
    /// Repairs and cleans the current vehicle.
    RepairVehicle,
    /// Flips the current vehicle upright.
    FlipVehicle,
    /// Gives the current vehicle a forward speed boost.
    BoostVehicle,
    /// Gives a weapon by its 32-bit weapon hash.
    GiveWeapon(u32),
    /// Gives every known weapon in the weapon table.
    GiveAllWeapons,
    /// Removes carried weapons from the player ped.
    RemoveAllWeapons,
    /// Clears traffic vehicles and ambient peds around the player.
    ClearArea,
    /// Stops an active cutscene.
    SkipCutscene,
    /// Requests skipping the current mission / stage if active.
    SkipMission,
    /// Sets relationship lock preset (`0` off, `1..=4` levels, `5` lock current).
    RelationshipLevel(u8),
    /// Sets criminal profile lock preset (`0` off, `1..=5` profiles, `6` lock current).
    CriminalLevel(u8),
}

/// Live lists published by the title thread so TCP queries stay non-blocking.
#[derive(Clone, Debug, Default)]
pub struct MenuSnapshot {
    /// `(item_id, label, worn, remembered)`
    pub clothes: Vec<(u32, String, bool, bool)>,
    /// `(model_hash_u64, label)`
    pub vehicles: Vec<(u64, String)>,
    /// `(weapon_hash_u32, label)`
    pub weapons: Vec<(u32, String)>,
    /// `(slot_idx, label, model_hash_u64)`
    pub people: Vec<(usize, String, u64)>,
}

static SNAPSHOT: std::sync::Mutex<MenuSnapshot> = std::sync::Mutex::new(MenuSnapshot {
    clothes: Vec::new(),
    vehicles: Vec::new(),
    weapons: Vec::new(),
    people: Vec::new(),
});

/// Bitmask of enabled [`Feature`] flags as mirrored by the menu server.
static FEATURE_BITS: AtomicU32 = AtomicU32::new(Feature::VehicleEngine.bit());
static REL_MODE: AtomicU8 = AtomicU8::new(0);
static CRIM_MODE: AtomicU8 = AtomicU8::new(0);

pub fn update_snapshot(snap: MenuSnapshot) {
    *SNAPSHOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = snap;
}

const STORY_CHARACTERS: [(&str, u32); 2] = [("lucia", 0xd058_819f), ("jason", 0x072b_3ff4)];

/// Whether cash is kept (as asked; the input thread does the keeping).
static MONEY_KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Jobs asked for and not run yet.
static ASKED: std::sync::Mutex<Vec<Job>> = std::sync::Mutex::new(Vec::new());

/// Whether the clock is held (as asked; the input thread does the holding).
static FROZEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ask(jobs: &[Job]) {
    ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend_from_slice(jobs);
}

/// Cheats on repeat, with when each last ran.
static REPEATING: std::sync::Mutex<Vec<(u32, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// How often a cheat on repeat runs.
const EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// The cheats asked for since the last call, and those on repeat that are
/// due: the title's input poll runs them on its own thread.
pub fn take_jobs() -> Vec<Job> {
    let mut out = std::mem::take(&mut *ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    let now = std::time::Instant::now();
    for (at, last) in REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter_mut() {
        if now.duration_since(*last) >= EVERY {
            *last = now;
            out.push(Job::Call(*at, [0; 3]));
        }
    }
    out
}

/// The cheat numbers on repeat now.
fn repeating() -> Vec<u8> {
    let list = REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    CHEATS.iter().filter(|c| list.iter().any(|r| r.0 == c.1)).map(|c| c.0).collect()
}

pub(crate) fn attached() -> bool {
    ATTACHED.load(Ordering::Relaxed)
}

/// Starts the server, once (from the first title frame on).
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("VICTORY_MOD_MENU").is_some_and(|v| v == "0") {
            return;
        }
        let listener = match TcpListener::bind(("127.0.0.1", PORT)) {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, port = PORT, "the Swave mod menu's server did not start");
                return;
            }
        };
        tracing::info!(port = PORT, "the Swave mod menu can attach (127.0.0.1)");
        let spawned = std::thread::Builder::new().name("victory-mod-menu".into()).spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = std::thread::Builder::new().name("victory-mod-menu-client".into()).spawn(move || serve(stream));
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread for the Swave mod menu's server");
        }
    });
}

fn serve(stream: TcpStream) {
    let Ok(mut out) = stream.try_clone() else { return };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(line) = line else { return };
        let reply = answer(line.trim());
        if out.write_all(reply.as_bytes()).and_then(|()| out.write_all(b"\n")).is_err() {
            return;
        }
    }
}

/// The reply to one command.
pub(crate) fn answer(line: &str) -> String {
    let mut words = line.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("hello"), ..) => {
            ATTACHED.store(true, Ordering::Relaxed);
            format!("ok VIctory-TUFF {}", env!("CARGO_PKG_VERSION"))
        }
        (Some("status"), ..) => {
            let fps = f64::from(super::METER_FPS_TENTHS.load(Ordering::Relaxed)) / 10.0;
            let compute = match super::host() {
                Some(h) if h.compute.is_some() => {
                    if super::two_queues::active() {
                        "on"
                    } else {
                        "off"
                    }
                }
                _ => "none",
            };
            let (line, panel) = super::menu::shown_now();
            let fg = if crate::streamline::framegen_live() { crate::streamline::shown_per_frame().to_string() } else { "none".to_owned() };
            let rep: Vec<String> = repeating().iter().map(u8::to_string).collect();
            let rep = if rep.is_empty() { "none".to_owned() } else { rep.join(",") };
            let toggles = FEATURE_BITS.load(Ordering::Relaxed);
            let rel = REL_MODE.load(Ordering::Relaxed);
            let crim = CRIM_MODE.load(Ordering::Relaxed);
            let (cn, vn, wn, pn) = {
                let s = SNAPSHOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                (s.clothes.len(), s.vehicles.len(), s.weapons.len(), s.people.len())
            };
            format!(
                "ok fps={fps:.1} async={compute} panel={} fpsline={} fg={fg} repeat={rep} freeze={} money={} toggles={toggles:x} rel={rel} crim={crim} counts={cn},{vn},{wn},{pn}",
                u8::from(panel),
                u8::from(line),
                u8::from(FROZEN.load(Ordering::Relaxed)),
                u8::from(MONEY_KEPT.load(Ordering::Relaxed)),
            )
        }
        (Some("set"), Some(var), value) => {
            const LIVE: [&str; 3] = ["VICTORY_FPS_LINE", "VICTORY_PANEL", "VICTORY_MENU_FRAMEGEN"];
            if !LIVE.contains(&var) {
                return format!("err {var} is not a live setting");
            }
            super::menu::set_live(var, value.unwrap_or(""));
            "ok".to_owned()
        }
        (Some("async"), Some(on @ ("on" | "off")), _) => {
            if super::host().is_none_or(|h| h.compute.is_none()) {
                return "err the compute queue is off in this run (VICTORY_ASYNC_QUEUE=1 starts it)".to_owned();
            }
            super::two_queues::set_active(on == "on");
            "ok".to_owned()
        }
        (Some("shot"), ..) => {
            crate::capture::ask_shot();
            "ok".to_owned()
        }
        (Some("cheat"), Some(n), _) => match CHEATS.iter().find(|c| n.parse() == Ok(c.0)) {
            Some(&(_, at, what)) => {
                ask(&[Job::Call(at, [0; 3])]);
                format!("ok {what}")
            }
            None => format!("err no cheat {n}"),
        },
        (Some("wanted"), Some(to @ ("max" | "clear")), _) => {
            // The cheats move one star at a time, within the title's 0-6.
            let at = if to == "max" { 0x0301_1bc0 } else { 0x0301_1c00 };
            ask(&[Job::Call(at, [0; 3]); 6]);
            format!("ok wanted {to}")
        }
        (Some("time"), Some(h), m) => match (h.parse::<u64>(), m.unwrap_or("0").parse::<u64>()) {
            (Ok(h), Ok(m)) if h < 24 && m < 60 => {
                ask(&[Job::Call(SET_CLOCK, [h, m, 0])]);
                if FROZEN.load(Ordering::Relaxed) {
                    // Held at the new time from now on.
                    ask(&[Job::Freeze(true)]);
                }
                format!("ok time {h:02}:{m:02}")
            }
            _ => "err time <0-23> [0-59]".to_owned(),
        },
        (Some("freeze"), Some(on @ ("on" | "off")), _) => {
            FROZEN.store(on == "on", Ordering::Relaxed);
            ask(&[Job::Freeze(on == "on")]);
            format!("ok freeze {on}")
        }
        (Some("money"), Some("keep"), Some(on @ ("on" | "off"))) => {
            MONEY_KEPT.store(on == "on", Ordering::Relaxed);
            ask(&[Job::KeepMoney(on == "on")]);
            format!("ok money keep {on}")
        }
        (Some("money"), Some("set"), Some(n)) => match n.parse::<i32>() {
            Ok(n) if n >= 0 => {
                ask(&[Job::SetMoney(n)]);
                if MONEY_KEPT.load(Ordering::Relaxed) {
                    ask(&[Job::KeepMoney(true)]);
                }
                format!("ok money {n}")
            }
            _ => "err money set <amount>".to_owned(),
        },
        (Some("become"), Some("mandy"), None) => {
            ask(&[Job::BecomeMandy]);
            "ok switching to mandy".to_owned()
        }
        (Some("become"), Some("self"), None) => {
            ask(&[Job::BackToYourself]);
            "ok restoring yourself".to_owned()
        }
        (Some("become"), Some(name), None) => {
            let Some(&(_, id)) = STORY_CHARACTERS.iter().find(|(character, _)| *character == name) else {
                return "err become lucia|jason|mandy|self".to_owned();
            };
            ask(&[Job::StorySwitch(id)]);
            format!("ok requested story switch to {name}")
        }
        (Some("person"), Some("save"), None) => {
            ask(&[Job::SaveNearestPerson]);
            "ok saving nearest person".to_owned()
        }
        (Some("person"), Some("apply"), Some(n)) => match n.parse::<usize>() {
            Ok(idx) => {
                ask(&[Job::ApplySavedPerson(idx)]);
                format!("ok applying person {}", idx + 1)
            }
            Err(_) => "err person apply <index>".to_owned(),
        },
        (Some("clothes"), Some("clear"), None) => {
            ask(&[Job::ClearClothes { tops_only: false }]);
            "ok clearing worn clothes".to_owned()
        }
        (Some("clothes"), Some("clear"), Some("tops")) => {
            ask(&[Job::ClearClothes { tops_only: true }]);
            "ok clearing top clothes".to_owned()
        }
        (Some("clothes"), Some("restore"), None) => {
            ask(&[Job::RestoreClothes]);
            "ok restoring clothes".to_owned()
        }
        (Some("clothes"), Some(sub @ ("toggle" | "remember")), Some(hex)) => {
            let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X")).unwrap_or(hex);
            match u32::from_str_radix(hex, 16) {
                Ok(id) => {
                    let job = if sub == "toggle" { Job::ToggleClothItem(id) } else { Job::RememberClothItem(id) };
                    ask(&[job]);
                    format!("ok clothes {sub} {id:08x}")
                }
                Err(_) => format!("err clothes {sub} <hex>"),
            }
        }
        (Some("clothes"), ..) => "err clothes clear [tops]|restore|toggle <hex>|remember <hex>".to_owned(),
        (Some("feature"), Some(name), Some(on @ ("on" | "off"))) => match Feature::from_name(name) {
            Some(feat) => {
                let enable = on == "on";
                if enable {
                    FEATURE_BITS.fetch_or(feat.bit(), Ordering::Relaxed);
                } else {
                    FEATURE_BITS.fetch_and(!feat.bit(), Ordering::Relaxed);
                }
                ask(&[Job::Toggle(feat, enable)]);
                format!("ok {name} {on}")
            }
            None => format!("err unknown feature: {name}"),
        },
        (Some("relationship"), Some(v), None) => match v.parse::<u8>() {
            Ok(m) if m <= 5 => {
                REL_MODE.store(m, Ordering::Relaxed);
                ask(&[Job::RelationshipLevel(m)]);
                format!("ok relationship {m}")
            }
            _ => "err relationship <0-5>".to_owned(),
        },
        (Some("criminal"), Some(v), None) => match v.parse::<u8>() {
            Ok(m) if m <= 6 => {
                CRIM_MODE.store(m, Ordering::Relaxed);
                ask(&[Job::CriminalLevel(m)]);
                format!("ok criminal {m}")
            }
            _ => "err criminal <0-6>".to_owned(),
        },
        (Some("tp"), Some("waypoint"), None) => {
            ask(&[Job::TeleportWaypoint]);
            "ok teleporting to waypoint".to_owned()
        }
        (Some("veh"), Some("spawn"), Some(hex)) => {
            let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X")).unwrap_or(hex);
            match u64::from_str_radix(hex, 16) {
                Ok(h) => {
                    ask(&[Job::SpawnVehicleHash(h)]);
                    format!("ok spawning vehicle {h:016x}")
                }
                Err(_) => "err veh spawn <hex64>".to_owned(),
            }
        }
        (Some("veh"), Some("repair"), None) => {
            ask(&[Job::RepairVehicle]);
            "ok repairing vehicle".to_owned()
        }
        (Some("veh"), Some("flip"), None) => {
            ask(&[Job::FlipVehicle]);
            "ok flipping vehicle".to_owned()
        }
        (Some("veh"), Some("boost"), None) => {
            ask(&[Job::BoostVehicle]);
            "ok boosting vehicle".to_owned()
        }
        (Some("wpn"), Some("give"), Some(hex)) => {
            let hex = hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X")).unwrap_or(hex);
            match u32::from_str_radix(hex, 16) {
                Ok(h) => {
                    ask(&[Job::GiveWeapon(h)]);
                    format!("ok giving weapon {h:08x}")
                }
                Err(_) => "err wpn give <hex32>".to_owned(),
            }
        }
        (Some("wpn"), Some("all"), None) => {
            ask(&[Job::GiveAllWeapons]);
            "ok giving all weapons".to_owned()
        }
        (Some("wpn"), Some("clear"), None) => {
            ask(&[Job::RemoveAllWeapons]);
            "ok removing weapons".to_owned()
        }
        (Some("world"), Some("clear"), None) => {
            ask(&[Job::ClearArea]);
            "ok clearing area".to_owned()
        }
        (Some("world"), Some("skipcut"), None) => {
            ask(&[Job::SkipCutscene]);
            "ok skipping cutscene".to_owned()
        }
        (Some("world"), Some("skipmission"), None) => {
            ask(&[Job::SkipMission]);
            "ok skipping mission".to_owned()
        }
        (Some("list"), Some(kind), _) => {
            let filter = line
                .split_whitespace()
                .skip(2)
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase();
            let snap = SNAPSHOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let clean = |s: &str| s.replace(['\t', '\r', '\n', '|'], " ");
            let entries: Vec<String> = match kind {
                "clothes" => snap
                    .clothes
                    .iter()
                    .filter(|(id, name, _, _)| {
                        filter.is_empty()
                            || name.to_ascii_lowercase().contains(&filter)
                            || format!("{id:08x}").contains(&filter)
                    })
                    .take(120)
                    .map(|(id, name, worn, rem)| {
                        format!("{id:08x}|{}|{}|{}", clean(name), u8::from(*worn), u8::from(*rem))
                    })
                    .collect(),
                "vehicles" => snap
                    .vehicles
                    .iter()
                    .filter(|(h, name)| {
                        filter.is_empty()
                            || name.to_ascii_lowercase().contains(&filter)
                            || format!("{h:016x}").contains(&filter)
                    })
                    .take(150)
                    .map(|(h, name)| format!("{h:016x}|{}", clean(name)))
                    .collect(),
                "weapons" => snap
                    .weapons
                    .iter()
                    .filter(|(h, name)| {
                        filter.is_empty()
                            || name.to_ascii_lowercase().contains(&filter)
                            || format!("{h:08x}").contains(&filter)
                    })
                    .take(150)
                    .map(|(h, name)| format!("{h:08x}|{}", clean(name)))
                    .collect(),
                "people" => snap
                    .people
                    .iter()
                    .take(64)
                    .map(|(idx, name, h)| format!("{idx}|{}|{h:016x}", clean(name)))
                    .collect(),
                _ => return "err list clothes|vehicles|weapons|people [filter]".to_owned(),
            };
            if entries.is_empty() {
                "ok ".to_owned()
            } else {
                format!("ok {}", entries.join("\t"))
            }
        }
        (Some("possess" | "unpossess"), ..) => "err raw NPC possession disabled".to_owned(),
        (Some("weather"), Some("natural"), _) => {
            ask(&[Job::Write(WEATHER_KEPT, u32::MAX), Job::Write(WEATHER_FORCED, u32::MAX)]);
            "ok weather natural".to_owned()
        }
        (Some("weather"), Some(n), _) => match n.parse::<u32>() {
            Ok(n) if n < WEATHER_TYPES => {
                ask(&[Job::Call(SET_WEATHER, [u64::from(n), 0, 0])]);
                format!("ok weather {n}")
            }
            _ => format!("err weather natural|<0-{}>", WEATHER_TYPES - 1),
        },
        (Some("repeat"), Some(n), Some(on @ ("on" | "off"))) => match CHEATS.iter().find(|c| n.parse() == Ok(c.0)) {
            Some(&(_, at, what)) => {
                let mut list = REPEATING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                list.retain(|r| r.0 != at);
                if on == "on" {
                    let due = std::time::Instant::now().checked_sub(EVERY).unwrap_or_else(std::time::Instant::now);
                    list.push((at, due));
                }
                format!("ok {what} on repeat: {on}")
            }
            None => format!("err no cheat {n}"),
        },
        _ => format!("err unknown command: {line}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_answered() {
        assert!(answer("hello").starts_with("ok VIctory-TUFF"));
        assert!(answer("status").starts_with("ok fps="));
        assert!(answer("set VICTORY_SOMETHING 1").starts_with("err"));
        assert!(answer("fly").starts_with("err unknown"));
        assert!(answer("cheat 5").starts_with("err"));
        assert_eq!(answer("cheat 2"), "ok heal, armor, clean");
        assert_eq!(take_jobs(), vec![Job::Call(0x0301_19e0, [0; 3])]);
        assert!(answer("repeat 4 on").starts_with("ok"));
        assert!(answer("status").contains("repeat=4"));
        assert_eq!(take_jobs(), vec![Job::Call(0x0301_1c00, [0; 3])]);
        assert!(take_jobs().is_empty());
        assert!(answer("repeat 4 off").starts_with("ok"));
        assert_eq!(answer("time 7 30"), "ok time 07:30");
        assert_eq!(take_jobs(), vec![Job::Call(SET_CLOCK, [7, 30, 0])]);
        assert!(answer("time 24").starts_with("err"));
        assert_eq!(answer("weather 48"), "ok weather 48");
        assert!(answer("weather 168").starts_with("err"));
        answer("weather natural");
        answer("wanted max");
        assert_eq!(take_jobs().len(), 1 + 2 + 6);
        assert!(answer("freeze on").starts_with("ok"));
        assert!(answer("status").contains("freeze=1"));
        assert_eq!(take_jobs(), vec![Job::Freeze(true)]);
        answer("freeze off");
        take_jobs();
        assert_eq!(answer("money set 1000000"), "ok money 1000000");
        assert!(answer("money keep on").starts_with("ok"));
        assert!(answer("status").contains("money=1"));
        assert_eq!(take_jobs(), vec![Job::SetMoney(1_000_000), Job::KeepMoney(true)]);
        answer("money keep off");
        assert_eq!(take_jobs(), vec![Job::KeepMoney(false)]);
        assert_eq!(answer("possess"), "err raw NPC possession disabled");
        assert_eq!(answer("unpossess"), "err raw NPC possession disabled");
        assert!(answer("become other").starts_with("err"));
        assert!(take_jobs().is_empty());
        assert_eq!(answer("become lucia"), "ok requested story switch to lucia");
        assert_eq!(answer("become jason"), "ok requested story switch to jason");
        assert_eq!(answer("become mandy"), "ok switching to mandy");
        assert_eq!(answer("become self"), "ok restoring yourself");
        assert_eq!(
            take_jobs(),
            vec![
                Job::StorySwitch(STORY_CHARACTERS[0].1),
                Job::StorySwitch(STORY_CHARACTERS[1].1),
                Job::BecomeMandy,
                Job::BackToYourself,
            ]
        );
        assert_eq!(answer("clothes clear"), "ok clearing worn clothes");
        assert_eq!(answer("clothes clear tops"), "ok clearing top clothes");
        assert_eq!(answer("clothes restore"), "ok restoring clothes");
        assert_eq!(answer("clothes toggle deadbeef"), "ok clothes toggle deadbeef");
        assert_eq!(answer("clothes remember 1234abcd"), "ok clothes remember 1234abcd");
        assert!(answer("clothes bad").starts_with("err"));
        assert_eq!(
            take_jobs(),
            vec![
                Job::ClearClothes { tops_only: false },
                Job::ClearClothes { tops_only: true },
                Job::RestoreClothes,
                Job::ToggleClothItem(0xdeadbeef),
                Job::RememberClothItem(0x1234abcd),
            ]
        );
        assert_eq!(answer("feature god on"), "ok god on");
        assert_eq!(answer("feature noclip on"), "ok noclip on");
        assert!(answer("status").contains("toggles="));
        assert_eq!(answer("tp waypoint"), "ok teleporting to waypoint");
        assert_eq!(answer("veh repair"), "ok repairing vehicle");
        assert_eq!(answer("veh spawn 1d2791cee56c976b"), "ok spawning vehicle 1d2791cee56c976b");
        assert_eq!(answer("wpn give 90b5d44c"), "ok giving weapon 90b5d44c");
        assert_eq!(answer("world clear"), "ok clearing area");
        assert_eq!(answer("world skipcut"), "ok skipping cutscene");
        assert_eq!(answer("relationship 3"), "ok relationship 3");
        assert_eq!(answer("criminal 4"), "ok criminal 4");
        assert!(answer("list vehicles").starts_with("ok "));
        let _ = take_jobs();
    }
}
