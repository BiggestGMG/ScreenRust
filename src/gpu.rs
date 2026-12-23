//! Screen or single-window capture that stays on the graphics card: copy, draw the pointer, scale and
//! convert to NV12 with the card's video processor. Only the small finished frame is read
//! back. Cards without a video processor use the CPU path instead.
use crate::{pointer::Pointer, shader};
use std::mem::ManuallyDrop;
use windows::{
    Graphics::Capture::{Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
    Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    Win32::Foundation::HWND,
    Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager},
    Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
    Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop,
    Win32::Foundation::{BOOL, HMODULE, RECT},
    Win32::Graphics::{Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST}, Direct3D11::*, Dxgi::Common::*, Dxgi::*},
    core::{Interface, Result, factory},
};
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

/// One screen on the main graphics card.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

fn adapter() -> Result<IDXGIAdapter1> {
    unsafe { CreateDXGIFactory1::<IDXGIFactory1>()?.EnumAdapters1(0) }
}

pub fn monitors() -> Vec<Monitor> {
    let Ok(adapter) = adapter() else { return Vec::new() };
    (0..)
        .map_while(|i| unsafe { adapter.EnumOutputs(i).ok()?.GetDesc().ok() })
        .map(|d| {
            let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
            mode.dmSize = size_of::<DEVMODEW>() as u16;
            let found = unsafe { EnumDisplaySettingsW(d.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0;
            let r = d.DesktopCoordinates;
            Monitor {
                left: r.left,
                top: r.top,
                width: (r.right - r.left) as u32,
                height: (r.bottom - r.top) as u32,
                hz: if found { mode.dmDisplayFrequency } else { 60 },
            }
        })
        .collect()
}

/// Brightness and colour of an NV12 picture from the captured one (BT.709, video range).
const LUMA: &str = "
Texture2D image : register(t0);
float4 main(float4 p : SV_Position) : SV_Target {
    return dot(image.Load(int3(p.xy, 0)).rgb, float3(0.1826, 0.6142, 0.0620)) + 16.0 / 255;
}";
const CHROMA: &str = "
Texture2D image : register(t0);
float4 main(float4 p : SV_Position) : SV_Target {
    int3 at = int3(int2(p.xy) * 2, 0);
    float3 c = (image.Load(at).rgb + image.Load(at + int3(1, 0, 0)).rgb + image.Load(at + int3(0, 1, 0)).rgb + image.Load(at + int3(1, 1, 0)).rgb) / 4;
    return float4(dot(c, float3(-0.1006, -0.3386, 0.4392)), dot(c, float3(0.4392, -0.3989, -0.0403)), 0, 0) + 128.0 / 255;
}";

/// Converts a picture that keeps its size. Measured on a GeForce GT 720: 9% of the card for 60
/// pictures of 1080p a second, where the video processor takes 16%.
struct Shades {
    vertex: ID3D11VertexShader,
    luma: ID3D11PixelShader,
    chroma: ID3D11PixelShader,
}

impl Shades {
    fn new(device: &ID3D11Device) -> Result<Shades> {
        let empty = windows::core::Error::empty;
        let (mut vertex, mut luma, mut chroma) = (None, None, None);
        unsafe {
            device.CreateVertexShader(&shader::compile(shader::FULL_SCREEN, "vs_4_0")?, None, Some(&mut vertex))?;
            device.CreatePixelShader(&shader::compile(LUMA, "ps_4_0")?, None, Some(&mut luma))?;
            device.CreatePixelShader(&shader::compile(CHROMA, "ps_4_0")?, None, Some(&mut chroma))?;
        }
        Ok(Shades { vertex: vertex.ok_or_else(empty)?, luma: luma.ok_or_else(empty)?, chroma: chroma.ok_or_else(empty)? })
    }

    /// Everything that a card may refuse comes before the first thing drawn.
    fn draw(
        &self, device: &ID3D11Device, context: &ID3D11DeviceContext, picture: &ID3D11Texture2D, target: &ID3D11Texture2D,
        (width, height): (u32, u32),
    ) -> Result<()> {
        let plane = |format| {
            let desc = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: format,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 } },
            };
            let mut view = None;
            unsafe { device.CreateRenderTargetView(target, Some(&desc), Some(&mut view)) }.map(|()| view)
        };
        let planes = [(plane(DXGI_FORMAT_R8_UNORM)?, &self.luma, 1.0), (plane(DXGI_FORMAT_R8G8_UNORM)?, &self.chroma, 2.0)];
        let mut image = None;
        unsafe {
            device.CreateShaderResourceView(picture, None, Some(&mut image))?;
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.OMSetBlendState(None, None, u32::MAX); // the pointer blends
            for (plane, shader, part) in planes {
                // The target first: the picture may still be bound as one, from the pointer.
                context.OMSetRenderTargets(Some(&[plane]), None);
                context.PSSetShaderResources(0, Some(&[image.clone()]));
                context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    Width: width as f32 / part, Height: height as f32 / part, MaxDepth: 1.0, ..Default::default()
                }]));
                context.PSSetShader(shader, None);
                context.Draw(3, 0);
            }
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None]));
        }
        Ok(())
    }
}

struct Processor {
    video: ID3D11VideoContext,
    processor: ID3D11VideoProcessor,
    brush: ID3D11RenderTargetView, // paints on the captured picture
    pointer: Pointer,
    shades: Option<Shades>, // None: this card leaves it to the video processor
    enumerator: ID3D11VideoProcessorEnumerator,
    under: ID3D11Texture2D, // what the pointer covers, put back after each frame
    output: ID3D11Texture2D,
    staging: ID3D11Texture2D,
}

/// Where frames come from.
enum Feed {
    Desktop(Option<IDXGIOutputDuplication>),
    /// Windows Graphics Capture: only this window's own pixels, whatever covers it.
    Window { pool: Direct3D11CaptureFramePool, session: GraphicsCaptureSession },
}

/// Whether Windows draws its yellow border around a captured window.
pub static CAPTURE_BORDER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn capture_item(window: isize) -> Result<GraphicsCaptureItem> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    unsafe { interop.CreateForWindow(HWND(window as *mut _)) }
}

/// Whether this is Windows 11 or newer. Only it can hide the capture border.
pub fn windows_11() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let key = crate::gfx::wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let name = crate::gfx::wide("CurrentBuildNumber");
    let mut text = [0u16; 32];
    let mut size = (text.len() * 2) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ,
            std::ptr::null_mut(), text.as_mut_ptr().cast(), &mut size,
        ) == 0
    };
    read && String::from_utf16_lossy(&text).trim_end_matches('\0').parse::<u32>().is_ok_and(|build| build >= 22_000)
}

/// Current size of a window as it would be captured.
pub fn window_size(window: isize) -> Result<(u32, u32)> {
    // The capture's own size counts the invisible borders, which its pictures leave out: the video
    // would be a little too large, and every picture stretched to fill it.
    if unsafe { IsIconic(window as _) } == 0
        && let Some((left, top, right, bottom)) = visible_rect(window)
    {
        return Ok(((right - left).max(2) as u32, (bottom - top).max(2) as u32));
    }
    let size = capture_item(window)?.Size()?;
    Ok((size.Width.max(2) as u32, size.Height.max(2) as u32))
}

/// The visible frame of a window on screen: left, top, right, bottom.
/// The invisible resize borders are left out.
fn visible_rect(window: isize) -> Option<(i32, i32, i32, i32)> {
    let hwnd = window as windows_sys::Win32::Foundation::HWND;
    let mut r: windows_sys::Win32::Foundation::RECT = unsafe { std::mem::zeroed() };
    let got = unsafe {
        windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute(
            hwnd, windows_sys::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&raw mut r).cast(), size_of::<windows_sys::Win32::Foundation::RECT>() as u32,
        )
    };
    if got != 0 && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &raw mut r) } == 0 {
        return None;
    }
    Some((r.left, r.top, r.right, r.bottom))
}

/// The part of `monitor` a window sits on, in the monitor's own coordinates.
fn window_on_monitor(window: isize, monitor: &Monitor) -> Option<RECT> {
    let (left, top, right, bottom) = visible_rect(window)?;
    let area = RECT {
        left: left.max(monitor.left) - monitor.left,
        top: top.max(monitor.top) - monitor.top,
        right: right.min(monitor.left + monitor.width as i32) - monitor.left,
        bottom: bottom.min(monitor.top + monitor.height as i32) - monitor.top,
    };
    (area.right > area.left && area.bottom > area.top).then_some(area)
}

/// Largest rectangle with `content`'s shape, centred in `frame`.
pub fn letterbox(content: (u32, u32), frame: (u32, u32)) -> (i32, i32, i32, i32) {
    let k = (frame.0 as f64 / content.0.max(1) as f64).min(frame.1 as f64 / content.1.max(1) as f64);
    let (w, h) = (((content.0 as f64 * k) as i32) & !1, ((content.1 as f64 * k) as i32) & !1);
    let (x, y) = (((frame.0 as i32 - w) / 2) & !1, ((frame.1 as i32 - h) / 2) & !1);
    (x, y, x + w, y + h)
}

pub struct Screen {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output_index: u32,
    pub monitor: Monitor,
    feed: Feed,
    canvas: (u32, u32),  // size of `latest`
    content: (u32, u32), // the part of it that holds the picture
    latest: ID3D11Texture2D, // last captured image, on the card
    /// The last frame of a window, read where it is. Measured on a small card: copying each one
    /// was half of the recorder's 3D load.
    held: Option<(Direct3D11CaptureFrame, ID3D11Texture2D)>,
    processor: Option<Processor>,
    size: (u32, u32), // of the video
    fps: u32,
    pointer: (isize, i32, i32), // as last drawn
    crop: Option<isize>,       // a window recorded by cutting it out of the screen
}

fn texture(
    device: &ID3D11Device, (width, height): (u32, u32), format: DXGI_FORMAT, usage: D3D11_USAGE, bind: u32, cpu: u32, misc: u32,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: bind,
        CPUAccessFlags: cpu,
        MiscFlags: misc,
    };
    let mut out = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut out))? };
    out.ok_or_else(windows::core::Error::empty)
}

fn output_view(
    device: &ID3D11Device, enumerator: &ID3D11VideoProcessorEnumerator, target: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorOutputView> {
    let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
        ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
    };
    let mut view = None;
    unsafe {
        let video: ID3D11VideoDevice = device.cast()?;
        video.CreateVideoProcessorOutputView(target, enumerator, &desc, Some(&mut view))?;
    }
    view.ok_or_else(windows::core::Error::empty)
}

fn input_view(
    device: &ID3D11Device, enumerator: &ID3D11VideoProcessorEnumerator, picture: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorInputView> {
    let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
        FourCC: 0,
        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
    };
    let mut view = None;
    unsafe {
        let video: ID3D11VideoDevice = device.cast()?;
        video.CreateVideoProcessorInputView(picture, enumerator, &desc, Some(&mut view))?;
    }
    view.ok_or_else(windows::core::Error::empty)
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some((frame, _)) = self.held.take() {
            let _ = frame.Close();
        }
        if let Feed::Window { pool, session } = &self.feed {
            let _ = session.Close();
            let _ = pool.Close();
        }
    }
}

impl Processor {
    fn new(
        device: &ID3D11Device, context: &ID3D11DeviceContext, latest: &ID3D11Texture2D, from: (u32, u32), to: (u32, u32),
        fps: u32,
    ) -> Result<Processor> {
        let bind = D3D11_BIND_RENDER_TARGET.0 as u32;
        let under = texture(device, (512, 512), DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, bind, 0, 0)?;
        let mut brush = None;
        unsafe { device.CreateRenderTargetView(latest, None, Some(&mut brush))? };
        let output = texture(device, to, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, bind, 0, 0)?;
        let staging = texture(device, to, DXGI_FORMAT_NV12, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0)?;
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast()?;
            let video: ID3D11VideoContext = context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: from.0,
                InputHeight: from.1,
                OutputFrameRate: rate,
                OutputWidth: to.0,
                OutputHeight: to.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            let enumerator = video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;
            input_view(device, &enumerator, latest)?; // a card that cannot read it uses the processor instead
            // RGB in at full range; BT.709 out at video range (matrix bit 2, range bits 4-5).
            video.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            video.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 4 | 1 << 4 });
            let empty = windows::core::Error::empty;
            Ok(Processor {
                video,
                processor,
                brush: brush.ok_or_else(empty)?,
                pointer: Pointer::new(device)?,
                shades: Shades::new(device).ok(),
                enumerator,
                under,
                output,
                staging,
            })
        }
    }
}

/// Paint the mouse pointer onto a device context whose origin is the monitor's corner.
fn draw_pointer(dc: HDC, monitor: &Monitor) {
    unsafe {
        let mut cursor: CURSORINFO = std::mem::zeroed();
        cursor.cbSize = size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut cursor) == 0 || cursor.flags != CURSOR_SHOWING {
            return;
        }
        let mut icon: ICONINFO = std::mem::zeroed();
        if GetIconInfo(cursor.hCursor, &mut icon) != 0 {
            let x = cursor.ptScreenPos.x - monitor.left - icon.xHotspot as i32;
            let y = cursor.ptScreenPos.y - monitor.top - icon.yHotspot as i32;
            DrawIconEx(dc, x, y, cursor.hCursor, 0, 0, 0, std::ptr::null_mut(), DI_NORMAL);
            DeleteObject(icon.hbmMask);
            DeleteObject(icon.hbmColor);
        }
    }
}

impl Screen {
    fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
        let adapter: IDXGIAdapter = adapter()?.cast()?;
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                &adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None,
                D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context),
            )?;
        }
        let empty = windows::core::Error::empty;
        Ok((device.ok_or_else(empty)?, context.ok_or_else(empty)?))
    }

    /// `size` is the video's width and height. `window` 0 records monitor `output_index`.
    pub fn new(mut output_index: u32, window: isize, size: (u32, u32), fps: u32) -> Result<Screen> {
        let monitors = monitors();
        // Windows 10 always draws its capture border around a window. Cutting the window
        // out of the screen has no border, so that is used when the border is unwanted.
        let crop = (window != 0 && !CAPTURE_BORDER.load(std::sync::atomic::Ordering::Relaxed) && !windows_11())
            .then_some(window);
        if let Some(w) = crop
            && let Some((left, top, right, bottom)) = visible_rect(w)
        {
            // The monitor the window is on, not the one picked in the menu.
            let center = ((left + right) / 2, (top + bottom) / 2);
            if let Some(i) = monitors.iter().position(|m| {
                center.0 >= m.left && center.1 >= m.top && center.0 < m.left + m.width as i32 && center.1 < m.top + m.height as i32
            }) {
                output_index = i as u32;
            }
        }
        let monitor = monitors.into_iter().nth(output_index as usize).ok_or_else(windows::core::Error::empty)?;
        let (device, context) = Self::device()?;
        let mut canvas = (monitor.width, monitor.height);
        let mut content = canvas;
        let feed = if let Some(w) = crop {
            // The screen holds the window, so the picture is cut out of it.
            content = window_on_monitor(w, &monitor).map_or(canvas, |a| ((a.right - a.left) as u32, (a.bottom - a.top) as u32));
            Feed::Desktop(None)
        } else if window == 0 {
            Feed::Desktop(None)
        } else {
            content = window_size(window)?;
            // Room for the window to be resized while recording.
            canvas = (canvas.0.max(content.0), canvas.1.max(content.1));
            let item = capture_item(window)?;
            let dxgi: IDXGIDevice = device.cast()?;
            let shared: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
            let room = windows::Graphics::SizeInt32 { Width: canvas.0 as i32, Height: canvas.1 as i32 };
            // One of the three is always held (see `held`). With two, only every other frame arrived.
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &shared, DirectXPixelFormat::B8G8R8A8UIntNormalized, 3, room,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            // The yellow border is only a hint; Windows 11 can drop it, Windows 10 cannot.
            let _ = session.SetIsBorderRequired(CAPTURE_BORDER.load(std::sync::atomic::Ordering::Relaxed));
            session.StartCapture()?;
            Feed::Window { pool, session }
        };
        let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
        let latest = texture(&device, canvas, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, bind, 0, 0)?;
        let processor = Processor::new(&device, &context, &latest, canvas, size, fps).ok();
        if processor.is_none() && window != 0 {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "this graphics card cannot record a single window",
            ));
        }
        let mut screen =
            Screen { device, context, output_index, monitor, feed, canvas, content, latest, held: None, processor, size, fps, pointer: (0, 0, 0), crop };
        if matches!(screen.feed, Feed::Desktop(_)) {
            screen.connect()?;
        }
        Ok(screen)
    }

    /// -7 to 7: below zero the card finishes a game's work before the recorder's.
    pub fn set_priority(&self, priority: i32) {
        // Raising it can need extra rights; failing leaves the normal priority.
        if let Ok(device) = self.device.cast::<IDXGIDevice>() {
            let _ = unsafe { device.SetGPUThreadPriority(priority) };
        }
    }

    /// The part of the capture that holds the picture (a window's size changes as it does).
    pub fn content(&self) -> (u32, u32) {
        self.content
    }

    /// Resize what the video shows; the capture itself carries on.
    pub fn set_size(&mut self, size: (u32, u32)) -> Result<()> {
        self.processor = Some(Processor::new(&self.device, &self.context, &self.latest, self.canvas, size, self.fps)?);
        self.size = size;
        Ok(())
    }

    /// Lets an encoder work on the same device, on the same textures.
    pub fn manager(&self) -> Result<IMFDXGIDeviceManager> {
        unsafe {
            let threads: ID3D11Multithread = self.context.cast()?;
            let _ = threads.SetMultithreadProtected(BOOL(1));
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or_else(windows::core::Error::empty)?;
            manager.ResetDevice(&self.device, token)?;
            Ok(manager)
        }
    }

    /// Whether the mouse pointer moved or changed since the last frame drawn.
    pub fn pointer_moved(&mut self) -> bool {
        if !matches!(self.feed, Feed::Desktop(_)) {
            return false; // window capture delivers a new frame for it
        }
        let mut cursor: CURSORINFO = unsafe { std::mem::zeroed() };
        cursor.cbSize = size_of::<CURSORINFO>() as u32;
        unsafe { GetCursorInfo(&mut cursor) };
        let (x, y, m) = (cursor.ptScreenPos.x, cursor.ptScreenPos.y, &self.monitor);
        // A hidden pointer, or one on another screen, changes nothing here. The margin is for its picture.
        let seen = cursor.flags == CURSOR_SHOWING
            && (m.left - 256..m.left + m.width as i32 + 256).contains(&x)
            && (m.top - 256..m.top + m.height as i32 + 256).contains(&y);
        let now = if seen { (cursor.hCursor as isize, x, y) } else { (0, 0, 0) };
        std::mem::replace(&mut self.pointer, now) != now
    }

    pub fn on_card(&self) -> bool {
        self.processor.is_some()
    }

    /// Whether the window is being recorded by cutting it out of the screen.
    pub fn cropping(&self) -> bool {
        self.crop.is_some()
    }

    fn connect(&mut self) -> Result<()> {
        unsafe {
            let adapter = self.device.cast::<IDXGIDevice>()?.GetAdapter()?;
            let output = adapter.EnumOutputs(self.output_index)?.cast::<IDXGIOutput1>()?;
            self.feed = Feed::Desktop(Some(output.DuplicateOutput(&self.device)?));
        }
        Ok(())
    }

    /// Fetch a new image if the picture changed; otherwise the previous one stays.
    pub fn update(&mut self) -> bool {
        match &self.feed {
            // A minimised window sends nothing, so the last picture repeats.
            Feed::Window { pool, .. } => {
                let Ok(frame) = pool.TryGetNextFrame() else { return false };
                let read = (|| -> Result<((u32, u32), ID3D11Texture2D)> {
                    let size = frame.ContentSize()?;
                    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                    let image: ID3D11Texture2D = unsafe { access.GetInterface()? };
                    let used = (
                        (size.Width.max(2) as u32).min(self.canvas.0),
                        (size.Height.max(2) as u32).min(self.canvas.1),
                    );
                    Ok((used, image))
                })();
                let Ok((used, image)) = read else {
                    let _ = frame.Close();
                    return false;
                };
                self.content = used;
                if let Some((old, _)) = self.held.replace((frame, image)) {
                    let _ = old.Close();
                }
                true
            }
            Feed::Desktop(duplication) => {
                if let Some(window) = self.crop {
                    // Follow the window as it moves or resizes. Off screen or minimized:
                    // keep the last picture, as window capture does.
                    match window_on_monitor(window, &self.monitor) {
                        Some(area) => self.content = ((area.right - area.left) as u32, (area.bottom - area.top) as u32),
                        None => return false,
                    }
                }
                // A resolution change, UAC prompt or full-screen switch drops the duplication.
                let Some(duplication) = duplication.clone() else {
                    let _ = self.connect();
                    return false;
                };
                let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource = None;
                unsafe {
                    match duplication.AcquireNextFrame(0, &mut info, &mut resource) {
                        Ok(()) => {}
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return false,
                        Err(_) => {
                            self.feed = Feed::Desktop(None);
                            return false;
                        }
                    }
                    let mut fresh = false;
                    if info.LastPresentTime != 0
                        && let Some(frame) = resource.and_then(|r| r.cast::<ID3D11Texture2D>().ok())
                    {
                        let mut desc = D3D11_TEXTURE2D_DESC::default();
                        frame.GetDesc(&mut desc);
                        // shortcut: a clip keeps its starting size; a new resolution needs a recorder restart.
                        if (desc.Width, desc.Height) == (self.monitor.width, self.monitor.height) {
                            self.context.CopyResource(&self.latest, &frame);
                            fresh = true;
                        }
                    }
                    let _ = duplication.ReleaseFrame();
                    fresh
                }
            }
        }
    }

    /// Render the current image, scaled and converted on the card, into an NV12 texture.
    pub fn draw(&mut self, target: &ID3D11Texture2D) -> Result<()> {
        let p = self.processor.as_mut().ok_or_else(windows::core::Error::empty)?;
        unsafe {
            let picture = self.held.as_ref().map_or(&self.latest, |h| &h.1);
            let mut covered = None;
            if let Feed::Desktop(_) = self.feed {
                // A game that hides the pointer costs no copy at all.
                let origin = (self.monitor.left, self.monitor.top);
                if let Some(at) = Pointer::find(origin, (self.monitor.width, self.monitor.height)) {
                    // Only the patch under the pointer is copied, not the whole screen.
                    if let Some(part) = p.pointer.area(&self.device, at, (self.monitor.width, self.monitor.height))? {
                        self.context.CopySubresourceRegion(&p.under, 0, 0, 0, 0, &self.latest, 0, Some(&part));
                        p.pointer.draw(&self.context, &p.brush, at);
                        covered = Some(part);
                    }
                }
            } else {
                // Window capture already includes the pointer.
                let area = RECT { left: 0, top: 0, right: self.content.0 as i32, bottom: self.content.1 as i32 };
                let (left, top, right, bottom) = letterbox(self.content, self.size);
                p.video.VideoProcessorSetStreamSourceRect(&p.processor, 0, BOOL(1), Some(&area));
                p.video.VideoProcessorSetStreamDestRect(&p.processor, 0, BOOL(1), Some(&RECT { left, top, right, bottom }));
            }
            if let Some(window) = self.crop
                && let Some(area) = window_on_monitor(window, &self.monitor)
            {
                // Only the window's part of the screen goes into the video.
                p.video.VideoProcessorSetStreamSourceRect(&p.processor, 0, BOOL(1), Some(&area));
                let (left, top, right, bottom) = letterbox(self.content, self.size);
                p.video.VideoProcessorSetStreamDestRect(&p.processor, 0, BOOL(1), Some(&RECT { left, top, right, bottom }));
            }

            // shortcut: resizing, and a window cut out of the screen, take the video processor; shaders
            // for those need a filter and an offset.
            let same = self.crop.is_none() && (self.content.0 & !1, self.content.1 & !1) == self.size;
            let shaded = same && p.shades.as_ref().is_some_and(|s| s.draw(&self.device, &self.context, picture, target, self.size).is_ok());
            if same && !shaded {
                p.shades = None; // refused once, refused always
            }
            let convert = || {
                let view = output_view(&self.device, &p.enumerator, target)?;
                let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                    Enable: BOOL(1),
                    pInputSurface: ManuallyDrop::new(Some(input_view(&self.device, &p.enumerator, picture)?)),
                    ..Default::default()
                };
                let done = p.video.VideoProcessorBlt(&p.processor, &view, 0, std::slice::from_ref(&stream));
                ManuallyDrop::drop(&mut stream.pInputSurface);
                done
            };
            let done = if shaded { Ok(()) } else { convert() };
            if let Some(part) = covered {
                let back = D3D11_BOX { left: 0, top: 0, front: 0, right: part.right - part.left, bottom: part.bottom - part.top, back: 1 };
                self.context.CopySubresourceRegion(&self.latest, 0, part.left, part.top, 0, &p.under, 0, Some(&back));
            }
            done?;
        }
        Ok(())
    }

    /// Fill `out` with the current image as NV12 in system memory, for the CPU encoder.
    pub fn nv12(&mut self, out: &mut Vec<u8>) -> Result<()> {
        let output = self.processor.as_ref().ok_or_else(windows::core::Error::empty)?.output.clone();
        self.draw(&output)?;
        let p = self.processor.as_ref().ok_or_else(windows::core::Error::empty)?;
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        unsafe {
            self.context.CopyResource(&p.staging, &p.output);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&p.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            out.resize(width * height * 3 / 2, 0);
            let pitch = map.RowPitch as usize;
            for (row, line) in out.chunks_exact_mut(width).enumerate() {
                // The colour rows follow all the brightness rows.
                std::ptr::copy_nonoverlapping((map.pData as *const u8).add(row * pitch), line.as_mut_ptr(), width);
            }
            debug_assert_eq!(out.len() / width, height * 3 / 2);
            self.context.Unmap(&p.staging, 0);
        }
        Ok(())
    }

    /// Fallback for cards without a video processor: the image as BGRA with the pointer.
    pub fn bgra(&self, out: &mut Vec<u8>) -> Result<()> {
        let size = (self.monitor.width, self.monitor.height);
        let gdi = texture(
            &self.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0,
            D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32,
        )?;
        let staging = texture(
            &self.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0,
        )?;
        unsafe {
            self.context.CopyResource(&gdi, &self.latest);
            let surface: IDXGISurface1 = gdi.cast()?;
            let dc = surface.GetDC(BOOL(0))?;
            draw_pointer(dc.0 as _, &self.monitor);
            surface.ReleaseDC(None)?;
            self.context.CopyResource(&staging, &gdi);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = size.0 as usize * 4;
            out.resize(row * size.1 as usize, 0);
            for (y, line) in out.chunks_exact_mut(row).enumerate() {
                std::ptr::copy_nonoverlapping((map.pData as *const u8).add(y * map.RowPitch as usize), line.as_mut_ptr(), row);
            }
            self.context.Unmap(&staging, 0);
        }
        Ok(())
    }
}

/// Whether a window rectangle covers at least `percent` of the monitor's area.
/// A maximized window leaves the taskbar out, and a borderless game may too.
pub fn covers_most(monitor: &Monitor, r: &RECT, percent: i64) -> bool {
    let overlap = |a0: i32, a1: i32, b0: i32, b1: i32| (a1.min(b1) - a0.max(b0)).max(0) as i64;
    let covered = overlap(r.left, r.right, monitor.left, monitor.left + monitor.width as i32)
        * overlap(r.top, r.bottom, monitor.top, monitor.top + monitor.height as i32);
    covered * 100 >= monitor.width as i64 * monitor.height as i64 * percent
}

#[cfg(test)]
mod tests {
    /// Needs a desktop. The pointer is painted on the captured picture itself, so it must be
    /// gone again after each frame, or it leaves trails.
    #[test]
    #[ignore]
    fn the_pointer_leaves_no_trail() {
        use super::*;
        let mut screen = Screen::new(0, 0, (1280, 720), 60).unwrap();
        while !screen.update() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let size = (screen.monitor.width, screen.monitor.height);
        let staging = texture(
            &screen.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, 0,
        )
        .unwrap();
        let pixels = |s: &Screen| unsafe {
            s.context.CopyResource(&staging, &s.latest);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            s.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map)).unwrap();
            let all = std::slice::from_raw_parts(map.pData as *const u8, (map.RowPitch * size.1) as usize).to_vec();
            s.context.Unmap(&staging, 0);
            all
        };
        let clean = pixels(&screen);
        let mut out = Vec::new();
        screen.nv12(&mut out).unwrap();
        assert!(pixels(&screen) == clean, "the pointer stayed on the picture");
        // At a corner, so the copied patch is cut by the edge of the screen.
        let arrow = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) } as isize;
        let p = screen.processor.as_mut().unwrap();
        let at = (arrow, size.0 as i32 - 5, size.1 as i32 - 5);
        let part = p.pointer.area(&screen.device, at, size).unwrap().unwrap();
        assert_eq!((part.right, part.bottom), size);
        p.pointer.draw(&screen.context, &p.brush, at);
        assert!(pixels(&screen) != clean, "the pointer was not painted");
    }

    /// Needs a graphics card. A clip must not change colour with the way it was converted.
    #[test]
    #[ignore]
    fn shaders_give_the_colours_of_the_video_processor() {
        use super::*;
        let mut screen = Screen::new(0, 0, (1280, 720), 60).unwrap();
        let size = (screen.monitor.width & !1, screen.monitor.height & !1);
        screen.set_size(size).unwrap();
        let (width, height) = (size.0 as usize, size.1 as usize);
        let row = screen.monitor.width as usize;
        // Flat squares of many colours, and a soft ramp.
        let mut picture = vec![255u8; row * screen.monitor.height as usize * 4];
        for (i, p) in picture.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (i % row, i / row);
            let square = x / 40 + y / 40 * 48;
            *p = if y < height / 2 { [(square * 85) as u8, (square / 4 * 85) as u8, (square / 16 * 85) as u8, 255] } else { [(x / 8) as u8, (y / 5) as u8, ((x + y) / 12) as u8, 255] };
        }
        unsafe { screen.context.UpdateSubresource(&screen.latest, 0, None, picture.as_ptr().cast(), row as u32 * 4, 0) };
        let (mut new, mut old) = (Vec::new(), Vec::new());
        screen.nv12(&mut new).unwrap();
        assert!(screen.processor.as_mut().unwrap().shades.take().is_some(), "this card cannot run the shaders");
        screen.nv12(&mut old).unwrap();
        let apart = |part: std::ops::Range<usize>| {
            let all = new[part.clone()].iter().zip(&old[part.clone()]).map(|(a, b)| a.abs_diff(*b) as u64);
            all.sum::<u64>() as f64 / part.len() as f64
        };
        let (luma, chroma) = (apart(0..width * height), apart(width * height..new.len()));
        println!("mean difference: brightness {luma:.2}, colour {chroma:.2} (of 255)");
        assert!(luma < 1.0 && chroma < 1.5);
    }

    #[test]
    fn a_maximized_window_counts_as_a_game_screen() {
        use super::Monitor;
        use windows::Win32::Foundation::RECT;
        let area = Monitor { left: 0, top: 0, width: 1920, height: 1080, hz: 60 };
        let full = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let maximized = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let windowed = RECT { left: 100, top: 100, right: 1380, bottom: 820 };
        assert!(super::covers_most(&area, &full, 100));
        assert!(super::covers_most(&area, &maximized, 85));
        assert!(!super::covers_most(&area, &windowed, 85));
        assert!(super::covers_most(&area, &windowed, 40));
    }

    #[test]
    fn letterbox_keeps_the_shape_and_centres() {
        assert_eq!(super::letterbox((1920, 1080), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(super::letterbox((500, 1000), (1280, 720)), (460, 0, 820, 720));
    }
}
