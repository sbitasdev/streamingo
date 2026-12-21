//! `streamingo probe archivo.mp4`: abre un vídeo con Media Foundation, lo descodifica entero y
//! dice qué códec, tamaño y cuántos frames tiene. Para comprobar que lo grabado se reproduce
//! (con los descodificadores de Windows, los mismos que usa su reproductor).

use anyhow::{Context, Result, bail};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{GUID, HSTRING};

const FIRST_VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn fourcc(g: &GUID) -> String {
    let b = g.data1.to_le_bytes();
    if b.iter().all(|c| c.is_ascii_graphic()) { String::from_utf8_lossy(&b).into_owned() } else { format!("{g:?}") }
}

pub fn run(args: &[String]) -> Result<()> {
    let Some(path) = args.first() else { bail!("uso: streamingo probe archivo.mp4") };
    crate::encoder::startup()?;
    let full = std::fs::canonicalize(path).with_context(|| format!("no existe {path}"))?;
    let url = full.display().to_string().trim_start_matches(r"\\?\").to_owned();
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(url.as_str()), None).context("Media Foundation no abre el archivo")?;
        let native = reader.GetNativeMediaType(FIRST_VIDEO, 0).context("no hay pista de vídeo")?;
        let codec = fourcc(&native.GetGUID(&MF_MT_SUBTYPE)?);
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
        // Pedir NV12 obliga a descodificar cada frame (si falta el descodificador, falla aquí).
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(FIRST_VIDEO, None, &out).with_context(|| format!("no hay descodificador de {codec}"))?;
        let (mut frames, mut first, mut last, mut gaps) = (0u64, None::<i64>, 0i64, 0u64);
        let mut prev: Option<i64> = None;
        loop {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample = None;
            reader.ReadSample(FIRST_VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                bail!("error al descodificar en el frame {frames}");
            }
            if sample.is_some() {
                frames += 1;
                first.get_or_insert(ts);
                // Más de 50 ms entre frames: un hueco.
                if prev.is_some_and(|p| ts - p > 500_000) {
                    gaps += 1;
                }
                prev = Some(ts);
                last = ts;
            }
        }
        let secs = (last - first.unwrap_or(0)) as f64 / 1e7;
        println!("códec {codec}, {}x{}, {frames} frames descodificados en {secs:.2} s ({:.1} fps), {gaps} huecos", size >> 32, size & 0xFFFF_FFFF, frames as f64 / secs.max(0.001));
        if frames == 0 {
            bail!("no se descodificó ningún frame");
        }
    }
    Ok(())
}
