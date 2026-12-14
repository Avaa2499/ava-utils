//! Test fixture for the subset of the libmpv client API used by player.

use std::ffi::{CStr, OsStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::ptr;

#[repr(C)]
#[derive(Default)]
struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *const c_void,
}

#[repr(C)]
#[derive(Default)]
struct EndFile {
    reason: c_int,
    error: c_int,
    entry: i64,
    insert: i64,
    count: c_int,
}

#[derive(Default)]
struct Player {
    event: Event,
    end: EndFile,
    position: f64,
    step: usize,
    paused: bool,
    mode: c_int,
}

#[unsafe(no_mangle)]
extern "C" fn mpv_create() -> *mut Player {
    Box::into_raw(Box::new(Player::default()))
}

#[unsafe(no_mangle)]
extern "C" fn mpv_initialize(handle: *mut Player) -> c_int {
    if handle.is_null() { -1 } else { 0 }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mpv_terminate_destroy(handle: *mut Player) {
    if !handle.is_null() {
        // SAFETY: the caller returns the live handle once.
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[unsafe(no_mangle)]
extern "C" fn mpv_error_string(code: c_int) -> *const c_char {
    match code {
        -2 => c"fake media decode error".as_ptr(),
        _ => c"fake command error".as_ptr(),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mpv_set_option_string(
    handle: *mut Player,
    key: *const c_char,
    value: *const c_char,
) -> c_int {
    // SAFETY: the client owns the handle and passes two live C strings.
    let (player, key, value) =
        unsafe { (&mut *handle, CStr::from_ptr(key), CStr::from_ptr(value)) };
    match key.to_bytes() {
        b"start" => {
            player.position = value
                .to_str()
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0)
        }
        b"pause" => player.paused = value == c"yes",
        _ => {}
    }
    0
}

fn first_byte(path: &CStr) -> Option<c_int> {
    let mut byte = [0];
    let read = File::open(OsStr::from_bytes(path.to_bytes()))
        .ok()?
        .read(&mut byte);
    Some(match read {
        Ok(1) => c_int::from(byte[0]),
        _ => -1, // Matches fgetc at EOF or on a read error.
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mpv_command(handle: *mut Player, args: *const *const c_char) -> c_int {
    // SAFETY: the client passes a live handle and a null-terminated array of
    // live C strings. Stop reading as soon as we reach the terminator.
    let (player, command, value, mode) = unsafe {
        if (*args).is_null()
            || (*args.add(1)).is_null()
            || (*args.add(2)).is_null()
            || !(*args.add(3)).is_null()
        {
            return -1;
        }
        (
            &mut *handle,
            CStr::from_ptr(*args),
            CStr::from_ptr(*args.add(1)),
            CStr::from_ptr(*args.add(2)),
        )
    };

    match command.to_bytes() {
        b"set" if value == c"pause" && mode == c"no" => player.paused = false,
        b"sub-add" if player.paused && mode == c"select" => match first_byte(value) {
            Some(first) if first != c_int::from(b'!') => {}
            _ => return -1,
        },
        b"loadfile" if mode == c"replace" => {
            let Some(first) = first_byte(value) else {
                return -1;
            };
            player.mode = first;
            if first == c_int::from(b'!') {
                return -1;
            }
        }
        _ => return -1,
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mpv_get_property(
    handle: *mut Player,
    key: *const c_char,
    format: c_int,
    value: *mut c_void,
) -> c_int {
    // SAFETY: the client keeps the handle and key live and supplies a writable
    // output pointer of the type selected by format.
    unsafe {
        let player = &*handle;
        match (format, CStr::from_ptr(key).to_bytes()) {
            (5, b"time-pos") => value.cast::<f64>().write(player.position),
            (5, b"duration") => value.cast::<f64>().write(45.125),
            (3, b"pause") => value.cast::<c_int>().write(c_int::from(player.paused)),
            _ => return -1,
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mpv_wait_event(handle: *mut Player, _timeout: f64) -> *const Event {
    // SAFETY: the caller holds the live handle and reads the returned event
    // and payload before the next call. Both are stored in the handle.
    let player = unsafe { &mut *handle };
    player.event.id = match player.mode {
        mode if mode == c_int::from(b'e') => {
            player.end.reason = 4;
            player.end.error = -2;
            7
        }
        mode if mode == c_int::from(b'q') => 24,
        _ => {
            let step = player.step;
            player.step += 1;
            match step {
                0 => 8,
                1 | 5 => 20, // Initial seek to start time, then a manual seek.
                2 => 21,
                3 => {
                    player.position += 0.5;
                    player.paused = true;
                    0
                }
                4 => {
                    player.paused = false;
                    0
                }
                6 => {
                    player.position = 10.125;
                    21
                }
                _ => {
                    player.end.reason = if player.mode == c_int::from(b's') {
                        2
                    } else {
                        0
                    };
                    7
                }
            }
        }
    };
    if player.event.id == 7 {
        player.event.data = ptr::addr_of!(player.end).cast();
    }
    ptr::addr_of!(player.event)
}
