//! A stand-in "game": keeps the graphics card fully busy drawing off screen and counts
//! frames, with and without ScreenRust recording. No window is opened.
use crate::record::{Config, Recorder};
use crate::shader;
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

struct Game {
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
            context,
            target: target.ok_or_else(empty)?,
            vertex: vertex.ok_or_else(empty)?,
            pixel: pixel.ok_or_else(empty)?,
            done: done.ok_or_else(empty)?,
        })
    }

    /// Draw one frame and wait until the card has finished it.
    fn frame(&self) {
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
        separate_mic: false,
    };
    game.run(2); // warm up
    // Short alternating rounds, and the middle result: other programs and the card's
    // clock speed swing single measurements by several percent.
    let mut rounds = Vec::new();
    for _ in 0..12 {
        let recorder = Recorder::start(config, out.clone(), out.join("temp"), |_| {});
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
