//! Animated stickers: drawings (.tgs) and small videos with transparency (.webm).
//! Each one is drawn on its own thread, a few frames ahead of the window.

use crate::media::settings;
use gpui_kit::RenderImage;
use objc2_core_foundation::{CFData, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_video_toolbox::*;
use std::ffi::c_void;
use std::io::Read;
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

const VP9: u32 = u32::from_be_bytes(*b"vp09");
/// Stickers are small; anything bigger than this was not made as one.
const MOST: u64 = 8 << 20;
const SIDE: u32 = 1024;

type Shown = (Duration, Vec<u8>, u32, u32);

pub struct Motion {
    frames: Receiver<Shown>,
    pub frame: Option<Arc<RenderImage>>,
    due: Instant,
    pub seen: Instant,
}

impl Motion {
    /// `side` is the longer side in pixels.
    pub fn open(path: &Path, side: u32) -> Option<Self> {
        let (tx, frames) = sync_channel(2);
        let path = path.to_path_buf();
        let job = move || match path.extension().and_then(|e| e.to_str()) {
            Some("tgs") => drawing(&path, side, &tx),
            Some("webm") => clip(&path, side, &tx),
            _ => None,
        };
        std::thread::Builder::new().name("sticker".into()).stack_size(4 << 20).spawn(job).ok()?;
        let now = Instant::now();
        Some(Self { frames, frame: None, due: now, seen: now })
    }

    /// Takes the next picture when its time has come. Returns the one it replaced and whether something changed.
    pub fn tick(&mut self) -> (Option<Arc<RenderImage>>, bool) {
        let now = Instant::now();
        if now < self.due {
            return (None, false);
        }
        let Ok((hold, bytes, w, h)) = self.frames.try_recv() else { return (None, false) };
        // After a pause it goes on from here and does not hurry to catch up.
        self.due = if now - self.due > Duration::from_millis(200) { now + hold } else { self.due + hold };
        let Some(image) = image::RgbaImage::from_raw(w, h, bytes) else { return (None, false) };
        (self.frame.replace(Arc::new(RenderImage::new(vec![image::Frame::new(image)]))), true)
    }
}

/// `None` also means that nobody looks any more: the window has dropped the other end.
fn drawing(path: &Path, side: u32, tx: &SyncSender<Shown>) -> Option<()> {
    let mut json = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).ok()?).take(MOST).read_to_string(&mut json).ok()?;
    let a = rasterlottie::Animation::from_json_str(&json).ok()?;
    if a.width == 0 || a.height == 0 || a.width > SIDE || a.height > SIDE {
        return None;
    }
    let (from, to) = (a.in_point, a.out_point);
    let rate = a.frame_rate;
    if !(rate > 0. && rate <= 120. && to > from && to - from < 3600.) {
        return None;
    }
    let step = (rate / 30.).max(1.);
    let hold = Duration::from_secs_f32(step / rate);
    let mut config = rasterlottie::RenderConfig::default();
    config.scale = side as f32 / a.width.max(a.height) as f32;
    let ready = rasterlottie::Renderer::default().prepare(&a).ok()?;
    let count = ((to - from) / step).ceil().max(1.) as u32;
    loop {
        for n in 0..count {
            let mut f = ready.render_frame(from + n as f32 * step, config).ok()?;
            for p in f.pixels.chunks_exact_mut(4) {
                p.swap(0, 2);
                // It is drawn with colours multiplied by the transparency, the window wants them plain.
                let a = p[3] as u32;
                if a != 0 && a != 255 {
                    p[..3].iter_mut().for_each(|c| *c = (*c as u32 * 255 / a).min(255) as u8);
                }
            }
            tx.send((hold, f.pixels, f.width, f.height)).ok()?;
        }
    }
}

// ----------------------------------------------------------------- .webm

struct Packet {
    ms: u64,
    color: Vec<u8>,
    alpha: Option<Vec<u8>>,
}

/// One element of Matroska: its number, its contents and what follows it.
fn element(b: &[u8]) -> Option<(u32, &[u8], &[u8])> {
    let first = *b.first()?;
    let n = first.leading_zeros() as usize + 1;
    if n > 4 || b.len() < n {
        return None;
    }
    let id = b[..n].iter().fold(0u32, |v, x| v << 8 | *x as u32);
    let (size, rest) = number(&b[n..])?;
    let size = size.map_or(rest.len(), |s| (s as usize).min(rest.len()));
    Some((id, &rest[..size], &rest[size..]))
}

/// The size of an element; `None` inside means "until the end".
fn number(b: &[u8]) -> Option<(Option<u64>, &[u8])> {
    let first = *b.first()?;
    let n = first.leading_zeros() as usize + 1;
    if n > 8 || b.len() < n {
        return None;
    }
    let value = b[1..n].iter().fold(first as u64 & ((1u64 << (8 - n)) - 1), |v, x| v << 8 | *x as u64);
    Some(((value != (1u64 << (7 * n)) - 1).then_some(value), &b[n..]))
}

fn children(mut b: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, inside, rest) = element(b)?;
        b = rest;
        Some((id, inside))
    })
}

fn uint(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |v, x| v << 8 | *x as u64)
}

fn block(b: &[u8], cluster: u64) -> Option<Packet> {
    let (_, rest) = number(b)?;
    if rest.len() < 4 || rest[2] & 0x06 != 0 {
        return None; // several frames in one block do not happen in stickers
    }
    let at = i16::from_be_bytes([rest[0], rest[1]]) as i64;
    Some(Packet { ms: (cluster as i64 + at).max(0) as u64, color: rest[3..].to_vec(), alpha: None })
}

/// The only video track of the file: its size and its frames.
fn unpack(file: &[u8]) -> Option<(i32, i32, Vec<Packet>)> {
    let (mut w, mut h, mut packets) = (0, 0, vec![]);
    let segment = children(file).find(|(id, _)| *id == 0x18538067)?.1;
    for (id, part) in children(segment) {
        match id {
            0x1654AE6B => {
                let track = children(part).find(|(id, _)| *id == 0xAE)?.1;
                if !children(track).any(|(id, v)| id == 0x86 && v == b"V_VP9") {
                    return None;
                }
                for (id, v) in children(children(track).find(|(id, _)| *id == 0xE0)?.1) {
                    match id {
                        0xB0 => w = uint(v) as i32,
                        0xBA => h = uint(v) as i32,
                        _ => {}
                    }
                }
            }
            0x1F43B675 => {
                let mut start = 0;
                for (id, v) in children(part) {
                    match id {
                        0xE7 => start = uint(v),
                        0xA3 => packets.extend(block(v, start)),
                        0xA0 => {
                            let Some(mut p) = children(v).find(|(id, _)| *id == 0xA1).and_then(|(_, b)| block(b, start)) else { continue };
                            // Transparency is a second video hidden beside the first.
                            p.alpha = children(v)
                                .filter(|(id, _)| *id == 0x75A1)
                                .flat_map(|(_, a)| children(a))
                                .filter(|(id, _)| *id == 0xA6)
                                .flat_map(|(_, m)| children(m))
                                .find(|(id, _)| *id == 0xA5)
                                .map(|(_, a)| a.to_vec());
                            packets.push(p);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let fits = |v: i32| v > 0 && v <= SIDE as i32;
    (fits(w) && fits(h) && !packets.is_empty() && packets.len() < 1000).then_some((w, h, packets))
}

struct Decoder {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
}

unsafe extern "C-unwind" fn decoded(_: *mut c_void, out: *mut c_void, status: i32, _: VTDecodeInfoFlags, image: *mut CVImageBuffer, _: CMTime, _: CMTime) {
    if status != 0 || out.is_null() || image.is_null() {
        return;
    }
    // SAFETY: `out` is the vector that `decode` keeps alive until this has returned; the buffer is locked while it is copied.
    unsafe {
        let (out, buffer) = (&mut *(out as *mut Vec<u8>), &*image);
        if CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return;
        }
        let (w, h, stride) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer), CVPixelBufferGetBytesPerRow(buffer));
        let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
        if !base.is_null() {
            for y in 0..h {
                out.extend_from_slice(std::slice::from_raw_parts(base.add(y * stride), w * 4));
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
    }
}

impl Decoder {
    /// Gives pictures of `to` pixels from a video of `from` pixels.
    fn new(from: (i32, i32), to: (u32, u32)) -> Option<Self> {
        // SAFETY: every pointer is to a local that outlives the call, and what comes back is owned by us.
        unsafe {
            VTRegisterSupplementalVideoDecoderIfAvailable(VP9);
            // Profile 0, 8 bits, 4:2:0, the usual colours.
            let about = CFData::from_bytes(&[1, 0, 0, 0, 0, 31, 0x80, 1, 1, 1, 0, 0]);
            let (atom, atoms) = (CFString::from_static_str("vpcC"), CFString::from_static_str("SampleDescriptionExtensionAtoms"));
            let inner = CFDictionary::<CFString, CFType>::from_slices(&[&*atom], &[about.as_ref()]);
            let outer = CFDictionary::<CFString, CFType>::from_slices(&[&*atoms], &[inner.as_ref()]);
            let mut format: *const CMFormatDescription = null();
            let status = CMVideoFormatDescriptionCreate(None, VP9, from.0, from.1, Some(outer.as_opaque()), NonNull::from(&mut format));
            let format = CFRetained::from_raw(NonNull::new(format as *mut CMFormatDescription).filter(|_| status == 0)?);
            let attrs = settings(&[("PixelFormatType", kCVPixelFormatType_32BGRA as f64), ("Width", to.0 as f64), ("Height", to.1 as f64)]);
            let attrs = &*(&raw const *attrs as *const CFDictionary); // the same object under its other name
            let back = VTDecompressionOutputCallbackRecord { decompressionOutputCallback: Some(decoded), decompressionOutputRefCon: null_mut() };
            let mut session: *mut VTDecompressionSession = null_mut();
            let status = VTDecompressionSession::create(None, &format, None, Some(attrs), &back, NonNull::from(&mut session));
            let session = CFRetained::from_raw(NonNull::new(session).filter(|_| status == 0)?);
            Some(Self { session, format })
        }
    }

    fn decode(&self, data: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        // SAFETY: without the asynchronous flag the call returns after `decoded` is done with `out`; the data is copied into the block.
        unsafe {
            let mut block: *mut CMBlockBuffer = null_mut();
            let flag = kCMBlockBufferAssureMemoryNowFlag;
            let status = CMBlockBuffer::create_with_memory_block(None, null_mut(), data.len(), None, null(), 0, data.len(), flag, NonNull::from(&mut block));
            let block = CFRetained::from_raw(NonNull::new(block).filter(|_| status == 0)?);
            if CMBlockBuffer::replace_data_bytes(NonNull::new(data.as_ptr() as *mut c_void)?, &block, 0, data.len()) != 0 {
                return None;
            }
            let (mut sample, size): (*mut CMSampleBuffer, usize) = (null_mut(), data.len());
            let status = CMSampleBuffer::create_ready(None, Some(&block), Some(&self.format), 1, 0, null(), 1, &size, NonNull::from(&mut sample));
            let sample = CFRetained::from_raw(NonNull::new(sample).filter(|_| status == 0)?);
            let flags = VTDecodeFrameFlags(0);
            let status = self.session.decode_frame(&sample, flags, (&raw mut out).cast(), null_mut());
            self.session.wait_for_asynchronous_frames();
            (status == 0 && !out.is_empty()).then_some(out)
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: nobody uses the session after this.
        unsafe { self.session.invalidate() }
    }
}

fn clip(path: &Path, side: u32, tx: &SyncSender<Shown>) -> Option<()> {
    if std::fs::metadata(path).ok()?.len() > MOST {
        return None;
    }
    let (w, h, packets) = unpack(&std::fs::read(path).ok()?)?;
    let scale = side as f32 / w.max(h) as f32;
    let to = |v: i32| ((v as f32 * scale) as u32).max(2) & !1;
    let (tw, th) = (to(w), to(h));
    let (color, alpha) = (Decoder::new((w, h), (tw, th))?, Decoder::new((w, h), (tw, th))?);
    loop {
        for (n, p) in packets.iter().enumerate() {
            let Some(mut picture) = color.decode(&p.color) else {
                if n == 0 { return None } else { continue }
            };
            if let Some(mask) = p.alpha.as_ref().and_then(|a| alpha.decode(a)) {
                for (p, m) in picture.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                    p[3] = m[1];
                }
            }
            let hold = packets.get(n + 1).map_or(33, |next| next.ms.saturating_sub(p.ms)).clamp(16, 1000);
            tx.send((Duration::from_millis(hold), picture, tw, th)).ok()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// STRIZH_STICKER=file.webm or .tgs; saves the 20th picture beside it.
    #[test]
    #[ignore]
    fn draws_a_sticker() {
        let path = std::path::PathBuf::from(std::env::var("STRIZH_STICKER").unwrap());
        let m = Motion::open(&path, 360).unwrap();
        let start = Instant::now();
        let mut last = None;
        for _ in 0..120 {
            last = Some(m.frames.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        println!("{:?} for 120 frames", start.elapsed());
        let (_, mut bytes, w, h) = last.unwrap();
        bytes.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        assert!(bytes.chunks_exact(4).any(|p| p[3] == 0) && bytes.chunks_exact(4).any(|p| p[3] == 255));
        image::RgbaImage::from_raw(w, h, bytes).unwrap().save(path.with_extension("out.png")).unwrap();
    }

    #[test]
    fn broken_files_are_refused() {
        for n in 0..64usize {
            let junk: Vec<u8> = (0..n * 7).map(|i| (i * 37 + n) as u8).collect();
            assert!(unpack(&junk).is_none());
        }
        assert!(unpack(&[0x18, 0x53, 0x80, 0x67, 0xff, 0x1f, 0x43, 0xb6, 0x75, 0xff, 0xa3, 0x81]).is_none());
    }
}
