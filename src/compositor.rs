//! Compositor: dibuja las fuentes de una escena sobre el lienzo BGRA, en la GPU.
//!
//! Cada elemento es un quad generado en el vertex shader (sin vertex buffer) con su
//! rectángulo de destino, su recorte y su opacidad. El lienzo usa alfa premultiplicado,
//! que es como llegan las fuentes web y como dejamos las imágenes PNG al cargarlas.

use crate::gpu::{Gpu, texture_size};
use anyhow::{Context, Result, anyhow};
use std::collections::HashMap;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{Interface, PCSTR, s};

const SHADER: &str = r#"
cbuffer Item : register(b0) {
    float4 dst;      // x0, y0, x1, y1 en NDC
    float4 uv;       // u0, v0, u1, v1
    float4 params;   // opacidad, -, -, -
    float4 bounds;   // uv mínimo y máximo: el recorte, medio texel hacia dentro
};
Texture2D tex : register(t0);
SamplerState smp : register(s0);
struct VsOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VsOut vs(uint id : SV_VertexID) {
    float2 c = float2(id & 1, id >> 1);           // (0,0) (1,0) (0,1) (1,1)
    VsOut o;
    o.pos = float4(lerp(dst.x, dst.z, c.x), lerp(dst.y, dst.w, c.y), 0, 1);
    o.uv = float2(lerp(uv.x, uv.z, c.x), lerp(uv.y, uv.w, c.y));
    return o;
}
float4 ps(VsOut i) : SV_Target {
    // Sin esto, el filtro bilineal mezcla el borde con lo que quedó fuera del recorte.
    return tex.Sample(smp, clamp(i.uv, bounds.xy, bounds.zw)) * params.x;
}
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Recorte en píxeles de la fuente: izquierda, arriba, derecha, abajo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

/// Lo que el compositor necesita de cada elemento visible, ya resuelto.
pub struct DrawItem {
    pub texture: ID3D11Texture2D,
    pub rect: Rect,
    pub crop: Crop,
    pub opacity: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ItemConstants {
    dst: [f32; 4],
    uv: [f32; 4],
    params: [f32; 4],
    bounds: [f32; 4],
}

pub struct Compositor {
    gpu: Gpu,
    pub width: u32,
    pub height: u32,
    pub canvas: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cbuffer: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    srvs: HashMap<usize, ID3D11ShaderResourceView>,
}

unsafe impl Send for Compositor {}

fn compile(src: &str, entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    let mut errors = None;
    let res = unsafe {
        D3DCompile(src.as_ptr() as *const _, src.len(), s!("noobs.hlsl"), None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut errors))
    };
    if let Err(e) = res {
        let msg = errors
            .map(|b| unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).into_owned() })
            .unwrap_or_default();
        return Err(anyhow!("error compilando shader: {e} {msg}"));
    }
    code.ok_or_else(|| anyhow!("shader vacío"))
}

fn blob_bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

impl Compositor {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> Result<Self> {
        let canvas = gpu.texture(width, height, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        unsafe {
            let d = &gpu.device;
            let mut rtv = None;
            d.CreateRenderTargetView(&canvas, None, Some(&mut rtv))?;
            let vs_blob = compile(SHADER, s!("vs"), s!("vs_4_0"))?;
            let ps_blob = compile(SHADER, s!("ps"), s!("ps_4_0"))?;
            let mut vs = None;
            d.CreateVertexShader(blob_bytes(&vs_blob), None, Some(&mut vs))?;
            let mut ps = None;
            d.CreatePixelShader(blob_bytes(&ps_blob), None, Some(&mut ps))?;
            let mut cbuffer = None;
            d.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<ItemConstants>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cbuffer),
            )?;
            let mut sampler = None;
            d.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            d.CreateBlendState(&blend_desc, Some(&mut blend))?;
            Ok(Self {
                gpu: gpu.clone(),
                width,
                height,
                canvas,
                rtv: rtv.unwrap(),
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                cbuffer: cbuffer.unwrap(),
                sampler: sampler.unwrap(),
                blend: blend.unwrap(),
                srvs: HashMap::new(),
            })
        }
    }

    fn srv(&mut self, tex: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
        let key = tex.as_raw() as usize;
        if let Some(v) = self.srvs.get(&key) {
            return Ok(v.clone());
        }
        if self.srvs.len() > 64 {
            self.srvs.clear(); // texturas que ya no existen (fuentes que cambiaron de tamaño)
        }
        let mut v = None;
        unsafe { self.gpu.device.CreateShaderResourceView(tex, None, Some(&mut v)) }.context("vista de textura")?;
        let v = v.unwrap();
        self.srvs.insert(key, v.clone());
        Ok(v)
    }

    /// Dibuja los elementos en orden (el primero queda al fondo).
    pub fn render(&mut self, items: &[DrawItem], background: [f32; 4]) -> Result<()> {
        let rtv = self.rtv.clone();
        let (w, h) = (self.width, self.height);
        self.render_to(&rtv, w, h, items, background)
    }

    /// Dibuja sobre cualquier destino (la vista previa usa el back buffer de su ventana).
    /// Los rectángulos de `items` están en píxeles de ese destino.
    pub fn render_to(&mut self, rtv: &ID3D11RenderTargetView, width: u32, height: u32, items: &[DrawItem], background: [f32; 4]) -> Result<()> {
        let ctx = self.gpu.context.clone();
        unsafe {
            ctx.ClearRenderTargetView(rtv, &background);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.IASetInputLayout(None);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.cbuffer.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuffer.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.OMSetBlendState(&self.blend, None, 0xFFFF_FFFF);
        }
        for item in items {
            if item.opacity <= 0.0 || item.rect.w <= 0.0 || item.rect.h <= 0.0 {
                continue;
            }
            let (tw, th) = texture_size(&item.texture);
            let c = item.crop;
            if c.left + c.right >= tw || c.top + c.bottom >= th {
                continue;
            }
            let k = Self::constants(item, tw, th, width, height);
            let srv = self.srv(&item.texture)?;
            unsafe {
                ctx.UpdateSubresource(&self.cbuffer, 0, None, &k as *const _ as *const _, 0, 0);
                ctx.PSSetShaderResources(0, Some(&[Some(srv)]));
                ctx.Draw(4, 0);
            }
        }
        unsafe { ctx.PSSetShaderResources(0, Some(&[None])) };
        Ok(())
    }

    fn constants(item: &DrawItem, tw: u32, th: u32, width: u32, height: u32) -> ItemConstants {
        let (cw, ch) = (width as f32, height as f32);
        let r = item.rect;
        let ndc_x = |x: f32| x / cw * 2.0 - 1.0;
        let ndc_y = |y: f32| 1.0 - y / ch * 2.0;
        let c = item.crop;
        let (hx, hy) = (0.5 / tw as f32, 0.5 / th as f32);
        let (u0, v0) = (c.left as f32 / tw as f32, c.top as f32 / th as f32);
        let (u1, v1) = ((tw - c.right) as f32 / tw as f32, (th - c.bottom) as f32 / th as f32);
        ItemConstants {
            dst: [ndc_x(r.x), ndc_y(r.y), ndc_x(r.x + r.w), ndc_y(r.y + r.h)],
            uv: [u0, v0, u1, v1],
            params: [item.opacity.clamp(0.0, 1.0), 0.0, 0.0, 0.0],
            bounds: [u0 + hx, v0 + hy, (u1 - hx).max(u0 + hx), (v1 - hy).max(v0 + hy)],
        }
    }

    /// Copia el lienzo a una textura legible por CPU (para capturas y tests).
    pub fn read_pixels(&self) -> Result<Vec<u8>> {
        read_texture(&self.gpu, &self.canvas)
    }
}

/// Lee una textura BGRA a memoria (filas compactas de `ancho * 4` bytes).
pub fn read_texture(gpu: &Gpu, tex: &ID3D11Texture2D) -> Result<Vec<u8>> {
    let (w, h) = texture_size(tex);
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        gpu.context.CopyResource(&staging, tex);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let row = std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), w as usize * 4);
            out.extend_from_slice(row);
        }
        gpu.context.Unmap(&staging, 0);
        Ok(out)
    }
}

/// Crea una textura BGRA (alfa premultiplicado) a partir de píxeles en memoria.
pub fn texture_from_pixels(gpu: &Gpu, w: u32, h: u32, bgra: &[u8]) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let mut tex = None;
    unsafe { gpu.device.CreateTexture2D(&desc, Some(&data), Some(&mut tex)) }?;
    Ok(tex.unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(gpu: &Gpu, w: u32, h: u32, bgra: [u8; 4]) -> ID3D11Texture2D {
        let px: Vec<u8> = (0..w * h).flat_map(|_| bgra).collect();
        texture_from_pixels(gpu, w, h, &px).unwrap()
    }

    fn at(px: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    /// Pinta un rojo opaco y encima un verde al 50 %: comprueba posición, orden y mezcla.
    #[test]
    fn compone_posicion_orden_y_opacidad() {
        let Ok(gpu) = Gpu::new() else { return }; // sin GPU (CI) no se puede probar
        let mut comp = Compositor::new(&gpu, 64, 32).unwrap();
        let red = solid(&gpu, 4, 4, [0, 0, 255, 255]);
        let green = solid(&gpu, 4, 4, [0, 255, 0, 255]);
        comp.render(
            &[
                DrawItem { texture: red, rect: Rect { x: 0.0, y: 0.0, w: 32.0, h: 32.0 }, crop: Crop::default(), opacity: 1.0 },
                DrawItem { texture: green, rect: Rect { x: 16.0, y: 0.0, w: 32.0, h: 16.0 }, crop: Crop::default(), opacity: 0.5 },
            ],
            [0.0, 0.0, 0.0, 1.0],
        )
        .unwrap();
        let px = comp.read_pixels().unwrap();
        assert_eq!(at(&px, 64, 4, 20), [0, 0, 255, 255]); // solo rojo
        let mixed = at(&px, 64, 20, 4); // rojo + verde al 50 %
        assert!((mixed[1] as i32 - 128).abs() <= 2 && (mixed[2] as i32 - 128).abs() <= 2, "{mixed:?}");
        let g = at(&px, 64, 40, 4); // verde al 50 % sobre negro
        assert!((g[1] as i32 - 128).abs() <= 2 && g[2] == 0, "{g:?}");
        assert_eq!(at(&px, 64, 60, 28), [0, 0, 0, 255]); // fondo
    }

    #[test]
    fn recorta_la_fuente() {
        let Ok(gpu) = Gpu::new() else { return };
        let mut comp = Compositor::new(&gpu, 8, 8).unwrap();
        // Mitad izquierda azul, mitad derecha blanca; recortamos la izquierda.
        let px: Vec<u8> = (0..8 * 8).flat_map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let tex = texture_from_pixels(&gpu, 8, 8, &px).unwrap();
        comp.render(&[DrawItem { texture: tex, rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: 8.0 }, crop: Crop { left: 4, ..Default::default() }, opacity: 1.0 }], [0.0; 4])
            .unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 0, 0), [255, 255, 255, 255]);
        assert_eq!(at(&out, 8, 7, 7), [255, 255, 255, 255]);
    }
}
