//! The camera side of `wxscan_live` on Windows and Linux, as a C interface for Dart. Frames stay
//! in this library: Dart gets results and sizes, the texture plugin gets pixels.

mod convert;
mod engine;
#[cfg(target_os = "linux")]
mod linux;
mod scanner;
mod source;
#[cfg(windows)]
mod windows_camera;

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Arc, Mutex};

use engine::{Engine, Events};
use scanner::{CoreScanner, Scan};
use source::{Files, FrameSource, SourceError};

/// `kind` 1: scan document. 2: `{"width":..,"height":..,"displayRotation":0}`. 3: error
/// `{"code":..,"message":..}`. The string is freed with [`wxcam_string_free`].
pub type EventFn = unsafe extern "C" fn(kind: i32, json: *mut c_char);
/// Tells the texture that a new picture is there.
pub type FrameFn = unsafe extern "C" fn(user: *mut c_void);

struct Callbacks {
    event: EventFn,
    frame: Mutex<Option<(FrameFn, usize)>>,
}

impl Callbacks {
    fn send(&self, kind: i32, json: String) {
        let json = CString::new(json).unwrap_or_default();
        // SAFETY: the callback given to `wxcam_open`, which takes over the string.
        unsafe { (self.event)(kind, json.into_raw()) }
    }
}

impl Events for Callbacks {
    fn frame(&self) {
        if let Some((f, user)) = *self.frame.lock().unwrap() {
            // SAFETY: cleared by `wxcam_set_frame_callback` before the texture goes away.
            unsafe { f(user as *mut c_void) }
        }
    }
    fn size(&self, width: u32, height: u32) {
        self.send(
            2,
            format!(r#"{{"width":{width},"height":{height},"displayRotation":0}}"#),
        );
    }
    fn scan(&self, json: String) {
        self.send(1, json);
    }
    fn error(&self, error: SourceError) {
        self.send(3, error_json(&error));
    }
}

fn error_json(e: &SourceError) -> String {
    format!(
        r#"{{"code":{},"message":{}}}"#,
        scanner::quote(e.code()),
        scanner::quote(&e.message())
    )
}

pub struct Camera {
    engine: Mutex<Engine>,
    events: Arc<Callbacks>,
    models_loaded: bool,
}

/// `spec` empty: the first camera of the machine, or what `WXSCAN_CAMERA` names (a device path
/// or name). A value starting with `files:` replays pictures instead of opening a camera.
fn open_source(spec: &str, short_side: u32) -> Result<Box<dyn FrameSource>, SourceError> {
    let environment = std::env::var("WXSCAN_CAMERA").unwrap_or_default();
    let spec = if spec.is_empty() { &environment } else { spec };
    if let Some(path) = spec.strip_prefix("files:") {
        return Ok(Box::new(Files::open(path)?));
    }
    #[cfg(target_os = "linux")]
    return Ok(Box::new(linux::Camera::open(spec, short_side)?));
    #[cfg(windows)]
    return Ok(Box::new(windows_camera::Camera::open(spec, short_side)?));
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = short_side;
        Err(SourceError::NoCamera)
    }
}

/// # Safety
/// `data` is null or holds `len` bytes.
unsafe fn bytes<'a>(data: *const u8, len: usize) -> &'a [u8] {
    if data.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(data, len)
    }
}

/// Open a camera and start reading codes. Null on failure, with the error document in `error`.
///
/// # Safety
/// `spec` is a C string or null; the model pointers hold their lengths; `error` is writable.
#[no_mangle]
pub unsafe extern "C" fn wxcam_open(
    spec: *const c_char,
    short_side: u32,
    scanner: usize,
    detect: *const u8,
    detect_len: usize,
    sr: *const u8,
    sr_len: usize,
    event: EventFn,
    error: *mut *mut c_char,
) -> *mut Camera {
    let spec = if spec.is_null() {
        String::new()
    } else {
        CStr::from_ptr(spec).to_string_lossy().into_owned()
    };
    let opened = CoreScanner::new(scanner, bytes(detect, detect_len), bytes(sr, sr_len))
        .map_err(SourceError::Failed)
        .and_then(|s| Ok((s, open_source(&spec, short_side)?)));
    match opened {
        Ok((scanner, source)) => {
            let events = Arc::new(Callbacks {
                event,
                frame: Mutex::new(None),
            });
            let models_loaded = scanner.has_detector();
            let scanner: Arc<dyn Scan> = Arc::new(scanner);
            let engine = Engine::start(source, scanner, events.clone());
            Box::into_raw(Box::new(Camera {
                engine: Mutex::new(engine),
                events,
                models_loaded,
            }))
        }
        Err(e) => {
            if !error.is_null() {
                *error = CString::new(error_json(&e)).unwrap_or_default().into_raw();
            }
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `camera` comes from [`wxcam_open`].
#[no_mangle]
pub unsafe extern "C" fn wxcam_models_loaded(camera: *const Camera) -> i32 {
    i32::from((*camera).models_loaded)
}

/// # Safety
/// `camera` comes from [`wxcam_open`].
// The explicit borrow is what rustc asks for behind a raw pointer.
#[allow(clippy::needless_borrow)]
#[no_mangle]
pub unsafe extern "C" fn wxcam_set_scanning(camera: *const Camera, on: i32) {
    (&(*camera).engine).lock().unwrap().set_scanning(on != 0);
}

/// Whom to tell about new pictures; a null function stops that.
///
/// # Safety
/// `camera` comes from [`wxcam_open`]; `user` stays valid until the function is replaced.
// The explicit borrow is what rustc asks for behind a raw pointer.
#[allow(clippy::needless_borrow)]
#[no_mangle]
pub unsafe extern "C" fn wxcam_set_frame_callback(
    camera: *const Camera,
    callback: Option<FrameFn>,
    user: *mut c_void,
) {
    *(&(*camera).events).frame.lock().unwrap() = callback.map(|f| (f, user as usize));
}

/// The newest RGBA picture, valid until the next call; 0 before the first one. The signature the
/// texture plugin calls.
///
/// # Safety
/// `camera` comes from [`wxcam_open`]; the outputs are writable.
#[no_mangle]
pub unsafe extern "C" fn wxcam_picture(
    camera: *mut c_void,
    data: *mut *const u8,
    width: *mut u32,
    height: *mut u32,
) -> i32 {
    let camera = &*(camera as *const Camera);
    let mut engine = camera.engine.lock().unwrap();
    let picture = engine.picture();
    if picture.data.is_empty() {
        return 0;
    }
    *data = picture.data.as_ptr();
    *width = picture.width;
    *height = picture.height;
    1
}

/// The newest picture as a JPEG, freed with [`wxcam_bytes_free`]; null before the first one.
///
/// # Safety
/// `camera` comes from [`wxcam_open`]; `len` is writable.
#[no_mangle]
pub unsafe extern "C" fn wxcam_jpeg(camera: *const Camera, len: *mut usize) -> *mut u8 {
    // The explicit borrow is what rustc asks for behind a raw pointer.
    #[allow(clippy::needless_borrow)]
    let jpeg = convert::to_jpeg((&(*camera).engine).lock().unwrap().picture());
    match jpeg {
        Some(jpeg) => {
            let jpeg = jpeg.into_boxed_slice();
            *len = jpeg.len();
            Box::into_raw(jpeg).cast()
        }
        None => std::ptr::null_mut(),
    }
}

/// # Safety
/// `data` and `len` come from [`wxcam_jpeg`] and are not used again.
#[no_mangle]
pub unsafe extern "C" fn wxcam_bytes_free(data: *mut u8, len: usize) {
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(data, len)));
}

/// Stop the stream and free the camera. No callback runs after this returns. The texture must
/// have been released first.
///
/// # Safety
/// `camera` comes from [`wxcam_open`] and is not used again.
#[no_mangle]
pub unsafe extern "C" fn wxcam_close(camera: *mut Camera) {
    drop(Box::from_raw(camera));
}

/// # Safety
/// `text` comes from this library and is not used again.
#[no_mangle]
pub unsafe extern "C" fn wxcam_string_free(text: *mut c_char) {
    drop(CString::from_raw(text));
}
