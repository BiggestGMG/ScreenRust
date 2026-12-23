//! Screen and sound capture on a background thread.
//!
//! One encoder runs for the whole session. The replay buffer is its compressed output held
//! in memory; saving a clip only writes those packets to a file.
//! Capture uses DXGI desktop duplication, so nothing is injected into games.
use crate::gpu::{self, Screen};
use crate::encoder::{self, Audio, Codec, Muxer, Packet, Pool, Ring, SECOND, Video};
use crate::media::{self, Format};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc::{Receiver, Sender, channel}};
use std::time::{Duration, Instant};
use std::{collections::VecDeque, thread::JoinHandle};
use windows::{
    Win32::Media::MediaFoundation::IMFMediaType,
    Win32::Media::Audio::*,
    Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
    core::{Interface, PCWSTR, Result, implement},
};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, Sleep, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging::GetWindowThreadProcessId};

pub const RATE: u32 = 48_000;
/// Picture heights and frame rates offered in the menus.
pub const RESOLUTIONS: [u32; 6] = [360, 480, 720, 1080, 1440, 2160];
pub const RATES: [u32; 7] = [15, 24, 30, 60, 120, 144, 240];

/// Video bits per second: more for a bigger or smoother picture, but less than in proportion.
/// `quality` scales it up or down for the same picture.
pub fn bitrate(height: u32, fps: u32, quality: f64) -> u32 {
    let size = (height as f64 / 720.0).powf(1.7);
    let rate = (fps as f64 / 30.0).powf(0.7);
    (2_500_000.0 * size * rate * quality) as u32
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Config {
    pub resolution: usize, // index into RESOLUTIONS
    pub rate: usize,       // index into RATES
    pub sound: bool,
    pub mic: bool,
    pub keep: u32,   // seconds the replay buffer holds
    pub exact: bool, // clips are exactly `keep` long, not back to the keyframe before
    pub favor_recording: bool, // otherwise the game gets the card and processor first
    pub monitor: u32,
    pub window: isize,   // 0 records the whole screen
    pub app_sound: bool, // only the recorded window's sound
    pub codec: usize,    // index into crate::video::CODECS
    pub quality: usize,  // index into crate::video::QUALITY
    pub separate_mic: bool, // write the microphone as its own audio track
    pub border: bool, // the yellow border around a recorded window; off cuts it out of the screen on Windows 10
}

/// The strings are the game or app name that goes into the file name.
pub enum Command {
    Clip(String),
    Start,
    Stop(String),
    Quit,
}

// Live controls: changing them must not restart the recorder and lose the replay buffer.
pub static GAME_VOLUME: AtomicU32 = AtomicU32::new(100); // percent
pub static MIC_VOLUME: AtomicU32 = AtomicU32::new(100);
pub static MIC_MUTED: AtomicBool = AtomicBool::new(false);
/// Push-to-talk keys packed into bytes; 0 means the mic is always on.
pub static TALK_KEYS: AtomicU64 = AtomicU64::new(0);

fn mic_volume() -> u32 {
    let talk = TALK_KEYS.load(Relaxed).to_le_bytes();
    let held = talk.iter().all(|&k| k == 0 || unsafe { GetAsyncKeyState(k as i32) } < 0);
    if MIC_MUTED.load(Relaxed) || !held { 0 } else { MIC_VOLUME.load(Relaxed) }
}

pub enum Event {
    Saved(PathBuf),
    Failed(String),
    Warning(String),
    /// A sound source is gone; the recording goes on without it until it is back.
    Silent(&'static str),
}

pub struct Recorder {
    send: Sender<Command>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// `report` is called from the capture thread.
    pub fn start(config: Config, folder: PathBuf, report: impl Fn(Event) + Clone + Send + 'static) -> Recorder {
        let (send, receive) = channel();
        let thread = std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = run(config, &folder, &receive, &report) {
                report(Event::Failed(format!("Recording stopped: {}", e.message())));
            }
        });
        Recorder { send, thread: Some(thread) }
    }

    pub fn send(&self, command: Command) {
        let _ = self.send.send(command); // a dead thread has already reported why
    }

    /// False once capture has failed.
    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.send(Command::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------- picture

/// Let the clip begin exactly at `t0`, though a video can only start on a keyframe. The pictures
/// before the cut stay, because later ones are built on them, but all of them pass within half a
/// frame. Nothing is decoded or encoded, so this costs nothing and works in every player.
fn hurry(video: &mut [Packet], t0: i64, step: i64) {
    // The clip opens with the picture nearest the cut, so the rest is at least half a frame away.
    let early = video.iter().take_while(|p| p.time <= t0 + step / 2).count();
    for (i, p) in video[..early].iter_mut().enumerate() {
        p.time = t0 + step / 2 * i as i64 / early as i64;
    }
}

/// Write the packets as a clip that begins at `start`.
fn save(
    video: Vec<Packet>, audio: &[Packet], mic: &[Packet], kinds: &(Kind, Option<Kind>, Option<Kind>), start: i64, end: i64, out: &Path,
) -> Result<()> {
    let mut muxer = Muxer::create(out, &kinds.0.0, kinds.1.as_ref().map(|k| &k.0), kinds.2.as_ref().map(|k| &k.0), start)?;
    for p in video {
        muxer.video(p)?;
    }
    for p in audio.iter().filter(|p| p.time >= start) {
        muxer.audio(p)?;
    }
    for p in mic.iter().filter(|p| p.time >= start) {
        muxer.mic(p)?;
    }
    muxer.finish(end)
}

/// A media type handed to the save thread.
struct Kind(IMFMediaType);
// SAFETY: a media type is a plain attribute store that nobody changes after it is made.
unsafe impl Send for Kind {}

/// Width and height of the video for a screen: never enlarged, always even.
pub fn output_size(width: u32, height: u32, target: u32) -> (u32, u32) {
    let h = target.min(height);
    ((width * h / height) & !1, h & !1)
}

/// Scale a BGRA image down and convert it to NV12 (BT.709, limited range).
pub fn to_nv12(src: &[u8], (sw, sh): (u32, u32), (dw, dh): (u32, u32), out: &mut Vec<u8>) {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    out.resize(dw * dh * 3 / 2, 0);
    let columns: Vec<(usize, usize)> =
        (0..dw).map(|x| (x * sw / dw * 4, (x * sw / dw + usize::from(sw > dw)).min(sw - 1) * 4)).collect();
    let (luma, chroma) = out.split_at_mut(dw * dh);
    for y in 0..dh {
        let top = y * sh / dh;
        let a = &src[top * sw * 4..][..sw * 4];
        let b = &src[(top + usize::from(sh > dh)).min(sh - 1) * sw * 4..][..sw * 4];
        for (x, &(l, r)) in columns.iter().enumerate() {
            // Average a 2 x 2 patch so downscaled text stays readable.
            let mix = |c: usize| (a[l + c] as i32 + a[r + c] as i32 + b[l + c] as i32 + b[r + c] as i32 + 2) >> 2;
            let (blue, green, red) = (mix(0), mix(1), mix(2));
            luma[y * dw + x] = (16 + ((47 * red + 157 * green + 16 * blue + 128) >> 8)) as u8;
            if y % 2 == 0 && x % 2 == 0 {
                let at = y / 2 * dw + x;
                chroma[at] = (128 + ((-26 * red - 86 * green + 112 * blue + 128) >> 8)) as u8;
                chroma[at + 1] = (128 + ((112 * red - 102 * green - 10 * blue + 128) >> 8)) as u8;
            }
        }
    }
}

/// Scale an NV12 picture to BGRA, for the GIF encoder (nearest neighbor).
pub fn nv12_to_bgra(src: &[u8], (sw, sh): (u32, u32), (dw, dh): (u32, u32), out: &mut Vec<u8>) {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    out.clear();
    out.resize(dw * dh * 4, 255);
    let (luma, chroma) = src.split_at(sw * sh);
    for y in 0..dh {
        let sy = y * sh / dh;
        for x in 0..dw {
            let sx = x * sw / dw;
            let (u, v) = (chroma[sy / 2 * sw + sx / 2 * 2] as i32 - 128, chroma[sy / 2 * sw + sx / 2 * 2 + 1] as i32 - 128);
            let c = (luma[sy * sw + sx] as i32 - 16).max(0) * 298;
            let at = (y * dw + x) * 4;
            out[at] = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            out[at + 1] = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            out[at + 2] = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
        }
    }
}

// ---------------------------------------------------------------- sound

/// The device Windows plays on or listens to now.
fn default_device(loopback: bool) -> Result<IMMDevice> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        #[cfg(test)]
        if let Some(id) = TEST_DEVICE.lock().unwrap().as_ref() {
            return devices.GetDevice(&windows::core::HSTRING::from(id));
        }
        devices.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole)
    }
}

#[cfg(test)]
static TEST_DEVICE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// A sound source that comes back: Windows ends a stream for good when its device is unplugged,
/// taken over or set up again, and a stream stays on the old device when the default changes.
struct Ear {
    loopback: bool,
    source: Option<Source>,
    opened: Receiver<Result<Source>>,
    lost: Arc<AtomicBool>, // asks for a new source; the thread ends when only it holds this
    told: bool,
}

impl Ear {
    /// Devices are opened on a thread of their own: it can take long enough to drop pictures.
    fn new(loopback: bool, process: Option<u32>) -> Ear {
        let (send, opened) = channel();
        let lost = Arc::new(AtomicBool::new(false));
        let ask = lost.clone();
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut open = None; // which device; one program's sound does not depend on it
            while Arc::strong_count(&ask) > 1 {
                let wanted = match process {
                    Some(_) => Some(String::new()),
                    None => default_device(loopback).and_then(|d| unsafe { device_id(&d) }).ok(),
                };
                if ask.swap(false, Relaxed) || open.is_none() || open != wanted {
                    let source = Source::open(loopback, process);
                    open = wanted.filter(|_| source.is_ok());
                    if send.send(source).is_err() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Ear { loopback, source: None, opened, lost, told: false }
    }

    /// Take in new sound. True when the source has just gone and could not be opened again.
    fn pull(&mut self) -> bool {
        let mut gone = false;
        for source in self.opened.try_iter() {
            gone = source.is_err() && !self.told;
            self.told = source.is_err();
            self.source = source.ok();
        }
        if self.source.as_mut().is_some_and(|s| s.pull().is_err()) {
            self.source = None;
            self.lost.store(true, Relaxed);
        }
        gone
    }
}

unsafe fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        Ok(text.unwrap_or_default())
    }
}

struct Source {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    queue: VecDeque<i16>,
}

// SAFETY: made and used on threads of the same multithreaded apartment, by one at a time.
unsafe impl Send for Source {}

impl Source {
    /// `loopback` records what the speakers play, otherwise the default microphone.
    /// With `process`, loopback hears only that program and the ones it started.
    fn open(loopback: bool, process: Option<u32>) -> Result<Source> {
        unsafe {
            let client: IAudioClient = match process {
                Some(id) => process_client(id)?,
                None => default_device(loopback)?.Activate(CLSCTX_ALL, None)?,
            };
            let format = WAVEFORMATEX {
                wFormatTag: 1, // PCM
                nChannels: 2,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if loopback {
                flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
            }
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, &format, None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            Ok(Source { client, capture, queue: VecDeque::new() })
        }
    }

    /// An error means that this stream will never give sound again.
    fn pull(&mut self) -> Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let n = frames as usize * 2;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    self.queue.extend(std::iter::repeat_n(0, n));
                } else {
                    self.queue.extend(std::slice::from_raw_parts(data.cast::<i16>(), n));
                }
                let _ = self.capture.ReleaseBuffer(frames);
            }
        }
        // Never let a clock difference build up more than half a second of delay.
        let extra = self.queue.len().saturating_sub(RATE as usize);
        self.queue.drain(..extra & !1);
        Ok(())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Option<&IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// An audio client that hears one process tree (Windows 10 2004 and newer).
fn process_client(process: u32) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: process,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // A PROPVARIANT holding a byte blob (VT_BLOB = 65) that points at `params`.
    #[repr(C)]
    struct Blob {
        kind: u16,
        reserved: [u16; 3],
        size: u32,
        data: *mut u8,
    }
    let blob = Blob {
        kind: 65,
        reserved: [0; 3],
        size: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: (&raw mut params).cast(),
    };
    let (send, receive) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(send).into();
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK as PCWSTR,
            &IAudioClient::IID,
            Some((&raw const blob).cast()),
            &handler,
        )?;
        receive.recv_timeout(Duration::from_secs(3)).map_err(|_| windows::core::Error::empty())?;
        let (mut status, mut client) = (windows::core::HRESULT(0), None);
        operation.GetActivateResult(&mut status, &mut client)?;
        status.ok()?;
        client.ok_or_else(windows::core::Error::empty)?.cast()
    }
}

/// Exactly `samples` stereo samples: the sources mixed, silence where one has nothing.
/// (Loopback delivers no data at all while nothing is playing.) The buffer is reused.
pub fn mix(queues: &mut [(&mut VecDeque<i16>, u32)], samples: usize, out: &mut Vec<i16>) {
    out.clear();
    out.resize(samples * 2, 0);
    for (q, percent) in queues {
        let n = q.len().min(out.len());
        for (slot, sample) in out.iter_mut().zip(q.drain(..n)) {
            let scaled = (sample as i32 * *percent as i32 / 100).clamp(i16::MIN as i32, i16::MAX as i32);
            *slot = slot.saturating_add(scaled as i16);
        }
    }
}

// ---------------------------------------------------------------- the loop

/// How early a frame may be taken. Screen refreshes and the clock never line up exactly.
const EARLY: Duration = Duration::from_millis(4);

/// Wait for the next frame by following the screen's refresh. A precise timer here cost a
/// busy game about 10% of its frame rate in testing; this costs next to nothing.
fn wait_for(next: Instant) {
    while Instant::now() + EARLY < next {
        let started = Instant::now();
        let waited = unsafe { DwmFlush() } == 0 && started.elapsed() >= Duration::from_millis(1);
        if !waited {
            // No refresh to follow (display asleep): the ordinary, coarse sleep.
            unsafe { Sleep(10) };
        }
    }
}

/// The video size for a picture of `content`: its own shape, capped at `target` tall.
fn fit_size(content: (u32, u32), target: u32) -> (u32, u32) {
    let (w, h) = output_size(content.0, content.1, target);
    // Encoders reject very small pictures; a tiny window gets black bars instead.
    (w.max(192), h.max(128))
}

/// Whether `wanted` is different enough from `now` to be worth a new video (3% either way).
fn size_changed(now: (u32, u32), wanted: (u32, u32)) -> bool {
    now.0.abs_diff(wanted.0) * 33 > now.0 || now.1.abs_diff(wanted.1) * 33 > now.1
}

/// Where this recorder's frames are made and encoded.
struct Pipeline {
    video: Video,
    pool: Option<Pool>, // graphics-card frames, for a hardware encoder
    codec: Codec,       // what actually runs, which may not be the one asked for
}

fn pipeline(screen: &Screen, format: Format, codec: Codec) -> Result<Pipeline> {
    let manager = match screen.on_card().then(|| screen.manager()).and_then(Result::ok) {
        Some(manager) => manager,
        None => return Ok(Pipeline { video: Video::new(None, format, codec)?, pool: None, codec }),
    };
    let mut wanted = vec![codec];
    if codec != Codec::H264 {
        wanted.push(Codec::H264); // the card may not encode this one
    }
    for codec in wanted {
        if let Ok(video) = Video::new(Some(&manager), format, codec)
            && video.hardware()
            && let Ok(pool) = Pool::new(&manager, format)
        {
            return Ok(Pipeline { video, pool: Some(pool), codec });
        }
    }
    Ok(Pipeline { video: Video::new(None, format, Codec::H264)?, pool: None, codec: Codec::H264 })
}

/// What must be finished however the capture ends.
#[derive(Default)]
struct Unfinished {
    session: Option<(Muxer, PathBuf)>, // a manual recording, written as it happens
    saving: Vec<JoinHandle<()>>,
    now: i64,
}

fn run(
    config: Config, folder: &Path, commands: &Receiver<Command>, report: &(impl Fn(Event) + Clone + Send + 'static),
) -> Result<()> {
    let mut left = Unfinished::default();
    let result = capture(config, folder, commands, report, &mut left);
    // Only an error leaves a recording open, such as a graphics driver that restarted.
    // Without its ending the file would not play.
    if let Some((muxer, out)) = left.session.take()
        && muxer.finish(left.now).is_ok()
    {
        report(Event::Saved(out));
    }
    for t in left.saving {
        let _ = t.join();
    }
    result
}

fn capture(
    config: Config, folder: &Path, commands: &Receiver<Command>, report: &(impl Fn(Event) + Clone + Send + 'static),
    left: &mut Unfinished,
) -> Result<()> {
    media::startup()?;
    std::fs::create_dir_all(folder)?;
    let monitors = gpu::monitors();
    // A monitor that has been unplugged falls back to the main one.
    let index = if (config.monitor as usize) < monitors.len() { config.monitor } else { 0 };
    let monitor = monitors.get(index as usize).ok_or_else(windows::core::Error::empty)?;
    let target = RESOLUTIONS.get(config.resolution).copied();
    let codec = [encoder::Codec::H264, encoder::Codec::Hevc, encoder::Codec::Av1][config.codec.min(2)];
    let quality = crate::video::QUALITY[config.quality.min(crate::video::QUALITY.len() - 1)];
    // Single-window clips take the window's shape.
    let from = if config.window == 0 { (monitor.width, monitor.height) } else { gpu::window_size(config.window)? };
    // A missing height means the screen's own: the limit is the PC, not a list.
    let (mut width, mut height) = fit_size(from, target.unwrap_or(from.1));
    let fps = RATES.get(config.rate).copied().unwrap_or(monitor.hz.max(15));
    let mut format = Format { width, height, fps, bitrate: bitrate(height, fps, quality) };
    gpu::CAPTURE_BORDER.store(config.border, Relaxed);
    let mut screen = Screen::new(index, config.window, (width, height), fps)?;
    if screen.cropping() {
        report(Event::Warning(
            "Recording the window by cutting it out of the screen, because Windows 10 always draws a border around a captured window. Keep the window in front: anything that covers it will show in the clip.".into(),
        ));
    }
    let mut epoch = 0u32; // changes with the video's size
    let mut earlier: Vec<(u32, Kind)> = Vec::new(); // the sizes before it that are still in the buffer
    let mut resizing: Option<((u32, u32), Instant)> = None; // a new size, and since when
    // Game first by default: when the card is full, the recording drops frames, not the game.
    let (card, thread) =
        if config.favor_recording { (2, THREAD_PRIORITY_ABOVE_NORMAL) } else { (-2, THREAD_PRIORITY_BELOW_NORMAL) };
    screen.set_priority(card);
    unsafe { SetThreadPriority(GetCurrentThread(), thread) };

    let Pipeline { mut video, mut pool, codec: used } = pipeline(&screen, format, codec)?;
    let mut codec_ok = used == codec;
    if !codec_ok {
        report(Event::Failed(format!("This graphics card cannot encode {}. Recording in H.264.", crate::video::CODECS[config.codec.min(2)])));
    }
    if cfg!(test) {
        let how = if pool.is_some() { "graphics card, no copies" } else { "processor" };
        println!("encoding on the {how}");
    }
    let owner = (config.app_sound && config.window != 0).then(|| {
        let mut id = 0;
        unsafe { GetWindowThreadProcessId(config.window as _, &mut id) };
        id
    });
    let mut ears: Vec<Ear> = [(config.sound, true), (config.mic, false)]
        .into_iter()
        .filter(|s| s.0)
        .map(|(_, loopback)| Ear::new(loopback, owner.filter(|_| loopback)))
        .collect();
    let with_audio = config.sound || config.mic;
    let separate = config.separate_mic && config.mic;
    let mut sound = if with_audio { Some(Audio::new()?) } else { None };
    let mut mic_sound = if separate { Some(Audio::new()?) } else { None };

    let keep = config.keep as i64 * SECOND;
    let frame_time = SECOND / fps as i64;
    // Not a multiple of the rounded frame time: over hours the sound would drift from the picture.
    let moment = |frames: u64| frames as i64 * SECOND / fps as i64;
    let mut ring = Ring::default();
    let Unfinished { session, saving, now } = left;
    let mut title = String::new(); // the game being played when a recording stops
    let mut frames = 0u64; // ticks of the clock, whether or not a picture was encoded
    let mut samples = 0u64;
    let mut last_key = -SECOND;
    let mut changed = true;
    let (mut nv12, mut bgra) = (Vec::new(), Vec::new());
    let (mut pictures, mut sounds, mut mixed) = (Vec::new(), Vec::new(), Vec::new());
    let (mut mic_sounds, mut mic_mixed) = (Vec::new(), Vec::new());
    let (began, mut encoded) = (Instant::now(), 0u64);
    let step = Duration::from_secs_f64(1.0 / fps as f64);
    let mut next = Instant::now();

    // Both wait for the encoder's first packet, which a new recorder or a new size has yet to give.
    let (mut clip, mut start) = (None, false);

    loop {
        let (mut stop, mut quit) = (false, false);
        for command in commands.try_iter() {
            match command {
                Command::Clip(name) => clip = Some(name),
                Command::Start => start = true,
                Command::Stop(name) => {
                    stop = true;
                    start = false;
                    title = name;
                }
                Command::Quit => quit = true,
            }
        }
        stop |= quit && session.is_some(); // never lose a recording on exit

        changed |= screen.update();
        changed |= screen.pointer_moved();
        // The benchmark's worst case: treat every frame as new.
        if cfg!(test) && std::env::var_os("BENCH").is_some() {
            changed = true;
        }
        for ear in &mut ears {
            if ear.pull() {
                report(Event::Silent(if ear.loopback { "computer sound" } else { "microphone" }));
            }
        }
        // Count the ticks that have passed; the sound follows the same clock.
        let mut due = 0;
        while next <= Instant::now() + EARLY && due < fps {
            due += 1;
            next += step;
        }
        if due > 0 && config.window != 0 {
            // A game going fullscreen (or back) changes its size: follow it, once it has settled.
            let content = screen.content();
            let wanted = fit_size(content, target.unwrap_or(content.1));
            resizing = match resizing {
                _ if !size_changed((width, height), wanted) => None,
                Some((size, since)) if size == wanted => Some((size, since)),
                _ => Some((wanted, Instant::now())),
            };
            // A clip asked for just now still gets the pictures of the old size.
            if clip.is_none()
                && let Some((size, since)) = resizing
                && since.elapsed() >= Duration::from_secs(1)
            {
                let mut last = Vec::new();
                video.drain(&mut last)?;
                for mut p in last {
                    p.epoch = epoch;
                    ring.video.push_back(p);
                }
                earlier.retain(|(e, _)| ring.video.iter().any(|p| p.epoch == *e));
                earlier.push((epoch, Kind(video.output_type()?)));
                (width, height) = size;
                format = Format { width, height, fps, bitrate: bitrate(height, fps, quality) };
                screen.set_size(size)?;
                let Pipeline { video: v, pool: p, codec: used } = pipeline(&screen, format, codec)?;
                video = v;
                pool = p;
                if used != codec && codec_ok {
                    codec_ok = false;
                    report(Event::Failed("The graphics card stopped encoding this format. Recording in H.264.".into()));
                }
                epoch += 1;
                last_key = -SECOND;
                changed = true;
                resizing = None;
                if let Some((muxer, out)) = session.take() {
                    // One file cannot change size: keep what exists and start another.
                    report(match muxer.finish(moment(frames)) {
                        Ok(()) => Event::Saved(out),
                        Err(e) => Event::Failed(format!("Could not save the video: {}", e.message())),
                    });
                    start = !stop; // stopped in this very moment: it is over
                }
            }
        }
        if due > 0 {
            frames += due as u64;
            let time = moment(frames - 1);
            // Nothing is encoded for a still screen, except a keyframe every second.
            let keyframe = time - last_key >= SECOND;
            if (changed || keyframe) && video.ready() {
                let input = match &pool {
                    Some(pool) => match pool.frame()? {
                        Some((sample, texture)) => {
                            screen.draw(&texture)?;
                            unsafe {
                                sample.SetSampleTime(time)?;
                                sample.SetSampleDuration(frame_time)?;
                            }
                            Some(sample)
                        }
                        None => None,
                    },
                    None => {
                        if screen.on_card() {
                            let _ = screen.nv12(&mut nv12);
                        } else if screen.bgra(&mut bgra).is_ok() {
                            let size = (screen.monitor.width, screen.monitor.height);
                            to_nv12(&bgra, size, (width, height), &mut nv12);
                        }
                        nv12.resize((width * height * 3 / 2) as usize, 128);
                        Some(encoder::memory_frame(&nv12, time, frame_time)?)
                    }
                };
                if let Some(sample) = input {
                    video.encode(sample, keyframe, &mut pictures)?;
                    encoded += 1;
                    changed = false;
                    if keyframe {
                        last_key = time;
                    }
                }
            }
            if let Some(sound) = &mut sound {
                let target = frames * RATE as u64 / fps as u64;
                let n = (target - samples) as usize;
                {
                    let mut queues: Vec<(&mut VecDeque<i16>, u32)> = ears
                        .iter_mut()
                        .filter(|e| !separate || e.loopback)
                        .filter_map(|e| Some((&mut e.source.as_mut()?.queue, if e.loopback { GAME_VOLUME.load(Relaxed) } else { mic_volume() })))
                        .collect();
                    mix(&mut queues, n, &mut mixed);
                }
                sound.encode(&mixed, samples, &mut sounds)?;
                if let Some(mic_sound) = &mut mic_sound {
                    let mut queues: Vec<(&mut VecDeque<i16>, u32)> = ears
                        .iter_mut()
                        .filter(|e| !e.loopback)
                        .filter_map(|e| Some((&mut e.source.as_mut()?.queue, mic_volume())))
                        .collect();
                    mix(&mut queues, n, &mut mic_mixed);
                    mic_sound.encode(&mic_mixed, samples, &mut mic_sounds)?;
                }
                samples = target;
            }
        }
        video.poll(&mut pictures)?;
        for mut p in pictures.drain(..) {
            p.epoch = epoch;
            if let Some((muxer, _)) = session {
                muxer.video(p.clone())?;
            }
            ring.video.push_back(p);
        }
        for p in sounds.drain(..) {
            if let Some((muxer, _)) = session {
                muxer.audio(&p)?;
            }
            ring.audio.push_back(p);
        }
        for p in mic_sounds.drain(..) {
            if let Some((muxer, _)) = session {
                muxer.mic(&p)?;
            }
            ring.mic.push_back(p);
        }
        *now = moment(frames);
        let now = *now;
        ring.trim(now, keep);

        start &= session.is_none();
        let playable = ring.video.back().is_some_and(|p| p.epoch == epoch);
        if start && playable {
            start = false;
            // Begin on the newest keyframe, so the file opens with a whole picture.
            let first = ring.current();
            let from = ring.video.iter().skip(first).rposition(|p| p.key).map_or(first, |i| i + first);
            let begins = ring.video[from].time;
            let out = folder.join(media::file_name("", "Recording"));
            let kinds = (
                video.output_type()?,
                sound.as_ref().map(Audio::output_type).transpose()?,
                mic_sound.as_ref().map(Audio::output_type).transpose()?,
            );
            let mut muxer = Muxer::create(&out, &kinds.0, kinds.1.as_ref(), kinds.2.as_ref(), begins)?;
            for p in ring.video.iter().skip(from) {
                muxer.video(p.clone())?;
            }
            for p in ring.audio.iter().filter(|p| p.time >= begins) {
                muxer.audio(p)?;
            }
            for p in ring.mic.iter().filter(|p| p.time >= begins) {
                muxer.mic(p)?;
            }
            *session = Some((muxer, out));
        }
        if playable && let Some(name) = clip.take() {
            let sound = sound.as_ref().map(Audio::output_type).transpose()?;
            let mic_sound = mic_sound.as_ref().map(Audio::output_type).transpose()?;
            let out = folder.join(media::file_name(&name, "Clip"));
            let parts = ring.last(now, keep);
            let several = parts.len() > 1;
            let mut files = Vec::new();
            for (i, mut part) in parts.into_iter().enumerate() {
                let kind = match earlier.iter().find(|k| k.0 == part.epoch) {
                    Some((_, kind)) => kind.0.clone(),
                    None => video.output_type()?,
                };
                let mut from = part.video.first().map_or(0, |p| p.time);
                if config.exact && from < now - keep {
                    from = now - keep;
                    hurry(&mut part.video, from, frame_time);
                }
                let mut out = out.clone();
                if several {
                    out.set_file_name(format!("{}_part{}.mp4", out.file_stem().unwrap_or_default().to_string_lossy(), i + 1));
                }
                files.push((part, (Kind(kind), sound.clone().map(Kind), mic_sound.clone().map(Kind)), from, out));
            }
            let report = report.clone();
            // Off the capture thread, and behind the game in the scheduler's queue.
            saving.push(std::thread::spawn(move || {
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                for (part, kinds, from, out) in files {
                    match save(part.video, &part.audio, &part.mic, &kinds, from, part.end, &out) {
                        Ok(()) => report(Event::Saved(out)),
                        Err(e) => {
                            let _ = std::fs::remove_file(&out); // unfinished, it would not play
                            report(Event::Failed(format!("Could not save the video: {}", e.message())));
                        }
                    }
                }
            }));
        }
        if stop && let Some((muxer, out)) = session.take() {
            // The file was created before the game's name was known.
            let named = folder.join(media::file_name(&title, "Recording"));
            match muxer.finish(now) {
                Ok(()) => {
                    let renamed = !title.is_empty() && std::fs::rename(&out, &named).is_ok();
                    report(Event::Saved(if renamed { named } else { out }));
                }
                Err(e) => report(Event::Failed(format!("Could not save the video: {}", e.message()))),
            }
        }
        saving.retain(|t| !t.is_finished());
        if quit {
            break;
        }
        wait_for(next);
    }
    if cfg!(test) {
        println!(
            "{width}x{height}: {:.1} pictures encoded a second (of {fps}), replay buffer {} KB",
            encoded as f64 / began.elapsed().as_secs_f64(), ring.bytes() / 1024
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip with a picture at each of `times`, each brighter than the last; `keys` are keyframes.
    fn numbered(name: &str, times: &[i64], end: i64, keys: impl Fn(usize) -> bool) -> PathBuf {
        media::startup().unwrap();
        let f = Format { width: 640, height: 368, fps: 30, bitrate: 2_000_000 };
        let mut encoder = Video::new(None, f, Codec::H264).unwrap();
        let mut packets = Vec::new();
        for (i, &time) in times.iter().enumerate() {
            let mut nv12 = vec![20 + i as u8 * 2; 640 * 368];
            nv12.resize(640 * 368 * 3 / 2, 128);
            encoder.encode(encoder::memory_frame(&nv12, time, SECOND / 30).unwrap(), keys(i), &mut packets).unwrap();
        }
        encoder.drain(&mut packets).unwrap();
        let kinds = (Kind(encoder.output_type().unwrap()), None, None);
        let out = std::env::temp_dir().join(format!("screenrust-{name}-{}.mp4", std::process::id()));
        save(packets, &[], &[], &kinds, 0, end, &out).unwrap();
        out
    }

    /// (milliseconds, which picture) for each one shown.
    fn shown(path: &Path) -> Vec<(i64, i64)> {
        let mut seen = Vec::new();
        media::decode_nv12(path, 640, 368, |time, picture| {
            seen.push((time / 10_000, (picture[640 * 180 + 320] as i64 - 20 + 1) / 2));
            Ok(())
        })
        .unwrap();
        seen
    }

    /// What was cut out must not be in the file, not even where no player shows it.
    #[test]
    fn a_trim_keeps_nothing_that_was_cut_out() {
        let times: Vec<i64> = (0..90).map(|i| i * SECOND / 30).collect();
        let clip = numbered("trim", &times, 3 * SECOND, |i| i % 30 == 0);
        let out = clip.with_extension("cut.mp4");
        // Mostly new pictures: refused before anything is written, and encoded as a whole.
        assert!(media::splice(&clip, &out, &[(0.5, 1.2)], &[], true).is_err() && !out.exists());
        let check = |ranges: &[(f64, f64)]| {
            let (stored, seen) = (media::stored_pictures(&out), shown(&out));
            let wanted: Vec<i64> =
                ranges.iter().flat_map(|r| (r.0 * 30.0).round() as i64..(r.1 * 30.0).round() as i64).collect();
            assert_eq!((stored.len(), seen.len()), (wanted.len(), wanted.len()), "{ranges:?} {seen:?}");
            for (i, (&(time, picture), &want)) in seen.iter().zip(&wanted).enumerate() {
                assert!((time - i as i64 * 1000 / 30).abs() <= 2 && (picture - want).abs() <= 3 && picture >= wanted[0] - 1, "{ranges:?} {i}: {seen:?}");
            }
            let length = media::duration(&out).unwrap();
            assert!((length - wanted.len() as f64 / 30.0).abs() < 0.05, "{ranges:?}: {length}");
            std::fs::remove_file(&out).unwrap();
        };
        // Encoded instead, which merges pictures this alike: every one stored is seen, and none is older.
        media::export_ranges(&clip, &out, &[(0.5, 1.2)], media::Target::Same, true).unwrap();
        assert_eq!(media::stored_pictures(&out).len(), shown(&out).len());
        assert!(shown(&out).iter().all(|p| (14..=36).contains(&p.1)), "{:?}", shown(&out));
        std::fs::remove_file(&out).unwrap();
        // On keyframes, between them, and several pieces: only what the cuts leave is in the file.
        for ranges in [&[(1.0, 2.5)][..], &[(0.5, 2.0)], &[(0.8, 3.0)], &[(0.0, 0.5), (1.0, 1.5), (2.0, 2.9)], &[(0.0, 1.0), (1.8, 3.0)]] {
            media::splice(&clip, &out, ranges, &[], true).unwrap();
            check(ranges);
        }
        std::fs::remove_file(clip).unwrap();
    }

    /// On a still screen a caption has to come and go while the same picture stays up.
    #[test]
    fn a_caption_shows_on_a_still_screen() {
        let clip = numbered("words", &(0..6).map(|s| s * SECOND).collect::<Vec<_>>(), 6 * SECOND, |_| true);
        let out = clip.with_extension("cut.mp4");
        let words = [("Hi".to_string(), 1.2, 1.7, 2)];
        for whole in [false, true] {
            if whole {
                media::caption_all(&clip, &out, &[(0.0, 6.0)], &words, true).unwrap();
            } else {
                media::splice(&clip, &out, &[(0.0, 6.0)], &words, true).unwrap();
            }
            let mut dark = Vec::new();
            media::decode_nv12(&out, 640, 368, |time, p| {
                dark.push((time / 10_000, p[640 * 330 + 9].abs_diff(p[640 * 180 + 9]) > 4)); // the band stands out
                Ok(())
            })
            .unwrap();
            let begins = dark[0].0; // the processor's encoder starts a file one picture late
            dark.iter_mut().for_each(|d| d.0 -= begins);
            let at = |want: i64| dark.iter().find(|d| (d.0 - want).abs() < 3).map(|d| d.1);
            assert!(at(1200).is_some() && at(1700).is_some(), "{whole}: {dark:?}");
            // At the tiny bit rate of a still clip, encoding all of it blurs a difference this small.
            assert!(whole || dark.iter().all(|d| d.1 == (1150..1650).contains(&d.0)), "{dark:?}");
            std::fs::remove_file(&out).unwrap();
        }
        std::fs::remove_file(clip).unwrap();
    }

    /// While the screen is still, each picture stays up for a second and is a keyframe.
    #[test]
    fn a_trim_opens_with_the_still_picture_at_the_cut() {
        let times: Vec<i64> =
            (0..20).map(|s| s * SECOND).chain((0..60).map(|i| 20 * SECOND + i * SECOND / 30)).collect();
        let clip = numbered("still", &times, 22 * SECOND, |i| i < 20 || (i - 20) % 30 == 0);
        let out = clip.with_extension("cut.mp4");
        media::splice(&clip, &out, &[(4.5, 5.5), (21.0, 22.0)], &[], true).unwrap();
        let (seen, stored, length) = (shown(&out), media::stored_pictures(&out).len(), media::duration(&out).unwrap());
        for p in [clip, out] {
            std::fs::remove_file(p).unwrap();
        }
        assert!((length - 2.0).abs() < 0.05, "{length}");
        assert_eq!((stored, seen.len()), (32, 32), "{seen:?}");
        for (i, &(time, picture)) in seen.iter().enumerate() {
            let (at, want) = match i {
                0 => (0, 4),
                1 => (500, 5),
                _ => (1000 + (i as i64 - 2) * 1000 / 30, 50 + i as i64 - 2),
            };
            assert!((time - at).abs() <= 2 && (picture - want).abs() <= 1, "{i}: {seen:?}");
        }
    }

    /// Every picture has its own brightness, so the file itself shows where the clip begins.
    #[test]
    fn an_exact_clip_begins_at_the_cut_without_encoding() {
        media::startup().unwrap();
        let f = Format { width: 640, height: 368, fps: 30, bitrate: 2_000_000 };
        let step = SECOND / 30;
        let mut encoder = Video::new(None, f, Codec::H264).unwrap();
        let mut packets = Vec::new();
        for i in 0..90 {
            let mut nv12 = vec![20 + i as u8 * 2; 640 * 368];
            nv12.resize(640 * 368 * 3 / 2, 128);
            encoder.encode(encoder::memory_frame(&nv12, i * step, step).unwrap(), i % 30 == 0, &mut packets).unwrap();
        }
        encoder.drain(&mut packets).unwrap();
        let kinds = (Kind(encoder.output_type().unwrap()), None, None);
        let out = std::env::temp_dir().join(format!("screenrust-cut-{}.mp4", std::process::id()));
        let cut = 45 * step + step / 3; // between two pictures, half way between two keyframes
        let mut video = packets.split_off(30);
        for near in [cut, 45 * step - 400, 45 * step] {
            let mut v = video.clone();
            hurry(&mut v, near, step);
            // Each keeps some length: players differ on pictures without any.
            assert!(v[0].time == near && v.windows(2).all(|w| w[1].time - w[0].time > SECOND / 30_000), "{near}");
        }
        hurry(&mut video, cut, step);
        save(video, &[], &[], &kinds, cut, 90 * step, &out).unwrap();
        let length = media::duration(&out).unwrap();
        let mut seen = Vec::new();
        media::decode_nv12(&out, 640, 368, |time, picture| {
            seen.push((time, (picture[640 * 180 + 320] as i64 - 20 + 1) / 2));
            Ok(())
        })
        .unwrap();
        // Its first second is hidden, and a copy would keep that: that part is encoded, whatever the cut.
        let trimmed = out.with_extension("cut.mp4");
        assert!(media::stored_pictures(&out).len() > seen.len());
        media::splice(&out, &trimmed, &[(0.0, 1.4)], &[], true).unwrap();
        assert_eq!(media::stored_pictures(&trimmed).len(), shown(&trimmed).len());
        assert!(shown(&trimmed).iter().all(|p| p.1 >= 44), "{:?}", shown(&trimmed));
        media::export_ranges(&out, &trimmed, &[(0.0, 0.4)], media::Target::Same, true).unwrap();
        let hidden = media::stored_pictures(&trimmed).windows(2).any(|w| w[1] - w[0] < SECOND / 300);
        // Encoding evens out the frame rate, and can open on one of the last hidden pictures.
        assert!(!hidden && shown(&trimmed).iter().all(|p| p.1 >= 38), "{:?}", shown(&trimmed));
        // A real cut leaves nothing from before it: half a second in is picture 60.
        media::export_ranges(&out, &trimmed, &[(0.5, 1.0)], media::Target::Same, true).unwrap();
        assert!(shown(&trimmed).iter().all(|p| p.1 >= 55), "{:?}", shown(&trimmed));
        std::fs::remove_file(&trimmed).unwrap();
        match std::env::var_os("KEEP") {
            Some(to) => std::fs::rename(&out, to).unwrap(),
            None => std::fs::remove_file(&out).unwrap(),
        }
        // The pictures before the cut are in the file, but readers here see one opening picture.
        assert_eq!((seen.len(), seen[0].0), (45, 0), "{seen:?}");
        assert!((length - 44.667 / 30.0).abs() < 0.01, "{length} s");
        // What shows at a moment is the last picture that began before it.
        let at = |t: i64| seen.iter().rev().find(|p| p.0 <= t).unwrap().1;
        for i in 0..44 {
            assert!((at(step * i + step * 5 / 6) - (46 + i)).abs() <= 1, "{i}: {seen:?}");
        }
        assert!((at(step / 2) - 45).abs() <= 1, "{seen:?}");
    }

    #[test]
    fn only_real_size_changes_make_a_new_video() {
        // Windowed 1342x716 to fullscreen 1920x1080, both at most 720 tall.
        let windowed = fit_size((1342, 716), 720);
        let fullscreen = fit_size((1920, 1080), 720);
        assert_eq!((windowed, fullscreen), ((1342, 716), (1280, 720)));
        assert!(size_changed(windowed, fullscreen));
        // A few pixels of window border or a drag in progress is not.
        assert!(!size_changed((1342, 716), (1340, 716)));
        assert_eq!(fit_size((100, 80), 720), (192, 128));
    }

    #[test]
    fn colors_and_scaling_convert_to_nv12() {
        // Left half white, right half black.
        let mut src = vec![0u8; 8 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                src[(y * 8 + x) * 4..][..3].fill(255);
            }
        }
        let mut out = Vec::new();
        to_nv12(&src, (8, 4), (4, 2), &mut out);
        assert_eq!(out, [235, 235, 16, 16, 235, 235, 16, 16, 128, 128, 128, 128]);
        assert_eq!(output_size(1920, 1080, 720), (1280, 720));
        assert_eq!(output_size(1366, 768, 1080), (1366, 768));
    }

    #[test]
    fn nv12_and_bgra_round_trip_colors() {
        // Left half red, right half blue.
        let mut src = vec![0u8; 8 * 4 * 4];
        for y in 0..4 {
            for x in 0..8 {
                let at = (y * 8 + x) * 4;
                let (b, g, r) = if x < 4 { (0, 0, 255) } else { (255, 0, 0) };
                src[at..][..4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        let mut nv12 = Vec::new();
        to_nv12(&src, (8, 4), (8, 4), &mut nv12);
        let mut back = Vec::new();
        nv12_to_bgra(&nv12, (8, 4), (8, 4), &mut back);
        let pixel = |x: usize, y: usize| {
            let at = (y * 8 + x) * 4;
            (back[at + 2], back[at]) // (red, blue)
        };
        let (red, blue) = pixel(1, 1);
        assert!(red > 200 && blue < 60, "left is red: {red} {blue}");
        let (red, blue) = pixel(6, 1);
        assert!(blue > 200 && red < 60, "right is blue: {red} {blue}");
        assert_eq!((back.len(), back[3]), (8 * 4 * 4, 255));
    }

    #[test]
    fn mixing_pads_silence_and_saturates() {
        let mut a: VecDeque<i16> = [30000, -30000].into();
        let mut b: VecDeque<i16> = [30000, 5, 7, 7].into();
        let mut out = Vec::new();
        mix(&mut [(&mut a, 100), (&mut b, 100)], 3, &mut out);
        assert_eq!(out, [32767, -29995, 7, 7, 0, 0]);
        assert!(a.is_empty() && b.is_empty());
        let mut c: VecDeque<i16> = [1000, 20000].into();
        mix(&mut [(&mut c, 200)], 1, &mut out);
        assert_eq!(out, [2000, 32767]);
    }
}

    /// Processor time this process has used.
#[cfg(test)]
pub fn cpu_seconds() -> f64 {
        use windows_sys::Win32::System::Threading::*;
        unsafe {
            let mut t = [std::mem::zeroed(); 4];
            let [a, b, c, d] = &mut t;
            GetProcessTimes(GetCurrentProcess(), a, b, c, d);
            let ticks = |f: windows_sys::Win32::Foundation::FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
            (ticks(t[2]) + ticks(t[3])) as f64 / 1e7
        }
    }

#[cfg(test)]
mod live {
    use super::*;

    fn pick_window() -> isize {
        std::env::var("WINDOW").ok().and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    fn private_mb() -> usize {
        use windows_sys::Win32::System::{ProcessStatus::*, Threading::GetCurrentProcess};
        unsafe {
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32);
            m.PrivateUsage / 1_000_000
        }
    }

    /// A clip that spans a change of the window's size keeps what came before it, in a file of its own.
    #[test]
    #[ignore]
    fn a_resized_window_gives_one_file_for_each_size() {
        use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*, UI::WindowsAndMessaging::*};
        let (send, get) = channel();
        std::thread::spawn(move || unsafe {
            let class = crate::gfx::wide("STATIC");
            let none = std::ptr::null_mut();
            let window = CreateWindowExW(
                0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, 800, 600, none, none, none, std::ptr::null(),
            );
            SetWindowPos(window, HWND_BOTTOM, 0, 0, 800, 600, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            send.send(window as isize).unwrap();
            for i in (0u32..256).cycle() {
                let mut msg = std::mem::zeroed();
                while PeekMessageW(&mut msg, none, 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                let (dc, brush) = (GetDC(window), CreateSolidBrush(i));
                FillRect(dc, &RECT { left: 0, top: 0, right: 2000, bottom: 2000 }, brush);
                DeleteObject(brush);
                ReleaseDC(window, dc);
                DwmFlush();
            }
        });
        let window = get.recv().unwrap();
        crate::gfx::gdiplus_start();
        media::startup().unwrap();
        let out = std::env::temp_dir().join(format!("screenrust-resize-{}", std::process::id()));
        let config = Config { resolution: 3, rate: 2, sound: true, mic: false, keep: 10, exact: true, favor_recording: false, monitor: 0, window, app_sound: false, codec: 0, quality: 1, separate_mic: false, border: true };
        let (send, saved) = channel();
        let recorder = Recorder::start(config, out.clone(), move |e| {
            let _ = send.send(match e {
                Event::Saved(p) => Ok(p),
                Event::Failed(m) | Event::Warning(m) => Err(m),
                Event::Silent(what) => Err(what.to_string()),
            });
        });
        std::thread::sleep(Duration::from_secs(12));
        unsafe { SetWindowPos(window as _, HWND_BOTTOM, 0, 0, 1000, 500, SWP_NOACTIVATE) };
        std::thread::sleep(Duration::from_secs(4));
        recorder.send(Command::Clip("Test".into()));
        std::thread::sleep(Duration::from_secs(2));
        drop(recorder);
        let files: Vec<PathBuf> = saved.try_iter().map(|r| r.unwrap()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        let about = |f: &PathBuf| (media::size(f).unwrap(), media::duration(f).unwrap(), media::has_audio(f));
        let (first, second) = (about(&files[0]), about(&files[1]));
        println!("{first:?} then {second:?}, {:?}", files[1].file_name());
        assert!(first.0 != second.0 && first.2 && second.2);
        assert!((first.1 + second.1 - 10.0).abs() < 0.3 && first.1 > 5.0);
        std::fs::remove_dir_all(out).unwrap();
    }

    /// A device that another program takes over, or that is unplugged, ends the stream.
    /// Uses an output that is not the default, so nothing that plays is disturbed.
    #[test]
    #[ignore]
    fn sound_comes_back_after_its_device_was_lost() {
        let wait = |ear: &mut Ear, done: &dyn Fn(&Ear, bool) -> bool| {
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(5) {
                let gone = ear.pull();
                if done(ear, gone) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            false
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
            let main = device_id(&default_device(true).unwrap()).unwrap();
            let list = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
            let spare = (0..list.GetCount().unwrap())
                .map(|i| list.Item(i).unwrap())
                .find(|d| device_id(d).unwrap() != main)
                .expect("a second sound output");
            *TEST_DEVICE.lock().unwrap() = Some(device_id(&spare).unwrap());
            let mut ear = Ear::new(true, None);
            assert!(wait(&mut ear, &|e, _| e.source.is_some()), "opened");
            let taker: IAudioClient = spare.Activate(CLSCTX_ALL, None).unwrap();
            let format = WAVEFORMATEX { wFormatTag: 1, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
            taker.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, 1_000_000, 0, &format, None).unwrap();
            taker.Start().unwrap();
            assert!(wait(&mut ear, &|_, gone| gone), "said once that it is gone");
            assert!(ear.source.is_none());
            drop(taker);
            assert!(wait(&mut ear, &|e, _| e.source.is_some()), "opened again");
            // The default changes: it follows.
            let before = ear.source.as_ref().unwrap().client.as_raw();
            *TEST_DEVICE.lock().unwrap() = None;
            assert!(wait(&mut ear, &|e, _| e.source.as_ref().is_some_and(|s| s.client.as_raw() != before)), "followed the default");
        }
    }

    /// Records the real screen and speaker sound into SCREENRUST_TEST_DIR.
    #[test]
    #[ignore]
    fn record_clip_trim_and_shrink() {
        crate::gfx::gdiplus_start();
        let out = PathBuf::from(std::env::var_os("SCREENRUST_TEST_DIR").expect("SCREENRUST_TEST_DIR"));
        let pick = |name: &str, fallback| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(fallback);
        let config = Config { resolution: pick("RES", 2), rate: pick("FPS", 2), sound: true, mic: false, keep: 10, exact: std::env::var_os("INSTANT").is_none(), favor_recording: false, monitor: 0, window: pick_window(), app_sound: std::env::var_os("APP").is_some(), codec: pick("CODEC", 0), quality: pick("QUALITY", 0), separate_mic: false, border: false };
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = events.clone();
        let cpu = cpu_seconds();
        let recorder = Recorder::start(config, out.clone(), move |e| {
            seen.lock().unwrap().push(match e {
                Event::Saved(p) => Ok(p),
                Event::Failed(m) => Err(m),
                Event::Warning(_) | Event::Silent(_) => return, // a note, not a result
            });
        });
        std::thread::sleep(Duration::from_secs(16));
        println!("memory while recording: {} MB", private_mb());
        println!("cpu while recording: {:.0}% of one core", (cpu_seconds() - cpu) / 16.0 * 100.0);
        recorder.send(Command::Clip(String::new()));
        std::thread::sleep(Duration::from_secs(1));
        recorder.send(Command::Start);
        std::thread::sleep(Duration::from_secs(7));
        recorder.send(Command::Stop("Test Game".into()));
        std::thread::sleep(Duration::from_secs(2));
        assert!(recorder.alive());
        drop(recorder);
        let events = events.lock().unwrap();
        println!("{events:?}");
        let saved: Vec<&PathBuf> = events.iter().filter_map(|e| e.as_ref().ok()).collect();
        assert_eq!(saved.len(), 2, "a clip and a recording");
        media::startup().unwrap();
        for file in &saved {
            let seconds = media::duration(file).unwrap();
            let bytes = std::fs::metadata(file).unwrap().len();
            println!("{}: {seconds:.2} s, {} KB", file.file_name().unwrap().to_string_lossy(), bytes / 1024);
        }
        let clip = saved[0];
        let length = media::duration(clip).unwrap();
        if config.exact {
            assert!((9.95..10.15).contains(&length), "exact clip was {length:.2} s");
        } else {
            assert!((9.0..16.0).contains(&length));
        }
        assert!((5.5..9.0).contains(&media::duration(saved[1]).unwrap()));
        let trimmed = out.join("trim.mp4");
        media::export(clip, &trimmed, 2.0, 6.0, media::Target::Same, true).unwrap();
        let t = media::duration(&trimmed).unwrap();
        println!("trim 2..6: {t:.1} s");
        assert!((3.5..4.6).contains(&t));
        let small = out.join("small.mp4");
        let started = Instant::now();
        media::export(clip, &small, 0.0, media::duration(clip).unwrap(), media::Target::Fit(1_000_000), true).unwrap();
        let bytes = std::fs::metadata(&small).unwrap().len();
        println!("shrink to 1000 KB: {} KB in {:.1} s", bytes / 1024, started.elapsed().as_secs_f64());
        assert!(bytes < 1_100_000);
        let original = std::fs::metadata(clip).unwrap().len();
        for (name, quality) in [("same", 65), ("tiny", 40)] {
            let file = out.join(format!("{name}.mp4"));
            let started = Instant::now();
            let tallest = if quality > 50 { 4320 } else { 720 };
            media::export(clip, &file, 0.0, media::duration(clip).unwrap(), media::Target::Quality(quality, tallest), true).unwrap();
            let bytes = std::fs::metadata(&file).unwrap().len();
            println!("compress '{name}': {} -> {} KB in {:.1} s", original / 1024, bytes / 1024, started.elapsed().as_secs_f64());
        }
        println!("hevc on the graphics card: {}", media::has_hevc_encoder());
        let thumb = media::thumbnail(clip, 3.0, 320, 180).unwrap();
        crate::gfx::save(&thumb, &out.join("thumb.png")).unwrap();
    }
}
