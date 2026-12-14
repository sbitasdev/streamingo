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
    float4 params;   // opacidad, máscara (0 no, 1 transparencia, 2 brillo), desplazamiento u y v
    float4 bounds;   // uv mínimo y máximo: el recorte, medio texel hacia dentro
    float4 color;    // brillo, contraste, saturación, gamma
    float4 key;      // croma: color RGB y activado (0/1)
    float4 key2;     // croma: similitud, suavidad, -, -
    float4 xform;    // ancho y alto del destino en píxeles, coseno y seno del giro
    float4 pivot;    // punto (en píxeles) alrededor del que se gira, -, -
};
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);
// Crominancia BT.709: el croma compara colores sin fijarse en la luz.
float2 cbcr(float3 c) {
    return float2(dot(c, float3(-0.1146, -0.3854, 0.5)), dot(c, float3(0.5, -0.4542, -0.0458)));
}
Texture2D tex : register(t0);
Texture2D maskTex : register(t1);
SamplerState smp : register(s0);
struct VsOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VsOut vs(uint id : SV_VertexID) {
    float2 c = float2(id & 1, id >> 1);           // (0,0) (1,0) (0,1) (1,1)
    VsOut o;
    float2 ndc = float2(lerp(dst.x, dst.z, c.x), lerp(dst.y, dst.w, c.y));
    if (xform.w != 0.0) {
        // Giro en píxeles (con la y hacia abajo: ángulo positivo = sentido horario).
        float2 px = float2((ndc.x + 1.0) * 0.5 * xform.x, (1.0 - ndc.y) * 0.5 * xform.y) - pivot.xy;
        px = float2(px.x * xform.z - px.y * xform.w, px.x * xform.w + px.y * xform.z) + pivot.xy;
        ndc = float2(px.x / xform.x * 2.0 - 1.0, 1.0 - px.y / xform.y * 2.0);
    }
    o.pos = float4(ndc, 0, 1);
    o.uv = float2(lerp(uv.x, uv.z, c.x), lerp(uv.y, uv.w, c.y));
    return o;
}
float4 ps(VsOut i) : SV_Target {
    // Desplazamiento: la imagen corre y da la vuelta (sobre la fuente entera, antes del recorte).
    float2 suv = (params.z != 0.0 || params.w != 0.0) ? frac(i.uv + params.zw) : i.uv;
    // Sin esto, el filtro bilineal mezcla el borde con lo que quedó fuera del recorte.
    float4 c = tex.Sample(smp, clamp(suv, bounds.xy, bounds.zw));
    float a = c.a;
    float3 rgb = a > 0.0 ? c.rgb / a : float3(0, 0, 0);   // los filtros trabajan sin premultiplicar
    if (key.w > 0.5) {
        float d = distance(cbcr(rgb), cbcr(key.rgb));
        a *= saturate((d - key2.x) / max(key2.y, 0.0001));
        // Reflejo del fondo en los bordes: lo que se parece al color clave pierde saturación.
        float l = dot(rgb, LUMA);
        rgb = lerp(float3(l, l, l), rgb, saturate(d / max(key2.x + key2.y, 0.0001)));
    }
    rgb = pow(saturate(rgb), 1.0 / max(color.w, 0.01));
    rgb = (rgb - 0.5) * color.y + 0.5 + color.x;
    float l2 = dot(rgb, LUMA);
    rgb = saturate(lerp(float3(l2, l2, l2), rgb, color.z));
    if (params.y > 0.5) {
        // Máscara de imagen estirada sobre la fuente: su transparencia (o su brillo) recorta.
        float4 m = maskTex.Sample(smp, i.uv);
        a *= params.y > 1.5 ? dot(m.a > 0.0 ? m.rgb / m.a : float3(0, 0, 0), LUMA) * m.a : m.a;
    }
    return float4(rgb * a, a) * params.x;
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

/// Croma (fondo verde): lo parecido a `color` se vuelve transparente.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ChromaKey {
    /// RGB del fondo.
    pub color: [u8; 3],
    /// Distancia de color (0–1) que se quita del todo. Como «similitud» de OBS / 1000.
    pub similarity: f32,
    /// Margen de transición desde transparente a opaco.
    pub smoothness: f32,
}

impl Default for ChromaKey {
    fn default() -> Self {
        Self { color: [0, 255, 0], similarity: 0.4, smoothness: 0.08 }
    }
}

/// Máscara de imagen (cámara redonda, marcos): la imagen se estira sobre la fuente y lo
/// transparente (o lo oscuro, con `luma`) de la máscara deja de verse.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mask {
    pub path: String,
    /// Usar el brillo de la imagen en vez de su transparencia (máscaras en blanco y negro).
    #[serde(default)]
    pub luma: bool,
}

/// Desplazamiento continuo (rótulos que corren), en píxeles de la fuente por segundo.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Scroll {
    pub x: f32,
    pub y: f32,
}

/// Corrección de color, croma, máscara y desplazamiento de un elemento. Por defecto no
/// cambia nada.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Filters {
    /// −1 a 1 (0 = igual).
    pub brightness: f32,
    /// 0 a 4 (1 = igual).
    pub contrast: f32,
    /// 0 = blanco y negro, 1 = igual, más = más vivo.
    pub saturation: f32,
    /// Más de 1 aclara las sombras, menos de 1 las oscurece.
    pub gamma: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chroma: Option<ChromaKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll: Option<Scroll>,
}

impl Default for Filters {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 1.0, saturation: 1.0, gamma: 1.0, chroma: None, mask: None, scroll: None }
    }
}

impl Filters {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }
}

/// Giro y volteo de un elemento.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Xform {
    /// Grados en sentido horario.
    pub rotation: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Punto alrededor del que se gira; sin él, el centro del rectángulo.
    pub pivot: Option<(f32, f32)>,
    /// Segundos desde que arrancó el motor, para el desplazamiento.
    pub time: f32,
}

/// Lo que el compositor necesita de cada elemento visible, ya resuelto.
pub struct DrawItem {
    pub texture: ID3D11Texture2D,
    pub rect: Rect,
    pub crop: Crop,
    pub opacity: f32,
    pub filters: Filters,
    pub xform: Xform,
    /// Textura de la máscara de imagen, si `filters.mask` está puesta y se pudo cargar.
    pub mask: Option<ID3D11Texture2D>,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ItemConstants {
    dst: [f32; 4],
    uv: [f32; 4],
    params: [f32; 4],
    bounds: [f32; 4],
    color: [f32; 4],
    key: [f32; 4],
    key2: [f32; 4],
    xform: [f32; 4],
    pivot: [f32; 4],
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
    let res =
        unsafe { D3DCompile(src.as_ptr() as *const _, src.len(), s!("noobs.hlsl"), None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut errors)) };
    if let Err(e) = res {
        let msg =
            errors.map(|b| unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).into_owned() }).unwrap_or_default();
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
        // Todo el dibujo bajo el candado: el compositor del directo y el de la vista
        // previa comparten contexto desde hilos distintos (ver Gpu::draw_lock).
        let draw_lock = self.gpu.draw_lock.clone();
        let _guard = draw_lock.lock();
        unsafe {
            ctx.ClearRenderTargetView(rtv, &background);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: width as f32, Height: height as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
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
            let mask = match (&item.mask, &item.filters.mask) {
                (Some(m), Some(_)) => Some(self.srv(m)?),
                _ => None,
            };
            unsafe {
                ctx.UpdateSubresource(&self.cbuffer, 0, None, &k as *const _ as *const _, 0, 0);
                ctx.PSSetShaderResources(0, Some(&[Some(srv), mask]));
                ctx.Draw(4, 0);
            }
        }
        unsafe { ctx.PSSetShaderResources(0, Some(&[None, None])) };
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
        let x = item.xform;
        let (su0, su1) = if x.flip_h { (u1, u0) } else { (u0, u1) };
        let (sv0, sv1) = if x.flip_v { (v1, v0) } else { (v0, v1) };
        let (sin, cos) = x.rotation.to_radians().sin_cos();
        let pivot = x.pivot.unwrap_or((r.x + r.w / 2.0, r.y + r.h / 2.0));
        ItemConstants {
            dst: [ndc_x(r.x), ndc_y(r.y), ndc_x(r.x + r.w), ndc_y(r.y + r.h)],
            uv: [su0, sv0, su1, sv1],
            xform: [cw, ch, cos, if x.rotation % 360.0 == 0.0 { 0.0 } else { sin }],
            pivot: [pivot.0, pivot.1, 0.0, 0.0],
            params: {
                let mask = match (&item.mask, &item.filters.mask) {
                    (Some(_), Some(m)) => 1.0 + m.luma as u8 as f32,
                    _ => 0.0,
                };
                // Cuánto ha corrido ya, en fracciones de la textura (da la vuelta).
                let (su, sv) = item.filters.scroll.map_or((0.0, 0.0), |s| {
                    let t = x.time as f64;
                    ((t * s.x as f64 / tw as f64).rem_euclid(1.0) as f32, (t * s.y as f64 / th as f64).rem_euclid(1.0) as f32)
                });
                [item.opacity.clamp(0.0, 1.0), mask, su, sv]
            },
            bounds: [u0 + hx, v0 + hy, (u1 - hx).max(u0 + hx), (v1 - hy).max(v0 + hy)],
            color: {
                let f = &item.filters;
                [f.brightness.clamp(-1.0, 1.0), f.contrast.clamp(0.0, 4.0), f.saturation.clamp(0.0, 4.0), f.gamma.clamp(0.1, 4.0)]
            },
            key: match &item.filters.chroma {
                Some(k) => [k.color[0] as f32 / 255.0, k.color[1] as f32 / 255.0, k.color[2] as f32 / 255.0, 1.0],
                None => [0.0; 4],
            },
            key2: item.filters.chroma.map_or([0.0; 4], |k| [k.similarity.clamp(0.0, 1.0), k.smoothness.clamp(0.0, 1.0), 0.0, 0.0]),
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
                DrawItem {
                    texture: red,
                    rect: Rect { x: 0.0, y: 0.0, w: 32.0, h: 32.0 },
                    crop: Crop::default(),
                    opacity: 1.0,
                    filters: Filters::default(),
                    xform: Xform::default(),
                    mask: None,
                },
                DrawItem {
                    texture: green,
                    rect: Rect { x: 16.0, y: 0.0, w: 32.0, h: 16.0 },
                    crop: Crop::default(),
                    opacity: 0.5,
                    filters: Filters::default(),
                    xform: Xform::default(),
                    mask: None,
                },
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

    /// Voltear intercambia los lados; girar 90° pone el lado izquierdo arriba.
    #[test]
    fn voltea_y_gira() {
        let Ok(gpu) = Gpu::new() else { return };
        let mut comp = Compositor::new(&gpu, 8, 8).unwrap();
        // Mitad izquierda azul, mitad derecha blanca.
        let px: Vec<u8> = (0..8 * 8).flat_map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let tex = texture_from_pixels(&gpu, 8, 8, &px).unwrap();
        let item = |xform| DrawItem {
            texture: tex.clone(),
            rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: 8.0 },
            crop: Crop::default(),
            opacity: 1.0,
            filters: Filters::default(),
            xform,
            mask: None,
        };
        comp.render(&[item(Xform { flip_h: true, ..Default::default() })], [0.0; 4]).unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 0, 4), [255, 255, 255, 255]);
        assert_eq!(at(&out, 8, 7, 4), [255, 0, 0, 255]);
        // 90° en sentido horario: lo que estaba a la izquierda queda arriba.
        comp.render(&[item(Xform { rotation: 90.0, ..Default::default() })], [0.0; 4]).unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 4, 0), [255, 0, 0, 255]);
        assert_eq!(at(&out, 8, 4, 7), [255, 255, 255, 255]);
    }

    /// Máscara: lo transparente de la máscara recorta; desplazamiento: la imagen corre.
    #[test]
    fn mascara_y_desplazamiento() {
        let Ok(gpu) = Gpu::new() else { return };
        let mut comp = Compositor::new(&gpu, 8, 8).unwrap();
        let white = solid(&gpu, 8, 8, [255, 255, 255, 255]);
        // Máscara: mitad izquierda opaca, derecha transparente.
        let px: Vec<u8> = (0..8 * 8).flat_map(|i| if i % 8 < 4 { [255, 255, 255, 255] } else { [0, 0, 0, 0] }).collect();
        let mask = texture_from_pixels(&gpu, 8, 8, &px).unwrap();
        let filters = Filters { mask: Some(Mask { path: String::new(), luma: false }), ..Default::default() };
        let item =
            DrawItem { texture: white, rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: 8.0 }, crop: Crop::default(), opacity: 1.0, filters, xform: Xform::default(), mask: Some(mask) };
        comp.render(&[item], [0.0; 4]).unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 1, 4), [255, 255, 255, 255]);
        assert_eq!(at(&out, 8, 6, 4), [0, 0, 0, 0]);
        // Desplazamiento de media textura: mitad azul / blanca se intercambian.
        let px: Vec<u8> = (0..8 * 8).flat_map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let tex = texture_from_pixels(&gpu, 8, 8, &px).unwrap();
        let filters = Filters { scroll: Some(Scroll { x: 4.0, y: 0.0 }), ..Default::default() };
        let item = DrawItem {
            texture: tex,
            rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: 8.0 },
            crop: Crop::default(),
            opacity: 1.0,
            filters,
            xform: Xform { time: 1.0, ..Default::default() },
            mask: None,
        };
        comp.render(&[item], [0.0; 4]).unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 1, 4), [255, 255, 255, 255]);
        assert_eq!(at(&out, 8, 6, 4), [255, 0, 0, 255]);
    }

    #[test]
    fn recorta_la_fuente() {
        let Ok(gpu) = Gpu::new() else { return };
        let mut comp = Compositor::new(&gpu, 8, 8).unwrap();
        // Mitad izquierda azul, mitad derecha blanca; recortamos la izquierda.
        let px: Vec<u8> = (0..8 * 8).flat_map(|i| if i % 8 < 4 { [255, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
        let tex = texture_from_pixels(&gpu, 8, 8, &px).unwrap();
        comp.render(
            &[DrawItem {
                texture: tex,
                rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: 8.0 },
                crop: Crop { left: 4, ..Default::default() },
                opacity: 1.0,
                filters: Filters::default(),
                xform: Xform::default(),
                mask: None,
            }],
            [0.0; 4],
        )
        .unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 0, 0), [255, 255, 255, 255]);
        assert_eq!(at(&out, 8, 7, 7), [255, 255, 255, 255]);
    }

    #[test]
    fn filtros_de_color_y_croma() {
        let Ok(gpu) = Gpu::new() else { return };
        let mut comp = Compositor::new(&gpu, 8, 4).unwrap();
        // Izquierda verde de croma, derecha roja.
        let px: Vec<u8> = (0..8 * 4).flat_map(|i| if i % 8 < 4 { [40, 220, 30, 255] } else { [0, 0, 200, 255] }).collect();
        let tex = texture_from_pixels(&gpu, 8, 4, &px).unwrap();
        let item = |filters| DrawItem {
            texture: tex.clone(),
            rect: Rect { x: 0.0, y: 0.0, w: 8.0, h: 4.0 },
            crop: Crop::default(),
            opacity: 1.0,
            filters,
            xform: Xform::default(),
            mask: None,
        };
        // Filtros neutros: idéntico.
        comp.render(&[item(Filters::default())], [0.0; 4]).unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 1, 1), [40, 220, 30, 255]);
        // Croma verde: el verde desaparece, el rojo sigue opaco.
        comp.render(&[item(Filters { chroma: Some(ChromaKey::default()), ..Default::default() })], [0.0; 4]).unwrap();
        let out = comp.read_pixels().unwrap();
        assert_eq!(at(&out, 8, 1, 1)[3], 0, "el verde debería ser transparente");
        let red = at(&out, 8, 6, 1);
        assert_eq!(red[3], 255);
        assert!(red[2] > 180 && red[1] < 20, "{red:?}");
        // Saturación 0: gris (los tres canales iguales).
        comp.render(&[item(Filters { saturation: 0.0, ..Default::default() })], [0.0; 4]).unwrap();
        let g = at(&comp.read_pixels().unwrap(), 8, 6, 1);
        assert!(g[0].abs_diff(g[1]) <= 1 && g[1].abs_diff(g[2]) <= 1, "{g:?}");
        // Brillo +0.2 aclara.
        comp.render(&[item(Filters { brightness: 0.2, ..Default::default() })], [0.0; 4]).unwrap();
        let b = at(&comp.read_pixels().unwrap(), 8, 6, 1);
        assert!(b[2] > 240 && b[0] > 40, "{b:?}");
    }
}
