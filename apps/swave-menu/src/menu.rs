//! The menu's pages and what the keys do on them (no drawing, no Windows).

use crate::link::State;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
    Close,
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
    /// Needs the game's own functions (being mapped).
    Soon,
    Unload,
}

struct Item {
    label: &'static str,
    act: Act,
    description: &'static str,
}

const fn item(label: &'static str, act: Act, description: &'static str) -> Item {
    Item { label, act, description }
}

const SOON: &str = "Coming soon: needs the game's own functions, which are being mapped.";

struct Page {
    title: &'static str,
    items: &'static [Item],
}

const MAIN: usize = 0;

static PAGES: [Page; 8] = [
    Page {
        title: "MAIN MENU",
        items: &[
            item("Spawn vehicle", Act::Open(1), "Pick a vehicle to spawn next to you."),
            item("Spawn NPC", Act::Open(2), "Spawn people around you."),
            item("Player", Act::Open(3), "God mode, money, noclip, clothes."),
            item("Vehicle", Act::Open(4), "Repair, flip, boost your current vehicle."),
            item("Weapons", Act::Open(5), "Weapons and ammo."),
            item("World", Act::Open(6), "Time, weather, traffic."),
            item("Debug", Act::Open(7), "Engine tools: stats, screenshots, async compute."),
            item("Unload Swave", Act::Unload, "Close the menu program (the game keeps running)."),
        ],
    },
    Page {
        title: "SPAWN VEHICLE",
        items: &[
            item("Sports car", Act::Soon, SOON),
            item("Super car", Act::Soon, SOON),
            item("SUV", Act::Soon, SOON),
            item("Motorbike", Act::Soon, SOON),
            item("Boat", Act::Soon, SOON),
            item("Helicopter", Act::Soon, SOON),
            item("Plane", Act::Soon, SOON),
        ],
    },
    Page {
        title: "SPAWN NPC",
        items: &[
            item("Random person", Act::Soon, SOON),
            item("Bodyguard", Act::Soon, SOON),
            item("Crowd (10 people)", Act::Soon, SOON),
            item("Clear nearby NPCs", Act::Soon, SOON),
        ],
    },
    Page {
        title: "PLAYER",
        items: &[
            item("God mode", Act::Soon, SOON),
            item("Never wanted", Act::Soon, SOON),
            item("Add $1,000,000", Act::Soon, SOON),
            item("Heal and armor", Act::Soon, SOON),
            item("Noclip", Act::Soon, SOON),
            item("Teleport to waypoint", Act::Soon, SOON),
            item("Clear worn clothes", Act::Soon, SOON),
            item("Randomize clothes", Act::Soon, SOON),
            item("Super run", Act::Soon, SOON),
        ],
    },
    Page {
        title: "VEHICLE",
        items: &[
            item("Repair", Act::Soon, SOON),
            item("Flip upright", Act::Soon, SOON),
            item("Boost", Act::Soon, SOON),
            item("Indestructible", Act::Soon, SOON),
            item("Random paint", Act::Soon, SOON),
        ],
    },
    Page {
        title: "WEAPONS",
        items: &[
            item("Give all weapons", Act::Soon, SOON),
            item("Infinite ammo", Act::Soon, SOON),
            item("Remove all weapons", Act::Soon, SOON),
        ],
    },
    Page {
        title: "WORLD",
        items: &[
            item("Time: noon", Act::Soon, SOON),
            item("Time: midnight", Act::Soon, SOON),
            item("Weather: clear", Act::Soon, SOON),
            item("Weather: storm", Act::Soon, SOON),
            item("Freeze time", Act::Soon, SOON),
            item("No traffic", Act::Soon, SOON),
        ],
    },
    Page {
        title: "DEBUG",
        items: &[
            item("Take a screenshot", Act::Shot, "Saves the next frame to Pictures\\Swave Mod Menu."),
            item("Stats panel", Act::Panel, "Frame rate, draws, GPU and memory numbers (same as F3)."),
            item("FPS line", Act::FpsLine, "The frame rate at the top of the picture."),
            item("Async compute", Act::Async, "The game's compute work beside its drawing (needs launcher option T or A)."),
            item("Frame generation", Act::FrameGen, "Left/Right: off or 2x frames shown (live; N/A if the run started without it ready)."),
            item("Open screenshots folder", Act::OpenShots, "Pictures\\Swave Mod Menu in Explorer."),
            item("Open logs folder", Act::OpenLogs, "The game's play logs (send these when reporting a problem)."),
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
}

impl Menu {
    pub fn new() -> Menu {
        Menu { stack: vec![(MAIN, 0)], state: State::default(), note: None }
    }

    fn at(&self) -> (usize, usize) {
        *self.stack.last().unwrap_or(&(MAIN, 0))
    }

    /// Takes the game's state; whether anything shown changed.
    pub fn update(&mut self, state: &State) -> bool {
        if *state == self.state {
            return false;
        }
        self.state = state.clone();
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
            _ => Effect::None,
        }
    }

    pub fn key(&mut self, key: Key) -> Effect {
        let (page, sel) = self.at();
        let items = PAGES[page].items;
        let n = items.len();
        let set = |menu: &mut Menu, sel: usize| {
            if let Some(top) = menu.stack.last_mut() {
                top.1 = sel;
            }
            menu.note = None;
        };
        match key {
            Key::Up => set(self, (sel + n - 1) % n),
            Key::Down => set(self, (sel + 1) % n),
            Key::Close => return Effect::Close,
            Key::Back => {
                if self.stack.len() > 1 {
                    self.stack.pop();
                    self.note = None;
                } else {
                    return Effect::Close;
                }
            }
            Key::Left | Key::Right => {
                let act = items[sel].act;
                if matches!(act, Act::Panel | Act::FpsLine | Act::Async | Act::FrameGen) {
                    return self.toggle(act);
                }
            }
            Key::Enter => match items[sel].act {
                Act::Open(page) => {
                    self.stack.push((page, 0));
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
                act @ (Act::Panel | Act::FpsLine | Act::Async | Act::FrameGen) => return self.toggle(act),
                Act::OpenShots | Act::OpenLogs => {
                    let (var, tail) = if items[sel].act == Act::OpenShots {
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
                Act::Soon => self.note = Some(SOON.into()),
                Act::Unload => return Effect::Quit,
            },
        }
        Effect::None
    }

    pub fn view(&self) -> View {
        let (page, sel) = self.at();
        let items = PAGES[page].items;
        let on_off = |on: bool| if on { "ON" } else { "OFF" }.to_owned();
        let rows = items
            .iter()
            .map(|it| {
                let right = match it.act {
                    Act::Open(_) => ">".to_owned(),
                    Act::Panel => on_off(self.state.panel),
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
                    Act::OpenShots | Act::OpenLogs => String::new(),
                    Act::Soon => "SOON".to_owned(),
                    Act::Shot | Act::Unload => String::new(),
                };
                Row { label: it.label.to_owned(), right, enabled: it.act != Act::Soon }
            })
            .collect();
        let description = if let Some(error) = &self.state.error {
            format!("Game: {error}")
        } else if let Some(note) = &self.note {
            note.clone()
        } else if !self.state.attached {
            "Waiting for the game (start it with the launcher)...".to_owned()
        } else {
            items[sel].description.to_owned()
        };
        View {
            section: if self.state.attached {
                format!("{}   {:.0} FPS", PAGES[page].title, self.state.fps)
            } else {
                PAGES[page].title.to_owned()
            },
            rows,
            selected: sel,
            count: items.len(),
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
        assert_eq!(m.view().section, "SPAWN VEHICLE");
        assert_eq!(m.key(Key::Back), Effect::None);
        assert_eq!(m.key(Key::Back), Effect::Close);
    }

    #[test]
    fn toggles_send_commands_when_attached() {
        let mut m = Menu::new();
        m.stack.push((7, 1));
        assert_eq!(m.key(Key::Enter), Effect::None, "not attached");
        m.update(&State { attached: true, ..State::default() });
        assert_eq!(m.key(Key::Enter), Effect::Send("set VICTORY_PANEL 1".into()));
        m.stack.last_mut().unwrap().1 = 0;
        assert_eq!(m.key(Key::Enter), Effect::Send("shot".into()));
    }
}
