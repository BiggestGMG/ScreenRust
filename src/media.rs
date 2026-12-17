//! MP4 files through Windows Media Foundation: encode, stitch, trim, shrink, thumbnails.
use crate::{gfx::Bitmap, record::RATE};
use std::path::Path;
use windows::{
    Win32::Media::MediaFoundation::*,
    core::{GUID, HSTRING, PROPVARIANT, Result},
};
use windows_sys::Win32::{Graphics::Gdi::*, System::SystemInformation::GetLocalTime};

/// Media Foundation counts time in 100 ns units.
const SECOND: i64 = 10_000_000;
pub const AUDIO_BYTES: u32 = 12_000; // 96 kbit/s AAC
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const ANY: u32 = MF_SOURCE_READER_ANY_STREAM.0 as u32;
const END: u32 = MF_SOURCE_READERF_ENDOFSTREAM.0 as u32;

/// What a re-encode is for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    /// Same bit rate as the source (trimming).
    Same,
    /// Land under this many bytes.
    Fit(u64),
    /// Constant quality, so quiet scenes take little space: (quality 1-100, tallest picture).
    Quality(u32, u32),
    /// Like `Quality` but in HEVC, which needs an encoder on the graphics card.
    Hevc(u32),
}

/// Whether this PC's graphics card can encode HEVC.
pub fn has_hevc_encoder() -> bool {
    if startup().is_err() {
        return false;
    }
    let wanted = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_HEVC };
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        let listed = MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE, None, Some(&wanted), &mut found, &mut count,
        );
        if listed.is_ok() && !found.is_null() {
            for i in 0..count as usize {
                drop(std::ptr::read(found.add(i)));
            }
            windows::Win32::System::Com::CoTaskMemFree(Some(found as *const _));
        }
    }
    count > 0
}

#[derive(Clone, Copy)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

pub fn startup() -> Result<()> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // Without this, COM and Media Foundation objects shut down when the recording thread exits.
    ONCE.call_once(|| unsafe {
        let _ = windows::Win32::System::Com::CoIncrementMTAUsage();
    });
    // Reference counted by Windows; released when the process ends.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
}

/// "Roblox - Clip_2026-12-16_22-35-00-000.mp4"; `name` may be empty.
pub fn file_name(name: &str, kind: &str) -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    let prefix = if name.is_empty() { String::new() } else { format!("{name} - ") };
    format!(
        "{prefix}{kind}_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}-{:03}.mp4",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

fn pair(high: u32, low: u32) -> u64 {
    (high as u64) << 32 | low as u64
}

fn media_type(major: &GUID, subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        Ok(t)
    }
}

pub fn video_type(subtype: &GUID, f: Format) -> Result<IMFMediaType> {
    let t = media_type(&MFMediaType_Video, subtype)?;
    unsafe {
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(f.width, f.height))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(f.fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, 2)?; // progressive
        t.SetUINT32(&MF_MT_YUV_MATRIX, 1)?; // BT.709
    }
    Ok(t)
}

pub fn audio_type(subtype: &GUID) -> Result<IMFMediaType> {
    let t = media_type(&MFMediaType_Audio, subtype)?;
    unsafe {
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
    }
    Ok(t)
}

pub fn sample(bytes: &[u8], time: i64, duration: i64) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
        let mut data = std::ptr::null_mut();
        buffer.Lock(&mut data, None, None)?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(bytes.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buffer)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(duration)?;
        Ok(s)
    }
}

pub fn attributes(set: &[GUID]) -> Result<IMFAttributes> {
    let mut a = None;
    unsafe {
        MFCreateAttributes(&mut a, set.len() as u32)?;
        let a = a.ok_or_else(windows::core::Error::empty)?;
        for key in set {
            a.SetUINT32(key, 1)?;
        }
        Ok(a)
    }
}

/// `live` input arrives in real time and must never block. File work is throttled
/// instead, or decoded frames pile up in memory faster than they are encoded.
pub fn sink(path: &Path, hardware: bool, live: bool) -> Result<IMFSinkWriter> {
    let mut keys = Vec::new();
    if live {
        keys.push(MF_SINK_WRITER_DISABLE_THROTTLING);
    }
    if hardware {
        keys.push(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS);
    }
    unsafe { MFCreateSinkWriterFromURL(&HSTRING::from(path.as_os_str()), None, &attributes(&keys)?) }
}

/// Encodes NV12 frames and 16-bit stereo sound into one H.264 + AAC MP4.
pub struct Writer {
    sink: IMFSinkWriter,
    audio: Option<u32>,
    video: u32,
    #[cfg_attr(not(test), allow(dead_code))] // used when tests write frames
    fps: u32,
}

// SAFETY: the sink writer is free-threaded, and `finish` takes the only handle with it.
unsafe impl Send for Writer {}

impl Writer {
    #[cfg(test)]
    pub fn create(path: &Path, f: Format, with_audio: bool, hardware: bool) -> Result<Writer> {
        Self::open(path, f, with_audio, hardware, true, &MFVideoFormat_H264, None)
    }

    /// `quality` switches the encoder from a fixed bit rate to constant quality.
    fn open(
        path: &Path, f: Format, with_audio: bool, hardware: bool, live: bool, codec: &GUID, quality: Option<u32>,
    ) -> Result<Writer> {
        let sink = sink(path, hardware, live)?;
        unsafe {
            let out = video_type(codec, f)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, f.bitrate)?;
            if *codec == MFVideoFormat_H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            let video = sink.AddStream(&out)?;
            let settings = match quality {
                Some(q) => {
                    // Offline work can afford the encoder's slowest, tightest settings.
                    let a = attributes(&[])?;
                    a.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
                    a.SetUINT32(&CODECAPI_AVEncCommonQuality, q)?;
                    a.SetUINT32(&CODECAPI_AVEncCommonQualityVsSpeed, 100)?;
                    a.SetUINT32(&CODECAPI_AVEncMPVGOPSize, f.fps * 4)?;
                    Some(a)
                }
                None => None,
            };
            sink.SetInputMediaType(video, &video_type(&MFVideoFormat_NV12, f)?, settings.as_ref())?;
            let audio = if with_audio {
                let out = audio_type(&MFAudioFormat_AAC)?;
                out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AUDIO_BYTES)?;
                let stream = sink.AddStream(&out)?;
                let input = audio_type(&MFAudioFormat_PCM)?;
                input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
                sink.SetInputMediaType(stream, &input, None)?;
                Some(stream)
            } else {
                None
            };
            sink.BeginWriting()?;
            Ok(Writer { sink, audio, video, fps: f.fps })
        }
    }

    #[cfg(test)]
    pub fn video(&self, nv12: &[u8], frame: u64) -> Result<()> {
        let length = SECOND / self.fps as i64;
        unsafe { self.sink.WriteSample(self.video, &sample(nv12, frame as i64 * length, length)?) }
    }

    /// `first` is the index of the first stereo sample.
    #[cfg(test)]
    pub fn audio(&self, pcm: &[i16], first: u64) -> Result<()> {
        let Some(stream) = self.audio else { return Ok(()) };
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        let time = |n: u64| n as i64 * SECOND / RATE as i64;
        let count = (pcm.len() / 2) as u64;
        unsafe { self.sink.WriteSample(stream, &sample(&bytes, time(first), time(count))?) }
    }

    pub fn finish(self) -> Result<()> {
        unsafe { self.sink.Finalize() }
    }
}

fn reader(path: &Path, convert: bool) -> Result<IMFSourceReader> {
    let attributes = if convert { Some(attributes(&[MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING])?) } else { None };
    unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), attributes.as_ref()) }
}

struct Read {
    stream: u32,
    flags: u32,
    time: i64,
    sample: Option<IMFSample>,
}

fn read(reader: &IMFSourceReader, stream: u32) -> Result<Read> {
    let mut r = Read { stream: 0, flags: 0, time: 0, sample: None };
    unsafe {
        reader.ReadSample(stream, 0, Some(&mut r.stream), Some(&mut r.flags), Some(&mut r.time), Some(&mut r.sample))?;
    }
    Ok(r)
}

/// Which reader stream is the picture. MP4 files can list sound first.
fn video_stream(reader: &IMFSourceReader) -> Result<u32> {
    for i in 0.. {
        let kind = unsafe { reader.GetNativeMediaType(i, 0)? };
        if unsafe { kind.GetGUID(&MF_MT_MAJOR_TYPE)? } == MFMediaType_Video {
            return Ok(i);
        }
    }
    Err(windows::core::Error::empty())
}

/// Call `frame` with every decoded picture (NV12, tightly packed) and its time.
pub fn decode_nv12(path: &Path, width: u32, height: u32, mut frame: impl FnMut(i64, &[u8]) -> Result<()>) -> Result<()> {
    let source = reader(path, false)?;
    unsafe {
        let wanted = media_type(&MFMediaType_Video, &MFVideoFormat_NV12)?;
        source.SetCurrentMediaType(VIDEO, None, &wanted)?;
    }
    let (w, h) = (width as usize, height as usize);
    let mut packed = vec![0u8; w * h * 3 / 2];
    loop {
        let r = read(&source, VIDEO)?;
        if let Some(sample) = r.sample {
            unsafe {
                // Decoders pad every row (and the rows of the picture) to a multiple of 16 or
                // more, and the media type does not say so. The buffer itself knows its pitch.
                let buffer = sample.GetBufferByIndex(0)?;
                let flat = windows::core::Interface::cast::<IMF2DBuffer>(&buffer)?;
                let (mut first, mut pitch) = (std::ptr::null_mut(), 0i32);
                flat.Lock2D(&mut first, &mut pitch)?;
                let stride = pitch.unsigned_abs() as usize;
                // The picture is padded to whole macroblocks; the colour rows start after the padding.
                let rows = h.next_multiple_of(16);
                let ok = pitch > 0 && stride >= w && stride * rows * 3 / 2 <= buffer.GetMaxLength()? as usize;
                if ok {
                    let all = std::slice::from_raw_parts(first, stride * rows * 3 / 2);
                    for y in 0..h {
                        packed[y * w..][..w].copy_from_slice(&all[y * stride..][..w]);
                    }
                    // The colour rows follow all the (padded) brightness rows.
                    for y in 0..h / 2 {
                        packed[w * h + y * w..][..w].copy_from_slice(&all[stride * rows + y * stride..][..w]);
                    }
                }
                flat.Unlock2D()?;
                if !ok {
                    return Err(windows::core::Error::empty());
                }
            }
            frame(r.time, &packed)?;
        }
        if r.flags & END != 0 {
            return Ok(());
        }
    }
}

/// Length in seconds.
pub fn duration(path: &Path) -> Result<f64> {
    let reader = reader(path, false)?;
    let value: PROPVARIANT =
        unsafe { reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)? };
    let ticks = i64::try_from(&value)?;
    Ok(ticks as f64 / SECOND as f64)
}

fn seek(reader: &IMFSourceReader, seconds: f64) -> Result<()> {
    let position = PROPVARIANT::from((seconds.max(0.0) * SECOND as f64) as i64);
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &position) }
}

/// Bits per second for video so a clip of `seconds` lands under `bytes`.
pub fn bitrate_for(bytes: u64, seconds: f64) -> u32 {
    let total = bytes as f64 * 8.0 * 0.92 / seconds.max(0.1); // leave room for the container
    (total - AUDIO_BYTES as f64 * 8.0).clamp(150_000.0, 8_000_000.0) as u32
}

/// Re-encode `from..to` seconds of a clip.
pub fn export(input: &Path, out: &Path, from: f64, to: f64, target: Target) -> Result<()> {
    export_ranges(input, out, &[(from, to)], target)
}

/// Re-encode several pieces of a clip, one after the other, into one file.
pub fn export_ranges(input: &Path, out: &Path, ranges: &[(f64, f64)], target: Target) -> Result<()> {
    // The graphics card does it with a tenth of the CPU time; if it refuses, the CPU will not.
    transcode(input, out, ranges, target, true).or_else(|_| transcode(input, out, ranges, target, false))
}

/// Wait while the encoder is far behind, so decoded frames do not pile up in memory.
/// Bounded, so a stalled encoder ends in an error rather than a hang.
fn catch_up(writer: &Writer) {
    for _ in 0..500 {
        let mut stats = MF_SINK_WRITER_STATISTICS { cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32, ..Default::default() };
        let behind = unsafe { writer.sink.GetStatistics(writer.video, &mut stats) }
            .map(|()| stats.qwNumSamplesReceived.saturating_sub(stats.qwNumSamplesEncoded));
        if !behind.is_ok_and(|n| n > 30) {
            return;
        }
        unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
    }
}

fn transcode(input: &Path, out: &Path, ranges: &[(f64, f64)], target: Target, hardware: bool) -> Result<()> {
    let source = reader(input, true)?;
    let (native, has_audio) = unsafe {
        (source.GetNativeMediaType(VIDEO, 0)?, source.GetNativeMediaType(AUDIO, 0).is_ok())
    };
    let (size, rate) = unsafe { (native.GetUINT64(&MF_MT_FRAME_SIZE)?, native.GetUINT64(&MF_MT_FRAME_RATE)?) };
    let (mut width, mut height) = ((size >> 32) as u32, size as u32);
    let mut fps = (((rate >> 32) as f64 / (rate as u32).max(1) as f64).round() as u32).clamp(1, 60);
    let original = unsafe { native.GetUINT32(&MF_MT_AVG_BITRATE).unwrap_or(4_000_000) };
    let bitrate = match target {
        Target::Fit(bytes) => bitrate_for(bytes, ranges.iter().map(|r| r.1 - r.0).sum()),
        _ => original,
    };
    // Too few bits for the size looks worse than a smaller, sharper picture.
    let limit = match target {
        Target::Fit(_) => match bitrate {
            0..700_000 => 360,
            700_000..1_800_000 => 480,
            1_800_000..4_000_000 => 720,
            _ => 1080,
        },
        Target::Quality(_, tallest) => tallest,
        _ => height,
    };
    (width, height) = crate::record::output_size(width, height, limit);
    if matches!(target, Target::Fit(_)) {
        fps = fps.min(30);
    }
    let format = Format { width, height, fps, bitrate };
    unsafe {
        let video = media_type(&MFMediaType_Video, &MFVideoFormat_NV12)?;
        video.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        video.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
        source.SetCurrentMediaType(VIDEO, None, &video)?;
        if has_audio {
            source.SetCurrentMediaType(AUDIO, None, &audio_type(&MFAudioFormat_PCM)?)?;
        }
    }
    let writer = match target {
        // The CPU encoder packs tighter at a constant quality.
        Target::Quality(q, _) => Writer::open(out, format, has_audio, false, true, &MFVideoFormat_H264, Some(q))?,
        Target::Hevc(q) => Writer::open(out, format, has_audio, true, true, &MFVideoFormat_HEVC, Some(q))?,
        // Trimming and fitting use the graphics card (about a tenth of the CPU time),
        // unless recording is using its encoder.
        // Recording uses one encoder session, which leaves the card's second one free.
        _ => Writer::open(out, format, has_audio, hardware, true, &MFVideoFormat_H264, None)?,
    };
    let picture = video_stream(&source)?;
    let mut offset = 0i64; // where the next piece begins in the new file
    for &(from, to) in ranges {
        unsafe {
            source.SetStreamSelection(VIDEO, true)?;
            if has_audio {
                source.SetStreamSelection(AUDIO, true)?;
            }
        }
        seek(&source, from)?;
        let start = (from * SECOND as f64) as i64;
        let end = (to * SECOND as f64) as i64;
        let mut open = 1 + has_audio as usize;
        let mut finished = [false; 2];
        while open > 0 {
            let r = read(&source, ANY)?;
            let index = r.stream as usize;
            if index >= 2 || finished[index] {
                continue;
            }
            if r.flags & END != 0 || r.time >= end {
                finished[index] = true;
                open -= 1;
                unsafe {
                    source.SetStreamSelection(r.stream, false)?;
                }
                continue;
            }
            let Some(decoded) = r.sample else { continue };
            if r.time < start {
                continue;
            }
            unsafe {
                // A copy in a fresh sample: decoded ones carry their old timestamps along in
                // attributes, and their buffers go back to the decoder.
                let buffer = decoded.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                let fresh = sample(std::slice::from_raw_parts(data, len as usize), offset + r.time - start, decoded.GetSampleDuration()?);
                buffer.Unlock()?;
                let fresh = fresh?;
                if r.stream == picture {
                    catch_up(&writer);
                }
                let target = if r.stream == picture { Some(writer.video) } else { writer.audio };
                if let Some(target) = target {
                    writer.sink.WriteSample(target, &fresh)?;
                }
            }
        }
        offset += end - start;
    }
    writer.finish()
}

/// Width and height of the picture.
pub fn size(path: &Path) -> Result<(u32, u32)> {
    let kind = unsafe { reader(path, false)?.GetNativeMediaType(VIDEO, 0)? };
    let packed = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE)? };
    Ok(((packed >> 32) as u32, packed as u32))
}

/// Largest size with `from`'s shape that fits in `into`, never zero.
pub fn fit(from: (u32, u32), into: (i32, i32)) -> (i32, i32) {
    let k = (into.0 as f64 / from.0.max(1) as f64).min(into.1 as f64 / from.1.max(1) as f64);
    (((from.0 as f64 * k) as i32).max(2), ((from.1 as f64 * k) as i32).max(2))
}

/// The frame at `seconds`, in the video's own shape, centred on black in `width` x `height`.
pub fn thumbnail(path: &Path, seconds: f64, width: i32, height: i32) -> Result<Bitmap> {
    let (w, h) = fit(size(path).unwrap_or((16, 9)), (width, height));
    let picture = stretched(path, seconds, w, h)?;
    if (w, h) == (width, height) {
        return Ok(picture);
    }
    let out = Bitmap::new(width, height);
    out.draw(|dc| unsafe {
        windows_sys::Win32::Graphics::Gdi::PatBlt(dc, 0, 0, width, height, windows_sys::Win32::Graphics::Gdi::BLACKNESS);
        picture.blit_to(dc, (width - w) / 2, (height - h) / 2, windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h });
    });
    Ok(out)
}

/// The frame at `seconds`, scaled to exactly `width` x `height`.
fn stretched(path: &Path, seconds: f64, width: i32, height: i32) -> Result<Bitmap> {
    let source = reader(path, true)?;
    let stride = unsafe {
        let video = media_type(&MFMediaType_Video, &MFVideoFormat_RGB32)?;
        video.SetUINT64(&MF_MT_FRAME_SIZE, pair(width as u32, height as u32))?;
        source.SetCurrentMediaType(VIDEO, None, &video)?;
        source.GetCurrentMediaType(VIDEO)?.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(width * 4, |s| s as i32)
    };
    seek(&source, seconds)?;
    // Seeking lands on an earlier keyframe, so decode forward to the wanted moment.
    let mut found = None;
    loop {
        let r = read(&source, VIDEO)?;
        if let Some(s) = r.sample {
            found = Some(s);
        }
        if r.flags & END != 0 || (found.is_some() && r.time >= (seconds * SECOND as f64) as i64) {
            break;
        }
    }
    let sample = found.ok_or_else(windows::core::Error::empty)?;
    let out = Bitmap::new(width, height);
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut len))?;
        if len as i64 >= width as i64 * height as i64 * 4 {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = if stride < 0 { height } else { -height };
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let dc = GetDC(std::ptr::null_mut());
            SetDIBits(dc, out.h, 0, height as u32, data.cast(), &info, DIB_RGB_COLORS);
            ReleaseDC(std::ptr::null_mut(), dc);
        }
        buffer.Unlock()?;
    }
    Ok(out)
}

#[cfg(test)]
mod decode_tests {
    use super::*;

    #[test]
    fn pieces_join_into_one_file() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let (a, b) = {
            let id = std::process::id();
            (std::env::temp_dir().join(format!("screenrust-cut-in-{id}.mp4")), std::env::temp_dir().join(format!("screenrust-cut-out-{id}.mp4")))
        };
        let writer = Writer::create(&a, f, false, false).unwrap();
        let grey = vec![150u8; 320 * 192 * 3 / 2];
        for i in 0..180 {
            writer.video(&grey, i).unwrap(); // six seconds
        }
        writer.finish().unwrap();
        // Keep 0-1 s and 3-4.5 s: 2.5 s in all.
        export_ranges(&a, &b, &[(0.0, 1.0), (3.0, 4.5)], Target::Same).unwrap();
        let length = duration(&b).unwrap();
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
        assert!((length - 2.5).abs() < 0.2, "joined clip is {length} s");
    }

    #[test]
    fn thumbnails_keep_the_videos_shape() {
        startup().unwrap();
        // A portrait video must not be stretched into a landscape box.
        let f = Format { width: 360, height: 640, fps: 30, bitrate: 1_000_000 };
        let path = std::env::temp_dir().join(format!("screenrust-portrait-{}.mp4", std::process::id()));
        let writer = Writer::create(&path, f, false, false).unwrap();
        let grey = vec![200u8; 360 * 640 * 3 / 2];
        for i in 0..10 {
            writer.video(&grey, i).unwrap();
        }
        writer.finish().unwrap();
        assert_eq!(size(&path).unwrap(), (360, 640));
        assert_eq!(fit((360, 640), (192, 108)), (60, 108));
        assert_eq!(fit((1920, 1080), (192, 108)), (192, 108));
        let picture = thumbnail(&path, 0.0, 192, 108).unwrap();
        let (corner, middle) = picture.draw(|dc| unsafe {
            (
                windows_sys::Win32::Graphics::Gdi::GetPixel(dc, 5, 50),
                windows_sys::Win32::Graphics::Gdi::GetPixel(dc, 96, 50),
            )
        });
        std::fs::remove_file(path).unwrap();
        assert_eq!(corner, 0, "the side bars are black");
        assert!(middle > 0x404040, "the picture is in the middle");
    }

    /// A width that is not a multiple of 16 sheared every decoded picture.
    #[test]
    fn odd_widths_decode_without_shear() {
        startup().unwrap();
        for (w, h) in [(684u32, 360u32), (682, 720), (1342, 716), (1280, 720)] {
            let f = Format { width: w, height: h, fps: 30, bitrate: 3_000_000 };
            let path = std::env::temp_dir().join(format!("screenrust-odd-{}-{w}.mp4", std::process::id()));
            let writer = Writer::create(&path, f, false, false).unwrap();
            let (wu, hu) = (w as usize, h as usize);
            let mut picture = vec![128u8; wu * hu * 3 / 2];
            for y in 0..hu {
                for x in 0..wu {
                    picture[y * wu + x] = (16 + x * 200 / wu) as u8; // a ramp: any shift shows
                }
            }
            for i in 0..20 {
                writer.video(&picture, i).unwrap();
            }
            writer.finish().unwrap();
            let mut worst = 0usize;
            let mut count = 0;
            decode_nv12(&path, w, h, |_, got| {
                count += 1;
                let error: usize = (0..hu).step_by(7).map(|y| (0..wu).step_by(5).map(|x| (got[y * wu + x] as i32 - picture[y * wu + x] as i32).unsigned_abs() as usize).sum::<usize>()).sum();
                worst = worst.max(error / ((hu / 7 + 1) * (wu / 5 + 1)));
                Ok(())
            })
            .unwrap();
            std::fs::remove_file(path).unwrap();
            assert!(count >= 10, "{w}x{h}: only {count} pictures");
            assert!(worst < 6, "{w}x{h}: average brightness error {worst} means the rows are shifted");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn size_targets_turn_into_bitrates() {
        let rate = super::bitrate_for(20_000_000, 60.0);
        assert!((rate as f64 + 96_000.0) * 60.0 / 8.0 < 20_000_000.0);
        assert_eq!(super::bitrate_for(1_000, 60.0), 150_000);
    }
}
