//! Where frames come from. A camera is one source; [`Files`] replays pictures, for tests and for
//! machines without a camera.

use std::path::PathBuf;
use std::time::Duration;

/// How a frame's bytes are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Mjpeg,
    Yuyv,
    Nv12,
    Rgb24,
    Bgr24,
    /// Bottom-up rows, as some Windows drivers hand them.
    Bgr24BottomUp,
}

#[derive(Debug)]
pub struct Frame {
    pub layout: Layout,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Why a camera cannot be used, with the error code the Dart side reports.
#[derive(Debug)]
pub enum SourceError {
    NoCamera,
    Busy(String),
    Denied(String),
    /// The camera went away while it was running.
    Lost(String),
    Failed(String),
}

impl SourceError {
    /// The `PlatformException` code of the other platforms.
    pub fn code(&self) -> &'static str {
        match self {
            SourceError::NoCamera | SourceError::Failed(_) => "INIT_ERROR",
            SourceError::Busy(_) => "BUSY",
            SourceError::Denied(_) => "NO_PERMISSION",
            SourceError::Lost(_) => "CAMERA_LOST",
        }
    }

    pub fn message(&self) -> String {
        match self {
            SourceError::NoCamera => "no camera available".into(),
            SourceError::Busy(m) => format!("the camera is in use: {m}"),
            SourceError::Denied(m) => format!("camera access is turned off: {m}"),
            SourceError::Lost(m) => format!("the camera was disconnected: {m}"),
            SourceError::Failed(m) => m.clone(),
        }
    }
}

pub trait FrameSource: Send {
    /// The next frame, or `None` when none arrived within a short wait (so that the caller can
    /// stop). An error ends the stream.
    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError>;
}

/// Replays the JPEG files of a directory (or one file) as camera frames, about 15 a second.
pub struct Files {
    paths: Vec<PathBuf>,
    at: usize,
}

impl Files {
    pub fn open(path: &str) -> Result<Self, SourceError> {
        let path = PathBuf::from(path);
        let mut paths: Vec<PathBuf> = if path.is_dir() {
            std::fs::read_dir(&path)
                .map_err(|e| SourceError::Failed(e.to_string()))?
                .filter_map(|e| Some(e.ok()?.path()))
                .collect()
        } else if path.is_file() {
            vec![path]
        } else {
            Vec::new()
        };
        paths.retain(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
        });
        paths.sort();
        if paths.is_empty() {
            return Err(SourceError::NoCamera);
        }
        Ok(Self { paths, at: 0 })
    }
}

impl FrameSource for Files {
    fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
        std::thread::sleep(Duration::from_millis(66));
        let path = &self.paths[self.at % self.paths.len()];
        self.at += 1;
        let data = std::fs::read(path).map_err(|e| SourceError::Lost(e.to_string()))?;
        let (width, height) = crate::convert::jpeg_size(&data)
            .ok_or_else(|| SourceError::Failed(format!("not a JPEG: {}", path.display())))?;
        Ok(Some(Frame {
            layout: Layout::Mjpeg,
            width,
            height,
            data,
        }))
    }
}

/// The frame size closest to `short_side` pixels on the short side; the largest for 0.
pub fn pick_size(sizes: &[(u32, u32)], short_side: u32) -> Option<(u32, u32)> {
    if short_side == 0 {
        return sizes.iter().copied().max_by_key(|&(w, h)| w * h);
    }
    sizes
        .iter()
        .copied()
        .min_by_key(|&(w, h)| (w.min(h).abs_diff(short_side), u32::MAX - w * h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_nearest_the_asked_short_side_is_taken() {
        let sizes = [(640, 480), (1280, 720), (1920, 1080), (960, 720)];
        assert_eq!(pick_size(&sizes, 720), Some((1280, 720)));
        assert_eq!(pick_size(&sizes, 1000), Some((1920, 1080)));
        assert_eq!(pick_size(&sizes, 0), Some((1920, 1080)));
        assert_eq!(pick_size(&[], 720), None);
    }

    #[test]
    fn a_missing_path_is_no_camera() {
        assert!(matches!(
            Files::open("/nonexistent/x"),
            Err(SourceError::NoCamera)
        ));
    }
}
