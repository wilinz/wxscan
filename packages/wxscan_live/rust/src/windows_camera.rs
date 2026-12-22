//! Media Foundation capture with a source reader. The COM objects live on a thread of their own,
//! which hands over one frame at a time and drops those nobody took.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{Error, GUID, HRESULT, PWSTR};
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

use crate::source::{pick_size, Frame, FrameSource, Layout, SourceError};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

// Codes winerror.h gives for a camera another program holds, and for one that went away.
const HELD: [u32; 3] = [0xC00D_3704, 0xC00D_3EA3, 0x8007_0020];
const GONE: u32 = 0xC00D_3EA2;

fn error(e: Error) -> SourceError {
    let code = e.code();
    if code == E_ACCESSDENIED {
        SourceError::Denied(e.to_string())
    } else if HELD.iter().any(|c| code == HRESULT(*c as i32)) {
        SourceError::Busy(e.to_string())
    } else if code == HRESULT(GONE as i32) {
        SourceError::Lost(e.to_string())
    } else {
        SourceError::Failed(e.to_string())
    }
}

/// The subtypes this crate converts, the compressed one first as it allows high resolutions.
fn formats() -> [(GUID, Layout); 4] {
    [
        (MFVideoFormat_MJPG, Layout::Mjpeg),
        (MFVideoFormat_YUY2, Layout::Yuyv),
        (MFVideoFormat_NV12, Layout::Nv12),
        (MFVideoFormat_RGB24, Layout::Bgr24),
    ]
}

/// The video capture devices with their friendly names.
unsafe fn devices() -> Result<Vec<(String, IMFActivate)>, Error> {
    let mut attributes = None;
    MFCreateAttributes(&mut attributes, 1)?;
    let attributes = attributes.ok_or_else(Error::empty)?;
    attributes.SetGUID(
        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
        &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    )?;
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0;
    MFEnumDeviceSources(&attributes, &mut list, &mut count)?;
    let mut out = Vec::new();
    for i in 0..count as usize {
        let Some(device) = std::ptr::read(list.add(i)) else {
            continue;
        };
        let mut name = PWSTR::null();
        let mut length = 0;
        let named = device
            .GetAllocatedString(
                &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
                &mut name,
                &mut length,
            )
            .ok()
            .and_then(|()| name.to_string().ok())
            .unwrap_or_default();
        CoTaskMemFree(Some(name.0 as *const _));
        out.push((named, device));
    }
    CoTaskMemFree(Some(list as *const _));
    Ok(out)
}

struct Reader {
    source: IMFMediaSource,
    reader: IMFSourceReader,
    layout: Layout,
    width: u32,
    height: u32,
}

impl Reader {
    /// `name` empty: the first camera.
    unsafe fn open(name: &str, short_side: u32) -> Result<Self, SourceError> {
        let device = devices()
            .map_err(error)?
            .into_iter()
            .find(|(n, _)| name.is_empty() || n == name)
            .ok_or(SourceError::NoCamera)?
            .1;
        let source: IMFMediaSource = device.ActivateObject().map_err(error)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, None).map_err(error)?;
        let mut offered = Vec::new();
        for index in 0.. {
            let Ok(kind) = reader.GetNativeMediaType(STREAM, index) else {
                break;
            };
            let (Ok(subtype), Ok(size)) = (
                kind.GetGUID(&MF_MT_SUBTYPE),
                kind.GetUINT64(&MF_MT_FRAME_SIZE),
            ) else {
                continue;
            };
            offered.push((subtype, ((size >> 32) as u32, size as u32), kind));
        }
        let (subtype, layout) = formats()
            .into_iter()
            .find(|(f, _)| offered.iter().any(|(s, _, _)| s == f))
            .ok_or_else(|| SourceError::Failed("the camera offers no usable format".into()))?;
        let sizes: Vec<_> = offered
            .iter()
            .filter(|(s, _, _)| *s == subtype)
            .map(|(_, size, _)| *size)
            .collect();
        let (width, height) = pick_size(&sizes, short_side)
            .ok_or_else(|| SourceError::Failed("the camera lists no size".into()))?;
        let kind = &offered
            .iter()
            .find(|(s, size, _)| *s == subtype && *size == (width, height))
            .ok_or(SourceError::NoCamera)?
            .2;
        reader
            .SetCurrentMediaType(STREAM, None, kind)
            .map_err(error)?;
        // A negative stride says the rows run bottom-up.
        let upside_down = kind
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .is_ok_and(|s| (s as i32) < 0);
        let layout = if layout == Layout::Bgr24 && upside_down {
            Layout::Bgr24BottomUp
        } else {
            layout
        };
        Ok(Self {
            source,
            reader,
            layout,
            width,
            height,
        })
    }

    unsafe fn read(&self) -> Result<Option<Frame>, Error> {
        let (mut flags, mut sample) = (0u32, None);
        self.reader
            .ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))?;
        let Some(sample) = sample else {
            return Ok(None);
        };
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let bytes = std::slice::from_raw_parts(data, length as usize).to_vec();
        buffer.Unlock()?;
        Ok(Some(Frame {
            layout: self.layout,
            width: self.width,
            height: self.height,
            data: bytes,
        }))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: the source this reader was made from; releases the device at once.
        let _ = unsafe { self.source.Shutdown() };
    }
}

pub struct Camera {
    frames: Receiver<Result<Frame, SourceError>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn run(
    name: String,
    short_side: u32,
    stop: &AtomicBool,
    ready: SyncSender<Result<(), SourceError>>,
    frames: SyncSender<Result<Frame, SourceError>>,
) {
    // SAFETY: COM and Media Foundation are set up and used on this thread alone.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let opened = MFStartup(MF_VERSION, MFSTARTUP_FULL)
            .map_err(error)
            .and_then(|()| Reader::open(&name, short_side));
        let reader = match opened {
            Ok(reader) => reader,
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        // The first read starts the stream, and a camera in use says so here.
        let first = reader.read().map_err(error);
        if let Err(e) = first {
            let _ = ready.send(Err(e));
            return;
        }
        let _ = ready.send(Ok(()));
        while !stop.load(Ordering::Acquire) {
            match reader.read() {
                // A full slot means the last frame was not taken yet: this one is dropped.
                Ok(Some(frame)) => match frames.try_send(Ok(frame)) {
                    Err(TrySendError::Disconnected(_)) => break,
                    _ => {}
                },
                Ok(None) => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => {
                    let _ = frames.send(Err(SourceError::Lost(e.to_string())));
                    break;
                }
            }
        }
    }
}

impl Camera {
    pub fn open(name: &str, short_side: u32) -> Result<Self, SourceError> {
        let (ready_out, ready) = sync_channel(1);
        let (frames_out, frames) = sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (name, stop) = (name.to_owned(), stop.clone());
            std::thread::spawn(move || run(name, short_side, &stop, ready_out, frames_out))
        };
        ready
            .recv()
            .unwrap_or_else(|_| Err(SourceError::Failed("the capture thread ended".into())))?;
        Ok(Self {
            frames,
            stop,
            thread: Some(thread),
        })
    }
}

impl FrameSource for Camera {
    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
        match self.frames.recv_timeout(Duration::from_millis(100)) {
            Ok(frame) => frame.map(Some),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                Err(SourceError::Lost("the capture thread ended".into()))
            }
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Empty the slot so that a thread blocked on sending an error can finish.
        let _ = self.frames.try_recv();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
