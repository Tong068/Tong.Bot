//! Full-file HTTP reads. Only a strong, unchanged ETag permits resuming a read.
//! Range/If-Range are owned here so partial responses cannot masquerade as files.
use super::*;
use reqwest::{RequestBuilder, Response, StatusCode, header};
#[cfg(test)]
mod tests;

pub(super) struct Download {
    response: Response,
    request: RequestBuilder,
    validator: Option<header::HeaderValue>,
    url: reqwest::Url,
    retries: u8,
    pub size: Option<usize>,
}

fn identity(response: &Response) -> Result<(), Value> {
    for value in response.headers().get_all(header::CONTENT_ENCODING) {
        if value.as_bytes() != b"identity" {
            return Err(failed(100, "MEDIA_HTTP_ENCODING_UNSUPPORTED"));
        }
    }
    Ok(())
}

fn validator(response: &Response) -> Option<header::HeaderValue> {
    let mut values = response.headers().get_all(header::ETAG).iter();
    let value = values.next()?;
    let bytes = value.as_bytes();
    if values.next().is_some()
        || bytes.len() < 2
        || bytes.len() > 8192
        || bytes.first() != Some(&b'"')
        || bytes.last() != Some(&b'"')
        || bytes[1..bytes.len() - 1]
            .iter()
            .any(|b| *b == b'"' || *b < 0x21 || *b == 0x7f)
    {
        None
    } else {
        Some(value.clone())
    }
}

fn size(response: &Response) -> Result<Option<usize>, Value> {
    response
        .content_length()
        .map(|n| {
            usize::try_from(n)
                .ok()
                .filter(|n| *n <= debug::MAX_FILE_BYTES)
                .ok_or_else(|| failed(100, "MEDIA_SIZE_LIMIT"))
        })
        .transpose()
}

fn range(value: &str) -> Option<(usize, usize, usize)> {
    let (span, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<usize>().ok())
            .flatten()
    };
    Some((number(start)?, number(end)?, number(total)?))
}

impl Download {
    pub async fn open(request: RequestBuilder, expected: Option<usize>) -> Result<Self, Value> {
        let response = request
            .try_clone()
            .ok_or_else(|| failed(100, "MEDIA_HTTP_IO"))?
            .send()
            .await
            .map_err(|_| failed(100, "MEDIA_HTTP_IO"))?;
        // A full-file action did not ask for a range or a no-content result.
        if response.status() != StatusCode::OK {
            return Err(failed(100, "MEDIA_HTTP_REJECTED"));
        }
        if response.headers().contains_key(header::CONTENT_RANGE) {
            return Err(failed(100, "MEDIA_HTTP_UNEXPECTED_RANGE"));
        }
        identity(&response)?;
        let length = size(&response)?;
        if expected.is_some_and(|n| n > debug::MAX_FILE_BYTES) {
            return Err(failed(100, "MEDIA_SIZE_LIMIT"));
        }
        if expected.zip(length).is_some_and(|(a, b)| a != b) {
            return Err(failed(100, "MEDIA_INTEGRITY_FAILED"));
        }
        Ok(Self {
            size: expected.or(length),
            validator: validator(&response),
            url: response.url().clone(),
            response,
            request,
            retries: 0,
        })
    }

    async fn resume(&mut self, received: usize) -> Result<(), Value> {
        let tag = self
            .validator
            .clone()
            .ok_or_else(|| failed(100, "MEDIA_HTTP_IO"))?;
        // Retain the original URL and request so redirects never receive headers
        // that the HTTP client had removed while crossing an origin boundary.
        while self.retries < 2 {
            self.retries += 1;
            let response = self
                .request
                .try_clone()
                .ok_or_else(|| failed(100, "MEDIA_HTTP_IO"))?
                .header(header::RANGE, format!("bytes={received}-"))
                .header(header::IF_RANGE, tag.clone())
                .send()
                .await;
            let Ok(response) = response else { continue };
            if response.status() != StatusCode::PARTIAL_CONTENT {
                return Err(failed(100, "MEDIA_HTTP_RESUME_REJECTED"));
            }
            if response.url() != &self.url || validator(&response).as_ref() != Some(&tag) {
                return Err(failed(100, "MEDIA_HTTP_RESOURCE_CHANGED"));
            }
            identity(&response)?;
            let mut values = response.headers().get_all(header::CONTENT_RANGE).iter();
            let (start, end, total) = values
                .next()
                .and_then(|v| v.to_str().ok())
                .and_then(range)
                .ok_or_else(|| failed(100, "MEDIA_HTTP_RANGE_INVALID"))?;
            if values.next().is_some()
                || start != received
                || start > end
                || total == 0
                || end != total - 1
                || self.size.is_some_and(|n| n != total)
                || size(&response)?.is_some_and(|n| n != total - start)
            {
                return Err(failed(100, "MEDIA_HTTP_RANGE_INVALID"));
            }
            if total > debug::MAX_FILE_BYTES {
                return Err(failed(100, "MEDIA_SIZE_LIMIT"));
            }
            self.size = Some(total);
            self.response = response;
            return Ok(());
        }
        Err(failed(100, "MEDIA_HTTP_RESUME_LIMIT"))
    }

    pub async fn chunk(&mut self, received: usize) -> Result<Vec<u8>, Value> {
        loop {
            match self.response.chunk().await {
                Ok(Some(bytes)) if bytes.is_empty() => continue,
                Ok(Some(bytes)) => return Ok(bytes.to_vec()),
                Ok(None) if self.size.is_none_or(|n| n == received) => return Ok(Vec::new()),
                Ok(None) | Err(_) => {
                    if received == 0 || self.validator.is_none() {
                        return Err(failed(100, "MEDIA_HTTP_IO"));
                    }
                    self.resume(received).await?;
                }
            }
        }
    }
}
