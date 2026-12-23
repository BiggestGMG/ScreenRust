//! A stand-in "game": keeps the graphics card fully busy drawing off screen and counts
//! frames, with and without ScreenRust recording. No window is opened.
use crate::record::{Command, Config, Event, Recorder};
use crate::shader;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use windows::{
    Win32::Foundation::HMODULE,
    Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::Common::*},
    core::Result,
};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

const PIXEL: &str = "
float4 main(float4 p : SV_Position) : SV_Target {
    float2 z = p.xy / 1000.0;
    for (int i = 0; i < 40; i++) z = float2(sin(z.x * 1.7 + z.y), cos(z.y * 1.3 - z.x));
    return float4(z, 0.5, 1);
}";

/// The processor half of the "game": one thread for each core, each with the same work every frame.
struct Cores {
    gate: Arc<Barrier>,
}

impl Cores {
    fn new() -> Cores {
        let count = std::thread::available_parallelism().map_or(4, |n| n.get());
        let gate = Arc::new(Barrier::new(count + 1));
        for _ in 0..count {
            let gate = gate.clone();
            // They wait at the gate for good once the test is over; the process ends them.
            std::thread::spawn(move || loop {
                gate.wait();
                let mut x = 1u64;
                for i in 0..4_000_000u64 {
                    x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(i));
                }
                gate.wait();
            });
        }
        Cores { gate }
    }

    fn frame(&self) {
        self.gate.wait();
        self.gate.wait();
    }
}

struct Game {
    cores: Option<Cores>, // set: a game held back by the processor, not the graphics card
    context: ID3D11DeviceContext,
    target: ID3D11RenderTargetView,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    done: ID3D11Query,
}

impl Game {
    fn new() -> Result<Game> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None,
                D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context),
            )?;
        }
        let empty = windows::core::Error::empty;
        let (device, context) = (device.ok_or_else(empty)?, context.ok_or_else(empty)?);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: WIDTH, Height: HEIGHT, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32, CPUAccessFlags: 0, MiscFlags: 0,
        };
        let (mut texture, mut target, mut vertex, mut pixel, mut done) = (None, None, None, None, None);
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            device.CreateRenderTargetView(&texture.ok_or_else(empty)?, None, Some(&mut target))?;
            device.CreateVertexShader(&shader::compile(shader::FULL_SCREEN, "vs_4_0")?, None, Some(&mut vertex))?;
            device.CreatePixelShader(&shader::compile(PIXEL, "ps_4_0")?, None, Some(&mut pixel))?;
            device.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut done))?;
        }
        Ok(Game {
            cores: std::env::var_os("CPU").map(|_| Cores::new()),
            context,
            target: target.ok_or_else(empty)?,
            vertex: vertex.ok_or_else(empty)?,
            pixel: pixel.ok_or_else(empty)?,
            done: done.ok_or_else(empty)?,
        })
    }

    /// Draw one frame and wait until the card has finished it.
    fn frame(&self) {
        if let Some(cores) = &self.cores {
            return cores.frame();
        }
        unsafe {
            let c = &self.context;
            c.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: WIDTH as f32, Height: HEIGHT as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.PSSetShader(&self.pixel, None);
            c.Draw(3, 0);
            c.End(&self.done);
            let mut finished = 0i32;
            while finished == 0 {
                let _ = c.GetData(&self.done, Some((&raw mut finished).cast()), 4, 0);
                // Many games busy-wait like this; POLITE sleeps instead, as others do.
                if std::env::var_os("POLITE").is_some() {
                    std::thread::sleep(Duration::from_millis(1));
                } else {
                    std::hint::spin_loop();
                }
            }
        }
    }

    /// (frames a second, the slowest 1% frame time in ms)
    fn run(&self, seconds: u64) -> (f64, f64) {
        let mut times = Vec::new();
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(seconds) {
            let t = Instant::now();
            self.frame();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        (times.len() as f64 / began.elapsed().as_secs_f64(), times[times.len() * 99 / 100])
    }
}

#[test]
#[ignore]
fn game_frame_rate_with_and_without_recording() {
    let game = Game::new().expect("a graphics card");
    let out = std::env::temp_dir().join(format!("screenrust-bench-{}", std::process::id()));
    let pick = |name: &str| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    let config = Config {
        resolution: pick("RES"), rate: pick("FPS"), sound: true, mic: false, keep: 15, monitor: 0, window: 0,
        app_sound: false, exact: true, favor_recording: std::env::var_os("FAVOR").is_some(),
        codec: std::env::var("CODEC").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
        quality: std::env::var("QUALITY").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
        separate_mic: false, border: false,
    };
    game.run(2); // warm up
    // Short alternating rounds, and the middle result: other programs and the card's
    // clock speed swing single measurements by several percent.
    let mut rounds = Vec::new();
    for _ in 0..12 {
        let recorder = Recorder::start(config, out.clone(), |_| {});
        std::thread::sleep(Duration::from_millis(1200));
        let recording = game.run(3);
        drop(recorder);
        std::thread::sleep(Duration::from_millis(500));
        let plain = game.run(3);
        rounds.push(((1.0 - recording.0 / plain.0) * 100.0, recording.1 - plain.1));
    }
    let _ = std::fs::remove_dir_all(out);
    let middle = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        (v[v.len() / 2], v[v.len() / 4], v[v.len() * 3 / 4])
    };
    let lost = middle(rounds.iter().map(|r| r.0).collect());
    let slow = middle(rounds.iter().map(|r| r.1).collect());
    println!(
        "frame rate lost {:.1}% (middle half {:.1} to {:.1}); slowest frames {:+.1} ms",
        lost.0, lost.1, lost.2, slow.0
    );
}

/// What saving a clip costs the "game": its frame rate and slowest frame while a save runs,
/// against the same recording just before and after it. CPU=1 makes it a game that needs every
/// core. CLIPS sets how many saves are asked for at once; 0 saves nothing for 2 s, which shows
/// how far the numbers wander by themselves.
#[test]
#[ignore]
fn game_frame_rate_while_saving_a_clip() {
    let game = Game::new().expect("a graphics card");
    let out = std::env::temp_dir().join(format!("screenrust-save-bench-{}", std::process::id()));
    let pick = |name: &str, fallback| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(fallback);
    let config = Config {
        resolution: pick("RES", 3), rate: pick("FPS", 3), sound: true, mic: false, keep: 15, monitor: 0, window: 0,
        app_sound: false, exact: std::env::var_os("INSTANT").is_none(), favor_recording: false, codec: pick("CODEC", 0),
        quality: pick("QUALITY", 1), separate_mic: false, border: false,
    };
    let clips = pick("CLIPS", 1);
    let (send, saved) = std::sync::mpsc::channel();
    let recorder = Recorder::start(config, out.clone(), move |e| {
        let _ = send.send(match e {
            Event::Saved(p) => Ok(p),
            Event::Failed(m) | Event::Warning(m) => Err(m),
            Event::Silent(what) => Err(what.to_string()),
        });
    });
    game.run(18); // fill the replay buffer
    let mut lost = Vec::new();
    for _ in 0..pick("ROUNDS", 6) {
        let before = game.run(2);
        for _ in 0..clips {
            recorder.send(Command::Clip(String::new()));
            std::thread::sleep(Duration::from_millis(50)); // the file name holds the time
        }
        let (began, cpu) = (Instant::now(), crate::record::cpu_seconds());
        let (mut frames, mut slowest, mut files) = (0, 0f64, Vec::new());
        while if clips == 0 { began.elapsed().as_secs() < 2 } else { files.len() < clips && began.elapsed().as_secs() < 60 } {
            let t = Instant::now();
            game.frame();
            slowest = slowest.max(t.elapsed().as_secs_f64() * 1000.0);
            frames += 1;
            files.extend(saved.try_iter());
        }
        let took = began.elapsed().as_secs_f64();
        let during = frames as f64 / took;
        let cpu = crate::record::cpu_seconds() - cpu;
        std::thread::sleep(Duration::from_millis(200));
        let after = game.run(2);
        let usual = (before.0 + after.0) / 2.0;
        lost.push((1.0 - during / usual) * 100.0);
        println!(
            "without {usual:.1} fps (slowest 1% {:.1} ms); saving {during:.1} fps (slowest {slowest:.1} ms) for {took:.2} s, cpu {:.0}% of a core",
            before.1.max(after.1), cpu / took * 100.0
        );
        for file in files {
            let file = file.expect("a saved clip");
            let length = crate::media::duration(&file).unwrap();
            assert!((14.9..15.15).contains(&length), "exact clip was {length:.2} s");
        }
    }
    drop(recorder);
    let _ = std::fs::remove_dir_all(out);
    lost.sort_by(f64::total_cmp);
    let at = |part: usize| lost[(lost.len() - 1) * part / 4];
    println!("saving lost {:.1}% of the frame rate (middle half {:.1} to {:.1}, worst {:.1}%)", at(2), at(1), at(3), at(4));
}

/// Stops a recorder again and again while the processor is full. A hardware encoder let go of
/// while busy used to end the program now and then, inside the driver.
#[test]
#[ignore]
fn a_busy_recorder_can_be_stopped() {
    let out = std::env::temp_dir().join(format!("screenrust-stop-{}", std::process::id()));
    let config = Config {
        resolution: 3, rate: 3, sound: true, mic: false, keep: 15, monitor: 0, window: 0, app_sound: false, exact: true,
        favor_recording: false, codec: 0, quality: 1, separate_mic: false, border: false,
    };
    std::thread::spawn(|| {
        let cores = Cores::new();
        loop {
            cores.frame();
        }
    });
    for round in 0..40 {
        let recorder = Recorder::start(config, out.clone(), |_| {});
        std::thread::sleep(Duration::from_millis(700 + round * 7));
        drop(recorder);
    }
    let _ = std::fs::remove_dir_all(out);
}
