//! Loaded into Explorer through Windows' XAML diagnostics. Hides only the taskbar's two background
//! rectangles while FrostShelf holds the named event; icons and clock are not touched.
//! Interface layouts follow xamlom.h and windows.ui.xaml.h.
#![allow(non_snake_case)]
use std::{cell::RefCell, collections::{HashMap, HashSet}, ffi::c_void, ptr::null_mut,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering::SeqCst}};

type Ptr = *mut c_void;
type Hr = i32;
const S_OK: Hr = 0;
const S_FALSE: Hr = 1;
const E_NOINTERFACE: Hr = 0x8000_4002u32 as i32;
const E_FAIL: Hr = 0x8000_4005u32 as i32;

#[repr(C)]
#[derive(PartialEq, Clone, Copy)]
pub struct Guid(u32, u16, u16, [u8; 8]);
const fn guid(v: u128) -> Guid { Guid((v >> 96) as u32, (v >> 80) as u16, (v >> 64) as u16, (v as u64).to_be_bytes()) }

/// Must match CLSID in src/taskbar.rs.
const CLSID: Guid = guid(0x7b1f3c52_9a0e_4d8b_a6c4_2e5d91f0b7a3);
const UNKNOWN: Guid = guid(0x00000000_0000_0000_c000_000000000046);
const AGILE: Guid = guid(0x94ea2b94_e9cc_49e0_c0ff_ee64ca8f5b90);
const CLASS_FACTORY: Guid = guid(0x00000001_0000_0000_c000_000000000046);
const OBJECT_WITH_SITE: Guid = guid(0xfc4801a3_2ba9_11cf_a229_00aa003d7352);
const TREE_SERVICE: Guid = guid(0xa593b11a_d17f_48bb_8f66_83910731c8a5);
const DIAGNOSTICS: Guid = guid(0x18c9e2b6_3f43_4116_9f2b_ff935d7770d2);
const CALLBACK: Guid = guid(0xaa7a8931_80e4_4fec_8f3b_553f87b4966e);
const CALLBACK2: Guid = guid(0xbad9eb88_ae77_4397_b948_5fa2db0a19ea);
const UI_ELEMENT: Guid = guid(0x676d0be9_b65c_41c6_ba40_58cf87f201c1);

#[link(name = "kernel32")]
extern "system" {
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Ptr;
    fn CloseHandle(h: Ptr) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn SetTimer(h: Ptr, id: usize, ms: u32, f: Option<unsafe extern "system" fn(Ptr, u32, usize, u32)>) -> usize;
}

/// The function at `slot` in a COM object's table.
unsafe fn method(object: Ptr, slot: usize) -> *const c_void { *(*(object as *const *const *const c_void)).add(slot) }
unsafe fn query(object: Ptr, iid: &Guid) -> Option<Ptr> {
    let f: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr = std::mem::transmute(method(object, 0));
    let mut out = null_mut();
    (f(object, iid, &mut out) >= 0 && !out.is_null()).then_some(out)
}
unsafe fn release(object: Ptr) {
    let f: unsafe extern "system" fn(Ptr) -> u32 = std::mem::transmute(method(object, 2));
    f(object);
}

static DIAG: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static STARTED: AtomicBool = AtomicBool::new(false);

struct Part { element: Ptr, original: f64 }
#[derive(Default)]
struct Ui { under: HashSet<u64>, parts: HashMap<u64, Part>, timer: bool }
// One per taskbar thread: XAML objects may only be touched from their own thread.
thread_local! { static UI: RefCell<Ui> = RefCell::default(); }

/// True while FrostShelf wants a clear taskbar. The event vanishes when FrostShelf ends, even by a crash.
unsafe fn wanted() -> bool {
    let name: Vec<u16> = "Local\\FrostShelfClearTaskbar\0".encode_utf16().collect();
    let h = OpenEventW(0x0010_0000 /* SYNCHRONIZE */, 0, name.as_ptr());
    if h.is_null() { return false; }
    CloseHandle(h);
    true
}

unsafe fn paint(part: &Part, clear: bool) {
    let get: unsafe extern "system" fn(Ptr, *mut f64) -> Hr = std::mem::transmute(method(part.element, 9));
    let put: unsafe extern "system" fn(Ptr, f64) -> Hr = std::mem::transmute(method(part.element, 10));
    let target = if clear { 0.0 } else { part.original };
    let mut now = 0.0;
    if get(part.element, &mut now) == S_OK && now != target { put(part.element, target); }
}

unsafe extern "system" fn tick(_: Ptr, _: u32, _: usize, _: u32) {
    let clear = wanted();
    // Taken as a copy: changing XAML can call back into the tree watcher.
    let parts: Vec<(Ptr, f64)> = UI.with_borrow(|u| u.parts.values().map(|p| (p.element, p.original)).collect());
    for (element, original) in parts { paint(&Part { element, original }, clear); }
}

#[repr(C)]
pub struct Relation { parent: u64, child: u64, index: u32 }
#[repr(C)]
pub struct Source { file: *const u16, line: u32, column: u32, position: u32, hash: *const u16 }
#[repr(C)]
pub struct Element { handle: u64, source: Source, kind: *const u16, name: *const u16, children: u32 }

unsafe fn text(p: *const u16) -> String {
    if p.is_null() { return String::new(); }
    let len = (0..).take_while(|&i| *p.add(i) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

unsafe fn find(handle: u64) -> Option<Part> {
    let diag = DIAG.load(SeqCst);
    if diag.is_null() { return None; }
    let from: unsafe extern "system" fn(Ptr, u64, *mut Ptr) -> Hr = std::mem::transmute(method(diag, 6));
    let mut object = null_mut();
    if from(diag, handle, &mut object) < 0 || object.is_null() { return None; }
    let element = query(object, &UI_ELEMENT);
    release(object);
    let element = element?;
    let get: unsafe extern "system" fn(Ptr, *mut f64) -> Hr = std::mem::transmute(method(element, 9));
    let mut original = 1.0;
    get(element, &mut original);
    // An earlier run may have left it hidden.
    Some(Part { element, original: if original == 0.0 { 1.0 } else { original } })
}

unsafe extern "system" fn changed(_: Ptr, relation: Relation, element: Element, mutation: u32) -> Hr {
    let handle = element.handle;
    if mutation != 0 {
        let gone = UI.with_borrow_mut(|u| { u.under.remove(&handle); u.parts.remove(&handle) });
        if let Some(p) = gone { release(p.element); }
        return S_OK;
    }
    // Parents are reported before their children.
    let under = text(element.kind) == "Taskbar.TaskbarBackground" || UI.with_borrow(|u| u.under.contains(&relation.parent));
    if !under { return S_OK; }
    UI.with_borrow_mut(|u| u.under.insert(handle));
    if !["BackgroundFill", "BackgroundStroke"].contains(&text(element.name).as_str()) { return S_OK; }
    let Some(part) = find(handle) else { return S_OK };
    paint(&part, wanted());
    let first = UI.with_borrow_mut(|u| {
        if let Some(old) = u.parts.insert(handle, part) { release(old.element); }
        !std::mem::replace(&mut u.timer, true)
    });
    if first { SetTimer(null_mut(), 0, 200, Some(tick)); }
    S_OK
}
unsafe extern "system" fn state_changed(_: Ptr, _: u64, _: u32, _: *const u16) -> Hr { S_OK }

// The three objects live as long as Explorer, so reference counting is not needed.
unsafe extern "system" fn add_ref(_: Ptr) -> u32 { 2 }
unsafe extern "system" fn drop_ref(_: Ptr) -> u32 { 1 }
unsafe fn answer(this: Ptr, iid: *const Guid, out: *mut Ptr, known: &[Guid]) -> Hr {
    if known.contains(&*iid) { *out = this; S_OK } else { *out = null_mut(); E_NOINTERFACE }
}

#[repr(C)]
struct CallbackTable {
    query: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr,
    add: unsafe extern "system" fn(Ptr) -> u32,
    drop: unsafe extern "system" fn(Ptr) -> u32,
    changed: unsafe extern "system" fn(Ptr, Relation, Element, u32) -> Hr,
    state: unsafe extern "system" fn(Ptr, u64, u32, *const u16) -> Hr,
}
unsafe extern "system" fn callback_query(this: Ptr, iid: *const Guid, out: *mut Ptr) -> Hr {
    answer(this, iid, out, &[UNKNOWN, AGILE, CALLBACK, CALLBACK2])
}
static CALLBACK_TABLE: CallbackTable = CallbackTable { query: callback_query, add: add_ref, drop: drop_ref, changed, state: state_changed };

#[repr(C)]
struct SiteTable {
    query: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr,
    add: unsafe extern "system" fn(Ptr) -> u32,
    drop: unsafe extern "system" fn(Ptr) -> u32,
    set: unsafe extern "system" fn(Ptr, Ptr) -> Hr,
    get: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr,
}
unsafe extern "system" fn site_query(this: Ptr, iid: *const Guid, out: *mut Ptr) -> Hr {
    answer(this, iid, out, &[UNKNOWN, OBJECT_WITH_SITE])
}
unsafe extern "system" fn set_site(_: Ptr, site: Ptr) -> Hr {
    if site.is_null() || STARTED.swap(true, SeqCst) { return S_OK; }
    let (Some(diag), Some(service)) = (query(site, &DIAGNOSTICS), query(site, &TREE_SERVICE)) else {
        STARTED.store(false, SeqCst);
        return E_FAIL;
    };
    DIAG.store(diag, SeqCst);
    let service = service as usize;
    // Subscribing from this thread would deadlock.
    std::thread::spawn(move || unsafe {
        let service = service as Ptr;
        let advise: unsafe extern "system" fn(Ptr, Ptr) -> Hr = std::mem::transmute(method(service, 3));
        if advise(service, &SITE_CALLBACK as *const Object as Ptr) < 0 { STARTED.store(false, SeqCst); }
    });
    S_OK
}
unsafe extern "system" fn get_site(_: Ptr, _: *const Guid, out: *mut Ptr) -> Hr { *out = null_mut(); E_FAIL }
static SITE_TABLE: SiteTable = SiteTable { query: site_query, add: add_ref, drop: drop_ref, set: set_site, get: get_site };

#[repr(C)]
struct FactoryTable {
    query: unsafe extern "system" fn(Ptr, *const Guid, *mut Ptr) -> Hr,
    add: unsafe extern "system" fn(Ptr) -> u32,
    drop: unsafe extern "system" fn(Ptr) -> u32,
    create: unsafe extern "system" fn(Ptr, Ptr, *const Guid, *mut Ptr) -> Hr,
    lock: unsafe extern "system" fn(Ptr, i32) -> Hr,
}
unsafe extern "system" fn factory_query(this: Ptr, iid: *const Guid, out: *mut Ptr) -> Hr {
    answer(this, iid, out, &[UNKNOWN, CLASS_FACTORY])
}
unsafe extern "system" fn create(_: Ptr, _: Ptr, iid: *const Guid, out: *mut Ptr) -> Hr {
    site_query(&SITE as *const Object as Ptr, iid, out)
}
unsafe extern "system" fn lock(_: Ptr, _: i32) -> Hr { S_OK }
static FACTORY_TABLE: FactoryTable = FactoryTable { query: factory_query, add: add_ref, drop: drop_ref, create, lock };

/// A COM object with no data: just the pointer to its table.
#[repr(transparent)]
struct Object(*const c_void);
unsafe impl Sync for Object {}
static SITE_CALLBACK: Object = Object(&CALLBACK_TABLE as *const CallbackTable as *const c_void);
static SITE: Object = Object(&SITE_TABLE as *const SiteTable as *const c_void);
static FACTORY: Object = Object(&FACTORY_TABLE as *const FactoryTable as *const c_void);

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(class: *const Guid, iid: *const Guid, out: *mut Ptr) -> Hr {
    if *class != CLSID { *out = null_mut(); return 0x8004_0111u32 as i32; }
    factory_query(&FACTORY as *const Object as Ptr, iid, out)
}

/// Explorer keeps the file loaded until it restarts.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> Hr { S_FALSE }
