//! Trainer hooks and live entity/wardrobe/vehicle/weapon state for the Swave mod menu.
//! All memory reads go through `peek` (`ReadProcessMemory`) so uninitialized or
//! transient pointers fail cleanly instead of faulting the title.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Instant;

use victory_gpu::{Feature, Job, MenuSnapshot};

use super::trainer_names::{CLOTH_CATS, WEAPON_NAMES};

// Verified RVAs for game_scarlett_master.exe (base 0x140000000, image size 0x0b06d000).
const PLAYER: usize = 0x0ab5_6e38;
const CUR_VEH: usize = 0x0ab7_60c8;
const POOL: usize = 0x0abb_6918;
const POOLS_BY_TYPE: usize = 0x0abb_e7c0;

const MODEL_HASH_BUCKETS_N: usize = 0x076d_5cd4;
const MODEL_HASH_BUCKETS: usize = 0x076d_5cd8;
const GET_MODEL_INFO: usize = 0x04e9_29d0;
const SPAWN_VEHICLE: usize = 0x0301_1d30;
const FIX_VEHICLE: usize = 0x01d1_b1c0;
const FIX_VEHICLE_WHEELS: usize = 0x03d2_e580;
const RESET_VEHICLE_DEFORMATION: usize = 0x04aa_4b50;
const DELETE_ENTITY_ASYNC: usize = 0x009e_a7e0;
const SET_VEH_ENGINE: usize = 0x04aa_2230;

const COMP_DMG: usize = 0x04e7_26b0;
const COMP_12: usize = 0x04e5_9150;
const COMP_21: usize = 0x04f6_64d0;
const COMP_WPN: usize = 0x04ed_a700;
const COMP_PINFO: usize = 0x00d0_1e10;
const COMP_VEH_DIRT: usize = 0x04db_7a10;
const COMP_VEH_DMG: usize = 0x04ec_8c40;
const COMP_VEH_INVINC: usize = 0x04db_6340;
const COMP_VEH_POWER: usize = 0x0505_72a0;

const SET_PED_INFINITE_AMMO_CLIP: usize = 0x04be_0610;
const GIVE_WEAPON_TO_PED: usize = 0x04be_0680;
const SET_PED_CAN_RAGDOLL: usize = 0x04be_32c0;
const CLEAR_PED_PROOFS: usize = 0x04be_4460;
const WRITE_PROOF_SLOT: usize = 0x0062_fb00;
const PROOF_MASK_INIT: usize = 0x0062_fc50;
const SET_WEAPON_MGR_FLAG: usize = 0x00a7_c530;
const CUR_STORY_ID: usize = 0x05cd_08e0;

const CAM_FWD: usize = 0x0a02_cf50;
const TIMESCALE_GAME: usize = 0x0ab4_9e78;
const TIMESCALE_CHEAT: usize = 0x07f0_28e0;
const DENSITY_FLOATS: [usize; 6] = [
    0x0a4a_7d14,
    0x0a4a_7d18,
    0x0a4a_7d1c,
    0x0a4a_7d20,
    0x0a4a_7d24,
    0x0a4a_7d3c,
];
const BLIP_MGR: usize = 0x0a95_1458;
const WPN_TABLE_ROOT: usize = 0x08fe_3c70;
const CUTSCENE_CMD_4: usize = 0x028c_0f40;
const CUTSCENE_CMD_8: usize = 0x028c_0ca0;
const REPLAY_CMD: usize = 0x0301_36e0;

const STATS_MASK: usize = 0x0ab7_6ad0;
const STATS_TABLE: usize = 0x0ab7_6ad8;

const PED_APPEARANCE: usize = 0x00fe_83b0;
const WARDROBE_LOOKUP: usize = 0x0006_5fb0;
const REMOVE_APPEARANCE_ITEMS: usize = 0x0279_8b60;
const PRESET_ALLOC: usize = 0x01ad_8d40;
const PRESET_VALID: usize = 0x01aa_b2b0;
const PRESET_CLONE_PED: usize = 0x01ad_8e10;
const PRESET_ADD_ITEM: usize = 0x01d8_e120;
const PRESET_COMPILE: usize = 0x0279_93d0;
const PRESET_APPLY: usize = 0x0277_82f0;
const PRESET_FREE: usize = 0x0277_24c0;

const TAG_CLASS: u32 = 0x2d49_7cdb;
const TAG_REGION: u32 = 0xb2d4_d13d;
const GARMENT: u32 = joaat(b"garment");
const UPPER: u32 = joaat(b"upper");

const MANDY_HASH: u64 = 0xd7c0_cdff; // cs_mandy joaat32 fallback lookup
const MANDY_ALT: u64 = 0x03a8_85e6; // mandy joaat32
const LUCIA_STORY_ID: u32 = 0xd058_819f;

/// Known Rockstar debug cheat vehicle hashes with labels (`0x0301_1ce0`..`0x0301_3470`).
const BUILTIN_VEHICLES: [(u64, &str); 4] = [
    (0x1d27_91ce_e56c_976b, "Cheat Vehicle 1"),
    (0x71c4_65a1_4056_5342, "Cheat Vehicle 4"),
    (0xc39f_87f8_ecbd_a3fb, "Cheat Vehicle 5"),
    (0x0000_0000_0000_0000, "Current Cheat Selection"),
];

#[derive(Clone, Debug)]
struct SavedPerson {
    label: String,
    model_hash: u64,
    items: Vec<[u32; 5]>,
}

struct TrainerState {
    features: u32,
    rel_mode: u8,
    crim_mode: u8,
    locked_rel: Option<i32>,
    locked_crim: Option<i32>,
    last_removed_clothes: Vec<[u32; 5]>,
    remembered_clothes: BTreeSet<u32>,
    remembered_loaded: bool,
    original_look: Option<SavedPerson>,
    original_story_id: Option<u32>,
    saved_people: Vec<SavedPerson>,
    cached_vehicles: Vec<(u64, String)>,
    cached_weapons: Vec<(u32, String)>,
    last_snapshot: Instant,
    last_tick: Instant,
    noclip_pos: Option<[f32; 3]>,
}

impl Default for TrainerState {
    fn default() -> Self {
        Self {
            features: Feature::VehicleEngine.bit(),
            rel_mode: 0,
            crim_mode: 0,
            locked_rel: None,
            locked_crim: None,
            last_removed_clothes: Vec::new(),
            remembered_clothes: BTreeSet::new(),
            remembered_loaded: false,
            original_look: None,
            original_story_id: None,
            saved_people: Vec::new(),
            cached_vehicles: Vec::new(),
            cached_weapons: Vec::new(),
            last_snapshot: Instant::now() - std::time::Duration::from_secs(10),
            last_tick: Instant::now(),
            noclip_pos: None,
        }
    }
}

static STATE: LazyLock<Mutex<TrainerState>> = LazyLock::new(|| Mutex::new(TrainerState::default()));

const fn joaat(bytes: &[u8]) -> u32 {
    let mut h = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        let b = if bytes[i] >= b'A' && bytes[i] <= b'Z' { bytes[i] + 32 } else { bytes[i] };
        h = h.wrapping_add(b as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn peek<T: Copy + Default>(at: usize) -> Option<T> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at < 0x10000 {
        return None;
    }
    let mut out = T::default();
    let mut got = 0;
    // SAFETY: OS validates the readable address range before copying.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), at as _, (&raw mut out).cast(), size_of::<T>(), &mut got)
    };
    (ok != 0 && got == size_of::<T>()).then_some(out)
}

fn poke<T: Copy>(at: usize, val: T) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if at < 0x10000 {
        return false;
    }
    // SAFETY: OS checks page writeability before committing.
    unsafe {
        WriteProcessMemory(GetCurrentProcess(), at as _, (&raw const val).cast(), size_of::<T>(), std::ptr::null_mut()) != 0
    }
}

fn lookup_sorted(table: &[(u32, &'static str)], hash: u32) -> Option<&'static str> {
    table.binary_search_by_key(&hash, |&(k, _)| k).ok().map(|i| table[i].1)
}

fn has_feat(bits: u32, f: Feature) -> bool {
    bits & f.bit() != 0
}

fn remembered_file() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join("victory").join("swave_remembered_clothes.txt"))
}

fn ensure_remembered_loaded(st: &mut TrainerState) {
    if st.remembered_loaded {
        return;
    }
    st.remembered_loaded = true;
    let Some(path) = remembered_file() else { return };
    if let Ok(txt) = std::fs::read_to_string(path) {
        for line in txt.lines() {
            let s = line.trim().strip_prefix("0x").unwrap_or(line.trim());
            if let Ok(id) = u32::from_str_radix(s, 16) {
                st.remembered_clothes.insert(id);
            }
        }
    }
}

fn save_remembered(st: &TrainerState) {
    let Some(path) = remembered_file() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body: Vec<String> = st.remembered_clothes.iter().map(|id| format!("{id:08x}")).collect();
    let _ = std::fs::write(path, body.join("\n"));
}

fn ped_ptr(base: usize) -> Option<usize> {
    peek::<usize>(base + PLAYER).filter(|&p| p > 0x10000)
}

fn ped_handle(ped: usize) -> Option<u32> {
    peek::<u32>(ped + 0x9c).filter(|&h| h != 0 && h != 0x1ffff)
}

fn cur_veh(base: usize) -> Option<usize> {
    peek::<usize>(base + CUR_VEH).filter(|&v| v > 0x10000)
}

fn entity_pos(ent: usize) -> Option<[f32; 3]> {
    let lx = peek::<f32>(ent + 0x70)?;
    let ly = peek::<f32>(ent + 0x74)?;
    let lz = peek::<f32>(ent + 0x78)?;
    let sx = peek::<i16>(ent + 0x7c)?;
    let sy = peek::<i16>(ent + 0x7e)?;
    Some([sx as f32 * 32.0 + lx, sy as f32 * 32.0 + ly, lz])
}

fn write_sector_pos(base_ptr: usize, lx: f32, ly: f32, lz: f32, sx: i16, sy: i16) {
    poke(base_ptr, lx);
    poke(base_ptr + 4, ly);
    poke(base_ptr + 8, lz);
    poke(base_ptr + 12, sx);
    poke(base_ptr + 14, sy);
}

fn entity_collider(ent: usize) -> Option<usize> {
    let ph_inst = peek::<usize>(ent + 0x38).filter(|&p| p > 0x10000)?;
    peek::<usize>(ph_inst + 0x28).filter(|&p| p > 0x10000)
}

fn set_entity_pos_sync(ent: usize, pos: [f32; 3], zero_vel: bool) {
    let sx = (pos[0] / 32.0).round().clamp(-32767.0, 32767.0) as i16;
    let sy = (pos[1] / 32.0).round().clamp(-32767.0, 32767.0) as i16;
    let lx = pos[0] - sx as f32 * 32.0;
    let ly = pos[1] - sy as f32 * 32.0;
    let lz = pos[2];
    write_sector_pos(ent + 0x70, lx, ly, lz, sx, sy);
    if let Some(ph_inst) = peek::<usize>(ent + 0x38).filter(|&p| p > 0x10000) {
        write_sector_pos(ph_inst + 0x80, lx, ly, lz, sx, sy);
        if let Some(col) = peek::<usize>(ph_inst + 0x28).filter(|&p| p > 0x10000) {
            write_sector_pos(col + 0x30, lx, ly, lz, sx, sy);
            write_sector_pos(col + 0x70, lx, ly, lz, sx, sy);
            if zero_vel {
                poke(col + 0x80, [0.0f32; 4]);
                poke(col + 0x90, [0.0f32; 4]);
            }
        }
    }
}

fn set_entity_pos(ent: usize, pos: [f32; 3]) {
    set_entity_pos_sync(ent, pos, true);
}

fn set_entity_rot_sync(ent: usize, right: [f32; 4], fwd: [f32; 4], up: [f32; 4]) {
    poke(ent + 0x40, right);
    poke(ent + 0x50, fwd);
    poke(ent + 0x60, up);
    if let Some(ph_inst) = peek::<usize>(ent + 0x38).filter(|&p| p > 0x10000) {
        poke(ph_inst + 0x50, right);
        poke(ph_inst + 0x60, fwd);
        poke(ph_inst + 0x70, up);
        if let Some(col) = peek::<usize>(ph_inst + 0x28).filter(|&p| p > 0x10000) {
            poke(col, right);
            poke(col + 0x10, fwd);
            poke(col + 0x20, up);
            poke(col + 0x40, right);
            poke(col + 0x50, fwd);
            poke(col + 0x60, up);
            poke(col + 0x90, [0.0f32; 4]);
        }
    }
}

fn wardrobe_has_tag(lookup: extern "C" fn(u8, u32) -> usize, mut item_id: u32, tag_key: u32, tag_val: u32) -> bool {
    for _ in 0..16 {
        if item_id == 0 {
            break;
        }
        let rec = lookup(0, item_id);
        if rec < 0x10000 {
            break;
        }
        let cnt = peek::<u16>(rec + 0x38).unwrap_or(0) as usize;
        let ptr = peek::<usize>(rec + 0x30).unwrap_or(0);
        if ptr > 0x10000 && cnt > 0 && cnt < 256 {
            for idx in 0..cnt {
                let entry = ptr + idx * 0x18;
                if peek::<u32>(entry) == Some(tag_key) {
                    let vcnt = peek::<u32>(entry + 0xc).unwrap_or(0) as usize;
                    let vptr = peek::<usize>(entry + 0x10).unwrap_or(0);
                    if vptr > 0x10000 && vcnt > 0 && vcnt <= 64 {
                        for vi in 0..vcnt {
                            if peek::<u32>(vptr + vi * 4) == Some(tag_val) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
        item_id = peek::<u32>(rec + 4).unwrap_or(0);
    }
    false
}

fn is_top_garment(lookup: extern "C" fn(u8, u32) -> usize, item_id: u32, cat18: u32) -> bool {
    const TOP_CATS: &[u32] = &[
        joaat(b"tshirts"),
        joaat(b"shirts"),
        joaat(b"tanktops"),
        joaat(b"hoodies"),
        joaat(b"jackets"),
        joaat(b"coats"),
        joaat(b"vests"),
        joaat(b"basetops"),
        joaat(b"sweatshirts"),
        joaat(b"bras"),
        joaat(b"lingerie"),
        joaat(b"fullbody"),
        0xe067_789f,
        0x1fa3_2872,
        0x96b7_9275,
        0xac64_1c9a,
        0x596d_bab8,
        0x9088_52af,
    ];
    if wardrobe_has_tag(lookup, item_id, TAG_REGION, UPPER) || TOP_CATS.contains(&cat18) {
        return true;
    }
    let rec = lookup(0, item_id);
    rec > 0x10000 && peek::<u32>(rec + 0x18).is_some_and(|c| TOP_CATS.contains(&c))
}

fn read_ped_items(base: usize, ped: usize) -> Vec<[u32; 5]> {
    let Some(handle) = ped_handle(ped) else { return Vec::new() };
    // SAFETY: verified PED_APPEARANCE function on active build.
    let info = unsafe {
        let get_info: extern "C" fn(u32) -> usize = std::mem::transmute(base + PED_APPEARANCE);
        get_info(handle)
    };
    if info < 0x10000 {
        return Vec::new();
    }
    let count = peek::<u32>(info + 0x160).unwrap_or(0).min(256) as usize;
    let mut items = Vec::with_capacity(count);
    for idx in 0..count {
        let chunk = peek::<usize>(info + 0x168 + (idx / 3) * 8).unwrap_or(0);
        if chunk < 0x10000 {
            continue;
        }
        let rec8 = peek::<usize>(chunk + (idx % 3) * 0x28 + 8).unwrap_or(0);
        if rec8 < 0x10000 {
            continue;
        }
        if let Some(entry) = peek::<[u32; 5]>(rec8) {
            items.push(entry);
        }
    }
    items
}

fn describe_cloth_item(lookup: extern "C" fn(u8, u32) -> usize, entry: [u32; 5], remembered: &BTreeSet<u32>) -> (String, bool) {
    let item_id = entry[0];
    let cat18 = entry[3];
    let rec = lookup(0, item_id);
    let rec_cat = if rec > 0x10000 { peek::<u32>(rec + 0x18).unwrap_or(0) } else { 0 };
    let cat_name = lookup_sorted(CLOTH_CATS, cat18)
        .or_else(|| lookup_sorted(CLOTH_CATS, rec_cat))
        .unwrap_or("piece");
    let is_rem = remembered.contains(&item_id);
    let is_cloth = is_rem || wardrobe_has_tag(lookup, item_id, TAG_CLASS, GARMENT);
    let tag = if is_rem { " [cloth]" } else if is_cloth { "" } else { " [body/hair]" };
    (format!("{cat_name} {item_id:08x}{tag}"), is_cloth)
}

fn remove_entries(base: usize, ped: usize, entries: &mut Vec<[u32; 5]>) {
    #[repr(C)]
    struct ItemVec {
        cap: u32,
        len: u32,
        ptr: *mut [u32; 5],
    }
    if entries.is_empty() {
        return;
    }
    // SAFETY: REMOVE_APPEARANCE_ITEMS takes its own internal locks.
    unsafe {
        let remove_items: extern "C" fn(usize, *mut ItemVec) = std::mem::transmute(base + REMOVE_APPEARANCE_ITEMS);
        let mut vec = ItemVec {
            cap: entries.len() as u32,
            len: entries.len() as u32,
            ptr: entries.as_mut_ptr(),
        };
        remove_items(ped, &mut vec);
    }
}

fn apply_add_entries(base: usize, ped: usize, entries: &[[u32; 5]]) {
    if entries.is_empty() {
        return;
    }
    // SAFETY: uses the game's verified preset allocation, clone, add-item, compile, apply, and free functions.
    unsafe {
        let alloc: extern "C" fn(*mut u32, *mut u8, u8) = std::mem::transmute(base + PRESET_ALLOC);
        let valid: extern "C" fn(u32) -> u8 = std::mem::transmute(base + PRESET_VALID);
        let clone_ped: extern "C" fn(usize, u32, u8) -> u8 = std::mem::transmute(base + PRESET_CLONE_PED);
        let add_item: extern "C" fn(*const [i32; 2], u32, u32, u32) -> u8 = std::mem::transmute(base + PRESET_ADD_ITEM);
        let compile: extern "C" fn(u32, u8, *const [usize; 4], *const [usize; 4]) -> u8 = std::mem::transmute(base + PRESET_COMPILE);
        let apply: extern "C" fn(usize, u32, *const [usize; 4], *const [usize; 4]) -> u32 = std::mem::transmute(base + PRESET_APPLY);
        let free: extern "C" fn(u32) = std::mem::transmute(base + PRESET_FREE);

        let mut preset_id = 0u32;
        let mut reused = 0u8;
        alloc(&mut preset_id, &mut reused, 1);
        if preset_id == 0 || valid(preset_id) == 0 {
            return;
        }
        if clone_ped(ped, preset_id, 0) != 0 {
            for e in entries {
                let pair = [e[0] as i32, e[1] as i32];
                add_item(&pair, preset_id, 0, 0);
            }
            let noop = [0usize; 4];
            if compile(preset_id, 1, &noop, &noop) != 0 {
                let _ = apply(ped, preset_id, &noop, &noop);
            }
        }
        free(preset_id);
    }
}

pub fn clear_clothes(base: usize, tops_only: bool) {
    let Some(ped) = ped_ptr(base) else { return };
    let items = read_ped_items(base, ped);
    // SAFETY: WARDROBE_LOOKUP verified on active build.
    let lookup: extern "C" fn(u8, u32) -> usize = unsafe { std::mem::transmute(base + WARDROBE_LOOKUP) };
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    ensure_remembered_loaded(&mut st);

    let mut to_remove = Vec::new();
    for entry in items {
        let is_rem = st.remembered_clothes.contains(&entry[0]);
        if !is_rem && !wardrobe_has_tag(lookup, entry[0], TAG_CLASS, GARMENT) {
            continue;
        }
        if !tops_only || is_top_garment(lookup, entry[0], entry[3]) {
            to_remove.push(entry);
        }
    }
    if to_remove.is_empty() {
        return;
    }
    for e in &to_remove {
        if !st.last_removed_clothes.iter().any(|x| x[0] == e[0]) {
            st.last_removed_clothes.push(*e);
        }
    }
    drop(st);
    remove_entries(base, ped, &mut to_remove);
}

fn restore_clothes(base: usize) {
    let Some(ped) = ped_ptr(base) else { return };
    let entries = {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut st.last_removed_clothes)
    };
    apply_add_entries(base, ped, &entries);
}

fn toggle_cloth_item(base: usize, item_id: u32) {
    let Some(ped) = ped_ptr(base) else { return };
    let items = read_ped_items(base, ped);
    if let Some(entry) = items.into_iter().find(|e| e[0] == item_id) {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        if !st.last_removed_clothes.iter().any(|x| x[0] == entry[0]) {
            st.last_removed_clothes.push(entry);
        }
        drop(st);
        remove_entries(base, ped, &mut vec![entry]);
        return;
    }
    let found = {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        let pos = st.last_removed_clothes.iter().position(|e| e[0] == item_id);
        pos.map(|i| st.last_removed_clothes.remove(i))
    };
    if let Some(entry) = found {
        apply_add_entries(base, ped, &[entry]);
    }
}

fn remember_cloth_item(item_id: u32) {
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    ensure_remembered_loaded(&mut st);
    if !st.remembered_clothes.insert(item_id) {
        st.remembered_clothes.remove(&item_id);
    }
    save_remembered(&st);
}

fn snapshot_current_look(base: usize, ped: usize, label: String) -> Option<SavedPerson> {
    let info = peek::<usize>(ped + 0x20).unwrap_or(0);
    let model_hash = if info > 0x10000 { peek::<u64>(info + 0x60).unwrap_or(0) } else { 0 };
    let items = read_ped_items(base, ped);
    Some(SavedPerson { label, model_hash, items })
}

fn find_nearest_npc(base: usize, player_ped: usize) -> Option<usize> {
    let my_pos = entity_pos(player_ped)?;
    let pool_ptr = peek::<usize>(base + POOL).filter(|&p| p > 0x10000)?;
    let storage = peek::<usize>(pool_ptr)?;
    let stride = peek::<i32>(pool_ptr + 8)? as usize;
    let max_cnt = peek::<u32>(pool_ptr + 12).unwrap_or(0).min(2048) as usize;
    let flags = peek::<usize>(pool_ptr + 0x28)?;
    let mask = peek::<u32>(pool_ptr + 0x30)?;
    if storage < 0x10000 || flags < 0x10000 || stride < 0x100 {
        return None;
    }
    let mut best: Option<(f32, usize)> = None;
    for i in 0..max_cnt {
        let fl = peek::<u32>(flags + i * 4).unwrap_or(0);
        if (!fl & mask) != 0 {
            continue;
        }
        let ent = storage + i * stride;
        if ent == player_ped || peek::<u8>(ent + 0x30) != Some(3) {
            continue;
        }
        if let Some(p) = entity_pos(ent) {
            let d2 = (p[0] - my_pos[0]).powi(2) + (p[1] - my_pos[1]).powi(2) + (p[2] - my_pos[2]).powi(2);
            if best.is_none_or(|(bd, _)| d2 < bd) {
                best = Some((d2, ent));
            }
        }
    }
    best.map(|(_, e)| e)
}

fn apply_look(base: usize, target: &SavedPerson) {
    let Some(ped) = ped_ptr(base) else { return };
    let current = read_ped_items(base, ped);
    // SAFETY: WARDROBE_LOOKUP verified.
    let lookup: extern "C" fn(u8, u32) -> usize = unsafe { std::mem::transmute(base + WARDROBE_LOOKUP) };
    let mut to_remove: Vec<[u32; 5]> = current
        .into_iter()
        .filter(|e| wardrobe_has_tag(lookup, e[0], TAG_CLASS, GARMENT))
        .collect();
    remove_entries(base, ped, &mut to_remove);
    apply_add_entries(base, ped, &target.items);
}

fn capture_original_state(base: usize, ped: usize, st: &mut TrainerState) {
    if st.original_look.is_none() {
        st.original_look = snapshot_current_look(base, ped, "Yourself".to_owned());
    }
    if st.original_story_id.is_none() {
        // SAFETY: CUR_STORY_ID verified (`0x05cd_08e0`).
        let cur: extern "C" fn() -> u32 = unsafe { std::mem::transmute(base + CUR_STORY_ID) };
        let id = cur();
        if id != 0 {
            st.original_story_id = Some(id);
        }
    }
}

fn save_nearest_person(base: usize) {
    let Some(ped) = ped_ptr(base) else { return };
    let Some(npc) = find_nearest_npc(base, ped) else {
        tracing::warn!("mod menu: no nearby person found");
        return;
    };
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    capture_original_state(base, ped, &mut st);
    let idx = st.saved_people.len() + 1;
    if let Some(person) = snapshot_current_look(base, npc, format!("Person {idx}")) {
        st.saved_people.push(person);
        tracing::info!(idx, "mod menu: saved nearby person look");
    }
}

fn apply_saved_person(base: usize, idx: usize) {
    let Some(ped) = ped_ptr(base) else { return };
    let target = {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        capture_original_state(base, ped, &mut st);
        st.saved_people.get(idx).cloned()
    };
    if let Some(person) = target {
        apply_look(base, &person);
    }
}

fn become_mandy(base: usize) {
    {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(ped) = ped_ptr(base) {
            capture_original_state(base, ped, &mut st);
        }
    }
    // Check if Mandy is registered as a story profile; otherwise try setting her wardrobe preset if loaded in scene.
    super::gameinput::request_story_switch(base, MANDY_HASH as u32);
    let _ = MANDY_ALT;
}

fn back_to_yourself(base: usize) {
    let (orig, orig_story) = {
        let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        (st.original_look.take(), st.original_story_id.take())
    };
    let cur_fn: extern "C" fn() -> u32 = unsafe { std::mem::transmute(base + CUR_STORY_ID) };
    let target_story = orig_story.unwrap_or(LUCIA_STORY_ID);
    if cur_fn() != target_story {
        super::gameinput::request_story_switch(base, target_story);
    }
    if let Some(look) = orig {
        apply_look(base, &look);
    }
}

fn enumerate_models(base: usize) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    for &(h, name) in &BUILTIN_VEHICLES {
        if h != 0 {
            out.push((h, name.to_owned()));
        }
    }
    let n_buckets = peek::<u32>(base + MODEL_HASH_BUCKETS_N).unwrap_or(0).min(8192) as usize;
    if n_buckets == 0 {
        return out;
    }
    let buckets_base = base + MODEL_HASH_BUCKETS;
    // SAFETY: GET_MODEL_INFO resolves valid CBaseModelInfo pointers.
    let get_info: extern "C" fn(u32) -> usize = unsafe { std::mem::transmute(base + GET_MODEL_INFO) };
    let mut seen = BTreeSet::new();
    for &(h, _) in &out {
        seen.insert(h);
    }
    for b in 0..n_buckets {
        let b_addr = buckets_base + b * 0x58;
        let cnt = peek::<u32>(b_addr + 0x04).unwrap_or(0).min(512) as usize;
        let hashes_ptr = peek::<usize>(b_addr + 0x08).unwrap_or(0);
        let idxs_ptr = peek::<usize>(b_addr + 0x18).unwrap_or(0);
        if cnt == 0 || hashes_ptr < 0x10000 || idxs_ptr < 0x10000 {
            continue;
        }
        for i in 0..cnt {
            let Some(hash) = peek::<u64>(hashes_ptr + i * 8) else { continue };
            if hash == 0 || !seen.insert(hash) {
                continue;
            }
            let Some(idx) = peek::<u32>(idxs_ptr + i * 4) else { continue };
            let info = get_info(idx);
            if info < 0x10000 {
                continue;
            }
            let kind = peek::<u8>(info + 0x99).unwrap_or(0) & 7;
            if kind == 5 {
                let gname = peek::<u32>(info + 0x120).unwrap_or(0);
                let label = if gname != 0 {
                    format!("Vehicle {gname:08x} ({hash:08x})")
                } else {
                    format!("Vehicle {hash:016x}")
                };
                out.push((hash, label));
            }
        }
    }
    out
}

fn enumerate_weapons(base: usize) -> Vec<(u32, String)> {
    let root = peek::<usize>(base + WPN_TABLE_ROOT).unwrap_or(0);
    if root < 0x10000 {
        return Vec::new();
    }
    let tbl = root + 0xe0;
    let cnt = peek::<u16>(tbl + 0x10).unwrap_or(0).min(1024) as usize;
    let ptr = peek::<usize>(tbl + 0x08).unwrap_or(0);
    if cnt == 0 || ptr < 0x10000 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(cnt);
    for i in 0..cnt {
        let Some(h) = peek::<u32>(ptr + i * 24) else { continue };
        if h == 0 {
            continue;
        }
        let label = lookup_sorted(WEAPON_NAMES, h)
            .map(|s| s.strip_prefix("WEAPON_").unwrap_or(s).replace('_', " "))
            .unwrap_or_else(|| format!("Weapon {h:08x}"));
        out.push((h, label));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

fn find_waypoint(base: usize) -> Option<[f32; 3]> {
    let mgr = peek::<usize>(base + BLIP_MGR).filter(|&p| p > 0x10000)?;
    let cnt = peek::<i32>(mgr + 0x28c).unwrap_or(0).clamp(0, 512) as usize;
    let mut fallback: Option<[f32; 3]> = None;
    for i in 0..cnt {
        let slot = peek::<u16>(mgr + 0x24c + i * 2).unwrap_or(u16::MAX) as usize;
        if slot >= 2000 {
            continue;
        }
        let blip = peek::<usize>(mgr + 0x10 + slot * 0x10).unwrap_or(0);
        if blip < 0x10000 {
            continue;
        }
        let flags = peek::<u8>(blip + 0x28).unwrap_or(0);
        if flags & 2 == 0 {
            continue;
        }
        let sprite = peek::<i32>(blip + 0x10c).unwrap_or(0);
        let vtable = peek::<usize>(blip).unwrap_or(0);
        let get_pos = peek::<usize>(vtable + 0x240).unwrap_or(0);
        if get_pos < 0x10000 {
            continue;
        }
        let mut out = [0.0f32; 4];
        // SAFETY: blip +0x240 vtable slot returns 4-float world coordinates.
        unsafe {
            let f: extern "C" fn(usize, *mut [f32; 4]) = std::mem::transmute(get_pos);
            f(blip, &mut out);
        }
        if out[0] == 0.0 && out[1] == 0.0 {
            continue;
        }
        if sprite == 8 || sprite == 162 {
            return Some([out[0], out[1], out[2].max(20.0) + 2.0]);
        }
        if fallback.is_none() {
            fallback = Some([out[0], out[1], out[2].max(20.0) + 2.0]);
        }
    }
    fallback
}

fn teleport_waypoint(base: usize) {
    let Some(pos) = find_waypoint(base) else {
        tracing::warn!("mod menu: no active waypoint blip found");
        return;
    };
    if let Some(veh) = cur_veh(base) {
        set_entity_pos(veh, pos);
    }
    if let Some(ped) = ped_ptr(base) {
        set_entity_pos(ped, pos);
    }
}

fn repair_vehicle(base: usize) {
    let Some(veh) = cur_veh(base) else { return };
    let Some(h) = ped_handle(veh) else { return };
    // SAFETY: verified FIX_VEHICLE, FIX_VEHICLE_WHEELS, RESET_VEHICLE_DEFORMATION, COMP_VEH_DIRT.
    unsafe {
        let fix: extern "C" fn(usize) = std::mem::transmute(base + FIX_VEHICLE);
        let fix_wheels: extern "C" fn(usize) = std::mem::transmute(base + FIX_VEHICLE_WHEELS);
        let reset_def: extern "C" fn(usize) = std::mem::transmute(base + RESET_VEHICLE_DEFORMATION);
        let dirt_comp: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_VEH_DIRT);
        fix(veh);
        fix_wheels(veh);
        reset_def(veh);
        let c = dirt_comp(h);
        if c > 0x10000 {
            poke(c + 0x230, [0.0f32; 4]);
        }
    }
}

fn flip_vehicle(base: usize) {
    let Some(veh) = cur_veh(base) else { return };
    if let Some(mut pos) = entity_pos(veh) {
        let fx = peek::<f32>(veh + 0x50).unwrap_or(0.0);
        let fy = peek::<f32>(veh + 0x54).unwrap_or(1.0);
        let len = (fx * fx + fy * fy).sqrt().max(1e-4);
        let (nx, ny) = (fx / len, fy / len);
        // Right = (ny, -nx, 0), Forward = (nx, ny, 0), Up = (0, 0, 1).
        set_entity_rot_sync(
            veh,
            [ny, -nx, 0.0f32, 0.0],
            [nx, ny, 0.0f32, 0.0],
            [0.0f32, 0.0, 1.0, 0.0],
        );
        pos[2] += 0.6;
        set_entity_pos(veh, pos);
    }
}

fn boost_vehicle(_base: usize) {
    let Some(veh) = cur_veh(_base) else { return };
    let Some(col) = entity_collider(veh) else { return };
    let fx = peek::<f32>(veh + 0x50).unwrap_or(0.0);
    let fy = peek::<f32>(veh + 0x54).unwrap_or(1.0);
    let fz = peek::<f32>(veh + 0x58).unwrap_or(0.0);
    let len = (fx * fx + fy * fy + fz * fz).sqrt().max(1e-4);
    let speed = 55.0f32;
    poke(col + 0x80, [fx / len * speed, fy / len * speed, fz / len * speed, 0.0f32]);
}

fn clear_area(base: usize) {
    let Some(ped) = ped_ptr(base) else { return };
    let Some(my_pos) = entity_pos(ped) else { return };
    let my_veh = cur_veh(base).unwrap_or(0);
    // SAFETY: verified async entity deletion queue.
    let del: extern "C" fn(usize) -> u64 = unsafe { std::mem::transmute(base + DELETE_ENTITY_ASYNC) };

    for pool_offset in [Some(POOL), None] {
        let pool_ptr = match pool_offset {
            Some(off) => peek::<usize>(base + off),
            None => peek::<usize>(base + POOLS_BY_TYPE + 2 * 8),
        };
        let Some(pool_ptr) = pool_ptr.filter(|&p| p > 0x10000) else { continue };
        let storage = peek::<usize>(pool_ptr).unwrap_or(0);
        let stride = peek::<i32>(pool_ptr + 8).unwrap_or(0) as usize;
        let max_cnt = peek::<u32>(pool_ptr + 12).unwrap_or(0).min(2048) as usize;
        let flags = peek::<usize>(pool_ptr + 0x28).unwrap_or(0);
        let mask = peek::<u32>(pool_ptr + 0x30).unwrap_or(0);
        if storage < 0x10000 || flags < 0x10000 || stride < 0x100 {
            continue;
        }
        for i in 0..max_cnt {
            let fl = peek::<u32>(flags + i * 4).unwrap_or(0);
            if (!fl & mask) != 0 {
                continue;
            }
            let ent = storage + i * stride;
            if ent == ped || ent == my_veh {
                continue;
            }
            if let Some(p) = entity_pos(ent) {
                let d2 = (p[0] - my_pos[0]).powi(2) + (p[1] - my_pos[1]).powi(2);
                if d2 < 150.0 * 150.0 {
                    del(ent);
                }
            }
        }
    }
}

fn apply_noclip(base: usize, ped: usize, dt: f32, st: &mut TrainerState) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let ent = cur_veh(base).unwrap_or(ped);
    let pos = *st.noclip_pos.get_or_insert_with(|| entity_pos(ent).unwrap_or([0.0, 0.0, 20.0]));

    let key_down = |vk: i32| -> bool {
        // SAFETY: plain key-state query.
        unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
    };
    let (mut fwd_in, mut right_in, mut up_in, mut sprint) = (0.0f32, 0.0f32, 0.0f32, false);
    if key_down(b'W' as i32) { fwd_in += 1.0; }
    if key_down(b'S' as i32) { fwd_in -= 1.0; }
    if key_down(b'D' as i32) { right_in += 1.0; }
    if key_down(b'A' as i32) { right_in -= 1.0; }
    if key_down(0x20) { up_in += 1.0; } // Space
    if key_down(0x11) || key_down(b'C' as i32) { up_in -= 1.0; } // Ctrl / C
    if key_down(0x10) { sprint = true; } // Shift

    let pad = super::gameinput::current_pad_snapshot();
    if pad.left_y.abs() > 0.15 { fwd_in += pad.left_y; }
    if pad.left_x.abs() > 0.15 { right_in += pad.left_x; }
    if pad.buttons & 0x4 != 0 { up_in += 1.0; } // A = jump/up
    if pad.buttons & 0x8 != 0 { up_in -= 1.0; } // B = crouch/down
    if pad.buttons & 0x10 != 0 || pad.buttons & 0x1000 != 0 { sprint = true; } // X / L3

    let mut cam = peek::<[f32; 4]>(base + CAM_FWD).unwrap_or([0.0, 1.0, 0.0, 0.0]);
    let clen = (cam[0] * cam[0] + cam[1] * cam[1] + cam[2] * cam[2]).sqrt();
    if clen < 0.01 {
        cam = [peek::<f32>(ent + 0x50).unwrap_or(0.0), peek::<f32>(ent + 0x54).unwrap_or(1.0), 0.0, 0.0];
    } else {
        cam[0] /= clen;
        cam[1] /= clen;
        cam[2] /= clen;
    }
    let rx = cam[1];
    let ry = -cam[0];
    let rlen = (rx * rx + ry * ry).sqrt().max(1e-4);
    let speed = if sprint { 85.0 } else { 22.0 };
    let step = speed * dt.clamp(0.001, 0.05);

    let next = [
        pos[0] + (cam[0] * fwd_in + (rx / rlen) * right_in) * step,
        pos[1] + (cam[1] * fwd_in + (ry / rlen) * right_in) * step,
        pos[2] + (cam[2] * fwd_in + up_in) * step,
    ];
    st.noclip_pos = Some(next);
    set_entity_pos(ent, next);
    if ent != ped {
        set_entity_pos(ped, next);
    }
    // Suppress ragdoll while floating in noclip.
    // SAFETY: verified SET_PED_CAN_RAGDOLL (2 args: ped, can_ragdoll).
    unsafe {
        let set_rag: extern "C" fn(usize, u32) = std::mem::transmute(base + SET_PED_CAN_RAGDOLL);
        set_rag(ped, 0);
    }
}

fn lock_stat_slot(base: usize, keys: &[u32], mode: u8, custom: &mut Option<i32>) {
    if mode == 0 {
        *custom = None;
        return;
    }
    let mask = peek::<u32>(base + STATS_MASK).unwrap_or(0);
    let tbl = peek::<usize>(base + STATS_TABLE).unwrap_or(0);
    if mask == 0 || tbl < 0x10000 {
        return;
    }
    for &key in keys {
        let h = key.wrapping_add(0);
        let mut x = (h >> 16 ^ h).wrapping_mul(0x85eb_ca6b);
        x = (x >> 13 ^ x).wrapping_mul(0xc2b2_ae35);
        x ^= x >> 16;
        let bucket = (x >> 7) & (mask - 1);
        let grp = tbl + (bucket as usize) * 0x710;
        for slot in 0..16usize {
            let ctrl = peek::<u8>(grp + slot).unwrap_or(0x80);
            if ctrl & 0x80 != 0 {
                continue;
            }
            let rec = grp + 0x10 + slot * 0x70;
            if peek::<u32>(rec) == Some(key) {
                let cur = peek::<i32>(rec + 8).unwrap_or(0);
                let target = custom.unwrap_or(cur);
                *custom = Some(target);
                if cur != target {
                    poke(rec + 8, target);
                }
            }
        }
    }
}

pub fn handle_job(base: usize, job: Job) {
    match job {
        Job::Toggle(feat, on) => {
            let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            if on {
                st.features |= feat.bit();
            } else {
                st.features &= !feat.bit();
                if feat == Feature::Noclip {
                    st.noclip_pos = None;
                }
            }
            drop(st);
            apply_immediate_toggle(base, feat, on);
        }
        Job::RestoreClothes => restore_clothes(base),
        Job::ToggleClothItem(id) => toggle_cloth_item(base, id),
        Job::RememberClothItem(id) => remember_cloth_item(id),
        Job::BecomeMandy => become_mandy(base),
        Job::SaveNearestPerson => save_nearest_person(base),
        Job::ApplySavedPerson(idx) => apply_saved_person(base, idx),
        Job::BackToYourself => back_to_yourself(base),
        Job::TeleportWaypoint => teleport_waypoint(base),
        Job::SpawnVehicleHash(hash) => unsafe {
            let spawn: extern "C" fn(u64) = std::mem::transmute(base + SPAWN_VEHICLE);
            spawn(hash);
        },
        Job::RepairVehicle => repair_vehicle(base),
        Job::FlipVehicle => flip_vehicle(base),
        Job::BoostVehicle => boost_vehicle(base),
        Job::GiveWeapon(hash) => {
            if let Some(ped) = ped_ptr(base) {
                unsafe {
                    let give: extern "C" fn(usize, u32, u32) = std::mem::transmute(base + GIVE_WEAPON_TO_PED);
                    give(ped, hash, 4);
                }
            }
        }
        Job::GiveAllWeapons => {
            if let Some(ped) = ped_ptr(base) {
                let list = {
                    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
                    if st.cached_weapons.is_empty() {
                        st.cached_weapons = enumerate_weapons(base);
                    }
                    st.cached_weapons.clone()
                };
                unsafe {
                    let give: extern "C" fn(usize, u32, u32) = std::mem::transmute(base + GIVE_WEAPON_TO_PED);
                    for (h, _) in list {
                        give(ped, h, 4);
                    }
                }
            }
        }
        Job::RemoveAllWeapons => {
            if let Some(ped) = ped_ptr(base)
                && let Some(h) = ped_handle(ped)
            {
                unsafe {
                    let wpn_comp: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_WPN);
                    let mgr = wpn_comp(h);
                    if mgr > 0x10000 {
                        let set_flag: extern "C" fn(usize, u32, u8) = std::mem::transmute(base + SET_WEAPON_MGR_FLAG);
                        set_flag(mgr, 5, 0);
                    }
                }
            }
        }
        Job::ClearArea => clear_area(base),
        Job::SkipCutscene => unsafe {
            let s8: extern "C" fn() = std::mem::transmute(base + CUTSCENE_CMD_8);
            let s4: extern "C" fn() = std::mem::transmute(base + CUTSCENE_CMD_4);
            s8();
            s4();
        },
        Job::SkipMission => unsafe {
            let rep: extern "C" fn(i32) = std::mem::transmute(base + REPLAY_CMD);
            rep(8);
        },
        Job::RelationshipLevel(m) => {
            let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            st.rel_mode = m;
            st.locked_rel = if m == 0 || m == 5 { None } else { Some(i32::from(m) * 25) };
        }
        Job::CriminalLevel(m) => {
            let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
            st.crim_mode = m;
            st.locked_crim = if m == 0 || m == 6 { None } else { Some(i32::from(m) * 20) };
        }
        _ => {}
    }
}

fn apply_immediate_toggle(base: usize, feat: Feature, on: bool) {
    let Some(ped) = ped_ptr(base) else { return };
    let Some(h) = ped_handle(ped) else { return };
    unsafe {
        match feat {
            Feature::GodMode => {
                let c12: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_12);
                let comp = c12(h);
                if comp > 0x10000
                    && let Some(cur) = peek::<u32>(comp + 0x10)
                {
                    poke(comp + 0x10, if on { cur | 2 } else { cur & !2 });
                }
            }
            Feature::InfAmmo => {
                let inf: extern "C" fn(usize, u8) = std::mem::transmute(base + SET_PED_INFINITE_AMMO_CLIP);
                inf(ped, u8::from(on));
                let wpn_comp: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_WPN);
                let mgr = wpn_comp(h);
                if mgr > 0x10000 {
                    let set_flag: extern "C" fn(usize, u32, u8) = std::mem::transmute(base + SET_WEAPON_MGR_FLAG);
                    set_flag(mgr, 2, u8::from(on));
                }
            }
            Feature::FastRun => {
                let pinfo: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_PINFO);
                let p = pinfo(h);
                if p > 0x10000 {
                    poke(p + 0x5d90, if on { 1.65f32 } else { 1.0f32 });
                    poke(p + 0x5d94, if on { 1.65f32 } else { 1.0f32 });
                }
            }
            Feature::NoRagdoll => {
                let rag: extern "C" fn(usize, u32) = std::mem::transmute(base + SET_PED_CAN_RAGDOLL);
                rag(ped, u32::from(!on));
            }
            Feature::Bulletproof
            | Feature::Fireproof
            | Feature::ExplosionProof
            | Feature::NoFallDamage => {
                if !on {
                    let bits = STATE.lock().unwrap_or_else(PoisonError::into_inner).features;
                    if !has_feat(bits, Feature::Bulletproof)
                        && !has_feat(bits, Feature::Fireproof)
                        && !has_feat(bits, Feature::ExplosionProof)
                        && !has_feat(bits, Feature::NoFallDamage)
                    {
                        let clr: extern "C" fn(usize) = std::mem::transmute(base + CLEAR_PED_PROOFS);
                        clr(ped);
                    }
                }
            }
            Feature::VehicleEngine => {
                if let Some(v) = cur_veh(base) {
                    let eng: extern "C" fn(usize, u32) = std::mem::transmute(base + SET_VEH_ENGINE);
                    eng(v, u32::from(on));
                }
            }
            Feature::VehiclePower => {
                if let Some(v) = cur_veh(base)
                    && let Some(vh) = ped_handle(v)
                {
                    let vp: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_VEH_POWER);
                    let c = vp(vh);
                    if c > 0x10000
                        && let Some(base_pwr) = peek::<f32>(c + 0xa8)
                    {
                        poke(c + 0xa4, base_pwr * if on { 2.2 } else { 1.0 });
                    }
                }
            }
            Feature::VehicleGod => {
                if let Some(v) = cur_veh(base)
                    && let Some(vh) = ped_handle(v)
                {
                    let dmg_f: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_VEH_DMG);
                    let inv_f: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_VEH_INVINC);
                    let dc = dmg_f(vh);
                    if dc > 0x10000
                        && let Some(cur) = peek::<u32>(dc + 0x10)
                    {
                        poke(dc + 0x10, if on { cur | 0x180 } else { cur & !0x180 });
                    }
                    let ic = inv_f(vh);
                    if ic > 0x10000
                        && let Some(cur) = peek::<u32>(ic + 0x6a0)
                    {
                        poke(ic + 0x6a0, if on { cur | 4 } else { cur & !4 });
                    }
                }
            }
            Feature::SlowMo => {
                let s = if on { 0.35f32 } else { 1.0f32 };
                poke(base + TIMESCALE_GAME, s);
                poke(base + TIMESCALE_CHEAT, s);
            }
            Feature::NoNpcs => {
                let v = if on { 0.0f32 } else { 1.0f32 };
                for off in DENSITY_FLOATS {
                    poke(base + off, v);
                }
                if on {
                    clear_area(base);
                }
            }
            _ => {}
        }
    }
}

/// Runs once per frame on the title thread to maintain active toggles and publish snapshots.
pub fn tick(base: usize) {
    let mut st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    ensure_remembered_loaded(&mut st);
    let dt = st.last_tick.elapsed().as_secs_f32();
    st.last_tick = Instant::now();
    let bits = st.features;
    let rel_mode = st.rel_mode;
    let crim_mode = st.crim_mode;

    if let Some(ped) = ped_ptr(base)
        && let Some(h) = ped_handle(ped)
    {
        if has_feat(bits, Feature::GodMode) {
            unsafe {
                let c12: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_12);
                let comp = c12(h);
                if comp > 0x10000
                    && let Some(cur) = peek::<u32>(comp + 0x10)
                {
                    poke(comp + 0x10, cur | 2);
                }
                let cdmg: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_DMG);
                let dc = cdmg(h);
                if dc > 0x10000 {
                    poke(dc + 0x154, 0u32);
                    poke(dc + 0x158, 0u32);
                }
            }
        }
        if has_feat(bits, Feature::Bulletproof)
            || has_feat(bits, Feature::Fireproof)
            || has_feat(bits, Feature::ExplosionProof)
            || has_feat(bits, Feature::NoFallDamage)
        {
            unsafe {
                let c21: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_21);
                let c = c21(h);
                if c > 0x10000 {
                    if let Some(f) = peek::<u8>(c + 0x10) {
                        poke(c + 0x10, f | 1);
                    }
                    let mut mask = 0u32;
                    if has_feat(bits, Feature::Bulletproof) { mask |= 0x0000_0001; }
                    if has_feat(bits, Feature::Fireproof) { mask |= 0x0000_0008; }
                    if has_feat(bits, Feature::ExplosionProof) { mask |= 0x0000_0040; }
                    if has_feat(bits, Feature::NoFallDamage) { mask |= 0x0000_0200; }
                    let mut buf = [0u8; 0x38];
                    std::ptr::copy_nonoverlapping((c + 0x26c) as *const u8, buf.as_mut_ptr(), 0x34);
                    let init_mask: extern "C" fn(*mut u8, u32, u8) = std::mem::transmute(base + PROOF_MASK_INIT);
                    let write_slot: extern "C" fn(usize, u32, u32, *mut u8) = std::mem::transmute(base + WRITE_PROOF_SLOT);
                    init_mask(buf.as_mut_ptr(), mask, 0);
                    write_slot(c, 1, 5, buf.as_mut_ptr());
                }
            }
        }
        if has_feat(bits, Feature::InfAmmo) {
            unsafe {
                let inf: extern "C" fn(usize, u8) = std::mem::transmute(base + SET_PED_INFINITE_AMMO_CLIP);
                inf(ped, 1);
                let wpn_comp: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_WPN);
                let mgr = wpn_comp(h);
                if mgr > 0x10000 {
                    let set_flag: extern "C" fn(usize, u32, u8) = std::mem::transmute(base + SET_WEAPON_MGR_FLAG);
                    set_flag(mgr, 2, 1);
                }
            }
        }
        if has_feat(bits, Feature::InfStamina) {
            unsafe {
                let pinfo: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_PINFO);
                let p = pinfo(h);
                if p > 0x10000 {
                    poke(p + 0x5ddc, 0u8);
                    poke(p + 0x5dbc, 0u32);
                }
            }
        }
        if has_feat(bits, Feature::FastRun) {
            unsafe {
                let pinfo: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_PINFO);
                let p = pinfo(h);
                if p > 0x10000 {
                    poke(p + 0x5d90, 1.65f32);
                    poke(p + 0x5d94, 1.65f32);
                }
            }
        }
        if has_feat(bits, Feature::NoRagdoll) {
            unsafe {
                let rag: extern "C" fn(usize, u32) = std::mem::transmute(base + SET_PED_CAN_RAGDOLL);
                rag(ped, 0);
            }
        }
        if has_feat(bits, Feature::Noclip) {
            apply_noclip(base, ped, dt, &mut st);
        }
    }

    if has_feat(bits, Feature::SlowMo) {
        poke(base + TIMESCALE_GAME, 0.35f32);
        poke(base + TIMESCALE_CHEAT, 0.35f32);
    }
    if has_feat(bits, Feature::NoNpcs) {
        for off in DENSITY_FLOATS {
            poke(base + off, 0.0f32);
        }
    }
    if has_feat(bits, Feature::VehicleGod)
        && let Some(v) = cur_veh(base)
        && let Some(vh) = ped_handle(v)
    {
        unsafe {
            let dmg_f: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_VEH_DMG);
            let dc = dmg_f(vh);
            if dc > 0x10000
                && let Some(cur) = peek::<u32>(dc + 0x10)
            {
                poke(dc + 0x10, cur | 0x180);
            }
        }
    }
    if has_feat(bits, Feature::VehiclePower)
        && let Some(v) = cur_veh(base)
        && let Some(vh) = ped_handle(v)
    {
        unsafe {
            let vp: extern "C" fn(u32) -> usize = std::mem::transmute(base + COMP_VEH_POWER);
            let c = vp(vh);
            if c > 0x10000
                && let Some(base_pwr) = peek::<f32>(c + 0xa8)
            {
                poke(c + 0xa4, base_pwr * 2.2);
            }
        }
    }
    if has_feat(bits, Feature::RelationshipLock) || rel_mode > 0 {
        const REL_KEYS: [u32; 2] = [joaat(b"RELATIONSHIP_LEVEL"), joaat(b"JASON_LUCIA_RELATIONSHIP")];
        let mut locked = st.locked_rel;
        lock_stat_slot(base, &REL_KEYS, rel_mode.max(u8::from(has_feat(bits, Feature::RelationshipLock)) * 5), &mut locked);
        st.locked_rel = locked;
    }
    if has_feat(bits, Feature::CriminalLock) || crim_mode > 0 {
        const CRIM_KEYS: [u32; 2] = [joaat(b"CRIMINAL_PROFILE"), joaat(b"TEMPERAMENT_LEVEL")];
        let mut locked = st.locked_crim;
        lock_stat_slot(base, &CRIM_KEYS, crim_mode.max(u8::from(has_feat(bits, Feature::CriminalLock)) * 6), &mut locked);
        st.locked_crim = locked;
    }
    if has_feat(bits, Feature::SkipCheckpoint) {
        // When checkpoint fail dialog state is active, invoke replay advance.
        if peek::<u32>(base + 0x09aa_e3e8) == Some(1) {
            unsafe {
                let rep: extern "C" fn(i32) = std::mem::transmute(base + REPLAY_CMD);
                rep(8);
            }
        }
    }

    if st.last_snapshot.elapsed() >= std::time::Duration::from_millis(750) {
        st.last_snapshot = Instant::now();
        super::optimizer::tick(base, has_feat(bits, Feature::NoNpcs));
        if st.cached_vehicles.is_empty() {
            st.cached_vehicles = enumerate_models(base);
        }
        if st.cached_weapons.is_empty() {
            st.cached_weapons = enumerate_weapons(base);
        }
        let mut clothes = Vec::new();
        if let Some(ped) = ped_ptr(base) {
            // SAFETY: WARDROBE_LOOKUP verified.
            let lookup: extern "C" fn(u8, u32) -> usize = unsafe { std::mem::transmute(base + WARDROBE_LOOKUP) };
            let worn = read_ped_items(base, ped);
            let mut seen = BTreeSet::new();
            for e in worn {
                if !seen.insert(e[0]) {
                    continue;
                }
                let (label, _) = describe_cloth_item(lookup, e, &st.remembered_clothes);
                let rem = st.remembered_clothes.contains(&e[0]);
                clothes.push((e[0], label, true, rem));
            }
            for e in &st.last_removed_clothes {
                if !seen.insert(e[0]) {
                    continue;
                }
                let (label, _) = describe_cloth_item(lookup, *e, &st.remembered_clothes);
                let rem = st.remembered_clothes.contains(&e[0]);
                clothes.push((e[0], label, false, rem));
            }
        }
        let people = st
            .saved_people
            .iter()
            .enumerate()
            .map(|(i, p)| (i, p.label.clone(), p.model_hash))
            .collect();
        victory_gpu::update_snapshot(MenuSnapshot {
            clothes,
            vehicles: st.cached_vehicles.clone(),
            weapons: st.cached_weapons.clone(),
            people,
        });
    }
}
