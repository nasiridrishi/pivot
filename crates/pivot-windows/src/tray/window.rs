//! The panel, the card beside it, and what happens on a click.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use pivot_windows::status::{Request, Status};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetSystemMetricsForDpi,
    MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::Shell::{NIN_SELECT, NINF_KEY, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::canvas::{Area, Canvas, Tools};
use crate::client::{self, Client, HEARD, INSTALLED, Service};
use crate::panel::{self, CARD_WIDTH, Card, Look, Plan, Spot, Traffic, View, WIDTH};
use crate::preferences;
use crate::tray::{self, CLICKED, Tray};

/// The icon was chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

const CLASS: PCWSTR = w!("PivotTray");
/// Another copy of the program was opened: show this one.
const SHOW: u32 = WM_APP + 4;

/// Moves the light around the connection in use.
const FRAME: usize = 1;
/// Opens the card.
const REST: usize = 2;
const FRAME_MS: u32 = 33;
const REST_MS: u32 = 500;
/// One time around.
const TURN: f32 = 2.4;

/// How long Windows gets to follow a click.
const PATIENCE: Duration = Duration::from_secs(6);
/// Between the panel and what is beside it.
const MARGIN: f32 = 12.;
const CARD_GAP: f32 = 8.;

const OPEN: usize = 1;
const NOTIFY: usize = 2;
const AT_SIGN_IN: usize = 3;
const QUIT: usize = 4;
const CHECK_SPEED: usize = 5;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

struct App {
    window: HWND,
    card_window: HWND,
    tools: Tools,
    canvas: Canvas,
    card_canvas: Canvas,
    tray: Tray,
    client: Client,

    service: Service,
    traffic: HashMap<String, Traffic>,
    hovered: Option<Spot>,
    card: Option<Card>,
    pending: Option<(String, Instant)>,
    message: Option<String>,

    visible: bool,
    hidden: Option<Instant>,
    started: Instant,
    dpi: u32,
    look: Look,
    moves: bool,
    /// The bottom right corner of the panel, or the one that is nearest to the tray.
    corner: Corner,
}

#[derive(Debug, Clone, Copy, Default)]
struct Corner {
    x: i32,
    y: i32,
    /// Whether the panel hangs down from it, under a taskbar at the top.
    hangs: bool,
}

pub fn complain(text: &str) {
    // SAFETY: the texts are live and end with a zero.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Pivot"), MB_ICONERROR) };
}

pub fn run() -> Result<()> {
    let in_background = std::env::args().any(|argument| argument == "--background");
    // SAFETY: the usual calls of a program with a window, on its one thread.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _only = CreateMutexW(None, false, w!(r"Local\PivotTray"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(first) = FindWindowW(CLASS, w!("Pivot"))
                && !in_background
            {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(first), SHOW, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(handle),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        let make = |title, extra, owner| {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | extra,
                CLASS,
                title,
                WS_POPUP,
                0,
                0,
                0,
                0,
                owner,
                None,
                Some(instance),
                None,
            )
        };
        let window = make(w!("Pivot"), WINDOW_EX_STYLE(0), None)?;
        let card_window = make(w!("Pivot details"), WS_EX_NOACTIVATE, Some(window))?;
        let restarted = RegisterWindowMessageW(w!("TaskbarCreated"));
        RESTARTED.set(restarted);
        let app = App {
            window,
            card_window,
            tools: Tools::new()?,
            canvas: Canvas::new(window),
            card_canvas: Canvas::new(card_window),
            tray: Tray::new(window),
            client: Client::new(window),
            service: Service::Unknown,
            traffic: HashMap::new(),
            hovered: None,
            card: None,
            pending: None,
            message: None,
            visible: false,
            hidden: None,
            started: Instant::now(),
            dpi: 96,
            look: Look {
                dark: false,
                glass: false,
            },
            moves: true,
            corner: Corner::default(),
        };
        APP.set(Some(app));
        with(App::dress);
        with(App::update_tray);
        if !in_background {
            let _ = PostMessageW(Some(window), SHOW, WPARAM(0), LPARAM(0));
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
        // The icon would stay beside the clock until the pointer touched it.
        APP.take();
    }
    Ok(())
}

thread_local! {
    static RESTARTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Nothing if the app is busy already: Windows sends some messages while it handles others.
fn with<T>(act: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(act))
}

fn low(value: isize) -> i32 {
    i32::from(value as i16)
}

unsafe extern "system" fn handle(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    // SAFETY: passes on what Windows gave.
    let default = || unsafe { DefWindowProcW(window, message, wide, long) };
    let is_card = with(|app| window == app.card_window).unwrap_or(false);
    match message {
        // Windows draws no glass behind a window that is not active, as the card never is.
        WM_NCACTIVATE => {
            // SAFETY: as above.
            return unsafe { DefWindowProcW(window, message, WPARAM(1), long) };
        }
        WM_NCHITTEST if is_card => return LRESULT(HTTRANSPARENT as isize),
        WM_PAINT => {
            // SAFETY: the window is open.
            let _ = unsafe { ValidateRect(Some(window), None) };
            with(|app| {
                if is_card {
                    app.paint_card()
                } else {
                    app.paint()
                }
            });
        }
        WM_ACTIVATE if !is_card && low(wide.0 as isize) == WA_INACTIVE as i32 => {
            with(App::hide);
        }
        WM_MOUSEMOVE if !is_card => {
            let point = (low(long.0), low(long.0 >> 16));
            with(|app| app.pointer_at(point));
        }
        WM_MOUSELEAVE if !is_card => {
            with(|app| app.hover(None));
        }
        WM_LBUTTONUP if !is_card => {
            if let Some(Some(spot)) = with(|app| app.hovered.clone()) {
                act(&spot);
            }
        }
        WM_KEYDOWN => key(wide.0 as u16),
        WM_TIMER => {
            with(|app| app.tick(wide.0));
        }
        CLICKED => {
            let point = (low(wide.0 as isize), low(wide.0 as isize >> 16));
            match long.0 as u32 & 0xFFFF {
                NIN_SELECT | NIN_KEYSELECT => {
                    with(App::toggle);
                }
                WM_CONTEXTMENU => menu(point, true),
                _ => {}
            }
        }
        SHOW => {
            with(App::show);
        }
        HEARD => {
            // SAFETY: the message carries a box that only this takes.
            let heard = unsafe { Box::from_raw(long.0 as *mut Service) };
            with(|app| app.hear(*heard));
        }
        INSTALLED => {
            if long.0 == 0 {
                with(App::not_installed);
            } else if client::open_installed() {
                quit();
            }
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            with(App::dress);
            with(App::update_tray);
        }
        WM_DESTROY if !is_card => {
            // SAFETY: a plain call.
            unsafe { PostQuitMessage(0) };
        }
        _ if message != 0 && message == RESTARTED.get() => {
            with(|app| {
                app.tray.forget();
                app.update_tray();
            });
        }
        _ => return default(),
    }
    LRESULT(0)
}

fn quit() {
    if let Some(window) = with(|app| app.window) {
        // SAFETY: the window is open, and the app is not borrowed while it closes.
        let _ = unsafe { DestroyWindow(window) };
    }
}

fn act(spot: &Spot) {
    match spot {
        Spot::Automatic => {
            with(App::toggle_automatic);
        }
        Spot::Connection(name) => {
            with(|app| app.switch_to(name));
        }
        Spot::Install => {
            if let Some(window) = with(|app| {
                app.message = Some("Waiting for Windows to start Pivot’s service.".into());
                app.arrange();
                app.window
            }) {
                client::install(window);
            }
        }
        Spot::Settings => {
            let below = with(|app| {
                let area = app.plan().area(&Spot::Settings).unwrap_or_default();
                let mut point = POINT {
                    x: (area.x * app.scale()) as i32,
                    y: (area.y * app.scale()) as i32,
                };
                // SAFETY: the point is live and the window is open.
                let _ = unsafe {
                    windows::Win32::Graphics::Gdi::ClientToScreen(app.window, &mut point)
                };
                (point.x, point.y)
            });
            if let Some(point) = below {
                menu(point, false);
            }
        }
        Spot::Quit => quit(),
        Spot::Activity(_) => {}
    }
}

fn key(key: u16) {
    let step = match key {
        key if key == VK_ESCAPE.0 => {
            with(App::hide);
            return;
        }
        key if key == VK_RETURN.0 || key == VK_SPACE.0 => {
            if let Some(Some(spot)) = with(|app| app.hovered.clone()) {
                act(&spot);
            }
            return;
        }
        key if key == VK_DOWN.0 || key == VK_TAB.0 => 1,
        key if key == VK_UP.0 => -1,
        _ => return,
    };
    with(|app| app.step(step));
}

/// The menu blocks until it is closed, so the app must not be borrowed meanwhile.
fn menu((x, y): (i32, i32), with_open: bool) {
    let Some((window, checks)) = with(|app| (app.window, app.checks_speed())) else {
        return;
    };
    let notifies = preferences::notifies();
    let checked = if notifies { MF_CHECKED } else { MF_UNCHECKED };
    // SAFETY: the menu is destroyed once, after it has closed, and the texts are static.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        if with_open {
            let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open Pivot"));
            let _ = SetMenuDefaultItem(menu, OPEN as u32, 0);
        }
        let _ = AppendMenuW(
            menu,
            MF_STRING | checked,
            NOTIFY,
            w!("Notify me about switches"),
        );
        let state = match checks {
            Some(true) => MF_CHECKED,
            Some(false) => MF_UNCHECKED,
            None => MF_GRAYED,
        };
        let _ = AppendMenuW(
            menu,
            MF_STRING | state,
            CHECK_SPEED,
            w!("Leave connections that are too slow"),
        );
        let _ = AppendMenuW(menu, MF_STRING, AT_SIGN_IN, w!("Open at sign-in…"));
        if with_open {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit"));
        }
        // Without it the menu would stay open when the user clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            window,
            None,
        );
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    match chosen {
        OPEN => {
            with(App::show);
        }
        NOTIFY => preferences::set_notifies(!notifies),
        CHECK_SPEED => {
            let on = !checks.unwrap_or(true);
            with(|app| app.client.send(Request::SetCheckSpeed(on)));
        }
        AT_SIGN_IN => {
            // SAFETY: the texts are static.
            unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    w!("ms-settings:startupapps"),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
            }
        }
        QUIT => quit(),
        _ => {}
    }
}

impl App {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.
    }

    fn view(&self) -> View<'_> {
        let turns = self.started.elapsed().as_secs_f32() / TURN;
        View {
            service: &self.service,
            hovered: self.hovered.as_ref(),
            pending: self.pending.as_ref().map(|(name, _)| name.as_str()),
            message: self.message.as_deref(),
            turn: self.moves.then_some(turns.fract()),
            look: self.look,
        }
    }

    fn plan(&self) -> Plan {
        panel::plan(&self.tools, &self.view())
    }

    /// Takes on the user's theme.
    fn dress(&mut self) {
        self.look.dark = preferences::is_dark();
        self.moves = preferences::moves();
        self.look.glass = [self.window, self.card_window]
            .into_iter()
            .all(|window| dress(window, self.look.dark));
        self.redraw();
    }

    fn update_tray(&mut self) {
        let running = match &self.service {
            Service::Running(status) => Some(status),
            _ => None,
        };
        let in_use = running.and_then(Status::in_use);
        let urgent = running
            .and_then(|status| status.recommendation.as_ref())
            .is_some_and(|advice| advice.urgent);
        let known = self.service != Service::Unknown;
        let symbol = if urgent || (running.is_none() && known) {
            '\u{E7BA}'
        } else {
            '\u{E8AB}'
        };
        let tip = match (&self.service, in_use) {
            (Service::Running(_), Some(link)) => format!("Pivot: {}", link.title),
            (Service::Running(_), None) => "Pivot: no connection".into(),
            (Service::Unknown, _) => "Pivot".into(),
            _ => "Pivot isn’t running".into(),
        };
        // SAFETY: a plain call.
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, taskbar_dpi()) };
        self.tray.show(tray::Look {
            symbol,
            dark: self.look.dark,
            size,
            tip,
        });
    }

    fn hear(&mut self, heard: Service) {
        let before = std::mem::replace(&mut self.service, heard);
        if let (Service::Running(old), Service::Running(new)) = (&before, &self.service) {
            self.traffic = traffic(old, new, &self.traffic);
            if preferences::notifies() {
                self.announce(old, new);
            }
        }
        if let Service::Running(status) = &self.service {
            self.message = None;
            let in_use = status.in_use().map(|c| &c.report.interface);
            self.pending = self
                .pending
                .take()
                .filter(|(name, since)| Some(name) != in_use && since.elapsed() < PATIENCE);
        }
        self.update_tray();
        if self.visible {
            self.arrange();
        }
    }

    fn announce(&self, old: &Status, new: &Status) {
        if new.switches.last() != old.switches.last()
            && let Some(switch) = new.switches.last().filter(|switch| switch.automatic)
        {
            let name = pivot_windows::status::title(&switch.to);
            self.tray.notify(&format!("Switched to {name}"));
        }
        if new.recommendation != old.recommendation
            && let Some(advice) = &new.recommendation
        {
            let name = pivot_windows::status::title(&advice.interface);
            self.tray.notify(&if advice.urgent {
                format!("The connection in use has stopped answering. {name} works.")
            } else {
                format!("{name} has been steadier for a while.")
            });
        }
    }

    fn not_installed(&mut self) {
        self.message = Some(
            "Pivot’s service could not be started. Run “pivot install” in a terminal as \
             administrator to see why."
                .into(),
        );
        self.show();
    }

    /// Nothing while the service does not answer.
    fn checks_speed(&self) -> Option<bool> {
        match &self.service {
            Service::Running(status) => Some(status.check_speed),
            _ => None,
        }
    }

    fn toggle_automatic(&mut self) {
        if let Service::Running(status) = &mut self.service {
            // Shown at once. The service's answer comes right after.
            status.automatic = !status.automatic;
            self.client.send(Request::SetAutomatic(status.automatic));
            self.redraw();
        }
    }

    fn switch_to(&mut self, name: &str) {
        let Service::Running(status) = &self.service else {
            return;
        };
        let usable =
            panel::find(status, name).is_some_and(|link| link.report.alive && !link.report.primary);
        // One at a time: each stalls open connections for a few seconds.
        if status.automatic || self.pending.is_some() || !usable {
            return;
        }
        self.pending = Some((name.to_owned(), Instant::now()));
        self.client.send(Request::SwitchTo(Some(name.to_owned())));
        self.redraw();
    }

    fn toggle(&mut self) {
        // The click that hides the panel, by taking the focus from it, is this same click.
        let just_hidden = self
            .hidden
            .is_some_and(|at| at.elapsed() < Duration::from_millis(300));
        if self.visible {
            self.hide();
        } else if !just_hidden {
            self.show();
        }
    }

    fn show(&mut self) {
        self.find_corner();
        self.visible = true;
        self.moves = preferences::moves();
        self.client.watch(true);
        self.arrange();
        // SAFETY: the window is open.
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOW);
            let _ = SetForegroundWindow(self.window);
            SetTimer(Some(self.window), FRAME, FRAME_MS, None);
        }
    }

    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.hidden = Some(Instant::now());
        self.message = None;
        self.hover(None);
        self.client.watch(false);
        // SAFETY: the window is open.
        unsafe {
            let _ = KillTimer(Some(self.window), FRAME);
            let _ = ShowWindow(self.window, SW_HIDE);
        }
    }

    /// Above the icon, or under it where the taskbar is at the top.
    fn find_corner(&mut self) {
        let mut near = POINT::default();
        let icon = self.tray.place();
        // SAFETY: the out-values are live.
        unsafe {
            match icon {
                Some(icon) => {
                    near.x = i32::midpoint(icon.left, icon.right);
                    near.y = i32::midpoint(icon.top, icon.bottom);
                }
                None => {
                    let _ = GetCursorPos(&mut near);
                }
            }
            let monitor = MonitorFromPoint(near, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut same) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
            self.dpi = dpi;
            let margin = (MARGIN * self.scale()) as i32;
            let width = (WIDTH * self.scale()).ceil() as i32;
            let work = info.rcWork;
            let hangs = near.y < i32::midpoint(work.top, work.bottom);
            let least = work.left + margin + width;
            let most = (work.right - margin).max(least);
            self.corner = Corner {
                x: (near.x + width / 2).clamp(least, most),
                y: if hangs {
                    work.top + margin
                } else {
                    work.bottom - margin
                },
                hangs,
            };
        }
    }

    /// Gives the panel the size of what it shows, and draws it and the card again.
    fn arrange(&mut self) {
        let plan = self.plan();
        if let Some(Spot::Connection(_)) = &self.hovered
            && self.hovered.as_ref().and_then(|s| plan.area(s)).is_none()
        {
            self.hover(None);
        }
        let width = (WIDTH * self.scale()).ceil() as i32;
        let height = (plan.height * self.scale()).ceil() as i32;
        let top = if self.corner.hangs {
            self.corner.y
        } else {
            self.corner.y - height
        };
        // This runs with each new status. Raising the window then would cover the open menu.
        // SAFETY: the window is open.
        let _ = unsafe {
            SetWindowPos(
                self.window,
                None,
                self.corner.x - width,
                top,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        self.redraw();
        if self.card.is_some() {
            self.open_card();
        }
    }

    fn redraw(&self) {
        // SAFETY: the window is open.
        let _ = unsafe { InvalidateRect(Some(self.window), None, false) };
    }

    fn paint(&mut self) {
        let plan = self.plan();
        let mut canvas = std::mem::replace(&mut self.canvas, Canvas::new(self.window));
        let view = self.view();
        // What failed once is tried again with the next frame.
        let _ = canvas.draw(&self.tools, self.dpi, |pen| panel::draw(pen, &plan, &view));
        self.canvas = canvas;
    }

    fn paint_card(&mut self) {
        if let Some(card) = &self.card {
            let look = self.look;
            let _ = self
                .card_canvas
                .draw(&self.tools, self.dpi, |pen| card.draw(pen, look));
        }
    }

    fn pointer_at(&mut self, (x, y): (i32, i32)) {
        let point = (x as f32 / self.scale(), y as f32 / self.scale());
        let spot = self.plan().at(point).cloned();
        if spot != self.hovered {
            self.hover(spot);
        }
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.window,
            dwHoverTime: 0,
        };
        // SAFETY: the record is live.
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }

    fn step(&mut self, by: isize) {
        let spots: Vec<Spot> = self
            .plan()
            .spots
            .into_iter()
            .map(|(_, spot)| spot)
            .filter(|spot| !matches!(spot, Spot::Activity(_)))
            .collect();
        let now = self
            .hovered
            .as_ref()
            .and_then(|hovered| spots.iter().position(|spot| spot == hovered));
        let next = match (now, by) {
            (Some(now), by) => (now as isize + by).rem_euclid(spots.len() as isize) as usize,
            (None, 1) => 0,
            (None, _) => spots.len() - 1,
        };
        self.hover(spots.get(next).cloned());
    }

    fn hover(&mut self, spot: Option<Spot>) {
        self.hovered = spot;
        self.card = None;
        // SAFETY: the windows are open.
        unsafe {
            let _ = ShowWindow(self.card_window, SW_HIDE);
            if self.hovered.is_some() {
                SetTimer(Some(self.window), REST, REST_MS, None);
            } else {
                let _ = KillTimer(Some(self.window), REST);
            }
        }
        self.redraw();
    }

    fn tick(&mut self, timer: usize) {
        match timer {
            FRAME if self.moves => self.redraw(),
            REST => {
                // SAFETY: the window is open.
                let _ = unsafe { KillTimer(Some(self.window), REST) };
                self.open_card();
            }
            _ => {}
        }
    }

    /// Level with what the pointer is on, on whichever side of the panel has room.
    fn open_card(&mut self) {
        let Some(spot) = &self.hovered else {
            return;
        };
        self.card = match (spot, &self.service) {
            (Spot::Connection(name), Service::Running(status)) => {
                panel::find(status, name).map(|link| {
                    Card::Connection(Box::new(link.clone()), self.traffic.get(name).copied())
                })
            }
            _ => Card::hint(spot, &self.service),
        };
        let (Some(card), Some(row)) = (&self.card, self.plan().area(spot)) else {
            return;
        };
        let scale = self.scale();
        let (width, height) = card.size(&self.tools);
        let (width, height) = (
            (width * scale).ceil() as i32,
            (height * scale).ceil() as i32,
        );
        let mut panel = RECT::default();
        // SAFETY: the windows are open and the out-values are live.
        unsafe {
            let _ = GetWindowRect(self.window, &mut panel);
            let near = POINT {
                x: panel.left,
                y: panel.top,
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(MonitorFromPoint(near, MONITOR_DEFAULTTONEAREST), &mut info);
            let gap = (CARD_GAP * scale) as i32;
            let mut x = panel.left - gap - width;
            if x < info.rcWork.left {
                x = panel.right + gap;
            }
            let y = place(row, panel.top, height, scale, info.rcWork, gap);
            let _ = SetWindowPos(
                self.card_window,
                None,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.card_window), None, false);
        }
        debug_assert!(width as f32 <= (CARD_WIDTH * scale).ceil());
    }
}

/// Of the card's top: level with the row, but never off the screen.
fn place(row: Area, panel: i32, height: i32, scale: f32, work: RECT, gap: i32) -> i32 {
    let top = panel + (row.y * scale) as i32;
    top.min(work.bottom - gap - height).max(work.top + gap)
}

/// Bytes per second since the last time the service measured. Between two of its rounds the
/// last speeds stay.
fn traffic(
    old: &Status,
    new: &Status,
    last: &HashMap<String, Traffic>,
) -> HashMap<String, Traffic> {
    if new.measured == old.measured {
        return last.clone();
    }
    let seconds = new.measured.saturating_sub(old.measured) as f64 / 1000.;
    let speeds = new.connections.iter().filter_map(|link| {
        let name = &link.report.interface;
        let before = panel::find(old, name)?;
        // Counters start over when an adapter comes back, and the clock with the computer.
        let down = link.received.checked_sub(before.received)?;
        let up = link.sent.checked_sub(before.sent)?;
        let traffic = Traffic {
            down: down as f64 / seconds,
            up: up as f64 / seconds,
        };
        (seconds > 0.).then(|| (name.clone(), traffic))
    });
    speeds.collect()
}

fn taskbar_dpi() -> u32 {
    let (mut dpi, mut same) = (96, 96);
    // SAFETY: the out-values are live.
    unsafe {
        let main = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(main, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    dpi
}

/// Rounds the corners and asks for glass. Says whether there is some: Windows 10 has none.
fn dress(window: HWND, dark: bool) -> bool {
    let set = |what: DWMWINDOWATTRIBUTE, value: i32| {
        // SAFETY: the window is open, and the value is live and of the stated size.
        unsafe {
            DwmSetWindowAttribute(
                window,
                what,
                (&raw const value).cast::<c_void>(),
                size_of::<i32>() as u32,
            )
        }
    };
    let whole = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    // SAFETY: the window is open and the record is live.
    let _ = unsafe { DwmExtendFrameIntoClientArea(window, &whole) };
    let _ = set(DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(dark));
    let _ = set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
    set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0).is_ok()
}
