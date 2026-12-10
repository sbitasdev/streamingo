//! AMF0: el formato de los comandos RTMP (connect, publish, onStatus…) y de los metadatos.

use anyhow::{Result, bail};

#[derive(Clone, Debug, PartialEq)]
pub enum Amf {
    Number(f64),
    Bool(bool),
    String(String),
    Object(Vec<(String, Amf)>),
    Null,
    Undefined,
    /// Array asociativo; se escribe como ECMA array (lo esperan los metadatos onMetaData).
    EcmaArray(Vec<(String, Amf)>),
    StrictArray(Vec<Amf>),
}

impl Amf {
    pub fn str(s: &str) -> Self {
        Amf::String(s.to_owned())
    }

    pub fn obj(fields: &[(&str, Amf)]) -> Self {
        Amf::Object(fields.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Amf::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Amf::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// Busca un campo en un objeto o ECMA array.
    pub fn get(&self, key: &str) -> Option<&Amf> {
        match self {
            Amf::Object(f) | Amf::EcmaArray(f) => f.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Amf::Number(n) => {
                out.push(0x00);
                out.extend_from_slice(&n.to_be_bytes());
            }
            Amf::Bool(b) => out.extend_from_slice(&[0x01, *b as u8]),
            Amf::String(s) => {
                if s.len() > u16::MAX as usize {
                    out.push(0x0C);
                    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
                    out.extend_from_slice(s.as_bytes());
                } else {
                    out.push(0x02);
                    put_short_string(out, s);
                }
            }
            Amf::Object(fields) => {
                out.push(0x03);
                put_fields(out, fields);
            }
            Amf::Null => out.push(0x05),
            Amf::Undefined => out.push(0x06),
            Amf::EcmaArray(fields) => {
                out.push(0x08);
                out.extend_from_slice(&(fields.len() as u32).to_be_bytes());
                put_fields(out, fields);
            }
            Amf::StrictArray(items) => {
                out.push(0x0A);
                out.extend_from_slice(&(items.len() as u32).to_be_bytes());
                for item in items {
                    item.encode(out);
                }
            }
        }
    }
}

fn put_short_string(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn put_fields(out: &mut Vec<u8>, fields: &[(String, Amf)]) {
    for (k, v) in fields {
        put_short_string(out, k);
        v.encode(out);
    }
    out.extend_from_slice(&[0x00, 0x00, 0x09]);
}

pub fn encode_all(values: &[Amf]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        v.encode(&mut out);
    }
    out
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.pos + n > self.buf.len() {
            bail!("AMF0 truncado");
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn short_string(&mut self) -> Result<String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }

    fn fields(&mut self, depth: u32) -> Result<Vec<(String, Amf)>> {
        let mut fields = Vec::new();
        loop {
            let key = self.short_string()?;
            if key.is_empty() && self.buf.get(self.pos) == Some(&0x09) {
                self.pos += 1;
                return Ok(fields);
            }
            fields.push((key, self.value(depth + 1)?));
        }
    }

    fn value(&mut self, depth: u32) -> Result<Amf> {
        if depth > 32 {
            bail!("AMF0 demasiado anidado");
        }
        Ok(match self.u8()? {
            0x00 => {
                let b = self.take(8)?;
                Amf::Number(f64::from_be_bytes(b.try_into().unwrap()))
            }
            0x01 => Amf::Bool(self.u8()? != 0),
            0x02 => Amf::String(self.short_string()?),
            0x03 => Amf::Object(self.fields(depth)?),
            0x05 => Amf::Null,
            0x06 => Amf::Undefined,
            0x08 => {
                self.u32()?; // recuento orientativo; manda el marcador de fin
                Amf::EcmaArray(self.fields(depth)?)
            }
            0x0A => {
                let n = self.u32()? as usize;
                let mut items = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    items.push(self.value(depth + 1)?);
                }
                Amf::StrictArray(items)
            }
            0x0C => {
                let n = self.u32()? as usize;
                Amf::String(String::from_utf8_lossy(self.take(n)?).into_owned())
            }
            t => bail!("tipo AMF0 no soportado: {t:#x}"),
        })
    }
}

/// Decodifica todos los valores de un mensaje de comando.
pub fn decode_all(buf: &[u8]) -> Result<Vec<Amf>> {
    let mut r = Reader { buf, pos: 0 };
    let mut out = Vec::new();
    while r.pos < buf.len() {
        out.push(r.value(0)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_y_vuelta() {
        let values = vec![
            Amf::str("connect"),
            Amf::Number(1.0),
            Amf::obj(&[("app", Amf::str("app")), ("fpad", Amf::Bool(false)), ("n", Amf::Null)]),
            Amf::EcmaArray(vec![("width".into(), Amf::Number(1920.0))]),
            Amf::StrictArray(vec![Amf::Number(1.0), Amf::Undefined]),
        ];
        let bytes = encode_all(&values);
        assert_eq!(decode_all(&bytes).unwrap(), values);
    }

    #[test]
    fn numero_conocido() {
        let mut out = Vec::new();
        Amf::Number(1.0).encode(&mut out);
        assert_eq!(out, [0x00, 0x3F, 0xF0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn truncado_da_error() {
        assert!(decode_all(&[0x02, 0x00, 0x05, b'a']).is_err());
    }
}
