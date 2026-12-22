//! The recogniser of the `wxscan` package, loaded from its library in the same bundle, so that
//! one build of it serves still pictures and the camera alike.

use std::ffi::{c_char, CStr};
use std::path::PathBuf;

use libloading::Library;

#[repr(C)]
struct WxScanResult {
    bytes: *const u8,
    bytes_len: usize,
    text: *const c_char,
    charset: *const c_char,
    points: [f32; 8],
    qrcode_version: i32,
    ec_level: *const c_char,
    charset_mode: *const c_char,
    binary_method: i32,
}

#[repr(C)]
struct WxScanResults {
    results: *const WxScanResult,
    results_len: usize,
    candidates: *const f32,
    candidates_len: usize,
    width: u32,
    height: u32,
}

/// What the engine asks of a recogniser.
pub trait Scan: Send + Sync {
    /// The JSON document the other platforms send for one upright grey frame.
    fn scan(&self, grey: &[u8], width: u32, height: u32) -> String;
}

type ScannerNew = unsafe extern "C" fn(*const u8, usize, *const u8, usize) -> usize;
type ScannerRetain = unsafe extern "C" fn(usize) -> usize;
type ScannerRelease = unsafe extern "C" fn(usize);
type HasDetector = unsafe extern "C" fn(usize) -> i32;
type ScanFrame =
    unsafe extern "C" fn(usize, *const u8, i32, i32, i32, i32, i32) -> *mut WxScanResults;
type ResultsFree = unsafe extern "C" fn(*mut WxScanResults);

/// One reference on a scanner of the core library.
pub struct CoreScanner {
    handle: usize,
    has_detector: HasDetector,
    release: ScannerRelease,
    scan_frame: ScanFrame,
    results_free: ResultsFree,
    // Dropped last: the functions above live in it, and it needs TFLite.
    _library: Library,
    _tflite: Option<Library>,
}

const NAME: &str = if cfg!(windows) {
    "wxscan_core.dll"
} else {
    "libwxscan_core.so"
};

/// The places a Flutter bundle may hold the library.
fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(path) = std::env::var_os("WXSCAN_CORE_LIB") {
        out.push(PathBuf::from(path));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
    {
        out.push(dir.join("lib").join(NAME));
        out.push(dir.join(NAME));
    }
    out.push(PathBuf::from(NAME));
    out
}

/// The TFLite library the scanner needs, which the loader does not look for beside it.
const TFLITE: &str = if cfg!(windows) {
    "tensorflowlite_c.dll"
} else {
    "libtensorflowlite_c.so"
};

fn load() -> Result<(Library, Option<Library>), String> {
    let mut why = Vec::new();
    for path in candidates() {
        // SAFETY: loading the TFLite C library and the scanner library; neither runs anything
        // of consequence on load.
        let tflite = unsafe { Library::new(path.with_file_name(TFLITE)) }.ok();
        match unsafe { Library::new(&path) } {
            Ok(library) => return Ok((library, tflite)),
            Err(e) => why.push(e.to_string()),
        }
    }
    Err(format!("{NAME} did not load: {}", why.join("; ")))
}

impl CoreScanner {
    /// Take a reference on `borrowed`, or build a scanner from the weights when it is 0 or
    /// unknown.
    pub fn new(borrowed: usize, detect: &[u8], sr: &[u8]) -> Result<Self, String> {
        let (library, tflite) = load()?;
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {
                // SAFETY: the signature is the one `wxscan.h` declares.
                *unsafe { library.get::<$ty>($name) }.map_err(|e| e.to_string())?
            };
        }
        let new = symbol!(b"wxscan_scanner_new", ScannerNew);
        let retain = symbol!(b"wxscan_scanner_retain", ScannerRetain);
        let release = symbol!(b"wxscan_scanner_release", ScannerRelease);
        let has_detector = symbol!(b"wxscan_scanner_has_detector", HasDetector);
        let scan_frame = symbol!(b"wxscan_scan_frame", ScanFrame);
        let results_free = symbol!(b"wxscan_results_free", ResultsFree);
        // SAFETY: the buffers outlive the calls; a stale handle is refused by the library.
        let mut handle = if borrowed != 0 {
            unsafe { retain(borrowed) }
        } else {
            0
        };
        if handle == 0 {
            handle = unsafe { new(detect.as_ptr(), detect.len(), sr.as_ptr(), sr.len()) };
        }
        if handle == 0 {
            // Weights that will not load are not fatal: decoding goes on without the networks.
            handle = unsafe { new(std::ptr::null(), 0, std::ptr::null(), 0) };
        }
        if handle == 0 {
            return Err("the scanner could not be created".into());
        }
        Ok(Self {
            handle,
            has_detector,
            release,
            scan_frame,
            results_free,
            _library: library,
            _tflite: tflite,
        })
    }

    pub fn has_detector(&self) -> bool {
        // SAFETY: a handle this object holds a reference on.
        unsafe { (self.has_detector)(self.handle) != 0 }
    }
}

impl Drop for CoreScanner {
    fn drop(&mut self) {
        // SAFETY: the one reference taken in `new`.
        unsafe { (self.release)(self.handle) }
    }
}

impl Scan for CoreScanner {
    fn scan(&self, grey: &[u8], width: u32, height: u32) -> String {
        if grey.len() < width as usize * height as usize {
            return empty();
        }
        // SAFETY: `grey` holds height rows of `width` bytes and outlives the call.
        let out = unsafe {
            (self.scan_frame)(
                self.handle,
                grey.as_ptr(),
                width as i32,
                height as i32,
                width as i32,
                0,
                0,
            )
        };
        if out.is_null() {
            return empty();
        }
        // SAFETY: a result the library returned, freed once below.
        let json = unsafe { document(&*out) };
        unsafe { (self.results_free)(out) };
        json
    }
}

fn empty() -> String {
    r#"{"w":0,"h":0,"results":[],"candidates":[]}"#.into()
}

/// A JSON string literal.
pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// # Safety
/// `p` is null or a C string.
unsafe fn quoted(p: *const c_char) -> String {
    if p.is_null() {
        quote("")
    } else {
        quote(&CStr::from_ptr(p).to_string_lossy())
    }
}

fn numbers(values: &[f32]) -> String {
    let parts: Vec<String> = values
        .iter()
        .map(|v| {
            if v.is_finite() {
                v.to_string()
            } else {
                "0".into()
            }
        })
        .collect();
    format!("[{}]", parts.join(","))
}

/// The same document the Swift and Kotlin sides send (`parseFrameJson` reads it).
///
/// # Safety
/// `r` is a result of the core library that has not been freed.
unsafe fn document(r: &WxScanResults) -> String {
    let items: Vec<String> = (0..r.results_len)
        .map(|i| {
            let s = &*r.results.add(i);
            format!(
                r#"{{"text":{},"charset":{},"version":{},"ecLevel":{},"charsetMode":{},"binaryMethod":{},"points":{}}}"#,
                quoted(s.text),
                quoted(s.charset),
                s.qrcode_version,
                quoted(s.ec_level),
                quoted(s.charset_mode),
                s.binary_method,
                numbers(&s.points),
            )
        })
        .collect();
    let candidates: Vec<String> = (0..r.candidates_len)
        .map(|i| numbers(std::slice::from_raw_parts(r.candidates.add(i * 8), 8)))
        .collect();
    format!(
        r#"{{"w":{},"h":{},"results":[{}],"candidates":[{}]}}"#,
        r.width,
        r.height,
        items.join(","),
        candidates.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_escaped() {
        assert_eq!(quote("a\"b\\c\nd中"), "\"a\\\"b\\\\c\\u000ad中\"");
    }
}
