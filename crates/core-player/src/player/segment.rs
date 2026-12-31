//! Locate independent fMP4 fragments without scanning the whole stream.
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Segment {
    pub prefix: u64,
    pub start: u64,
    pub time: Duration,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

// Only accept a flat, zero-based segment index followed by self-contained
// moof-relative fragments. Other layouts keep the normal decoder path.
pub(super) fn locate(head: &[u8], total: u64, pos: Duration) -> Option<Segment> {
    let mut cursor = 0;
    let mut movie = false;
    let index = loop {
        let size = word(head, cursor)? as usize;
        if size < 8 {
            return None;
        }
        let atom = head.get(cursor..cursor.checked_add(size)?)?;
        cursor += size;
        match &atom[4..8] {
            b"moov" => movie = true,
            b"sidx" if movie => break atom,
            b"ftyp" | b"free" => {}
            _ => return None,
        }
    };
    let scale = word(index, 16)? as u64;
    let entries = match index.get(8)? {
        0 => 32,
        1 => 40,
        _ => return None,
    };
    if scale == 0 || index.get(20..entries - 4)?.iter().any(|&b| b != 0) {
        return None;
    }
    let count = word(index, entries - 4)? as usize & 0xffff;
    if entries + count * 12 != index.len() {
        return None;
    }
    let first = head.get(cursor..)?;
    // YouTube audio uses moof(mfhd, traf(tfhd, ...)). Explicit file offsets
    // cannot be relocated when earlier fragments are omitted.
    if first.get(4..8)? != b"moof" || first.get(12..16)? != b"mfhd" {
        return None;
    }
    let traf = 8usize.checked_add(word(first, 8)? as usize)?;
    let traf = first.get(traf..)?;
    if traf.get(4..8)? != b"traf"
        || traf.get(12..16)? != b"tfhd"
        || word(traf, 16)? & 0x020001 != 0x020000
    {
        return None;
    }

    let mut start = cursor as u64;
    let mut ticks = 0u64;
    let mut selected = None;
    for entry in index[entries..].chunks_exact(12) {
        let size = word(entry, 0)?;
        let duration = word(entry, 4)?;
        if !(8..0x80000000).contains(&size) || duration == 0 || word(entry, 8)? >> 31 == 0 {
            return None;
        }
        // Round down to keep the requested frame after translating the time base.
        let time = Duration::new(ticks / scale, ((ticks % scale) * 1_000_000_000 / scale) as u32);
        if time <= pos {
            selected = Some(Segment {
                prefix: cursor as u64,
                start,
                time,
            });
        }
        start += u64::from(size);
        ticks += u64::from(duration);
    }
    if start != total || pos.as_secs_f64() >= ticks as f64 / scale as f64 {
        return None;
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::super::ProgressiveStreamBuffer;
    use super::*;
    use bytes::Bytes;
    use std::io::{Read, Seek, SeekFrom};

    fn index() -> Vec<u8> {
        let mut head = Vec::from(&b"\0\0\0\x08ftyp\0\0\0\x08moov"[..]);
        for word in [
            56u32,
            u32::from_be_bytes(*b"sidx"),
            0,
            1,
            1000,
            0,
            0,
            2,
            80,
            9900,
            0x90000000,
            90,
            10100,
            0x90000000,
            36,
            u32::from_be_bytes(*b"moof"),
            8,
            u32::from_be_bytes(*b"mfhd"),
            20,
            u32::from_be_bytes(*b"traf"),
            12,
            u32::from_be_bytes(*b"tfhd"),
            0x020002,
        ] {
            head.extend_from_slice(&word.to_be_bytes());
        }
        head
    }

    #[tokio::test]
    async fn first_request_starts_in_the_resume_fragment() {
        use super::super::Preloader;
        use tokio::io::AsyncReadExt;
        use tokio::time::timeout;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut head = index();
        head[48..52].copy_from_slice(&65536u32.to_be_bytes());
        head[60..64].copy_from_slice(&65536u32.to_be_bytes());
        head.resize(4096, 0);
        let meta = crate::ResolvedStream {
            video_id: "test_resume".into(),
            url: format!("http://{}/data", listener.local_addr().unwrap()),
            itag: 139,
            mime_hint: "m4a".into(),
            bitrate: 50000,
            content_length: Some(72 + 2 * 65536),
            expires_at: u64::MAX,
            duration_secs: 20,
            title: String::new(),
            artist: String::new(),
            thumbnail_url: String::new(),
            is_local: false,
            canvas_url: None,
        };
        let preloader = Preloader::new(crate::YtMusicExtractor::new().unwrap());
        let (buf, _) = preloader
            .open_progressive_stream(
                "test_resume",
                true,
                false,
                Some((meta, Bytes::from(head), Duration::ZERO)),
                12.0,
            )
            .await
            .unwrap();
        let (mut socket, _) = timeout(Duration::from_secs(4), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut request = [0; 4096];
        let n = timeout(Duration::from_secs(4), socket.read(&mut request))
            .await
            .unwrap()
            .unwrap();
        buf.abort("test finished".into());
        // Start on the second fragment without loading the previous payload.
        assert!(
            String::from_utf8_lossy(&request[..n])
                .to_lowercase()
                .contains("range: bytes=65608-81991")
        );
    }

    #[test]
    fn maps_fractional_fragment_boundaries() {
        let head = index();
        let segment = locate(&head, 242, Duration::from_millis(9900)).unwrap();
        assert_eq!(
            segment,
            Segment {
                prefix: 72,
                start: 152,
                time: Duration::from_millis(9900)
            }
        );
        assert_eq!(
            locate(&head, 242, Duration::from_millis(9899))
                .unwrap()
                .start,
            72
        );
        assert!(locate(&head, 242, Duration::from_secs(20)).is_none());
    }

    #[test]
    fn rejects_truncated_nested_or_absolute_indexes() {
        let head = index();
        let pos = Duration::from_secs(12);
        for n in 0..head.len() {
            assert!(locate(&head[..n], 242, pos).is_none());
        }
        assert!(locate(&head, 241, pos).is_none());
        for (i, val) in [(48, 0x80), (56, 0), (107, 3), (24, 0xff), (16, 0xff)] {
            let mut broken = head.clone();
            broken[i] = val;
            assert!(locate(&broken, 242, pos).is_none());
        }
    }

    #[test]
    fn skips_unavailable_media_without_losing_virtual_offsets() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 3), (4, 7), (8, 11)], 12);
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        buf.push_chunk(2, Bytes::from_static(b"ijkl"));
        buf.mark_failed("missing middle".into());
        let mut reader = buf.open_reader();
        reader.segment = Some(Segment {
            prefix: 4,
            start: 8,
            time: Duration::from_secs(10),
        });
        let mut data = [0; 8];
        reader.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"abcdijkl");
        assert_eq!(reader.stream_position().unwrap(), 8);
        assert_eq!(reader.seek(SeekFrom::End(-5)).unwrap(), 3);
        reader.read_exact(&mut data[..3]).unwrap();
        assert_eq!(&data[..3], b"dij");
    }
}
