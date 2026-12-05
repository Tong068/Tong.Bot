//! Optional isolated codec process. The QQ owner never loads a codec or QQ native module.
use std::{io::Write, path::Path, process::ExitCode};
fn encode(input: &[u8]) -> Result<Vec<u8>, silk_codec::SilkError> {
    silk_codec::SilkCoder::builder()
        .encoder()
        .sample_rate(24000)
        .bit_rate(24000)
        .tail_policy(silk_codec::TailPolicy::PadWithSilence)
        .build()?
        .encode_bytes(input, true)
}
fn validate_silk(input: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
    let mut rest = input
        .strip_prefix(&[2])
        .unwrap_or(input)
        .strip_prefix(b"#!SILK_V3")
        .ok_or("invalid header")?;
    let mut packets = 0;
    while !rest.is_empty() {
        if rest.len() < 2 {
            return Err("truncated packet".into());
        }
        let length = i16::from_le_bytes([rest[0], rest[1]]);
        rest = &rest[2..];
        if length == -1 && rest.is_empty() {
            break;
        }
        if !(1..=1024).contains(&length) || length as usize > rest.len() {
            return Err("invalid packet".into());
        }
        rest = &rest[length as usize..];
        packets += 1;
        if packets > 30000 {
            return Err("duration limit".into());
        }
    }
    if packets == 0 {
        return Err("empty recording".into());
    }
    Ok(())
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 3 {
        return Err("usage: tong-media-tool encode|decode INPUT OUTPUT".into());
    }
    let path = Path::new(&args[1]);
    if std::fs::metadata(path)?.len() > 64 * 1024 * 1024 {
        return Err("codec input limit".into());
    }
    let input = std::fs::read(path)?;
    let output = if args[0] == "encode" {
        if input.is_empty() || input.len() % 2 != 0 {
            return Err("invalid PCM".into());
        }
        if input.len() > 600 * 48000 {
            return Err("duration limit".into());
        }
        encode(&input)?
    } else if args[0] == "decode" {
        validate_silk(&input)?;
        silk_codec::decode_silk(input, 24000)?
    } else {
        return Err("unknown operation".into());
    };
    if output.len() > 64 * 1024 * 1024 {
        return Err("codec output limit".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&args[2])?;
    file.write_all(&output)?;
    file.sync_all()?;
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("MEDIA_CODEC_FAILED");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_partial_frame_and_rejects_truncation() {
        let pcm = vec![0; 962];
        let silk = encode(&pcm).unwrap();
        validate_silk(&silk).unwrap();
        assert_eq!(silk_codec::decode_silk(&silk, 24000).unwrap().len(), 1920);
        assert!(validate_silk(&silk[..silk.len() - 1]).is_err());
        assert!(validate_silk(b"#!SILK_V3").is_err());
    }
}
