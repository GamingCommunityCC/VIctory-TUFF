//! Where each host submission would go if the title's compute queues had a
//! host queue of their own, and what it would have to wait for there
//! (`VICTORY_ASYNC_QUEUE=plan`). Only a plan: everything still runs on the one
//! direct queue, as before; the frame line says how the plan came out.
//!
//! Why a plan and not the queue: a list runs only on a queue of its own type
//! (D3D12 refuses a compute list on a direct queue and a direct list on a
//! compute queue), and the type is chosen when the list is made, before
//! anything is recorded into it. Every host list is a direct list now, and
//! what the layer records into the title's compute lists is not all
//! something a compute list may hold: a texture a shader reads is put in both
//! read states (0x40 | 0x80, `crate::draw`), and the pixel one is a drawing
//! state; a depth texture with a colour twin is copied through a drawn pass.
//! A submission cannot be sent to the direct queue instead once its lists
//! are compute lists, so whatever a compute list cannot hold has to be known,
//! or cut out into a direct part, while it is recorded. This module is the
//! half that can be had without that: the order between two queues, and the
//! counts of what would stand in the way, so that a run shows whether the
//! rest is worth doing.
//!
//! What the plan keeps between the queues ([`Plan::place`]), each as a wait of
//! one queue for a value the other signals behind a submission (a wait for a
//! value the queue waits behind already is left out, and so is one for a
//! submission that has finished):
//!
//! - copies in the card's memory: the sends of title bytes and the compares
//!   behind the lists are numbered in the order they are sent (`relay`'s
//!   merge leaves out bytes sent after a compare's number, and each compare
//!   flags what changed since the one before it); so a submission with them
//!   waits for the last one of the other queue that had them;
//! - steps done on the card behind the flights (`card_steps`): they read what
//!   every submission sent before wrote, so they wait for the other queue's
//!   last submission;
//! - textures: their states are moved for a whole texture, in the order of
//!   the submissions, and only one queue may write a resource at a time; a
//!   submission that names a texture the other queue's last one named waits
//!   for that one;
//! - a wait for a memory value passed because a flight in the air will write
//!   it (`late_met_known`): behind that flight, if it is on the other queue;
//! - tile mappings made while a submission is prepared (they go to its
//!   queue): behind the other queue's last submission;
//! - a texture the title's compute queue names that is in a drawing state
//!   now: its state is moved by a list on the direct queue first, and the
//!   compute queue waits for that;
//! - submissions of ours (the present's copy): behind everything.
//!
//! What it does not keep: the title's own waits for fences and for memory
//! values that are in memory already need nothing, because what they wait
//! for has landed before the waiting part is sent at all (`crate::queue`'s
//! line). Two queues writing different bytes of one buffer (the title's heap
//! is one host copy) at the same time is outside D3D12's rules ("only one
//! queue can write to a resource at a time"), as it is on the console's
//! side; the plan does not order that.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The list type of a title queue whose work would go to the compute queue.
pub(crate) const COMPUTE: u32 = 2;

/// A host queue.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Engine {
    Direct = 0,
    Compute = 1,
}

/// What a submission of the title's compute queue holds that a compute list
/// cannot hold, as the layer records it now (bits of [`Ask::holds`]).
/// A texture read in both read states (0x40 | 0x80): on a compute list it
/// would be the first alone. Counted; the plan takes it as done.
pub(crate) const READ: u8 = 1;
/// A list begins or ends with a texture in a drawing state (render target,
/// depth, resolve, index, the pixel shader's read, ...) other than that read.
/// The submission stays on the direct queue.
pub(crate) const STATE: u8 = 2;
/// A depth texture with a colour twin: copied through a drawn pass. The
/// submission stays on the direct queue.
pub(crate) const TWINS: u8 = 4;
/// A texture it names is in a drawing state now: the move out of it is
/// made on the direct queue first ([`Why::Handoff`]).
pub(crate) const NOW: u8 = 8;

/// The resource state bits a compute list may name: vertex and constant
/// buffer, unordered access, non-pixel shader resource, indirect argument,
/// copy destination and source, acceleration structure.
pub(crate) const COMPUTE_STATES: u32 = 0x1 | 0x8 | 0x40 | 0x200 | 0x400 | 0x800 | 0x40_0000;
/// The pixel shader's read state.
const PIXEL_READ: u32 = 0x80;

/// The depth read state.
const DEPTH_READ: u32 = 0x20;

/// With [`real`]: a state a compute list ([`real`]) asked for that it may
/// not name (other than the pixel shader's and the depth read, which are
/// dropped as a matter of course: the other read is kept); the texture
/// went to what was left. And twins of depth textures a compute list did
/// not bring up to date.
static REFUSED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `state` as a list of the compute queue names it ([`real`]): the states
/// a compute list may not name are left out (the non-pixel read stays of
/// the two read states).
pub(crate) fn compute_state(state: u32) -> u32 {
    if state & !(COMPUTE_STATES | PIXEL_READ | DEPTH_READ) != 0 {
        let n = REFUSED[0].fetch_add(1, Relaxed);
        if n < 4 {
            tracing::warn!(state = format_args!("{state:#x}"), "a compute list asked a texture for a drawing state: left out (VICTORY_ASYNC_QUEUE=1)");
        }
    }
    state & COMPUTE_STATES
}

/// `state` without what a compute list may not name ([`compute_state`],
/// not counted).
pub(crate) fn compute_mask(state: u32) -> u32 {
    state & COMPUTE_STATES
}

/// Whether a compute list may name `state` ([`COMPUTE_STATES`]; 0, common, too).
pub(crate) fn compute_legal(state: u32) -> bool {
    state & !COMPUTE_STATES == 0
}

/// A compute list ([`real`]) used a depth texture with a colour twin: the
/// twin is not brought up to date there (a drawn pass).
pub(crate) fn twin_refused() {
    let n = REFUSED[1].fetch_add(1, Relaxed);
    if n < 4 {
        tracing::warn!("a compute list used a depth texture with a colour twin: the twin is not brought up to date there (VICTORY_ASYNC_QUEUE=1)");
    }
}

/// Synthetic resource key representing [`crate::ambient`] `cells`/`points`
/// persistent UAV buffers shared between Compute (`ambient::after`) and Direct
/// (`mirror::light`, `ambient::after`).
const AMBIENT_KEY: usize = usize::MAX - 0x414d;

/// What [`READ`] and [`STATE`] say of a texture a list begins with `first`
/// and ends with `last`.
pub(crate) fn holds_of(first: u32, last: u32) -> u8 {
    let drawing = (first | last) & !COMPUTE_STATES;
    if drawing == 0 {
        0
    } else if drawing == PIXEL_READ {
        READ
    } else {
        STATE
    }
}

/// Why a submission waits for the other queue.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Why {
    Card = 0,
    Steps,
    Texture,
    Value,
    Tiles,
    Handoff,
    Ours,
}
const WHYS: usize = 7;

/// What is known of a submission when it is sent.
pub(crate) struct Ask<'a> {
    /// Its number among the submissions started.
    pub(crate) number: u64,
    /// The list type of the title queue it was given to (`None`: ours).
    pub(crate) title: Option<u32>,
    /// [`READ`], [`STATE`], [`TWINS`], [`NOW`].
    pub(crate) holds: u8,
    /// It has sends to copies in the card's memory or a compare behind it.
    pub(crate) card: bool,
    /// Steps of it are done on the card behind the flights.
    pub(crate) steps: bool,
    /// Tiles were mapped while it was prepared.
    pub(crate) tiles: bool,
    /// The host textures its lists name.
    pub(crate) textures: &'a [usize],
    /// Host `Shadow` buffers written by this submission (`GpuWrite`, `Placed`,
    /// `declared`, `picked.written`, `card_dirty`).
    pub(crate) buffers_written: &'a [usize],
    /// Host `Shadow` buffers read by this submission (`Step::Refresh`,
    /// `picked.looked`).
    pub(crate) buffers_read: &'a [usize],
    /// The number of the submission whose bottom-of-pipe write met a wait
    /// it passed (0: none).
    pub(crate) after: u64,
}

/// Where a submission would go: the queue, the value signalled behind it
/// there, and the wait put before it, if one is needed (the other queue's
/// value, and why).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Placed {
    pub(crate) engine: Engine,
    pub(crate) value: u64,
    pub(crate) wait: Option<(u64, Why)>,
}

/// A submission as the plan remembers it: number, queue, value.
type Sent = (u64, Engine, u64);

/// How many submissions are remembered for the waits for memory values
/// (a frame has about thirty).
const REMEMBERED: usize = 4096;

/// The two queues' order ([`Plan::place`]).
#[derive(Default)]
pub(crate) struct Plan {
    /// The value signalled behind the last submission on each queue.
    sent: [u64; 2],
    /// The other queue's value each queue waits behind already.
    waited: [u64; 2],
    /// Each queue's last submission, and its last with copies in the
    /// card's memory.
    last: [Option<Sent>; 2],
    card: [Option<Sent>; 2],
    /// The last submission that named each texture.
    textures: HashMap<usize, Sent>,
    /// The last submission that wrote or read each `Shadow` buffer.
    buffers_written: HashMap<usize, Sent>,
    buffers_read: HashMap<usize, Sent>,
    /// The submissions lately, in order.
    recent: VecDeque<Sent>,
}

impl Plan {
    /// What `ask`, going to `engine`, has to come behind on the other queue:
    /// the highest value there, and why.
    fn need(&self, ask: &Ask, engine: Engine, finished: u64) -> Option<(u64, Why)> {
        let o = 1 - engine as usize;
        let mut need: Option<(u64, Why)> = None;
        let mut behind = |dep: Option<Sent>, why: Why| {
            if let Some((number, on, value)) = dep
                && on != engine
                && number > finished
                && need.is_none_or(|(v, _)| value > v)
            {
                need = Some((value, why));
            }
        };
        if ask.title.is_none() {
            behind(self.last[o], Why::Ours);
        }
        if ask.steps {
            behind(self.last[o], Why::Steps);
        }
        if ask.tiles {
            behind(self.last[o], Why::Tiles);
        }
        if ask.card {
            behind(self.card[o], Why::Card);
        }
        for t in ask.textures {
            behind(self.textures.get(t).copied(), Why::Texture);
        }
        for b in ask.buffers_written {
            behind(self.buffers_written.get(b).copied(), Why::Card);
            behind(self.buffers_read.get(b).copied(), Why::Card);
        }
        for b in ask.buffers_read {
            behind(self.buffers_written.get(b).copied(), Why::Card);
        }
        if ask.after > finished {
            let at = self.recent.partition_point(|s| s.0 < ask.after);
            behind(self.recent.get(at).copied().filter(|s| s.0 == ask.after), Why::Value);
        }
        need
    }

    /// Places the submission `ask` on `engine` ([`real`]): `value` is the
    /// value signalled behind it there. What comes back is the other
    /// queue's value to wait for first, if one is new.
    pub(crate) fn place_at(&mut self, ask: &Ask, engine: Engine, value: u64, finished: u64) -> Option<(u64, Why)> {
        let q = engine as usize;
        let wait = self.need(ask, engine, finished).filter(|&(v, _)| v > self.waited[q]);
        if let Some((v, _)) = wait {
            self.waited[q] = v;
        }
        self.sent[q] = value;
        self.note(ask, (ask.number, engine, value), finished);
        wait
    }

    /// Queue `engine` waits behind the other's `value` already.
    pub(crate) fn waited(&mut self, engine: Engine, value: u64) {
        let q = engine as usize;
        self.waited[q] = self.waited[q].max(value);
    }

    /// Places the submission `ask` sent now; `finished`: the submissions up to
    /// this number have finished (nothing waits for them).
    pub(crate) fn place(&mut self, ask: &Ask, finished: u64) -> Placed {
        let engine = match ask.title {
            Some(COMPUTE) if ask.holds & (STATE | TWINS) == 0 => Engine::Compute,
            _ => Engine::Direct,
        };
        let q = engine as usize;
        // What it has to come behind, on the other queue: the highest value.
        let mut need = self.need(ask, engine, finished);
        if engine == Engine::Compute && ask.holds & NOW != 0 {
            // A list of the direct queue's, after everything sent there,
            // with a signal of its own.
            self.sent[Engine::Direct as usize] += 1;
            let value = self.sent[Engine::Direct as usize];
            self.last[Engine::Direct as usize] = Some((u64::MAX, Engine::Direct, value));
            if need.is_none_or(|(v, _)| value > v) {
                need = Some((value, Why::Handoff));
            }
        }
        let wait = need.filter(|&(value, _)| value > self.waited[q]);
        if let Some((value, _)) = wait {
            self.waited[q] = value;
        }
        self.sent[q] += 1;
        let sent = (ask.number, engine, self.sent[q]);
        self.note(ask, sent, finished);
        Placed {
            engine,
            value: self.sent[q],
            wait,
        }
    }

    /// Remembers `sent` ([`Plan::need`] of later submissions).
    fn note(&mut self, ask: &Ask, sent: Sent, finished: u64) {
        let q = sent.1 as usize;
        self.last[q] = Some(sent);
        if ask.card {
            self.card[q] = Some(sent);
        }
        for &t in ask.textures {
            self.textures.insert(t, sent);
        }
        for &b in ask.buffers_written {
            self.buffers_written.insert(b, sent);
        }
        for &b in ask.buffers_read {
            self.buffers_read.insert(b, sent);
        }
        if self.textures.len() > 4 * REMEMBERED {
            self.textures.retain(|_, s| s.0 > finished);
        }
        if self.buffers_written.len() > 4 * REMEMBERED {
            self.buffers_written.retain(|_, s| s.0 > finished);
        }
        if self.buffers_read.len() > 4 * REMEMBERED {
            self.buffers_read.retain(|_, s| s.0 > finished);
        }
        self.recent.push_back(sent);
        if self.recent.len() > REMEMBERED {
            self.recent.pop_front();
        }
    }
}

/// Whether submissions are planned for two queues
/// (`VICTORY_ASYNC_QUEUE=plan`; off by default).
///
/// The gameplay frame is about 45 ms, and the card is busy for most of it
/// running about 11,000 small commands at 130-140 W of its 220: it waits on
/// itself more than it works. A frame timeline (tl.190) had the submission
/// the title waited for stand 7.2 ms sent and not begun, behind other work
/// on the one queue. The title runs part of its work on compute queues of
/// its own, beside its drawing, and on the console that work overlaps.
/// Whether giving it a host queue of its own is worth the work it takes is
/// what this plan is for: how many submissions would go there, how many
/// would stay for what they hold, and how many waits between the queues
/// it would take. `VICTORY_ASYNC_QUEUE=1` is the queue itself ([`real`]).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("VICTORY_ASYNC_QUEUE").as_deref() {
        Ok("plan") => {
            tracing::info!("submissions are planned for a compute queue beside the direct queue (VICTORY_ASYNC_QUEUE=plan); everything runs as before");
            true
        }
        Ok("1") => true,
        _ => false,
    })
}

/// Whether the title's compute queues' work runs on a compute queue of the
/// host's (`VICTORY_ASYNC_QUEUE=1`; [`super::engines`]): their lists are
/// recorded as compute lists, in the states a compute list may name (a
/// texture is read in the non-pixel read state alone), and a submission of
/// them goes there:
///
/// - what a compute list cannot do ahead of it goes to the direct queue
///   first: the moves of textures out of drawing states (their prelude's
///   part, [`COMPUTE_STATES`]) and the steps done on the card for it;
/// - then a signal on the direct queue, which the compute queue waits for:
///   everything sent to the direct queue before (by any path of ours:
///   uploads, tile mappings, copies in the card's memory) has run when the
///   compute lists begin, as with the one queue;
/// - the compute lists, and a signal of the compute queue's fence;
/// - the compare of copies in the card's memory behind them, if there is
///   one, on the direct queue, after a wait for that signal.
///
/// The direct queue's submissions wait for the compute queue only where
/// [`Plan`] finds a reason (copies in the card's memory, steps on the card,
/// a texture both name, a memory value a compute flight writes, ours):
/// that is where the two overlap.
pub(crate) fn real() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_ASYNC_QUEUE").is_ok_and(|v| v == "1"))
}

thread_local! {
    /// The title queue whose submission this thread sends now: its list
    /// type, and the submission a wait it passed relies on ([`for_title`]).
    static TITLE: std::cell::Cell<Option<(u32, u64)>> = const { std::cell::Cell::new(None) };
}

/// Runs `send`, which sends a submission of a title queue whose lists are of
/// type `kind`; `after` as in [`Ask::after`].
pub(crate) fn for_title<R>(kind: Option<u32>, after: u64, send: impl FnOnce() -> R) -> R {
    let was = TITLE.replace(kind.map(|k| (k, after)));
    let sent = send();
    TITLE.set(was);
    sent
}

/// The list type of the title queue whose submission this thread sends.
#[cfg(feature = "diagnostics")]
pub(crate) fn title_kind() -> Option<u32> {
    TITLE.get().map(|t| t.0)
}

/// Waits for memory values passed because a flight will write them, by the
/// title queue that passed them (its address) and the flight's number.
static AFTER: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// Queue `queue` passed `wait`: if a flight in the air meets it, its next
/// submission comes behind that flight.
pub(crate) fn value_passed(queue: usize, wait: &crate::list::ValueWait) {
    if !on() {
        return;
    }
    let Some(by) = super::late_met_by(wait) else {
        return;
    };
    let mut after = AFTER.lock().unwrap_or_else(|e| e.into_inner());
    match after.iter_mut().find(|a| a.0 == queue) {
        Some(a) => a.1 = a.1.max(by),
        None => after.push((queue, by)),
    }
}

/// What queue `queue`'s next submission comes behind ([`value_passed`]; 0:
/// nothing), taken.
pub(crate) fn take_after(queue: usize) -> u64 {
    if !on() {
        return 0;
    }
    let mut after = AFTER.lock().unwrap_or_else(|e| e.into_inner());
    match after.iter().position(|a| a.0 == queue) {
        Some(i) => after.swap_remove(i).1,
        None => 0,
    }
}

/// Tile mappings put on the direct queue so far ([`Ask::tiles`]).
static TILES: AtomicU64 = AtomicU64::new(0);

/// Tiles were mapped on the direct queue.
pub(crate) fn tiles_mapped() {
    TILES.fetch_add(1, Relaxed);
}

/// What [`Host::submit`](super::Host) finds out about a submission before
/// its lists' preludes move the textures' states.
pub(crate) struct Probe {
    title: Option<(u32, u64)>,
    holds: u8,
    textures: Vec<usize>,
    buffers_written: Vec<usize>,
    buffers_read: Vec<usize>,
    tiles: u64,
}

impl Probe {
    /// Notes additional `Shadow` buffers written during preparation (`card_dirty`,
    /// `declared`, `picked.written`).
    pub(crate) fn note_written_buffers(&mut self, buffers: impl IntoIterator<Item = usize>) {
        self.buffers_written.extend(buffers);
        self.buffers_written.sort_unstable();
        self.buffers_written.dedup();
    }

    /// Notes additional `Shadow` buffers read during preparation (`picked.looked`,
    /// `Step::Refresh`).
    pub(crate) fn note_read_buffers(&mut self, buffers: impl IntoIterator<Item = usize>) {
        self.buffers_read.extend(buffers);
        self.buffers_read.sort_unstable();
        self.buffers_read.dedup();
    }
}

/// Looks at the lists of a submission about to be prepared.
pub(crate) fn probe(runs: &[&super::HostList]) -> Probe {
    let mut holds = 0;
    let mut textures = Vec::new();
    let mut buffers_written = Vec::new();
    let mut has_ambient = false;
    for list in runs {
        let states = list.states.lock().unwrap_or_else(|e| e.into_inner());
        for (key, (usage, copy)) in states.iter() {
            textures.push(*key);
            holds |= holds_of(usage.first, usage.last);
            if copy.state.load(Relaxed) & !COMPUTE_STATES != 0 {
                holds |= NOW;
            }
        }
        drop(states);
        if list.has_ambient.load(Relaxed) {
            has_ambient = true;
        }
        if !list.twins.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            holds |= TWINS;
        }
        let deferred = list.deferred();
        for step in &deferred.copies {
            match step {
                super::Step::GpuWrite(shadow, ..) => {
                    buffers_written.push(std::sync::Arc::as_ptr(shadow) as usize);
                }
                super::Step::Placed(placed) => {
                    buffers_written.push(std::sync::Arc::as_ptr(&placed.shadow) as usize);
                }
                _ => {}
            }
        }
    }
    if has_ambient {
        textures.push(AMBIENT_KEY);
    }
    textures.sort_unstable();
    textures.dedup();
    buffers_written.sort_unstable();
    buffers_written.dedup();
    Probe {
        title: TITLE.get(),
        holds,
        textures,
        buffers_written,
        buffers_read: Vec::new(),
        tiles: TILES.load(Relaxed),
    }
}

static PLAN: Mutex<Option<Plan>> = Mutex::new(None);

/// Since the last frame line: submissions by the title queue's type (direct,
/// compute, copy, ours or not known); lists of the compute queues'; of
/// those submissions, the ones with [`READ`], [`STATE`], [`TWINS`], [`NOW`],
/// the ones placed on the compute queue, and those of them without a wait;
/// waits by [`Why`]; waits of the compute queue for the direct one.
static STATS: [AtomicU64; 12 + WHYS] = [const { AtomicU64::new(0) }; 12 + WHYS];
const LISTS: usize = 4;
const HELD: usize = 5;
const PLACED: usize = 9;
const FREE: usize = 10;
const COMPUTE_WAITS: usize = 11;
const WAITS: usize = 12;

/// Places a submission ([`Plan::place`]): `number` as in [`Ask::number`],
/// `card` and `steps` as there, `lists` its host lists, `finished` as there.
pub(crate) fn place(probe: Probe, number: u64, card: bool, steps: bool, lists: usize, finished: u64) {
    let title = probe.title.map(|t| t.0);
    let ask = Ask {
        number,
        title,
        holds: probe.holds,
        card,
        steps,
        tiles: TILES.load(Relaxed) != probe.tiles,
        textures: &probe.textures,
        buffers_written: &probe.buffers_written,
        buffers_read: &probe.buffers_read,
        after: probe.title.map_or(0, |t| t.1),
    };
    let placed = {
        let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
        plan.get_or_insert_with(Plan::default).place(&ask, finished)
    };
    let by = match title {
        Some(0) => 0,
        Some(COMPUTE) => 1,
        Some(3) => 2,
        _ => 3,
    };
    STATS[by].fetch_add(1, Relaxed);
    if title == Some(COMPUTE) {
        STATS[LISTS].fetch_add(lists as u64, Relaxed);
        for (i, bit) in [READ, STATE, TWINS, NOW].into_iter().enumerate() {
            if ask.holds & bit != 0 {
                STATS[HELD + i].fetch_add(1, Relaxed);
            }
        }
    }
    if placed.engine == Engine::Compute {
        STATS[PLACED].fetch_add(1, Relaxed);
        if placed.wait.is_none() {
            STATS[FREE].fetch_add(1, Relaxed);
        }
    }
    if let Some((_, why)) = placed.wait {
        STATS[WAITS + why as usize].fetch_add(1, Relaxed);
        if placed.engine == Engine::Compute {
            STATS[COMPUTE_WAITS].fetch_add(1, Relaxed);
        }
    }
}

/// With [`real`], since the last frame line: counts by the `R_` places, then
/// the direct queue's waits for the compute queue by [`Why`] from [`R_WHY`].
static REAL: [AtomicU64; R_WHY + WHYS] = [const { AtomicU64::new(0) }; R_WHY + WHYS];
/// Submissions on the compute queue.
pub(crate) const R_COMPUTE: usize = 0;
/// Of them, with a part on the direct queue first (moves out of drawing
/// states, steps on the card, uploads a compute list cannot make).
pub(crate) const R_AHEAD: usize = 1;
/// Of them, begun without waiting for everything the direct queue was given
/// (no part there, nothing of the layer's to upload).
pub(crate) const R_FREE: usize = 2;
/// Of them, the title's direct lists in them too (recorded across a switch of
/// [`active`]).
pub(crate) const R_MIXED: usize = 3;
/// Submissions on the direct queue.
pub(crate) const R_DIRECT: usize = 4;
/// Of them, waiting for the compute queue (for any reason).
pub(crate) const R_DIRECT_WAITED: usize = 5;
/// Waits of the direct queue for everything the compute queue was given,
/// ahead of uploads of the layer's: in a direct submission, and of the bytes
/// sent to copies in the card's memory (the rules in [`super::engines`]).
pub(crate) const R_OWN_UPLOADS: usize = 6;
pub(crate) const R_SYNC_UPLOADS: usize = 7;
/// Waits for the other queue's last submission with uploads of the layer's:
/// of the direct queue, of the compute queue.
pub(crate) const R_DIRECT_READS: usize = 8;
pub(crate) const R_COMPUTE_READS: usize = 9;
/// Textures compute lists read as they are, in both read states, with no
/// part on the direct queue for them (`HostList::preludes`).
pub(crate) const R_AS_IT_IS: usize = 10;
/// The first of the [`Why`] places.
const R_WHY: usize = 11;

/// Counts `what` (an `R_` place) for the frame line.
pub(crate) fn count(what: usize) {
    REAL[what].fetch_add(1, Relaxed);
}

/// With [`real`]: the plan's look at a submission as an [`Ask`].
fn ask_of<'a>(probe: &'a Probe, number: u64, card: bool, steps: bool) -> Ask<'a> {
    Ask {
        number,
        title: probe.title.map(|t| t.0),
        holds: probe.holds,
        card,
        steps,
        tiles: TILES.load(Relaxed) != probe.tiles,
        textures: &probe.textures,
        buffers_written: &probe.buffers_written,
        buffers_read: &probe.buffers_read,
        after: probe.title.map_or(0, |t| t.1),
    }
}

/// With [`real`]: the other queue's value a submission going to `engine` has
/// to wait for by the plan, and why (`None`: nothing new). `number`, `card`
/// and `steps` as in [`Ask`]; the wait is not noted until [`sent`].
pub(crate) fn need(probe: &Probe, number: u64, card: bool, steps: bool, engine: Engine, finished: u64) -> Option<(u64, Why)> {
    let ask = ask_of(probe, number, card, steps);
    let plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
    let q = engine as usize;
    plan.as_ref().and_then(|p| p.need(&ask, engine, finished).filter(|&(v, _)| v > p.waited[q]))
}

/// With [`real`]: the submission went to `engine`, with `value` signalled
/// behind it there, after its queue waited for the other's `waited` (0:
/// none); `why`: the plan's reason, if the wait was the plan's.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sent(probe: &Probe, number: u64, card: bool, steps: bool, engine: Engine, value: u64, waited: u64, why: Option<Why>, finished: u64) {
    let ask = ask_of(probe, number, card, steps);
    {
        let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
        let plan = plan.get_or_insert_with(Plan::default);
        plan.waited(engine, waited);
        plan.place_at(&ask, engine, value, finished);
    }
    match engine {
        Engine::Compute => count(R_COMPUTE),
        Engine::Direct => {
            count(R_DIRECT);
            if waited > 0 {
                count(R_DIRECT_WAITED);
            }
            if let Some(why) = why {
                REAL[R_WHY + why as usize].fetch_add(1, Relaxed);
            }
        }
    }
}

/// Whether the title's compute lists are recorded as compute lists now
/// ([`real`]; `crate::list::compute_list`). With
/// `VICTORY_ASYNC_AB=<seconds>` it changes every so many seconds, the
/// compute queue on first, and each phase's frames are logged at its end
/// ([`ab_frame`]): one run measures both in the same scenes.
pub(crate) fn active() -> bool {
    !AB_OFF.load(Relaxed)
}

static AB_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns the compute queue's use on or off from now on (the Swave mod menu;
/// lists recorded before keep their kind).
pub(crate) fn set_active(on: bool) {
    AB_OFF.store(!on, Relaxed);
}

/// The phase length of `VICTORY_ASYNC_AB` (`None`: no switching).
fn ab_seconds() -> Option<f64> {
    static SECONDS: OnceLock<Option<f64>> = OnceLock::new();
    *SECONDS.get_or_init(|| {
        let s = std::env::var("VICTORY_ASYNC_AB").ok()?.trim().parse::<f64>().ok().filter(|s| *s >= 5.0)?;
        tracing::info!(seconds = s, "the compute queue is switched on and off every so many seconds (VICTORY_ASYNC_AB)");
        Some(s)
    })
}

/// What a phase of [`active`] has seen: its start, frames' times and draws.
struct AbPhase {
    started: std::time::Instant,
    last: Option<std::time::Instant>,
    frames: Vec<f32>,
    draws: u64,
}

/// Since the start, per side (on, off): frames, their milliseconds, draws.
static AB_SUMS: Mutex<[(u64, f64, u64); 2]> = Mutex::new([(0, 0.0, 0); 2]);

/// A frame of the title's began (`crate::frame::pacing`); `draws`: the draws
/// of ours so far ([`crate::draw::drawn`]).
pub(crate) fn ab_frame(draws: u64) {
    let Some(seconds) = ab_seconds().filter(|_| real()) else {
        return;
    };
    static PHASE: Mutex<Option<(AbPhase, u64)>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let mut phase = PHASE.lock().unwrap_or_else(|e| e.into_inner());
    let (p, drawn_at) = phase.get_or_insert_with(|| {
        (AbPhase { started: now, last: None, frames: Vec::new(), draws: 0 }, draws)
    });
    // The phase's first second is left out: lists of the other side still run.
    if let Some(last) = p.last.replace(now)
        && now.duration_since(p.started).as_secs_f64() > 1.0
    {
        let ms = now.duration_since(last).as_secs_f32() * 1e3;
        if ms < 2000.0 {
            p.frames.push(ms);
            p.draws += draws.saturating_sub(*drawn_at);
        }
    }
    *drawn_at = draws;
    if now.duration_since(p.started).as_secs_f64() < seconds {
        return;
    }
    let on = active();
    let mut frames = std::mem::take(&mut p.frames);
    let n = frames.len();
    if n >= 20 {
        let sum: f32 = frames.iter().sum();
        frames.sort_unstable_by(|a, b| b.total_cmp(a));
        let rate = |slice: &[f32]| 1000.0 * slice.len() as f32 / slice.iter().sum::<f32>().max(1e-3);
        let draws = p.draws as f64 / n as f64;
        let mut sums = AB_SUMS.lock().unwrap_or_else(|e| e.into_inner());
        let side = &mut sums[usize::from(!on)];
        side.0 += n as u64;
        side.1 += f64::from(sum);
        side.2 += p.draws;
        let fps = |s: (u64, f64, u64)| if s.1 > 0.0 { 1000.0 * s.0 as f64 / s.1 } else { 0.0 };
        let per_draw = |s: (u64, f64, u64)| if s.2 > 0 { 1000.0 * s.1 / s.2 as f64 } else { 0.0 };
        tracing::info!(
            "compute queue {} for {:.0} s (VICTORY_ASYNC_AB): {:.1} fps, 10% low {:.1}, 1% low {:.1}, {draws:.0} draws a frame, \
             {:.2} us a draw; since the start: on {:.1} fps at {:.2} us a draw ({} frames), off {:.1} fps at {:.2} us a draw ({} frames)",
            if on { "on" } else { "off" },
            seconds,
            rate(&frames),
            rate(&frames[..(n / 10).max(1)]),
            rate(&frames[..(n / 100).max(1)]),
            1000.0 * f64::from(sum) / p.draws.max(1) as f64,
            fps(sums[0]),
            per_draw(sums[0]),
            sums[0].0,
            fps(sums[1]),
            per_draw(sums[1]),
            sums[1].0,
        );
    }
    AB_OFF.store(on, Relaxed);
    *p = AbPhase { started: now, last: None, frames: Vec::new(), draws: 0 };
}

/// [`line`] with [`real`].
fn real_line(frames: f64) {
    let s: Vec<f64> = REAL.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
    let w = |why: Why| s[R_WHY + why as usize];
    tracing::info!(
        "two host queues per frame (VICTORY_ASYNC_QUEUE=1): {:.1} submissions on the compute queue ({:.1} with a part on the          direct queue first, {:.1} begun without waiting for all the direct queue was given, {:.1} with direct lists of the title's          too); {:.1} on the direct queue, {:.1} of them waited for the compute queue: for copies in the card's memory {:.1}, steps          on the card {:.1}, textures {:.1}, memory values a compute flight writes {:.1}, tile mappings {:.1}, ours {:.1}; uploads of          ours behind all the other queue was given: in a direct submission {:.1}, sent to copies in the card's memory {:.1}; waits          for the other queue's last uploads: of the direct queue {:.1}, of the compute queue {:.1}; textures compute lists read as they are {:.1}; since the start, drawing states         compute lists asked for and were not given {}, depth twins they did not bring up to date {}",
        s[R_COMPUTE],
        s[R_AHEAD],
        s[R_FREE],
        s[R_MIXED],
        s[R_DIRECT],
        s[R_DIRECT_WAITED],
        w(Why::Card),
        w(Why::Steps),
        w(Why::Texture),
        w(Why::Value),
        w(Why::Tiles),
        w(Why::Ours),
        s[R_OWN_UPLOADS],
        s[R_SYNC_UPLOADS],
        s[R_DIRECT_READS],
        s[R_COMPUTE_READS],
        s[R_AS_IT_IS],
        REFUSED[0].load(Relaxed),
        REFUSED[1].load(Relaxed),
    );
}

/// For the frame-rate line.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    if real() {
        real_line(frames);
        return;
    }
    let s: Vec<f64> = STATS.iter().map(|s| s.swap(0, Relaxed) as f64 / frames).collect();
    let waits: f64 = s[WAITS..].iter().sum();
    tracing::info!(
        "two host queues, planned per frame (VICTORY_ASYNC_QUEUE; everything runs on the direct queue): submissions of the \
         title's direct queue {:.1}, of its compute queues {:.1} ({:.1} lists), of its copy queues {:.1}, ours or not known {:.1}; \
         of the compute queues' submissions, {:.1} read a texture in both read states (a compute list would name the first \
         alone), {:.1} begin or end a texture in a drawing state and {:.1} copy depth twins (both stay on the direct queue), \
         {:.1} name a texture in a drawing state now (moved on the direct queue first); {:.1} would go to a compute queue, \
         {:.1} of them without a wait; waits between the queues {waits:.1}, {:.1} of them by the compute queue: for copies in \
         the card's memory {:.1}, steps on the card {:.1}, textures {:.1}, memory values a flight of the other queue writes \
         {:.1}, tile mappings {:.1}, a texture's state moved first {:.1}, ours {:.1}",
        s[0],
        s[1],
        s[LISTS],
        s[2],
        s[3],
        s[HELD],
        s[HELD + 1],
        s[HELD + 2],
        s[HELD + 3],
        s[PLACED],
        s[FREE],
        s[COMPUTE_WAITS],
        s[WAITS + Why::Card as usize],
        s[WAITS + Why::Steps as usize],
        s[WAITS + Why::Texture as usize],
        s[WAITS + Why::Value as usize],
        s[WAITS + Why::Tiles as usize],
        s[WAITS + Why::Handoff as usize],
        s[WAITS + Why::Ours as usize],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_uninterrupted_compute_reads_can_keep_both_shader_read_states() {
        let mut usage = super::super::ListTextureStates::new(0x40);
        assert_eq!(usage.record(0x40), None);
        assert!(usage.only_compute_reads());
        assert_eq!(usage.record(0x8), Some(0x40));
        assert_eq!(usage.record(0x40), Some(0x8));
        assert!(!usage.only_compute_reads());
    }

    fn ask(number: u64, title: Option<u32>) -> Ask<'static> {
        Ask {
            number,
            title,
            holds: 0,
            card: false,
            steps: false,
            tiles: false,
            textures: &[],
            buffers_written: &[],
            buffers_read: &[],
            after: 0,
        }
    }

    const DIRECT: Option<u32> = Some(0);
    const COMPUTE_QUEUE: Option<u32> = Some(COMPUTE);

    /// The title's direct and copy queues stay on the direct queue, its
    /// compute queues go to the compute queue; each queue counts its own
    /// values, and nothing waits where nothing is shared.
    #[test]
    fn queues_are_kept_apart_and_count_their_own_values() {
        let mut plan = Plan::default();
        let a = plan.place(&ask(1, DIRECT), 0);
        let b = plan.place(&ask(2, COMPUTE_QUEUE), 0);
        let c = plan.place(&ask(3, Some(3)), 0);
        let d = plan.place(&ask(4, COMPUTE_QUEUE), 0);
        assert_eq!((a.engine, a.value, a.wait), (Engine::Direct, 1, None));
        assert_eq!((b.engine, b.value, b.wait), (Engine::Compute, 1, None));
        assert_eq!((c.engine, c.value), (Engine::Direct, 2));
        assert_eq!((d.engine, d.value, d.wait), (Engine::Compute, 2, None));
    }

    /// A texture named on both queues: the second comes behind the first,
    /// on the other queue; on the same queue the order is the queue's.
    #[test]
    fn a_texture_shared_between_the_queues_is_waited_for() {
        let mut plan = Plan::default();
        let t = [0x1000usize];
        plan.place(&Ask { textures: &t, ..ask(1, DIRECT) }, 0);
        plan.place(&Ask { textures: &t, ..ask(2, DIRECT) }, 0);
        let c = plan.place(&Ask { textures: &t, ..ask(3, COMPUTE_QUEUE) }, 0);
        assert_eq!(c.wait, Some((2, Why::Texture)));
        let d = plan.place(&Ask { textures: &t, ..ask(4, DIRECT) }, 0);
        assert_eq!((d.engine, d.wait), (Engine::Direct, Some((1, Why::Texture))));
        let e = plan.place(&Ask { textures: &t, ..ask(5, DIRECT) }, 0);
        assert_eq!(e.wait, None, "named last on the same queue");
    }

    /// A wait for a value the queue waits behind already is left out, and so
    /// is one for a submission that has finished.
    #[test]
    fn waits_are_only_put_where_they_are_new() {
        let mut plan = Plan::default();
        let (t, u) = ([1usize], [2usize]);
        plan.place(&Ask { textures: &t, ..ask(1, DIRECT) }, 0);
        plan.place(&Ask { textures: &u, ..ask(2, DIRECT) }, 0);
        let c = plan.place(&Ask { textures: &u, ..ask(3, COMPUTE_QUEUE) }, 0);
        assert_eq!(c.wait, Some((2, Why::Texture)));
        // Texture 1 was last named by the direct queue's 1: behind it already.
        let d = plan.place(&Ask { textures: &t, ..ask(4, COMPUTE_QUEUE) }, 0);
        assert_eq!(d.wait, None);
        plan.place(&Ask { textures: &t, ..ask(5, DIRECT) }, 0);
        // Submission 5 has finished: nothing to wait for.
        let f = plan.place(&Ask { textures: &t, ..ask(6, COMPUTE_QUEUE) }, 5);
        assert_eq!(f.wait, None);
    }

    /// Copies in the card's memory chain the queues: a submission with them
    /// comes behind the other queue's last one with them, not behind the rest.
    #[test]
    fn copies_in_the_cards_memory_are_sent_in_one_order() {
        let mut plan = Plan::default();
        plan.place(&Ask { card: true, ..ask(1, DIRECT) }, 0);
        plan.place(&ask(2, DIRECT), 0);
        let c = plan.place(&Ask { card: true, ..ask(3, COMPUTE_QUEUE) }, 0);
        assert_eq!(c.wait, Some((1, Why::Card)));
        let d = plan.place(&ask(4, COMPUTE_QUEUE), 0);
        assert_eq!(d.wait, None);
        let e = plan.place(&Ask { card: true, ..ask(5, DIRECT) }, 0);
        assert_eq!(e.wait, Some((1, Why::Card)), "behind the compute queue's first, its only one with copies");
    }

    /// Steps on the card, tile mappings and submissions of ours come behind
    /// everything the other queue was given.
    #[test]
    fn steps_tiles_and_ours_wait_for_everything_before() {
        let mut plan = Plan::default();
        plan.place(&ask(1, COMPUTE_QUEUE), 0);
        plan.place(&ask(2, COMPUTE_QUEUE), 0);
        let s = plan.place(&Ask { steps: true, ..ask(3, DIRECT) }, 0);
        assert_eq!(s.wait, Some((2, Why::Steps)));
        plan.place(&ask(4, COMPUTE_QUEUE), 0);
        let o = plan.place(&ask(5, None), 0);
        assert_eq!((o.engine, o.wait), (Engine::Direct, Some((3, Why::Ours))));
        plan.place(&ask(6, DIRECT), 0);
        let t = plan.place(&Ask { tiles: true, ..ask(7, COMPUTE_QUEUE) }, 0);
        assert_eq!(t.wait, Some((3, Why::Tiles)));
    }

    /// A wait for a memory value passed because a flight will write it: behind
    /// that flight if it is on the other queue, nothing if it is on the same
    /// one or has finished.
    #[test]
    fn a_value_a_flight_writes_is_waited_for_on_the_other_queue() {
        let mut plan = Plan::default();
        plan.place(&ask(1, DIRECT), 0);
        plan.place(&ask(2, COMPUTE_QUEUE), 0);
        plan.place(&ask(3, DIRECT), 0);
        let a = plan.place(&Ask { after: 1, ..ask(4, COMPUTE_QUEUE) }, 0);
        assert_eq!(a.wait, Some((1, Why::Value)));
        let b = plan.place(&Ask { after: 2, ..ask(5, COMPUTE_QUEUE) }, 0);
        assert_eq!(b.wait, None, "the same queue");
        let c = plan.place(&Ask { after: 4, ..ask(6, DIRECT) }, 4);
        assert_eq!(c.wait, None, "finished");
        let d = plan.place(&Ask { after: 5, ..ask(7, DIRECT) }, 4);
        assert_eq!(d.wait, Some((3, Why::Value)));
    }

    /// A compute submission whose lists hold what a compute list cannot stays
    /// on the direct queue; one that names a texture in a drawing state has
    /// that state moved on the direct queue first, behind everything there.
    #[test]
    fn what_a_compute_list_cannot_hold_keeps_it_on_the_direct_queue() {
        let mut plan = Plan::default();
        plan.place(&ask(1, DIRECT), 0);
        for holds in [STATE, TWINS, STATE | READ] {
            let p = plan.place(&Ask { holds, ..ask(2, COMPUTE_QUEUE) }, 0);
            assert_eq!(p.engine, Engine::Direct);
        }
        let r = plan.place(&Ask { holds: READ, ..ask(3, COMPUTE_QUEUE) }, 0);
        assert_eq!((r.engine, r.wait), (Engine::Compute, None));
        let n = plan.place(&Ask { holds: NOW, ..ask(4, COMPUTE_QUEUE) }, 0);
        // Direct: 1, then the three kept, then the handoff's own signal.
        assert_eq!((n.engine, n.wait), (Engine::Compute, Some((5, Why::Handoff))));
        let after = plan.place(&ask(5, DIRECT), 0);
        assert_eq!(after.value, 6);
    }

    /// With the queue itself the values are the submission count's: the
    /// direct queue waits for a compute submission's value where they share
    /// a texture, once, and not behind what the compute queue already
    /// waited for.
    #[test]
    fn placed_at_the_counts_values() {
        let mut plan = Plan::default();
        let t = [0x40usize];
        // Direct 1 (signal 1); compute 2 waits for direct 3, signals 4.
        assert_eq!(plan.place_at(&Ask { textures: &t, ..ask(1, DIRECT) }, Engine::Direct, 1, 0), None);
        plan.waited(Engine::Compute, 3);
        assert_eq!(plan.place_at(&Ask { textures: &t, ..ask(2, COMPUTE_QUEUE) }, Engine::Compute, 4, 0), None);
        // Direct 3 names the texture: behind the compute queue's 4.
        let w = plan.place_at(&Ask { textures: &t, ..ask(3, DIRECT) }, Engine::Direct, 5, 0);
        assert_eq!(w, Some((4, Why::Texture)));
        // Again: waited already.
        assert_eq!(plan.place_at(&Ask { textures: &t, ..ask(4, DIRECT) }, Engine::Direct, 6, 0), None);
        // Finished: nothing to wait for.
        plan.place_at(&Ask { textures: &t, ..ask(5, COMPUTE_QUEUE) }, Engine::Compute, 8, 0);
        assert_eq!(plan.place_at(&Ask { textures: &t, ..ask(6, DIRECT) }, Engine::Direct, 9, 5), None);
    }

    /// A `Shadow` buffer written on compute makes direct reads/writes wait;
    /// concurrent reads on both queues stay independent until one writes.
    #[test]
    fn shared_buffers_serialize_writes_across_queues() {
        let mut plan = Plan::default();
        let buf = [0x800usize];
        // Two concurrent readers do not block each other.
        assert_eq!(plan.place_at(&Ask { buffers_read: &buf, ..ask(1, DIRECT) }, Engine::Direct, 1, 0), None);
        assert_eq!(plan.place_at(&Ask { buffers_read: &buf, ..ask(2, COMPUTE_QUEUE) }, Engine::Compute, 2, 0), None);
        // Compute writes buffer (signal 3), direct reads same buffer -> waits on 3.
        assert_eq!(plan.place_at(&Ask { buffers_written: &buf, ..ask(3, COMPUTE_QUEUE) }, Engine::Compute, 3, 0), None);
        let w = plan.place_at(&Ask { buffers_read: &buf, ..ask(4, DIRECT) }, Engine::Direct, 4, 0);
        assert_eq!(w, Some((3, Why::Card)));
        // Compute reads buffer (signal 5), direct writes same buffer -> waits on 5.
        assert_eq!(plan.place_at(&Ask { buffers_read: &buf, ..ask(5, COMPUTE_QUEUE) }, Engine::Compute, 5, 0), None);
        let w = plan.place_at(&Ask { buffers_written: &buf, ..ask(6, DIRECT) }, Engine::Direct, 6, 0);
        assert_eq!(w, Some((5, Why::Card)));
    }

    #[test]
    fn ambient_lists_serialize_between_compute_and_direct() {
        let Some(host) = super::super::host() else { return };
        let compute = host.new_list_of(true).unwrap();
        let direct = host.new_list().unwrap();
        compute.note_ambient();
        direct.note_ambient();
        let p_c = for_title(COMPUTE_QUEUE, 0, || probe(&[&compute]));
        let p_d = for_title(DIRECT, 0, || probe(&[&direct]));
        assert!(p_c.textures.contains(&AMBIENT_KEY));
        assert!(p_d.textures.contains(&AMBIENT_KEY));
        let mut plan = Plan::default();
        let c_ask = ask_of(&p_c, 1, false, false);
        assert_eq!(plan.place_at(&c_ask, Engine::Compute, 1, 0), None);
        let d_ask = ask_of(&p_d, 2, false, false);
        assert_eq!(plan.place_at(&d_ask, Engine::Direct, 2, 0), Some((1, Why::Texture)));
        compute.close();
        direct.close();
        compute.reset();
        direct.reset();
    }

    /// What a compute list names: the non-pixel read alone of the two read
    /// states, nothing of a drawing state.
    #[test]
    fn compute_lists_name_compute_states() {
        assert_eq!(compute_state(0x40 | 0x80), 0x40);
        assert_eq!(compute_state(0x20 | 0x40 | 0x80), 0x40);
        assert_eq!(compute_state(0x8), 0x8);
        assert_eq!(compute_state(0x400), 0x400);
        assert_eq!(compute_state(0x4), 0);
        assert!(compute_legal(0) && compute_legal(0x8 | 0x40) && !compute_legal(0x80) && !compute_legal(0x4));
    }

    /// The states a list begins and ends a texture with: the compute ones
    /// pass, the pixel shader's read alone is a read, anything else drawing.
    #[test]
    fn states_are_sorted_into_what_a_compute_list_may_name() {
        assert_eq!(holds_of(0x8, 0x40), 0);
        assert_eq!(holds_of(0x40 | 0x80, 0x8), READ);
        assert_eq!(holds_of(0x4, 0x40), STATE);
        assert_eq!(holds_of(0x20 | 0x40 | 0x80, 0x40), STATE);
        assert_eq!(holds_of(0x0, 0x800), 0);
    }
}
