//! Codificador H.264, HEVC o AV1 por hardware a través de Media Foundation (en una RTX es NVENC).
//!
//! Los MFT de hardware son asíncronos: piden entrada (METransformNeedInput) y avisan
//! cuando hay salida (METransformHaveOutput). Todo eso vive en un hilo propio; el
//! compositor solo le manda texturas NV12 que ya están en la GPU.

use crate::config::VideoCodec;
use crate::gpu::Gpu;
use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};
use windows::core::{GUID, Interface};

#[derive(Clone, Debug)]
pub struct VideoConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
    /// Segundos entre keyframes (Twitch y Kick piden 2).
    pub keyframe_secs: u32,
    pub codec: VideoCodec,
}

fn subtype(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::Av1 => MFVideoFormat_AV1,
    }
}

/// Los códecs que la gráfica donde se dibuja sabe codificar por hardware (H.264 siempre
/// va primero, aunque no se encuentre: el error saldrá al arrancar).
pub fn available(gpu: &Gpu) -> Vec<VideoCodec> {
    let ours = adapter_vendor(gpu);
    let mut out = vec![VideoCodec::H264];
    for codec in [VideoCodec::Hevc, VideoCodec::Av1] {
        let found = find_encoders(codec).unwrap_or_default();
        if found.iter().any(|a| ours.as_ref().is_none_or(|v| vendor_of(a).is_some_and(|x| x.eq_ignore_ascii_case(v)))) {
            out.push(codec);
        }
        for a in found {
            let _ = unsafe { a.ShutdownObject() };
        }
    }
    out
}

pub struct EncodedFrame {
    /// Annex-B tal cual sale del codificador.
    pub data: Vec<u8>,
    pub pts_100ns: i64,
    pub keyframe: bool,
    /// SPS/PPS en Annex-B, si el codificador los da aparte en vez de dentro del keyframe.
    pub sequence_header: Option<Vec<u8>>,
}

enum Input {
    Frame { texture: ID3D11Texture2D, pts_100ns: i64 },
    Stop,
}

unsafe impl Send for Input {}

pub struct VideoEncoder {
    tx: Sender<Input>,
    /// Bitrate pedido (kbps); el hilo lo aplica en el siguiente frame si cambió.
    kbps: Arc<AtomicU32>,
    /// Keyframe pedido; el hilo lo fuerza en el siguiente frame.
    force_key: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub name: String,
}

pub fn startup() -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup((MF_SDK_VERSION << 16) | MF_API_VERSION, MFSTARTUP_FULL).context("MFStartup")?;
    }
    Ok(())
}

fn variant_u32(v: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 { Anonymous: ManuallyDrop::new(VARIANT_0_0 { vt: VT_UI4, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: VARIANT_0_0_0 { ulVal: v } }) },
    }
}

fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

/// Busca los codificadores por hardware de ese códec, el preferido primero.
fn find_encoders(codec: VideoCodec) -> Result<Vec<IMFActivate>> {
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    unsafe {
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), Some(&output), &mut list, &mut count)?;
        let mut out = Vec::new();
        for i in 0..count as usize {
            if let Some(a) = (*list.add(i)).take() {
                out.push(a);
            }
        }
        CoTaskMemFree(Some(list as *const _));
        Ok(out)
    }
}

/// Fabricante de la gráfica del dispositivo D3D11, como "VEN_10DE" (NVIDIA).
fn adapter_vendor(gpu: &Gpu) -> Option<String> {
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    let desc = unsafe { gpu.device.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?.GetDesc().ok()? };
    Some(format!("VEN_{:04X}", desc.VendorId))
}

fn vendor_of(a: &IMFActivate) -> Option<String> {
    let mut buf = [0u16; 64];
    let mut len = 0u32;
    unsafe { a.GetString(&MFT_ENUM_HARDWARE_VENDOR_ID_Attribute, &mut buf, Some(&mut len)) }.ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

fn friendly_name(a: &IMFActivate) -> String {
    let mut buf = [0u16; 256];
    let mut len = 0u32;
    match unsafe { a.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, Some(&mut len)) } {
        Ok(()) => String::from_utf16_lossy(&buf[..len as usize]),
        Err(_) => "codificador por hardware".into(),
    }
}

struct Mft {
    transform: IMFTransform,
    codec: Option<ICodecAPI>,
    events: IMFMediaEventGenerator,
    provides_samples: bool,
    output_size: u32,
}

fn create_mft(gpu: &Gpu, cfg: &VideoConfig) -> Result<(Mft, String)> {
    let mut encoders = find_encoders(cfg.codec)?;
    // Primero el codificador de la gráfica donde se dibuja (con varias GPU, los de las
    // otras fallan al recibir nuestras texturas).
    let ours = adapter_vendor(gpu);
    let on_our_gpu = |a: &IMFActivate| ours.as_ref().is_some_and(|v| vendor_of(a).is_some_and(|x| x.eq_ignore_ascii_case(v)));
    encoders.sort_by_key(|a| !on_our_gpu(a));
    if encoders.is_empty() {
        bail!("no hay codificador {} por hardware (¿drivers de la gráfica?)", cfg.codec.label());
    }
    let mut last = anyhow!("ningún codificador aceptó la configuración");
    for activate in encoders {
        let name = friendly_name(&activate);
        let ours = on_our_gpu(&activate);
        match configure(gpu, cfg, &activate) {
            Ok(mft) => return Ok((mft, name)),
            Err(e) => {
                if ours {
                    log::warn!("{name} no sirve: {e:#}");
                } else {
                    log::debug!("{name} (otra gráfica) no sirve: {e:#}");
                }
                last = e;
                let _ = unsafe { activate.ShutdownObject() };
            }
        }
    }
    Err(last)
}

fn configure(gpu: &Gpu, cfg: &VideoConfig, activate: &IMFActivate) -> Result<Mft> {
    unsafe {
        let transform: IMFTransform = activate.ActivateObject()?;
        let attrs = transform.GetAttributes()?;
        attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);

        let mut token = 0u32;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&gpu.device, token)?;
        transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize).context("el codificador no acepta texturas D3D11")?;

        // Los ajustes del códec van antes de fijar los tipos: NVENC no los aplica después.
        let codec = transform.cast::<ICodecAPI>().ok();
        if let Some(codec) = &codec {
            let set = |api: &GUID, v: u32, what: &str| {
                if let Err(e) = codec.SetValue(api, &variant_u32(v)) {
                    log::warn!("el codificador ignora {what}: {e}");
                }
            };
            set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32, "CBR");
            set(&CODECAPI_AVEncCommonMeanBitRate, cfg.kbps * 1000, "bitrate");
            // Búfer VBV de un segundo y techo = media, como OBS para Twitch.
            set(&CODECAPI_AVEncCommonMaxBitRate, cfg.kbps * 1000, "bitrate máximo");
            set(&CODECAPI_AVEncCommonBufferSize, cfg.kbps * 1000, "búfer VBV");
            // Que pueda bajar la calidad todo lo necesario para respetar el bitrate.
            set(&CODECAPI_AVEncVideoMaxQP, 51, "QP máximo");
            set(&CODECAPI_AVEncMPVGOPSize, cfg.fps * cfg.keyframe_secs, "intervalo de keyframes");
            // Sin B-frames: PTS = DTS, menos latencia y nada que reordenar.
            // (NVENC no deja tocarlo, pero ya viene sin B-frames: no es un error.)
            if codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &variant_u32(0)).is_err() {
                log::debug!("el codificador no deja fijar los B-frames");
            }
        }

        // El tipo de salida va antes que el de entrada en los codificadores.
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &subtype(cfg.codec))?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, cfg.kbps * 1000)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, pack(cfg.width, cfg.height))?;
        out.SetUINT64(&MF_MT_FRAME_RATE, pack(cfg.fps, 1))?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        match cfg.codec {
            VideoCodec::H264 => out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?,
            VideoCodec::Hevc => out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH265VProfile_Main_420_8.0 as u32)?,
            // AV1: el perfil Main (8 bits, 4:2:0) es el que dan todos por defecto.
            VideoCodec::Av1 => {}
        }
        transform.SetOutputType(0, &out, 0).with_context(|| format!("tipo de salida {}", cfg.codec.label()))?;

        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, pack(cfg.width, cfg.height))?;
        input.SetUINT64(&MF_MT_FRAME_RATE, pack(cfg.fps, 1))?;
        input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        transform.SetInputType(0, &input, 0).context("tipo de entrada NV12")?;
        // Por si el codificador rehace el control de bitrate al fijar los tipos.
        if let Some(codec) = &codec {
            for (api, v) in
                [(&CODECAPI_AVEncCommonMeanBitRate, cfg.kbps * 1000), (&CODECAPI_AVEncCommonMaxBitRate, cfg.kbps * 1000), (&CODECAPI_AVEncCommonBufferSize, cfg.kbps * 1000)]
            {
                if let Err(e) = codec.SetValue(api, &variant_u32(v)) {
                    log::warn!("bitrate tras los tipos: {e}");
                }
            }
        }

        let info = transform.GetOutputStreamInfo(0)?;
        let provides_samples = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let events: IMFMediaEventGenerator = transform.cast().context("el codificador no es asíncrono")?;
        Ok(Mft { transform, codec, events, provides_samples, output_size: info.cbSize.max(4 * 1024 * 1024) })
    }
}

impl VideoEncoder {
    pub fn start(gpu: &Gpu, cfg: VideoConfig, mut on_frame: impl FnMut(EncodedFrame) + Send + 'static) -> Result<Self> {
        let (tx, rx) = bounded::<Input>(4);
        let (ready_tx, ready_rx) = bounded::<Result<String>>(1);
        let log_cfg = cfg.clone();
        let gpu = gpu.clone();
        let kbps = Arc::new(AtomicU32::new(cfg.kbps));
        let wanted = kbps.clone();
        let force_key = Arc::new(AtomicBool::new(false));
        let key_wanted = force_key.clone();
        let thread = std::thread::Builder::new().name("codificador".into()).spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mft = match create_mft(&gpu, &cfg) {
                Ok((mft, name)) => {
                    let _ = ready_tx.send(Ok(name));
                    mft
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            if let Err(e) = run(&mft, &cfg, &rx, &wanted, &key_wanted, &mut on_frame) {
                log::error!("codificador: {e:#}");
            }
            unsafe {
                let _ = mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            }
        })?;
        let name = ready_rx.recv().map_err(|_| anyhow!("el hilo del codificador terminó"))??;
        log::info!("codificador: {name} ({}x{}@{} {} kbps)", log_cfg.width, log_cfg.height, log_cfg.fps, log_cfg.kbps);
        Ok(Self { tx, kbps, force_key, thread: Some(thread), name })
    }

    /// Entrega un frame NV12. Si el codificador va atrasado, el frame se descarta.
    pub fn push(&self, texture: ID3D11Texture2D, pts_100ns: i64) -> bool {
        match self.tx.try_send(Input::Frame { texture, pts_100ns }) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Cambia el bitrate en caliente (bitrate adaptativo). NVENC lo admite sin reiniciar.
    pub fn set_kbps(&self, kbps: u32) {
        self.kbps.store(kbps, Ordering::Relaxed);
    }

    /// Pide que el siguiente frame sea un keyframe (al empezar a grabar o al reanudar, para
    /// que el archivo no espere hasta el siguiente del GOP y no se pierda el principio).
    pub fn force_keyframe(&self) {
        self.force_key.store(true, Ordering::Relaxed);
    }

    pub fn stop(mut self) {
        let _ = self.tx.send(Input::Stop);
        if let Some(t) = self.thread.take() {
            crate::threads::join_timeout(t, std::time::Duration::from_secs(5), "codificador");
        }
    }
}

fn run(mft: &Mft, cfg: &VideoConfig, rx: &Receiver<Input>, wanted: &AtomicU32, key_wanted: &AtomicBool, on_frame: &mut dyn FnMut(EncodedFrame)) -> Result<()> {
    let duration = 10_000_000 / cfg.fps as i64;
    let mut applied = cfg.kbps;
    let mut draining = false;
    let mut sent_header = false;
    loop {
        let event = unsafe { mft.events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0))? };
        let kind = unsafe { event.GetType()? };
        if kind == METransformNeedInput.0 as u32 {
            if draining {
                continue;
            }
            let kbps = wanted.load(Ordering::Relaxed);
            if kbps != applied {
                applied = kbps;
                if let Some(codec) = &mft.codec {
                    match unsafe { codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variant_u32(kbps * 1000)) } {
                        Ok(()) => log::info!("bitrate de vídeo: {kbps} kbps"),
                        Err(e) => log::warn!("el codificador no deja cambiar el bitrate en marcha: {e}"),
                    }
                }
            }
            match rx.recv() {
                Ok(Input::Frame { texture, pts_100ns }) => unsafe {
                    if key_wanted.swap(false, Ordering::Relaxed)
                        && let Some(codec) = &mft.codec
                        && let Err(e) = codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant_u32(1))
                    {
                        log::warn!("el codificador no deja forzar un keyframe: {e}");
                    }
                    let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(pts_100ns)?;
                    sample.SetSampleDuration(duration)?;
                    mft.transform.ProcessInput(0, &sample, 0)?;
                },
                Ok(Input::Stop) | Err(_) => unsafe {
                    draining = true;
                    mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
                    mft.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
                },
            }
        } else if kind == METransformHaveOutput.0 as u32 {
            if let Some(mut frame) = take_output(mft)? {
                if !sent_header && frame.keyframe {
                    sent_header = true;
                    frame.sequence_header = sequence_header(mft);
                }
                on_frame(frame);
            }
        } else if kind == METransformDrainComplete.0 as u32 {
            return Ok(());
        }
    }
}

fn sequence_header(mft: &Mft) -> Option<Vec<u8>> {
    unsafe {
        let t = mft.transform.GetOutputCurrentType(0).ok()?;
        let size = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()?;
        let mut blob = vec![0u8; size as usize];
        t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None).ok()?;
        Some(blob)
    }
}

fn take_output(mft: &Mft) -> Result<Option<EncodedFrame>> {
    unsafe {
        let own_sample = if mft.provides_samples {
            None
        } else {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(mft.output_size)?)?;
            Some(s)
        };
        let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(own_sample), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        let mut status = 0u32;
        let res = mft.transform.ProcessOutput(0, &mut out, &mut status);
        let sample = ManuallyDrop::take(&mut out[0].pSample);
        drop(ManuallyDrop::take(&mut out[0].pEvents));
        match res {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // El codificador renegocia la salida (por ejemplo tras el primer frame).
                let t = mft.transform.GetOutputAvailableType(0, 0)?;
                mft.transform.SetOutputType(0, &t, 0)?;
                return Ok(None);
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let Some(sample) = sample else { return Ok(None) };
        let pts_100ns = sample.GetSampleTime().unwrap_or(0);
        let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        buffer.Lock(&mut ptr, None, Some(&mut len))?;
        let data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
        buffer.Unlock()?;
        Ok(Some(EncodedFrame { data, pts_100ns, keyframe, sequence_header: None }))
    }
}
