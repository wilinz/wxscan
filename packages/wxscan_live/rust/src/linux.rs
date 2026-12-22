//! Video4Linux2 capture by memory mapping.

use std::io;
use std::os::fd::AsRawFd;

use linuxvideo::format::{Format, FrameSizes, PixFormat, PixelFormat};
use linuxvideo::stream::ReadStream;
use linuxvideo::{BufType, CapabilityFlags, Device};

use crate::source::{pick_size, Frame, FrameSource, Layout, SourceError};

pub struct Camera {
    stream: ReadStream,
    layout: Layout,
    width: u32,
    height: u32,
}

fn error(e: io::Error) -> SourceError {
    match e.raw_os_error() {
        Some(libc::EBUSY) => SourceError::Busy(e.to_string()),
        Some(libc::EACCES) | Some(libc::EPERM) => SourceError::Denied(e.to_string()),
        _ => SourceError::Failed(e.to_string()),
    }
}

/// Whether the node captures pictures; a UVC camera has a second node that only carries metadata.
fn captures(device: &Device) -> bool {
    device.capabilities().is_ok_and(|c| {
        c.device_capabilities()
            .contains(CapabilityFlags::VIDEO_CAPTURE)
    })
}

fn open_first(path: &str) -> Result<Device, SourceError> {
    if !path.is_empty() {
        return Device::open(path).map_err(error);
    }
    let mut paths: Vec<_> = std::fs::read_dir("/dev")
        .map_err(error)?
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("video"))
        })
        .collect();
    // video2 before video10.
    paths.sort_by_key(|p| (p.as_os_str().len(), p.clone()));
    let mut refused = None;
    for p in paths {
        match Device::open(&p) {
            Ok(device) if captures(&device) => return Ok(device),
            Ok(_) => {}
            Err(e) => refused = Some(error(e)),
        }
    }
    Err(refused.unwrap_or(SourceError::NoCamera))
}

/// The formats this crate converts, the compressed one first as it allows high resolutions.
const FORMATS: [(PixelFormat, Layout); 5] = [
    (PixelFormat::MJPG, Layout::Mjpeg),
    (PixelFormat::YUYV, Layout::Yuyv),
    (PixelFormat::from_fourcc(*b"NV12"), Layout::Nv12),
    (PixelFormat::RGB3, Layout::Rgb24),
    (PixelFormat::BGR3, Layout::Bgr24),
];

impl Camera {
    pub fn open(path: &str, short_side: u32) -> Result<Self, SourceError> {
        let device = open_first(path)?;
        let offered: Vec<PixelFormat> = device
            .formats(BufType::VIDEO_CAPTURE)
            .filter_map(|f| Some(f.ok()?.pixel_format()))
            .collect();
        let (format, _) = FORMATS
            .into_iter()
            .find(|(f, _)| offered.contains(f))
            .ok_or_else(|| SourceError::Failed("the camera offers no usable format".into()))?;
        // A driver that lists no sizes (some virtual cameras) keeps the one it has.
        let listed = match device.frame_sizes(format) {
            Ok(FrameSizes::Discrete(list)) => {
                let sizes: Vec<_> = list.iter().map(|s| (s.width(), s.height())).collect();
                pick_size(&sizes, short_side)
            }
            _ => None,
        };
        let size = match listed {
            Some(size) => size,
            None => match device.format(BufType::VIDEO_CAPTURE).map_err(error)? {
                Format::VideoCapture(f) => (f.width(), f.height()),
                _ => return Err(SourceError::Failed("not a capture device".into())),
            },
        };
        let capture = device
            .video_capture(PixFormat::new(size.0, size.1, format))
            .map_err(error)?;
        // The driver may have chosen something else than asked.
        let got = capture.format();
        let layout = FORMATS
            .into_iter()
            .find(|(f, _)| *f == got.pixel_format())
            .map(|(_, l)| l)
            .ok_or_else(|| SourceError::Failed("the camera changed the format".into()))?;
        let (width, height) = (got.width(), got.height());
        // Mapping the buffers is where a camera held by another program says so.
        let stream = capture.into_stream().map_err(error)?;
        let mut camera = Self {
            stream,
            layout,
            width,
            height,
        };
        camera.stream.dequeue(|_| Ok(())).map_err(error)?;
        Ok(camera)
    }
}

impl FrameSource for Camera {
    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
        let mut poll = libc::pollfd {
            fd: self.stream.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one descriptor, owned by the stream.
        if unsafe { libc::poll(&mut poll, 1, 100) } <= 0 {
            return Ok(None);
        }
        if poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(SourceError::Lost("the device stopped".into()));
        }
        let (layout, width, height) = (self.layout, self.width, self.height);
        self.stream
            .dequeue(|buffer| {
                Ok((!buffer.is_error()).then(|| Frame {
                    layout,
                    width,
                    height,
                    data: buffer.to_vec(),
                }))
            })
            .map_err(|e| SourceError::Lost(e.to_string()))
    }
}
