//! The menu's pages and what the keys do on them (no drawing, no Windows).

use crate::link::{State, set_filter};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
    Close,
    Char(char),
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    None,
    Close,
    Quit,
    Send(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Open(usize),
    Shot,
    Panel,
    FpsLine,
    Async,
    FrameGen,
    OpenShots,
    OpenLogs,
    /// One of the game's own debug cheats, by number (`cheat <n>`).
    Cheat(u8),
    /// A cheat the game runs again every half second (`repeat <n> on|off`).
    Repeat(u8),
    /// A continuous or boolean trainer toggle (`feature <name> on|off`), indexed by `Feature` bit.
    Feat(&'static str, u8),
    /// Relationship preset selector (`< 0..=5 >`).
    Relationship,
    /// Criminal profile preset selector (`< 0..=6 >`).
    Criminal,
    /// A fixed command for the game.
    Command(&'static str),
    /// The clock held or let run.
    Freeze,
    /// Cash kept from dropping or not.
    KeepMoney,
    /// Left/Right picks a weather type, Enter keeps it.
    Weather,
    Unload,
}

#[derive(Clone, Copy)]
struct Item {
    label: &'static str,
    act: Act,
    description: &'static str,
}

const fn item(label: &'static str, act: Act, description: &'static str) -> Item {
    Item { label, act, description }
}

const WEATHERS: u32 = 168;
const VEH: &str = "Spawns one of the game's cheat vehicles 10 m in front of you.";

const REL_LABELS: [&str; 6] = [
    "OFF",
    "Running on Empty",
    "Not So Hot",
    "Hot Together",
    "Crazy in Love",
    "Lock Current",
];

const CRIM_LABELS: [&str; 7] = [
    "OFF",
    "Professional",
    "Ruthless",
    "Hostile",
    "Psycho",
    "Irredeemable",
    "Lock Current",
];

struct Page {
    title: &'static str,
    items: &'static [Item],
}

const MAIN: usize = 0;
const PAGE_PLAYER: usize = 1;
const PAGE_CHARACTER: usize = 2;
const PAGE_VEHICLE: usize = 3;
const PAGE_WEAPONS: usize = 4;
const PAGE_WORLD: usize = 5;
const PAGE_DEBUG: usize = 6;
const PAGE_VEH_SEARCH: usize = 7;
const PAGE_WPN_SEARCH: usize = 8;
const PAGE_CLOTHES: usize = 9;
const PAGE_CHEAT_VEHS: usize = 10;

static PAGES: [Page; 11] = [
    Page {
        title: "MAIN MENU",
        items: &[
            item("Player", Act::Open(PAGE_PLAYER), "Health, invincibility, ammo, stamina, proofs, noclip, stats."),
            item("Character", Act::Open(PAGE_CHARACTER), "Jason, Lucia, Mandy, copy nearest person, and clothes."),
            item("Vehicle", Act::Open(PAGE_VEHICLE), "Spawn any car, repair & clean, flip, boost, engine, power."),
            item("Weapons", Act::Open(PAGE_WEAPONS), "Pick any weapon to carry and infinite ammo."),
            item("World", Act::Open(PAGE_WORLD), "Teleport to waypoint, time, weather, slow-mo, clear area, skips."),
            item("Debug", Act::Open(PAGE_DEBUG), "Engine tools: stats, screenshots, async compute."),
            item("Unload Swave", Act::Unload, "Close the menu program (the game keeps running)."),
        ],
    },
    Page {
        title: "PLAYER",
        items: &[
            item("Heal", Act::Cheat(2), "Full health and armor, injuries cleaned."),
            item("Invincible / god mode", Act::Feat("god", 0), "Disables incoming player damage cleanly."),
            item("Infinite ammo", Act::Feat("infammo", 1), "Unlimited clip and reserve ammo for all weapons."),
            item("Infinite stamina", Act::Feat("stamina", 2), "Never run out of sprint or swim stamina."),
            item("Fast run", Act::Feat("fastrun", 3), "Run and swim 65% faster."),
            item("Bulletproof", Act::Feat("bulletproof", 4), "Blocks bullet damage."),
            item("Fireproof", Act::Feat("fireproof", 5), "Blocks fire damage."),
            item("Explosion-proof", Act::Feat("explosionproof", 6), "Blocks explosion damage."),
            item("No fall damage", Act::Feat("nofall", 7), "Prevents impact damage from falls."),
            item("No ragdoll", Act::Feat("noragdoll", 8), "Keeps your character upright and immune to ragdolling."),
            item("Noclip", Act::Feat("noclip", 9), "Fly through walls where camera looks (Shift=faster, Space=up, Ctrl/C=down)."),
            item("Relationship status", Act::Relationship, "Left/Right picks & locks Jason & Lucia's relationship stat."),
            item("Criminal status", Act::Criminal, "Left/Right picks & locks criminal profile stat."),
            item("Wanted level up", Act::Cheat(3), "One more wanted star."),
            item("Wanted level down", Act::Cheat(4), "One wanted star less."),
            item("Never wanted", Act::Repeat(4), "Drops a wanted star twice a second."),
            item("Infinite money", Act::KeepMoney, "Everything you buy is paid back at once."),
            item("Set cash to $1,000,000", Act::Command("money set 1000000"), "Sets cash to one million."),
        ],
    },
    Page {
        title: "CHARACTER",
        items: &[
            item("Play as Jason", Act::Command("become jason"), "Switch to Jason."),
            item("Play as Lucia", Act::Command("become lucia"), "Switch to Lucia."),
            item("Play as Mandy", Act::Command("become mandy"), "Switch to Mandy."),
            item("Save the person nearest me", Act::Command("person save"), "Copies the nearest NPC's model & look as Person 1, 2, ..."),
            item("Back to yourself", Act::Command("become self"), "Restores your original protagonist look."),
            item("Take off all clothes", Act::Command("clothes clear"), "Removes all worn clothes while keeping head, body, and hair."),
            item("Take off top clothes", Act::Command("clothes clear tops"), "Removes worn shirts, jackets, hoodies, and basetops."),
            item("Put clothes back", Act::Command("clothes restore"), "Restores the clothes taken off earlier."),
            item("Clothes list", Act::Open(PAGE_CLOTHES), "Take off/put back pieces one by one, or remember as clothing."),
        ],
    },
    Page {
        title: "VEHICLE",
        items: &[
            item("Spawn any vehicle (search)", Act::Open(PAGE_VEH_SEARCH), "Search and spawn any vehicle model loaded in the game."),
            item("Cheat vehicles (quick)", Act::Open(PAGE_CHEAT_VEHS), "Quick-spawn Rockstar's 9 built-in cheat vehicles."),
            item("Repair & clean", Act::Command("veh repair"), "Fixes damage and washes dirt off your current vehicle."),
            item("Flip upright", Act::Command("veh flip"), "Rights an overturned vehicle onto its wheels."),
            item("Boost", Act::Command("veh boost"), "Launches your vehicle forward at high speed."),
            item("Invincible vehicle", Act::Feat("vehgod", 10), "Protects your current vehicle from destruction."),
            item("Engine on/off", Act::Feat("vehengine", 11), "Turns your vehicle's engine on or off."),
            item("More power", Act::Feat("vehpower", 12), "Boosts engine power & top speed (2.2x)."),
        ],
    },
    Page {
        title: "WEAPONS",
        items: &[
            item("Pick weapon to carry (search)", Act::Open(PAGE_WPN_SEARCH), "Search and equip any weapon from the game's weapon table."),
            item("Infinite ammo", Act::Feat("infammo", 1), "Unlimited clip and reserve ammo."),
            item("Give all weapons", Act::Command("wpn all"), "Equips every weapon in the weapon table."),
            item("Remove all weapons", Act::Command("wpn clear"), "Clears carried weapons."),
        ],
    },
    Page {
        title: "WORLD",
        items: &[
            item("Teleport to waypoint", Act::Command("tp waypoint"), "Teleports you (and your vehicle) to the map waypoint."),
            item("Time: morning", Act::Command("time 7 0"), "Sets the clock to 07:00."),
            item("Time: noon", Act::Command("time 12 0"), "Sets the clock to 12:00."),
            item("Time: evening", Act::Command("time 19 0"), "Sets the clock to 19:00."),
            item("Time: night", Act::Command("time 0 0"), "Sets the clock to 00:00."),
            item("Freeze time", Act::Freeze, "Holds the clock where it is."),
            item("Weather type", Act::Weather, "Left/Right picks one of 168 weather types, Enter keeps it."),
            item("Natural weather", Act::Command("weather natural"), "Back to the game's natural weather cycle."),
            item("Next weather", Act::Cheat(6), "Cycles to the next weather type."),
            item("Slow motion", Act::Feat("slomo", 13), "Runs the game at 0.35x speed."),
            item("Clear area", Act::Command("world clear"), "Removes traffic and nearby NPCs around you."),
            item("No NPCs", Act::Feat("nonpcs", 14), "Disables traffic, parked cars, and ambient pedestrians."),
            item("Skip mission", Act::Command("world skipmission"), "Advances/skips the active mission."),
            item("Skip checkpoint on fail", Act::Feat("skipcp", 15), "Automatically advances past checkpoint failure."),
            item("Skip cutscene", Act::Command("world skipcut"), "Skips the active cutscene."),
        ],
    },
    Page {
        title: "DEBUG",
        items: &[
            item("Take a screenshot", Act::Shot, "Saves the next frame to Pictures\\Swave Mod Menu."),
            item("Stats panel", Act::Panel, "Frame rate, draws, GPU and memory numbers (same as F3)."),
            item("FPS line", Act::FpsLine, "The frame rate at the top of the picture."),
            item("Async compute", Act::Async, "The game's compute work beside its drawing (needs launcher option T or A)."),
            item("Frame generation", Act::FrameGen, "Left/Right: off or 2x frames shown (live)."),
            item("Open screenshots folder", Act::OpenShots, "Pictures\\Swave Mod Menu in Explorer."),
            item("Open logs folder", Act::OpenLogs, "The game's play logs."),
        ],
    },
    Page { title: "SPAWN VEHICLE", items: &[] },
    Page { title: "PICK WEAPON", items: &[] },
    Page { title: "CLOTHES LIST", items: &[] },
    Page {
        title: "CHEAT VEHICLES",
        items: &[
            item("Cheat vehicle 1", Act::Cheat(7), VEH),
            item("Cheat vehicle 2", Act::Cheat(8), VEH),
            item("Cheat vehicle 3", Act::Cheat(9), VEH),
            item("Cheat vehicle 4", Act::Cheat(10), VEH),
            item("Cheat vehicle 5", Act::Cheat(11), VEH),
            item("Cheat vehicle 6", Act::Cheat(12), VEH),
            item("Cheat vehicle 7", Act::Cheat(13), VEH),
            item("Cheat vehicle 8", Act::Cheat(14), VEH),
            item("Cheat vehicle 9", Act::Cheat(15), VEH),
        ],
    },
];

pub struct Row {
    pub label: String,
    pub right: String,
    pub enabled: bool,
}

pub struct View {
    pub section: String,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub count: usize,
    pub description: String,
}

pub struct Menu {
    /// Pages opened, the main one first, with the selected item of each.
    stack: Vec<(usize, usize)>,
    state: State,
    note: Option<String>,
    /// The weather type the picker shows.
    weather: u32,
    veh_filter: String,
    wpn_filter: String,
    cloth_filter: String,
}

impl Menu {
    pub fn new() -> Menu {
        Menu {
            stack: vec![(MAIN, 0)],
            state: State::default(),
            note: None,
            weather: 0,
            veh_filter: String::new(),
            wpn_filter: String::new(),
            cloth_filter: String::new(),
        }
    }

    fn at(&self) -> (usize, usize) {
        *self.stack.last().unwrap_or(&(MAIN, 0))
    }

    pub fn is_searchable(&self) -> bool {
        matches!(self.at().0, PAGE_VEH_SEARCH | PAGE_WPN_SEARCH | PAGE_CLOTHES)
    }

    fn active_filter_mut(&mut self) -> Option<(&'static str, &mut String)> {
        match self.at().0 {
            PAGE_VEH_SEARCH => Some(("vehicles", &mut self.veh_filter)),
            PAGE_WPN_SEARCH => Some(("weapons", &mut self.wpn_filter)),
            PAGE_CLOTHES => Some(("clothes", &mut self.cloth_filter)),
            _ => None,
        }
    }

    fn active_filter(&self) -> Option<&str> {
        match self.at().0 {
            PAGE_VEH_SEARCH => Some(&self.veh_filter),
            PAGE_WPN_SEARCH => Some(&self.wpn_filter),
            PAGE_CLOTHES => Some(&self.cloth_filter),
            _ => None,
        }
    }

    fn row_count(&self, page: usize) -> usize {
        match page {
            PAGE_VEH_SEARCH => self.state.vehicles.len().max(1),
            PAGE_WPN_SEARCH => self.state.weapons.len().max(1),
            PAGE_CLOTHES => self.state.clothes.len().max(1),
            PAGE_CHARACTER => PAGES[PAGE_CHARACTER].items.len() + self.state.people.len(),
            _ => PAGES[page].items.len(),
        }
    }

    /// Takes the game's state; whether anything shown changed.
    pub fn update(&mut self, state: &State) -> bool {
        if *state == self.state {
            return false;
        }
        self.state = state.clone();
        let (page, sel) = self.at();
        let cnt = self.row_count(page);
        if sel >= cnt && let Some(top) = self.stack.last_mut() {
            top.1 = cnt.saturating_sub(1);
        }
        true
    }

    fn toggle(&mut self, act: Act) -> Effect {
        if !self.state.attached {
            self.note = Some("Not attached: start the game first.".into());
            return Effect::None;
        }
        self.note = None;
        match act {
            Act::Panel => {
                self.state.panel = !self.state.panel;
                Effect::Send(format!("set VICTORY_PANEL {}", u8::from(self.state.panel)))
            }
            Act::FpsLine => {
                self.state.fps_line = !self.state.fps_line;
                Effect::Send(format!("set VICTORY_FPS_LINE {}", u8::from(self.state.fps_line)))
            }
            Act::Async => match self.state.async_on {
                Some(on) => {
                    self.state.async_on = Some(!on);
                    Effect::Send(format!("async {}", if on { "off" } else { "on" }))
                }
                None => {
                    self.note = Some("This run has no compute queue: start with launcher option T or A.".into());
                    Effect::None
                }
            },
            Act::FrameGen => match self.state.frame_gen {
                Some(per) => {
                    let next = if per > 1 { 0 } else { 2 };
                    self.state.frame_gen = Some(next.max(1));
                    Effect::Send(format!("set VICTORY_MENU_FRAMEGEN {next}"))
                }
                None => {
                    self.note = Some("Frame generation can't change in this run (start without option F).".into());
                    Effect::None
                }
            },
            Act::KeepMoney => {
                self.state.money = !self.state.money;
                Effect::Send(format!("money keep {}", if self.state.money { "on" } else { "off" }))
            }
            Act::Freeze => {
                self.state.freeze = !self.state.freeze;
                Effect::Send(format!("freeze {}", if self.state.freeze { "on" } else { "off" }))
            }
            Act::Repeat(n) => {
                let on = !self.state.repeat.contains(&n);
                if on {
                    self.state.repeat.push(n);
                } else {
                    self.state.repeat.retain(|&r| r != n);
                }
                Effect::Send(format!("repeat {n} {}", if on { "on" } else { "off" }))
            }
            Act::Feat(name, bit_idx) => {
                let bit = 1u32 << bit_idx;
                let on = (self.state.toggles & bit) == 0;
                if on {
                    self.state.toggles |= bit;
                } else {
                    self.state.toggles &= !bit;
                }
                Effect::Send(format!("feature {name} {}", if on { "on" } else { "off" }))
            }
            _ => Effect::None,
        }
    }

    pub fn key(&mut self, key: Key) -> Effect {
        let (page, sel) = self.at();
        let n = self.row_count(page).max(1);
        let sel = sel.min(n - 1);
        let set = |menu: &mut Menu, new_sel: usize| {
            if let Some(top) = menu.stack.last_mut() {
                top.1 = new_sel;
            }
            menu.note = None;
        };

        match key {
            Key::Char(ch) => {
                if let Some((kind, q)) = self.active_filter_mut() {
                    if q.len() < 32 {
                        q.push(ch);
                        let snapshot = q.clone();
                        set_filter(kind, &snapshot);
                        set(self, 0);
                    }
                }
                return Effect::None;
            }
            Key::Up => {
                set(self, (sel + n - 1) % n);
                return Effect::None;
            }
            Key::Down => {
                set(self, (sel + 1) % n);
                return Effect::None;
            }
            Key::Close => return Effect::Close,
            Key::Back => {
                if let Some((kind, q)) = self.active_filter_mut()
                    && !q.is_empty()
                {
                    q.pop();
                    let snapshot = q.clone();
                    set_filter(kind, &snapshot);
                    set(self, 0);
                    return Effect::None;
                }
                if self.stack.len() > 1 {
                    self.stack.pop();
                    self.note = None;
                } else {
                    return Effect::Close;
                }
                return Effect::None;
            }
            Key::Left | Key::Right => {
                if page == PAGE_CLOTHES {
                    if key == Key::Right && let Some((id, name, _, rem)) = self.state.clothes.get(sel).cloned() {
                        if !self.state.attached {
                            self.note = Some("Not attached: start the game first.".into());
                            return Effect::None;
                        }
                        self.note = Some(if rem {
                            format!("Forgot {name} as clothing.")
                        } else {
                            format!("Remembered {name} as clothing!")
                        });
                        return Effect::Send(format!("clothes remember {id}"));
                    }
                    return Effect::None;
                }
                if let Some(it) = PAGES[page].items.get(sel) {
                    match it.act {
                        Act::Weather => {
                            self.weather = if key == Key::Right {
                                (self.weather + 1) % WEATHERS
                            } else {
                                (self.weather + WEATHERS - 1) % WEATHERS
                            };
                            self.note = None;
                            return Effect::None;
                        }
                        Act::Relationship => {
                            let len = REL_LABELS.len() as u8;
                            self.state.rel_mode = if key == Key::Right {
                                (self.state.rel_mode + 1) % len
                            } else {
                                (self.state.rel_mode + len - 1) % len
                            };
                            if !self.state.attached {
                                return Effect::None;
                            }
                            return Effect::Send(format!("relationship {}", self.state.rel_mode));
                        }
                        Act::Criminal => {
                            let len = CRIM_LABELS.len() as u8;
                            self.state.crim_mode = if key == Key::Right {
                                (self.state.crim_mode + 1) % len
                            } else {
                                (self.state.crim_mode + len - 1) % len
                            };
                            if !self.state.attached {
                                return Effect::None;
                            }
                            return Effect::Send(format!("criminal {}", self.state.crim_mode));
                        }
                        act if matches!(
                            act,
                            Act::Panel
                                | Act::FpsLine
                                | Act::Async
                                | Act::FrameGen
                                | Act::Repeat(_)
                                | Act::Feat(_, _)
                                | Act::Freeze
                                | Act::KeepMoney
                        ) =>
                        {
                            return self.toggle(act);
                        }
                        _ => {}
                    }
                }
                return Effect::None;
            }
            Key::Enter => {}
        }

        // Key::Enter handling for dynamic & static pages.
        match page {
            PAGE_VEH_SEARCH => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                if let Some((h, name)) = self.state.vehicles.get(sel) {
                    self.note = Some(format!("Spawning {name}..."));
                    return Effect::Send(format!("veh spawn {h}"));
                }
                return Effect::None;
            }
            PAGE_WPN_SEARCH => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                if let Some((h, name)) = self.state.weapons.get(sel) {
                    self.note = Some(format!("Giving {name}..."));
                    return Effect::Send(format!("wpn give {h}"));
                }
                return Effect::None;
            }
            PAGE_CLOTHES => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                if let Some((id, name, worn, _)) = self.state.clothes.get(sel) {
                    self.note = Some(format!("{} {name}...", if *worn { "Taking off" } else { "Putting on" }));
                    return Effect::Send(format!("clothes toggle {id}"));
                }
                return Effect::None;
            }
            PAGE_CHARACTER if sel >= PAGES[PAGE_CHARACTER].items.len() => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                let idx = sel - PAGES[PAGE_CHARACTER].items.len();
                if let Some((slot, label)) = self.state.people.get(idx) {
                    self.note = Some(format!("Switching look to {label}..."));
                    return Effect::Send(format!("person apply {slot}"));
                }
                return Effect::None;
            }
            _ => {}
        }

        let Some(it) = PAGES[page].items.get(sel) else {
            return Effect::None;
        };
        match it.act {
            Act::Open(next) => {
                self.stack.push((next, 0));
                self.note = None;
            }
            Act::Shot => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                self.note = Some("Screenshot saved to Pictures\\Swave Mod Menu.".into());
                return Effect::Send("shot".into());
            }
            act @ (Act::Panel
            | Act::FpsLine
            | Act::Async
            | Act::FrameGen
            | Act::Repeat(_)
            | Act::Feat(_, _)
            | Act::Freeze
            | Act::KeepMoney) => return self.toggle(act),
            Act::OpenShots | Act::OpenLogs => {
                let (var, tail) = if it.act == Act::OpenShots {
                    ("USERPROFILE", "Pictures\\Swave Mod Menu")
                } else {
                    ("LOCALAPPDATA", "victory\\logs")
                };
                if let Some(base) = std::env::var_os(var) {
                    let path = std::path::PathBuf::from(base).join(tail);
                    let _ = std::fs::create_dir_all(&path);
                    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
                }
            }
            Act::Command(command) => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                self.note = Some("Action queued for the game.".into());
                return Effect::Send(command.to_owned());
            }
            Act::Weather => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                self.note = Some(format!("Weather type {} kept (Natural weather undoes it).", self.weather));
                return Effect::Send(format!("weather {}", self.weather));
            }
            Act::Relationship => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                return Effect::Send(format!("relationship {}", self.state.rel_mode));
            }
            Act::Criminal => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                return Effect::Send(format!("criminal {}", self.state.crim_mode));
            }
            Act::Cheat(n) => {
                if !self.state.attached {
                    self.note = Some("Not attached: start the game first.".into());
                    return Effect::None;
                }
                self.note = Some("Done (in game next frame).".into());
                return Effect::Send(format!("cheat {n}"));
            }
            Act::Unload => return Effect::Quit,
        }
        Effect::None
    }

    pub fn view(&self) -> View {
        let (page, sel) = self.at();
        let on_off = |on: bool| if on { "ON" } else { "OFF" }.to_owned();

        let (rows, default_desc): (Vec<Row>, String) = match page {
            PAGE_VEH_SEARCH => {
                let rows = if self.state.vehicles.is_empty() {
                    vec![Row {
                        label: if self.state.attached { "(no matching vehicles)" } else { "(waiting for game)" }.into(),
                        right: String::new(),
                        enabled: false,
                    }]
                } else {
                    self.state
                        .vehicles
                        .iter()
                        .map(|(_, name)| Row {
                            label: name.clone(),
                            right: "SPAWN".into(),
                            enabled: true,
                        })
                        .collect()
                };
                let q = self.active_filter().unwrap_or("");
                let desc = format!(
                    "Filter: \"{q}\" — type A-Z / 0-9 to search, Backspace to clear, Enter to spawn."
                );
                (rows, desc)
            }
            PAGE_WPN_SEARCH => {
                let rows = if self.state.weapons.is_empty() {
                    vec![Row {
                        label: if self.state.attached { "(no matching weapons)" } else { "(waiting for game)" }.into(),
                        right: String::new(),
                        enabled: false,
                    }]
                } else {
                    self.state
                        .weapons
                        .iter()
                        .map(|(_, name)| Row {
                            label: name.clone(),
                            right: "EQUIP".into(),
                            enabled: true,
                        })
                        .collect()
                };
                let q = self.active_filter().unwrap_or("");
                let desc = format!(
                    "Filter: \"{q}\" — type A-Z / 0-9 to search, Backspace to clear, Enter to carry."
                );
                (rows, desc)
            }
            PAGE_CLOTHES => {
                let rows = if self.state.clothes.is_empty() {
                    vec![Row {
                        label: if self.state.attached { "(no items found yet)" } else { "(waiting for game)" }.into(),
                        right: String::new(),
                        enabled: false,
                    }]
                } else {
                    self.state
                        .clothes
                        .iter()
                        .map(|(_, name, worn, rem)| Row {
                            label: name.clone(),
                            right: format!(
                                "{}{}",
                                if *worn { "WORN" } else { "OFF" },
                                if *rem { " · CL" } else { "" }
                            ),
                            enabled: true,
                        })
                        .collect()
                };
                let q = self.active_filter().unwrap_or("");
                let desc = format!(
                    "Filter: \"{q}\" — Enter: take off/put back · Right: Remember as clothing."
                );
                (rows, desc)
            }
            _ => {
                let items = PAGES[page].items;
                let mut rows: Vec<Row> = items
                    .iter()
                    .map(|it| {
                        let right = match it.act {
                            Act::Open(_) => ">".to_owned(),
                            Act::Panel => on_off(self.state.panel),
                            Act::Repeat(n) => on_off(self.state.repeat.contains(&n)),
                            Act::Feat(_, bit) => on_off((self.state.toggles & (1u32 << bit)) != 0),
                            Act::Relationship => format!(
                                "< {} >",
                                REL_LABELS.get(self.state.rel_mode as usize).copied().unwrap_or("OFF")
                            ),
                            Act::Criminal => format!(
                                "< {} >",
                                CRIM_LABELS.get(self.state.crim_mode as usize).copied().unwrap_or("OFF")
                            ),
                            Act::Freeze => on_off(self.state.freeze),
                            Act::KeepMoney => on_off(self.state.money),
                            Act::Weather => format!("< {} >", self.weather),
                            Act::Command(_) => String::new(),
                            Act::FpsLine => on_off(self.state.fps_line),
                            Act::Async => match self.state.async_on {
                                Some(on) => on_off(on),
                                None => "N/A".to_owned(),
                            },
                            Act::FrameGen => match self.state.frame_gen {
                                Some(per) if per > 1 => format!("< {per}X >"),
                                Some(_) => "< OFF >".to_owned(),
                                None => "N/A".to_owned(),
                            },
                            Act::OpenShots | Act::OpenLogs | Act::Shot | Act::Unload | Act::Cheat(_) => String::new(),
                        };
                        Row { label: it.label.to_owned(), right, enabled: true }
                    })
                    .collect();

                if page == PAGE_CHARACTER {
                    for (_, label) in &self.state.people {
                        rows.push(Row {
                            label: format!("Play as {label}"),
                            right: "APPLY".into(),
                            enabled: true,
                        });
                    }
                }
                let desc = items
                    .get(sel)
                    .map(|i| i.description.to_owned())
                    .unwrap_or_else(|| "Applies the saved person's look onto you.".to_owned());
                (rows, desc)
            }
        };

        let count = rows.len().max(1);
        let selected = sel.min(count - 1);
        let description = if let Some(error) = &self.state.error {
            format!("Game: {error}")
        } else if let Some(note) = &self.note {
            note.clone()
        } else if !self.state.attached {
            "Waiting for the game (start it with the launcher)...".to_owned()
        } else {
            default_desc
        };
        let title = if let Some(q) = self.active_filter() && !q.is_empty() {
            format!("{} [{q}]", PAGES[page].title)
        } else {
            PAGES[page].title.to_owned()
        };
        View {
            section: if self.state.attached {
                format!("{title}   {:.0} FPS", self.state.fps)
            } else {
                title
            },
            rows,
            selected,
            count,
            description,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_move_open_and_go_back() {
        let mut m = Menu::new();
        assert_eq!(m.key(Key::Up), Effect::None);
        assert_eq!(m.view().selected, PAGES[MAIN].items.len() - 1);
        assert_eq!(m.key(Key::Enter), Effect::Quit);
        m.key(Key::Down);
        assert_eq!(m.view().selected, 0);
        m.key(Key::Enter);
        assert_eq!(m.view().section, "PLAYER");
        assert_eq!(m.key(Key::Back), Effect::None);
        assert_eq!(m.key(Key::Back), Effect::Close);
    }

    #[test]
    fn toggles_send_commands_when_attached() {
        let mut m = Menu::new();
        m.stack.push((PAGE_DEBUG, 1));
        assert_eq!(m.key(Key::Enter), Effect::None, "not attached");
        m.update(&State { attached: true, ..State::default() });
        assert_eq!(m.key(Key::Enter), Effect::Send("set VICTORY_PANEL 1".into()));
        m.stack.last_mut().unwrap().1 = 0;
        assert_eq!(m.key(Key::Enter), Effect::Send("shot".into()));
    }

    #[test]
    fn feature_toggles_and_searchable_pages_work() {
        let mut m = Menu::new();
        m.update(&State {
            attached: true,
            vehicles: vec![("1d2791cee56c976b".into(), "Cheat Vehicle 1".into())],
            weapons: vec![("90b5d44c".into(), "AUTORIFLE CARBINE".into())],
            clothes: vec![("deadbeef".into(), "tshirts deadbeef".into(), true, false)],
            ..State::default()
        });
        m.stack.push((PAGE_PLAYER, 1));
        assert_eq!(m.key(Key::Enter), Effect::Send("feature god on".into()));
        assert_eq!(m.key(Key::Enter), Effect::Send("feature god off".into()));

        m.stack.push((PAGE_VEH_SEARCH, 0));
        assert!(m.is_searchable());
        assert_eq!(m.key(Key::Char('C')), Effect::None);
        assert!(m.view().section.contains("[C]"));
        assert_eq!(m.key(Key::Enter), Effect::Send("veh spawn 1d2791cee56c976b".into()));
        assert_eq!(m.key(Key::Back), Effect::None);
        assert!(!m.view().section.contains("[C]"));
    }
}
