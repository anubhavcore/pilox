//! Notification-area icon and its context menu (the settings entry point).

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, SetForegroundWindow, TrackPopupMenu,
    HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    TPM_BOTTOMALIGN, TPM_CENTERALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

use super::window::Window;
use crate::modules::widgets::cells::{StatsView, Zone, MAX_ZONES, PHOTO_EVERY_LABELS};
use crate::modules::widgets::zones;

pub const MENU_QUIT: u32 = 1;
pub const MENU_NOTCH: u32 = 2;
pub const MENU_FLOATING: u32 = 3;
pub const MENU_CAPTURE: u32 = 4;
/// Theme `i` is command `MENU_THEME_BASE + i`.
pub const MENU_THEME_BASE: u32 = 100;
/// "Desktop clock" commands live in `MENU_CLOCK_BASE..MENU_CLOCK_END`.
pub const MENU_CLOCK_BASE: u32 = 200;
pub const CLOCK_SHOW: u32 = 200;
pub const CLOCK_EDIT: u32 = 201;
pub const CLOCK_SHADOW: u32 = 202;
pub const CLOCK_ON_TOP: u32 = 203;
pub const CLOCK_ADD: u32 = 204;
pub const CLOCK_REMOVE: u32 = 205;
pub const CLOCK_TIGHTER: u32 = 206;
pub const CLOCK_WIDER: u32 = 207;
pub const CLOCK_SMALLER: u32 = 208;
pub const CLOCK_LARGER: u32 = 209;
pub const CLOCK_SIZE_RESET: u32 = 210;
/// Left, centre, right.
pub const CLOCK_ALIGN_BASE: u32 = 211;
pub const CLOCK_PRESET_BASE: u32 = 220;
pub const CLOCK_COLOUR_BASE: u32 = 240;
pub const CLOCK_FONT_BASE: u32 = 260;
const MENU_CLOCK_END: u32 = 300;
/// "Desktop widgets": pin or unpin each kind (room for 16 kinds), and the commands of a
/// right-clicked widget.
pub const WIDGET_PIN_BASE: u32 = 300;
pub const WIDGET_BACKDROP: u32 = 316;
pub const WIDGET_UNPIN: u32 = 317;
/// The Focus timer card's Start / Pause / Resume.
pub const WIDGET_TIMER_TOGGLE: u32 = 318;
/// The Focus timer card's End.
pub const WIDGET_TIMER_END: u32 = 320;
/// The Photo card's "Choose photo..." and its "Date badge" switch.
pub const WIDGET_PHOTO_CHOOSE: u32 = 322;
pub const WIDGET_PHOTO_BADGE: u32 = 323;
/// The Weather card's "Fahrenheit (°F)" switch.
pub const WIDGET_WEATHER_UNIT: u32 = 324;
/// The World Time card's "Remove" entries, one per row.
pub const WIDGET_ZONE_REMOVE_BASE: u32 = 326;
/// The World Time card's "Add time zone" list, by `zones::pick` index.
pub const WIDGET_ZONE_ADD_BASE: u32 = WIDGET_ZONE_REMOVE_BASE + 10;
/// The System Stats card's "View" list (CPU, GPU, RAM, Network).
pub const WIDGET_STATS_VIEW_BASE: u32 = WIDGET_ZONE_ADD_BASE + zones::PICKS as u32;
/// The Photo card's "Next photo", "Choose folder..." and "Change every" list.
pub const WIDGET_PHOTO_NEXT: u32 = WIDGET_STATS_VIEW_BASE + StatsView::ALL.len() as u32;
pub const WIDGET_PHOTO_FOLDER: u32 = WIDGET_PHOTO_NEXT + 1;
pub const WIDGET_PHOTO_EVERY_BASE: u32 = WIDGET_PHOTO_FOLDER + 1;
const MENU_WIDGET_END: u32 = WIDGET_PHOTO_EVERY_BASE + PHOTO_EVERY_LABELS.len() as u32;
/// The dock's menu (`DockMenu`).
pub const DOCK_OPEN: u32 = 1000;
pub const DOCK_PIN: u32 = 1001;
pub const DOCK_CLOSE: u32 = 1002;
pub const DOCK_AUTOHIDE: u32 = 1003;
pub const DOCK_SETTINGS: u32 = 1004;
const MENU_DOCK_END: u32 = 1005;
const ICON_ID: u32 = 1;

/// The "Desktop clock" entries, for the clock the menu edits.
pub struct ClockMenu {
    /// False when settings hold no clock at all: only "Add a clock" is offered.
    pub exists: bool,
    pub enabled: bool,
    pub editing: bool,
    pub shadow: bool,
    pub on_top: bool,
    /// 0 left, 1 centre, 2 right.
    pub align: usize,
    pub presets: &'static [&'static str],
    pub colours: &'static [&'static str],
    pub fonts: &'static [&'static str],
    pub can_add: bool,
    pub can_remove: bool,
    /// The menu of a right-clicked clock: its entries alone, not nested under the tray menu.
    pub flat: bool,
    /// Set when the right-clicked cell is a widget rather than a clock.
    pub widget: Option<WidgetItems>,
}

/// The entries of a right-clicked widget besides the shared look entries.
pub struct WidgetItems {
    pub name: &'static str,
    pub backdrop: bool,
    /// The Focus timer card.
    pub timer: bool,
    /// The toggle's label: "Start session", "Pause", "Resume" or "Start break".
    pub toggle: &'static str,
    /// The World Time card.
    pub world: Option<WorldItems>,
    /// The Photo card.
    pub photo: Option<PhotoItems>,
    /// The Weather card: whether it shows degrees F.
    pub weather: Option<bool>,
    /// The System Stats card: the view shown.
    pub stats: Option<StatsView>,
}

/// The Photo card's entries: its date badge and "Change every" choice (index into
/// `PHOTO_EVERY_LABELS`).
pub struct PhotoItems {
    pub badge: bool,
    pub every: usize,
}

/// The World Time card's entries.
pub struct WorldItems {
    /// The card's row labels, for their "Remove" entries.
    pub rows: Vec<String>,
    /// Only the "Add time zone" list (the card's "+ ADD" pill).
    pub add_only: bool,
}

/// The tray's "Desktop widgets" submenu: one checkable entry per kind.
pub struct WidgetsMenu {
    pub names: [&'static str; crate::modules::widgets::cells::KINDS.len()],
    pub pinned: [bool; crate::modules::widgets::cells::KINDS.len()],

    pub editing: bool,
}

/// The dock's menu: an app's own entries (none away from the apps), then the dock's.
pub struct DockMenu {
    pub app: Option<DockAppItems>,
    pub autohide: bool,
    /// The bottom centre of the menu, screen px: it stands over what was clicked.
    pub at: (i32, i32),
}

pub struct DockAppItems {
    pub name: String,
    pub pinned: bool,
    /// Its open windows.
    pub windows: usize,
}

/// What the menu shows. Built by the app before the modal loop starts, so the loop runs with
/// no borrow of app state alive.
pub struct MenuModel {
    /// Theme names in table order; empty hides the theme, mode and capture entries.
    pub themes: &'static [&'static str],
    pub theme: usize,
    pub notch: bool,
    pub capture_excluded: bool,
    /// Hotkeys another application owns ("Ctrl+Alt+N (open / close)").
    pub conflicts: Vec<String>,
    pub clock: Option<ClockMenu>,
    pub widgets: Option<WidgetsMenu>,
    /// The dock's menu, instead of everything above.
    pub dock: Option<DockMenu>,
}

/// Tray icon registered on a window; removed on drop.
pub struct Tray {
    /// Not owned: the window belongs to a `Window` that is dropped after the tray.
    hwnd: HWND,
}

impl Tray {
    /// The icon for `window`'s lifetime. Explorer may not be there yet (a slow sign-in): it is
    /// put there again when explorer says it has a taskbar (`created_message`).
    pub fn add(window: &Window, callback_msg: u32) -> Self {
        if let Err(e) = put(window.raw(), callback_msg) {
            crate::log!("tray icon unavailable: {:?}", e.code());
        }
        Self {
            hwnd: window.hwnd(),
        }
    }
}

/// Puts the icon of window `hwnd` into the tray, or renews the one that is there. Waits for
/// explorer: T0 at start-up only, else T2.
pub fn put(hwnd: isize, callback_msg: u32) -> Result<()> {
    let icon = super::ownicon::small(hwnd)?;
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(hwnd as *mut core::ffi::c_void),
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: callback_msg,
        hIcon: icon.0,
        ..Default::default()
    };
    for (dst, src) in nid.szTip.iter_mut().zip("Pilox".encode_utf16()) {
        *dst = src;
    }
    // SAFETY: `nid` is fully initialised and lives for the calls; explorer looks the window up
    // by its handle. Adding an icon that is there is refused, changing it then works.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
            || Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
        {
            return Ok(());
        }
    }
    Err(windows::core::Error::from_thread())
}

/// The message explorer sends to every window when it has made a new taskbar: after it
/// restarted, and when the main monitor's scale changes. Icons, appbars and the taskbar's own
/// window are new then. 0 when it cannot be registered.
pub fn created_message() -> u32 {
    // SAFETY: a static message name.
    unsafe { windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(w!("TaskbarCreated")) }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        };
        // SAFETY: removes the icon this value added; `nid` lives for the call.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}

/// Owner of a menu handle; destroys it (and every submenu attached to it) on drop.
struct Menu(HMENU);

impl Menu {
    fn new() -> Option<Self> {
        // SAFETY: plain menu creation; the handle is wrapped immediately.
        unsafe { CreatePopupMenu() }.ok().map(Menu)
    }

    fn item(&self, flags: MENU_ITEM_FLAGS, id: u32, text: &str) {
        let text = HSTRING::from(text);
        // SAFETY: live menu owned by self; the string lives for the call.
        unsafe {
            let _ = AppendMenuW(self.0, MF_STRING | flags, id as usize, &text);
        }
    }

    fn separator(&self) {
        // SAFETY: live menu owned by self.
        unsafe {
            let _ = AppendMenuW(self.0, MF_SEPARATOR, 0, PCWSTR::null());
        }
    }

    /// Appends `sub` as a popup. On success the parent destroys it, so ownership moves.
    fn submenu(&self, sub: Menu, text: &str) {
        let text = HSTRING::from(text);
        // SAFETY: both menus are live; the string lives for the call.
        let ok = unsafe { AppendMenuW(self.0, MF_POPUP, sub.0 .0 as usize, &text) }.is_ok();
        if ok {
            std::mem::forget(sub);
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: the menu is owned by self and destroyed exactly once.
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

fn check(on: bool) -> MENU_ITEM_FLAGS {
    if on {
        MF_CHECKED
    } else {
        MENU_ITEM_FLAGS(0)
    }
}

fn grey(off: bool) -> MENU_ITEM_FLAGS {
    if off {
        MF_GRAYED
    } else {
        MENU_ITEM_FLAGS(0)
    }
}

fn list(names: &[&str], base: u32, checked: Option<usize>) -> Option<Menu> {
    let m = Menu::new()?;
    for (i, name) in names.iter().enumerate() {
        m.item(check(checked == Some(i)), base + i as u32, name);
    }
    Some(m)
}

fn look_items(m: &Menu, c: &ClockMenu) -> Option<()> {
    m.submenu(list(c.colours, CLOCK_COLOUR_BASE, None)?, "Colour");
    m.submenu(list(c.fonts, CLOCK_FONT_BASE, None)?, "Font");
    let spacing = Menu::new()?;
    spacing.item(MENU_ITEM_FLAGS(0), CLOCK_WIDER, "Wider");
    spacing.item(MENU_ITEM_FLAGS(0), CLOCK_TIGHTER, "Tighter");
    m.submenu(spacing, "Letter spacing");
    let size = Menu::new()?;
    size.item(MENU_ITEM_FLAGS(0), CLOCK_LARGER, "Larger");
    size.item(MENU_ITEM_FLAGS(0), CLOCK_SMALLER, "Smaller");
    size.item(MENU_ITEM_FLAGS(0), CLOCK_SIZE_RESET, "Reset");
    m.submenu(size, "Size");
    m.submenu(
        list(
            &["Left", "Centre", "Right"],
            CLOCK_ALIGN_BASE,
            Some(c.align),
        )?,
        "Align",
    );
    m.item(check(c.shadow), CLOCK_SHADOW, "Shadow");
    Some(())
}

/// The "Add time zone" list: this PC's time, UTC, then a submenu of cities per region, each
/// with its standard offset.
fn zone_list(m: &Menu) -> Option<()> {
    let add = |i: usize| WIDGET_ZONE_ADD_BASE + i as u32;
    m.item(MENU_ITEM_FLAGS(0), add(zones::PICK_LOCAL), "This PC's time");
    m.item(MENU_ITEM_FLAGS(0), add(zones::PICK_UTC), "UTC");
    m.separator();
    for (r, region) in zones::REGIONS.iter().enumerate() {
        let sub = Menu::new()?;
        for (i, c) in zones::CITIES.iter().enumerate() {
            if c.region == r {
                let text = format!("{}\t{}", c.name, Zone::offset_label(c.offset_min));
                sub.item(MENU_ITEM_FLAGS(0), add(zones::PICK_UTC + 1 + i), &text);
            }
        }
        m.submenu(sub, region);
    }
    Some(())
}

fn world_items(m: &Menu, z: &WorldItems) -> Option<()> {
    for (i, place) in z.rows.iter().enumerate() {
        let id = WIDGET_ZONE_REMOVE_BASE + i as u32;
        m.item(MENU_ITEM_FLAGS(0), id, &format!("Remove {place}"));
    }
    if z.rows.len() < MAX_ZONES {
        let sub = Menu::new()?;
        zone_list(&sub)?;
        m.submenu(sub, "Add time zone");
    } else {
        m.item(MF_GRAYED, 0, "Add time zone (3 at most)");
    }
    m.separator();
    Some(())
}

fn widget_items(m: &Menu, c: &ClockMenu, w: &WidgetItems) -> Option<()> {
    if w.world.as_ref().is_some_and(|z| z.add_only) {
        return zone_list(m);
    }
    m.item(MF_GRAYED, 0, w.name);
    m.item(check(c.editing), CLOCK_EDIT, "Move and resize");
    m.separator();
    if w.timer {
        m.item(MENU_ITEM_FLAGS(0), WIDGET_TIMER_TOGGLE, w.toggle);
        m.item(MENU_ITEM_FLAGS(0), WIDGET_TIMER_END, "End");
        m.separator();
    }
    if let Some(z) = &w.world {
        world_items(m, z)?;
    }
    if let Some(p) = &w.photo {
        m.item(MENU_ITEM_FLAGS(0), WIDGET_PHOTO_NEXT, "Next photo");
        m.item(
            MENU_ITEM_FLAGS(0),
            WIDGET_PHOTO_CHOOSE,
            "Choose photo\u{2026}",
        );
        m.item(
            MENU_ITEM_FLAGS(0),
            WIDGET_PHOTO_FOLDER,
            "Choose folder\u{2026}",
        );
        let every = list(&PHOTO_EVERY_LABELS, WIDGET_PHOTO_EVERY_BASE, Some(p.every))?;
        m.submenu(every, "Change every");
        m.item(check(p.badge), WIDGET_PHOTO_BADGE, "Date badge");
        m.separator();
    }
    if let Some(f) = w.weather {
        m.item(check(f), WIDGET_WEATHER_UNIT, "Fahrenheit (\u{00B0}F)");
        m.separator();
    }
    if let Some(v) = w.stats {
        let names = StatsView::ALL.map(StatsView::label);
        m.submenu(
            list(&names, WIDGET_STATS_VIEW_BASE, Some(v.index()))?,
            "View",
        );
        m.separator();
    }
    look_items(m, c)?;
    m.item(check(w.backdrop), WIDGET_BACKDROP, "Backdrop");
    m.item(check(c.on_top), CLOCK_ON_TOP, "Keep above windows");
    m.separator();
    m.item(MENU_ITEM_FLAGS(0), WIDGET_UNPIN, "Unpin");
    Some(())
}

fn clock_items(m: &Menu, c: &ClockMenu) -> Option<()> {
    if let Some(w) = &c.widget {
        return widget_items(m, c, w);
    }
    if !c.exists {
        m.item(MENU_ITEM_FLAGS(0), CLOCK_ADD, "Add a clock");
        return Some(());
    }
    m.item(check(c.enabled), CLOCK_SHOW, "Show");
    m.item(
        check(c.editing) | grey(!c.enabled),
        CLOCK_EDIT,
        "Move and resize",
    );
    m.separator();
    m.submenu(list(c.presets, CLOCK_PRESET_BASE, None)?, "Style");
    look_items(m, c)?;
    m.item(check(c.on_top), CLOCK_ON_TOP, "Keep above windows");
    m.separator();
    m.item(grey(!c.can_add), CLOCK_ADD, "Add another clock");
    m.item(grey(!c.can_remove), CLOCK_REMOVE, "Remove this clock");
    Some(())
}

/// `&` marks a shortcut letter in a menu; a name's own is doubled. Pure.
fn literal(name: &str) -> String {
    name.replace('&', "&&")
}

fn dock_items(m: &Menu, d: &DockMenu) {
    let plain = MENU_ITEM_FLAGS(0);
    if let Some(a) = &d.app {
        m.item(MF_GRAYED, 0, &literal(&a.name));
        m.separator();
        let open = if a.windows > 0 { "New window" } else { "Open" };
        m.item(plain, DOCK_OPEN, open);
        let pin = if a.pinned {
            "Unpin from the dock"
        } else {
            "Pin to the dock"
        };
        m.item(plain, DOCK_PIN, pin);
        match a.windows {
            0 => {}
            1 => m.item(plain, DOCK_CLOSE, "Close window"),
            n => m.item(plain, DOCK_CLOSE, &format!("Close all {n} windows")),
        }
        m.separator();
    }
    m.item(
        check(d.autohide),
        DOCK_AUTOHIDE,
        "Hide the dock automatically",
    );
    m.item(plain, DOCK_SETTINGS, "Dock settings\u{2026}");
}

fn build(model: &MenuModel) -> Option<Menu> {
    let menu = Menu::new()?;
    if let Some(d) = &model.dock {
        dock_items(&menu, d);
        return Some(menu);
    }
    if let Some(c) = &model.clock {
        if c.flat {
            clock_items(&menu, c)?;
            return Some(menu);
        }
    }
    if !model.themes.is_empty() {
        let themes = Menu::new()?;
        for (i, name) in model.themes.iter().enumerate() {
            themes.item(check(i == model.theme), MENU_THEME_BASE + i as u32, name);
        }
        menu.submenu(themes, "Theme");
        let mode = Menu::new()?;
        mode.item(check(model.notch), MENU_NOTCH, "Notch");
        mode.item(check(!model.notch), MENU_FLOATING, "Floating");
        menu.submenu(mode, "Mode");
        menu.item(
            check(model.capture_excluded),
            MENU_CAPTURE,
            "Hide from screen capture",
        );
        menu.separator();
    }
    if let Some(c) = &model.clock {
        let clock = Menu::new()?;
        clock_items(&clock, c)?;
        menu.submenu(clock, "Desktop clock");
    }
    if let Some(w) = &model.widgets {
        let sub = Menu::new()?;
        for (i, name) in w.names.iter().enumerate() {
            sub.item(check(w.pinned[i]), WIDGET_PIN_BASE + i as u32, name);
        }
        sub.separator();
        sub.item(check(w.editing), CLOCK_EDIT, "Move and resize");
        menu.submenu(sub, "Desktop widgets");
    }
    if model.clock.is_some() || model.widgets.is_some() {
        menu.separator();
    }
    for label in &model.conflicts {
        menu.item(MF_GRAYED, 0, &format!("{label} is used by another app"));
    }
    if !model.conflicts.is_empty() {
        menu.separator();
    }
    menu.item(MENU_ITEM_FLAGS(0), MENU_QUIT, "Quit");
    Some(menu)
}

/// Makes this process's menus dark, or as Windows has them again. The switch has no name in
/// uxtheme's exports, only the ordinals 135 (SetPreferredAppMode) and 136 (FlushMenuThemes);
/// without them the menu stays light.
fn dark_menus(on: bool) {
    use windows::core::{w, PCSTR};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    const FORCE_DARK: i32 = 2;
    // SAFETY: uxtheme is loaded by user32's themed menus and stays; both ordinals have had
    // these signatures since Windows 10 1903, and Pilox runs on Windows 11 only.
    unsafe {
        let Ok(ux) = GetModuleHandleW(w!("uxtheme.dll")) else {
            return;
        };
        let by = |n: usize| GetProcAddress(ux, PCSTR(n as *const u8));
        if let (Some(mode), Some(flush)) = (by(135), by(136)) {
            let mode: extern "system" fn(i32) -> i32 = std::mem::transmute(mode);
            let flush: extern "system" fn() = std::mem::transmute(flush);
            mode(if on { FORCE_DARK } else { 0 });
            flush();
        }
    }
}

/// Shows the context menu at the cursor and returns the chosen command (0 = dismissed).
/// Runs a modal loop: the caller must not hold a borrow of app state.
pub fn run_menu(hwnd: HWND, model: &MenuModel) -> u32 {
    let Some(menu) = build(model) else {
        return 0;
    };
    let mut pt = POINT::default();
    // SAFETY: `pt` is a local; `menu` is live for the whole call.
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let mut place = TPM_BOTTOMALIGN;
        if let Some(d) = &model.dock {
            (pt.x, pt.y) = d.at;
            place |= TPM_CENTERALIGN;
        }
        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        // The dock is dark whatever Windows' colour mode is.
        let dark = model.dock.is_some();
        if dark {
            dark_menus(true);
        }
        let id = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | place,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
        .0 as u32;
        if dark {
            dark_menus(false);
        }
        id
    }
}

/// Dismisses the open menu, for `--demo`.
pub fn end_menu() {
    // SAFETY: ends the calling thread's own menu, if one is open.
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::EndMenu();
    }
}

/// What a menu command means. Pure, so the click path (which scripts cannot drive) is tested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Quit,
    Mode {
        notch: bool,
    },
    ToggleCapture,
    Theme(usize),
    /// A "Desktop clock" command, by its menu id.
    Clock(u32),
    /// A "Desktop widgets" command, by its menu id.
    Widget(u32),
    /// A command of the dock's menu, by its menu id.
    Dock(u32),
    Nothing,
}

pub fn menu_action(id: u32, theme_count: usize) -> MenuAction {
    match id {
        MENU_QUIT => MenuAction::Quit,
        MENU_NOTCH => MenuAction::Mode { notch: true },
        MENU_FLOATING => MenuAction::Mode { notch: false },
        MENU_CAPTURE => MenuAction::ToggleCapture,
        _ if id >= MENU_THEME_BASE && ((id - MENU_THEME_BASE) as usize) < theme_count => {
            MenuAction::Theme((id - MENU_THEME_BASE) as usize)
        }
        _ if (MENU_CLOCK_BASE..MENU_CLOCK_END).contains(&id) => MenuAction::Clock(id),
        _ if (WIDGET_PIN_BASE..MENU_WIDGET_END).contains(&id) => MenuAction::Widget(id),
        _ if (DOCK_OPEN..MENU_DOCK_END).contains(&id) => MenuAction::Dock(id),
        _ => MenuAction::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemID, GetMenuState, GetSubMenu, MF_BYPOSITION,
    };

    #[test]
    fn commands_map_to_actions() {
        assert_eq!(menu_action(MENU_QUIT, 10), MenuAction::Quit);
        assert_eq!(
            menu_action(MENU_NOTCH, 10),
            MenuAction::Mode { notch: true }
        );
        assert_eq!(
            menu_action(MENU_FLOATING, 10),
            MenuAction::Mode { notch: false }
        );
        assert_eq!(menu_action(MENU_CAPTURE, 10), MenuAction::ToggleCapture);
        assert_eq!(menu_action(MENU_THEME_BASE, 10), MenuAction::Theme(0));
        assert_eq!(menu_action(MENU_THEME_BASE + 9, 10), MenuAction::Theme(9));
        assert_eq!(menu_action(MENU_THEME_BASE + 10, 10), MenuAction::Nothing);
        assert_eq!(menu_action(0, 10), MenuAction::Nothing, "dismissed menu");
        assert_eq!(menu_action(99, 10), MenuAction::Nothing);
        assert_eq!(
            menu_action(CLOCK_FONT_BASE + 3, 10),
            MenuAction::Clock(CLOCK_FONT_BASE + 3)
        );
        assert_eq!(
            menu_action(MENU_CLOCK_END, 10),
            MenuAction::Widget(WIDGET_PIN_BASE)
        );
    }

    #[test]
    fn the_dock_menu_fits_the_app() {
        let items = |app: Option<DockAppItems>| {
            let m = Menu::new().unwrap();
            dock_items(
                &m,
                &DockMenu {
                    app,
                    autohide: true,
                    at: (0, 0),
                },
            );
            // SAFETY: reads of a live menu owned by `m`.
            unsafe {
                (0..GetMenuItemCount(Some(m.0)))
                    .map(|i| GetMenuItemID(m.0, i))
                    .filter(|id| *id != 0)
                    .collect::<Vec<u32>>()
            }
        };
        let app = |pinned, windows| {
            Some(DockAppItems {
                name: "A & B".into(),
                pinned,
                windows,
            })
        };
        let rest = [DOCK_AUTOHIDE, DOCK_SETTINGS];
        assert_eq!(items(None), rest);
        assert_eq!(
            items(app(true, 0)),
            [&[DOCK_OPEN, DOCK_PIN][..], &rest].concat()
        );
        assert_eq!(
            items(app(false, 3)),
            [&[DOCK_OPEN, DOCK_PIN, DOCK_CLOSE][..], &rest].concat()
        );
        assert_eq!(literal("A & B"), "A && B");
        assert_eq!(menu_action(DOCK_CLOSE, 10), MenuAction::Dock(DOCK_CLOSE));
        const { assert!(MENU_WIDGET_END <= DOCK_OPEN) };
    }

    #[test]
    fn menu_shows_the_model() {
        const NAMES: [&str; 3] = ["A", "B", "C"];
        let model = MenuModel {
            themes: &NAMES,
            theme: 1,
            notch: false,
            capture_excluded: true,
            conflicts: vec!["Ctrl+Alt+N (open / close)".to_owned()],
            clock: None,
            widgets: None,
            dock: None,
        };
        let menu = build(&model).expect("menu");
        // SAFETY: queries on a live menu owned by `menu`.
        unsafe {
            // Theme, Mode, capture, separator, one conflict, separator, Quit.
            assert_eq!(GetMenuItemCount(Some(menu.0)), 7);
            let themes = GetSubMenu(menu.0, 0);
            assert_eq!(GetMenuItemCount(Some(themes)), 3);
            assert_eq!(GetMenuItemID(themes, 1), MENU_THEME_BASE + 1);
            assert!(GetMenuState(themes, 1, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            assert!(GetMenuState(themes, 0, MF_BYPOSITION) & MF_CHECKED.0 == 0);
            let mode = GetSubMenu(menu.0, 1);
            assert!(
                GetMenuState(mode, 1, MF_BYPOSITION) & MF_CHECKED.0 != 0,
                "Floating checked"
            );
            assert!(
                GetMenuState(menu.0, 2, MF_BYPOSITION) & MF_CHECKED.0 != 0,
                "capture checked"
            );
            assert!(
                GetMenuState(menu.0, 4, MF_BYPOSITION) & MF_GRAYED.0 != 0,
                "conflict greyed"
            );
            assert_eq!(GetMenuItemID(menu.0, 6), MENU_QUIT);
        }
    }

    fn clock(exists: bool, flat: bool) -> ClockMenu {
        ClockMenu {
            exists,
            enabled: true,
            editing: false,
            shadow: true,
            on_top: false,
            align: 2,
            presets: &["P0", "P1"],
            colours: &["C0", "C1", "C2"],
            fonts: &["F0"],
            can_add: true,
            can_remove: false,
            flat,
            widget: None,
        }
    }

    #[test]
    fn clock_menu_nested_flat_and_empty() {
        let model = |c| MenuModel {
            themes: &[],
            theme: 0,
            notch: true,
            capture_excluded: false,
            conflicts: Vec::new(),
            clock: Some(c),
            widgets: None,
            dock: None,
        };
        let flat = build(&model(clock(true, true))).expect("menu");
        // SAFETY: queries on live menus owned by the locals.
        unsafe {
            // Show, Move, separator, Style, Colour, Font, Spacing, Size, Align, Shadow, Keep
            // above, separator, Add, Remove.
            assert_eq!(GetMenuItemCount(Some(flat.0)), 14);
            assert_eq!(GetMenuItemID(flat.0, 0), CLOCK_SHOW);
            assert!(GetMenuState(flat.0, 0, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            let colours = GetSubMenu(flat.0, 4);
            assert_eq!(GetMenuItemCount(Some(colours)), 3);
            assert_eq!(GetMenuItemID(colours, 2), CLOCK_COLOUR_BASE + 2);
            let align = GetSubMenu(flat.0, 8);
            assert!(GetMenuState(align, 2, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            assert!(
                GetMenuState(flat.0, 13, MF_BYPOSITION) & MF_GRAYED.0 != 0,
                "the only clock cannot be removed"
            );
            let nested = build(&model(clock(true, false))).expect("menu");
            // Desktop clock, separator, Quit.
            assert_eq!(GetMenuItemCount(Some(nested.0)), 3);
            assert_eq!(GetMenuItemCount(Some(GetSubMenu(nested.0, 0))), 14);
            let empty = build(&model(clock(false, true))).expect("menu");
            assert_eq!(GetMenuItemCount(Some(empty.0)), 1);
            assert_eq!(GetMenuItemID(empty.0, 0), CLOCK_ADD);
            // A right-clicked Focus timer: name, Move, separator, Start, End, separator,
            // Colour, Font, Spacing, Size, Align, Shadow, Backdrop, Keep above, separator, Unpin.
            let mut c = clock(true, true);
            c.widget = Some(WidgetItems {
                name: "Focus timer",
                backdrop: true,
                timer: true,
                toggle: "Start",
                world: None,
                photo: None,
                weather: None,
                stats: None,
            });
            let w = build(&model(c)).expect("menu");
            assert_eq!(GetMenuItemCount(Some(w.0)), 16);
            assert_eq!(GetMenuItemID(w.0, 3), WIDGET_TIMER_TOGGLE);
            assert_eq!(GetMenuItemID(w.0, 4), WIDGET_TIMER_END);
            assert!(GetMenuState(w.0, 12, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            assert_eq!(GetMenuItemID(w.0, 15), WIDGET_UNPIN);
            // A right-clicked World Time card with two rows: name, Move, separator, Remove x2,
            // Add time zone, separator, then the shared entries.
            let world = |rows: &[&str], add_only| {
                let mut c = clock(true, true);
                c.widget = Some(WidgetItems {
                    name: "World time",
                    backdrop: false,
                    timer: false,
                    toggle: "",
                    world: Some(WorldItems {
                        rows: rows.iter().map(|r| r.to_string()).collect(),
                        add_only,
                    }),
                    photo: None,
                    weather: None,
                    stats: None,
                });
                build(&model(c)).expect("menu")
            };
            let two = world(&["NYC", "HOME"], false);
            assert_eq!(GetMenuItemCount(Some(two.0)), 7 + 10);
            assert_eq!(GetMenuItemID(two.0, 4), WIDGET_ZONE_REMOVE_BASE + 1);
            let add = GetSubMenu(two.0, 5);
            // This PC's time, UTC, separator, four regions.
            assert_eq!(GetMenuItemCount(Some(add)), 7);
            assert_eq!(GetMenuItemID(add, 0), WIDGET_ZONE_ADD_BASE);
            let asia = GetSubMenu(add, 5);
            let delhi = zones::pick_of("DEL").expect("listed") as u32;
            let first_asian = zones::CITIES
                .iter()
                .position(|c| c.region == 2)
                .expect("asia");
            assert_eq!(
                GetMenuItemID(asia, delhi as i32 - 2 - first_asian as i32),
                WIDGET_ZONE_ADD_BASE + delhi
            );
            let full = world(&["A", "B", "C"], false);
            assert!(GetMenuState(full.0, 6, MF_BYPOSITION) & MF_GRAYED.0 != 0);
            // The card's pill: the list alone.
            assert_eq!(GetMenuItemCount(Some(world(&[], true).0)), 7);
            // A right-clicked Photo card: name, Move, separator, Next photo, Choose photo,
            // Choose folder, Change every (30 min checked), Date badge (checked), separator,
            // then the shared entries.
            let mut c = clock(true, true);
            c.widget = Some(WidgetItems {
                name: "Photo frame",
                backdrop: true,
                timer: false,
                toggle: "",
                world: None,
                photo: Some(PhotoItems {
                    badge: true,
                    every: 2,
                }),
                weather: None,
                stats: None,
            });
            let photo = build(&model(c)).expect("menu");
            assert_eq!(GetMenuItemCount(Some(photo.0)), 19);
            assert_eq!(GetMenuItemID(photo.0, 3), WIDGET_PHOTO_NEXT);
            assert_eq!(GetMenuItemID(photo.0, 4), WIDGET_PHOTO_CHOOSE);
            assert_eq!(GetMenuItemID(photo.0, 5), WIDGET_PHOTO_FOLDER);
            let every = GetSubMenu(photo.0, 6);
            assert_eq!(GetMenuItemCount(Some(every)), 4);
            assert_eq!(GetMenuItemID(every, 3), WIDGET_PHOTO_EVERY_BASE + 3);
            assert!(GetMenuState(every, 2, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            assert_eq!(GetMenuItemID(photo.0, 7), WIDGET_PHOTO_BADGE);
            assert!(GetMenuState(photo.0, 7, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            // A right-clicked Weather card in degrees F: name, Move, separator, Fahrenheit
            // (checked), separator, then the shared entries.
            let mut c = clock(true, true);
            c.widget = Some(WidgetItems {
                name: "Weather",
                backdrop: true,
                timer: false,
                toggle: "",
                world: None,
                photo: None,
                weather: Some(true),
                stats: None,
            });
            let weather = build(&model(c)).expect("menu");
            assert_eq!(GetMenuItemCount(Some(weather.0)), 15);
            assert_eq!(GetMenuItemID(weather.0, 3), WIDGET_WEATHER_UNIT);
            assert!(GetMenuState(weather.0, 3, MF_BYPOSITION) & MF_CHECKED.0 != 0);
            // A right-clicked System Stats card on GPU: name, Move, separator, View (CPU, GPU
            // checked, RAM, Network), separator, then the shared entries.
            let mut c = clock(true, true);
            c.widget = Some(WidgetItems {
                name: "System stats",
                backdrop: true,
                timer: false,
                toggle: "",
                world: None,
                photo: None,
                weather: None,
                stats: Some(StatsView::Gpu),
            });
            let stats = build(&model(c)).expect("menu");
            assert_eq!(GetMenuItemCount(Some(stats.0)), 15);
            let view = GetSubMenu(stats.0, 3);
            assert_eq!(GetMenuItemCount(Some(view)), 4);
            assert_eq!(GetMenuItemID(view, 3), WIDGET_STATS_VIEW_BASE + 3);
            assert!(GetMenuState(view, 1, MF_BYPOSITION) & MF_CHECKED.0 != 0);
        }
        assert_eq!(
            menu_action(WIDGET_ZONE_ADD_BASE + zones::PICKS as u32 - 1, 10),
            MenuAction::Widget(WIDGET_ZONE_ADD_BASE + zones::PICKS as u32 - 1)
        );
        assert_eq!(
            menu_action(WIDGET_STATS_VIEW_BASE + 3, 10),
            MenuAction::Widget(WIDGET_STATS_VIEW_BASE + 3)
        );
        assert_eq!(
            menu_action(WIDGET_PHOTO_EVERY_BASE + 3, 10),
            MenuAction::Widget(WIDGET_PHOTO_EVERY_BASE + 3)
        );
        assert_eq!(
            menu_action(WIDGET_PIN_BASE + 7, 10),
            MenuAction::Widget(307)
        );
        assert_eq!(
            menu_action(WIDGET_TIMER_END, 10),
            MenuAction::Widget(WIDGET_TIMER_END)
        );
        assert_eq!(menu_action(MENU_WIDGET_END, 10), MenuAction::Nothing);
    }
}
