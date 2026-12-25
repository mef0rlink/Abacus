use crate::error::DataError;

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

pub fn encode_lower_into(bytes: &[u8], out: &mut String) {
    out.reserve(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX_LOWER[(b >> 4) as usize] as char);
        out.push(HEX_LOWER[(b & 0x0f) as usize] as char);
    }
}

pub fn encode_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    encode_lower_into(bytes, &mut out);
    out
}

pub fn decode(input: &str) -> Result<Vec<u8>, DataError> {
    let raw = input.as_bytes();
    if !raw.len().is_multiple_of(2) {
        return Err(DataError::InvalidEnvelope(
            "hex length must be even".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.as_chunks::<2>().0 {
        let hi = nibble(pair[0])?;
        let lo = nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn nibble(b: u8) -> Result<u8, DataError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(DataError::InvalidEnvelope(format!("invalid hex byte: {b}"))),
    }
}
