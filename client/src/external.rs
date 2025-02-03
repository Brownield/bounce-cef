//use std::cell::Ref;
use std::collections::HashMap;
//use std::convert::TryFrom;
//use std::env;
use std::ffi::CStr;
//use std::fmt::format;
use std::os::raw::{c_char, c_int};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use parking_lot::Mutex;

use cef::types::list::List;
use cef_sys::cef_list_value_t;

use crossbeam_channel::Sender;

use crate::app;
//use crate::app::Event;
use crate::browser::manager::Manager;

use libloading::{Library, Symbol};
//use messages::packets::EventValue;

static mut PLUGINS: Option<ExternalManager> = None;

pub type BrowserReadyCallback = extern "C" fn(u32);
pub type EventCallback = extern "C" fn(*const c_char, *mut cef_list_value_t) -> c_int;
//pub type CallbackList = Arc<Mutex<HashMap<String, char>>>;
pub type CallbackList = Arc<Mutex<HashMap<String, EventCallback>>>;

pub const EXTERNAL_CONTINUE: c_int = 0;
pub const EXTERNAL_BREAK: c_int = 1;

pub struct ExternalManager {
    manager: Arc<Mutex<Manager>>,
    event_tx: Sender<app::Event>,
    callbacks: CallbackList,
    plugins: Vec<ExtPlugin>,
    window_active: AtomicBool,
}

struct ExtPlugin {
    library: Library,
    initialize: Option<Symbol<'static, extern "C" fn(*mut InternalApi)>>,
    mainloop: Option<Symbol<'static, extern "C" fn()>>,
    dxreset: Option<Symbol<'static, extern "C" fn()>>,
    connect: Option<Symbol<'static, extern "C" fn()>>,
    disconnect: Option<Symbol<'static, extern "C" fn()>>,
    quit: Option<Symbol<'static, extern "C" fn()>>,
    browser_created: Option<Symbol<'static, extern "C" fn(u32, i32)>>,
}

// TODO: cef_emit_server_event, cef_emit_client_event
#[repr(C)]
struct InternalApi {
    cef_create_browser: unsafe extern "C" fn(id: u32, url: *const c_char, hidden: bool, focused: bool),
    cef_destroy_browser: unsafe extern "C" fn(id: u32),
    cef_hide_browser: unsafe extern "C" fn(id: u32, hide: bool),
    cef_focus_browser: unsafe extern "C" fn(id: u32, focus: bool),
    cef_create_list: unsafe extern "C" fn() -> *mut cef_list_value_t,
    cef_emit_event: unsafe extern "C" fn(event: *const c_char, args: *const c_char),
    //cef_subscribe: unsafe extern "C" fn(event: *const c_char),
    cef_input_available: unsafe extern "C" fn(browser: u32) -> bool,
    cef_ready: unsafe extern "C" fn() -> bool,
    cef_try_focus_browser: unsafe extern "C" fn(browser: u32) -> bool,
    cef_browser_exists: unsafe extern "C" fn(browser: u32) -> bool,
    cef_browser_ready: unsafe extern "C" fn(browser: u32) -> bool,
    //cef_on_browser_ready: unsafe extern "C" fn(browser: u32, callback: BrowserReadyCallback),
    cef_gta_window_active: unsafe extern "C" fn() -> bool,

    cef_create_ext_browser: unsafe extern "C" fn(id: u32, texture: *const c_char, url: *const c_char, scale: i32) -> bool,
    cef_append_to_object: unsafe extern "C" fn(id: u32, objectid: i32) -> bool,
    cef_remove_from_object: unsafe extern "C" fn(id: u32, objectid: i32) -> bool,
    cef_toggle_dev_tools: unsafe extern "C" fn(id: u32, enabled: bool) -> bool,
    cef_set_audio_settings: unsafe extern "C" fn(id: u32, max_distance: f32, reference_distance: f32) -> bool,
    cef_always_listen_keys: unsafe extern "C" fn(id: u32, listen: bool) -> bool,
    cef_load_url: unsafe extern "C" fn(id: u32, url: *const c_char) -> bool,
}

fn make_api_struct() -> InternalApi {
    InternalApi {
        cef_create_browser,
        cef_destroy_browser,
        cef_hide_browser,
        cef_focus_browser,
        cef_create_list,
        cef_emit_event,
        //cef_subscribe,
        cef_input_available,
        cef_ready,
        cef_try_focus_browser,
        cef_browser_exists,
        cef_browser_ready,
        //cef_on_browser_ready,
        cef_gta_window_active,

        cef_create_ext_browser,
        cef_append_to_object,
        cef_remove_from_object,
        cef_toggle_dev_tools,
        cef_set_audio_settings,
        cef_always_listen_keys,
        cef_load_url,
    }
}

impl ExternalManager {
    pub fn get<'a>() -> Option<&'a mut ExternalManager> {
        unsafe { PLUGINS.as_mut() }
    }
}

pub fn initialize(event_tx: Sender<app::Event>, manager: Arc<Mutex<Manager>>) -> CallbackList {
    let callbacks = Arc::new(Mutex::new(HashMap::new()));

    let external = ExternalManager {
        manager,
        event_tx,
        callbacks: callbacks.clone(),
        plugins: Vec::new(),
        window_active: AtomicBool::new(true),
    };

    let external = unsafe {
        PLUGINS = Some(external);
        PLUGINS.as_mut().unwrap()
    };

    let plugins_path = crate::utils::cef_dir().join("plugins");

    if let Ok(rd) = std::fs::read_dir(plugins_path) {
        for dir in rd.filter_map(|dir| dir.ok()) {
            if let Some(ext) = dir.path().extension() {
                if ext.to_string_lossy() == "dll" {
                    unsafe {
                        match Library::new(dir.path().as_os_str()) {
                            Ok(mut lib) => {
                                let library: &'static mut Library =
                                    &mut *(&mut lib as *mut Library);

                                let mainloop =
                                    library.get::<extern "C" fn()>(b"cef_samp_mainloop").ok();

                                let dxreset = library.get::<extern "C" fn()>(b"cef_dxreset").ok();
                                let initialize = library
                                    .get::<extern "C" fn(*mut InternalApi)>(b"cef_initialize")
                                    .ok();

                                let connect = library.get::<extern "C" fn()>(b"cef_connect").ok();
                                let disconnect =
                                    library.get::<extern "C" fn()>(b"cef_disconnect").ok();
                                let quit = library.get::<extern "C" fn()>(b"cef_quit").ok();
                                let browser_created = library
                                    .get::<extern "C" fn(u32, i32)>(b"cef_browser_created")
                                    .ok();

                                let plugin = ExtPlugin {
                                    library: lib,
                                    initialize,
                                    mainloop,
                                    dxreset,
                                    connect,
                                    disconnect,
                                    quit,
                                    browser_created,
                                };

                                external.plugins.push(plugin);

                                log::trace!("loaded plugin: {:?}", dir.path());
                            }

                            Err(e) => log::trace!("error loading library {:?}", e),
                        }
                    }
                }
            }
        }
    }

    callbacks
}

pub fn call_mainloop() {
    if let Some(ext) = ExternalManager::get() {
        for plugin in &ext.plugins {
            if let Some(func) = plugin.mainloop.as_ref() {
                func();
            }
        }
    }
}

pub fn call_dxreset() {
    if let Some(ext) = ExternalManager::get() {
        for plugin in &ext.plugins {
            if let Some(func) = plugin.dxreset.as_ref() {
                func();
            }
        }
    }
}

pub fn call_initialize() {
    if let Some(ext) = ExternalManager::get() {
        let mut api = make_api_struct();

        for plugin in &ext.plugins {
            if let Some(func) = plugin.initialize.as_ref() {
                func(&mut api);
            }
        }
    }
}

pub fn call_connect() {
    if let Some(ext) = ExternalManager::get() {
        for plugin in &ext.plugins {
            if let Some(func) = plugin.connect.as_ref() {
                func();
            }
        }
    }
}

pub fn call_disconnect() {
    if let Some(ext) = ExternalManager::get() {
        for plugin in &ext.plugins {
            if let Some(func) = plugin.disconnect.as_ref() {
                func();
            }
        }
    }
}

pub fn window_active(active: bool) {
    if let Some(ext) = ExternalManager::get() {
        ext.window_active.store(active, Ordering::SeqCst);
    }
}

pub fn quit() {
    if let Some(ext) = ExternalManager::get() {
        for mut plugin in ext.plugins.drain(..) {
            if let Some(quit) = plugin.quit.as_mut() {
                quit();
            }
        }
    }
}

pub fn browser_created(browser_id: u32, status_code: i32) 
{
    log::trace!("[1] browser_created: {} = {}", browser_id, status_code);        
    if let Some(ext) = ExternalManager::get() 
    {
        log::trace!("[2] browser_created: {} = {}", browser_id, status_code);        
        for plugin in &ext.plugins 
        {
            if let Some(func) = plugin.browser_created.as_ref() 
            {
                log::trace!("[3] browser_created: {} = {}", browser_id, status_code);        
                func(browser_id, status_code);
                log::trace!("[4] browser_created: {} = {}", browser_id, status_code);        
            }
        }
    }
}

#[no_mangle]
unsafe extern "C" fn cef_create_browser(id: u32, url: *const c_char, hidden: bool, focused: bool) 
{
    if url.is_null()
    {
        //log::trace!("1cef_create_browser: url null");
        return;
    }    
    //log::trace!("1cef_create_browser: {} = {}", id, url_rust.to_string());        

    if let Some(external) = ExternalManager::get() 
    {
        let url_string = CStr::from_ptr(url);
        let url_rust = url_string.to_string_lossy();

        let event = app::Event::CreateBrowser {
            id,
            hidden,
            focused,
            url: url_rust.to_string(),
        };
        //log::trace!("2cef_create_browser: {} = {}", id, url_rust.to_string());
        external.event_tx.send(event);
    }
}

#[no_mangle]
unsafe extern "C" fn cef_destroy_browser(id: u32) {
   if let Some(external) = ExternalManager::get() {
       let mut manager = external.manager.lock();
       manager.close_browser(id, true);
   }
}

#[no_mangle]
unsafe extern "C" fn cef_hide_browser(id: u32, hide: bool) {
    if let Some(external) = ExternalManager::get() {
        let event = app::Event::HideBrowser(id, hide);
        external.event_tx.send(event);
    }
}

#[no_mangle]
unsafe extern "C" fn cef_focus_browser(id: u32, focus: bool) {
    if let Some(external) = ExternalManager::get() {
        let event = app::Event::FocusBrowser(id, focus);
        external.event_tx.send(event);
    }
}

unsafe extern "C" fn cef_create_list() -> *mut cef_list_value_t {
    let list = List::new();
    list.into_cef()
}

// #[no_mangle]
// unsafe extern "C" fn cef_emit_event(event: *const c_char, list: *mut cef_list_value_t) {
//     if event.is_null() {
//         return;
//     }
//
//     if let Some(list) = List::try_from_raw(list) {
//         if let Some(external) = ExternalManager::get() {
//             let manager = external.manager.lock();
//             let name = CStr::from_ptr(event);
//             manager.trigger_event(&name.to_string_lossy(), list);
//         }
//     }
// }
//use cef_api::{cef_list_value_t, CefApi, InternalApi, List, CEF_EVENT_BREAK};

#[no_mangle]
unsafe extern "C" fn cef_emit_event(event: *const c_char, args: *const c_char) 
{
    if event.is_null()/* || args.is_null()*/ {
        return;
    }
    let name = CStr::from_ptr(event);
    let arguments_str = CStr::from_ptr(args);

    //log::trace!("[CEF_DEBUG] cef_emit_event(eventName: {:?}, args: {:?})", name.to_string_lossy(), arguments_str.to_string_lossy());
    
    let list = cef_create_list();
    //let _list = List::new();
    //let list = _list.into_cef();
    let raw = List::try_from_raw(list).unwrap();
    let mut idx: usize = 0;

    let c_str = arguments_str.to_string_lossy();
    //let arguments: Vec<&str> = c_str.split("Ђ").collect();
    
    //log::trace!("split_0: {}", arguments[0]);
    
    //for s in arguments 
    for s in c_str.split("Ђ")
    {
        if let Some(a) = s.get(0..1)
        {
            if a == "2"//float
            {
                let value = &s[2..];
                let arg = str::replace(value, ",", ".");
                let f: f64 = arg.parse().unwrap();
                raw.set_double(idx, f as f64);
                
                //log::trace!("{}: type = {} | arg = {:.64} len = {}", idx, a, f, s.len());
                idx += 1;
            }
            else
            {
                let arg = &s[2..];
                if a == "1"//Int
                {
                    let int: i32 = arg.parse().unwrap();                    
                    raw.set_integer(idx, int as i32);
                    //log::trace!("{}: {} = {} len = {}", idx, a, int, s.len());
                    idx += 1;
                }
                else if a == "0"//String
                {
                    let cef_str = cef::types::string::CefString::new(arg);
                    raw.set_string(idx, &cef_str);
                    //log::trace!("{}: {} = {} len = {}", idx, a, arg, s.len());
                    idx += 1;
                }
            }
        }
    }
    //if idx > 0
    //{
    /*if let Some(list) = List::try_from_raw(list) 
    {
        if let Some(external) = ExternalManager::get() 
        {
            let manager = external.manager.lock();
            //let name = CStr::from_ptr(event);
            //manager.trigger_event(&name.to_string_lossy(), list);
            log::trace!("[CEF_DEBUG] cef_emit_event 15");
        }
    }*/
    if let Some(external) = ExternalManager::get()
    {
        let manager = external.manager.lock();
        manager.trigger_event(&name.to_string_lossy(), raw);
        //log::trace!("[CEF_DEBUG] cef_emit_event end");
    }
    /*ExternalManager::get()
        .map(|ext| {
            let manager = ext.manager.lock();
            manager.trigger_event(&name.to_string_lossy(), raw);
        });*/
    //}
}
/*#[no_mangle]
unsafe extern "C" fn cef_subscribe(event: *const c_char)
{
    if event.is_null() { return };
    let event = CStr::from_ptr(event);
    let event_rust = event.to_string_lossy();
    if let Some(external) = ExternalManager::get()
    {
        let mut cbs = external.callbacks.lock();
        cbs.insert(event_rust.to_string(), '1');
    }
}*/

#[no_mangle]
unsafe extern "C" fn cef_input_available(browser: u32) -> bool {
    ExternalManager::get()
        .map(|ext| {
            let manager = ext.manager.lock();
            manager.is_input_available(browser)
        })
        .unwrap_or(false)
}

// TODO: ?
#[no_mangle]
unsafe extern "C" fn cef_ready() -> bool {
    false
}

#[no_mangle]
unsafe extern "C" fn cef_try_focus_browser(browser: u32) -> bool {
    ExternalManager::get()
        .map(|ext| {
            let mut manager = ext.manager.lock();

            if manager.is_input_available(browser) {
                manager.browser_focus(browser, true);
                drop(manager);

                let event = app::Event::FocusBrowser(browser, true);
                ext.event_tx.send(event);

                true
            } else {
                false
            }
        })
        .unwrap_or(false)
}

#[no_mangle]
unsafe extern "C" fn cef_browser_exists(browser: u32) -> bool {
    ExternalManager::get()
        .map(|ext| {
            let manager = ext.manager.lock();
            manager.browser_exists(browser)
        })
        .unwrap_or(false)
}

#[no_mangle]
unsafe extern "C" fn cef_browser_ready(browser: u32) -> bool {
    ExternalManager::get()
        .map(|ext| {
            let manager = ext.manager.lock();
            manager.browser_ready(browser)
        })
        .unwrap_or(false)
}

// #[no_mangle]
// unsafe extern "C" fn cef_on_browser_ready(browser: u32, callback: BrowserReadyCallback) { return; }

#[no_mangle]
unsafe extern "C" fn cef_gta_window_active() -> bool {
    ExternalManager::get()
        .map(|ext| ext.window_active.load(Ordering::SeqCst))
        .unwrap_or(false)
}

#[no_mangle]
unsafe extern "C" fn cef_create_ext_browser(browser: u32, texture: *const c_char, url: *const c_char, scale: i32) -> bool 
{
    if texture.is_null() || url.is_null() {
        return false;
    }

    if let Some(external) = ExternalManager::get() 
    {
        let texture = CStr::from_ptr(texture);
        let texture_rust = texture.to_string_lossy();
        let url = CStr::from_ptr(url);
        let url_rust = url.to_string_lossy();

        let ext = app::ExternalBrowser {
            id: browser,
            texture: texture_rust.to_string(),
            scale,
            url: url_rust.to_string(),
        };
        let event = app::Event::CreateExternBrowser(ext);
        external.event_tx.send(event);
    }
    return true;
}
#[no_mangle]
unsafe extern "C" fn cef_append_to_object(browser: u32, objectid: i32) -> bool 
{
    if let Some(external) = ExternalManager::get() 
    {
        let event = app::Event::AppendToObject(browser, objectid);
        external.event_tx.send(event);
    }
    return true;
}
#[no_mangle]
unsafe extern "C" fn cef_remove_from_object(browser: u32, objectid: i32) -> bool 
{
    if let Some(external) = ExternalManager::get() 
    {
        let event = app::Event::RemoveFromObject(browser, objectid);
        external.event_tx.send(event);
    }
    return true;
}
#[no_mangle]
unsafe extern "C" fn cef_toggle_dev_tools(browser: u32, enabled: bool) -> bool 
{
    if let Some(external) = ExternalManager::get() 
    {
        let event = app::Event::ToggleDevTools(browser, enabled);
        external.event_tx.send(event);
    }
    return true;
}
#[no_mangle]
unsafe extern "C" fn cef_set_audio_settings(browser: u32, max_distance: f32, reference_distance: f32) -> bool 
{
    if let Some(external) = ExternalManager::get() 
    {
        let event = app::Event::SetAudioSettings(
            browser,
            crate::audio::BrowserAudioSettings {
                max_distance: max_distance,
                reference_distance: reference_distance,
            },
        );
        external.event_tx.send(event);
    }
    return true;
}
#[no_mangle]
unsafe extern "C" fn cef_always_listen_keys(browser: u32, listen: bool) -> bool 
{
    if let Some(external) = ExternalManager::get() 
    {
        let event = app::Event::AlwaysListenKeys(
            browser,
            listen,
        );
        external.event_tx.send(event);
    }
    return true;
}
#[no_mangle]
unsafe extern "C" fn cef_load_url(browser: u32, url: *const c_char) -> bool 
{
    if let Some(external) = ExternalManager::get() 
    {
        let url = CStr::from_ptr(url);
        let url_rust = url.to_string_lossy();

        let event = app::Event::LoadUrl(browser, url_rust.to_string());
        external.event_tx.send(event);
    }
    return true;
}
