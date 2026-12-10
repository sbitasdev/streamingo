//! BGRA (lienzo) → NV12 (codificador) con el procesador de vídeo de la GPU:
//! escala y convierte a YUV BT.709 de rango limitado en una sola pasada.

use crate::gpu::{Gpu, texture_size};
use anyhow::{Context, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

pub struct Converter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input_size: (u32, u32),
    output_size: (u32, u32),
    /// Vista de entrada cacheada para la última textura usada (la del lienzo no cambia).
    input_view: Option<(usize, ID3D11VideoProcessorInputView)>,
}

unsafe impl Send for Converter {}

impl Converter {
    pub fn new(gpu: &Gpu, input_size: (u32, u32), output_size: (u32, u32), fps: u32) -> Result<Self> {
        let video_device: ID3D11VideoDevice = gpu.device.cast()?;
        let video_context: ID3D11VideoContext1 = gpu.context.cast().context("ID3D11VideoContext1 no disponible")?;
        let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input_size.0,
            InputHeight: input_size.1,
            OutputFrameRate: rate,
            OutputWidth: output_size.0,
            OutputHeight: output_size.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc)? };
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0)? };
        unsafe {
            video_context.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            video_context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            let full = RECT { left: 0, top: 0, right: output_size.0 as i32, bottom: output_size.1 as i32 };
            video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&full));
        }
        Ok(Self { video_device, video_context, enumerator, processor, input_size, output_size, input_view: None })
    }

    pub fn sizes(&self) -> ((u32, u32), (u32, u32)) {
        (self.input_size, self.output_size)
    }

    pub fn output_view(&self, nv12: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let mut view = None;
        unsafe { self.video_device.CreateVideoProcessorOutputView(nv12, &self.enumerator, &desc, Some(&mut view))? };
        Ok(view.unwrap())
    }

    /// Escala `src` a todo el destino, conservando la proporción (bandas negras si hace falta).
    pub fn convert(&mut self, src: &ID3D11Texture2D, dst: &ID3D11VideoProcessorOutputView) -> Result<()> {
        let key = src.as_raw() as usize;
        if self.input_view.as_ref().map(|(k, _)| *k) != Some(key) {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 },
                },
            };
            let mut view = None;
            unsafe { self.video_device.CreateVideoProcessorInputView(src, &self.enumerator, &desc, Some(&mut view))? };
            self.input_view = Some((key, view.unwrap()));
        }
        let (sw, sh) = texture_size(src);
        let (ow, oh) = self.output_size;
        let scale = (ow as f64 / sw as f64).min(oh as f64 / sh as f64);
        let (dw, dh) = ((sw as f64 * scale).round() as i32, (sh as f64 * scale).round() as i32);
        let (dx, dy) = ((ow as i32 - dw) / 2, (oh as i32 - dh) / 2);
        let view = self.input_view.as_ref().unwrap().1.clone();
        unsafe {
            let src_rect = RECT { left: 0, top: 0, right: sw as i32, bottom: sh as i32 };
            let dst_rect = RECT { left: dx, top: dy, right: dx + dw, bottom: dy + dh };
            self.video_context.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&src_rect));
            self.video_context.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&dst_rect));
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(view)),
                ..Default::default()
            };
            let streams = [stream];
            let res = self.video_context.VideoProcessorBlt(&self.processor, dst, 0, &streams);
            let [mut stream] = streams;
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            res.context("VideoProcessorBlt")?;
        }
        Ok(())
    }
}
