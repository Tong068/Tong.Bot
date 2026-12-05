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
pub fn varint(mut n: u64) -> Vec<u8> {
    let mut b = Vec::new();
    loop {
        let v = (n & 127) as u8;
        n >>= 7;
        b.push(v | if n == 0 { 0 } else { 128 });
        if n == 0 {
            return b;
        }
    }
}
fn tag(n: u32, wire: u8) -> Vec<u8> {
    assert!((1..=0x1fffffff).contains(&n));
    varint((n as u64) * 8 + wire as u64)
}
pub fn uint(n: u32, v: u64) -> Vec<u8> {
    [tag(n, 0), varint(v)].concat()
}
pub fn bytes(n: u32, v: impl AsRef<[u8]>) -> Vec<u8> {
    let v = v.as_ref();
    [tag(n, 2), varint(v.len() as u64), v.to_vec()].concat()
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    UInt(u64),
    Bytes(Vec<u8>),
    Fixed64([u8; 8]),
    Fixed32([u8; 4]),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub number: u32,
    pub value: Value,
}
impl Field {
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
                Value::Bytes(r.bytes(n)?.to_vec())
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
pub fn unique(fields: &[Field], n: u32) -> Result<Option<&Value>> {
    let mut it = fields.iter().filter(|f| f.number == n);
    let v = it.next().map(|f| &f.value);
    check(it.next().is_none(), "PROTO_DUPLICATE")?;
    Ok(v)
}
pub fn scalar(fields: &[Field], n: u32) -> Result<Option<u64>> {
    match unique(fields, n)? {
        Some(Value::UInt(v)) => Ok(Some(*v)),
        None => Ok(None),
        _ => Err(Error {
            code: "PROTO_WIRE_MISMATCH",
        }),
    }
}
/// Protobuf repeated integers may use either packed or unpacked encoding.
pub fn repeated_uint(fields: &[Field], n: u32) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    for f in fields.iter().filter(|f| f.number == n) {
        match &f.value {
            Value::UInt(v) => out.push(*v),
            Value::Bytes(b) => {
                let mut r = Reader::new(b);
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
