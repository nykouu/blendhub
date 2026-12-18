//! Reading which Blender saved a file, without starting Blender.

use crate::Version;
use std::{fs::File, io::Read, path::Path};

/// Enough for every known header.
const HEAD: u64 = 32;

/// The series that saved a `.blend` file, such as 5.3. `None` when it is no Blender file.
/// The patch number is not stored, so it is always 0.
pub fn saved_with(path: &Path) -> Option<Version> {
    let start = first_bytes(File::open(path).ok()?)?;
    let start = match start.as_slice() {
        // Compressed by Blender 3.0 or newer.
        [0x28, 0xb5, 0x2f, 0xfd, ..] => {
            first_bytes(ruzstd::decoding::StreamingDecoder::new(File::open(path).ok()?).ok()?)?
        }
        // Compressed by Blender before 3.0.
        [0x1f, 0x8b, ..] => first_bytes(flate2::read::GzDecoder::new(File::open(path).ok()?))?,
        _ => start,
    };
    parse(&start)
}

fn first_bytes(reader: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(HEAD).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// `BLENDER-v402` up to Blender 4.5, and `BLENDER17-01v0500` since 5.0.
fn parse(head: &[u8]) -> Option<Version> {
    let rest = std::str::from_utf8(head.get(..17).or(head.get(..12))?).ok().or(std::str::from_utf8(&head[..12]).ok())?;
    let rest = rest.strip_prefix("BLENDER")?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u32>().ok())?;
    if rest.starts_with(['-', '_']) {
        let number = digits(rest.get(2..5)?)?;
        return Some(Version::new(number / 100, number % 100, 0));
    }
    let (_, number) = rest.split_once(['v', 'V'])?;
    let number = digits(number.get(..4)?)?;
    Some(Version::new(number / 100, number % 100, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn headers() {
        assert_eq!(parse(b"BLENDER-v405REND\0\0\0\0"), Some(Version::new(4, 5, 0)));
        assert_eq!(parse(b"BLENDER_v279\xff\xff\xff\xff\xff\xff"), Some(Version::new(2, 79, 0)));
        assert_eq!(parse(b"BLENDER17-01v0503REND"), Some(Version::new(5, 3, 0)));
        assert_eq!(parse(b"BLENDER17-01v1012REND"), Some(Version::new(10, 12, 0)));
        for bad in [&b"BLENDER"[..], b"", b"PNG", b"BLENDER-vxyzREND....", b"BLENDERxxxxxxxxxxxxxxx"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn old_compressed_files() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut gz = flate2::write::GzEncoder::new(file.reopen().unwrap(), flate2::Compression::fast());
        gz.write_all(b"BLENDER-v283REND................").unwrap();
        gz.finish().unwrap();
        assert_eq!(saved_with(file.path()), Some(Version::new(2, 83, 0)));
    }
}
