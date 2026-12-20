use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use std::collections::BTreeMap;
use std::io::Read;

/// Lightweight Minecraft Named Binary Tag (NBT) representation for `level.dat` and `servers.dat`.
#[derive(Debug, Clone, PartialEq)]
pub enum NbtTag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(u8, Vec<NbtTag>),
    Compound(BTreeMap<String, NbtTag>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl NbtTag {
    pub fn tag_id(&self) -> u8 {
        match self {
            NbtTag::Byte(_) => 1,
            NbtTag::Short(_) => 2,
            NbtTag::Int(_) => 3,
            NbtTag::Long(_) => 4,
            NbtTag::Float(_) => 5,
            NbtTag::Double(_) => 6,
            NbtTag::ByteArray(_) => 7,
            NbtTag::String(_) => 8,
            NbtTag::List(_, _) => 9,
            NbtTag::Compound(_) => 10,
            NbtTag::IntArray(_) => 11,
            NbtTag::LongArray(_) => 12,
        }
    }

    pub fn as_compound(&self) -> Option<&BTreeMap<String, NbtTag>> {
        match self {
            NbtTag::Compound(m) => Some(m),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            NbtTag::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            NbtTag::Int(v) => Some(*v),
            NbtTag::Byte(v) => Some(*v as i32),
            NbtTag::Short(v) => Some(*v as i32),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            NbtTag::Long(v) => Some(*v),
            NbtTag::Int(v) => Some(*v as i64),
            _ => None,
        }
    }

    pub fn as_byte(&self) -> Option<i8> {
        match self {
            NbtTag::Byte(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[NbtTag]> {
        match self {
            NbtTag::List(_, items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos + n > self.data.len() {
            bail!("Unexpected EOF in NBT stream");
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_i8(&mut self) -> Result<i8> {
        Ok(self.read_u8()? as i8)
    }

    fn read_i16(&mut self) -> Result<i16> {
        let b = self.read_bytes(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    fn read_u16(&mut self) -> Result<u16> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn read_i32(&mut self) -> Result<i32> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i64(&mut self) -> Result<i64> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f64(&mut self) -> Result<f64> {
        let b = self.read_bytes(8)?;
        Ok(f64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_string(&mut self) -> Result<String> {
        let len = self.read_u16()? as usize;
        let bytes = self.read_bytes(len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_payload(&mut self, tag_id: u8, depth: usize) -> Result<NbtTag> {
        if depth > 64 {
            bail!("NBT nesting depth exceeded");
        }
        Ok(match tag_id {
            1 => NbtTag::Byte(self.read_i8()?),
            2 => NbtTag::Short(self.read_i16()?),
            3 => NbtTag::Int(self.read_i32()?),
            4 => NbtTag::Long(self.read_i64()?),
            5 => NbtTag::Float(self.read_f32()?),
            6 => NbtTag::Double(self.read_f64()?),
            7 => {
                let len = self.read_i32()?.max(0) as usize;
                let raw = self.read_bytes(len)?;
                NbtTag::ByteArray(raw.iter().map(|&b| b as i8).collect())
            }
            8 => NbtTag::String(self.read_string()?),
            9 => {
                let elem_type = self.read_u8()?;
                let len = self.read_i32()?.max(0) as usize;
                let mut items = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    items.push(self.read_payload(elem_type, depth + 1)?);
                }
                NbtTag::List(elem_type, items)
            }
            10 => {
                let mut map = BTreeMap::new();
                loop {
                    let child_id = self.read_u8()?;
                    if child_id == 0 {
                        break;
                    }
                    let key = self.read_string()?;
                    let val = self.read_payload(child_id, depth + 1)?;
                    map.insert(key, val);
                }
                NbtTag::Compound(map)
            }
            11 => {
                let len = self.read_i32()?.max(0) as usize;
                let mut vals = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    vals.push(self.read_i32()?);
                }
                NbtTag::IntArray(vals)
            }
            12 => {
                let len = self.read_i32()?.max(0) as usize;
                let mut vals = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    vals.push(self.read_i64()?);
                }
                NbtTag::LongArray(vals)
            }
            other => bail!("Unknown NBT tag id: {}", other),
        })
    }
}

/// Parse uncompressed or gzipped NBT bytes into `(root_name, root_tag)`.
pub fn parse_nbt(bytes: &[u8]) -> Result<(String, NbtTag)> {
    let decompressed: Vec<u8>;
    let slice = if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut dec = GzDecoder::new(bytes);
        let mut buf = Vec::new();
        dec.read_to_end(&mut buf)
            .context("Failed to gunzip NBT data")?;
        decompressed = buf;
        &decompressed
    } else {
        bytes
    };

    let mut cur = Cursor::new(slice);
    let root_id = cur.read_u8()?;
    if root_id == 0 {
        return Ok((String::new(), NbtTag::Compound(BTreeMap::new())));
    }
    let root_name = cur.read_string()?;
    let root_val = cur.read_payload(root_id, 0)?;
    Ok((root_name, root_val))
}

fn write_string(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes[..len as usize]);
}

fn write_payload(out: &mut Vec<u8>, tag: &NbtTag) {
    match tag {
        NbtTag::Byte(v) => out.push(*v as u8),
        NbtTag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtTag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtTag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtTag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtTag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        NbtTag::ByteArray(arr) => {
            out.extend_from_slice(&(arr.len() as i32).to_be_bytes());
            for &b in arr {
                out.push(b as u8);
            }
        }
        NbtTag::String(s) => write_string(out, s),
        NbtTag::List(elem_type, items) => {
            let ty = if items.is_empty() {
                *elem_type
            } else {
                items[0].tag_id()
            };
            out.push(ty);
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                write_payload(out, item);
            }
        }
        NbtTag::Compound(map) => {
            for (k, v) in map {
                out.push(v.tag_id());
                write_string(out, k);
                write_payload(out, v);
            }
            out.push(0); // TAG_End
        }
        NbtTag::IntArray(arr) => {
            out.extend_from_slice(&(arr.len() as i32).to_be_bytes());
            for &v in arr {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        NbtTag::LongArray(arr) => {
            out.extend_from_slice(&(arr.len() as i32).to_be_bytes());
            for &v in arr {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
    }
}

/// Serialize `(root_name, root_tag)` into uncompressed Minecraft NBT bytes.
pub fn write_nbt(root_name: &str, root: &NbtTag) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(root.tag_id());
    write_string(&mut out, root_name);
    write_payload(&mut out, root);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn round_trips_uncompressed_and_gzipped_nbt() {
        let mut srv = BTreeMap::new();
        srv.insert("name".to_string(), NbtTag::String("Hypixel".to_string()));
        srv.insert(
            "ip".to_string(),
            NbtTag::String("mc.hypixel.net".to_string()),
        );
        srv.insert("acceptTextures".to_string(), NbtTag::Byte(1));

        let mut root = BTreeMap::new();
        root.insert(
            "servers".to_string(),
            NbtTag::List(10, vec![NbtTag::Compound(srv)]),
        );
        let root_tag = NbtTag::Compound(root);

        let raw = write_nbt("", &root_tag);
        let (name, parsed) = parse_nbt(&raw).unwrap();
        assert_eq!(name, "");
        assert_eq!(parsed, root_tag);

        // Also test gzipped NBT (like level.dat)
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&raw).unwrap();
        let compressed = gz.finish().unwrap();
        let (_, parsed_gz) = parse_nbt(&compressed).unwrap();
        assert_eq!(parsed_gz, root_tag);
    }
}
