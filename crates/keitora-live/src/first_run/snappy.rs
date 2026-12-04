//! A Snappy block decoder (the raw format, no framing): what LevelDB compresses its table
//! blocks with. Decoding only, bounds-checked throughout: bad input is an error, never a panic.

/// A little-endian base-128 varint at the start of `input`: the value and its length.
pub(crate) fn varint(input: &[u8]) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    for (i, b) in input.iter().enumerate().take(10) {
        v |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

/// The bytes `input` encodes.
pub(crate) fn decompress(input: &[u8]) -> Result<Vec<u8>, String> {
    let (len, mut i) = varint(input).ok_or("snappy: no length")?;
    let len = usize::try_from(len).map_err(|_| "snappy: length too large")?;
    // A block is at most a few MiB; refuse anything absurd before allocating.
    if len > 64 << 20 {
        return Err("snappy: length too large".into());
    }
    let mut out: Vec<u8> = Vec::with_capacity(len);
    let bytes = |i: usize, n: usize| input.get(i..i + n).ok_or("snappy: truncated");
    while i < input.len() {
        let tag = input[i];
        i += 1;
        match tag & 3 {
            0 => {
                let small = usize::from(tag >> 2);
                let n = if small < 60 {
                    small + 1
                } else {
                    let w = small - 59;
                    let raw = bytes(i, w)?;
                    i += w;
                    raw.iter()
                        .rev()
                        .fold(0usize, |acc, b| (acc << 8) | usize::from(*b))
                        + 1
                };
                out.extend_from_slice(bytes(i, n)?);
                i += n;
            }
            kind => {
                let (n, offset) = match kind {
                    1 => {
                        let b = bytes(i, 1)?[0];
                        i += 1;
                        (
                            4 + usize::from((tag >> 2) & 7),
                            (usize::from(tag >> 5) << 8) | usize::from(b),
                        )
                    }
                    2 => {
                        let b = bytes(i, 2)?;
                        i += 2;
                        (
                            usize::from(tag >> 2) + 1,
                            usize::from(u16::from_le_bytes([b[0], b[1]])),
                        )
                    }
                    _ => {
                        let b = bytes(i, 4)?;
                        i += 4;
                        let off = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                        (
                            usize::from(tag >> 2) + 1,
                            usize::try_from(off).map_err(|_| "snappy: bad offset")?,
                        )
                    }
                };
                if offset == 0 || offset > out.len() {
                    return Err("snappy: copy before the start".into());
                }
                // Byte by byte: a copy may overlap what it is writing (a run).
                let start = out.len() - offset;
                for k in 0..n {
                    let b = out[start + k];
                    out.push(b);
                }
            }
        }
        if out.len() > len {
            return Err("snappy: longer than its length".into());
        }
    }
    if out.len() != len {
        return Err("snappy: shorter than its length".into());
    }
    Ok(out)
}

/// `data` as a valid Snappy block of literals only (tests build fixtures with it).
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn compress_literals(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, data.len() as u64);
    for chunk in data.chunks(60) {
        out.push(((chunk.len() - 1) as u8) << 2);
        out.extend_from_slice(chunk);
    }
    out
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_round_trip() {
        let data: Vec<u8> = (0..300u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(decompress(&compress_literals(&data)).unwrap(), data);
        assert_eq!(decompress(&compress_literals(b"")).unwrap(), b"");
    }

    #[test]
    fn copies_of_each_width_and_overlapping_runs_decode() {
        // "abcd" then a 1-byte-offset copy of 8 from 4 back (an overlapping run).
        let mut v = vec![12, 3 << 2, b'a', b'b', b'c', b'd'];
        v.extend([1 | ((8 - 4) << 2), 4]);
        assert_eq!(decompress(&v).unwrap(), b"abcdabcdabcd");
        // A 2-byte-offset copy and a 4-byte-offset copy of 2 each.
        let v = [
            6,
            1 << 2,
            b'x',
            b'y',
            2 | (1 << 2),
            2,
            0,
            3 | (1 << 2),
            2,
            0,
            0,
            0,
        ];
        assert_eq!(decompress(&v).unwrap(), b"xyxyxy");
        // A long literal (length in the next byte).
        let mut v = vec![70, 60 << 2, 69];
        v.extend_from_slice(&[b'z'; 70]);
        assert_eq!(decompress(&v).unwrap(), vec![b'z'; 70]);
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        for bad in [
            &[][..],
            &[5, 0][..],             // truncated literal
            &[4, 1, 9][..],          // copy before anything was written
            &[1, 0, b'a', b'b'][..], // longer than its length
            &[3, 0, b'a'][..],       // shorter than its length
            &[0xff; 11][..],         // no varint end
        ] {
            assert!(decompress(bad).is_err(), "{bad:?}");
        }
    }
}
