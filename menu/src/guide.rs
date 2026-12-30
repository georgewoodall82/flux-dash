//! The trainer menu in the Guide: a Trainer button on the Home tab, and the
//! page it opens with a checkbox for each cheat.
//!
//! The Guide (`hud.xex`) makes each of its screens by calling XAM's
//! `XuiSceneCreate` through a stub of its own. That stub is pointed here, so
//! that when the Home tab is made and a trainer is loaded, it gets the button.
//! Aurora's plugin and omni360's get into the Guide this way. Where the stub is
//! not as expected the Guide is left alone.
//!
//! The page is a scene file of Flux's own (`trainer.xur`, written by
//! `tools/gen_guide_page.py`), laid out as the Guide's settings pages are and
//! named with its classes and looks. XAM loads it from memory. A page made
//! object by object instead is opened but never drawn.
//!
//! Xenia has no Guide, so all this is only ever run on a console: each step is
//! written to a file beside the dashboard as it happens.

use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use flux_menu::{PAGE_ROWS, Text};
use xbox360::module::{ModuleHandle, Ordinal, module_handle, resolve_export};
use xbox360::sys::xboxkrnl::{
    self, AccessMask, AnsiString, CreateDisposition, CreateOptions, FileAttributes, Handle, IoStatusBlock, ObjectAttributeFlags, ObjectAttributes, ShareAccess,
};

use crate::{Table, game, pause};

// XAM's exports, by ordinal.
const CREATE_OBJECT: u32 = 805;
const DESTROY_OBJECT: u32 = 806;
const ADD_CHILD: u32 = 808;
const CHILD_BY_ID: u32 = 810;
const SET_BOUNDS: u32 = 822;
const SET_USER_FOCUS: u32 = 824;
const GET_OUTER: u32 = 831;
const PROPERTY_ID: u32 = 840;
const REGISTER_CLASS: u32 = 842;
const SCENE_CREATE: u32 = 855;
const NAVIGATE_FORWARD: u32 = 858;
const SEND_MESSAGE: u32 = 863;
const UNREGISTER_CLASS: u32 = 866;
const SET_TIMER: u32 = 868;
const VALUE_NEW: u32 = 889;
const VALUE_DROP: u32 = 890;
const VALUE_STRING: u32 = 891;
const SET_PROPERTY: u32 = 892;
const ATTACH_VISUAL: u32 = 906;
const SET_POSITION: u32 = 945;
const GET_POSITION: u32 = 991;
const WANTED: [u32; 21] = [
    CREATE_OBJECT, DESTROY_OBJECT, ADD_CHILD, CHILD_BY_ID, SET_BOUNDS, SET_USER_FOCUS, GET_OUTER, PROPERTY_ID, REGISTER_CLASS, SCENE_CREATE, NAVIGATE_FORWARD,
    SEND_MESSAGE, UNREGISTER_CLASS, SET_TIMER, VALUE_NEW, VALUE_DROP, VALUE_STRING, SET_PROPERTY, ATTACH_VISUAL, SET_POSITION, GET_POSITION,
];

// XUI's messages, as XAM's and hud.xex's own classes take them.
const XM_DESTROY: u32 = 10;
const XM_INIT: u32 = 19;
const XM_KEYDOWN: u32 = 36;
const XM_TIMER: u32 = 39;
const XM_GET_CHECK: u32 = 2000;
const XM_SET_CHECK: u32 = 2001;
const XM_SET_SOURCE_TEXT: u32 = 2016;
const XM_PRESS: u32 = 2021;
/// The D-pad and the left stick, up and down.
const UP: [u32; 2] = [0x5810, 0x5820];
const DOWN: [u32; 2] = [0x5811, 0x5821];
/// A property value's type that is true or false.
const VALUE_BOOL: u32 = 1;
/// "Whoever has the highlight", for moving between screens.
const FOCUS_USER: u32 = 253;

/// The Home tab's buttons, but for the one that leaves the game.
const HOME: [&str; 10] = [
    "btnFriends", "btnParty", "btnMessages", "btnBeacons", "btnChatIM", "btnDiscInTray", "btnConnectToLive", "btnSignIn", "btnCreateNewGamertag", "btnRecoverGamertag",
];
/// The button of the Home tab that stays at the top, above Trainer.
const DASHBOARD_BUTTON: &str = "btnDashboard";
/// The Home tab's width and the height of its rows, as its scenes lay them out.
const WIDTH: f32 = 323.0;
const ROW: f32 = 28.0;

/// The addresses of `WANTED`, in its order.
static XAM: [AtomicU32; WANTED.len()] = [const { AtomicU32::new(0) }; WANTED.len()];
/// Where the Guide's stub is, and what it held; none if it is not patched.
static STUB: AtomicU32 = AtomicU32::new(0);
static WAS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
/// The Guide's outer screen, which a page is opened from.
static GUIDE_MAIN: AtomicU32 = AtomicU32::new(0);
/// The Trainer button, the page's checkboxes and its text, while they exist.
static OPENER: AtomicU32 = AtomicU32::new(0);
static ROWS: [AtomicU32; PAGE_ROWS] = [const { AtomicU32::new(0) }; PAGE_ROWS];
static ABOUT: AtomicU32 = AtomicU32::new(0);
/// The objects of this module's classes that are alive.
static ALIVE: AtomicUsize = AtomicUsize::new(0);
/// The cheat at the top of the page.
static FIRST: AtomicUsize = AtomicUsize::new(0);
static REGISTERED: AtomicBool = AtomicBool::new(false);

/// What the Guide's thread alone writes, and keeps for XAM to read.
struct Kept<T>(core::cell::UnsafeCell<T>);
// SAFETY: see each static's own use.
unsafe impl<T> Sync for Kept<T> {}
/// The classes' names, which differ each time the module is loaded so that a
/// registration left behind is never used again.
static CLASSES: Kept<[Text<32>; 2]> = Kept(core::cell::UnsafeCell::new([Text::new(), Text::new()]));
/// The digits after each name.
const DIGITS: usize = 9;
/// The class of the Trainer button, and of a checkbox.
const BUTTON: usize = 0;
const CHECKBOX: usize = 1;

// ---- The log ----------------------------------------------------------------

/// The path the dashboard gave for the log, and what has been written to it.
static PATH: Kept<[u8; 200]> = Kept(core::cell::UnsafeCell::new([0; 200]));
static PATH_LENGTH: AtomicUsize = AtomicUsize::new(0);
static OPEN: AtomicBool = AtomicBool::new(false);
static WRITTEN: AtomicU32 = AtomicU32::new(0);
static LINES: AtomicU32 = AtomicU32::new(0);
const MOST_LINES: u32 = 300;

struct Line {
    bytes: [u8; 160],
    length: usize,
}

impl core::fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for &byte in text.as_bytes() {
            if self.length < self.bytes.len() - 2 {
                if let Some(slot) = self.bytes.get_mut(self.length) {
                    *slot = byte;
                    self.length += 1;
                }
            }
        }
        Ok(())
    }
}

macro_rules! log {
    ($($part:tt)*) => {
        write_line(format_args!($($part)*))
    };
}

/// Opens the log for this module's writing, for as long as `use_file` runs:
/// held open, nothing else could read it.
fn with_log(disposition: CreateDisposition, use_file: impl FnOnce(Handle)) -> bool {
    // SAFETY: the path is written only while the log is not in use.
    let kept = unsafe { &*PATH.0.get() };
    let Some(name) = kept.get(..PATH_LENGTH.load(Ordering::Acquire)).filter(|path| !path.is_empty()).and_then(AnsiString::new) else { return false };
    let attributes = ObjectAttributes { root_directory: Handle::NULL, object_name: &name, attributes: ObjectAttributeFlags::CASE_INSENSITIVE };
    let mut handle = Handle::NULL;
    let mut status = IoStatusBlock::default();
    // SAFETY: every pointer is to a live local.
    let opened = unsafe {
        xboxkrnl::NtCreateFile(
            &mut handle,
            AccessMask::from_bits_retain(0x4012_0000),
            &attributes,
            &mut status,
            core::ptr::null(),
            FileAttributes::NORMAL,
            ShareAccess::READ,
            disposition,
            CreateOptions::from_bits_retain(0x2 | 0x20 | 0x40),
        )
    };
    if !opened.is_success() {
        return false;
    }
    use_file(handle);
    // SAFETY: opened above, and not used after.
    unsafe { xboxkrnl::NtClose(handle) };
    true
}

fn write_line(what: core::fmt::Arguments<'_>) {
    if !OPEN.load(Ordering::Acquire) || LINES.fetch_add(1, Ordering::Relaxed) >= MOST_LINES {
        return;
    }
    let mut line = Line { bytes: [0; 160], length: 0 };
    let _ = line.write_fmt(what);
    for &byte in b"\r\n" {
        if let Some(slot) = line.bytes.get_mut(line.length) {
            *slot = byte;
            line.length += 1;
        }
    }
    let at = u64::from(WRITTEN.fetch_add(line.length as u32, Ordering::AcqRel));
    with_log(CreateDisposition::Open, |handle| {
        let mut status = IoStatusBlock::default();
        // SAFETY: the file is open for synchronous writes, and the line and
        // place outlive the call.
        unsafe { xboxkrnl::NtWriteFile(handle, Handle::NULL, 0, 0, &mut status, line.bytes.as_ptr(), line.length as u32, &at) };
    });
}

/// Keeps the object path the log goes to, of `length` bytes at `path`.
pub(crate) fn log_path(path: *const u8, length: usize) {
    if OPEN.load(Ordering::Acquire) || path.is_null() || length == 0 || length > 200 {
        return;
    }
    // SAFETY: the dashboard gives a path of this length, and nothing reads it
    // while the log is not open.
    unsafe { core::ptr::copy_nonoverlapping(path, PATH.0.get().cast::<u8>(), length) };
    PATH_LENGTH.store(length, Ordering::Release);
}

/// Starts the log anew, if it has not been.
pub(crate) fn open_log() {
    if OPEN.load(Ordering::Acquire) {
        return;
    }
    if with_log(CreateDisposition::Supersede, |_| {}) {
        WRITTEN.store(0, Ordering::Release);
        LINES.store(0, Ordering::Release);
        OPEN.store(true, Ordering::Release);
    }
}

// ---- XAM's XUI --------------------------------------------------------------

fn xam(ordinal: u32) -> usize {
    WANTED.iter().position(|&wanted| wanted == ordinal).and_then(|at| XAM.get(at)).map_or(0, |held| held.load(Ordering::Acquire) as usize)
}

/// XAM's export `$ordinal` as a function of the given signature. It was found
/// before the Guide was hooked, so where this is called, in `unsafe`, the
/// address is that of the export and this is its signature.
macro_rules! call {
    ($ordinal:expr, ($($kind:ty),*) -> $result:ty) => {
        core::mem::transmute::<usize, unsafe extern "C" fn($($kind),*) -> $result>(xam($ordinal))
    };
}

fn wide(text: &str) -> Text<48> {
    Text::of(text)
}

/// The id of the row `number`.
fn row_id(number: usize) -> Text<48> {
    let mut id = Text::of("flux");
    id.number(number);
    id
}

fn child(scene: u32, id: &str) -> Option<u32> {
    child_of(scene, wide(id).units())
}

/// The same, with an id that already ends in a zero.
fn child_of(scene: u32, id: &[u16]) -> Option<u32> {
    let mut found = 0u32;
    // SAFETY: the name and the answer live through the call.
    let result = unsafe { call!(CHILD_BY_ID, (u32, *const u16, *mut u32) -> i32)(scene, id.as_ptr(), &mut found) };
    (result >= 0 && found != 0).then_some(found)
}

fn property(object: u32, name: &str) -> Option<u32> {
    let name = wide(name);
    let mut id = 0u32;
    // SAFETY: as above.
    let result = unsafe { call!(PROPERTY_ID, (u32, *const u16, *mut u32) -> i32)(object, name.units().as_ptr(), &mut id) };
    (result >= 0).then_some(id)
}

/// Sets a property that is text. `value` ends in a zero.
fn set_text(object: u32, name: &str, value: &[u16]) -> i32 {
    let Some(id) = property(object, name) else { return -1 };
    let mut held = [0u32; 10];
    // SAFETY: the value is larger than XUI's own, made, filled, read and
    // dropped here.
    unsafe {
        call!(VALUE_NEW, (*mut u32) -> ())(held.as_mut_ptr());
        call!(VALUE_STRING, (*mut u32, *const u16) -> i32)(held.as_mut_ptr(), value.as_ptr());
        let result = call!(SET_PROPERTY, (u32, u32, u32, *const u32) -> i32)(object, id, 0, held.as_ptr());
        call!(VALUE_DROP, (*mut u32) -> ())(held.as_mut_ptr());
        result
    }
}

fn hide(object: u32) -> i32 {
    let Some(id) = property(object, "Show") else { return -1 };
    let mut held = [0u32; 10];
    if let Some(kind) = held.first_mut() {
        *kind = VALUE_BOOL;
    }
    // SAFETY: a value that owns nothing.
    unsafe { call!(SET_PROPERTY, (u32, u32, u32, *const u32) -> i32)(object, id, 0, held.as_ptr()) }
}

#[repr(C)]
struct Message {
    size: u32,
    message: u32,
    handled: u32,
    data_size: u32,
    data: *mut u8,
}

fn send(object: u32, message: u32, data: *mut u8, data_size: usize) -> i32 {
    let mut block = Message { size: size_of::<Message>() as u32, message, handled: 0, data_size: data_size as u32, data };
    // SAFETY: the message and its data live through the call.
    unsafe { call!(SEND_MESSAGE, (u32, *mut Message) -> i32)(object, &mut block) }
}

/// The outermost object of a control, which its messages go to.
fn outer(object: u32) -> u32 {
    // SAFETY: the object is alive.
    unsafe { call!(GET_OUTER, (u32) -> u32)(object) }
}

/// Changes the text a control shows. `text` ends in a zero and is kept by the
/// caller while the control shows it.
fn label(control: u32, text: &[u16]) {
    // XUIMessageSetSourceText: the text is its fourth word.
    let mut data = [0u32; 12];
    if let Some(slot) = data.get_mut(3) {
        *slot = text.as_ptr() as usize as u32;
    }
    send(outer(control), XM_SET_SOURCE_TEXT, data.as_mut_ptr().cast(), 40);
}

fn checked(checkbox: u32) -> bool {
    let mut on = 0u32;
    send(outer(checkbox), XM_GET_CHECK, (&mut on as *mut u32).cast(), 4);
    on != 0
}

fn check(checkbox: u32, on: bool) {
    let mut value = u32::from(on);
    send(outer(checkbox), XM_SET_CHECK, (&mut value as *mut u32).cast(), 4);
}

fn focus(object: u32, user: u32) {
    // SAFETY: the object is alive.
    unsafe { call!(SET_USER_FOCUS, (u32, u32) -> i32)(object, user) };
}

/// Makes an object of the class `name`, which ends in a zero.
fn create(name: &[u16]) -> Option<u32> {
    let mut object = 0u32;
    // SAFETY: the name and the answer live through the call.
    let result = unsafe { call!(CREATE_OBJECT, (*const u16, *mut u32) -> i32)(name.as_ptr(), &mut object) };
    if result < 0 || object == 0 {
        log!("an object was not made: {result:#x}");
        return None;
    }
    Some(object)
}

/// Gives an object its size and place.
fn place(object: u32, x: f32, y: f32, width: f32, height: f32) {
    let position = [x, y, 0.0f32];
    // SAFETY: a live object, and a position of three numbers.
    unsafe {
        call!(SET_BOUNDS, (u32, f32, f32) -> i32)(object, width, height);
        call!(SET_POSITION, (u32, *const f32) -> i32)(object, position.as_ptr());
    }
}

/// How far down its screen an object is.
fn height_of(object: u32) -> (f32, f32) {
    let mut position = [0.0f32; 3];
    // SAFETY: XAM writes three numbers.
    unsafe { call!(GET_POSITION, (u32, *mut f32) -> i32)(object, position.as_mut_ptr()) };
    let [x, y, _] = position;
    (x, y)
}

/// Puts an object, its properties set, on `parent`, and has it take its look.
fn add_to(parent: u32, object: u32) -> bool {
    // SAFETY: both are alive.
    let added = unsafe { call!(ADD_CHILD, (u32, u32) -> i32)(parent, object) };
    let init = send(object, XM_INIT, core::ptr::null_mut(), 0);
    // SAFETY: as above.
    let attached = unsafe { call!(ATTACH_VISUAL, (u32) -> i32)(object) };
    if added < 0 || init < 0 || attached < 0 {
        log!("{object:#x}: added {added:#x} init {init:#x} attached {attached:#x}");
    }
    added >= 0
}

/// The name of one of this module's classes. Only the Guide's thread asks.
fn class_name(which: usize) -> &'static [u16] {
    // SAFETY: the names are written only before either class is registered.
    let names = unsafe { &*CLASSES.0.get() };
    names.get(which).map_or(&[0], Text::units)
}

// ---- The page ----------------------------------------------------------------

/// The words on the page, which the Guide's thread alone writes, and which
/// XAM reads while they are shown.
static LABELS: Kept<[Text<64>; PAGE_ROWS]> = Kept(core::cell::UnsafeCell::new([const { Text::new() }; PAGE_ROWS]));
static SAYS: Kept<Text<256>> = Kept(core::cell::UnsafeCell::new(Text::new()));

/// Shows the cheats as the trainer has them now.
fn refresh(table: &mut Table) {
    if table.read().is_none() {
        return;
    }
    let cheats = table.cheats();
    let first = FIRST.load(Ordering::Acquire).min(cheats.len() - flux_menu::rows(cheats.len()));
    FIRST.store(first, Ordering::Release);
    for (row, held) in ROWS.iter().enumerate() {
        let checkbox = held.load(Ordering::Acquire);
        let Some(cheat) = cheats.get(first + row).filter(|_| checkbox != 0) else { continue };
        let mut name: Text<64> = Text::new();
        cheat.name().iter().for_each(|&unit| name.unit(unit));
        // SAFETY: only the Guide's thread is here.
        let Some(shown) = (unsafe { &mut *LABELS.0.get() }).get_mut(row) else { continue };
        if shown.units() != name.units() {
            *shown = name;
            label(checkbox, shown.units());
        }
        if checked(checkbox) != cheat.on {
            check(checkbox, cheat.on);
        }
    }
    let about = ABOUT.load(Ordering::Acquire);
    let says = flux_menu::about(cheats, first);
    // SAFETY: only the Guide's thread is here.
    let shown = unsafe { &mut *SAYS.0.get() };
    if about != 0 && shown.units() != says.units() {
        *shown = says;
        set_text(about, "Text", shown.units());
    }
}

/// The page, and the digits that make its checkbox class this load's own.
static PAGE_FILE: Kept<[u8; include_bytes!("trainer.xur").len()]> = Kept(core::cell::UnsafeCell::new(*include_bytes!("trainer.xur")));
const PLACEHOLDER: &[u8] = b"FluxCheck000000000";

/// Writes `number` into the page's name for the checkbox class.
fn name_in_page(number: u32) {
    // SAFETY: only the Guide's thread is here, before the page is ever loaded.
    let file = unsafe { &mut *PAGE_FILE.0.get() };
    let Some(at) = file.windows(PLACEHOLDER.len()).position(|bytes| bytes == PLACEHOLDER) else {
        log!("the page does not name its checkbox");
        return;
    };
    let mut left = number;
    for slot in file.iter_mut().skip(at + PLACEHOLDER.len() - DIGITS).take(DIGITS).rev() {
        *slot = b'0' + (left % 10) as u8;
        left /= 10;
    }
}

/// Where XUI is to read the page from: `memory://address,size`, in hex.
fn page_locator() -> Text<48> {
    let file = PAGE_FILE.0.get();
    let mut locator = Text::of("memory://");
    hex(&mut locator, file as usize as u32);
    locator.push(",");
    // SAFETY: only the length is read.
    hex(&mut locator, unsafe { (&*file).len() } as u32);
    locator
}

fn hex(text: &mut Text<48>, value: u32) {
    if value >= 16 {
        hex(text, value / 16);
    }
    text.unit(u16::from(b"0123456789ABCDEF".get((value % 16) as usize).copied().unwrap_or(b'0')));
}

/// Loads the trainer's page and moves the Guide to it.
fn open_page() {
    let mut table = Table::EMPTY;
    let from = GUIDE_MAIN.load(Ordering::Acquire);
    if from == 0 || table.read().is_none() || table.count == 0 {
        log!("no page: guide {from:#x}, {} cheats", table.count);
        return;
    }
    let rows = flux_menu::rows(table.count);
    FIRST.store(0, Ordering::Release);
    ROWS.iter().for_each(|row| row.store(0, Ordering::Release));
    ABOUT.store(0, Ordering::Release);
    // SAFETY: only the Guide's thread is here.
    unsafe { *SAYS.0.get() = Text::new() };
    // SAFETY: only the Guide's thread is here.
    unsafe { &mut *LABELS.0.get() }.iter_mut().for_each(|label| *label = Text::new());
    let base = [0u16; 1];
    let locator = page_locator();
    let mut page = 0u32;
    // SAFETY: both paths end in a zero, and the page's bytes stay.
    let result = unsafe { call!(SCENE_CREATE, (*const u16, *const u16, u32, *mut u32) -> i32)(base.as_ptr(), locator.units().as_ptr(), 0, &mut page) };
    log!("page: {result:#x} {page:#x}, {} cheats, {rows} rows", table.count);
    if result < 0 || page == 0 {
        return;
    }
    ABOUT.store(child(page, "fluxAbout").unwrap_or(0), Ordering::Release);
    for row in 0..PAGE_ROWS {
        let id = row_id(row);
        let Some(checkbox) = child_of(page, id.units()) else {
            log!("row {row} is not on the page");
            continue;
        };
        let Some(slot) = ROWS.get(row).filter(|_| row < rows) else {
            hide(checkbox);
            continue;
        };
        slot.store(checkbox, Ordering::Release);
        set_text(checkbox, "NavUp", row_id(row.checked_sub(1).unwrap_or(rows - 1)).units());
        set_text(checkbox, "NavDown", row_id(if row + 1 < rows { row + 1 } else { 0 }).units());
    }
    refresh(&mut table);
    // SAFETY: the Guide's screen that is up, and the page just loaded.
    let moved = unsafe { call!(NAVIGATE_FORWARD, (u32, u32, u32, u32) -> i32)(from, 0, page, FOCUS_USER) };
    log!("moved to it: {moved:#x}");
    if moved < 0 {
        // SAFETY: nothing holds the page.
        unsafe { call!(DESTROY_OBJECT, (u32) -> i32)(page) };
        return;
    }
    if let Some(first) = ROWS.first().map(|row| row.load(Ordering::Acquire)).filter(|&row| row != 0) {
        // SAFETY: a live checkbox.
        unsafe { call!(SET_TIMER, (u32, u32, u32) -> i32)(first, 0x464C, 100) };
    }
}

// ---- The Home tab ------------------------------------------------------------

/// Gives the Home tab `scene` its Trainer button, under the one that leaves the
/// game, moving the rest down to make room.
fn add(scene: u32) {
    let mut table = Table::EMPTY;
    if !game() || table.read().is_none() || table.count == 0 {
        log!("home tab: no trainer with cheats, or no game");
        return;
    }
    if child(scene, "fluxOpen").is_some() || !register() {
        return;
    }
    let Some(dashboard) = child(scene, DASHBOARD_BUTTON) else {
        log!("home tab: no {DASHBOARD_BUTTON}");
        return;
    };
    let (x, top) = height_of(dashboard);
    // Signed in to LIVE the tab is full: the beacons' button makes way.
    let beacons = child(scene, "btnBeacons");
    let full = beacons.map_or(f32::MAX, |button| height_of(button).1);
    if let Some(button) = beacons {
        hide(button);
        if let (Some(above), Some(below)) = (child(scene, "btnMessages"), child(scene, "btnChatIM")) {
            set_text(above, "NavDown", wide("btnChatIM").units());
            set_text(below, "NavUp", wide("btnMessages").units());
        }
    }
    // The one that was second is next below Trainer.
    let mut next: Option<(&str, u32, f32)> = None;
    for id in HOME.into_iter().filter(|&id| id != "btnBeacons") {
        let Some(button) = child(scene, id) else { continue };
        let (left, y) = height_of(button);
        if y <= top + 1.0 {
            continue;
        }
        if next.is_none_or(|(_, _, highest)| y < highest) {
            next = Some((id, button, y));
        }
        if y < full {
            let position = [left, y + ROW, 0.0f32];
            // SAFETY: a button of the tab's, and a position of three numbers.
            unsafe { call!(SET_POSITION, (u32, *const f32) -> i32)(button, position.as_ptr()) };
        }
    }
    let Some(button) = create(class_name(BUTTON)) else { return };
    OPENER.store(button, Ordering::Release);
    set_text(button, "Id", wide("fluxOpen").units());
    set_text(button, "Visual", wide("XuiButtonGuide").units());
    place(button, x, top + ROW, WIDTH, ROW);
    add_to(scene, button);
    let words: &[u16] = const { &[b'T' as u16, b'r' as u16, b'a' as u16, b'i' as u16, b'n' as u16, b'e' as u16, b'r' as u16, 0] };
    label(button, words);
    set_text(button, "NavUp", wide(DASHBOARD_BUTTON).units());
    set_text(button, "NavDown", wide(next.map_or(DASHBOARD_BUTTON, |(id, _, _)| id)).units());
    set_text(dashboard, "NavDown", wide("fluxOpen").units());
    if let Some((_, below, _)) = next {
        set_text(below, "NavUp", wide("fluxOpen").units());
    }
    log!("home tab: Trainer at {x} {}, above {:?}", top + ROW, next.map(|(id, _, _)| id));
}

// ---- What XUI calls ----------------------------------------------------------

extern "C" fn proc_message(object: u32, message: *mut Message, instance: u32) -> u32 {
    // SAFETY: XUI hands its message over for this call.
    let Some(message) = (unsafe { message.as_mut() }) else { return 0 };
    let is = |held: &AtomicU32| {
        let held = held.load(Ordering::Acquire);
        held != 0 && (held == object || held == instance)
    };
    let row = ROWS.iter().position(is);
    match message.message {
        XM_PRESS if is(&OPENER) => {
            message.handled = 1;
            open_page();
        }
        XM_PRESS => {
            let Some(row) = row else { return 0 };
            // The box follows what the trainer says, not the press.
            message.handled = 1;
            let mut table = Table::EMPTY;
            if table.read().is_none() {
                return 0;
            }
            let at = FIRST.load(Ordering::Acquire) + row;
            if at < table.count {
                log!("switch {at} of {}", table.count);
                table.ask(at);
            }
        }
        XM_KEYDOWN => {
            let Some(row) = row else { return 0 };
            if message.data.is_null() || message.data_size < 13 {
                return 0;
            }
            // SAFETY: XUIMessageInput: the key's code is its first word, and
            // whose it is the byte at 12.
            let (key, user) = unsafe { (message.data.cast::<u32>().read_unaligned(), message.data.add(12).read()) };
            let down = DOWN.contains(&key);
            if !down && !UP.contains(&key) {
                return 0;
            }
            let mut table = Table::EMPTY;
            if table.read().is_none() {
                return 0;
            }
            let Some((first, to)) = flux_menu::scrolled(table.count, FIRST.load(Ordering::Acquire), row, down) else { return 0 };
            message.handled = 1;
            FIRST.store(first, Ordering::Release);
            refresh(&mut table);
            let target = ROWS.get(to).map_or(0, |row| row.load(Ordering::Acquire));
            if to != row && target != 0 {
                focus(target, u32::from(user));
            }
        }
        // The flag follows the press a moment later.
        XM_TIMER if row == Some(0) => {
            message.handled = 1;
            refresh(&mut Table::EMPTY);
        }
        XM_DESTROY => {
            if is(&OPENER) {
                OPENER.store(0, Ordering::Release);
            }
            if let Some(row) = row {
                if let Some(held) = ROWS.get(row) {
                    held.store(0, Ordering::Release);
                }
                // The page's text goes with its rows.
                ABOUT.store(0, Ordering::Release);
            }
        }
        _ => {}
    }
    0
}
xbox360::sys::bridged!(on_message, proc_message);

extern "C" fn proc_create(object: u32, instance: *mut u32) -> u32 {
    ALIVE.fetch_add(1, Ordering::AcqRel);
    // SAFETY: XUI's place for what the class keeps of this object.
    if let Some(instance) = unsafe { instance.as_mut() } {
        *instance = object;
    }
    0
}
xbox360::sys::bridged!(on_create, proc_create);

extern "C" fn proc_destroy(_instance: u32) -> u32 {
    let _ = ALIVE.try_update(Ordering::AcqRel, Ordering::Acquire, |alive| alive.checked_sub(1));
    0
}
xbox360::sys::bridged!(on_destroy, proc_destroy);

#[repr(C)]
struct Class {
    size: u32,
    name: *const u16,
    base: *const u16,
    details: u32,
    message: unsafe extern "C" fn(),
    create: unsafe extern "C" fn(),
    destroy: unsafe extern "C" fn(),
    properties: u32,
    property_count: u32,
    extension: u32,
}

/// Registers the two classes, on the Guide's thread.
fn register() -> bool {
    if REGISTERED.load(Ordering::Acquire) {
        return true;
    }
    let mut time = 0u64;
    // SAFETY: the kernel writes this word.
    unsafe { xboxkrnl::KeQuerySystemTime(&mut time) };
    // SAFETY: only the Guide's thread is here, and nothing is registered under
    // these yet.
    let names = unsafe { &mut *CLASSES.0.get() };
    let number = (time / 10_000 % 1_000_000_000) as u32;
    name_in_page(number);
    for (name, (word, base)) in names.iter_mut().zip([("FluxOpen", "XuiButton"), ("FluxCheck", "XuiCheckbox")]) {
        *name = Text::of(word);
        for place in (0..DIGITS as u32).rev() {
            name.number((number / 10u32.pow(place) % 10) as usize);
        }
        let base = wide(base);
        let class = Class {
            size: size_of::<Class>() as u32,
            name: name.units().as_ptr(),
            base: base.units().as_ptr(),
            details: 0,
            message: on_message,
            create: on_create,
            destroy: on_destroy,
            properties: 0,
            property_count: 0,
            extension: 0,
        };
        let mut made = 0u32;
        // SAFETY: the record and its strings live through the call, and the
        // functions while the module is loaded.
        let result = unsafe { call!(REGISTER_CLASS, (*const Class, *mut u32) -> i32)(&class, &mut made) };
        log!("class {word} registered: {result:#x}");
        if result < 0 {
            return false;
        }
    }
    REGISTERED.store(true, Ordering::Release);
    true
}

extern "C" fn scene_create(base: *const u16, path: *const u16, data: u32, scene: *mut u32) -> u32 {
    // SAFETY: the Guide's own call, passed on as it was.
    let result = unsafe { call!(SCENE_CREATE, (*const u16, *const u16, u32, *mut u32) -> i32)(base, path, data, scene) };
    let mut name = [0u8; 40];
    for (at, slot) in name.iter_mut().enumerate() {
        // SAFETY: a path of XUI's ends in a zero, and reading stops there.
        let unit = if path.is_null() { 0 } else { unsafe { *path.add(at) } };
        if unit == 0 {
            break;
        }
        *slot = if unit < 0x80 { unit as u8 } else { b'?' };
    }
    let name = core::str::from_utf8(&name).unwrap_or("?").trim_end_matches('\0');
    // SAFETY: XAM has just written the scene's handle there.
    let made = if result >= 0 && !scene.is_null() { unsafe { *scene } } else { 0 };
    log!("scene {name}: {result:#x} {made:#x}");
    if made != 0 && name.starts_with("GuideMain") {
        GUIDE_MAIN.store(made, Ordering::Release);
    }
    if made != 0 && name.starts_with("HomeTab") {
        add(made);
    }
    result as u32
}
xbox360::sys::bridged!(on_scene_create, scene_create);

// ---- Getting in and out ------------------------------------------------------

/// Whether the four words at `code` are a stub that jumps to `target`: `lis
/// r11`, `addi` or `ori`, `mtctr r11`, `bctr`.
fn jumps_to(code: &[u32], target: u32) -> bool {
    let [first, second, 0x7D69_03A6, 0x4E80_0420] = *code else { return false };
    let low = target & 0xFFFF;
    let adjusted = target.wrapping_add(0x8000) >> 16;
    first == 0x3D60_0000 | adjusted && second == 0x396B_0000 | low || first == 0x3D60_0000 | (target >> 16) && second == 0x616B_0000 | low
}

/// The loaded image of a module.
fn image(module: ModuleHandle<'_>) -> (u32, u32) {
    let entry = module.raw() as usize as *const u32;
    // SAFETY: a module handle is the address of its loader entry, whose image
    // base is at 0x18 and size at 0x20.
    unsafe { (entry.byte_add(0x18).read_volatile(), entry.byte_add(0x20).read_volatile()) }
}

/// Writes the two words of the stub and has the processor see them.
fn patch(stub: u32, first: u32, second: u32) {
    // Written straight over, as omni360's plugin does on real consoles: said in
    // the log first, in case one protects the Guide's code.
    log!("writing the stub, protection {:#x}", xboxkrnl::MmQueryAddressProtect(stub).bits());
    // SAFETY: the stub was found by what it holds, the Guide is not making a
    // screen while the dashboard or a game starting is up, and either half
    // written alone is never run: the second is written first.
    unsafe {
        core::ptr::write_volatile((stub + 4) as usize as *mut u32, second);
        core::ptr::write_volatile(stub as usize as *mut u32, first);
        xboxkrnl::KeSweepIcacheRange(stub as usize as *mut u8, 16);
    }
    let at = stub as usize as *const u32;
    // SAFETY: the stub just written.
    let held = unsafe { [at.read_volatile(), at.add(1).read_volatile()] };
    log!("stub now holds {:#x} {:#x}", held[0], held[1]);
}

/// Points the Guide's stub here, if it is as expected.
pub(crate) fn install() {
    if STUB.load(Ordering::Acquire) != 0 {
        return;
    }
    // SAFETY: the handles are not kept.
    if unsafe { module_handle(c"Nova.xex") }.is_ok() {
        log!("Aurora's Nova.xex is loaded: leaving the Guide to it");
        return;
    }
    // SAFETY: as above.
    let (Ok(xam_module), Ok(hud)) = (unsafe { module_handle(c"xam.xex") }, unsafe { module_handle(c"hud.xex") }) else {
        log!("xam.xex or hud.xex is not loaded");
        return;
    };
    for (ordinal, held) in WANTED.iter().zip(&XAM) {
        let found = Ordinal::new(*ordinal as u16).and_then(|ordinal| resolve_export(xam_module, ordinal).ok());
        let Some(found) = found else {
            log!("XAM has no export {ordinal}");
            return;
        };
        held.store(found.raw(), Ordering::Release);
    }
    let (start, size) = image(hud);
    let target = xam(SCENE_CREATE) as u32;
    log!("hud at {start:#x}, {size:#x} bytes, XuiSceneCreate at {target:#x}");
    if start == 0 || size < 16 || size > 0x100_0000 {
        return;
    }
    let (mut found, mut matches) = (0, 0);
    for at in (start..start + size - 12).step_by(4) {
        if !xboxkrnl::MmIsAddressValid(at).get() || !xboxkrnl::MmIsAddressValid(at + 12).get() {
            continue;
        }
        // SAFETY: both ends of the four words are mapped.
        let code = unsafe { core::slice::from_raw_parts(at as usize as *const u32, 4) };
        if jumps_to(code, target) {
            (found, matches) = (at, matches + 1);
        }
    }
    log!("{matches} stubs jump to it");
    if matches != 1 {
        return;
    }
    let at = found as usize as *const u32;
    // SAFETY: the stub just read.
    let was = unsafe { [at.read_volatile(), at.add(1).read_volatile()] };
    log!("stub at {found:#x} held {:#x} {:#x}", was[0], was[1]);
    WAS.iter().zip(was).for_each(|(held, word)| held.store(word, Ordering::Release));
    let here = on_scene_create as *const () as usize as u32;
    // lis r11 and ori, which take the address's halves as they are.
    patch(found, 0x3D60_0000 | (here >> 16), 0x616B_0000 | (here & 0xFFFF));
    STUB.store(found, Ordering::Release);
    log!("hooked: open the Guide");
}

/// Puts the Guide back as it was, so that the module can be unloaded. `false`
/// while a list of its own is still up.
pub(crate) fn remove() -> bool {
    let stub = STUB.swap(0, Ordering::AcqRel);
    if stub != 0 {
        let [first, second] = [0, 1].map(|n| WAS.get(n).map_or(0, |word| word.load(Ordering::Acquire)));
        patch(stub, first, second);
        log!("unhooked");
        // A screen being made just now is let finish.
        pause(2000);
    }
    if ALIVE.load(Ordering::Acquire) != 0 {
        return false;
    }
    if REGISTERED.swap(false, Ordering::AcqRel) {
        for which in [BUTTON, CHECKBOX] {
            // SAFETY: none of the class's objects is left, and the name is the
            // one registered.
            let result = unsafe { call!(UNREGISTER_CLASS, (*const u16) -> i32)(class_name(which).as_ptr()) };
            log!("class unregistered: {result:#x}");
        }
    }
    OPEN.store(false, Ordering::Release);
    true
}
