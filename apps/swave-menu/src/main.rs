//! Swave Mod Menu: an external in-game menu for VIctory (offline play).
//!
//! Start it (before or after the game): it finds the window of `victory*.exe`,
//! draws itself over the game's top-left corner as a click-through overlay,
//! and attaches to the game's command server (127.0.0.1:47823,
//! `victory-gpu` `host::modmenu`). Insert opens and closes it; while it is
//! open the arrow keys, Enter and Backspace work the menu and do not reach the
//! game. Nothing is injected into the game's process.
#![windows_subsystem = "windows"]

mod link;
mod menu;
mod paint;

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_DOWN, VK_END, VK_INSERT, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Everything the window, the hook and the timer share.
struct App {
    menu: menu::Menu,
    game: HWND,
    open: bool,
    quit: bool,
    dirty: bool,
}

// SAFETY: the window handle is only an identifier here.
unsafe impl Send for App {}

static APP: Mutex<Option<App>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Excludes the launcher console, which may appear before the game window
/// and remain visible for the whole session.
fn is_game_window(hwnd: HWND) -> bool {
    let mut class = [0u16; 64];
    // SAFETY: plain window query and room for the class name.
    let len = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    len > 0 && !class[..len as usize].iter().copied().eq("ConsoleWindowClass".encode_utf16())
}

/// The largest visible non-console window of a `victory*.exe` process.
fn find_game() -> HWND {
    struct Found {
        hwnd: HWND,
        area: i64,
    }
    unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: `data` is the `Found` passed below; plain window queries.
        unsafe {
            let found = &mut *(data as *mut Found);
            if IsWindowVisible(hwnd) == 0 || !is_game_window(hwnd) {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return 1;
            }
            let mut name = [0u16; 520];
            let mut len = name.len() as u32;
            let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut len) != 0;
            CloseHandle(process);
            if !ok {
                return 1;
            }
            let path = String::from_utf16_lossy(&name[..len as usize]).to_ascii_lowercase();
            let file = path.rsplit('\\').next().unwrap_or_default();
            if !(file.starts_with("victory") && file.ends_with(".exe")) {
                return 1;
            }
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut r);
            let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
            if area > found.area {
                *found = Found { hwnd, area };
            }
            1
        }
    }
    let mut found = Found { hwnd: std::ptr::null_mut(), area: 0 };
    // SAFETY: the callback reads `found` only during the call.
    unsafe { EnumWindows(Some(each), &mut found as *mut Found as LPARAM) };
    found.hwnd
}

/// Whether the game's window is the one in front (keys are meant for it).
fn game_in_front(game: HWND) -> bool {
    // SAFETY: plain queries.
    unsafe { !game.is_null() && GetForegroundWindow() == game }
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && (wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN) {
        // SAFETY: the hook's own structure.
        let vk = unsafe { (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode } as u16;
        let eaten = with(|app| {
            if !game_in_front(app.game) {
                return false;
            }
            if vk == VK_INSERT {
                app.open = !app.open;
                app.dirty = true;
                return true;
            }
            if !app.open {
                return false;
            }
            let key = match vk {
                VK_UP => menu::Key::Up,
                VK_DOWN => menu::Key::Down,
                VK_LEFT => menu::Key::Left,
                VK_RIGHT => menu::Key::Right,
                VK_RETURN => menu::Key::Enter,
                VK_BACK => menu::Key::Back,
                VK_END => menu::Key::Close,
                0x30..=0x39 | 0x41..=0x5a if app.menu.is_searchable() => {
                    menu::Key::Char((vk as u8 as char).to_ascii_lowercase())
                }
                0x20 if app.menu.is_searchable() => menu::Key::Char(' '),
                0xbd if app.menu.is_searchable() => menu::Key::Char('_'),
                _ => return false,
            };
            match app.menu.key(key) {
                menu::Effect::None => {}
                menu::Effect::Close => app.open = false,
                menu::Effect::Quit => app.quit = true,
                menu::Effect::Send(command) => link::send(command),
            }
            app.dirty = true;
            true
        })
        .unwrap_or(false);
        if eaten {
            return 1;
        }
    }
    // SAFETY: passes the event on.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            tick(hwnd);
            0
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: the default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Every 33 ms: follow the game's window, take the game's state, draw.
fn tick(hwnd: HWND) {
    let state = link::state();
    let job = with(|app| {
        // SAFETY: plain queries.
        if app.game.is_null() || unsafe { IsWindow(app.game) } == 0 {
            app.game = find_game();
        }
        if app.menu.update(&state) {
            app.dirty = true;
        }
        if app.quit {
            return None;
        }
        let shown = app.open && game_in_front(app.game) && unsafe { IsIconic(app.game) } == 0;
        Some((app.game, shown, std::mem::take(&mut app.dirty), app.menu.view()))
    })
    .flatten();
    let Some((game, shown, dirty, view)) = job else {
        // SAFETY: our own window.
        unsafe { DestroyWindow(hwnd) };
        return;
    };
    if !shown {
        // SAFETY: our own window.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    // Where the game's picture is, on the screen.
    let (mut corner, mut client) = (POINT { x: 0, y: 0 }, unsafe { std::mem::zeroed::<RECT>() });
    // SAFETY: plain queries of a live window.
    unsafe {
        GetClientRect(game, &mut client);
        ClientToScreen(game, &mut corner);
    }
    let scale = (f64::from(client.bottom - client.top) / 1080.0).clamp(0.75, 2.0);
    let at = (corner.x + (24.0 * scale) as i32, corner.y + (24.0 * scale) as i32);
    static LAST: Mutex<Option<((i32, i32), u64)>> = Mutex::new(None);
    let key = ((at.0, at.1), scale.to_bits());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if dirty || *last != Some(key) {
        paint::show(hwnd, at, scale, &view);
        *last = Some(key);
    }
    // SAFETY: our own window, shown without taking the focus.
    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
}

fn main() {
    // `--preview <file.bmp> [page] [item]`: draws the menu once into a file (no game, no window shown).
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--preview") {
        let mut m = menu::Menu::new();
        m.update(&link::State { attached: true, fps: 24.0, async_on: Some(true), fps_line: true, ..Default::default() });
        for k in args.iter().skip(3) {
            let key = match k.as_str() {
                "down" => menu::Key::Down,
                "enter" => menu::Key::Enter,
                _ => continue,
            };
            m.key(key);
        }
        *paint::PREVIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some(args.get(2).cloned().unwrap_or("preview.bmp".into()));
        // SAFETY: a hidden layered window for the drawing only.
        unsafe {
            let class = wide("Static");
            let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 1, 1,
                std::ptr::null_mut(), std::ptr::null_mut(), GetModuleHandleW(std::ptr::null()), std::ptr::null());
            paint::show(hwnd, (-4000, -4000), 1.0, &m.view());
            DestroyWindow(hwnd);
        }
        return;
    }
    *APP.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(App { menu: menu::Menu::new(), game: std::ptr::null_mut(), open: false, quit: false, dirty: true });
    link::start();
    // SAFETY: plain window creation on this thread, with its message loop.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class = wide("SwaveModMenu");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(window),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        let title = wide("Swave Mod Menu");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), instance, 0);
        SetTimer(hwnd, 1, 33, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !hook.is_null() {
            UnhookWindowsHookEx(hook);
        }
    }
}
