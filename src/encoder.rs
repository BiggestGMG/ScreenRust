//! One long-lived H.264 encoder and one AAC encoder, driven directly (not through the
//! sink writer), so compressed packets can be kept in memory and muxed only when saved.
//! Frames go to a hardware encoder as graphics-card textures: nothing is copied to the CPU.
use crate::media::{self, Format};
use crate::record::RATE;
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use windows::{
    Win32::Graphics::Direct3D11::ID3D11Texture2D,
    Win32::Media::MediaFoundation::*,
    Win32::System::Com::CoTaskMemFree,
    core::{GUID, Interface, Result, VARIANT},
};

pub const SECOND: i64 = 10_000_000;

/// The compressed picture format. H.264 plays everywhere; the others are smaller.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn subtype(self) -> GUID {
        match self {
            Codec::H264 => MFVideoFormat_H264,
            Codec::Hevc => MFVideoFormat_HEVC,
            Codec::Av1 => MFVideoFormat_AV1,
        }
    }
}

/// Whether this PC can encode `codec` at all.
pub fn available(codec: Codec) -> bool {
    if media::startup().is_err() {
        return false;
    }
    let hardware = transforms(
        MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE, MFMediaType_Video, Some(MFVideoFormat_NV12),
        codec.subtype(),
    );
    if !hardware.is_empty() {
        return true;
    }
    // The processor encoder is the last resort, and only H.264 is sure to exist there.
    codec == Codec::H264
        && !transforms(
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, MFMediaType_Video, Some(MFVideoFormat_NV12),
            codec.subtype(),
        )
        .is_empty()
}

/// One compressed frame or block of sound. Cheap to clone: the bytes are shared.
#[derive(Clone)]
pub struct Packet {
    pub data: Arc<[u8]>,
    pub time: i64,
    pub key: bool,
    pub epoch: u32, // counts size changes: a file cannot mix sizes
}

fn transforms(category: GUID, flags: MFT_ENUM_FLAG, major: GUID, input: Option<GUID>, output: GUID) -> Vec<IMFActivate> {
    let kind = |subtype| MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: subtype };
    let (input, output) = (input.map(kind), kind(output));
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    let mut out = Vec::new();
    unsafe {
        let listed = MFTEnumEx(
            category, flags | MFT_ENUM_FLAG_SORTANDFILTER, input.as_ref().map(|i| i as *const _), Some(&output),
            &mut list, &mut count,
        );
        if listed.is_ok() && !list.is_null() {
            for i in 0..count as usize {
                out.extend(std::ptr::read(list.add(i)));
            }
            CoTaskMemFree(Some(list as *const _));
        }
    }
    out
}

/// Copy the bytes out of a sample, so the encoder gets its buffer back at once.
fn packet(sample: &IMFSample) -> Result<Packet> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut data, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut data, None, Some(&mut len))?;
        let bytes: Arc<[u8]> = std::slice::from_raw_parts(data, len as usize).into();
        buffer.Unlock()?;
        let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).is_ok_and(|v| v != 0);
        Ok(Packet { data: bytes, time: sample.GetSampleTime()?, key, epoch: 0 })
    }
}

/// Ask a transform for its next output; None when it has nothing ready.
fn pull(transform: &IMFTransform) -> Result<Option<IMFSample>> {
    unsafe {
        let info = transform.GetOutputStreamInfo(0)?;
        let provided = info.dwFlags
            & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32
            != 0;
        let ours = if provided {
            None
        } else {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 16))?)?;
            Some(s)
        };
        let mut output = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(ours), ..Default::default() }];
        let mut status = 0;
        let result = transform.ProcessOutput(0, &mut output, &mut status);
        let sample = ManuallyDrop::take(&mut output[0].pSample);
        drop(ManuallyDrop::take(&mut output[0].pEvents));
        match result {
            Ok(()) => Ok(sample),
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                let changed = transform.GetOutputAvailableType(0, 0)?;
                transform.SetOutputType(0, &changed, 0)?;
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

pub struct Video {
    transform: IMFTransform,
    /// Present for hardware encoders, which run asynchronously.
    events: Option<IMFMediaEventGenerator>,
    wanted: u32, // inputs the encoder has asked for
    waiting: VecDeque<IMFSample>,
    empty: bool, // no pictures inside
    codec: Option<ICodecAPI>,
}

impl Drop for Video {
    /// A hardware encoder works on threads of its own. Released with pictures still inside, it can
    /// be busy on one when its memory goes, and that takes the whole program down.
    fn drop(&mut self) {
        if self.hardware() {
            self.waiting.clear();
            if !self.empty {
                // Shorter than usual: a card that stopped answering must not hold up the rest.
                let _ = self.drain_within(1, &mut Vec::new());
            }
            unsafe {
                let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
                if let Ok(encoder) = self.transform.cast::<IMFShutdown>() {
                    let _ = encoder.Shutdown();
                }
            }
        }
    }
}

impl Video {
    /// `manager` shares the capture's graphics device; None forces the processor encoder.
    pub fn new(manager: Option<&IMFDXGIDeviceManager>, f: Format, codec: Codec) -> Result<Video> {
        let subtype = codec.subtype();
        if let Some(manager) = manager {
            let found = transforms(
                MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE, MFMediaType_Video, Some(MFVideoFormat_NV12),
                subtype,
            );
            for activate in found {
                if let Ok(video) = unsafe { activate.ActivateObject() }.and_then(|t| Self::configure(t, Some(manager), true, f, codec)) {
                    return Ok(video);
                }
            }
        }
        let found = transforms(
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, MFMediaType_Video, Some(MFVideoFormat_NV12),
            subtype,
        );
        let activate = found.first().ok_or_else(windows::core::Error::empty)?;
        Self::configure(unsafe { activate.ActivateObject()? }, None, false, f, codec)
    }

    /// An encoder for work on files, fed from system memory: on the card or on the processor.
    pub fn for_files(f: Format, codec: Codec, card: bool) -> Result<Video> {
        if !card {
            return Self::new(None, f, codec);
        }
        let found = transforms(
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE, MFMediaType_Video, Some(MFVideoFormat_NV12),
            codec.subtype(),
        );
        for activate in found {
            if let Ok(video) = unsafe { activate.ActivateObject() }.and_then(|t| Self::configure(t, None, true, f, codec)) {
                return Ok(video);
            }
        }
        Err(windows::core::Error::empty())
    }

    fn configure(transform: IMFTransform, manager: Option<&IMFDXGIDeviceManager>, hardware: bool, f: Format, codec: Codec) -> Result<Video> {
        unsafe {
            if hardware {
                transform.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            }
            if let Some(manager) = manager {
                transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            }
            let events = if hardware { Some(transform.cast()?) } else { None };
            let codec_api = transform.cast::<ICodecAPI>().ok();
            if let Some(codec_api) = &codec_api {
                // No reordering delay, and the frame rate is kept steady by rate control.
                let _ = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
                let _ = codec_api.SetValue(
                    &CODECAPI_AVEncCommonRateControlMode,
                    &VARIANT::from(eAVEncCommonRateControlMode_UnconstrainedVBR.0 as u32),
                );
                let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(f.bitrate));
                let _ = codec_api.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(f.fps));
                // Encoders favor speed by default; these spend the spare time on smaller files.
                let _ = codec_api.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(75u32));
                let _ = codec_api.SetValue(&CODECAPI_AVEncH264CABACEnable, &VARIANT::from(true));
            }
            let out = media::video_type(&codec.subtype(), f)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, f.bitrate)?;
            if codec == Codec::H264 {
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            transform.SetOutputType(0, &out, 0)?;
            transform.SetInputType(0, &media::video_type(&MFVideoFormat_NV12, f)?, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Video { transform, events, wanted: 0, waiting: VecDeque::new(), empty: true, codec: codec_api })
        }
    }

    pub fn hardware(&self) -> bool {
        self.events.is_some()
    }

    /// The type a muxer needs, including the stream header. Valid after the first packet.
    pub fn output_type(&self) -> Result<IMFMediaType> {
        unsafe { self.transform.GetOutputCurrentType(0) }
    }

    /// False when the encoder is too far behind to take another frame.
    pub fn ready(&self) -> bool {
        self.waiting.len() < 4
    }

    pub fn encode(&mut self, sample: IMFSample, keyframe: bool, out: &mut Vec<Packet>) -> Result<()> {
        if keyframe && let Some(codec) = &self.codec {
            let _ = unsafe { codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) };
        }
        self.waiting.push_back(sample);
        self.poll(out)
    }

    /// Finish every frame still inside the encoder. Nothing may be encoded afterwards.
    pub fn drain(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        self.drain_within(10, out)
    }

    fn drain_within(&mut self, seconds: u64, out: &mut Vec<Packet>) -> Result<()> {
        let started = std::time::Instant::now();
        while !self.waiting.is_empty() && started.elapsed().as_secs() < 5 {
            self.poll(out)?;
            unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
        }
        self.empty = true;
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        let Some(events) = &self.events else {
            while let Some(done) = pull(&self.transform)? {
                out.push(packet(&done)?);
            }
            return Ok(());
        };
        while started.elapsed().as_secs() < seconds {
            match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => {
                    let kind = unsafe { event.GetType()? };
                    if kind == METransformDrainComplete.0 as u32 {
                        return Ok(());
                    }
                    if kind == METransformHaveOutput.0 as u32
                        && let Some(done) = pull(&self.transform)?
                    {
                        out.push(packet(&done)?);
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => unsafe { windows_sys::Win32::System::Threading::Sleep(1) },
                Err(e) => return Err(e),
            }
        }
        Err(windows::core::Error::empty())
    }

    /// Hand over waiting frames and collect finished packets, without blocking.
    pub fn poll(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        let Some(events) = &self.events else {
            while let Some(sample) = self.waiting.pop_front() {
                self.empty = false;
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
                while let Some(done) = pull(&self.transform)? {
                    out.push(packet(&done)?);
                }
            }
            return Ok(());
        };
        loop {
            match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => {
                    let kind = unsafe { event.GetType()? };
                    if kind == METransformNeedInput.0 as u32 {
                        self.wanted += 1;
                    } else if kind == METransformHaveOutput.0 as u32
                        && let Some(done) = pull(&self.transform)?
                    {
                        out.push(packet(&done)?);
                    }
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {}
                Err(e) => return Err(e),
            }
            if self.wanted > 0
                && let Some(sample) = self.waiting.pop_front()
            {
                self.empty = false;
                unsafe { self.transform.ProcessInput(0, &sample, 0)? };
                self.wanted -= 1;
                continue;
            }
            // Stop when the queue of events is empty.
            match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => {
                    let kind = unsafe { event.GetType()? };
                    if kind == METransformNeedInput.0 as u32 {
                        self.wanted += 1;
                    } else if kind == METransformHaveOutput.0 as u32
                        && let Some(done) = pull(&self.transform)?
                    {
                        out.push(packet(&done)?);
                    }
                }
                Err(_) => return Ok(()),
            }
        }
    }
}

pub struct Audio {
    transform: IMFTransform,
    pcm_bytes: Vec<u8>, // reused for every block
}

impl Audio {
    pub fn new() -> Result<Audio> {
        let found = transforms(
            MFT_CATEGORY_AUDIO_ENCODER, MFT_ENUM_FLAG_SYNCMFT, MFMediaType_Audio, Some(MFAudioFormat_PCM),
            MFAudioFormat_AAC,
        );
        let activate = found.first().ok_or_else(windows::core::Error::empty)?;
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let out = media::audio_type(&MFAudioFormat_AAC)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, media::AUDIO_BYTES)?;
            transform.SetOutputType(0, &out, 0)?;
            let input = media::audio_type(&MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4)?;
            transform.SetInputType(0, &input, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Audio { transform, pcm_bytes: Vec::new() })
        }
    }

    pub fn output_type(&self) -> Result<IMFMediaType> {
        unsafe { self.transform.GetOutputCurrentType(0) }
    }

    /// `first` is the index of the first stereo sample.
    pub fn encode(&mut self, pcm: &[i16], first: u64, out: &mut Vec<Packet>) -> Result<()> {
        self.pcm_bytes.clear();
        for s in pcm {
            self.pcm_bytes.extend_from_slice(&s.to_le_bytes());
        }
        let time = |n: u64| n as i64 * SECOND / RATE as i64;
        let input = media::sample(&self.pcm_bytes, time(first), time(pcm.len() as u64 / 2))?;
        unsafe { self.transform.ProcessInput(0, &input, 0)? };
        while let Some(done) = pull(&self.transform)? {
            out.push(packet(&done)?);
        }
        Ok(())
    }
}

/// A frame already in system memory, for the processor encoder.
pub fn memory_frame(nv12: &[u8], time: i64, duration: i64) -> Result<IMFSample> {
    media::sample(nv12, time, duration)
}

/// Frames that live on the graphics card. A frame returns to the pool when the encoder
/// releases it.
pub struct Pool {
    allocator: IMFVideoSampleAllocatorEx,
}

impl Pool {
    pub fn new(manager: &IMFDXGIDeviceManager, f: Format) -> Result<Pool> {
        unsafe {
            let mut raw = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw)?;
            let allocator = IMFVideoSampleAllocatorEx::from_raw(raw);
            allocator.SetDirectXManager(manager)?;
            let attributes = media::attributes(&[])?;
            attributes.SetUINT32(&MF_SA_D3D11_BINDFLAGS, 0x20)?; // render target
            attributes.SetUINT32(&MF_SA_D3D11_USAGE, 0)?;
            allocator.InitializeSampleAllocatorEx(2, 12, &attributes, &media::video_type(&MFVideoFormat_NV12, f)?)?;
            Ok(Pool { allocator })
        }
    }

    /// A free frame and its texture, or None while the encoder holds them all.
    pub fn frame(&self) -> Result<Option<(IMFSample, ID3D11Texture2D)>> {
        unsafe {
            let Ok(sample) = self.allocator.AllocateSample() else { return Ok(None) };
            let buffer = sample.GetBufferByIndex(0)?;
            // The encoder rejects a buffer that says it is empty.
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            let surface: IMFDXGIBuffer = buffer.cast()?;
            let mut raw = std::ptr::null_mut();
            surface.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            Ok(Some((sample, ID3D11Texture2D::from_raw(raw))))
        }
    }
}

/// Writes already-compressed packets into an MP4.
pub struct Muxer {
    sink: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    mic: Option<u32>,
    start: i64,
    held: Option<Packet>, // a frame's length is known when the next one arrives
}

// SAFETY: the sink writer is free-threaded and the muxer is its only user.
unsafe impl Send for Muxer {}

impl Muxer {
    /// Times in the file count from `start`.
    pub fn create(
        path: &std::path::Path, video: &IMFMediaType, audio: Option<&IMFMediaType>, mic: Option<&IMFMediaType>, start: i64,
    ) -> Result<Muxer> {
        let sink = media::sink(path, false, true)?;
        unsafe {
            let v = sink.AddStream(video)?;
            sink.SetInputMediaType(v, video, None)?;
            let add = |kind: Option<&IMFMediaType>| match kind {
                Some(kind) => {
                    let index = sink.AddStream(kind).ok()?;
                    sink.SetInputMediaType(index, kind, None).ok()?;
                    Some(index)
                }
                None => None,
            };
            let a = add(audio);
            let m = add(mic);
            sink.BeginWriting()?;
            Ok(Muxer { sink, video: v, audio: a, mic: m, start, held: None })
        }
    }

    fn write(&self, stream: u32, p: &Packet, duration: i64) -> Result<()> {
        let sample = media::sample(&p.data, (p.time - self.start).max(0), duration.max(1))?;
        unsafe {
            if p.key {
                sample.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            self.sink.WriteSample(stream, &sample)
        }
    }

    pub fn video(&mut self, p: Packet) -> Result<()> {
        if let Some(last) = self.held.replace(p) {
            let next = self.held.as_ref().map_or(last.time, |n| n.time);
            self.write(self.video, &last, next - last.time)?;
        }
        Ok(())
    }

    pub fn audio(&mut self, p: &Packet) -> Result<()> {
        let Some(stream) = self.audio else { return Ok(()) };
        // An AAC packet is 1024 samples.
        self.write(stream, p, 1024 * SECOND / RATE as i64)
    }

    pub fn mic(&mut self, p: &Packet) -> Result<()> {
        let Some(stream) = self.mic else { return Ok(()) };
        self.write(stream, p, 1024 * SECOND / RATE as i64)
    }

    /// `end` is when the last picture stops showing.
    pub fn finish(mut self, end: i64) -> Result<()> {
        if let Some(last) = self.held.take() {
            self.write(self.video, &last, end - last.time)?;
        }
        unsafe { self.sink.Finalize() }
    }
}

/// A piece of the replay buffer that fits in one file.
pub struct Part {
    pub video: Vec<Packet>,
    pub audio: Vec<Packet>,
    pub mic: Vec<Packet>, // empty unless it has its own track
    pub epoch: u32,
    pub end: i64, // when its last picture stops showing
}

/// The replay buffer: compressed video and sound of the last moments, held in memory.
#[derive(Default)]
pub struct Ring {
    pub video: VecDeque<Packet>,
    pub audio: VecDeque<Packet>,
    pub mic: VecDeque<Packet>, // the microphone alone, when it is its own track
}

impl Ring {
    /// Drop whole groups of pictures that are older than `keep` allows.
    pub fn trim(&mut self, now: i64, keep: i64) {
        let oldest = now - keep;
        while let Some(next) = self.video.iter().skip(1).position(|p| p.key).map(|i| i + 1) {
            if self.video[next].time > oldest {
                break;
            }
            self.video.drain(..next);
        }
        let start = self.video.front().map_or(oldest, |p| p.time);
        for track in [&mut self.audio, &mut self.mic] {
            while track.front().is_some_and(|p| p.time < start) {
                track.pop_front();
            }
        }
    }

    /// Where the newest size begins.
    pub fn current(&self) -> usize {
        let epoch = self.video.back().map_or(0, |p| p.epoch);
        self.video.iter().rposition(|p| p.epoch != epoch).map_or(0, |i| i + 1)
    }

    /// The last `keep` of the buffer, oldest first, each part beginning on a keyframe. There is
    /// one part for each size the video had, because a file cannot change size.
    pub fn last(&self, now: i64, keep: i64) -> Vec<Part> {
        let oldest = now - keep;
        let mut parts: Vec<Part> = Vec::new();
        let (mut to, mut end) = (self.video.len(), now);
        while to > 0 && end > oldest {
            let epoch = self.video[to - 1].epoch;
            let from = (0..to).rfind(|&i| self.video[i].epoch != epoch).map_or(0, |i| i + 1);
            let first = (from..to).rfind(|&i| self.video[i].key && self.video[i].time <= oldest).unwrap_or(from);
            let video: Vec<Packet> = self.video.range(first..to).skip_while(|p| !p.key).cloned().collect();
            if let Some(start) = video.first().map(|p| p.time) {
                // What is left of an older size can be too short to be worth a file.
                if parts.is_empty() || end - start.max(oldest) >= SECOND {
                    let within = |p: &&Packet| p.time >= start && p.time < end;
                    let [audio, mic] = [&self.audio, &self.mic].map(|t| t.iter().filter(within).cloned().collect());
                    parts.push(Part { video, audio, mic, epoch, end });
                }
            }
            (to, end) = (from, self.video[from].time);
        }
        // Asked for just after a change: a few pictures of the new size are no clip.
        if parts.len() > 1 && now - parts[0].video[0].time < SECOND {
            parts.remove(0);
        }
        parts.reverse();
        parts
    }

    pub fn bytes(&self) -> usize {
        self.video.iter().chain(&self.audio).chain(&self.mic).map(|p| p.data.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> Ring {
        let packet = |i: i64, key| Packet { data: [0u8; 10].into(), time: i * SECOND / 10, key, epoch: 0 };
        // 10 frames a second for 6 seconds, a keyframe every second.
        Ring {
            video: (0..60).map(|i| packet(i, i % 10 == 0)).collect(),
            audio: (0..60).map(|i| packet(i, true)).collect(),
            mic: VecDeque::new(),
        }
    }

    #[test]
    fn a_size_change_starts_a_new_clip() {
        let mut r = ring();
        // The picture changed size at 4 s: only what follows can go in one file.
        for p in r.video.iter_mut().filter(|p| p.time >= 4 * SECOND) {
            p.epoch = 1;
        }
        assert_eq!(r.current(), 40);
        let shape = |parts: Vec<Part>| -> Vec<_> {
            parts.iter().map(|p| (p.epoch, p.video[0].time, p.video.len(), p.audio.len(), p.end)).collect()
        };
        // The part before the change is kept as well, with only its own sound.
        assert_eq!(shape(r.last(6 * SECOND, 5 * SECOND)), [(0, SECOND, 30, 30, 4 * SECOND), (1, 4 * SECOND, 20, 20, 6 * SECOND)]);
        // The other way round: the new size has only just begun.
        assert_eq!(shape(r.last(4 * SECOND + SECOND / 2, 3 * SECOND)), [(0, SECOND, 30, 30, 4 * SECOND)]);
        // Half a second of the old size is not worth a file, and none of it is nothing to save.
        assert_eq!(shape(r.last(6 * SECOND, 5 * SECOND / 2)), [(1, 4 * SECOND, 20, 20, 6 * SECOND)]);
        assert_eq!(shape(r.last(6 * SECOND, SECOND)), [(1, 5 * SECOND, 10, 10, 6 * SECOND)]);
    }

    #[test]
    fn keeps_just_enough_and_starts_on_a_keyframe() {
        let mut r = ring();
        r.trim(6 * SECOND, 3 * SECOND);
        assert_eq!((r.video[0].time, r.audio[0].time, r.video.len()), (3 * SECOND, 3 * SECOND, 30));
        assert_eq!(r.bytes(), 600);
        let Part { video, audio, .. } = r.last(6 * SECOND, SECOND * 3 / 2).pop().unwrap();
        // 1.5 s back is 4.5 s; the keyframe before it is at 4 s.
        assert_eq!((video[0].time, audio[0].time, video.len()), (4 * SECOND, 4 * SECOND, 20));
    }

    #[test]
    fn the_microphone_track_is_kept_in_step() {
        let mut r = ring();
        r.mic = r.audio.clone();
        r.trim(6 * SECOND, 3 * SECOND);
        assert_eq!((r.mic[0].time, r.mic.len()), (3 * SECOND, 30));
        assert_eq!(r.bytes(), 900); // pictures, sound and mic
        let mic = r.last(6 * SECOND, SECOND).pop().unwrap().mic;
        assert_eq!((mic[0].time, mic.len()), (5 * SECOND, 10));
    }
}
