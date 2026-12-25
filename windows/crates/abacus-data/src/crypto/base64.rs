use crate::error::DataError;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Strict RFC 4648 standard Base64 encoder (no line wraps).
pub fn encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i + 3 <= input.len() {
        let n =
            (u32::from(input[i]) << 16) | (u32::from(input[i + 1]) << 8) | u32::from(input[i + 2]);
        out.push(ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(ALPHABET[((n >> 6) & 0x3F) as usize] as char);
        out.push(ALPHABET[(n & 0x3F) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = u32::from(input[i]) << 16;
        out.push(ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = (u32::from(input[i]) << 16) | (u32::from(input[i + 1]) << 8);
        out.push(ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(ALPHABET[((n >> 6) & 0x3F) as usize] as char);
        out.push('=');
    }
    out
}

/// Strict RFC 4648 standard Base64 decoder (rejects whitespace, invalid chars, and bad padding).
pub fn decode(input: &str) -> Result<Vec<u8>, DataError> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err(DataError::InvalidEnvelope(
            "invalid base64 length".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut i = 0usize;
    while i < bytes.len() {
        let a = bytes[i];
        let b = bytes[i + 1];
        let c = bytes[i + 2];
        let d = bytes[i + 3];
        let is_last = i + 4 == bytes.len();

        let va = decode_val(a)?;
        let vb = decode_val(b)?;

        if c == b'=' {
            if !is_last || d != b'=' {
                return Err(DataError::InvalidEnvelope(
                    "invalid base64 padding".to_owned(),
                ));
            }
            if (vb & 0x0F) != 0 {
                return Err(DataError::InvalidEnvelope(
                    "non-zero trailing base64 bits".to_owned(),
                ));
            }
            out.push((va << 2) | (vb >> 4));
        } else if d == b'=' {
            if !is_last {
                return Err(DataError::InvalidEnvelope(
                    "invalid base64 padding".to_owned(),
                ));
            }
            let vc = decode_val(c)?;
            if (vc & 0x03) != 0 {
                return Err(DataError::InvalidEnvelope(
                    "non-zero trailing base64 bits".to_owned(),
                ));
            }
            out.push((va << 2) | (vb >> 4));
            out.push((vb << 4) | (vc >> 2));
        } else {
            let vc = decode_val(c)?;
            let vd = decode_val(d)?;
            out.push((va << 2) | (vb >> 4));
            out.push((vb << 4) | (vc >> 2));
            out.push((vc << 6) | vd);
        }
        i += 4;
    }
    Ok(out)
}

fn decode_val(byte: u8) -> Result<u8, DataError> {
    match byte {
        b'A'..=b'Z' => Ok(byte - b'A'),
        b'a'..=b'z' => Ok(byte - b'a' + 26),
        b'0'..=b'9' => Ok(byte - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(DataError::InvalidEnvelope(
            "invalid character in base64".to_owned(),
        )),
    }
}
