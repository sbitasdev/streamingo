//! HEVC y AV1 en Enhanced RTMP y en MP4.
//!
//! Enhanced RTMP (la extensión de Veovera que usan OBS y YouTube) marca la etiqueta de vídeo
//! con el bit alto del primer byte y lleva detrás el FourCC del códec:
//!
//! - cabecera: `0x80 | 1 << 4 | 0` (SequenceStart) + FourCC + registro de configuración
//!   (`hvcC` para HEVC, `av1C` para AV1);
//! - frames: `0x80 | tipo << 4 | paquete` + FourCC + datos. HEVC va como CodedFramesX (3,
//!   sin tiempo de composición: no hay B-frames) y AV1 como CodedFrames (1, que en AV1 no
//!   lleva tiempo de composición).
//!
//! Así los datos empiezan siempre en el byte 5, como en H.264 (`0x17 01 cts cts cts`), y la
//! grabación los saca del mismo sitio. HEVC va como en H.264, cada NAL precedida de su
//! longitud; AV1, como OBU con su tamaño y sin los delimitadores temporales.

use crate::config::VideoCodec;
use crate::flv::{self, split_annex_b};
use bytes::Bytes;

/// Lo que sale de un frame del codificador, listo para el reparto.
pub struct VideoOut {
    /// Cabecera de secuencia, si el frame traía con qué hacerla.
    pub header: Option<Bytes>,
    pub frame: Option<Bytes>,
    pub keyframe: bool,
}

/// Convierte un frame del codificador. `keyframe`: lo que dice el codificador (en H.264 y
/// HEVC se mira además el tipo de NAL). `sequence_header`: lo que el codificador da aparte
/// (SPS/PPS, VPS/SPS/PPS o la cabecera de secuencia de AV1), por si el frame no lo trae.
pub fn video_out(codec: VideoCodec, data: &[u8], keyframe: bool, sequence_header: Option<&[u8]>) -> VideoOut {
    match codec {
        VideoCodec::H264 => {
            let avc = flv::avc_frame(data, 0);
            let header = avc.header.or_else(|| flv::avc_frame(sequence_header?, 0).header);
            VideoOut { header, frame: avc.frame, keyframe: avc.keyframe }
        }
        VideoCodec::Hevc => {
            let (header, frame, key) = hevc_frame(data);
            let header = header.or_else(|| hevc_frame(sequence_header?).0);
            VideoOut { header, frame, keyframe: key || keyframe }
        }
        VideoCodec::Av1 => {
            let (seq, payload) = av1_frame(data);
            let seq = seq.or_else(|| av1_frame(sequence_header?).0);
            let header = seq.and_then(|s| av1c(&s)).map(|c| tag(*b"av01", true, 0, &c));
            let frame = (!payload.is_empty()).then(|| tag(*b"av01", keyframe, 1, &payload));
            VideoOut { header, frame, keyframe }
        }
    }
}

/// Etiqueta de vídeo de Enhanced RTMP.
fn tag(fourcc: [u8; 4], keyframe: bool, packet_type: u8, body: &[u8]) -> Bytes {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.push(0x80 | (if keyframe { 1 } else { 2 }) << 4 | packet_type);
    out.extend_from_slice(&fourcc);
    out.extend_from_slice(body);
    Bytes::from(out)
}

/// FourCC de una etiqueta de vídeo de Enhanced RTMP (`None` si es una de H.264 de siempre).
pub fn fourcc_of(data: &[u8]) -> Option<[u8; 4]> {
    (data.len() >= 5 && data[0] & 0x80 != 0).then(|| [data[1], data[2], data[3], data[4]])
}

// ------------------------------------------------------------------------------- bits

/// Lector de bits (MSB primero), para las cabeceras de HEVC y AV1.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.pos / 8)?;
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(b as u32)
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u64;
        for _ in 0..n {
            v = (v << 1) | self.bit()? as u64;
        }
        Some(v as u32)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.pos += n;
        (self.pos <= self.data.len() * 8).then_some(())
    }

    /// Exp-Golomb sin signo (HEVC).
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + self.bits(zeros)? as u64) as u32)
    }

    /// uvlc (AV1).
    fn uvlc(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros >= 32 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + self.bits(zeros)? as u64) as u32)
    }
}

/// Quita los bytes de prevención de emulación (00 00 03 → 00 00).
fn rbsp(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

// ------------------------------------------------------------------------------- HEVC

fn hevc_type(nal: &[u8]) -> u8 {
    nal.first().map_or(0xFF, |b| (b >> 1) & 0x3F)
}

/// Un frame HEVC en Annex-B → (cabecera si trae VPS/SPS/PPS, frame, si es keyframe).
fn hevc_frame(annex_b: &[u8]) -> (Option<Bytes>, Option<Bytes>, bool) {
    let (mut vps, mut sps, mut pps) = (None, None, None);
    let mut keyframe = false;
    let mut body = Vec::with_capacity(annex_b.len() + 16);
    let mut has_picture = false;
    for nal in split_annex_b(annex_b) {
        match hevc_type(nal) {
            32 => vps = Some(nal),
            33 => sps = Some(nal),
            34 => pps = Some(nal),
            35 => {} // delimitador de unidad de acceso
            t => {
                // IRAP (IDR, CRA, BLA): se puede empezar a descodificar aquí.
                keyframe |= (16..=23).contains(&t);
                has_picture |= t < 32;
                body.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                body.extend_from_slice(nal);
            }
        }
    }
    let header = match (vps, sps, pps) {
        (Some(v), Some(s), Some(p)) => hvcc(v, s, p).map(|c| tag(*b"hvc1", true, 0, &c)),
        _ => None,
    };
    (header, has_picture.then(|| tag(*b"hvc1", keyframe, 3, &body)), keyframe)
}

/// HEVCDecoderConfigurationRecord (ISO/IEC 14496-15 §8.3.3) a partir de VPS, SPS y PPS.
pub fn hvcc(vps: &[u8], sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    let raw = rbsp(sps);
    let mut r = Bits::new(raw.get(2..)?);
    r.skip(4)?; // sps_video_parameter_set_id
    let max_sub_layers_minus1 = r.bits(3)?;
    let temporal_id_nesting = r.bit()?;
    // profile_tier_level general: 12 bytes alineados (el primer byte del RBSP eran 8 bits).
    let ptl: Vec<u8> = raw.get(3..15)?.to_vec();
    r.skip(96)?;
    let mut sub_profile = [false; 8];
    let mut sub_level = [false; 8];
    for i in 0..max_sub_layers_minus1 as usize {
        sub_profile[i] = r.bit()? == 1;
        sub_level[i] = r.bit()? == 1;
    }
    if max_sub_layers_minus1 > 0 {
        r.skip(2 * (8 - max_sub_layers_minus1 as usize))?;
    }
    for i in 0..max_sub_layers_minus1 as usize {
        if sub_profile[i] {
            r.skip(88)?;
        }
        if sub_level[i] {
            r.skip(8)?;
        }
    }
    r.ue()?; // sps_seq_parameter_set_id
    let chroma_format_idc = r.ue()?;
    if chroma_format_idc == 3 {
        r.skip(1)?;
    }
    r.ue()?; // pic_width_in_luma_samples
    r.ue()?; // pic_height_in_luma_samples
    if r.bit()? == 1 {
        for _ in 0..4 {
            r.ue()?;
        }
    }
    let depth_luma = r.ue()?;
    let depth_chroma = r.ue()?;

    let mut out = vec![1u8];
    out.extend_from_slice(&ptl); // profile_space..profile_idc, compatibilidad, restricciones, nivel
    out.extend_from_slice(&0xF000u16.to_be_bytes()); // min_spatial_segmentation_idc = 0
    out.push(0xFC); // parallelismType = 0
    out.push(0xFC | (chroma_format_idc as u8 & 3));
    out.push(0xF8 | (depth_luma as u8 & 7));
    out.push(0xF8 | (depth_chroma as u8 & 7));
    out.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate
    out.push(((max_sub_layers_minus1 as u8 + 1) << 3) | ((temporal_id_nesting as u8) << 2) | 3);
    out.push(3);
    for (kind, nal) in [(32u8, vps), (33, sps), (34, pps)] {
        out.push(0x80 | kind); // array_completeness: no hay más en los frames
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        out.extend_from_slice(nal);
    }
    Some(out)
}

// ------------------------------------------------------------------------------- AV1

const OBU_SEQUENCE_HEADER: u8 = 1;
const OBU_TEMPORAL_DELIMITER: u8 = 2;
const OBU_PADDING: u8 = 15;

fn leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for i in 0..8 {
        let b = *data.get(i)?;
        v |= ((b & 0x7F) as u64) << (7 * i);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

fn put_leb128(out: &mut Vec<u8>, mut v: usize) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// Parte un flujo de OBU: (tipo, cabecera sin el bit de tamaño, carga).
fn obus(data: &[u8]) -> Vec<(u8, Vec<u8>, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let h = data[i];
        let kind = (h >> 3) & 0x0F;
        let ext = h & 0x04 != 0;
        let has_size = h & 0x02 != 0;
        let head_len = 1 + ext as usize;
        let Some(head) = data.get(i..i + head_len) else { break };
        let mut head = head.to_vec();
        head[0] &= !0x02;
        let (size, size_len) = if has_size {
            match leb128(&data[i + head_len..]) {
                Some(v) => v,
                None => break,
            }
        } else {
            ((data.len() - i - head_len) as u64, 0)
        };
        let start = i + head_len + size_len;
        let Some(payload) = data.get(start..start + size as usize) else { break };
        out.push((kind, head, payload));
        i = start + size as usize;
    }
    out
}

/// Vuelve a escribir un OBU con su tamaño (formato de «bajo coste», el de MP4 y RTMP).
fn write_obu(out: &mut Vec<u8>, head: &[u8], payload: &[u8]) {
    out.push(head[0] | 0x02);
    out.extend_from_slice(&head[1..]);
    put_leb128(out, payload.len());
    out.extend_from_slice(payload);
}

/// Un frame AV1 → (cabecera de secuencia si la trae, ya como OBU con tamaño; los datos sin
/// delimitadores temporales ni relleno).
fn av1_frame(data: &[u8]) -> (Option<Vec<u8>>, Vec<u8>) {
    let mut seq = None;
    let mut body = Vec::with_capacity(data.len() + 8);
    for (kind, head, payload) in obus(data) {
        if kind == OBU_TEMPORAL_DELIMITER || kind == OBU_PADDING {
            continue;
        }
        if kind == OBU_SEQUENCE_HEADER && seq.is_none() {
            let mut s = Vec::new();
            write_obu(&mut s, &head, payload);
            seq = Some(s);
        }
        write_obu(&mut body, &head, payload);
    }
    (seq, body)
}

/// AV1CodecConfigurationRecord (av1-isobmff §2.3) con la cabecera de secuencia dentro.
pub fn av1c(seq_obu: &[u8]) -> Option<Vec<u8>> {
    let (_, head, payload) = obus(seq_obu).into_iter().find(|(k, _, _)| *k == OBU_SEQUENCE_HEADER)?;
    let s = av1_sequence(payload)?;
    let _ = head;
    let mut out = vec![0x81]; // marker + version 1
    out.push((s.profile << 5) | (s.level & 0x1F));
    out.push((s.tier << 7) | (s.high_bitdepth << 6) | (s.twelve_bit << 5) | (s.mono << 4) | (s.ss_x << 3) | (s.ss_y << 2) | (s.chroma_position & 3));
    out.push(0); // sin initial_presentation_delay
    out.extend_from_slice(seq_obu);
    Some(out)
}

#[derive(Debug, Default, PartialEq)]
struct Av1Sequence {
    profile: u8,
    level: u8,
    tier: u8,
    high_bitdepth: u8,
    twelve_bit: u8,
    mono: u8,
    ss_x: u8,
    ss_y: u8,
    chroma_position: u8,
}

/// Lo que pide `av1C` de la cabecera de secuencia (AV1 §5.5).
fn av1_sequence(payload: &[u8]) -> Option<Av1Sequence> {
    let mut r = Bits::new(payload);
    let mut s = Av1Sequence { profile: r.bits(3)? as u8, ..Default::default() };
    r.skip(1)?; // still_picture
    let reduced = r.bit()? == 1;
    if reduced {
        s.level = r.bits(5)? as u8;
    } else {
        let timing = r.bit()? == 1;
        let mut decoder_model = false;
        let mut buffer_delay_len = 0;
        if timing {
            r.skip(64)?;
            if r.bit()? == 1 {
                r.uvlc()?;
            }
            decoder_model = r.bit()? == 1;
            if decoder_model {
                buffer_delay_len = r.bits(5)? + 1;
                r.skip(32 + 5 + 5)?;
            }
        }
        let initial_display_delay = r.bit()? == 1;
        let points = r.bits(5)? + 1;
        for i in 0..points {
            r.skip(12)?; // operating_point_idc
            let level = r.bits(5)? as u8;
            let tier = if level > 7 { r.bit()? as u8 } else { 0 };
            if i == 0 {
                (s.level, s.tier) = (level, tier);
            }
            if decoder_model && r.bit()? == 1 {
                r.skip(2 * buffer_delay_len as usize + 1)?;
            }
            if initial_display_delay && r.bit()? == 1 {
                r.skip(4)?;
            }
        }
    }
    let wbits = r.bits(4)? + 1;
    let hbits = r.bits(4)? + 1;
    r.skip((wbits + hbits) as usize)?;
    if !reduced && r.bit()? == 1 {
        r.skip(7)?; // frame_id_numbers
    }
    r.skip(3)?; // 128x128, filter_intra, intra_edge
    if !reduced {
        r.skip(4)?; // interintra, masked, warped, dual_filter
        let order_hint = r.bit()? == 1;
        if order_hint {
            r.skip(2)?; // jnt_comp, ref_frame_mvs
        }
        let force_screen = if r.bit()? == 1 { 2 } else { r.bit()? };
        if force_screen > 0 && r.bit()? == 0 {
            r.skip(1)?; // seq_force_integer_mv
        }
        if order_hint {
            r.skip(3)?;
        }
    }
    r.skip(3)?; // superres, cdef, restoration
    // color_config
    s.high_bitdepth = r.bit()? as u8;
    if s.profile == 2 && s.high_bitdepth == 1 {
        s.twelve_bit = r.bit()? as u8;
    }
    s.mono = if s.profile == 1 { 0 } else { r.bit()? as u8 };
    let (mut primaries, mut transfer, mut matrix) = (2, 2, 2);
    if r.bit()? == 1 {
        primaries = r.bits(8)?;
        transfer = r.bits(8)?;
        matrix = r.bits(8)?;
    }
    if s.mono == 1 {
        r.skip(1)?;
        (s.ss_x, s.ss_y) = (1, 1);
        return Some(s);
    }
    if primaries == 1 && transfer == 13 && matrix == 0 {
        // sRGB: 4:4:4 sin submuestreo.
        return Some(s);
    }
    r.skip(1)?; // color_range
    match s.profile {
        0 => (s.ss_x, s.ss_y) = (1, 1),
        1 => {}
        _ => {
            if s.twelve_bit == 1 {
                s.ss_x = r.bit()? as u8;
                s.ss_y = if s.ss_x == 1 { r.bit()? as u8 } else { 0 };
            } else {
                (s.ss_x, s.ss_y) = (1, 0);
            }
        }
    }
    if s.ss_x == 1 && s.ss_y == 1 {
        s.chroma_position = r.bits(2)? as u8;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Escritor de bits para fabricar cabeceras en los tests.
    struct W {
        out: Vec<u8>,
        n: usize,
    }

    impl W {
        fn new() -> Self {
            Self { out: Vec::new(), n: 0 }
        }
        fn put(&mut self, v: u64, bits: u32) {
            for i in (0..bits).rev() {
                if self.n.is_multiple_of(8) {
                    self.out.push(0);
                }
                let b = ((v >> i) & 1) as u8;
                *self.out.last_mut().unwrap() |= b << (7 - self.n % 8);
                self.n += 1;
            }
        }
        fn ue(&mut self, v: u32) {
            let x = v as u64 + 1;
            let len = 64 - x.leading_zeros();
            self.put(0, len - 1);
            self.put(x, len);
        }
    }

    /// Un SPS de HEVC Main 1920×1080, nivel 4.1, 8 bits, una subcapa.
    fn sps() -> Vec<u8> {
        let mut w = W::new();
        w.put(0x4201, 16); // cabecera NAL: tipo 33
        w.put(0, 4); // vps id
        w.put(0, 3); // max_sub_layers_minus1
        w.put(1, 1); // temporal_id_nesting
        w.put(0b0000_0001, 8); // espacio 0, tier 0, perfil 1 (Main)
        w.put(0x6000_0000, 32); // compatibilidad
        w.put(0x9000_0000_0000, 48); // restricciones (progresivo, solo frames)
        w.put(123, 8); // nivel 4.1
        w.ue(0); // sps id
        w.ue(1); // 4:2:0
        w.ue(1920);
        w.ue(1088);
        w.put(1, 1); // ventana de recorte
        for v in [0, 0, 0, 4] {
            w.ue(v);
        }
        w.ue(0); // 8 bits luma
        w.ue(0); // 8 bits croma
        w.put(1, 1); // resto, da igual
        w.out
    }

    #[test]
    fn hvcc_desde_vps_sps_pps() {
        let (vps, sps, pps) = (vec![0x40, 0x01, 0x0C], sps(), vec![0x44, 0x01, 0xC1]);
        let c = hvcc(&vps, &sps, &pps).unwrap();
        assert_eq!(c[0], 1);
        assert_eq!(c[1], 0x01, "perfil Main");
        assert_eq!(&c[2..6], &[0x60, 0, 0, 0]);
        assert_eq!(c[12], 123, "nivel");
        assert_eq!(c[16], 0xFC | 1, "4:2:0");
        assert_eq!((c[17], c[18]), (0xF8, 0xF8), "8 bits");
        assert_eq!(c[21], (1 << 3) | (1 << 2) | 3, "una capa, anidada, longitudes de 4 bytes");
        assert_eq!(c[22], 3);
        assert_eq!(&c[23..28], &[0x80 | 32, 0, 1, 0, 3]);
        assert_eq!(&c[c.len() - 3..], &pps[..]);
    }

    #[test]
    fn frame_hevc_con_cabecera_y_keyframe() {
        let mut annex = Vec::new();
        for nal in [vec![0x46, 0x01, 0x50], vec![0x40, 0x01, 0x0C], sps(), vec![0x44, 0x01, 0xC1], vec![0x26, 0x01, 0xAF, 0x00, 0x00, 0x03, 0x01]] {
            annex.extend_from_slice(&[0, 0, 0, 1]);
            annex.extend_from_slice(&nal);
        }
        let out = video_out(VideoCodec::Hevc, &annex, false, None);
        assert!(out.keyframe, "un IDR (tipo 19) es keyframe aunque el codificador no lo diga");
        let h = out.header.unwrap();
        assert_eq!(&h[..5], &[0x90, b'h', b'v', b'c', b'1']);
        let f = out.frame.unwrap();
        assert_eq!(&f[..5], &[0x93, b'h', b'v', b'c', b'1']);
        // Solo la imagen (sin el delimitador ni los conjuntos de parámetros), con su longitud.
        assert_eq!(&f[5..], &[0, 0, 0, 7, 0x26, 0x01, 0xAF, 0x00, 0x00, 0x03, 0x01]);
        // Un frame normal: sin cabecera.
        let p = video_out(VideoCodec::Hevc, &[0, 0, 1, 0x02, 0x01, 0xD0], false, None);
        assert!(p.header.is_none() && !p.keyframe);
        assert_eq!(p.frame.unwrap()[0], 0xA3);
        assert_eq!(fourcc_of(&h), Some(*b"hvc1"));
        assert_eq!(fourcc_of(&[0x17, 1, 0, 0, 0]), None);
    }

    /// Cabecera de secuencia AV1: perfil 0, nivel 4.0 (8), 1920×1080, 8 bits, 4:2:0.
    fn seq_header() -> Vec<u8> {
        let mut w = W::new();
        w.put(0, 3); // perfil
        w.put(0, 1); // still
        w.put(0, 1); // reduced
        w.put(0, 1); // timing_info
        w.put(0, 1); // initial_display_delay
        w.put(0, 5); // un punto de operación
        w.put(0, 12);
        w.put(8, 5); // nivel 4.0
        w.put(0, 1); // tier (se lee porque el nivel es mayor que 7)
        w.put(10, 4); // 11 bits de ancho
        w.put(10, 4);
        w.put(1919, 11);
        w.put(1079, 11);
        w.put(0, 1); // frame_id_numbers
        w.put(0b111, 3);
        w.put(0b0000, 4);
        w.put(1, 1); // order_hint
        w.put(0b00, 2);
        w.put(1, 1); // seq_choose_screen_content_tools → 2
        w.put(1, 1); // seq_choose_integer_mv
        w.put(6, 3); // order_hint_bits
        w.put(0b011, 3); // superres, cdef, restoration
        w.put(0, 1); // high_bitdepth
        w.put(0, 1); // mono
        w.put(0, 1); // sin descripción de color
        w.put(0, 1); // color_range
        w.put(0, 2); // chroma_sample_position
        w.put(0, 1); // separate_uv_delta_q
        w.put(0, 1); // film_grain
        w.put(1, 1); // trailing
        w.out
    }

    #[test]
    fn av1c_desde_la_cabecera_de_secuencia() {
        let s = av1_sequence(&seq_header()).unwrap();
        assert_eq!(s, Av1Sequence { level: 8, ss_x: 1, ss_y: 1, ..Default::default() });
        let mut obu = Vec::new();
        write_obu(&mut obu, &[OBU_SEQUENCE_HEADER << 3], &seq_header());
        let c = av1c(&obu).unwrap();
        assert_eq!(&c[..4], &[0x81, 8, 0b0000_1100, 0]);
        assert_eq!(&c[4..], &obu[..]);
    }

    #[test]
    fn frame_av1_sin_delimitadores_y_con_tamanos() {
        let seq = seq_header();
        // Delimitador temporal, cabecera de secuencia y un frame sin campo de tamaño (el último).
        let mut data = vec![(OBU_TEMPORAL_DELIMITER << 3) | 2, 0];
        write_obu(&mut data, &[OBU_SEQUENCE_HEADER << 3], &seq);
        data.extend_from_slice(&[6 << 3, 0xAA, 0xBB]);
        let out = video_out(VideoCodec::Av1, &data, true, None);
        let h = out.header.unwrap();
        assert_eq!(&h[..5], &[0x90, b'a', b'v', b'0', b'1']);
        let f = out.frame.unwrap();
        assert_eq!(&f[..5], &[0x91, b'a', b'v', b'0', b'1']);
        let body = &f[5..];
        let parts = obus(body);
        assert_eq!(parts.iter().map(|p| p.0).collect::<Vec<_>>(), [OBU_SEQUENCE_HEADER, 6]);
        assert_eq!(parts[1].2, &[0xAA, 0xBB]);
        assert!(body.ends_with(&[(6 << 3) | 2, 2, 0xAA, 0xBB]), "el frame lleva ya su tamaño");
        // Sin cabecera en el frame: se usa la que da el codificador aparte.
        let mut lone = Vec::new();
        write_obu(&mut lone, &[OBU_SEQUENCE_HEADER << 3], &seq);
        let p = video_out(VideoCodec::Av1, &[6 << 3 | 2, 1, 0xCC], false, Some(&lone));
        assert!(p.header.is_some());
        assert_eq!(p.frame.unwrap()[0], 0xA1);
    }

    #[test]
    fn quita_la_prevencion_de_emulacion() {
        assert_eq!(rbsp(&[0, 0, 3, 1, 0, 0, 3, 0, 0, 3]), [0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(leb128(&[0x80, 0x01]), Some((128, 2)));
        let mut v = Vec::new();
        put_leb128(&mut v, 300);
        assert_eq!(leb128(&v), Some((300, 2)));
    }
}
