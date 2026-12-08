//! Bounded TARS/JCE envelope for ConfigPushSvc. Only routing/ACK fields are
//! interpreted; server addresses and upload tickets never enter diagnostics.
use crate::{Error, Result, check};

#[derive(Debug)]
enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    Text(Vec<u8>),
    Map(Vec<(Value, Value)>),
    Struct(Vec<(u8, Value)>),
    Opaque,
}
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    budget: usize,
}
fn invalid() -> Error {
    Error {
        code: "CONFIG_PUSH_FORMAT",
    }
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(invalid)?;
        let b = self.data.get(self.pos..end).ok_or_else(invalid)?;
        self.pos = end;
        Ok(b)
    }
    fn head(&mut self) -> Result<(u8, u8)> {
        let b = self.take(1)?[0];
        let tag = if b >> 4 == 15 {
            self.take(1)?[0]
        } else {
            b >> 4
        };
        Ok((tag, b & 15))
    }
    fn len(&mut self, depth: usize) -> Result<usize> {
        let (tag, typ) = self.head()?;
        check(tag == 0, "CONFIG_PUSH_FORMAT")?;
        let Value::Int(n) = self.value(typ, depth)? else {
            return Err(invalid());
        };
        check((0..=65536).contains(&n), "CONFIG_PUSH_LIMIT")?;
        Ok(n as usize)
    }
    fn value(&mut self, typ: u8, depth: usize) -> Result<Value> {
        check(depth <= 12 && self.budget > 0, "CONFIG_PUSH_LIMIT")?;
        self.budget -= 1;
        Ok(match typ {
            0 => Value::Int(i8::from_be_bytes(self.take(1)?.try_into().unwrap()) as i64),
            1 => Value::Int(i16::from_be_bytes(self.take(2)?.try_into().unwrap()) as i64),
            2 => Value::Int(i32::from_be_bytes(self.take(4)?.try_into().unwrap()) as i64),
            3 => Value::Int(i64::from_be_bytes(self.take(8)?.try_into().unwrap())),
            4 => {
                self.take(4)?;
                Value::Opaque
            }
            5 => {
                self.take(8)?;
                Value::Opaque
            }
            6 | 7 => {
                let len = if typ == 6 {
                    self.take(1)?[0] as usize
                } else {
                    u32::from_be_bytes(self.take(4)?.try_into().unwrap()) as usize
                };
                check(len <= 65536, "CONFIG_PUSH_LIMIT")?;
                Value::Text(self.take(len)?.to_vec())
            }
            8 => {
                let n = self.len(depth + 1)?;
                check(n <= 1024, "CONFIG_PUSH_LIMIT")?;
                let mut v = Vec::new();
                for _ in 0..n {
                    let (k, t) = self.head()?;
                    check(k == 0, "CONFIG_PUSH_FORMAT")?;
                    let key = self.value(t, depth + 1)?;
                    let (k, t) = self.head()?;
                    check(k == 1, "CONFIG_PUSH_FORMAT")?;
                    v.push((key, self.value(t, depth + 1)?));
                }
                Value::Map(v)
            }
            9 => {
                let n = self.len(depth + 1)?;
                check(n <= 1024, "CONFIG_PUSH_LIMIT")?;
                for _ in 0..n {
                    let (k, t) = self.head()?;
                    check(k == 0, "CONFIG_PUSH_FORMAT")?;
                    self.value(t, depth + 1)?;
                }
                Value::Opaque
            }
            10 => {
                let mut v = Vec::new();
                loop {
                    let (tag, t) = self.head()?;
                    if t == 11 {
                        check(tag == 0, "CONFIG_PUSH_FORMAT")?;
                        break;
                    }
                    check(!v.iter().any(|(k, _)| *k == tag), "CONFIG_PUSH_FORMAT")?;
                    v.push((tag, self.value(t, depth + 1)?));
                }
                Value::Struct(v)
            }
            12 => Value::Int(0),
            13 => {
                check(self.head()? == (0, 0), "CONFIG_PUSH_FORMAT")?;
                let n = self.len(depth + 1)?;
                Value::Bytes(self.take(n)?.to_vec())
            }
            _ => return Err(invalid()),
        })
    }
}
fn decode(b: &[u8]) -> Result<Vec<(u8, Value)>> {
    check(b.len() <= 256 * 1024, "CONFIG_PUSH_LIMIT")?;
    let mut r = Reader {
        data: b,
        pos: 0,
        budget: 4096,
    };
    let mut out = Vec::new();
    while r.pos < b.len() {
        let (k, t) = r.head()?;
        check(!out.iter().any(|(n, _)| *n == k), "CONFIG_PUSH_FORMAT")?;
        out.push((k, r.value(t, 0)?));
    }
    Ok(out)
}
fn get(f: &[(u8, Value)], tag: u8) -> Result<&Value> {
    f.iter()
        .find(|(k, _)| *k == tag)
        .map(|(_, v)| v)
        .ok_or_else(invalid)
}
fn integer(f: &[(u8, Value)], tag: u8) -> Result<i64> {
    match get(f, tag)? {
        Value::Int(n) => Ok(*n),
        _ => Err(invalid()),
    }
}
fn blob(v: &Value) -> Result<&[u8]> {
    match v {
        Value::Bytes(b) => Ok(b),
        _ => Err(invalid()),
    }
}
fn push_payload(v: &Value, depth: usize) -> Result<&[u8]> {
    check(depth <= 2, "CONFIG_PUSH_FORMAT")?;
    match v {
        Value::Bytes(b) => Ok(b),
        Value::Map(m) if m.len() == 1 => push_payload(&m[0].1, depth + 1),
        _ => Err(invalid()),
    }
}
pub struct Push {
    pub kind: u32,
    sequence: i64,
    payload: Vec<u8>,
    framed: bool,
}
pub fn parse(raw: &[u8]) -> Result<Push> {
    let framed = raw.first() == Some(&0);
    let raw = if framed {
        check(raw.len() >= 4, "CONFIG_PUSH_FORMAT")?;
        let n = u32::from_be_bytes(raw[..4].try_into().unwrap()) as usize;
        check(n == raw.len(), "CONFIG_PUSH_FORMAT")?;
        &raw[4..]
    } else {
        raw
    };
    let wrapper = decode(raw)?;
    check(matches!(integer(&wrapper, 1)?, 2 | 3), "CONFIG_PUSH_FORMAT")?;
    let map = decode(blob(get(&wrapper, 7)?)?)?;
    let Value::Map(m) = get(&map, 0)? else {
        return Err(invalid());
    };
    let candidates: Vec<_> = m
        .iter()
        .filter(|(k, _)| matches!(k,Value::Text(s) if s==b"PushReq"))
        .collect();
    check(candidates.len() == 1, "CONFIG_PUSH_FORMAT")?;
    let nested = decode(push_payload(&candidates[0].1, 0)?)?;
    let Value::Struct(fields) = get(&nested, 0)? else {
        return Err(invalid());
    };
    let kind = u32::try_from(integer(fields, 1)?).map_err(|_| invalid())?;
    let sequence = integer(fields, 3)?;
    let payload = blob(get(fields, 2)?)?.to_vec();
    check(matches!(kind, 1..=3), "CONFIG_PUSH_TYPE_UNSUPPORTED")?;
    Ok(Push {
        kind,
        sequence,
        payload,
        framed,
    })
}
fn head(out: &mut Vec<u8>, tag: u8, typ: u8) {
    if tag < 15 {
        out.push(tag << 4 | typ)
    } else {
        out.extend([0xf0 | typ, tag])
    }
}
fn int(out: &mut Vec<u8>, tag: u8, n: i64) {
    let typ = if n == 0 {
        12
    } else if i8::try_from(n).is_ok() {
        0
    } else if i16::try_from(n).is_ok() {
        1
    } else if i32::try_from(n).is_ok() {
        2
    } else {
        3
    };
    head(out, tag, typ);
    match typ {
        0 => out.push(n as u8),
        1 => out.extend((n as i16).to_be_bytes()),
        2 => out.extend((n as i32).to_be_bytes()),
        3 => out.extend(n.to_be_bytes()),
        _ => {}
    }
}
fn text(out: &mut Vec<u8>, tag: u8, s: &str) {
    head(out, tag, 6);
    out.push(s.len() as u8);
    out.extend(s.as_bytes());
}
fn bytes(out: &mut Vec<u8>, tag: u8, b: &[u8]) {
    head(out, tag, 13);
    head(out, 0, 0);
    int(out, 0, b.len() as i64);
    out.extend(b);
}
impl Push {
    pub fn acknowledgement(&self, request_id: u32) -> Vec<u8> {
        let mut nested = vec![10];
        int(&mut nested, 1, self.kind.into());
        int(&mut nested, 2, self.sequence);
        if self.kind == 3 {
            bytes(&mut nested, 3, &self.payload)
        }
        nested.push(11);
        let mut map = Vec::new();
        head(&mut map, 0, 8);
        int(&mut map, 0, 1);
        text(&mut map, 0, "PushResp");
        bytes(&mut map, 1, &nested);
        let mut body = Vec::new();
        int(&mut body, 1, 3);
        int(&mut body, 2, 0);
        int(&mut body, 3, 0);
        int(&mut body, 4, request_id.into());
        text(&mut body, 5, "QQService.ConfigPushSvc.MainServant");
        text(&mut body, 6, "PushResp");
        bytes(&mut body, 7, &map);
        int(&mut body, 8, 0);
        for tag in [9, 10] {
            head(&mut body, tag, 8);
            int(&mut body, 0, 0)
        }
        if self.framed {
            [(body.len() as u32 + 4).to_be_bytes().to_vec(), body].concat()
        } else {
            body
        }
    }
}
