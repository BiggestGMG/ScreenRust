//! MP4 files through Windows Media Foundation: encode, stitch, trim, shrink, thumbnails.
use crate::{encoder::{Codec, Packet, Video}, gfx::Bitmap, gfx::wide, record::{RATE, to_nv12}};
use std::path::{Path, PathBuf};
use windows::{
    Win32::Media::MediaFoundation::*,
    core::{GUID, HSTRING, PROPVARIANT, Result},
};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*, System::SystemInformation::GetLocalTime};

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
    /// Aim for this many bytes, and never go more than 2% over.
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
    fps: u32,
}

// SAFETY: the sink writer is free-threaded, and `finish` takes the only handle with it.
unsafe impl Send for Writer {}

impl Writer {
    #[cfg(test)]
    pub fn create(path: &Path, f: Format, with_audio: bool, hardware: bool) -> Result<Writer> {
        Self::open(path, f, with_audio, hardware, true, &MFVideoFormat_H264, Target::Same)
    }
    /// `quality` switches the encoder from a fixed bit rate to constant quality.
    fn open(
        path: &Path, f: Format, with_audio: bool, hardware: bool, live: bool, codec: &GUID, target: Target,
    ) -> Result<Writer> {
        let sink = sink(path, hardware, live)?;
        unsafe {
            let out = video_type(codec, f)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, f.bitrate)?;
            if *codec == MFVideoFormat_H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            let video = sink.AddStream(&out)?;
            let a = attributes(&[])?;
            match target {
                Target::Quality(q, _) | Target::Hevc(q) => {
                    a.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
                    a.SetUINT32(&CODECAPI_AVEncCommonQuality, q)?;
                    a.SetUINT32(&CODECAPI_AVEncMPVGOPSize, f.fps * 4)?;
                    if *codec == MFVideoFormat_H264 {
                        // Measured: the tightest that Windows' encoder does. Above 90, CABAC comes out scrambled,
                        // and pictures that depend on later ones only make the file larger.
                        a.SetUINT32(&CODECAPI_AVEncCommonQualityVsSpeed, 75)?;
                        a.SetUINT32(&CODECAPI_AVEncH264CABACEnable, 1)?;
                        a.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
                    } else {
                        a.SetUINT32(&CODECAPI_AVEncCommonQualityVsSpeed, 100)?;
                    }
                }
                Target::Fit(_) => {
                    // Quiet scenes save up for busy ones; the size is checked afterwards.
                    a.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32)?;
                    a.SetUINT32(&CODECAPI_AVEncMPVGOPSize, f.fps)?;
                }
                Target::Same => {}
            }
            sink.SetInputMediaType(video, &video_type(&MFVideoFormat_NV12, f)?, &a)?;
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
        self.video_at(nv12, frame as i64 * SECOND / self.fps as i64)
    }

    fn video_at(&self, nv12: &[u8], time: i64) -> Result<()> {
        unsafe { self.sink.WriteSample(self.video, &sample(nv12, time, SECOND / self.fps as i64)?) }
    }

    /// `first` is the index of the first stereo sample.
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

/// Copy a decoded NV12 picture into `packed` without its padding. Decoders pad every row, and the
/// rows of the picture, to a multiple of 16 or more, and the media type does not say so.
fn pack(buffer: &IMFMediaBuffer, w: usize, h: usize, packed: &mut Vec<u8>) -> Result<()> {
    packed.resize(w * h * 3 / 2, 0);
    let flat = windows::core::Interface::cast::<IMF2DBuffer>(buffer)?; // it knows its pitch
    let (mut first, mut pitch) = (std::ptr::null_mut(), 0i32);
    unsafe {
        let room = buffer.GetMaxLength()? as usize;
        flat.Lock2D(&mut first, &mut pitch)?;
        let stride = pitch.unsigned_abs() as usize;
        // The colour rows start after the padding. A picture that was resized on the way has none.
        let rows = [h.next_multiple_of(16), h].into_iter().find(|rows| stride * rows * 3 / 2 <= room);
        let rows = rows.filter(|_| pitch > 0 && stride >= w);
        if let Some(rows) = rows {
            let all = std::slice::from_raw_parts(first, stride * rows * 3 / 2);
            for y in 0..h {
                packed[y * w..][..w].copy_from_slice(&all[y * stride..][..w]);
            }
            for y in 0..h / 2 {
                packed[w * h + y * w..][..w].copy_from_slice(&all[stride * rows + y * stride..][..w]);
            }
        }
        flat.Unlock2D()?;
        rows.map(|_| ()).ok_or_else(windows::core::Error::empty)
    }
}

/// Call `frame` with every decoded picture (NV12, tightly packed) and its time.
///
/// Exact clips begin with up to a second of pictures that pass in a moment (see `record::hurry`).
/// Only the last of such a run is given, at the time the run began.
pub fn decode_nv12(path: &Path, width: u32, height: u32, frame: impl FnMut(i64, &[u8]) -> Result<()>) -> Result<()> {
    decode_from(path, 0.0, width, height, frame)
}

/// As `decode_nv12`, from the keyframe before `from` seconds on.
pub fn decode_from(
    path: &Path, from: f64, width: u32, height: u32, mut frame: impl FnMut(i64, &[u8]) -> Result<()>,
) -> Result<()> {
    let source = reader(path, false)?;
    unsafe {
        let wanted = media_type(&MFMediaType_Video, &MFVideoFormat_NV12)?;
        source.SetCurrentMediaType(VIDEO, None, &wanted)?;
    }
    if from > 0.0 {
        seek(&source, from)?;
    }
    let (w, h) = (width as usize, height as usize);
    let mut packed = vec![0u8; w * h * 3 / 2];
    let mut held: Option<(i64, i64)> = None; // when the picture in `packed` was shown: its run, itself
    loop {
        let r = read(&source, VIDEO)?;
        if let Some(sample) = r.sample {
            let run = match held {
                Some((run, last)) if r.time - last < PASSING => run,
                Some((run, _)) => {
                    frame(run, &packed)?;
                    r.time
                }
                None => r.time,
            };
            held = Some((run, r.time));
            pack(&unsafe { sample.GetBufferByIndex(0)? }, w, h, &mut packed)?;
        }
        if r.flags & END != 0 {
            return held.map_or(Ok(()), |(run, _)| frame(run, &packed));
        }
    }
}

/// A WAV file around 16-bit PCM, for PlaySound.
fn wav(rate: u32, channels: u16, bits: u16, pcm: &[u8]) -> Vec<u8> {
    let block = channels * bits / 8;
    let mut out = Vec::with_capacity(pcm.len() + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(pcm.len() as u32 + 36).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * block as u32).to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

/// Decode a sound kept in memory (MP3 and friends) into a WAV, or None.
/// The media stack reads files, so the bytes go through a short-lived temp file.
pub fn wav_of(encoded: &[u8]) -> Option<Vec<u8>> {
    startup().ok()?;
    let temp = std::env::temp_dir().join(format!("ScreenRust-sound-{}.bin", std::process::id()));
    std::fs::write(&temp, encoded).ok()?;
    let pcm = (|| -> Option<Vec<u8>> {
        let source = reader(&temp, false).ok()?;
        let wanted = audio_type(&MFAudioFormat_PCM).ok()?;
        unsafe {
            wanted.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).ok()?;
            source.SetCurrentMediaType(AUDIO, None, &wanted).ok()?;
        }
        let mut pcm = Vec::new();
        loop {
            let r = read(&source, AUDIO).ok()?;
            if let Some(sample) = r.sample {
                let buffer = unsafe { sample.ConvertToContiguousBuffer() }.ok()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }.ok()?;
                pcm.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len as usize) });
                unsafe { buffer.Unlock() }.ok()?;
            }
            if r.flags & END != 0 {
                break;
            }
        }
        Some(pcm)
    })();
    let _ = std::fs::remove_file(&temp);
    let pcm = pcm.filter(|p| !p.is_empty())?;
    Some(wav(RATE, 2, 16, &pcm))
}

/// Length in seconds.
pub fn duration(path: &Path) -> Result<f64> {
    let reader = reader(path, false)?;
    let value: PROPVARIANT =
        unsafe { reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)? };
    let ticks = i64::try_from(&value)?;
    Ok(ticks as f64 / SECOND as f64)
}

/// Frames per second of the video stream.
pub fn rate(path: &Path) -> Result<f64> {
    let source = reader(path, false)?;
    let native = unsafe { source.GetNativeMediaType(VIDEO, 0)? };
    let rate = unsafe { native.GetUINT64(&MF_MT_FRAME_RATE)? };
    Ok(((rate >> 32) as f64 / (rate as u32).max(1) as f64).max(1.0))
}

fn seek(reader: &IMFSourceReader, seconds: f64) -> Result<()> {
    let position = PROPVARIANT::from((seconds.max(0.0) * SECOND as f64) as i64);
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &position) }
}

/// Bits per second for video so a clip of `seconds` lands under `bytes`.
pub fn bitrate_for(bytes: u64, seconds: f64) -> u32 {
    let total = bytes as f64 * 8.0 * 0.96 / seconds.max(0.1); // for the container, and for encoders that run over
    (total - AUDIO_BYTES as f64 * 8.0).clamp(150_000.0, 40_000_000.0) as u32
}

/// Pictures closer together than this are not meant to be seen: 240 a second are 4 ms apart.
const PASSING: i64 = SECOND / 333;
const ANY_STREAM: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;

/// Which reader stream carries `major`, if the file has one.
fn first_stream(source: &IMFSourceReader, major: &GUID) -> Option<u32> {
    for i in 0.. {
        let kind = unsafe { source.GetNativeMediaType(i, 0) }.ok()?;
        if unsafe { kind.GetGUID(&MF_MT_MAJOR_TYPE) }.is_ok_and(|g| g == *major) {
            return Some(i);
        }
    }
    None
}

/// Join whole files into one, without re-encoding, so nothing is lost.
/// Every file must share the first one's picture and sound types.
pub fn merge(inputs: &[PathBuf], out: &Path) -> std::result::Result<(), String> {
    let fail = |e: windows::core::Error| e.message().to_string();
    if inputs.len() < 2 {
        return Err("Select at least two clips.".into());
    }
    let first = reader(&inputs[0], false).map_err(fail)?;
    let video_type = unsafe { first.GetNativeMediaType(VIDEO, 0) }.map_err(fail)?;
    let audio_type = unsafe { first.GetNativeMediaType(AUDIO, 0) }.ok();
    let video_at = first_stream(&first, &MFMediaType_Video).unwrap_or(VIDEO);
    let audio_at = first_stream(&first, &MFMediaType_Audio);
    let shape = |t: &IMFMediaType| unsafe { (t.GetGUID(&MF_MT_SUBTYPE).ok(), t.GetUINT64(&MF_MT_FRAME_SIZE).ok()) };
    let wanted = shape(&video_type);
    for path in &inputs[1..] {
        let other = reader(path, false).map_err(fail)?;
        let kind = unsafe { other.GetNativeMediaType(VIDEO, 0) }.map_err(fail)?;
        if shape(&kind) != wanted || first_stream(&other, &MFMediaType_Audio).is_some() != audio_type.is_some() {
            return Err("Clips must share the same codec, size and sound to merge.".into());
        }
    }
    unsafe {
        // Not throttled: that waits, for seconds, on a sound track that ended before the picture.
        let sink = sink(out, false, true).map_err(fail)?;
        let v = sink.AddStream(&video_type).map_err(fail)?;
        sink.SetInputMediaType(v, &video_type, None).map_err(fail)?;
        let a = match &audio_type {
            Some(kind) => {
                let index = sink.AddStream(kind).map_err(fail)?;
                sink.SetInputMediaType(index, kind, None).map_err(fail)?;
                Some(index)
            }
            None => None,
        };
        sink.BeginWriting().map_err(fail)?;
        let mut offset = 0i64; // where this file starts in the joined one
        for path in inputs {
            let source = reader(path, false).map_err(fail)?;
            let length = source
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|value| i64::try_from(&value).ok())
                .unwrap_or(0);
            // The sound can end before the picture: read on until every stream has ended.
            // One left out, such as a separate microphone track, would never say so.
            source.SetStreamSelection(ANY_STREAM, false).map_err(fail)?;
            let kept: Vec<u32> = [Some(video_at), audio_at].into_iter().flatten().collect();
            for &i in &kept {
                source.SetStreamSelection(i, true).map_err(fail)?;
            }
            let streams = kept.len();
            let mut ended = std::collections::BTreeSet::new();
            while ended.len() < streams {
                let r = read(&source, ANY).map_err(fail)?;
                if let Some(sample) = r.sample {
                    sample.SetSampleTime(r.time + offset).map_err(fail)?;
                    // Reordered pictures carry a second time; left behind, the file loses them.
                    if let Ok(decode) = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp) {
                        sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, (decode as i64 + offset) as u64).map_err(fail)?;
                    }
                    if r.stream == video_at {
                        wait_for_disk(&sink, v);
                        sink.WriteSample(v, &sample).map_err(fail)?;
                    } else if Some(r.stream) == audio_at
                        && let Some(index) = a
                    {
                        sink.WriteSample(index, &sample).map_err(fail)?;
                    }
                }
                if r.flags & END != 0 {
                    ended.insert(r.stream);
                }
            }
            offset += length;
        }
        sink.Finalize().map_err(fail)?;
    }
    Ok(())
}

/// Whether the file has a sound track.
pub fn has_audio(path: &Path) -> bool {
    reader(path, false).is_ok_and(|source| unsafe { source.GetNativeMediaType(AUDIO, 0).is_ok() })
}

/// Copy the picture into a new file with no sound, without re-encoding.
pub fn strip_audio(input: &Path, out: &Path) -> Result<()> {
    let source = reader(input, false)?;
    let kind = unsafe { source.GetNativeMediaType(VIDEO, 0)? };
    let at = video_stream(&source)?;
    unsafe {
        let sink = sink(out, false, false)?;
        let v = sink.AddStream(&kind)?;
        sink.SetInputMediaType(v, &kind, None)?;
        sink.BeginWriting()?;
        // Read the picture stream alone: reading every stream would stop at the first
        // END, and a sound track that ends before the picture would cut the video short.
        loop {
            let r = read(&source, at)?;
            if let Some(sample) = r.sample {
                sink.WriteSample(v, &sample)?;
            }
            if r.flags & END != 0 {
                break;
            }
        }
        sink.Finalize()
    }
}

/// Draw one caption line over a BGRA picture, with a dark band behind it.
/// `place` is 0 at the top, 1 in the middle, 2 at the bottom. Returns the rows of the band.
fn draw_caption(bgra: &mut [u8], width: u32, height: u32, text: &str, place: usize) -> std::ops::Range<usize> {
    use windows_sys::Win32::Graphics::Gdi::*;
    let bmp = Bitmap::new(width as i32, height as i32);
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width as i32;
    info.bmiHeader.biHeight = -(height as i32); // top row first
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    bmp.draw(|dc| unsafe {
        SetDIBits(dc, bmp.h, 0, height, bgra.as_ptr().cast(), &info, DIB_RGB_COLORS);
        let tall = (height / 14).clamp(12, 64) as i32;
        let font = CreateFontW(
            tall, 0, 0, 0, FW_BOLD as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32, DEFAULT_PITCH as u32, wide("Segoe UI").as_ptr(),
        );
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xFFFFFF);
        let band = tall + tall / 2;
        let top = match place {
            0 => height as i32 / 20,
            2 => height as i32 - band - height as i32 / 20,
            _ => (height as i32 - band) / 2,
        };
        let mut r = RECT { left: 0, top, right: width as i32, bottom: top + band };
        let brush = CreateSolidBrush(0x101010);
        FillRect(dc, &r, brush);
        DeleteObject(brush);
        let text = wide(text);
        DrawTextW(dc, text.as_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
        SelectObject(dc, old);
        DeleteObject(font);
        GetDIBits(dc, bmp.h, 0, height, bgra.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
        top as usize..((top + band) as usize).min(height as usize)
    })
}

/// Re-encode the `ranges` of `input` into `out`, drawing captions on the picture.
/// A caption is (text, from, to, place), in input seconds, with place 0 top / 1 middle / 2 bottom.
pub fn export_captions(
    input: &Path, out: &Path, ranges: &[(f64, f64)], captions: &[Words], sound: bool,
) -> Result<()> {
    match splice(input, out, ranges, captions, sound) {
        Ok(()) => return Ok(()),
        Err(_) => drop(std::fs::remove_file(out)), // given up halfway
    }
    caption_all(input, out, ranges, captions, sound)
}

/// As `export_captions`, but every picture is encoded.
pub fn caption_all(input: &Path, out: &Path, ranges: &[(f64, f64)], captions: &[Words], sound: bool) -> Result<()> {
    let (width, height, fps, bitrate) = unsafe {
        let source = reader(input, false)?;
        let native = source.GetNativeMediaType(VIDEO, 0)?;
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let rate = native.GetUINT64(&MF_MT_FRAME_RATE)?;
        ((size >> 32) as u32, size as u32, (((rate >> 32) as f64 / (rate as u32).max(1) as f64).round() as u32).clamp(1, 240),
            native.GetUINT32(&MF_MT_AVG_BITRATE).unwrap_or(4_000_000))
    };
    // Where a moment of the input lands in the new file, if it is kept.
    let placed = |t: f64| {
        let mut before = 0.0;
        for (a, b) in ranges {
            if t >= *a && t < *b {
                return Some(before + t - a);
            }
            before += b - a;
        }
        None
    };
    // Sound first: its length decides whether the file gets an audio stream at all.
    let with_audio = sound && unsafe {
        match (reader(input, false), audio_type(&MFAudioFormat_PCM)) {
            (Ok(source), Ok(pcm)) => {
                pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4).is_ok() && source.SetCurrentMediaType(AUDIO, None, &pcm).is_ok()
            }
            _ => false,
        }
    };
    let format = Format { width, height, fps, bitrate };
    let writer = Writer::open(out, format, with_audio, true, true, &MFVideoFormat_H264, Target::Same)?;
    // The sound goes in before the picture: the file writer lines them up, and `catch_up` would
    // wait for pictures that are held back until their sound comes.
    if with_audio {
        let source = reader(input, false)?;
        let pcm = audio_type(&MFAudioFormat_PCM)?;
        unsafe {
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            source.SetCurrentMediaType(AUDIO, None, &pcm)?;
        }
        let mut first = 0u64;
        loop {
            let r = read(&source, AUDIO)?;
            if let Some(sample) = r.sample {
                let t = r.time as f64 / SECOND as f64;
                if placed(t).is_some() {
                    let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
                    let (mut data, mut len) = (std::ptr::null_mut(), 0);
                    unsafe { buffer.Lock(&mut data, None, Some(&mut len))? };
                    let sound = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), len as usize / 2) };
                    writer.audio(sound, first)?;
                    first += sound.len() as u64 / 2;
                    unsafe { buffer.Unlock()? };
                }
            }
            if r.flags & END != 0 {
                break;
            }
        }
        if let Some(audio) = writer.audio {
            unsafe { writer.sink.NotifyEndOfSegment(audio)? }; // it may be shorter than the picture
        }
    }
    let bands = Bands::new(captions, width, height);
    let mut frame = Vec::new();
    let mut write = |t: f64, picture: &[u8]| {
        let Some(at) = placed(t) else { return Ok(()) };
        frame.clear();
        frame.extend_from_slice(picture);
        bands.lay(t, &mut frame);
        catch_up(&writer);
        // Recordings skip frames while the screen is still, so counting frames would lose time.
        writer.video_at(&frame, (at * SECOND as f64) as i64)
    };
    // Where a picture that is up has to be shown again: a range starts there, or a caption comes or goes.
    let mut moments: Vec<f64> = ranges.iter().map(|r| r.0).chain(captions.iter().flat_map(|c| [c.1, c.2])).collect();
    moments.sort_by(f64::total_cmp);
    moments.dedup_by(|b, a| *b - *a < 0.001);
    let mut shown: Option<(f64, Vec<u8>)> = None; // the last picture, and since when
    decode_nv12(input, width, height, |time, picture| {
        let t = time as f64 / SECOND as f64;
        if let Some((since, before)) = &shown {
            for moment in moments.iter().filter(|m| **m > since + 0.001 && **m < t - 0.001) {
                write(*moment, before)?;
            }
        }
        write(t, picture)?;
        let (since, before) = shown.get_or_insert_default();
        *since = t;
        before.clear();
        before.extend_from_slice(picture);
        Ok(())
    })?;
    if let Some((since, before)) = &shown {
        for moment in moments.iter().filter(|m| **m > since + 0.001) {
            write(*moment, before)?;
        }
    }
    writer.finish()
}

/// Re-encode `from..to` seconds of a clip.
#[cfg(test)]
pub fn export(input: &Path, out: &Path, from: f64, to: f64, target: Target, sound: bool) -> Result<()> {
    export_ranges(input, out, &[(from, to)], target, sound)
}

/// Re-encode several pieces of a clip, one after the other, into one file. `sound` false drops the sound.
pub fn export_ranges(input: &Path, out: &Path, ranges: &[(f64, f64)], target: Target, sound: bool) -> Result<()> {
    // A trim keeps most pictures as they are: nothing is lost, and it takes a moment.
    if target == Target::Same {
        match splice(input, out, ranges, &[], sound) {
            Ok(()) => return Ok(()),
            Err(_) => drop(std::fs::remove_file(out)), // a copy that was given up halfway
        }
    }
    // These have one encoder each, so a second try would fail in the same way.
    if matches!(target, Target::Quality(..) | Target::Hevc(_)) {
        return transcode(input, out, ranges, target, true, sound);
    }
    // The graphics card does it with a tenth of the CPU time; if it refuses, the CPU will not.
    let encode = |target| {
        transcode(input, out, ranges, target, true, sound).or_else(|_| transcode(input, out, ranges, target, false, sound))
    };
    let Target::Fit(bytes) = target else { return encode(target) };
    // Encoders keep to a bit rate only on average, so look, and aim lower if it did not fit.
    let mut aim = bytes;
    for _ in 0..4 {
        encode(Target::Fit(aim))?;
        let size = std::fs::metadata(out).map_or(u64::MAX, |m| m.len());
        if size <= bytes + bytes / 50 {
            return Ok(());
        }
        let lower = (aim as f64 * bytes as f64 / size as f64 * 0.98) as u64;
        let seconds = ranges.iter().map(|r| r.1 - r.0).sum();
        if bitrate_for(lower, seconds) == bitrate_for(aim, seconds) {
            break; // as low as it goes
        }
        aim = lower;
    }
    Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "the clip is too long to fit in that size"))
}

fn larger() -> windows::core::Error {
    windows::core::Error::new(windows::Win32::Foundation::E_ABORT, "this clip is already as small as that level makes it")
}

/// Wait while the disk is far behind, so what was read does not pile up in memory.
fn wait_for_disk(sink: &IMFSinkWriter, stream: u32) {
    for _ in 0..500 {
        let mut stats = MF_SINK_WRITER_STATISTICS { cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32, ..Default::default() };
        if unsafe { sink.GetStatistics(stream, &mut stats) }.is_err() || stats.dwByteCountQueued < 64_000_000 {
            return;
        }
        unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
    }
}

/// A caption: its words, from and to when (seconds in the source), and where (see `draw_caption`).
type Words = (String, f64, f64, usize);

/// Captions as they look on a picture: the rows of each band, and an NV12 picture that has it.
/// The band hides what is behind it, so it is drawn once and laid over its pictures.
struct Bands<'a> {
    size: (usize, usize),
    drawn: Vec<(&'a Words, std::ops::Range<usize>, Vec<u8>)>,
}

impl Bands<'_> {
    fn new(captions: &[Words], width: u32, height: u32) -> Bands<'_> {
        let draw = |caption| {
            let (text, _, _, place): &Words = caption;
            let (mut bgra, mut nv12) = (vec![0; width as usize * height as usize * 4], Vec::new());
            let rows = draw_caption(&mut bgra, width, height, text, *place);
            to_nv12(&bgra, (width, height), (width, height), &mut nv12);
            (caption, rows, nv12)
        };
        Bands { size: (width as usize, height as usize), drawn: captions.iter().map(draw).collect() }
    }

    /// Lay the captions of the moment `t` over a picture.
    fn lay(&self, t: f64, picture: &mut [u8]) {
        let (w, h) = self.size;
        for ((_, from, to, _), rows, band) in &self.drawn {
            if *from <= t && t < *to {
                for y in rows.clone() {
                    picture[y * w..][..w].copy_from_slice(&band[y * w..][..w]);
                    if y % 2 == 0 {
                        let color = w * h + y / 2 * w; // the colour rows follow all the brightness rows
                        picture[color..][..w].copy_from_slice(&band[color..][..w]);
                    }
                }
            }
        }
    }
}

/// Part of a clip, from a keyframe to the next that starts a part of the other kind.
struct Part {
    from: i64,
    until: i64,
    copied: bool,
    shown: Vec<(i64, i64)>, // the pictures it needs: their time in the source, and since when they show
}

/// Split `start..end` at keyframes into parts that can be copied and parts that must be encoded.
/// `pictures` are the times in the source from the keyframe before `start` on, and which are keyframes.
/// Nothing that was cut out may stay in the file, not even unseen, so a part is only copied if every
/// picture it needs is one to show. `busy` tells whether something is drawn between two moments.
fn parts(pictures: &[(i64, bool)], start: i64, end: i64, busy: impl Fn(i64, i64) -> bool) -> Vec<Part> {
    const CLOSE: i64 = SECOND / 1000; // files round their times
    let mut all: Vec<Part> = Vec::new();
    let mut at = 0;
    while at < pictures.len() {
        let next = (at + 1..pictures.len()).find(|&i| pictures[i].1).unwrap_or(pictures.len());
        let after = pictures.get(next).map_or(i64::MAX, |p| p.0);
        let group = &pictures[at..next];
        at = next;
        if after <= start + CLOSE || group[0].0 >= end {
            continue;
        }
        let mut shown = Vec::new();
        let mut since = None; // when the run of pictures too close together to be seen began
        let mut hidden = false;
        for (i, &(time, _)) in group.iter().enumerate().take_while(|p| p.1.0 < end) {
            let gone = group.get(i + 1).map_or(after, |p| p.0).min(end);
            let began = since.take().unwrap_or(time);
            if gone - time < PASSING && gone < end {
                (since, hidden) = (Some(began), true);
            } else if gone <= start + CLOSE {
                hidden = true; // before the cut
            } else {
                shown.push((time, began.max(start)));
            }
        }
        let (from, until) = (group[0].0.max(start), after.min(end));
        let copied = !hidden && !busy(from, until);
        match all.last_mut() {
            Some(last) if last.copied == copied => {
                last.until = until;
                last.shown.extend(shown);
            }
            _ => all.push(Part { from, until, copied, shown }),
        }
    }
    all
}

/// The units of a stream header, whichever way they are marked off.
fn header(kind: &IMFMediaType) -> Vec<Vec<u8>> {
    let mut bytes = vec![0; unsafe { kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) }.unwrap_or(0) as usize];
    if bytes.is_empty() || unsafe { kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut bytes, None) }.is_err() {
        return Vec::new();
    }
    let mut units: Vec<Vec<u8>> = vec![Vec::new()];
    for byte in bytes {
        let unit = units.last_mut().unwrap();
        unit.push(byte);
        if unit.ends_with(&[0, 0, 1]) {
            unit.truncate(unit.len() - 3);
            units.push(Vec::new());
        }
    }
    for unit in &mut units {
        while unit.last() == Some(&0) {
            unit.pop();
        }
    }
    units.retain(|u| !u.is_empty());
    units
}

/// The settings with which this PC's encoder makes pictures that fit in with those of a file:
/// the stream header, which a file holds once for all of them, has to be the same to the last bit.
fn matching(kind: &IMFMediaType, pictures: &[(i64, bool)]) -> Result<(Format, Codec, bool)> {
    let no = windows::core::Error::empty;
    let (wanted, subtype) = (header(kind), unsafe { kind.GetGUID(&MF_MT_SUBTYPE)? });
    let codec = [Codec::H264, Codec::Hevc, Codec::Av1].into_iter().find(|c| c.subtype() == subtype).ok_or_else(no)?;
    if wanted.is_empty() {
        return Err(no());
    }
    let size = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let (width, height) = ((size >> 32) as u32, size as u32);
    let average = unsafe { kind.GetUINT32(&MF_MT_AVG_BITRATE) }.unwrap_or(4_000_000);
    // The file's frame rate is an average. The one it was recorded at is the usual gap.
    let mut rates: Vec<(usize, u32)> = Vec::new();
    for gap in pictures.windows(2).map(|p| p[1].0 - p[0].0).filter(|&gap| gap >= PASSING) {
        let fps = ((SECOND + gap / 2) / gap).max(1) as u32;
        match rates.iter_mut().find(|r| r.1 == fps) {
            Some(rate) => rate.0 += 1,
            None => rates.push((1, fps)),
        }
    }
    rates.sort_unstable_by(|a, b| b.cmp(a));
    // A still screen does not tell; most recordings are one of these.
    let mut likely: Vec<u32> = rates.iter().take(2).map(|r| r.1).chain([60, 30]).collect();
    likely.dedup();
    let mut other = None; // an encoder that makes another kind of stream at any rate
    for (card, fps) in [true, false].into_iter().flat_map(|card| likely.iter().map(move |&fps| (card, fps))) {
        if other == Some(card) {
            continue;
        }
        // More than the file's own rate: these pictures are encoded a second time.
        let format = Format { width, height, fps, bitrate: average.saturating_mul(3) / 2 };
        let Ok(mut trial) = Video::for_files(format, codec, card) else { continue };
        let grey = vec![128; (width * height * 3 / 2) as usize];
        let mut packets = Vec::new();
        trial.encode(sample(&grey, 0, SECOND / fps as i64)?, true, &mut packets)?;
        trial.drain(&mut packets)?;
        let made = header(&trial.output_type()?);
        if made == wanted {
            return Ok((format, codec, card));
        }
        // The first bytes name the unit and the profile, the last unit has no rate in it.
        if made.len() != wanted.len() || made[0].get(..3) != wanted[0].get(..3) || made.last() != wanted.last() {
            other = Some(card);
        }
    }
    Err(no())
}

/// Write pieces of a clip into one file, and encode only what has to be: the pictures between a cut
/// and the next keyframe, and those under a caption. The rest is copied as it is.
/// Fails on files this cannot be done with; the caller encodes those as a whole.
pub fn splice(input: &Path, out: &Path, ranges: &[(f64, f64)], captions: &[Words], sound: bool) -> Result<()> {
    let no = windows::core::Error::empty;
    let ticks = |seconds: f64| (seconds * SECOND as f64) as i64;
    let seconds = |time: i64| time as f64 / SECOND as f64;
    let source = reader(input, false)?;
    let video_at = first_stream(&source, &MFMediaType_Video).ok_or_else(no)?;
    let audio_at = first_stream(&source, &MFMediaType_Audio).filter(|_| sound);
    let only = |reader: &IMFSourceReader, stream: u32, from: i64| unsafe {
        reader.SetStreamSelection(ANY_STREAM, false)?;
        reader.SetStreamSelection(stream, true)?;
        seek(reader, seconds(from))
    };

    // Look before writing: what is where, and can this PC make the missing pictures?
    let mut plan = Vec::new();
    let mut every = Vec::new();
    for &(from, to) in ranges {
        let (start, end) = (ticks(from), ticks(to));
        only(&source, video_at, start)?;
        let mut pictures: Vec<(i64, bool)> = Vec::new();
        loop {
            let r = read(&source, video_at)?;
            if let Some(s) = r.sample {
                if pictures.last().is_some_and(|p| r.time <= p.0) {
                    return Err(no()); // stored out of order
                }
                let key = unsafe { s.GetUINT32(&MFSampleExtension_CleanPoint) }.unwrap_or(0) != 0;
                pictures.push((r.time, key));
            }
            if r.flags & END != 0 || r.time >= end && pictures.last().is_some_and(|p| p.1) {
                break;
            }
        }
        if pictures.first().is_none_or(|p| !p.1 || p.0 > start) {
            return Err(no());
        }
        let busy = |from, until| captions.iter().any(|c| ticks(c.1) < until && ticks(c.2) > from);
        let mut parts = parts(&pictures, start, end, busy);
        // A picture can stay up for a second or more: show it again where a caption comes or goes.
        for moment in captions.iter().flat_map(|c| [ticks(c.1), ticks(c.2)]) {
            for part in parts.iter_mut().filter(|p| !p.copied && moment > p.from && moment < p.until) {
                let i = part.shown.partition_point(|p| p.1 <= moment);
                if i > 0 && moment - part.shown[i - 1].1 >= PASSING && part.shown.get(i).is_none_or(|p| p.1 - moment >= PASSING) {
                    part.shown.insert(i, (part.shown[i - 1].0, moment));
                }
            }
        }
        plan.push((start, end, parts));
        every.extend(pictures);
    }
    let length = |copied: bool| -> i64 {
        plan.iter().flat_map(|p| &p.2).filter(|p| p.copied == copied).map(|p| p.until - p.from).sum()
    };
    let kind = unsafe { source.GetNativeMediaType(video_at, 0)? };
    let made = match length(false) {
        0 => None,
        // Mostly new pictures: then one encoder for all of them does it as fast.
        long if long > length(true) => return Err(no()),
        _ => Some(matching(&kind, &every)?),
    };
    let size = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE)? };
    let bands = Bands::new(captions, (size >> 32) as u32, size as u32);

    unsafe {
        let sink = sink(out, false, true)?;
        let v = sink.AddStream(&kind)?;
        sink.SetInputMediaType(v, &kind, None)?;
        let track = match audio_at {
            Some(at) => {
                let kind = source.GetNativeMediaType(at, 0)?;
                let index = sink.AddStream(&kind)?;
                sink.SetInputMediaType(index, &kind, None)?;
                Some((reader(input, false)?, at, index))
            }
            None => None,
        };
        sink.BeginWriting()?;
        let put = |s: &IMFSample, time: i64, until: i64| -> Result<()> {
            s.SetSampleTime(time)?;
            s.SetSampleDuration((until - time).max(1))?;
            let _ = s.DeleteItem(&MFSampleExtension_DecodeTimestamp); // the same time, once in order
            wait_for_disk(&sink, v);
            sink.WriteSample(v, s)
        };
        let mut offset = 0i64; // where the next piece begins in the new file
        for (start, end, parts) in plan {
            if let Some((sounds, at, _)) = &track {
                only(sounds, *at, start)?;
            }
            let mut quiet = track.is_none();
            for part in parts {
                // The sound of this part goes first: the file writer lines the two up.
                while let (false, Some((sounds, at, index))) = (quiet, &track) {
                    let r = read(sounds, *at)?;
                    if let Some(s) = &r.sample
                        && r.time >= start
                        && r.time + s.GetSampleDuration().unwrap_or(0) <= end // a block that runs on holds sound that was cut out
                    {
                        s.SetSampleTime(offset + r.time - start)?;
                        let _ = s.DeleteItem(&MFSampleExtension_DecodeTimestamp); // the old time, and the sink believes it
                        sink.WriteSample(*index, s)?;
                    }
                    if r.flags & END != 0 {
                        quiet = true;
                        sink.NotifyEndOfSegment(*index)?;
                    }
                    if r.time >= part.until {
                        break;
                    }
                }
                let moved = |time: i64| offset + time - start;
                let ends = |i: usize| moved(part.shown.get(i + 1).map_or(part.until, |p| p.1));
                let mut next = 0; // of the pictures to show
                if part.copied {
                    only(&source, video_at, part.shown.first().ok_or_else(no)?.0)?;
                    while next < part.shown.len() {
                        let r = read(&source, video_at)?;
                        if let Some(s) = r.sample
                            && r.time == part.shown[next].0
                        {
                            put(&s, moved(part.shown[next].1), ends(next))?;
                            next += 1;
                        }
                        if r.flags & END != 0 && next < part.shown.len() {
                            return Err(no());
                        }
                    }
                    continue;
                }
                let (format, codec, card) = made.ok_or_else(no)?;
                let (width, height) = (format.width as usize, format.height as usize);
                let mut encoder = Video::for_files(format, codec, card)?;
                let decoder = reader(input, false)?;
                decoder.SetCurrentMediaType(video_at, None, &media_type(&MFMediaType_Video, &MFVideoFormat_NV12)?)?;
                only(&decoder, video_at, part.from)?;
                let (mut packets, mut written, mut picture) = (Vec::new(), 0, Vec::new());
                let mut write = |packets: &mut Vec<Packet>| -> Result<()> {
                    for p in packets.drain(..) {
                        let s = sample(&p.data, 0, 0)?;
                        if p.key {
                            s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                        }
                        put(&s, p.time, ends(written))?;
                        written += 1;
                    }
                    Ok(())
                };
                while next < part.shown.len() {
                    let r = read(&decoder, video_at)?;
                    let Some(s) = r.sample else {
                        if r.flags & END != 0 {
                            return Err(no());
                        }
                        continue;
                    };
                    while part.shown.get(next).is_some_and(|p| p.0 == r.time) {
                        let time = part.shown[next].1;
                        pack(&s.GetBufferByIndex(0)?, width, height, &mut picture)?;
                        bands.lay(seconds(time), &mut picture);
                        let began = std::time::Instant::now();
                        while !encoder.ready() {
                            encoder.poll(&mut packets)?;
                            windows_sys::Win32::System::Threading::Sleep(1);
                            if began.elapsed().as_secs() > 10 {
                                return Err(no()); // the card stopped answering
                            }
                        }
                        encoder.encode(sample(&picture, moved(time), SECOND / format.fps as i64)?, next == 0, &mut packets)?;
                        write(&mut packets)?;
                        next += 1;
                    }
                }
                encoder.drain(&mut packets)?;
                write(&mut packets)?;
                if written != part.shown.len() {
                    return Err(no());
                }
            }
            offset += end - start;
        }
        sink.Finalize()
    }
}

/// The time of every picture stored in the file, seen or not.
#[cfg(test)]
pub fn stored_pictures(path: &Path) -> Vec<i64> {
    let source = reader(path, false).unwrap();
    let at = video_stream(&source).unwrap();
    let mut times = Vec::new();
    loop {
        let r = read(&source, at).unwrap();
        if r.sample.is_some() {
            times.push(r.time);
        }
        if r.flags & END != 0 {
            times.sort_unstable(); // some encoders store them out of order
            return times;
        }
    }
}

/// Wait while the encoder is far behind, so decoded frames do not pile up in memory.
/// Bounded, so a stalled encoder ends in an error rather than a hang.
/// Returns how many bytes of picture are in the file by now.
fn catch_up(writer: &Writer) -> u64 {
    let mut stats = MF_SINK_WRITER_STATISTICS { cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32, ..Default::default() };
    for _ in 0..500 {
        let behind = unsafe { writer.sink.GetStatistics(writer.video, &mut stats) }
            .map(|()| stats.qwNumSamplesReceived.saturating_sub(stats.qwNumSamplesEncoded));
        if !behind.is_ok_and(|n| n > 30) {
            break;
        }
        unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
    }
    stats.qwByteCountProcessed
}

/// Which old pixels each new one covers: the first, and how much of it that one and the next ones
/// fill, out of 256.
fn shares<const P: usize>(old: usize, new: usize) -> Vec<(usize, [u16; P])> {
    (0..new)
        .map(|i| {
            let (a, b) = (i * old, (i + 1) * old); // in steps of 1/new of an old pixel
            let upto = |x: usize| ((x * new).clamp(a, b) - a) * 256 / old;
            (a / new, std::array::from_fn(|x| (upto(a / new + x + 1) - upto(a / new + x)) as u16))
        })
        .collect()
}

/// Make an NV12 picture smaller by averaging what falls on each new pixel. Closer to the original
/// than the scaler in Windows, which leaves ripples along edges, and less work.
fn shrink(from: &[u8], old: (usize, usize), new: (usize, usize), out: &mut Vec<u8>) {
    out.resize(new.0 * new.1 * 3 / 2, 0);
    // A new pixel touches one old one more than the sizes differ by, at both ends.
    match (old.0.div_ceil(new.0)).max(old.1.div_ceil(new.1)) {
        0..=2 => shrink_by::<3>(from, old, new, out),
        3..=7 => shrink_by::<8>(from, old, new, out),
        _ => shrink_by::<64>(from, old, new, out),
    }
}

fn shrink_by<const P: usize>(from: &[u8], (sw, sh): (usize, usize), (w, h): (usize, usize), out: &mut [u8]) {
    let (luma, color) = out.split_at_mut(w * h);
    let (columns, rows) = (shares::<P>(sw, w), shares::<P>(sh, h));
    let (half_columns, half_rows) = (shares::<P>(sw / 2, w / 2), shares::<P>(sh / 2, h / 2));
    let band = h.div_ceil(3);
    std::thread::scope(|threads| {
        for (rows, out) in rows.chunks(band).zip(luma.chunks_mut(band * w)) {
            let columns = &columns;
            threads.spawn(move || shrink_rows::<1, P>(from, sw, columns, rows, out));
        }
        shrink_rows::<2, P>(&from[sw * sh..], sw / 2, &half_columns, &half_rows, color);
    });
}

/// `N` values a pixel: one for brightness, two for colour.
fn shrink_rows<const N: usize, const P: usize>(
    from: &[u8], sw: usize, columns: &[(usize, [u16; P])], rows: &[(usize, [u16; P])], out: &mut [u8],
) {
    let mut line = vec![0u16; (sw + P) * N]; // 255 * 256 still fits
    for ((first, parts), out) in rows.iter().zip(out.chunks_exact_mut(columns.len() * N)) {
        line.fill(0);
        for (y, &part) in parts.iter().enumerate().filter(|p| *p.1 > 0) {
            for (sum, &p) in line.iter_mut().zip(&from[(first + y) * sw * N..][..sw * N]) {
                *sum += p as u16 * part;
            }
        }
        for ((first, parts), out) in columns.iter().zip(out.chunks_exact_mut(N)) {
            let line = &line[first * N..][..P * N];
            for (c, out) in out.iter_mut().enumerate() {
                let sum: u32 = (0..P).map(|x| line[x * N + c] as u32 * parts[x] as u32).sum();
                *out = ((sum + (1 << 15)) >> 16) as u8;
            }
        }
    }
}

fn transcode(input: &Path, out: &Path, ranges: &[(f64, f64)], target: Target, hardware: bool, sound: bool) -> Result<()> {
    let source = reader(input, true)?;
    let (native, has_audio) = unsafe {
        (source.GetNativeMediaType(VIDEO, 0)?, sound && source.GetNativeMediaType(AUDIO, 0).is_ok())
    };
    let (size, rate) = unsafe { (native.GetUINT64(&MF_MT_FRAME_SIZE)?, native.GetUINT64(&MF_MT_FRAME_RATE)?) };
    let (mut width, mut height) = ((size >> 32) as u32, size as u32);
    let mut fps = (((rate >> 32) as f64 / (rate as u32).max(1) as f64).round() as u32).clamp(1, 240);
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
    let old = (width as usize, height as usize);
    (width, height) = crate::record::output_size(width, height, limit);
    let new = (width as usize, height as usize);
    let smaller = new != old;
    if matches!(target, Target::Fit(_)) {
        fps = fps.min(30);
    }
    let format = Format { width, height, fps, bitrate };
    unsafe {
        let video = media_type(&MFMediaType_Video, &MFVideoFormat_NV12)?;
        video.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        video.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
        source.SetCurrentMediaType(VIDEO, None, &video)?;
        if has_audio {
            source.SetCurrentMediaType(AUDIO, None, &audio_type(&MFAudioFormat_PCM)?)?;
        } else if !sound && source.GetNativeMediaType(AUDIO, 0).is_ok() {
            // Left selected, its samples would end the read loop before the picture does.
            source.SetStreamSelection(AUDIO, false)?;
        }
    }
    let writer = match target {
        // The CPU encoder packs tighter at a constant quality.
        Target::Quality(q, tallest) => {
            // A picture made smaller looks as close to the original with a little less.
            let q = if smaller { q.saturating_sub(2) } else { q };
            Writer::open(out, format, has_audio, false, true, &MFVideoFormat_H264, Target::Quality(q, tallest))?
        }
        Target::Hevc(_) => Writer::open(out, format, has_audio, true, true, &MFVideoFormat_HEVC, target)?,
        // Trimming and fitting use the graphics card (about a tenth of the CPU time),
        // unless recording is using its encoder.
        // Recording uses one encoder session, which leaves the card's second one free.
        _ => Writer::open(out, format, has_audio, hardware, true, &MFVideoFormat_H264, target)?,
    };
    // Once it is larger than the original there is no point in going on.
    let most = match target {
        Target::Quality(..) | Target::Hevc(_) => std::fs::metadata(input).map_or(u64::MAX, |m| m.len()),
        _ => u64::MAX,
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
        // The picture that is up: since when, when it last changed, and itself.
        let mut shown: Option<(i64, i64, IMFSample)> = None;
        let (mut packed, mut small) = (Vec::new(), Vec::new());
        let mut put = |stream: u32, decoded: &IMFSample, time: i64, length: i64| -> Result<()> {
            unsafe {
                // A copy in a fresh sample: decoded ones carry their old timestamps along in
                // attributes, and their buffers go back to the decoder.
                let buffer = decoded.ConvertToContiguousBuffer()?;
                let fresh = if stream == picture {
                    pack(&buffer, old.0, old.1, &mut packed)?;
                    if smaller {
                        shrink(&packed, old, new, &mut small);
                    }
                    sample(if smaller { &small } else { &packed }, offset + time - start, length)?
                } else {
                    let (mut data, mut len) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut len))?;
                    let fresh = sample(std::slice::from_raw_parts(data, len as usize), offset + time - start, length);
                    buffer.Unlock()?;
                    fresh?
                };
                if stream == picture && catch_up(&writer) > most {
                    return Err(larger());
                }
                let target = if stream == picture { Some(writer.video) } else { writer.audio };
                if let Some(target) = target {
                    writer.sink.WriteSample(target, &fresh)?;
                }
            }
            Ok(())
        };
        while open > 0 {
            let r = read(&source, ANY)?;
            let index = r.stream as usize;
            if index >= 2 || finished[index] {
                continue;
            }
            let over = r.flags & END != 0 || r.time >= end;
            if r.stream == picture && (over || r.sample.is_some()) {
                // A picture is written once the next one is known. Recordings skip frames while the
                // screen is still, so the first may be from before the piece; and of the run that
                // opens an exact clip, only the last counts.
                let until = if over { end } else { r.time };
                let passing = !over && shown.as_ref().is_some_and(|s| r.time - s.1 < PASSING);
                if !passing
                    && until > start
                    && let Some((since, _, before)) = &shown
                {
                    let since = (*since).max(start);
                    put(picture, before, since, until - since)?;
                }
                if let Some(decoded) = &r.sample
                    && !over
                {
                    let since = shown.as_ref().filter(|_| passing).map_or(r.time, |s| s.0);
                    shown = Some((since, r.time, decoded.clone()));
                }
            }
            if over {
                finished[index] = true;
                open -= 1;
                if r.flags & END == 0 {
                    unsafe { source.SetStreamSelection(r.stream, false)? };
                } else if r.stream != picture
                    && let Some(audio) = writer.audio
                {
                    // Or the writer holds the picture back for sound that never comes.
                    unsafe { writer.sink.NotifyEndOfSegment(audio)? };
                }
                // A stream that has ended stays on: turning it off can make reading the other one fail.
                continue;
            }
            let Some(decoded) = r.sample else { continue };
            if r.stream != picture && r.time >= start {
                put(r.stream, &decoded, r.time, unsafe { decoded.GetSampleDuration()? })?;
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
        export_ranges(&a, &b, &[(0.0, 1.0), (3.0, 4.5)], Target::Same, true).unwrap();
        let length = duration(&b).unwrap();
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
        assert!((length - 2.5).abs() < 0.2, "joined clip is {length} s");
    }

    #[test]
    fn merging_keeps_both_clips_whole() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b, out) = (
            dir.join(format!("screenrust-merge-a-{id}.mp4")),
            dir.join(format!("screenrust-merge-b-{id}.mp4")),
            dir.join(format!("screenrust-merge-out-{id}.mp4")),
        );
        for (path, shade) in [(&a, 60u8), (&b, 200)] {
            let writer = Writer::create(path, f, false, false).unwrap();
            let grey = vec![shade; 320 * 192 * 3 / 2];
            for i in 0..30 {
                writer.video(&grey, i).unwrap(); // one second
            }
            writer.finish().unwrap();
        }
        merge(&[a.clone(), b.clone()], &out).unwrap();
        let length = duration(&out).unwrap();
        for p in [a, b, out] {
            std::fs::remove_file(p).unwrap();
        }
        assert!((length - 2.0).abs() < 0.2, "merged clip is {length} s");
    }

    #[test]
    fn merging_keeps_the_picture_after_the_sound_ends() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, out) = (dir.join(format!("screenrust-tail-in-{id}.mp4")), dir.join(format!("screenrust-tail-out-{id}.mp4")));
        let writer = Writer::create(&a, f, true, false).unwrap();
        let grey = vec![150u8; 320 * 192 * 3 / 2];
        for i in 0..90 {
            writer.video(&grey, i).unwrap();
            // Half a second of sound under three seconds of picture.
            if i < 15 {
                writer.audio(&[100i16; 3200], i * 1600).unwrap();
            }
        }
        writer.finish().unwrap();
        merge(&[a.clone(), a.clone()], &out).unwrap();
        let mut frames = 0;
        decode_nv12(&out, 320, 192, |_, _| {
            frames += 1;
            Ok(())
        })
        .unwrap();
        for p in [a, out] {
            std::fs::remove_file(p).unwrap();
        }
        assert_eq!(frames, 180);
    }

    #[test]
    fn muted_copy_keeps_the_picture_and_drops_the_sound() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b) = (
            dir.join(format!("screenrust-mute-in-{id}.mp4")),
            dir.join(format!("screenrust-mute-out-{id}.mp4")),
        );
        let writer = Writer::create(&a, f, true, false).unwrap();
        let grey = vec![150u8; 320 * 192 * 3 / 2];
        let tone = [100i16; 3200];
        for i in 0..30 {
            writer.video(&grey, i).unwrap();
            // Half a second of sound under a full second of picture.
            if i < 15 {
                writer.audio(&tone, i * 1600).unwrap();
            }
        }
        writer.finish().unwrap();
        assert!(has_audio(&a));
        strip_audio(&a, &b).unwrap();
        assert!(!has_audio(&b));
        let length = duration(&b).unwrap();
        // The re-encoding path drops the sound too, and keeps the whole picture.
        let trimmed = dir.join(format!("screenrust-mute-export-{id}.mp4"));
        export_ranges(&a, &trimmed, &[(0.0, 1.0)], Target::Same, false).unwrap();
        assert!(!has_audio(&trimmed));
        let trimmed_length = duration(&trimmed).unwrap();
        for p in [a, b, trimmed] {
            std::fs::remove_file(p).unwrap();
        }
        assert!((length - 1.0).abs() < 0.2, "muted clip is {length} s");
        assert!((trimmed_length - 1.0).abs() < 0.2, "trimmed muted clip is {trimmed_length} s");
    }

    #[test]
    fn captioned_clips_keep_their_length() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b) = (
            dir.join(format!("screenrust-caption-in-{id}.mp4")),
            dir.join(format!("screenrust-caption-out-{id}.mp4")),
        );
        let writer = Writer::create(&a, f, false, false).unwrap();
        let grey = vec![150u8; 320 * 192 * 3 / 2];
        for i in 0..30 {
            writer.video(&grey, i).unwrap();
        }
        writer.finish().unwrap();
        let captions = [("Nice shot".to_string(), 0.2, 0.6, 2)];
        export_captions(&a, &b, &[(0.0, 1.0)], &captions, true).unwrap();
        let length = duration(&b).unwrap();
        // The picture itself stays as it was; the band shows only while its caption does.
        // Which encoder runs decides whether a file starts one picture late, so the edges may move by one.
        let mut seen = Vec::new();
        decode_nv12(&b, 320, 192, |time, p| {
            seen.push((time as f64 / SECOND as f64, p[320 * 20 + 9], p[320 * 172 + 9]));
            Ok(())
        })
        .unwrap();
        for (t, above, band) in seen {
            assert!(above.abs_diff(150) < 8, "{t}: {above}");
            let edge = [0.2, 0.6].iter().any(|e: &f64| (t - e).abs() < 0.07);
            assert!(edge || (band < 60) == (0.2..0.6).contains(&t), "{t}: {band}");
        }
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
        assert!((length - 1.0).abs() < 0.2, "captioned clip is {length} s");
    }

    /// Sound comes in blocks of 21 ms: one that reaches past the cut must not come along.
    #[test]
    fn a_copy_ends_its_sound_at_the_cut() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b) = (dir.join(format!("screenrust-sound-in-{id}.mp4")), dir.join(format!("screenrust-sound-out-{id}.mp4")));
        // The card stores pictures in order, which a copy needs; without one there is nothing to test.
        let writer = Writer::create(&a, f, true, true).unwrap();
        for i in 0..90 {
            writer.video(&vec![(i % 100) as u8 + 60; 320 * 192 * 3 / 2], i).unwrap();
            writer.audio(&[500; 3200], i * 1600).unwrap();
        }
        writer.finish().unwrap();
        if splice(&a, &b, &[(0.0, 1.5)], &[], true).is_ok() {
            let source = reader(&b, false).unwrap();
            let at = first_stream(&source, &MFMediaType_Audio).unwrap();
            let (mut blocks, mut end) = (0, 0);
            loop {
                let r = read(&source, at).unwrap();
                if let Some(s) = r.sample {
                    blocks += 1;
                    end = r.time + unsafe { s.GetSampleDuration().unwrap() };
                }
                if r.flags & END != 0 {
                    break;
                }
            }
            assert!(blocks > 60 && end <= 3 * SECOND / 2 + SECOND / 1000, "{blocks} blocks to {end}");
            std::fs::remove_file(&b).unwrap();
        }
        std::fs::remove_file(a).unwrap();
    }

    /// 360 is not a multiple of 16, as 1080 is not: decoders pad such pictures below.
    #[test]
    fn an_export_keeps_the_colours_in_place() {
        startup().unwrap();
        let f = Format { width: 640, height: 360, fps: 30, bitrate: 4_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b) = (dir.join(format!("screenrust-colour-in-{id}.mp4")), dir.join(format!("screenrust-colour-out-{id}.mp4")));
        let writer = Writer::create(&a, f, false, false).unwrap();
        let mut picture = vec![120u8; 640 * 360 * 3 / 2];
        picture[640 * 360..][..640 * 90].fill(90); // the upper half in another colour
        picture[640 * 450..].fill(170);
        for i in 0..30 {
            writer.video(&picture, i).unwrap();
        }
        writer.finish().unwrap();
        for target in [Target::Same, Target::Quality(65, 4320), Target::Fit(5_000_000)] {
            for hardware in [true, false] {
                transcode(&a, &b, &[(0.1, 0.9)], target, hardware, true).unwrap();
                let mut seen = 0;
                decode_nv12(&b, 640, 360, |_, p| {
                    let row = |y: usize| p[640 * (360 + y) + 300];
                    let right = [(0, 90u8), (3, 90), (84, 90), (95, 170), (179, 170)];
                    assert!(right.iter().all(|&(y, c)| row(y).abs_diff(c) < 12), "{target:?} {hardware}: {:?}", right.map(|r| row(r.0)));
                    seen += 1;
                    Ok(())
                })
                .unwrap();
                assert!(seen > 10);
            }
        }
        for p in [a, b] {
            std::fs::remove_file(p).unwrap();
        }
    }

    /// The file writer lines up sound and picture, so it must be told when the sound is over.
    #[test]
    fn sound_that_ends_early_does_not_hold_up_an_export() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b) = (dir.join(format!("screenrust-short-in-{id}.mp4")), dir.join(format!("screenrust-short-out-{id}.mp4")));
        let writer = Writer::create(&a, f, true, false).unwrap();
        for i in 0..150 {
            writer.video(&vec![(i % 100) as u8 + 60; 320 * 192 * 3 / 2], i).unwrap();
            if i < 15 {
                writer.audio(&[0; 3200], i * 1600).unwrap();
            }
        }
        writer.finish().unwrap();
        let began = std::time::Instant::now();
        export_ranges(&a, &b, &[(0.0, 5.0)], Target::Fit(5_000_000), true).unwrap();
        assert!((duration(&b).unwrap() - 5.0).abs() < 0.2);
        export_captions(&a, &b, &[(0.0, 5.0)], &[("Hi".to_string(), 0.0, 1.0, 2)], true).unwrap();
        assert!((duration(&b).unwrap() - 5.0).abs() < 0.2);
        for p in [a, b] {
            std::fs::remove_file(p).unwrap();
        }
        assert!(began.elapsed().as_secs() < 15, "took {:?}", began.elapsed());
    }

    #[test]
    fn captions_keep_the_time_of_skipped_frames() {
        startup().unwrap();
        let f = Format { width: 320, height: 192, fps: 30, bitrate: 1_000_000 };
        let id = std::process::id();
        let dir = std::env::temp_dir();
        let (a, b) = (dir.join(format!("screenrust-still-in-{id}.mp4")), dir.join(format!("screenrust-still-out-{id}.mp4")));
        let writer = Writer::create(&a, f, false, false).unwrap();
        let grey = vec![150u8; 320 * 192 * 3 / 2];
        for i in 0..12 {
            writer.video(&grey, i * 10).unwrap(); // a still screen: 3 pictures a second for 4 s
        }
        writer.finish().unwrap();
        export_captions(&a, &b, &[(0.0, 1.0), (2.0, 4.0)], &[("Hi".to_string(), 0.0, 1.0, 2)], true).unwrap();
        let length = duration(&b).unwrap();
        for p in [a, b] {
            std::fs::remove_file(p).unwrap();
        }
        assert!((length - 2.7).abs() < 0.35, "captioned clip is {length} s of 3");
    }

    #[test]
    fn a_wav_wraps_pcm_with_its_format() {
        let out = wav(48_000, 2, 16, &[1, 2, 3, 4]);
        assert_eq!(&out[..4], b"RIFF");
        assert_eq!(&out[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(out[22..24].try_into().unwrap()), 2); // channels
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 4); // data length
        assert_eq!(&out[44..], [1, 2, 3, 4]);
    }

    #[test]
    fn the_clip_sound_decodes_to_a_wav() {
        startup().unwrap();
        let wav = wav_of(include_bytes!("../assets/clip.mp3")).expect("a decodable sound");
        assert_eq!(&wav[..4], b"RIFF");
        assert!(wav.len() > 44);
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

    #[test]
    fn a_smaller_picture_is_the_average_of_the_large_one() {
        for (old, new) in [((1920, 1080), (1280, 720)), ((1854, 638), (1394, 480)), ((640, 360), (80, 44)), ((1366, 768), (640, 358))] {
            let flat = [vec![200u8; old.0 * old.1], [90, 160].repeat(old.0 * old.1 / 4)].concat();
            let mut out = Vec::new();
            super::shrink(&flat, old, new, &mut out);
            assert!(out[..new.0 * new.1].iter().all(|&p| p == 200) && out[new.0 * new.1..].chunks(2).all(|p| p == [90, 160]), "{old:?}");
        }
        // Brighter to the right: every pixel is the mean of the three columns below it.
        let ramp: Vec<u8> = (0..6 * 6 * 3 / 2).map(|i| if i < 36 { (i % 6 * 30) as u8 } else { 128 }).collect();
        let mut out = Vec::new();
        super::shrink(&ramp, (6, 6), (2, 2), &mut out);
        assert!(out[0].abs_diff(30) <= 1 && out[1].abs_diff(120) <= 1, "{out:?}");
    }
}
