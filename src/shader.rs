//! Compiles the two tiny shaders at run time with the compiler that ships with Windows.
use windows::{
    Win32::Graphics::Direct3D::Fxc::D3DCompile,
    core::{PCSTR, Result, s},
};

/// One triangle that covers the whole render target.
pub const FULL_SCREEN: &str = "
float4 main(uint i : SV_VertexID) : SV_Position {
    return float4(float2((i << 1) & 2, i & 2) * float2(2, -2) + float2(-1, 1), 0, 1);
}";

pub fn compile(source: &str, profile: &str) -> Result<Vec<u8>> {
    let profile = format!("{profile}\0");
    let (mut code, mut errors) = (None, None);
    unsafe {
        D3DCompile(
            source.as_ptr().cast(), source.len(), None, None, None, s!("main"), PCSTR(profile.as_ptr()), 0, 0,
            &mut code, Some(&mut errors),
        )?;
        let code = code.ok_or_else(windows::core::Error::empty)?;
        Ok(std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize()).to_vec())
    }
}
