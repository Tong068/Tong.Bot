//! Bounded data-only decoding for legacy QQ JSON/JSONP object literals.
//! Remote JavaScript is never evaluated. Returned fields still require business validation.
use crate::{Error, Result, check};
use serde_json::{Map, Value};
pub fn jsonp(text: &str) -> Result<Value> {
    check(text.len() <= 4 * 1024 * 1024, "WEB_RESPONSE_LIMIT")?;
    // format=fs precedes its data callback with try/catch domain setup. Select
    // the callback argument, never the surrounding JavaScript statements.
    let mut payload = text;
    for marker in [
        "frameElement.callback(",
        "_preloadCallback(",
        "_Callback(",
        "callback(",
    ] {
        if let Some((_, rest)) = text.split_once(marker)
            && rest.trim_start().starts_with('{')
        {
            payload = rest;
            break;
        }
    }
    let start = payload.find('{').ok_or(Error { code: "WEB_JSON" })?;
    let end = payload.rfind('}').ok_or(Error { code: "WEB_JSON" })?;
    check(end >= start, "WEB_JSON")?;
    let src = &payload[start..=end];
    let mut p = Parser {
        s: src,
        i: 0,
        nodes: 0,
    };
    let result = p.value(0)?;
    p.ws();
    check(p.i == src.len() && result.is_object(), "WEB_JSON")?;
    Ok(result)
}
struct Parser<'a> {
    s: &'a str,
    i: usize,
    nodes: usize,
}
impl Parser<'_> {
    fn byte(&self) -> u8 {
        self.s.as_bytes().get(self.i).copied().unwrap_or(0)
    }
    fn ws(&mut self) {
        while self.byte().is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn take(&mut self, b: u8) -> Result<()> {
        self.ws();
        check(self.byte() == b, "WEB_JSON")?;
        self.i += 1;
        Ok(())
    }
    fn hex(&mut self, n: usize) -> Result<u32> {
        let end = self.i.checked_add(n).ok_or(Error { code: "WEB_JSON" })?;
        let s = self.s.get(self.i..end).ok_or(Error { code: "WEB_JSON" })?;
        check(s.bytes().all(|b| b.is_ascii_hexdigit()), "WEB_JSON")?;
        let v = u32::from_str_radix(s, 16).map_err(|_| Error { code: "WEB_JSON" })?;
        self.i = end;
        Ok(v)
    }
    fn string(&mut self) -> Result<String> {
        let quote = self.byte();
        self.i += 1;
        let mut out = String::new();
        while self.i < self.s.len() {
            let c = self.byte();
            if c == quote {
                self.i += 1;
                return Ok(out);
            }
            if c == b'\\' {
                self.i += 1;
                let esc = self.byte();
                self.i += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{8}'),
                    b'f' => out.push('\u{c}'),
                    b'v' => out.push('\u{b}'),
                    b'0' => out.push('\0'),
                    b'\\' => out.push('\\'),
                    b'\'' => out.push('\''),
                    b'"' => out.push('"'),
                    b'/' => out.push('/'),
                    b'x' => {
                        let n = self.hex(2)?;
                        out.push(char::from_u32(n).ok_or(Error { code: "WEB_JSON" })?);
                    }
                    b'u' => {
                        let mut n = self.hex(4)?;
                        if (0xd800..=0xdbff).contains(&n) {
                            check(self.s.get(self.i..self.i + 2) == Some("\\u"), "WEB_JSON")?;
                            self.i += 2;
                            let lo = self.hex(4)?;
                            check((0xdc00..=0xdfff).contains(&lo), "WEB_JSON")?;
                            n = 0x10000 + ((n - 0xd800) << 10) + (lo - 0xdc00);
                        }
                        out.push(char::from_u32(n).ok_or(Error { code: "WEB_JSON" })?);
                    }
                    _ => return Err(Error { code: "WEB_JSON" }),
                }
            } else {
                check(c >= 32, "WEB_JSON")?;
                let ch = self.s[self.i..]
                    .chars()
                    .next()
                    .ok_or(Error { code: "WEB_JSON" })?;
                out.push(ch);
                self.i += ch.len_utf8();
            }
        }
        Err(Error { code: "WEB_JSON" })
    }
    fn ident(&mut self) -> Result<String> {
        let start = self.i;
        while self.byte().is_ascii_alphanumeric() || b"_$".contains(&self.byte()) {
            self.i += 1;
        }
        check(self.i > start, "WEB_JSON")?;
        Ok(self.s[start..self.i].into())
    }
    fn value(&mut self, depth: usize) -> Result<Value> {
        self.nodes += 1;
        check(depth <= 64 && self.nodes <= 100000, "WEB_JSON_LIMIT")?;
        self.ws();
        match self.byte() {
            b'{' => {
                self.i += 1;
                self.ws();
                let mut map = Map::new();
                if self.byte() == b'}' {
                    self.i += 1;
                    return Ok(Value::Object(map));
                }
                loop {
                    self.ws();
                    let key = if matches!(self.byte(), b'\'' | b'"') {
                        self.string()?
                    } else {
                        self.ident()?
                    };
                    self.take(b':')?;
                    let value = self.value(depth + 1)?;
                    check(!map.contains_key(&key), "WEB_JSON_DUPLICATE")?;
                    map.insert(key, value);
                    self.ws();
                    if self.byte() == b'}' {
                        self.i += 1;
                        break;
                    }
                    self.take(b',')?;
                    self.ws();
                    if self.byte() == b'}' {
                        self.i += 1;
                        break;
                    }
                }
                Ok(Value::Object(map))
            }
            b'[' => {
                self.i += 1;
                let mut list = Vec::new();
                loop {
                    self.ws();
                    if self.byte() == b']' {
                        self.i += 1;
                        break;
                    }
                    if self.byte() == b',' {
                        list.push(Value::Null);
                        self.i += 1;
                        continue;
                    }
                    list.push(self.value(depth + 1)?);
                    self.ws();
                    if self.byte() == b']' {
                        self.i += 1;
                        break;
                    }
                    self.take(b',')?;
                }
                Ok(Value::Array(list))
            }
            b'\'' | b'"' => Ok(Value::String(self.string()?)),
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                while self.byte().is_ascii_digit() || b"+-.eE".contains(&self.byte()) {
                    self.i += 1;
                }
                let v = serde_json::from_str::<Value>(&self.s[start..self.i])
                    .map_err(|_| Error { code: "WEB_JSON" })?;
                check(v.is_number(), "WEB_JSON")?;
                Ok(v)
            }
            _ => match self.ident()?.as_str() {
                "null" | "undefined" => Ok(Value::Null),
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                _ => Err(Error { code: "WEB_JSON" }),
            },
        }
    }
}
/// A zero subcode must never hide a nonzero main code. Missing signals are unknown.
pub fn success(value: &Value, keys: &[&str]) -> Result<()> {
    check(value.is_object(), "WEB_FORMAT")?;
    let mut explicit = false;
    for k in keys {
        if let Some(v) = value.get(*k) {
            let n = v.as_i64().ok_or(Error { code: "WEB_FORMAT" })?;
            explicit = true;
            check(n == 0, "WEB_BUSINESS_REJECTED")?;
        }
    }
    check(explicit, "WEB_RESULT_MISSING")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data_only_jsonp() {
        assert_eq!(jsonp("<script>var cb;try{document.domain='qq.com';cb=frameElement.callback;}catch(e){try{document.domain='qzone.qq.com';}catch(e){}} frameElement.callback({\"code\":0,\"subcode\":0});</script>").unwrap()["code"],0);
        let v=jsonp("<script>frameElement.callback({code:0,subcode:0,data:{text:'中\\x20\\uD83D\\uDE42',a:[undefined,,3,],},});</script>").unwrap();
        assert_eq!(v["data"]["text"], "中 🙂");
        assert_eq!(v["data"]["a"], serde_json::json!([null, null, 3]));
        for s in [
            "{code:(function(){return 0})()}",
            "{code:0,code:7}",
            "{code:0}evil(){}",
            "<html>login</html>",
            "{data:NaN}",
        ] {
            assert!(jsonp(s).is_err(), "{s}");
        }
        assert!(
            success(
                &serde_json::json!({"code":7,"subcode":0}),
                &["code", "subcode"]
            )
            .is_err()
        );
        assert!(success(&serde_json::json!({}), &["code", "subcode"]).is_err());
        assert!(jsonp(&format!("{{x:{}0{}}}", "[".repeat(80), "]".repeat(80))).is_err());
    }
}
