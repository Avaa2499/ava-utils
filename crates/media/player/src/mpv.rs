//! Minimal bindings to libmpv client API 2. The player owns its native handle
//! and keeps the library loaded until the handle has been destroyed.

use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::Path;
use std::ptr::{self, NonNull};

type Create = unsafe extern "C" fn() -> *mut c_void;
type Initialize = unsafe extern "C" fn(*mut c_void) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void);
type OptionString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
type Command = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
type GetProperty = unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
type WaitEvent = unsafe extern "C" fn(*mut c_void, c_double) -> *const RawEvent;
type ErrorString = unsafe extern "C" fn(c_int) -> *const c_char;

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *const c_void,
}

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

#[derive(PartialEq, Eq)]
pub(super) enum Event {
    Loaded,
    Seek,
    Restart,
    End { eof: bool },
    Other,
}

pub(super) struct Player {
    handle: NonNull<c_void>,
    destroy: Destroy,
    command: Command,
    get_property: GetProperty,
    wait_event: WaitEvent,
    error_string: ErrorString,
    _library: Library,
}

impl Player {
    pub(super) fn new(path: &str, start_ms: u64, attach_captions: bool) -> Result<Self, String> {
        // SAFETY: the setting must identify a trusted libmpv client API 2 library.
        // Each symbol below uses its public C signature. We keep the library open
        // for all calls and destroy any successfully created handle exactly once.
        unsafe {
            let library = Library::new(path).map_err(|error| format!("load {path}: {error}"))?;
            let load_error = |error: libloading::Error| format!("load {path}: {error}");
            let create = *library.get::<Create>(b"mpv_create").map_err(load_error)?;
            let initialize = *library
                .get::<Initialize>(b"mpv_initialize")
                .map_err(load_error)?;
            let set_option = *library
                .get::<OptionString>(b"mpv_set_option_string")
                .map_err(load_error)?;
            let destroy = *library
                .get::<Destroy>(b"mpv_terminate_destroy")
                .map_err(load_error)?;
            let command = *library.get::<Command>(b"mpv_command").map_err(load_error)?;
            let get_property = *library
                .get::<GetProperty>(b"mpv_get_property")
                .map_err(load_error)?;
            let wait_event = *library
                .get::<WaitEvent>(b"mpv_wait_event")
                .map_err(load_error)?;
            let error_string = *library
                .get::<ErrorString>(b"mpv_error_string")
                .map_err(load_error)?;
            let handle = NonNull::new(create()).ok_or("libmpv could not create a player")?;
            let player = Self {
                handle,
                destroy,
                command,
                get_property,
                wait_event,
                error_string,
                _library: library,
            };
            let start = CString::new(format!("{}.{:03}", start_ms / 1_000, start_ms % 1_000))
                .map_err(|error| error.to_string())?;
            let pause = if attach_captions { c"yes" } else { c"no" };
            for (key, value) in [
                (c"config", c"no"),
                (c"load-scripts", c"no"),
                (c"ytdl", c"no"),
                (c"autoload-files", c"no"),
                (c"input-default-bindings", c"yes"),
                (c"input-vo-keyboard", c"yes"),
                (c"osc", c"yes"),
                (c"force-window", c"yes"),
                (c"start", start.as_c_str()),
                (c"pause", pause),
            ] {
                player.check(
                    set_option(handle.as_ptr(), key.as_ptr(), value.as_ptr()),
                    &key.to_string_lossy(),
                )?;
            }
            player.check(initialize(handle.as_ptr()), "initialize playback")?;
            Ok(player)
        }
    }

    fn check(&self, code: c_int, action: &str) -> Result<(), String> {
        if code >= 0 {
            return Ok(());
        }
        // SAFETY: libmpv returns a static NUL-terminated string for every code.
        let message = unsafe { CStr::from_ptr((self.error_string)(code)) };
        Err(format!("{action}: {}", message.to_string_lossy()))
    }

    fn command(&self, action: &CStr, value: &CStr, mode: &CStr) -> Result<(), String> {
        let args = [action.as_ptr(), value.as_ptr(), mode.as_ptr(), ptr::null()];
        // SAFETY: all arguments live through the call. The pointer array and
        // each string are NUL-terminated as required by mpv_command.
        let code = unsafe { (self.command)(self.handle.as_ptr(), args.as_ptr()) };
        self.check(code, &action.to_string_lossy())
    }

    fn file_command(&self, action: &CStr, path: &Path, mode: &CStr) -> Result<(), String> {
        let path =
            CString::new(path.as_os_str().as_encoded_bytes()).map_err(|error| error.to_string())?;
        self.command(action, &path, mode)
    }

    pub(super) fn resume(&self) -> Result<(), String> {
        self.command(c"set", c"pause", c"no")
    }

    pub(super) fn load(&self, path: &Path) -> Result<(), String> {
        self.file_command(c"loadfile", path, c"replace")
    }

    pub(super) fn captions(&self, path: &Path) -> Result<(), String> {
        self.file_command(c"sub-add", path, c"select")
    }

    pub(super) fn wait(&mut self) -> Result<Event, String> {
        // SAFETY: this is the only event reader. libmpv owns the event and its
        // payload through the next wait call. Only END_FILE carries EndFile.
        unsafe {
            let event = (self.wait_event)(self.handle.as_ptr(), 0.1)
                .as_ref()
                .ok_or("libmpv returned no event")?;
            self.check(event.error, "playback event")?;
            match event.id {
                1 => Ok(Event::End { eof: false }), // MPV_EVENT_SHUTDOWN
                7 => {
                    // MPV_EVENT_END_FILE
                    let end = event
                        .data
                        .cast::<EndFile>()
                        .as_ref()
                        .ok_or("missing libmpv end event data")?;
                    self.check(end.error, "playback failed")?;
                    match end.reason {
                        0 => Ok(Event::End { eof: true }),
                        2 | 3 => Ok(Event::End { eof: false }),
                        reason => Err(format!("unexpected libmpv end reason {reason}")),
                    }
                }
                8 => Ok(Event::Loaded),   // MPV_EVENT_FILE_LOADED
                20 => Ok(Event::Seek),    // MPV_EVENT_SEEK
                21 => Ok(Event::Restart), // MPV_EVENT_PLAYBACK_RESTART
                24 => Err("libmpv playback event queue overflowed".into()),
                _ => Ok(Event::Other),
            }
        }
    }

    fn milliseconds(&self, property: &CStr) -> Option<u64> {
        let mut seconds: c_double = 0.0;
        // SAFETY: MPV_FORMAT_DOUBLE writes one double to the supplied location.
        let code = unsafe {
            (self.get_property)(
                self.handle.as_ptr(),
                property.as_ptr(),
                5,
                (&mut seconds as *mut c_double).cast(),
            )
        };
        (code >= 0 && seconds.is_finite() && seconds >= 0.0)
            .then(|| (seconds * 1_000.0).round() as u64)
    }

    pub(super) fn position_ms(&self) -> Option<u64> {
        self.milliseconds(c"time-pos")
    }

    pub(super) fn duration_ms(&self) -> Option<u64> {
        self.milliseconds(c"duration")
    }

    pub(super) fn paused(&self) -> Option<bool> {
        let mut paused: c_int = 0;
        // SAFETY: MPV_FORMAT_FLAG writes one int to the supplied location.
        let code = unsafe {
            (self.get_property)(
                self.handle.as_ptr(),
                c"pause".as_ptr(),
                3,
                (&mut paused as *mut c_int).cast(),
            )
        };
        (code >= 0).then_some(paused != 0)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: the handle is still live and the library is still loaded.
        unsafe { (self.destroy)(self.handle.as_ptr()) };
    }
}
