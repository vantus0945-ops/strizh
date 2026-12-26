//! Recording of round messages with the built-in camera.

use crate::media::{probe, seconds, settings, url};
use gpui_kit::RenderImage;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::*;
use objc2_core_foundation::{CGAffineTransform, CGSize};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeRange, kCMTimeZero};
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSError, NSURL};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Telegram shows round messages at this size and lets them last a minute.
pub const SIDE: i32 = 400;
pub const LIMIT: i64 = 60;

const RUNNING: u8 = 0;
const SAVED: u8 = 1;
const BROKEN: u8 = 2;

#[derive(Default)]
struct Shared {
    /// The newest picture for the window: a square, BGRA.
    picture: Mutex<Option<(u32, Vec<u8>)>>,
    file: AtomicU8,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and there is no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Shared>]
    struct Listener;

    unsafe impl NSObjectProtocol for Listener {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Listener {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn frame(&self, _: &AVCaptureOutput, sample: &CMSampleBuffer, _: &AVCaptureConnection) {
            // SAFETY: the sample is valid for the length of this call.
            if let Some(picture) = unsafe { sample.image_buffer() }.and_then(|b| square(&b)) {
                *self.ivars().picture.lock().unwrap() = Some(picture);
            }
        }
    }

    unsafe impl AVCaptureFileOutputRecordingDelegate for Listener {
        #[unsafe(method(captureOutput:didFinishRecordingToOutputFileAtURL:fromConnections:error:))]
        fn saved(&self, _: &AVCaptureFileOutput, file: &NSURL, _: &NSArray<AVCaptureConnection>, _: Option<&NSError>) {
            // Reaching the time limit comes as an error too, so the file itself has the last word.
            let good = file.path().is_some_and(|p| probe(Path::new(&p.to_string())).is_some_and(|(_, _, secs)| secs > 0.));
            self.ivars().file.store(if good { SAVED } else { BROKEN }, Ordering::SeqCst);
        }
    }
);

/// The middle of the picture, turned like a mirror.
fn square(buffer: &CVPixelBuffer) -> Option<(u32, Vec<u8>)> {
    // SAFETY: the buffer stays locked while its bytes are read, and every offset is inside it.
    unsafe {
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        let (w, h, stride) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer), CVPixelBufferGetBytesPerRow(buffer));
        let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
        let (side, step) = (w.min(h), (w.min(h) / 480).max(1));
        let n = side / step;
        let mut bytes = Vec::with_capacity(n * n * 4);
        if !base.is_null() {
            for y in 0..n {
                let row = std::slice::from_raw_parts(base.add(((h - side) / 2 + y * step) * stride), w * 4);
                for x in (0..n).rev() {
                    let at = ((w - side) / 2 + x * step) * 4;
                    bytes.extend_from_slice(&row[at..at + 4]);
                }
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        (n > 0 && bytes.len() == n * n * 4).then_some((n as u32, bytes))
    }
}

/// `None` while the system is still asking the owner of the Mac.
pub fn allowed(ask: bool) -> Option<bool> {
    let mut all = Some(true);
    // SAFETY: plain calls with constants of the framework.
    unsafe {
        for media in [AVMediaTypeVideo?, AVMediaTypeAudio?] {
            match AVCaptureDevice::authorizationStatusForMediaType(media) {
                AVAuthorizationStatus::Authorized => {}
                AVAuthorizationStatus::NotDetermined => {
                    if ask {
                        AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &block2::RcBlock::new(|_: Bool| {}));
                    }
                    all = all.and(None);
                }
                _ => return Some(false),
            }
        }
    }
    all
}

struct Parts {
    session: Retained<AVCaptureSession>,
    movie: Retained<AVCaptureMovieFileOutput>,
    listener: Retained<Listener>,
}

// SAFETY: a capture session may be started and stopped on any thread, and Apple advises not to do it on the main one.
unsafe impl Send for Parts {}
unsafe impl Sync for Parts {}

pub struct Camera {
    parts: Arc<Parts>,
    shared: Arc<Shared>,
    starting: std::thread::JoinHandle<()>,
    path: PathBuf,
    pub frame: Option<Arc<RenderImage>>,
}

impl Camera {
    /// Only the camera of this Mac: an iPhone nearby must not wake up.
    pub fn start(path: PathBuf) -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        // SAFETY: the objects are set up here and only then given to the thread that starts them.
        unsafe {
            let video = AVCaptureDevice::defaultDeviceWithDeviceType_mediaType_position(
                AVCaptureDeviceTypeBuiltInWideAngleCamera,
                AVMediaTypeVideo,
                AVCaptureDevicePosition::Unspecified,
            )
            .ok_or("Встроенная камера не найдена")?;
            let audio = AVMediaTypeAudio.and_then(|t| AVCaptureDevice::defaultDeviceWithMediaType(t)).ok_or("Микрофон не найден")?;
            let session = AVCaptureSession::new();
            session.beginConfiguration();
            if session.canSetSessionPreset(AVCaptureSessionPreset640x480) {
                session.setSessionPreset(AVCaptureSessionPreset640x480);
            }
            for device in [&video, &audio] {
                let input = AVCaptureDeviceInput::deviceInputWithDevice_error(device).map_err(|e| e.localizedDescription().to_string())?;
                if !session.canAddInput(&input) {
                    return Err("Камера или микрофон заняты".into());
                }
                session.addInput(&input);
            }
            let listener = Listener::alloc().set_ivars(shared.clone());
            let listener: Retained<Listener> = msg_send![super(listener), init];
            let pictures = AVCaptureVideoDataOutput::new();
            pictures.setVideoSettings(Some(&settings(&[("PixelFormatType", kCVPixelFormatType_32BGRA as f64)])));
            let queue = dispatch2::DispatchQueue::new("dev.strizh.camera", None);
            pictures.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*listener)), Some(&queue));
            let movie = AVCaptureMovieFileOutput::new();
            movie.setMaxRecordedDuration(CMTime::new(LIMIT, 1));
            if !session.canAddOutput(&pictures) || !session.canAddOutput(&movie) {
                return Err("Камера не отдаёт видео".into());
            }
            session.addOutput(&pictures);
            session.addOutput(&movie);
            session.commitConfiguration();

            let _ = std::fs::remove_file(&path);
            let parts = Arc::new(Parts { session, movie, listener });
            let (p, file) = (parts.clone(), path.clone());
            let starting = std::thread::spawn(move || {
                let p = &p;
                p.session.startRunning();
                p.movie.startRecordingToOutputFileURL_recordingDelegate(&url(&file), ProtocolObject::from_ref(&*p.listener));
            });
            Ok(Self { parts, shared, starting, path, frame: None })
        }
    }

    /// Takes the newest picture and gives back the one it replaced.
    pub fn tick(&mut self) -> Option<Arc<RenderImage>> {
        let (n, bytes) = self.shared.picture.lock().unwrap().take()?;
        let image = image::RgbaImage::from_raw(n, n, bytes)?;
        self.frame.replace(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
    }

    pub fn seconds(&self) -> f64 {
        // SAFETY: a plain getter.
        unsafe { seconds(self.parts.movie.recordedDuration()) }
    }

    fn stop(self) -> (PathBuf, bool) {
        let _ = self.starting.join();
        // SAFETY: the session is running or has failed to start; both are fine to stop.
        unsafe {
            if self.parts.movie.isRecording() {
                self.parts.movie.stopRecording();
            }
            for _ in 0..100 {
                if self.shared.file.load(Ordering::SeqCst) != RUNNING {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            self.parts.session.stopRunning();
        }
        (self.path, self.shared.file.load(Ordering::SeqCst) == SAVED)
    }

    pub fn cancel(self) {
        std::thread::spawn(move || {
            let (path, _) = self.stop();
            let _ = std::fs::remove_file(path);
        });
    }

    /// Stops the camera and makes the square file that Telegram wants.
    pub fn finish(self) -> tokio::sync::oneshot::Receiver<Result<PathBuf, String>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let (path, saved) = self.stop();
            let to = path.with_extension("mp4");
            let result = if saved { crop(&path, &to) } else { Err("Камера ничего не записала".into()) };
            let _ = std::fs::remove_file(path);
            let _ = tx.send(result.map(|()| to));
        });
        rx
    }
}

/// Cuts the middle square out of a video. Waits until it is done, so not for the main thread.
#[allow(deprecated)]
pub fn crop(from: &Path, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(to);
    // SAFETY: the objects are used only here; the block outlives the export because the export copies it.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url(from), None);
        let track = AVMediaTypeVideo.and_then(|t| asset.tracksWithMediaType(t).firstObject()).ok_or("В записи нет видео")?;
        let size = track.naturalSize();
        let scale = SIDE as f64 / size.width.min(size.height).max(1.);
        let layer = AVMutableVideoCompositionLayerInstruction::videoCompositionLayerInstructionWithAssetTrack(&track);
        let middle = CGAffineTransform {
            a: scale,
            b: 0.,
            c: 0.,
            d: scale,
            tx: (SIDE as f64 - size.width * scale) / 2.,
            ty: (SIDE as f64 - size.height * scale) / 2.,
        };
        layer.setTransform_atTime(middle, kCMTimeZero);
        let part = AVMutableVideoCompositionInstruction::videoCompositionInstruction();
        part.setTimeRange(CMTimeRange { start: kCMTimeZero, duration: asset.duration() });
        part.setLayerInstructions(&NSArray::from_slice(&[&**layer]));
        let whole = AVMutableVideoComposition::videoComposition();
        whole.setRenderSize(CGSize { width: SIDE as f64, height: SIDE as f64 });
        whole.setFrameDuration(CMTime::new(1, 30));
        let part: &ProtocolObject<dyn AVVideoCompositionInstructionProtocol> = ProtocolObject::from_ref(&**part);
        whole.setInstructions(&NSArray::from_slice(&[part]));

        let export = AVAssetExportSession::exportSessionWithAsset_presetName(&asset, AVAssetExportPreset640x480).ok_or("Не удалось сжать видео")?;
        export.setVideoComposition(Some(&whole));
        export.setOutputURL(Some(&url(to)));
        export.setOutputFileType(AVFileTypeMPEG4);
        export.setShouldOptimizeForNetworkUse(true);
        let (tx, rx) = std::sync::mpsc::channel();
        export.exportAsynchronouslyWithCompletionHandler(&block2::RcBlock::new(move || {
            let _ = tx.send(());
        }));
        let _ = rx.recv_timeout(Duration::from_secs(60));
        if export.status() == AVAssetExportSessionStatus::Completed {
            return Ok(());
        }
        Err(export.error().map_or("Не удалось сжать видео".into(), |e| e.localizedDescription().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::{SIDE, crop};
    use crate::media::probe;

    /// `STRIZH_VIDEO=file cargo test makes_a_square -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn makes_a_square() {
        let from = std::path::PathBuf::from(std::env::var("STRIZH_VIDEO").unwrap());
        let to = from.with_extension("round.mp4");
        let start = std::time::Instant::now();
        crop(&from, &to).unwrap();
        let ((_, _, was), (w, h, secs)) = (probe(&from).unwrap(), probe(&to).unwrap());
        println!("{w}x{h}, {secs:.1} s in {:?}, {} KB", start.elapsed(), std::fs::metadata(&to).unwrap().len() / 1024);
        assert_eq!((w, h), (SIDE, SIDE));
        assert!((was - secs).abs() < 0.2);
    }
}
