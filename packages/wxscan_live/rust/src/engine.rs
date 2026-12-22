//! Two threads a camera: one takes frames and shows them, one reads codes in the latest of them.
//! Frames the recogniser has no time for are dropped, and the preview never waits for it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::convert::{self, Rgba};
use crate::scanner::Scan;
use crate::source::{FrameSource, SourceError};

/// What the camera tells its owner, from either thread.
pub trait Events: Send + Sync {
    /// A new preview picture can be taken.
    fn frame(&self);
    /// The picture size, on the first frame and when it changes.
    fn size(&self, width: u32, height: u32);
    /// The recogniser's document for one frame.
    fn scan(&self, json: String);
    /// The stream ended.
    fn error(&self, error: SourceError);
}

#[derive(Default)]
struct Mailbox {
    grey: Vec<u8>,
    width: u32,
    height: u32,
    full: bool,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    scanning: AtomicBool,
    mail: Mutex<Mailbox>,
    posted: Condvar,
    /// The newest picture, until the preview takes it.
    latest: Mutex<(Rgba, bool)>,
}

pub struct Engine {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    /// The picture the preview is drawing; only swapped when it asks for one.
    shown: Rgba,
}

fn capture(shared: &Shared, mut source: Box<dyn FrameSource>, events: &dyn Events) {
    let mut picture = Rgba::default();
    let mut grey = Vec::new();
    let mut size = (0, 0);
    while !shared.stop.load(Ordering::Acquire) {
        let frame = match source.next_frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => continue,
            Err(e) => {
                events.error(e);
                break;
            }
        };
        if !convert::to_rgba(&frame, &mut picture) {
            continue;
        }
        if size != (picture.width, picture.height) {
            size = (picture.width, picture.height);
            events.size(size.0, size.1);
        }
        if shared.scanning.load(Ordering::Acquire) {
            convert::to_grey(&picture, &mut grey);
            let mut mail = shared.mail.lock().unwrap();
            std::mem::swap(&mut mail.grey, &mut grey);
            (mail.width, mail.height, mail.full) = (size.0, size.1, true);
            shared.posted.notify_one();
        }
        {
            let mut latest = shared.latest.lock().unwrap();
            std::mem::swap(&mut latest.0, &mut picture);
            latest.1 = true;
        }
        events.frame();
    }
    // The device is closed here, on the thread that used it.
}

fn recognise(shared: &Shared, scanner: &dyn Scan, events: &dyn Events) {
    let mut grey = Vec::new();
    loop {
        let (width, height) = {
            let mut mail = shared.mail.lock().unwrap();
            while !mail.full && !shared.stop.load(Ordering::Acquire) {
                mail = shared.posted.wait(mail).unwrap();
            }
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            mail.full = false;
            std::mem::swap(&mut mail.grey, &mut grey);
            (mail.width, mail.height)
        };
        let json = scanner.scan(&grey, width, height);
        if shared.scanning.load(Ordering::Acquire) && !shared.stop.load(Ordering::Acquire) {
            events.scan(json);
        }
    }
}

impl Engine {
    pub fn start(
        source: Box<dyn FrameSource>,
        scanner: Arc<dyn Scan>,
        events: Arc<dyn Events>,
    ) -> Self {
        let shared = Arc::new(Shared {
            scanning: AtomicBool::new(true),
            ..Shared::default()
        });
        let frames = {
            let (shared, events) = (shared.clone(), events.clone());
            std::thread::spawn(move || capture(&shared, source, events.as_ref()))
        };
        let codes = {
            let shared = shared.clone();
            std::thread::spawn(move || recognise(&shared, scanner.as_ref(), events.as_ref()))
        };
        Self {
            shared,
            threads: vec![frames, codes],
            shown: Rgba::default(),
        }
    }

    pub fn set_scanning(&self, on: bool) {
        self.shared.scanning.store(on, Ordering::Release);
    }

    /// The newest picture; it stays valid and unchanged until the next call.
    pub fn picture(&mut self) -> &Rgba {
        let mut latest = self.shared.latest.lock().unwrap();
        if latest.1 {
            std::mem::swap(&mut latest.0, &mut self.shown);
            latest.1 = false;
        }
        &self.shown
    }
}

impl Drop for Engine {
    /// Stops the stream and waits for both threads, so nothing is called afterwards.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        {
            // Under the lock, so the recognising thread cannot miss the wake-up.
            let _mail = self.shared.mail.lock().unwrap();
            self.shared.posted.notify_all();
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{Frame, Layout};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    /// White frames every few milliseconds, then a loss after `lose_after` of them.
    struct Fake {
        given: usize,
        lose_after: usize,
    }

    impl FrameSource for Fake {
        fn next_frame(&mut self) -> Result<Option<Frame>, SourceError> {
            std::thread::sleep(Duration::from_millis(2));
            if self.given == self.lose_after {
                return Err(SourceError::Lost("unplugged".into()));
            }
            self.given += 1;
            Ok(Some(Frame {
                layout: Layout::Rgb24,
                width: 4,
                height: 2,
                data: vec![255; 24],
            }))
        }
    }

    struct Slow(AtomicUsize);

    impl Scan for Slow {
        fn scan(&self, grey: &[u8], width: u32, height: u32) -> String {
            assert_eq!(grey, [255; 8]);
            assert_eq!((width, height), (4, 2));
            self.0.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            "scan".into()
        }
    }

    #[derive(Default)]
    struct Seen {
        frames: AtomicUsize,
        sizes: Mutex<Vec<(u32, u32)>>,
        errors: Mutex<Vec<&'static str>>,
    }

    impl Events for Seen {
        fn frame(&self) {
            self.frames.fetch_add(1, Ordering::SeqCst);
        }
        fn size(&self, width: u32, height: u32) {
            self.sizes.lock().unwrap().push((width, height));
        }
        fn scan(&self, _: String) {}
        fn error(&self, error: SourceError) {
            self.errors.lock().unwrap().push(error.code());
        }
    }

    #[test]
    fn a_slow_recogniser_drops_frames_and_a_loss_is_told() {
        let seen = Arc::new(Seen::default());
        let scanner = Arc::new(Slow(AtomicUsize::new(0)));
        let mut engine = Engine::start(
            Box::new(Fake {
                given: 0,
                lose_after: 60,
            }),
            scanner.clone(),
            seen.clone(),
        );
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(seen.frames.load(Ordering::SeqCst), 60);
        assert_eq!(*seen.sizes.lock().unwrap(), [(4, 2)]);
        let scans = scanner.0.load(Ordering::SeqCst);
        assert!((1..30).contains(&scans), "{scans}");
        assert_eq!(*seen.errors.lock().unwrap(), ["CAMERA_LOST"]);
        assert_eq!(engine.picture().data.len(), 32);
    }

    #[test]
    fn opening_and_closing_repeatedly_ends_every_thread() {
        for _ in 0..50 {
            let engine = Engine::start(
                Box::new(Fake {
                    given: 0,
                    lose_after: usize::MAX,
                }),
                Arc::new(Slow(AtomicUsize::new(0))),
                Arc::new(Seen::default()),
            );
            engine.set_scanning(false);
            drop(engine);
        }
    }
}
