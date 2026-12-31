use super::{has_stream_header, parse_content_range_total, valid_range};
use anyhow::{Result, anyhow, ensure};
use bytes::Bytes;
use reqwest::{Client, StatusCode};
use std::time::Duration;
use tokio::time::timeout;

pub(super) const MAX_SIZE: u64 = 30 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(8);
const PRODUCER: &str =
    "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
pub(super) const IOS: &str =
    "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X)";

pub(super) struct MediaRequest<'a> {
    pub client: &'a Client,
    pub url: &'a str,
    pub total: Option<u64>,
}

impl MediaRequest<'_> {
    // Keep validated bytes when a partial response breaks. A resumed request must
    // start exactly where the previous response stopped and describe the same file.
    async fn receive(
        &self,
        start: u64,
        end: u64,
        mut progress: impl FnMut(&[u8]),
        split: bool,
    ) -> Result<(Bytes, Option<u64>, Option<reqwest::Response>)> {
        let mut data = Vec::new();
        let mut total = self.total.filter(|n| *n > 0);
        let mut reason = String::from("no response");
        let mut whole = false;
        for (attempt, ua) in [IOS, PRODUCER, crate::extractor::DESKTOP_BROWSER_UA]
            .into_iter()
            .enumerate()
        {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            let offset = start + data.len() as u64;
            let last = total.map_or(end, |n| end.min(n - 1));
            ensure!(offset <= last, "Invalid range bounds");
            let req = self
                .client
                .get(self.url)
                // Override the shared client's 60s total limit for linear responses.
                // Header and body reads still have independent idle deadlines.
                .timeout(Duration::from_secs(3600))
                .header("Range", format!("bytes={offset}-{last}"))
                .header("User-Agent", ua)
                .header("Accept-Encoding", "identity");
            let mut response = match timeout(IDLE, req.send()).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    reason = e.without_url().to_string();
                    continue;
                }
                Err(_) => {
                    reason = "headers timeout".into();
                    continue;
                }
            };
            let status = response.status();
            if status != StatusCode::PARTIAL_CONTENT && status != StatusCode::OK {
                reason = format!("HTTP {status}");
                continue;
            }
            if let Some(mime) = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
            {
                let mime = mime.to_ascii_lowercase();
                ensure!(
                    !mime.starts_with("text/") && !mime.contains("json") && !mime.contains("xml"),
                    "Non-media response"
                );
            }
            let len = response.content_length();
            let expected = if status == StatusCode::OK {
                ensure!(offset == 0, "Server ignored nonzero range");
                let size = len
                    .or(total)
                    .ok_or_else(|| anyhow!("Unbounded full response"))?;
                ensure!(
                    size > 0 && size <= MAX_SIZE && total.is_none_or(|n| n == size),
                    "Invalid full response length"
                );
                total = Some(size);
                whole = true;
                size
            } else {
                let cr = response
                    .headers()
                    .get("content-range")
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or("");
                ensure!(valid_range(cr, offset, last), "Invalid Content-Range");
                if let Some(size) = parse_content_range_total(cr) {
                    ensure!(total.is_none_or(|n| n == size), "Stream size changed");
                    total = Some(size);
                }
                total.map_or(last + 1, |n| n.min(last + 1)) - offset
            };
            ensure!(
                expected <= MAX_SIZE && len.is_none_or(|n| n == expected),
                "Unexpected response length"
            );
            let target = data.len() + expected as usize;
            loop {
                match timeout(IDLE, response.chunk()).await {
                    Ok(Ok(Some(part))) => {
                        ensure!(data.len() + part.len() <= target, "Oversized chunk");
                        data.extend_from_slice(&part);
                        progress(&data);
                        if whole && split && data.len() as u64 > end && data.len() < target {
                            return Ok((Bytes::from(data), total, Some(response)));
                        }
                    }
                    Ok(Ok(None)) if data.len() == target => {
                        return Ok((Bytes::from(data), total, None));
                    }
                    Ok(Ok(None)) => {
                        reason = "Truncated range".into();
                        break;
                    }
                    Ok(Err(e)) => {
                        reason = e.without_url().to_string();
                        break;
                    }
                    Err(_) => {
                        reason = "Chunk idle timeout".into();
                        break;
                    }
                }
            }
            if whole || data.len() == target {
                data.clear();
                whole = false;
            }
        }
        Err(anyhow!("Chunk {start}-{end} failed: {reason}"))
    }

    pub async fn range(
        &self,
        start: u64,
        end: u64,
        progress: impl FnMut(&[u8]),
    ) -> Result<(Bytes, Option<u64>)> {
        let (body, size, _) = self.receive(start, end, progress, false).await?;
        Ok((body, size))
    }

    // Share a constrained link with the playing stream. Only fetch the
    // initialization data for an optional quality switch.
    pub async fn probe(&self) -> Result<(Bytes, Option<u64>, Option<reqwest::Response>)> {
        self.receive(0, 4095, |_| {}, true).await
    }

    pub async fn head(&self) -> Result<(Bytes, Option<u64>, Option<reqwest::Response>)> {
        self.receive(0, 32767, |_| {}, true).await
    }

    pub async fn full(&self) -> Result<Bytes> {
        let mut out = Vec::new();
        let mut total = self.total.filter(|n| *n > 0);
        loop {
            let start = out.len() as u64;
            let req = MediaRequest {
                client: self.client,
                url: self.url,
                total,
            };
            let (part, size) = req.range(start, start + 256 * 1024 - 1, |_| {}).await?;
            let n = size.ok_or_else(|| anyhow!("Unknown stream length"))?;
            ensure!(
                n <= MAX_SIZE && start + part.len() as u64 <= n,
                "Invalid media size"
            );
            if start == 0 {
                ensure!(has_stream_header(&part), "Unrecognized audio header");
            }
            out.extend_from_slice(&part);
            if out.len() as u64 == n {
                return Ok(Bytes::from(out));
            }
            total = Some(n);
        }
    }
}

// A server that returned 200 cannot be assumed to support seeking. Keep its
// original body alive and publish complete slots in order, including the final short one.
pub(super) async fn linear_tail(
    mut response: reqwest::Response,
    buf: &super::ProgressiveStreamBuffer,
    start: u64,
) -> Result<()> {
    let total = buf.total_size();
    let mut received = start;
    let mut index = 1;
    let mut pending = bytes::BytesMut::new();
    while let Some(part) = timeout(IDLE, response.chunk())
        .await
        .map_err(|_| anyhow!("Linear stream idle timeout"))?
        .map_err(|e| e.without_url())?
    {
        received += part.len() as u64;
        ensure!(received <= total, "Oversized stream");
        pending.extend_from_slice(&part);
        while pending.len() > super::SLOT as usize
            || (pending.len() == super::SLOT as usize && received < total)
        {
            buf.push_chunk(index, pending.split_to(super::SLOT as usize).freeze());
            index += 1;
        }
    }
    ensure!(
        received == total && !pending.is_empty(),
        "Incomplete stream"
    );
    buf.push_chunk(index, pending.freeze());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn serve() -> (TcpListener, String, Client) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/audio", l.local_addr().unwrap());
        (l, url, Client::builder().no_proxy().build().unwrap())
    }

    async fn accept(l: &TcpListener, expected: &str) -> TcpStream {
        let (mut s, _) = timeout(Duration::from_secs(5), l.accept())
            .await
            .unwrap()
            .unwrap();
        let mut buf = [0; 4096];
        let mut len = 0;
        while !buf[..len].ends_with(b"\r\n\r\n") {
            let n = s.read(&mut buf[len..]).await.unwrap();
            assert!(n > 0);
            len += n;
        }
        let req = String::from_utf8_lossy(&buf[..len]).to_lowercase();
        assert!(
            req.contains(&format!("range: bytes={expected}\r\n")),
            "{req}"
        );
        s
    }

    async fn reply(l: &TcpListener, range: &str, status: &str, data: &[u8]) {
        let mut s = accept(l, range).await;
        let h = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            data.len()
        );
        s.write_all(h.as_bytes()).await.unwrap();
        s.write_all(data).await.unwrap();
    }

    const HEAD: &[u8] = b"\0\0\0\x10ftypM4A test";
    #[tokio::test]
    async fn ignored_range_starts_before_server_finishes() {
        let (listener, url, client) = serve().await;
        let (resume, paused) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut socket = accept(&listener, "0-32767").await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 65539\r\n\r\n")
                .await
                .unwrap();
            let mut head = vec![0; 32768];
            head[..16].copy_from_slice(HEAD);
            socket.write_all(&head).await.unwrap();
            paused.await.unwrap();
            socket.write_all(&vec![42; 32771]).await.unwrap();
        });
        let req = MediaRequest {
            client: &client,
            url: &url,
            total: None,
        };
        let (head, total, body) = timeout(Duration::from_secs(2), req.head())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(head.len(), 32768);
        assert_eq!(total, Some(65539));
        let buf = super::super::ProgressiveStreamBuffer::new(
            &[(0, 32767), (32768, 49151), (49152, 65535), (65536, 65538)],
            65539,
        );
        buf.push_chunk(0, head);
        resume.send(()).unwrap();
        linear_tail(body.unwrap(), &buf, 32768).await.unwrap();
        server.await.unwrap();
        let full = buf.assemble_if_complete().unwrap();
        assert_eq!(full.len(), 65539);
        assert!(full[32768..].iter().all(|b| *b == 42));
    }

    #[tokio::test]
    async fn full_response_is_used_once_when_range_is_ignored() {
        let (l, url, client) = serve().await;
        let server = tokio::spawn(async move {
            reply(&l, "0-15", "200 OK", HEAD).await;
        });
        let req = MediaRequest {
            client: &client,
            url: &url,
            total: Some(16),
        };
        assert_eq!(req.full().await.unwrap().as_ref(), HEAD);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn forbidden_retry_cannot_become_audio() {
        let (l, url, client) = serve().await;
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                reply(&l, "0-15", "403 Forbidden", b"<html>denied</html>").await;
            }
        });
        let req = MediaRequest {
            client: &client,
            url: &url,
            total: Some(16),
        };
        assert!(req.full().await.unwrap_err().to_string().contains("403"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_html_wrong_offset_changed_total_and_ignored_tail() {
        for (status, range, start, data) in [
            ("200 OK", "0-15", 0, &b"<html>bad</html>"[..]),
            (
                "206 Partial Content\r\nContent-Range: bytes 0-7/16",
                "8-15",
                8,
                &HEAD[..8],
            ),
            (
                "206 Partial Content\r\nContent-Range: bytes 8-15/17",
                "8-15",
                8,
                &HEAD[..8],
            ),
            ("200 OK", "8-15", 8, HEAD),
            (
                "206 Partial Content\r\nContent-Range: bytes 8-15/16",
                "8-15",
                8,
                &HEAD[..7],
            ),
        ] {
            let (l, url, client) = serve().await;
            let server = tokio::spawn(async move {
                reply(&l, range, status, data).await;
            });
            let req = MediaRequest {
                client: &client,
                url: &url,
                total: Some(16),
            };
            if start == 0 {
                assert!(req.full().await.is_err());
            } else {
                assert!(
                    req.range(start, 15, |_| panic!("invalid data published"))
                        .await
                        .is_err()
                );
            }
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn disconnect_before_headers_then_expired_range_recovers() {
        let (l, url, client) = serve().await;
        let server = tokio::spawn(async move {
            drop(accept(&l, "8-15").await);
            reply(&l, "8-15", "410 Gone", b"expired!").await;
            reply(
                &l,
                "8-15",
                "206 Partial Content\r\nContent-Range: bytes 8-15/16",
                &HEAD[8..],
            )
            .await;
        });
        let req = MediaRequest {
            client: &client,
            url: &url,
            total: Some(16),
        };
        let (bytes, _) = req
            .range(8, 15, |part| assert!(HEAD[8..].starts_with(part)))
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), &HEAD[8..]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn broken_connection_resumes_at_next_byte() {
        let (l, url, client) = serve().await;
        let server = tokio::spawn(async move {
            let mut s = accept(&l, "0-15").await;
            s.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-15/16\r\nContent-Length: 16\r\n\r\n").await.unwrap();
            s.write_all(&HEAD[..8]).await.unwrap();
            s.shutdown().await.unwrap();
            reply(
                &l,
                "8-15",
                "206 Partial Content\r\nContent-Range: bytes 8-15/16",
                &HEAD[8..],
            )
            .await;
        });
        let req = MediaRequest {
            client: &client,
            url: &url,
            total: Some(16),
        };
        assert_eq!(req.full().await.unwrap().as_ref(), HEAD);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn sustained_progress_survives_old_eighteen_second_limit() {
        let (l, url, client) = serve().await;
        let server = tokio::spawn(async move {
            let mut s = accept(&l, "32768-557055").await;
            s.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 32768-557055/900000\r\nContent-Length: 524288\r\n\r\n").await.unwrap();
            for i in 0..4 {
                tokio::time::sleep(Duration::from_millis(4750)).await;
                s.write_all(&vec![i; 131072]).await.unwrap();
            }
        });
        let req = MediaRequest {
            client: &client,
            url: &url,
            total: Some(900000),
        };
        let (body, _) = req.range(32768, 557055, |_| {}).await.unwrap();
        assert_eq!(body.len(), 524288);
        assert_eq!(body[524287], 3);
        server.await.unwrap();
    }
}
