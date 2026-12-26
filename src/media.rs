//! Sound and moving pictures through the frameworks of macOS.

use gpui_kit::RenderImage;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_av_foundation::{AVAsset, AVMediaTypeVideo, AVPlayer, AVPlayerItem, AVPlayerItemVideoOutput, AVURLAsset};
use objc2_avf_audio::{AVAudioFile, AVAudioPCMBuffer, AVAudioPlayer, AVAudioRecorder};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_core_video::*;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

pub fn settings(pairs: &[(&str, f64)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<_> = pairs.iter().map(|(k, _)| NSString::from_str(k)).collect();
    let values: Vec<Retained<AnyObject>> = pairs.iter().map(|(_, v)| NSNumber::new_f64(*v).into()).collect();
    NSDictionary::from_retained_objects(&keys.iter().map(|k| &**k).collect::<Vec<_>>(), &values)
}

pub fn seconds(t: CMTime) -> f64 {
    if t.timescale > 0 { t.value as f64 / t.timescale as f64 } else { 0. }
}

/// A video that is decoded right at the size it is shown.
pub struct Video {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    pub frame: Option<Arc<RenderImage>>,
    pub looped: bool,
    pub paused: bool,
    /// Set whenever the video is drawn; what is no longer drawn is stopped.
    pub seen: std::time::Instant,
}

impl Video {
    pub fn open(path: &Path, w: u32, h: u32, looped: bool) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let attrs = settings(&[
            ("PixelFormatType", kCVPixelFormatType_32BGRA as f64),
            ("Width", (w.max(2) & !1) as f64),
            ("Height", (h.max(2) & !1) as f64),
        ]);
        // SAFETY: plain calls on the main thread; the dictionary holds only numbers under CoreVideo's own keys.
        unsafe {
            let item = AVPlayerItem::playerItemWithURL(&url(path), mtm);
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(AVPlayerItemVideoOutput::alloc(), Some(&attrs));
            item.addOutput(&output);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            player.setMuted(looped);
            player.play();
            Some(Self { player, item, output, frame: None, looped, paused: false, seen: std::time::Instant::now() })
        }
    }

    pub fn toggle(&mut self) {
        self.paused = !self.paused;
        // SAFETY: called from the window, which lives on the main thread.
        unsafe {
            if self.paused { self.player.pause() } else { self.player.play() }
        }
    }

    /// Takes the next picture. Returns the one it replaced and whether the video is over.
    pub fn tick(&mut self) -> (Option<Arc<RenderImage>>, bool) {
        // SAFETY: main thread; the pixel buffer stays locked while its bytes are copied.
        unsafe {
            let (now, total) = (self.player.currentTime(), seconds(self.item.duration()));
            if total > 0. && seconds(now) >= total - 0.04 {
                if !self.looped {
                    return (None, true);
                }
                self.player.seekToTime(kCMTimeZero);
                self.player.play();
            }
            if !self.output.hasNewPixelBufferForItemTime(now) {
                return (None, false);
            }
            let Some(buffer) = self.output.copyPixelBufferForItemTime_itemTimeForDisplay(now, std::ptr::null_mut()) else {
                return (None, false);
            };
            if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return (None, false);
            }
            let (w, h, stride) = (CVPixelBufferGetWidth(&buffer), CVPixelBufferGetHeight(&buffer), CVPixelBufferGetBytesPerRow(&buffer));
            let base = CVPixelBufferGetBaseAddress(&buffer) as *const u8;
            let mut bytes = Vec::with_capacity(w * h * 4);
            if !base.is_null() {
                for y in 0..h {
                    bytes.extend_from_slice(std::slice::from_raw_parts(base.add(y * stride), w * 4));
                }
            }
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly);
            // The window wants BGRA under the name of RGBA, which is just what we have.
            match image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                Some(image) => (self.frame.replace(Arc::new(RenderImage::new(vec![image::Frame::new(image)]))), false),
                None => (None, false),
            }
        }
    }

    pub fn left(&self) -> f64 {
        // SAFETY: main thread, plain getters.
        unsafe { (seconds(self.item.duration()) - seconds(self.player.currentTime())).max(0.) }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: videos are owned by the window and dropped on the main thread.
        unsafe { self.player.pause() }
    }
}

pub struct Sound {
    player: Retained<AVAudioPlayer>,
    pub doc: i64,
}

fn player(path: &Path) -> Option<Retained<AVAudioPlayer>> {
    // SAFETY: plain calls, the file is only read.
    let player = unsafe { AVAudioPlayer::initWithContentsOfURL_error(AVAudioPlayer::alloc(), &url(path)) }.ok()?;
    unsafe { player.prepareToPlay() }.then_some(player)
}

/// Decodes any sound the system can read into a plain 16-bit WAV.
fn unpack(from: &Path, to: &Path) -> Option<()> {
    const STEP: u32 = 48_000;
    // SAFETY: the buffer lives as long as the calls that fill and read it.
    unsafe {
        let input = AVAudioFile::initForReading_error(AVAudioFile::alloc(), &url(from)).ok()?;
        let format = input.processingFormat();
        let channels = format.channelCount() as f64;
        let settings = settings(&[
            ("AVFormatIDKey", u32::from_be_bytes(*b"lpcm") as f64),
            ("AVSampleRateKey", format.sampleRate()),
            ("AVNumberOfChannelsKey", channels),
            ("AVLinearPCMBitDepthKey", 16.),
        ]);
        let output = AVAudioFile::initForWriting_settings_error(AVAudioFile::alloc(), &url(to), &settings).ok()?;
        let buffer = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), &format, STEP)?;
        while input.framePosition() < input.length() {
            input.readIntoBuffer_error(&buffer).ok()?;
            if buffer.frameLength() == 0 {
                break;
            }
            output.writeFromBuffer_error(&buffer).ok()?;
        }
    }
    Some(())
}

impl Sound {
    pub fn play(path: &Path, doc: i64) -> Option<Self> {
        let player = player(path).or_else(|| {
            // macOS reads Ogg, which is what voice messages are, but does not play it: unpack first.
            let wav = std::env::temp_dir().join(format!("strizh-{}-{doc}.wav", std::process::id()));
            let player = unpack(path, &wav).and_then(|()| player(&wav));
            let _ = std::fs::remove_file(&wav); // the player keeps it open
            player
        })?;
        // SAFETY: a plain call.
        unsafe { player.play() }.then_some(Self { player, doc })
    }

    pub fn playing(&self) -> bool {
        unsafe { self.player.isPlaying() }
    }

    pub fn toggle(&self) {
        unsafe {
            if self.playing() {
                self.player.pause();
            } else {
                self.player.play();
            }
        }
    }

    pub fn progress(&self) -> f32 {
        unsafe { (self.player.currentTime() / self.player.duration().max(0.01)) as f32 }
    }

    pub fn over(&self, paused: bool) -> bool {
        !paused && !self.playing()
    }
}

pub struct Recorder {
    recorder: Retained<AVAudioRecorder>,
    path: PathBuf,
    levels: Vec<u8>,
}

impl Recorder {
    pub fn start(path: PathBuf) -> Option<Self> {
        let _ = std::fs::remove_file(&path);
        let opts = settings(&[
            ("AVFormatIDKey", u32::from_be_bytes(*b"opus") as f64),
            ("AVSampleRateKey", 48000.),
            ("AVNumberOfChannelsKey", 1.),
            ("AVEncoderBitRateKey", 32000.),
        ]);
        // SAFETY: the dictionary holds numbers under the keys AVAudioRecorder documents.
        unsafe {
            let recorder = AVAudioRecorder::initWithURL_settings_error(AVAudioRecorder::alloc(), &url(&path), &opts).ok()?;
            recorder.setMeteringEnabled(true);
            recorder.record().then_some(Self { recorder, path, levels: vec![] })
        }
    }

    /// Called ten times a second.
    pub fn tick(&mut self) {
        let db = unsafe {
            self.recorder.updateMeters();
            self.recorder.averagePowerForChannel(0)
        };
        self.levels.push((((db + 50.) / 45.).clamp(0., 1.) * 31.) as u8);
    }

    pub fn seconds(&self) -> usize {
        self.levels.len() / 10
    }

    /// The voice message as Telegram wants it, and its waveform.
    pub fn finish(self) -> std::io::Result<(PathBuf, Vec<u8>)> {
        unsafe { self.recorder.stop() };
        let caf = std::fs::read(&self.path)?;
        let _ = std::fs::remove_file(&self.path);
        let ogg = caf_to_ogg(&caf).ok_or_else(|| std::io::Error::other("empty recording"))?;
        let path = self.path.with_extension("ogg");
        std::fs::write(&path, ogg)?;
        Ok((path, pack_wave(&shrink(&self.levels, 100))))
    }

    pub fn cancel(self) {
        unsafe { self.recorder.stop() };
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Width, height and length of a video file.
pub fn probe(path: &Path) -> Option<(i32, i32, f64)> {
    // SAFETY: plain getters on an asset nobody else sees.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&url(path), None);
        let asset: &AVAsset = &asset;
        #[allow(deprecated)]
        let track = asset.tracksWithMediaType(AVMediaTypeVideo?).firstObject()?;
        #[allow(deprecated)]
        let (size, turn) = (track.naturalSize(), track.preferredTransform());
        let (w, h) = (size.width * turn.a + size.height * turn.c, size.width * turn.b + size.height * turn.d);
        Some((w.abs() as i32, h.abs() as i32, seconds(asset.duration())))
    }
}

/// `n` loudest values, evenly spread.
pub fn shrink(levels: &[u8], n: usize) -> Vec<u8> {
    if levels.is_empty() {
        return vec![];
    }
    (0..n)
        .map(|i| {
            let from = (i * levels.len() / n).min(levels.len() - 1);
            let to = ((i + 1) * levels.len() / n).max(from + 1);
            *levels[from..to].iter().max().unwrap()
        })
        .collect()
}

/// Telegram keeps waveforms as five-bit numbers, lowest bits first.
pub fn pack_wave(levels: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; (levels.len() * 5).div_ceil(8)];
    for (i, level) in levels.iter().enumerate() {
        let (byte, shift) = (i * 5 / 8, i * 5 % 8);
        let v = ((*level & 31) as u16) << shift;
        out[byte] |= v as u8;
        if shift > 3 {
            out[byte + 1] |= (v >> 8) as u8;
        }
    }
    out
}

pub fn unpack_wave(bytes: &[u8]) -> Vec<u8> {
    (0..bytes.len() * 8 / 5)
        .map(|i| {
            let (byte, shift) = (i * 5 / 8, i * 5 % 8);
            let next = bytes.get(byte + 1).copied().unwrap_or(0) as u16;
            ((bytes[byte] as u16 | next << 8) >> shift) as u8 & 31
        })
        .collect()
}

/// macOS records Opus only into its own container. The sound stays as it is, only the wrapping changes.
fn caf_to_ogg(caf: &[u8]) -> Option<Vec<u8>> {
    let be = |b: &[u8]| b.iter().fold(0u64, |a, x| a << 8 | *x as u64);
    let (mut at, mut sizes, mut skip, mut data) = (8, vec![], 312u16, None);
    while let Some(head) = caf.get(at..at + 12) {
        let len = be(&head[4..]);
        let end = if len == u64::MAX { caf.len() } else { (at + 12).checked_add(len as usize)?.min(caf.len()) };
        let body = caf.get(at + 12..end)?;
        match &head[..4] {
            b"pakt" => {
                skip = be(body.get(16..20)?) as u16;
                let mut size = 0usize;
                for b in body.get(24..)? {
                    size = size << 7 | (b & 127) as usize;
                    if b & 128 == 0 {
                        sizes.push(size);
                        size = 0;
                    }
                }
                sizes.truncate(be(&body[..8]) as usize);
            }
            b"data" => data = body.get(4..),
            _ => {}
        }
        at = end;
    }
    let mut data = data?;
    if sizes.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(caf.len() + 4096);
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend(skip.to_le_bytes());
    head.extend(48000u32.to_le_bytes());
    head.extend([0, 0, 0]);
    page(&mut out, 0, 2, 0, &[&head]);
    page(&mut out, 1, 0, 0, &[b"OpusTags\x06\0\0\0Strizh\0\0\0\0"]);
    let (mut number, mut samples) = (2, 0);
    let count = sizes.len();
    for (n, group) in sizes.chunks(50).enumerate() {
        let mut packets = vec![];
        for size in group {
            let (packet, rest) = data.split_at_checked(*size)?;
            packets.push(packet);
            data = rest;
        }
        samples += group.len() as u64 * 960;
        let last = (n + 1) * 50 >= count;
        page(&mut out, number, if last { 4 } else { 0 }, samples, &packets);
        number += 1;
    }
    Some(out)
}

fn page(out: &mut Vec<u8>, number: u32, flags: u8, samples: u64, packets: &[&[u8]]) {
    let start = out.len();
    out.extend(b"OggS\0");
    out.push(flags);
    out.extend(samples.to_le_bytes());
    out.extend(0x5354525au32.to_le_bytes());
    out.extend(number.to_le_bytes());
    out.extend([0; 4]);
    let lacing: Vec<u8> = packets
        .iter()
        .flat_map(|p| std::iter::repeat_n(255, p.len() / 255).chain([(p.len() % 255) as u8]))
        .collect();
    debug_assert!(lacing.len() <= 255);
    out.push(lacing.len() as u8);
    out.extend(lacing);
    packets.iter().for_each(|p| out.extend(*p));
    let mut crc = 0u32;
    for b in &out[start..] {
        crc ^= (*b as u32) << 24;
        for _ in 0..8 {
            crc = if crc >> 31 == 1 { crc << 1 ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_survives_packing() {
        let levels: Vec<u8> = (0..100).map(|i| (i * 7 % 32) as u8).collect();
        assert_eq!(unpack_wave(&pack_wave(&levels))[..100], levels[..]);
        assert_eq!(shrink(&[1, 9, 2, 3], 2), vec![9, 3]);
        assert_eq!(shrink(&[4], 3), vec![4, 4, 4]);
        assert!(shrink(&[], 3).is_empty());
    }

    /// `STRIZH_SOUND=file cargo test long_sound -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn long_sound() {
        let start = std::time::Instant::now();
        let to = std::env::temp_dir().join("strizh-long.wav");
        unpack(Path::new(&std::env::var("STRIZH_SOUND").unwrap()), &to).unwrap();
        println!("{:?}, {:.0} s", start.elapsed(), unsafe { player(&to).unwrap().duration() });
        std::fs::remove_file(to).unwrap();
    }

    /// Makes a recording file the way the recorder does, and lets macOS play the result.
    #[test]
    fn voice_is_playable_after_rewrapping() {
        let dir = std::env::temp_dir().join(format!("strizh-voice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (wav, caf, ogg) = (dir.join("a.wav"), dir.join("a.caf"), dir.join("a.ogg"));
        let samples: Vec<u8> = (0..48000 * 3).flat_map(|i| (((i as f32 * 0.06).sin() * 9000.) as i16).to_le_bytes()).collect();
        let mut file = b"RIFF".to_vec();
        file.extend((36 + samples.len() as u32).to_le_bytes());
        file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        file.extend(48000u32.to_le_bytes());
        file.extend(96000u32.to_le_bytes());
        file.extend(b"\x02\0\x10\0data");
        file.extend((samples.len() as u32).to_le_bytes());
        file.extend(samples);
        std::fs::write(&wav, file).unwrap();
        let ok = std::process::Command::new("afconvert").args(["-f", "caff", "-d", "opus@48000", "-c", "1"]).arg(&wav).arg(&caf).status();
        assert!(ok.unwrap().success());
        std::fs::write(&ogg, caf_to_ogg(&std::fs::read(&caf).unwrap()).unwrap()).unwrap();
        // Reading is not enough: the player has to agree to play it.
        let start = std::time::Instant::now();
        unpack(&ogg, &wav).unwrap();
        println!("unpacked in {:?}", start.elapsed());
        let player = player(&wav).unwrap();
        let length = unsafe { player.duration() };
        std::fs::copy(&ogg, std::env::temp_dir().join("strizh-voice.ogg")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert!((length - 3.).abs() < 0.1, "{length}");
    }
}
