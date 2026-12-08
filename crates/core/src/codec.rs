use crate::{Error, Result, check};

pub struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}
impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }
    pub fn remaining(&self) -> usize {
        self.data.len() - self.offset
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        check(n <= self.remaining(), "PACKET_TRUNCATED")?;
        let p = self.offset;
        self.offset += n;
        Ok(&self.data[p..self.offset])
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.bytes(2)?.try_into().unwrap()))
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    pub fn sized32(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        check(n >= 4, "PACKET_LENGTH")?;
        self.bytes(n - 4)
    }
    pub fn sized16(&mut self) -> Result<&'a [u8]> {
        let n = self.u16()? as usize;
        self.bytes(n)
    }
    pub fn end(&self) -> Result<()> {
        check(self.remaining() == 0, "PACKET_TRAILING_BYTES")
    }
}
pub fn sized32(data: impl AsRef<[u8]>) -> Vec<u8> {
    let b = data.as_ref();
    [(b.len() as u32 + 4).to_be_bytes().as_slice(), b].concat()
}
pub fn sized16(data: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    let b = data.as_ref();
    check(b.len() <= u16::MAX as usize, "PACKET_LENGTH")?;
    Ok([(b.len() as u16).to_be_bytes().as_slice(), b].concat())
}
fn varint_len(n: u64) -> usize {
    (64 - n.leading_zeros()).max(1).div_ceil(7) as usize
}
fn write_varint(b: &mut Vec<u8>, mut n: u64) {
    loop {
        let v = (n & 127) as u8;
        n >>= 7;
        b.push(v | if n == 0 { 0 } else { 128 });
        if n == 0 {
            return;
        }
    }
}
pub fn varint(n: u64) -> Vec<u8> {
    let mut b = Vec::with_capacity(varint_len(n));
    write_varint(&mut b, n);
    b
}
fn tag(n: u32, wire: u8) -> u64 {
    assert!((1..=0x1fffffff).contains(&n));
    (n as u64) * 8 + wire as u64
}
pub fn uint(n: u32, v: u64) -> Vec<u8> {
    let key = tag(n, 0);
    let mut out = Vec::with_capacity(varint_len(key) + varint_len(v));
    write_varint(&mut out, key);
    write_varint(&mut out, v);
    out
}
pub fn bytes(n: u32, v: impl AsRef<[u8]>) -> Vec<u8> {
    let v = v.as_ref();
    let key = tag(n, 2);
    let mut out = Vec::with_capacity(varint_len(key) + varint_len(v.len() as u64) + v.len());
    write_varint(&mut out, key);
    write_varint(&mut out, v.len() as u64);
    out.extend_from_slice(v);
    out
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value<B = Vec<u8>> {
    UInt(u64),
    Bytes(B),
    Fixed64([u8; 8]),
    Fixed32([u8; 4]),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field<B = Vec<u8>> {
    pub number: u32,
    pub value: Value<B>,
}
impl<B> Field<B> {
    pub fn wire(&self) -> u8 {
        match self.value {
            Value::UInt(_) => 0,
            Value::Bytes(_) => 2,
            Value::Fixed64(_) => 1,
            Value::Fixed32(_) => 5,
        }
    }
}
fn read_varint(r: &mut Reader<'_>) -> Result<u64> {
    let mut n = 0;
    for i in 0..10 {
        let b = r.u8()?;
        check(i != 9 || b <= 1, "PROTO_INTEGER_OVERFLOW")?;
        n |= ((b & 127) as u64) << (i * 7);
        if b & 128 == 0 {
            return Ok(n);
        }
    }
    Err(Error {
        code: "PROTO_VARINT",
    })
}
pub fn decode(data: &[u8], limit: usize) -> Result<Vec<Field>> {
    decode_with(data, limit, <[u8]>::to_vec)
}
fn decode_with<'a, B>(
    data: &'a [u8],
    limit: usize,
    bytes: impl Fn(&'a [u8]) -> B,
) -> Result<Vec<Field<B>>> {
    check(data.len() <= 16 * 1024 * 1024, "PROTO_SIZE_LIMIT")?;
    let mut r = Reader::new(data);
    let mut out = Vec::new();
    while r.remaining() > 0 {
        check(out.len() < limit, "PROTO_FIELD_LIMIT")?;
        let key = read_varint(&mut r)?;
        check((1..=0x1fffffff).contains(&(key >> 3)), "PROTO_FIELD_NUMBER")?;
        let value = match key & 7 {
            0 => Value::UInt(read_varint(&mut r)?),
            1 => Value::Fixed64(r.bytes(8)?.try_into().unwrap()),
            2 => {
                let n = usize::try_from(read_varint(&mut r)?).map_err(|_| Error {
                    code: "PROTO_SIZE_LIMIT",
                })?;
                Value::Bytes(bytes(r.bytes(n)?))
            }
            5 => Value::Fixed32(r.bytes(4)?.try_into().unwrap()),
            _ => {
                return Err(Error {
                    code: "PROTO_WIRE_UNSUPPORTED",
                });
            }
        };
        out.push(Field {
            number: (key >> 3) as u32,
            value,
        });
    }
    Ok(out)
}
pub fn unique<B>(fields: &[Field<B>], n: u32) -> Result<Option<&Value<B>>> {
    let mut it = fields.iter().filter(|f| f.number == n);
    let v = it.next().map(|f| &f.value);
    check(it.next().is_none(), "PROTO_DUPLICATE")?;
    Ok(v)
}
pub fn scalar<B>(fields: &[Field<B>], n: u32) -> Result<Option<u64>> {
    match unique(fields, n)? {
        Some(Value::UInt(v)) => Ok(Some(*v)),
        None => Ok(None),
        _ => Err(Error {
            code: "PROTO_WIRE_MISMATCH",
        }),
    }
}
/// Protobuf repeated integers may use either packed or unpacked encoding.
pub fn repeated_uint<B: AsRef<[u8]>>(fields: &[Field<B>], n: u32) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    for f in fields.iter().filter(|f| f.number == n) {
        match &f.value {
            Value::UInt(v) => out.push(*v),
            Value::Bytes(b) => {
                let mut r = Reader::new(b.as_ref());
                while r.remaining() > 0 {
                    check(out.len() < 4096, "PROTO_FIELD_LIMIT")?;
                    out.push(read_varint(&mut r)?);
                }
            }
            _ => {
                return Err(Error {
                    code: "PROTO_WIRE_MISMATCH",
                });
            }
        }
    }
    Ok(out)
}
pub fn blob(fields: &[Field], n: u32) -> Result<Option<&[u8]>> {
    match unique(fields, n)? {
        Some(Value::Bytes(v)) => Ok(Some(v)),
        None => Ok(None),
        _ => Err(Error {
            code: "PROTO_WIRE_MISMATCH",
        }),
    }
}

/// Read-only protobuf views. Nested fields borrow the original packet; only
/// field descriptors and the final domain objects allocate.
pub mod borrowed {
    use super::{Error, Result};
    pub use super::{bytes, repeated_uint, scalar, uint, unique, varint};
    pub type Field<'a> = super::Field<&'a [u8]>;
    pub type Value<'a> = super::Value<&'a [u8]>;

    pub fn decode(data: &[u8], limit: usize) -> Result<Vec<Field<'_>>> {
        super::decode_with(data, limit, |bytes| bytes)
    }
    pub fn blob<'a>(fields: &[Field<'a>], n: u32) -> Result<Option<&'a [u8]>> {
        match unique(fields, n)? {
            Some(Value::Bytes(v)) => Ok(Some(*v)),
            None => Ok(None),
            _ => Err(Error {
                code: "PROTO_WIRE_MISMATCH",
            }),
        }
    }
}
