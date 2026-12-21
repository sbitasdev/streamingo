//! Paquetes de medios en formato FLV, que es lo que viaja dentro de RTMP.
//!
//! El codificador H.264 entrega Annex-B (prefijos 00 00 01); RTMP quiere AVCC
//! (cada NAL precedida de su longitud en 4 bytes) y una cabecera de secuencia
//! con SPS y PPS antes del primer frame.

use crate::amf::Amf;
use bytes::Bytes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketKind {
    Audio,
    Video,
    Script,
    /// Segunda pista de audio para el VOD de Twitch (sin lo marcado «solo en directo»), en
    /// formato Enhanced RTMP multipista, pista 1 (como la «pista VOD de Twitch» de OBS).
    VodAudio,
    /// Una entrada de audio sola, para grabarla en su propia pista (índice de la entrada
    /// grabada aparte). Solo va a la grabación, nunca a los destinos.
    TrackAudio(u8),
    /// Vídeo de la grabación cuando va en otro códec que la emisión (un segundo codificador).
    /// Solo va a la grabación y a la repetición, como vídeo normal.
    RecordVideo,
}

impl PacketKind {
    pub fn rtmp_type(self) -> u8 {
        match self {
            PacketKind::Audio | PacketKind::VodAudio | PacketKind::TrackAudio(_) => 8,
            PacketKind::Video | PacketKind::RecordVideo => 9,
            PacketKind::Script => 18,
        }
    }
}

/// Un mensaje listo para enviar: cuerpo de etiqueta FLV + marca de tiempo en ms.
#[derive(Clone, Debug)]
pub struct MediaPacket {
    pub kind: PacketKind,
    pub timestamp_ms: u32,
    pub keyframe: bool,
    /// Cabecera de secuencia (AVC/AAC config): se reenvía a cada destino que (re)conecta.
    pub is_header: bool,
    pub data: Bytes,
}

/// Parte un flujo Annex-B en NALs (sin los prefijos).
pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut i = 0;
    let mut start = None;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            if let Some(s) = start {
                // Un prefijo de 4 bytes deja un 0 colgando al final de la NAL anterior.
                let mut end = i;
                while end > s && data[end - 1] == 0 {
                    end -= 1;
                }
                nals.push(&data[s..end]);
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    if let Some(s) = start
        && s < data.len()
    {
        nals.push(&data[s..]);
    }
    nals
}

pub fn nal_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0, |b| b & 0x1F)
}

/// AVCDecoderConfigurationRecord dentro de una etiqueta de vídeo FLV.
pub fn avc_sequence_header(sps: &[u8], pps: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(16 + sps.len() + pps.len());
    out.extend_from_slice(&[0x17, 0x00, 0, 0, 0]);
    out.push(1); // configurationVersion
    out.push(sps.get(1).copied().unwrap_or(0x64)); // profile
    out.push(sps.get(2).copied().unwrap_or(0)); // compatibility
    out.push(sps.get(3).copied().unwrap_or(0x28)); // level
    out.push(0xFF); // longitud de NAL = 4 bytes
    out.push(0xE1); // 1 SPS
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1); // 1 PPS
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    Bytes::from(out)
}

/// Convierte la salida de un frame del codificador. Devuelve la cabecera de secuencia
/// si el frame traía SPS/PPS, y el frame en AVCC (si tenía alguna NAL de imagen).
pub struct AvcFrame {
    pub header: Option<Bytes>,
    pub frame: Option<Bytes>,
    pub keyframe: bool,
}

pub fn avc_frame(annex_b: &[u8], composition_offset_ms: i32) -> AvcFrame {
    let mut sps = None;
    let mut pps = None;
    let mut keyframe = false;
    let mut body = Vec::with_capacity(annex_b.len() + 16);
    body.extend_from_slice(&[0, 1, 0, 0, 0]);
    let cts = composition_offset_ms.clamp(-0x80_0000, 0x7F_FFFF) as u32;
    body[2..5].copy_from_slice(&cts.to_be_bytes()[1..]);
    let mut has_picture = false;
    for nal in split_annex_b(annex_b) {
        match nal_type(nal) {
            7 => sps = Some(nal),
            8 => pps = Some(nal),
            9 => {} // delimitador de unidad de acceso: RTMP no lo necesita
            t => {
                if t == 5 {
                    keyframe = true;
                }
                has_picture |= (1..=5).contains(&t);
                body.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                body.extend_from_slice(nal);
            }
        }
    }
    body[0] = if keyframe { 0x17 } else { 0x27 };
    AvcFrame { header: sps.zip(pps).map(|(s, p)| avc_sequence_header(s, p)), frame: has_picture.then(|| Bytes::from(body)), keyframe }
}

/// Rellena un frame de vídeo (ya en formato FLV) hasta `target` bytes con un NAL de relleno
/// (tipo 12, «filler data»), que los descodificadores ignoran. Para la prueba de conexión: así
/// se envía el bitrate entero aunque la imagen apenas cambie. None si no hace falta o no cabe.
pub fn pad_avc(frame: &[u8], target: usize) -> Option<Bytes> {
    if frame.len() < 5 || frame[1] != 1 || frame.len() + 6 > target {
        return None;
    }
    let nal_len = target - frame.len() - 4;
    let mut out = Vec::with_capacity(target);
    out.extend_from_slice(frame);
    out.extend_from_slice(&(nal_len as u32).to_be_bytes());
    out.push(0x0C);
    out.resize(target - 1, 0xFF);
    out.push(0x80);
    Some(Bytes::from(out))
}

/// AudioSpecificConfig de AAC-LC.
pub fn aac_sequence_header(sample_rate: u32, channels: u8) -> Bytes {
    let freq_index: u8 = match sample_rate {
        96000 => 0,
        88200 => 1,
        64000 => 2,
        48000 => 3,
        44100 => 4,
        32000 => 5,
        24000 => 6,
        22050 => 7,
        16000 => 8,
        _ => 3,
    };
    let asc: u16 = (2u16 << 11) | ((freq_index as u16) << 7) | ((channels as u16 & 0xF) << 3);
    let b = asc.to_be_bytes();
    Bytes::from(vec![0xAF, 0x00, b[0], b[1]])
}

/// Cabecera Enhanced RTMP de audio multipista, una pista: «ExHeader» + Multitrack, el tipo de
/// paquete (0 = configuración, 1 = frames), el códec «mp4a» y la pista 1.
fn vod_prefix(packet_type: u8) -> [u8; 7] {
    [0x90 | 5, packet_type, b'm', b'p', b'4', b'a', 1]
}

/// La configuración AAC de la pista del VOD.
pub fn vod_audio_header(sample_rate: u32, channels: u8) -> Bytes {
    let asc = aac_sequence_header(sample_rate, channels);
    let mut out = vod_prefix(0).to_vec();
    out.extend_from_slice(&asc[2..]);
    Bytes::from(out)
}

/// Un frame AAC de la pista del VOD.
pub fn vod_audio_frame(raw: &[u8]) -> Bytes {
    let mut out = vod_prefix(1).to_vec();
    out.extend_from_slice(raw);
    Bytes::from(out)
}

/// Un paquete de la pista del VOD como audio normal (para grabarlo en lugar del completo).
pub fn vod_to_plain(p: &MediaPacket) -> Option<MediaPacket> {
    if p.kind != PacketKind::VodAudio || p.data.len() < 7 {
        return None;
    }
    let mut data = vec![0xAF, p.data[1]];
    data.extend_from_slice(&p.data[7..]);
    Some(MediaPacket { kind: PacketKind::Audio, data: Bytes::from(data), ..p.clone() })
}

pub fn aac_frame(raw: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(raw.len() + 2);
    out.extend_from_slice(&[0xAF, 0x01]);
    out.extend_from_slice(raw);
    Bytes::from(out)
}

pub struct StreamInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub sample_rate: u32,
    pub channels: u8,
    /// FourCC del vídeo en Enhanced RTMP (HEVC, AV1); `None` en H.264.
    pub video_fourcc: Option<[u8; 4]>,
}

/// Cuerpo de @setDataFrame/onMetaData.
pub fn metadata(info: &StreamInfo) -> Bytes {
    let fields = vec![
        ("width".to_owned(), Amf::Number(info.width as f64)),
        ("height".to_owned(), Amf::Number(info.height as f64)),
        ("framerate".to_owned(), Amf::Number(info.fps)),
        // H.264 es el 7; en Enhanced RTMP, el FourCC leído como número (como OBS).
        ("videocodecid".to_owned(), Amf::Number(info.video_fourcc.map_or(7.0, |f| u32::from_be_bytes(f) as f64))),
        ("videodatarate".to_owned(), Amf::Number(info.video_kbps as f64)),
        ("audiocodecid".to_owned(), Amf::Number(10.0)),
        ("audiodatarate".to_owned(), Amf::Number(info.audio_kbps as f64)),
        ("audiosamplerate".to_owned(), Amf::Number(info.sample_rate as f64)),
        ("audiosamplesize".to_owned(), Amf::Number(16.0)),
        ("audiochannels".to_owned(), Amf::Number(info.channels as f64)),
        ("stereo".to_owned(), Amf::Bool(info.channels == 2)),
        ("encoder".to_owned(), Amf::str(concat!("Streamingo ", env!("CARGO_PKG_VERSION")))),
    ];
    Bytes::from(crate::amf::encode_all(&[Amf::str("@setDataFrame"), Amf::str("onMetaData"), Amf::EcmaArray(fields)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parte_prefijos_de_3_y_4_bytes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9];
        let nals = split_annex_b(&data);
        assert_eq!(nals, vec![&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 9, 9][..]]);
    }

    #[test]
    fn frame_clave_con_cabecera() {
        let data = [0, 0, 0, 1, 0x09, 0xF0, 0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0, 0, 0, 1, 0x68, 0xEE, 0, 0, 1, 0x65, 0xAA];
        let f = avc_frame(&data, 0);
        assert!(f.keyframe);
        let h = f.header.unwrap();
        assert_eq!(&h[..5], &[0x17, 0, 0, 0, 0]);
        assert_eq!(h[6], 0x64);
        let frame = f.frame.unwrap();
        assert_eq!(&frame[..], &[0x17, 1, 0, 0, 0, 0, 0, 0, 2, 0x65, 0xAA]);
    }

    #[test]
    fn frame_p() {
        let f = avc_frame(&[0, 0, 1, 0x41, 7], 33);
        assert!(!f.keyframe && f.header.is_none());
        assert_eq!(&f.frame.unwrap()[..5], &[0x27, 1, 0, 0, 33]);
    }

    #[test]
    fn config_aac_48k_estereo() {
        assert_eq!(&aac_sequence_header(48000, 2)[..], &[0xAF, 0x00, 0x11, 0x90]);
        assert_eq!(&aac_sequence_header(44100, 2)[..], &[0xAF, 0x00, 0x12, 0x10]);
    }

    #[test]
    fn relleno_de_un_frame() {
        let f = avc_frame(&[0, 0, 0, 1, 0x41, 0xAA, 0xBB], 0).frame.unwrap();
        let p = pad_avc(&f, 100).unwrap();
        assert_eq!(p.len(), 100);
        assert_eq!(&p[..f.len()], &f[..]);
        // El NAL añadido: longitud, tipo 12, 0xFF… y el bit de cierre.
        let nal = &p[f.len()..];
        assert_eq!(u32::from_be_bytes(nal[..4].try_into().unwrap()) as usize, nal.len() - 4);
        assert_eq!(nal_type(&nal[4..]), 12);
        assert!(nal[5..nal.len() - 1].iter().all(|&b| b == 0xFF));
        assert_eq!(*nal.last().unwrap(), 0x80);
        // Ya grande, o una cabecera de secuencia: se deja como está.
        assert!(pad_avc(&f, f.len() + 3).is_none());
        assert!(pad_avc(&avc_sequence_header(&[0x67, 1, 2, 3], &[0x68, 4]), 1000).is_none());
    }

    #[test]
    fn pista_del_vod_como_obs() {
        let h = vod_audio_header(48000, 2);
        // ExHeader (9) + Multitrack (5), una pista + configuración, «mp4a», pista 1, ASC.
        assert_eq!(&h[..], &[0x95, 0x00, b'm', b'p', b'4', b'a', 1, 0x11, 0x90]);
        let f = vod_audio_frame(&[1, 2, 3]);
        assert_eq!(&f[..], &[0x95, 0x01, b'm', b'p', b'4', b'a', 1, 1, 2, 3]);
        // Y de vuelta a audio normal: igual que la pista principal.
        let p = MediaPacket { kind: PacketKind::VodAudio, timestamp_ms: 7, keyframe: false, is_header: false, data: f };
        let plain = vod_to_plain(&p).unwrap();
        assert_eq!((plain.kind, plain.timestamp_ms), (PacketKind::Audio, 7));
        assert_eq!(plain.data, aac_frame(&[1, 2, 3]));
        let ph = vod_to_plain(&MediaPacket { kind: PacketKind::VodAudio, timestamp_ms: 0, keyframe: false, is_header: true, data: h }).unwrap();
        assert_eq!(ph.data, aac_sequence_header(48000, 2));
        assert_eq!(PacketKind::VodAudio.rtmp_type(), 8);
    }
}
