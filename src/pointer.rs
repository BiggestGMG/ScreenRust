//! The mouse pointer, drawn by the graphics card. Its picture is turned into a texture
//! only when the pointer's shape changes, so recording never makes the CPU wait on the card.
use crate::shader;
use windows::{
    Win32::Graphics::{Direct3D::*, Direct3D11::*, Dxgi::Common::*},
    core::Result,
};
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const PIXEL: &str = "
Texture2D image : register(t0);
cbuffer place : register(b0) { float2 corner; float2 size; };
float4 main(float4 p : SV_Position) : SV_Target { return image.Load(int3(p.xy - corner, 0)); }";

pub struct Pointer {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    blend: ID3D11BlendState,
    place: ID3D11Buffer,
    shape: Option<(isize, ID3D11ShaderResourceView, u32, u32, i32, i32)>, // cursor, texture, size, hotspot
}

/// Pixels (BGRA) of the pointer, its size and hotspot. Drawing it on black and on white
/// recovers transparency for every kind of cursor, including the inverting text caret.
fn picture(cursor: HCURSOR) -> Option<(Vec<u8>, u32, u32, i32, i32)> {
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(cursor, &mut info) == 0 {
            return None;
        }
        let mut bitmap: BITMAP = std::mem::zeroed();
        let source = if info.hbmColor.is_null() { info.hbmMask } else { info.hbmColor };
        GetObjectW(source, size_of::<BITMAP>() as i32, (&raw mut bitmap).cast());
        let height = if info.hbmColor.is_null() { bitmap.bmHeight / 2 } else { bitmap.bmHeight };
        let width = bitmap.bmWidth;
        DeleteObject(info.hbmMask);
        DeleteObject(info.hbmColor);
        if width <= 0 || height <= 0 || width > 512 || height > 512 {
            return None;
        }
        let mut header: BITMAPINFO = std::mem::zeroed();
        header.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        header.bmiHeader.biWidth = width;
        header.bmiHeader.biHeight = -height;
        header.bmiHeader.biPlanes = 1;
        header.bmiHeader.biBitCount = 32;
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(dc, &header, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        let old = SelectObject(dc, dib);
        let bytes = (width * height * 4) as usize;
        let on = |white: bool| {
            PatBlt(dc, 0, 0, width, height, if white { WHITENESS } else { BLACKNESS });
            DrawIconEx(dc, 0, 0, cursor, width, height, 0, std::ptr::null_mut(), DI_NORMAL);
            GdiFlush();
            std::slice::from_raw_parts(bits.cast::<u8>(), bytes).to_vec()
        };
        let (black, white) = (on(false), on(true));
        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
        Some((combine(&black, &white), width as u32, height as u32, info.xHotspot as i32, info.yHotspot as i32))
    }
}

/// Premultiplied BGRA from the same picture drawn on black and on white.
fn combine(black: &[u8], white: &[u8]) -> Vec<u8> {
    black
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.as_chunks::<4>().0)
        .flat_map(|(b, w)| {
            let difference = w[1] as i32 - b[1] as i32;
            // An inverting pixel is lighter on black than on white: show it as black.
            if difference < 0 {
                [0, 0, 0, 255]
            } else {
                [b[0], b[1], b[2], (255 - difference) as u8]
            }
        })
        .collect()
}

impl Pointer {
    pub fn new(device: &ID3D11Device) -> Result<Pointer> {
        let (mut vertex, mut pixel, mut blend, mut place) = (None, None, None, None);
        let target = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blending = D3D11_BLEND_DESC::default();
        blending.RenderTarget[0] = target;
        let buffer = D3D11_BUFFER_DESC {
            ByteWidth: 16,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        unsafe {
            device.CreateVertexShader(&shader::compile(shader::FULL_SCREEN, "vs_4_0")?, None, Some(&mut vertex))?;
            device.CreatePixelShader(&shader::compile(PIXEL, "ps_4_0")?, None, Some(&mut pixel))?;
            device.CreateBlendState(&blending, Some(&mut blend))?;
            device.CreateBuffer(&buffer, None, Some(&mut place))?;
        }
        let empty = windows::core::Error::empty;
        Ok(Pointer {
            vertex: vertex.ok_or_else(empty)?,
            pixel: pixel.ok_or_else(empty)?,
            blend: blend.ok_or_else(empty)?,
            place: place.ok_or_else(empty)?,
            shape: None,
        })
    }

    /// Where the pointer is on a monitor at `origin`, if it is showing there.
    pub fn find(origin: (i32, i32), size: (u32, u32)) -> Option<(isize, i32, i32)> {
        let mut cursor: CURSORINFO = unsafe { std::mem::zeroed() };
        cursor.cbSize = size_of::<CURSORINFO>() as u32;
        if unsafe { GetCursorInfo(&mut cursor) } == 0 || cursor.flags != CURSOR_SHOWING {
            return None;
        }
        let (x, y) = (cursor.ptScreenPos.x - origin.0, cursor.ptScreenPos.y - origin.1);
        // A large pointer just off the edge can still show.
        let near = x > -256 && y > -256 && x < size.0 as i32 + 256 && y < size.1 as i32 + 256;
        near.then_some((cursor.hCursor as isize, x, y))
    }

    /// The part of a `size` screen the pointer covers, if any. Loads its picture when it changed.
    pub fn area(
        &mut self, device: &ID3D11Device, (cursor, x, y): (isize, i32, i32), size: (u32, u32),
    ) -> Result<Option<D3D11_BOX>> {
        if self.shape.as_ref().is_none_or(|s| s.0 != cursor) {
            let Some((pixels, width, height, hx, hy)) = picture(cursor as HCURSOR) else { return Ok(None) };
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width, Height: height, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, CPUAccessFlags: 0, MiscFlags: 0,
            };
            let data = D3D11_SUBRESOURCE_DATA { pSysMem: pixels.as_ptr().cast(), SysMemPitch: width * 4, SysMemSlicePitch: 0 };
            let (mut texture, mut view) = (None, None);
            unsafe {
                device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
                let texture = texture.ok_or_else(windows::core::Error::empty)?;
                device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            }
            self.shape = view.map(|v| (cursor, v, width, height, hx, hy));
        }
        let Some((_, _, width, height, hx, hy)) = &self.shape else { return Ok(None) };
        let within = |v: i32, most: u32| v.clamp(0, most as i32) as u32;
        let (left, top) = (x - hx, y - hy);
        let part = D3D11_BOX {
            left: within(left, size.0), top: within(top, size.1), front: 0,
            right: within(left + *width as i32, size.0), bottom: within(top + *height as i32, size.1), back: 1,
        };
        Ok((part.left < part.right && part.top < part.bottom).then_some(part))
    }

    /// Paint the pointer whose picture `area` loaded.
    pub fn draw(&self, context: &ID3D11DeviceContext, target: &ID3D11RenderTargetView, (_, x, y): (isize, i32, i32)) {
        let Some((_, image, width, height, hx, hy)) = &self.shape else { return };
        let corner = [(x - hx) as f32, (y - hy) as f32, *width as f32, *height as f32];
        let area = D3D11_VIEWPORT {
            TopLeftX: corner[0], TopLeftY: corner[1], Width: corner[2], Height: corner[3], MinDepth: 0.0, MaxDepth: 1.0,
        };
        unsafe {
            context.UpdateSubresource(&self.place, 0, None, corner.as_ptr().cast(), 0, 0);
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            context.RSSetViewports(Some(&[area]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetShaderResources(0, Some(&[Some(image.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.place.clone())]));
            context.Draw(3, 0);
            // The video processor cannot read a texture that is still bound for drawing.
            context.OMSetRenderTargets(None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn transparency_comes_from_black_and_white_drawings() {
        // Transparent, opaque red, half black, inverting.
        let black = [0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 255, 255, 0];
        let white = [255, 255, 255, 0, 0, 0, 255, 0, 127, 127, 127, 0, 0, 0, 0, 0];
        assert_eq!(super::combine(&black, &white), [0, 0, 0, 0, 0, 0, 255, 255, 0, 0, 0, 128, 0, 0, 0, 255]);
    }
}
