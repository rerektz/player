mod media;
mod pcm;
mod segment;
use media::MediaRequest;

const OPEN_LIMIT: u64 = 60;
const SLOT: u64 = 16 * 1024;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};
use tokio::sync::{RwLock, mpsc, oneshot};

use crate::dsp::{DspFilterSource, DspSettings, FadeHandle};
use crate::downloader::DownloadManager;
use crate::storage::StorageManager;
use crate::{resolve_app_data_dir, AudioDeviceInfo, PlayerPhase, PlayerStateUpdate, ResolvedStream, TrackInfo, YtMusicExtractor};

pub trait SeekableRead: std::io::Read + std::io::Seek + Send + Sync {}
impl<T: std::io::Read + std::io::Seek + Send + Sync> SeekableRead for T {}

pub type BoxedAudioReader = Box<dyn SeekableRead>;

/// Sanitized startup-latency log (4A). Enabled only with RMUSIC_LATENCY_LOG=1;
/// logs video_id + phase + elapsed ms, never URLs/tokens.
fn latency_log(video_id: &str, phase: &str, started: std::time::Instant) {
    if std::env::var_os("RMUSIC_LATENCY_LOG").is_some() {
        eprintln!("[latency] {video_id} {phase}={}ms", started.elapsed().as_millis());
    }
}

#[cfg(windows)]
fn available_space(dir: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: the UTF-16 path is terminated and free stays writable throughout the call.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(unix)]
fn available_space(dir: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs initializes the output on success only.
    let v = unsafe {
        if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 { return None; }
        stats.assume_init()
    };
    Some((v.f_bavail as u64).saturating_mul(v.f_frsize as u64))
}

fn stream_budget(max_mb: u64, available: Option<u64>) -> u64 {
    let limit = max_mb.max(50).saturating_mul(1024 * 1024);
    available.map_or(limit, |free| limit.min(free.saturating_sub(256 * 1024 * 1024) / 4))
}

/// Writes stream cache to disk and prunes oldest files if total exceeds `max_cache_mb`.
fn write_and_enforce_stream_cache(
    cache_dir: &std::path::Path,
    cache_file: &std::path::Path,
    bytes: &[u8],
    max_mb: u64,
) {
    let _ = std::fs::create_dir_all(cache_dir);
    let budget = stream_budget(max_mb, available_space(cache_dir));
    if bytes.len() as u64 > budget {
        prune_dir_lru(cache_dir, budget.max(1));
        return;
    }
    // Two plays of the same ID must never share a writable temporary file.
    static CACHE_WRITE_ID: AtomicU64 = AtomicU64::new(0);
    let temp_file = cache_file.with_extension(format!("{}.{}.part",
        std::process::id(), CACHE_WRITE_ID.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&temp_file, bytes).is_ok() {
        if std::fs::rename(&temp_file, cache_file).is_err() {
            let _ = std::fs::remove_file(&temp_file);
        }
    } else {
        let _ = std::fs::remove_file(&temp_file);
    }
    prune_dir_lru(cache_dir, budget);
}

pub fn prune_dir_lru(dir: &std::path::Path, max_bytes: u64) {
    if max_bytes == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::path::PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "bin") && path.is_file() {
            if let Ok(m) = path.metadata() {
                let sz = m.len();
                total += sz;
                let modified = m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                files.push((path, sz, modified));
            }
        }
    }
    if total > max_bytes {
        files.sort_by_key(|f| f.2);
        for (p, sz, _) in files {
            if total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total = total.saturating_sub(sz);
            }
        }
    }
}

struct StartupReserve {
    prefix: usize,
    seconds: f64,
    bytes_per_sec: f64,
    last: std::time::Instant,
}

impl StartupReserve {
    // Download the predicted shortfall before starting. Leave a margin for
    // request latency, variable bitrate and the last incomplete slot.
    fn progress(&self, ready: u64, total: u64) -> u8 {
        let consumption = total as f64 / self.seconds;
        if self.bytes_per_sec >= consumption * 0.9 || ready >= total {
            return 0;
        }
        let target = total as f64 - self.bytes_per_sec * (self.seconds - 1.5).max(0.0) * 0.92;
        if ready as f64 >= target { return 0; }
        (ready as f64 * 100.0 / target).clamp(1.0, 99.0) as u8
    }
}

struct ProgressiveState {
    reserve: Option<StartupReserve>,
    fast_start: Option<(std::time::Instant, u64)>,
    total_size: u64,
    chunk_offsets: Vec<u64>,
    chunk_ends: Vec<u64>,
    chunks: Vec<Option<Bytes>>,
    delivered: usize,
    claimed: Vec<bool>,
    wanted_idx: usize,
    resume_idx: usize,
    waiting: bool,
    linear: bool,
    refill_slots: usize,
    upgrade_ready: bool,
    alternative: Option<(ResolvedStream, Bytes, bool, Duration)>,
    finished: bool,
    failed: Option<String>,
}

/// Thread-safe seekable progressive stream buffer: lets Symphonia start decoding Chunk 0 (32 KB)
/// while demand-first range workers stream remaining chunks centered on the reader's position.
#[derive(Clone)]
pub struct ProgressiveStreamBuffer {
    inner: Arc<(Mutex<ProgressiveState>, Condvar)>,
    cancel: Arc<tokio::sync::Notify>,
    activate: Arc<tokio::sync::Notify>,
    clock: Arc<pcm::Clock>,
}

impl ProgressiveStreamBuffer {
    pub fn new(chunk_ranges: &[(u64, u64)], total_size: u64) -> Self {
        let count = chunk_ranges.len();
        let state = ProgressiveState {
            reserve: None,
            fast_start: None,
            total_size,
            chunk_offsets: chunk_ranges.iter().map(|(s, _)| *s).collect(),
            chunk_ends: chunk_ranges.iter().map(|(_, e)| *e).collect(),
            chunks: vec![None; count],
            delivered: 0,
            claimed: vec![false; count],
            wanted_idx: 0,
            resume_idx: 0,
            waiting: false,
            linear: false,
            refill_slots: 1,
            upgrade_ready: false,
            alternative: None,
            finished: false,
            failed: None,
        };
        Self {
            inner: Arc::new((Mutex::new(state), Condvar::new())),
            cancel: Arc::new(tokio::sync::Notify::new()),
            activate: Arc::new(tokio::sync::Notify::new()),
            clock: Arc::default(),
        }
    }

    pub fn push_chunk(&self, idx: usize, data: Bytes) {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if idx < g.chunks.len() && g.failed.is_none() {
            if g.chunks[idx].is_none() {
                g.delivered += 1;
            }
            g.chunks[idx] = Some(data);
            // Publish completion before waking the decoder on the last slot.
            g.finished = g.delivered == g.chunks.len();
            g.claimed[idx] = true;
            let progress = self.clock.reserve.load(Ordering::Acquire);
            if progress != 0 && idx > 0 {
                // A decoder can request the file tail first to read metadata.
                // Only the gap-free prefix counts towards startup.
                let mut prefix = g.reserve.as_ref().map_or(0, |plan| plan.prefix);
                while prefix < g.chunks.len() && g.chunks[prefix].is_some() {
                    prefix += 1;
                }
                let ready = if prefix == 0 { 0 } else { g.chunk_ends[prefix - 1] + 1 };
                let len = g.chunk_ends[idx] + 1 - g.chunk_offsets[idx];
                let total = g.total_size;
                if let Some(plan) = &mut g.reserve {
                    plan.prefix = prefix;
                    let now = std::time::Instant::now();
                    let elapsed = now.duration_since(plan.last).as_secs_f64().max(0.001);
                    plan.last = now;
                    // Smooth transfer times so a single burst cannot empty the reserve.
                    plan.bytes_per_sec = 1.0 / (0.5 / plan.bytes_per_sec + 0.5 * elapsed / len as f64);
                    let next = plan.progress(ready, total);
                    // A concurrent seek or "play now" must never re-enter buffering.
                    let _ = self.clock.reserve.compare_exchange(progress, next, Ordering::AcqRel, Ordering::Acquire);
                }
            }
        }
        cvar.notify_all();
    }

    /// Demand-first claim: picks the first unclaimed missing chunk at or after `wanted_idx`,
    /// wrapping to earlier chunks only when everything ahead of the reader is already claimed/loaded.
    pub fn claim_next_chunk(&self) -> Option<(usize, u64, u64)> {
        self.claim_batch(1)
    }

    fn claim_batch(&self, slots: usize) -> Option<(usize, u64, u64)> {
        let mut g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.failed.is_some() || g.finished {
            return None;
        }
        let len = g.chunks.len();
        if len == 0 {
            return None;
        }
        let start = g.wanted_idx.min(len - 1);
        for offset in 0..len {
            let idx = (start + offset) % len;
            if g.chunks[idx].is_none() && !g.claimed[idx] {
                g.claimed[idx] = true;
                let mut last = idx;
                while last + 1 < len && last + 1 < idx + slots
                    && g.chunk_ends[last] + 1 - g.chunk_offsets[last] == SLOT
                    && g.chunks[last + 1].is_none() && !g.claimed[last + 1] {
                    last += 1;
                    g.claimed[last] = true;
                }
                return Some((idx, g.chunk_offsets[idx], g.chunk_ends[last]));
            }
        }
        None
    }

    // A fast first range can be followed immediately by a handoff to mobile
    // data. Spend at most 250 ms of that burst on a contiguous audio reserve.
    // Called on the decoder worker, never on the mixer or command loop.
    fn prime_fast_start(&self) {
        let (lock, wake) = &*self.inner;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some((until, target)) = state.fast_start.take() else { return };
        let mut prefix = 0;
        while !state.finished && state.failed.is_none() {
            while prefix < state.chunks.len() && state.chunks[prefix].is_some() {
                if state.chunk_ends[prefix] + 1 >= target { return; }
                prefix += 1;
            }
            let Some(left) = until.checked_duration_since(std::time::Instant::now()) else { break };
            state = wake.wait_timeout(state, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    fn forward_start(&self, seeking: bool) -> bool {
        let g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        !g.finished && (!seeking || g.linear)
            && g.chunks.first().and_then(Option::as_deref).is_some_and(front_loaded_mp4)
    }

    #[cfg(test)]
    fn waiting(&self) -> bool {
        let g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        g.waiting && g.failed.is_none() && !g.finished
    }

    fn quality_ready(&self, upgrading: bool) -> bool {
        let g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        let hungry = self.clock.starving.load(Ordering::Acquire);
        g.failed.is_none() && !self.clock.stopped.load(Ordering::Acquire)
            && (if upgrading { g.upgrade_ready && !hungry && !g.waiting && !g.finished } else {
                hungry && (g.waiting || self.clock.reserve.load(Ordering::Acquire) != 0) && !g.finished
            })
            && g.alternative.as_ref().is_some_and(|(m, _, higher, _)| *higher == upgrading && !m.is_expired())
    }

    async fn decoded_for_cache(&self) -> bool {
        tokio::select! {
            biased;
            _ = self.cancel.notified() => false,
            _ = self.clock.decoded.notified() => !self.is_failed() && self.is_finished(),
        }
    }

    fn take_alternative(&self) -> Option<(ResolvedStream, Bytes, bool, Duration)> {
        let mut g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        let allow_upgrade = g.upgrade_ready && !g.waiting && !g.finished && g.failed.is_none()
            && !self.clock.starving.load(Ordering::Acquire);
        g.alternative.take().filter(|(meta, _, higher, _)| !meta.is_expired() && (!higher || allow_upgrade))
    }

    pub fn mark_finished(&self) {
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.finished = true;
        self.clock.reserve.store(0, Ordering::Release);
        cvar.notify_all();
    }

    fn abort(&self, reason: String) {
        self.clock.stopped.store(true, Ordering::Release);
        self.mark_failed(reason);
    }

    pub fn mark_failed(&self, err: String) {
        self.clock.reserve.store(0, Ordering::Release);
        let (lock, cvar) = &*self.inner;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if g.failed.is_none() {
            self.cancel.notify_one();
            g.failed = Some(err);
        }
        cvar.notify_all();
    }

    pub fn is_failed(&self) -> bool {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner()).failed.is_some()
    }

    pub fn failed_error(&self) -> Option<String> {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner()).failed.clone()
    }

    // On a resumed stream the sink can legitimately drain before a
    // background download has filled the omitted prefix for disk caching.
    fn playback_complete(&self) -> bool {
        let g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        g.finished || (g.resume_idx > 0 && g.resume_idx < g.chunks.len()
            && g.chunks[g.resume_idx..].iter().all(Option::is_some))
    }

    pub fn is_finished(&self) -> bool {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner()).finished
    }

    pub fn total_size(&self) -> u64 {
        self.inner.0.lock().unwrap_or_else(|e| e.into_inner()).total_size
    }

    pub fn assemble_if_complete(&self) -> Option<Bytes> {
        let g = self.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.chunks.is_empty() || g.chunks.iter().any(|c| c.is_none()) {
            return None;
        }
        let mut out = Vec::with_capacity(g.total_size as usize);
        for chunk in &g.chunks {
            if let Some(b) = chunk {
                out.extend_from_slice(b);
            }
        }
        Some(Bytes::from(out))
    }

    pub fn open_reader(&self) -> ProgressiveReader {
        ProgressiveReader {
            buf: self.clone(),
            pos: 0,
            segment: None,
        }
    }
}

#[derive(Clone)]
pub struct ProgressiveReader {
    buf: ProgressiveStreamBuffer,
    pos: u64,
    segment: Option<segment::Segment>,
}

impl Read for ProgressiveReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let (pos, out) = match self.segment {
            Some(s) if self.pos < s.prefix => {
                let limit = out.len().min((s.prefix - self.pos) as usize);
                (self.pos, &mut out[..limit])
            }
            Some(s) => (self.pos + (s.start - s.prefix), out),
            None => (self.pos, out),
        };
        let mut deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut refill = false;
        let refill_end = std::time::Instant::now() + Duration::from_secs(9);
        let (lock, cvar) = &*self.buf.inner;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if self.buf.clock.stopped.load(Ordering::Acquire) {
                return Err(std::io::Error::other("Playback request superseded"));
            }
            if pos >= g.total_size {
                return Ok(0);
            }
            let idx = g.chunk_ends.partition_point(|end| *end < pos);
            if idx >= g.chunk_offsets.len() || pos < g.chunk_offsets[idx] {
                return Ok(0);
            };
            // Only rebuffer after a real shortage. Avoid a rapid start/stop cycle
            // when the only available encoding exceeds the measured throughput.
            if g.chunks[idx].is_none() && self.buf.clock.micros.load(Ordering::Relaxed) > 0 {
                refill = true;
            }
            let end = (idx + g.refill_slots).min(g.chunks.len());
            let hold = refill && g.failed.is_none() && !g.finished
                && std::time::Instant::now() < refill_end
                && g.chunks[idx..end].iter().any(Option::is_none);
            if let Some(chunk) = g.chunks[idx].as_ref().filter(|_| !hold) {
                let local_off = (pos - g.chunk_offsets[idx]) as usize;
                if local_off >= chunk.len() {
                    return Ok(0);
                }
                let avail = chunk.len() - local_off;
                let n = out.len().min(avail);
                out[..n].copy_from_slice(&chunk[local_off..local_off + n]);
                self.pos += n as u64;
                return Ok(n);
            }
            if let Some(ref err) = g.failed {
                return Err(std::io::Error::other(err.clone()));
            }
            if g.finished {
                return Ok(0);
            }
            // Tell demand-first workers to prioritize this chunk (and forward) on start/seek.
            g.wanted_idx = idx;
            g.waiting = true;
            // Allow one bounded range fetch plus time for refreshing an expired URL.
            let before = g.delivered;
            let until = if hold && g.chunks[idx].is_some() { deadline.min(refill_end) } else { deadline };
            let (next_g, _) = cvar.wait_timeout(g, until.saturating_duration_since(std::time::Instant::now())).unwrap_or_else(|e| e.into_inner());
            g = next_g;
            g.waiting = false;
            if g.linear && g.delivered > before {
                deadline = std::time::Instant::now() + Duration::from_secs(30);
            }
            if std::time::Instant::now() >= deadline && g.chunks[idx].is_none() && g.failed.is_none() && !g.finished {
                // Propagate the stall to the buffer state so QueryStatus reports Error,
                // not an endless "Buffering" lie (C04/C05).
                drop(g);
                self.buf.mark_failed("Progressive stream chunk timeout".to_string());
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Progressive stream chunk timeout",
                ));
            }
        }
    }
}

impl Seek for ProgressiveReader {
    fn seek(&mut self, style: SeekFrom) -> std::io::Result<u64> {
        let total = self.buf.total_size() - self.segment.map_or(0, |s| s.start - s.prefix);
        let next_pos = match style {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => total.checked_add_signed(d),
        };
        let Some(p) = next_pos else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid seek offset"));
        };
        self.pos = p.min(total);
        Ok(self.pos)
    }
}

// A seekable MP4 may store its moov atom after the audio payload.
fn front_loaded_mp4(mut data: &[u8]) -> bool {
    // Follow top-level box boundaries only. An embedded "moov" inside mdat
    // cannot be used to initialize a forward-only decoder.
    while data.len() >= 8 {
        let size = u32::from_be_bytes(data[..4].try_into().unwrap());
        if &data[4..8] == b"moov" { return size == 1 || size >= 8; }
        if matches!(&data[4..8], b"mdat" | b"moof") { return false; }
        let size = match size {
            1 if data.len() >= 16 => u64::from_be_bytes(data[8..16].try_into().unwrap()),
            other => other as u64,
        };
        if size < 8 || size > data.len() as u64 { return false; }
        data = &data[size as usize..];
    }
    false
}

fn has_stream_header(data: &[u8]) -> bool {
    data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
        || matches!(data.get(4..8), Some(b"ftyp" | b"moov" | b"styp" | b"free"))
            && u32::from_be_bytes(data[..4].try_into().unwrap()) >= 8
}

// Batch about one second of audio on slow links. Re-estimate on every request.
// One worker prioritizes decoder demand and publishes individual slots as they arrive.
fn refill_slots(bytes: usize, elapsed: Duration, bitrate: u32) -> usize {
    if bitrate == 0 || bytes as f64 * 8.0 >= elapsed.as_secs_f64() * bitrate as f64 * 0.9 {
        return 1;
    }
    (3 * bitrate as usize).div_ceil(8 * SLOT as usize).clamp(1, 6)
}

fn transfer_slots(bytes: usize, elapsed: Duration, bitrate: u32) -> usize {
    let rate = bytes as f64 / elapsed.as_secs_f64().max(0.001);
    let audio = bitrate.max(64_000) as f64 / 8.0;
    if rate < audio * 1.5 {
        1
    } else if rate >= audio * 3.0 {
        // Amortize the round trip while the connection is fast. The reader
        // still receives each 16 KiB slot before the range finishes.
        ((rate * 0.65 / SLOT as f64) as usize).clamp(8, 16)
    } else {
        ((rate * 0.65 / SLOT as f64) as usize).clamp(1, 16)
    }
}

// Require sustained spare throughput above a 256 kbps stream before upgrading.
fn stable_headroom(previous: Duration, bytes: usize, elapsed: Duration, starving: bool) -> Duration {
    if !starving && bytes as f64 >= elapsed.as_secs_f64() * 64_000.0 {
        previous + elapsed
    } else {
        Duration::ZERO
    }
}

// A large range selected on fast Wi-Fi can take tens of seconds to finish
// after a network change. Count playable slots while the same request runs.
#[derive(Default)]
struct TransferPace {
    deficit_secs: f64,
    stable: Duration,
}

impl TransferPace {
    fn sample(&mut self, elapsed: Duration, bytes: usize, bitrate: u32, starving: bool) -> bool {
        self.stable = stable_headroom(self.stable, bytes, elapsed, starving);
        if bitrate <= 64_000 { return false; }
        let received_secs = bytes as f64 * 8.0 / bitrate as f64;
        // Never bank credit from a previous fast burst. Allow for a partly
        // received 16 KiB slot and brief pauses between requests.
        self.deficit_secs = (self.deficit_secs + elapsed.as_secs_f64() - received_secs).clamp(0.0, 4.0);
        self.deficit_secs >= if starving { 1.9 } else { 2.9 }
    }
}

async fn monitor_transfer(
    buf: &ProgressiveStreamBuffer,
    bitrate: u32,
    upgrading: bool,
    probe: &tokio::sync::Notify,
    download: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    let mut pace = TransferPace::default();
    let mut last = std::time::Instant::now();
    let mut delivered = buf.inner.0.lock().unwrap_or_else(|e| e.into_inner()).delivered;
    tokio::pin!(download);
    loop {
        tokio::select! {
            biased;
            result = &mut download => return result,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        let now = std::time::Instant::now();
        let mut g = buf.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = g.delivered.saturating_sub(delivered) * SLOT as usize;
        let hungry = buf.clock.starving.load(Ordering::Acquire);
        let behind = pace.sample(now.duration_since(last), bytes, bitrate, hungry);
        last = now;
        delivered = g.delivered;
        g.upgrade_ready = upgrading && pace.stable >= Duration::from_secs(8);
        if !g.finished && g.failed.is_none() && g.alternative.is_none()
            && (g.upgrade_ready || (!upgrading && behind)) {
            // A retry must see a fresh slow sample, never an old permit.
            probe.notify_waiters();
        }
    }
}

fn valid_range(header: &str, start: u64, end: u64) -> bool {
    let Some((range, total)) = header.strip_prefix("bytes ").and_then(|v| v.split_once('/')) else {
        return false;
    };
    let last = match total.parse::<u64>() {
        Ok(size) if size > start => end.min(size - 1),
        _ if total == "*" => end,
        _ => return false,
    };
    range == format!("{start}-{last}")
}

/// Parse the whole-size field from a `Content-Range: bytes X-Y/Z` header.
fn parse_content_range_total(cr: &str) -> Option<u64> {
    cr.rfind('/')
        .and_then(|i| cr[i + 1..].trim().parse().ok())
}

/// 2. `Preloader`: Pre-resolves the stream URL and pre-buffers the next song in queue.
const MAX_PREFETCHED_PROGRESSIVE: usize = 2;

fn push_prefetched_progressive(
    queue: &mut std::collections::VecDeque<(String, ProgressiveStreamBuffer, ResolvedStream)>,
    video_id: String,
    buf: ProgressiveStreamBuffer,
    meta: ResolvedStream,
) {
    queue.retain(|(id, old_buf, _)| {
        if id == &video_id {
            old_buf.abort("Prefetch replaced".to_string());
            false
        } else {
            true
        }
    });
    while queue.len() >= MAX_PREFETCHED_PROGRESSIVE {
        if let Some((_, evicted_buf, _)) = queue.pop_front() {
            evicted_buf.abort("Prefetch evicted".to_string());
        }
    }
    queue.push_back((video_id, buf, meta));
}

#[derive(Clone)]
pub struct Preloader {
    cache_settings: Option<StorageManager>,
    extractor: YtMusicExtractor,
    prefetched_progressive: Arc<Mutex<std::collections::VecDeque<(String, ProgressiveStreamBuffer, ResolvedStream)>>>,
    queue: Arc<RwLock<crate::queue::PlayQueue>>,
}

impl Preloader {
    pub fn new(extractor: YtMusicExtractor) -> Self {
        Self {
            extractor,
            cache_settings: None,
            prefetched_progressive: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            queue: Arc::new(RwLock::new(crate::queue::PlayQueue::from_ids(Vec::new()))),
        }
    }

    pub async fn set_queue(&self, video_ids: Vec<String>) {
        *self.queue.write().await = crate::queue::PlayQueue::from_ids(video_ids);
    }

    pub async fn next_after(&self, current_video_id: &str) -> Option<String> {
        self.next_n_after(current_video_id, 1).await.pop()
    }

    /// Up to `n` upcoming track ids after `current_video_id` (in queue order).
    pub async fn next_n_after(&self, current_video_id: &str, n: usize) -> Vec<String> {
        let q = self.queue.read().await;
        let Some(mut entry) = q.current().filter(|&e| q.video_id(e) == Some(current_video_id))
            .or_else(|| q.entry_for_video(current_video_id)) else { return Vec::new() };
        let mut upcoming = Vec::new();
        for _ in 0..n.min(q.len().saturating_sub(1)) {
            let Some(next) = q.peek_next(entry) else { break };
            if next == entry { break; }
            let Some(video) = q.video_id(next) else { break };
            upcoming.push(video.to_owned());
            entry = next;
        }
        upcoming
    }

    /// Pre-resolve URL immediately when queue updates or track starts so URL lookup is 0ms.
    pub async fn preresolve_url(&self, video_id: &str) -> Result<ResolvedStream> {
        self.extractor.extract_stream_url(video_id, false, None).await
    }

    // Full fallback shares the same strict status, range and size checks as playback.
    pub async fn open_stream(&self, video_id: &str) -> Result<(Bytes, ResolvedStream)> {
        let mut meta = self.extractor.extract_stream_url(video_id, false, None).await?;
        let bytes = MediaRequest {
            client: self.extractor.http_client(),
            url: &meta.url,
            total: meta.content_length,
        }.full().await?;
        meta.content_length = Some(bytes.len() as u64);
        Ok((bytes, meta))
    }

    pub async fn prefetch_next_chunk(&self, next_video_id: &str) -> Result<ResolvedStream> {
        let cache_dir = resolve_app_data_dir().join("stream_cache");
        let cache_file = cache_dir.join(format!("{}.bin", crate::downloader::sanitize_video_id(next_video_id)));
        if cache_file.exists() && std::fs::metadata(&cache_file).map(|m| m.len() > 32 * 1024).unwrap_or(false) {
            if let Some(cached) = self.extractor.get_cached_stream_url(next_video_id).await {
                if !cached.is_expired() {
                    return Ok(cached);
                }
            }
            return self.extractor.extract_stream_url(next_video_id, false, None).await;
        }
        {
            let mut q = self.prefetched_progressive.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = q.iter().position(|(id, _, _)| id == next_video_id) {
                let (_, buf, meta) = &q[pos];
                if !buf.is_failed() && !meta.is_expired() {
                    return Ok(meta.clone());
                }
                if let Some((_, stale_buf, _)) = q.remove(pos) {
                    stale_buf.abort("Prefetch expired".to_string());
                }
            }
        }
        let (prog, meta) = self.open_progressive_stream(next_video_id, false, true, None, 0.0).await?;
        let mut q = self.prefetched_progressive.lock().unwrap_or_else(|e| e.into_inner());
        push_prefetched_progressive(&mut q, next_video_id.to_string(), prog, meta.clone());
        Ok(meta)
    }

    async fn open_progressive_stream(
        &self, video_id: &str, saver: bool, prefetch: bool, prepared: Option<(ResolvedStream, Bytes, Duration)>,
        start_secs: f32,
    ) -> Result<(ProgressiveStreamBuffer, ResolvedStream)> {
        let started = std::time::Instant::now();
        let client = self.extractor.http_client();
        let mut quality = saver.then_some("saver");
        let (mut meta, prepared_head) = match prepared {
            Some((meta, bytes, elapsed)) => (meta, Some((bytes, elapsed))),
            None => (self.extractor.extract_stream_url(video_id, saver, quality).await?, None),
        };
        latency_log(video_id, "resolve", started);
        let mut transfer_start = std::time::Instant::now();
        let first = |m: &ResolvedStream| {
            let url = m.url.clone();
            let total = m.content_length;
            async move {
                let req = MediaRequest { client, url: &url, total };
                let (data, size, body) = req.head().await?;
                anyhow::ensure!(has_stream_header(&data), "Invalid stream header");
                Ok::<_, anyhow::Error>((data, size, body))
            }
        };
        let initial = match prepared_head {
            Some((bytes, elapsed)) => {
                transfer_start = transfer_start.checked_sub(elapsed).unwrap_or(transfer_start);
                Ok((bytes, meta.content_length, None))
            }
            None => first(&meta).await,
        };
        let (head, size, linear) = match initial {
            Ok(result) => result,
            Err(err) if !prefetch => {
                if std::env::var_os("RMUSIC_LATENCY_LOG").is_some() {
                    eprintln!("[stream] {video_id} first range failed: {err}, retrying saver");
                }
                self.extractor.invalidate_stream_cache(video_id).await;
                quality = Some("saver");
                meta = self.extractor.extract_stream_url(video_id, true, quality).await?;
                transfer_start = std::time::Instant::now();
                first(&meta).await?
            }
            Err(err) => return Err(err),
        };
        latency_log(video_id, "chunk0", started);
        let total = size.context("Unknown media size")?;
        anyhow::ensure!(total <= media::MAX_SIZE && head.len() as u64 <= total, "Invalid stream size");
        meta.content_length = Some(total);
        let mut slots = if saver || quality.is_some() { 1 } else {
            transfer_slots(head.len(), transfer_start.elapsed(), meta.bitrate)
        };
        let resume_at = if linear.is_none() && start_secs > 0.0 {
            segment::locate(&head, total, Duration::try_from_secs_f32(start_secs)?)
                .map_or(0, |fragment| fragment.start)
        } else { 0 };
        let mut ranges = vec![(0, head.len() as u64 - 1)];
        let mut cursor = head.len() as u64;
        while cursor < total {
            // Avoid spending a slow first request on the previous fragment.
            let boundary = if cursor < resume_at { resume_at } else { total };
            let next = (cursor + SLOT).min(boundary);
            ranges.push((cursor, next - 1));
            cursor = next;
        }
        anyhow::ensure!(!prefetch || linear.is_none(), "Linear stream needs active playback");
        let head_size = head.len() as u64;
        let buf = ProgressiveStreamBuffer::new(&ranges, total);
        let initial_refill = refill_slots(head.len(), transfer_start.elapsed(), meta.bitrate);
        let cold_start = !prefetch && !saver && quality.is_none() && start_secs == 0.0;
        {
            let mut state = buf.inner.0.lock().unwrap_or_else(|e| e.into_inner());
            state.linear = linear.is_some();
            // The first range can take seconds to arrive after a downgrade.
            // Prioritize the resume fragment before spawning the worker.
            state.wanted_idx = state.chunk_ends.partition_point(|end| *end < resume_at);
            state.refill_slots = initial_refill;
            let seconds = if meta.duration_secs > 0 { meta.duration_secs as f64 }
                else { total as f64 * 8.0 / meta.bitrate.max(1) as f64 };
            let plan = StartupReserve {
                prefix: 1,
                seconds,
                bytes_per_sec: head_size as f64 / transfer_start.elapsed().as_secs_f64().max(0.001),
                last: std::time::Instant::now(),
            };
            let progress = plan.progress(head_size, total);
            if cold_start && progress == 0 && plan.bytes_per_sec >= 200_000.0 && seconds >= 30.0 {
                let target = (12.0 * total as f64 / seconds) as u64;
                if head_size < target {
                    state.fast_start = Some((plan.last + Duration::from_millis(250), target));
                }
            }
            if progress != 0 {
                buf.clock.reserve.store(progress, Ordering::Release);
                state.reserve = Some(plan);
            }
        }
        buf.push_chunk(0, head);
        if !prefetch {
            buf.activate.notify_one();
        }
        let cache_settings = self.cache_settings.clone();
        let bg = buf.clone();
        let extractor = self.extractor.clone();
        let mut stream = meta.clone();
        tokio::spawn(async move {
            // Prepare a replacement without stopping playback or splicing encodings.
            // The ticker only commits a downgrade if the audio device runs dry.
            let probe = tokio::sync::Notify::new();
            let upgrading = quality.is_some();
            let prepare = || async {
                let preference = if upgrading { None } else { Some("saver") };
                let mut candidate = extractor.extract_stream_url(&stream.video_id, true, preference).await?;
                let better = if upgrading { candidate.bitrate > stream.bitrate }
                    else { candidate.bitrate > 0 && candidate.bitrate < stream.bitrate };
                if better && candidate.itag != stream.itag {
                    let req = MediaRequest { client: extractor.http_client(), url: &candidate.url, total: candidate.content_length };
                    let requested = std::time::Instant::now();
                    let (head, size, body) = req.probe().await?;
                    if body.is_none() && has_stream_header(&head)
                        && size.is_some_and(|n| n <= media::MAX_SIZE && n > head.len() as u64) {
                        candidate.content_length = size;
                        bg.inner.0.lock().unwrap_or_else(|e| e.into_inner()).alternative = Some((candidate, head, upgrading, requested.elapsed()));
                    }
                }
                Ok::<(), anyhow::Error>(())
            };
            let alternative = async {
                probe.notified().await;
                if prepare().await.is_err() {
                    // Changing networks can interrupt the probe itself. Retry
                    // once, only if the new connection still warrants it.
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    probe.notified().await;
                    let _ = prepare().await;
                }
            };
            let download = async {
                if let Some(body) = linear {
                    return media::linear_tail(body, &bg, head_size).await;
                }
                while let Some((idx, start, end)) = bg.claim_batch(slots) {
                    let mut offset = start;
                    let mut next_idx = idx;
                    for attempt in 0..2 {
                        let before = std::time::Instant::now();
                        let from = offset;
                        let req = MediaRequest { client: extractor.http_client(), url: &stream.url, total: Some(total) };
                        let result = req.range(from, end, |data| {
                            // Do not release the final slot until the complete response validates.
                            while offset + SLOT <= end && offset + SLOT <= from + data.len() as u64 {
                                let i = (offset - from) as usize;
                                bg.push_chunk(next_idx, Bytes::copy_from_slice(&data[i..i + SLOT as usize]));
                                offset += SLOT;
                                next_idx += 1;
                            }
                        }).await;
                        match result {
                            Ok((bytes, _)) => {
                                let elapsed = before.elapsed();
                                slots = transfer_slots(bytes.len(), elapsed, stream.bitrate);
                                bg.inner.0.lock().unwrap_or_else(|e| e.into_inner()).refill_slots =
                                    refill_slots(bytes.len(), elapsed, stream.bitrate);
                                bg.push_chunk(next_idx, bytes.slice((offset - from) as usize..));
                                break;
                            }
                            Err(_) if attempt == 0 => {
                                extractor.invalidate_stream_cache(&stream.video_id).await;
                                let fresh = extractor.extract_stream_url(&stream.video_id, true, quality).await?;
                                anyhow::ensure!(same_representation(stream.itag, total, &fresh), "Stream encoding changed");
                                stream.url = fresh.url;
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                Ok::<(), anyhow::Error>(())
            };
            let result = tokio::select! {
                biased;
                _ = bg.cancel.notified() => return,
                result = async {
                    // Waiting for a prefetched song to be selected is not network time.
                    tokio::time::timeout(Duration::from_secs(600), bg.activate.notified()).await?;
                    if let Some(plan) = &mut bg.inner.0.lock().unwrap_or_else(|e| e.into_inner()).reserve {
                        plan.last = std::time::Instant::now();
                    }
                    // A slow first range can be server latency. Confirm the
                    // shortfall on the active tail before competing for bandwidth.
                    let monitored = monitor_transfer(&bg, stream.bitrate, upgrading, &probe, download);
                    tokio::pin!(monitored);
                    tokio::select! {
                        result = &mut monitored => result,
                        _ = alternative => monitored.await,
                    }
                } => result,
            };
            let (finished, error) = tail_final_state(bg.failed_error(), result.err().map(|e| e.to_string()));
            if !finished {
                bg.mark_failed(error.unwrap_or_else(|| "Stream interrupted".into()));
                return;
            }
            bg.mark_finished();
            // An emergency quality override must not replace the preferred cache entry.
            if quality.is_some() || bg.is_failed() { return; }
            if !bg.decoded_for_cache().await { return; }
            if let Some(bytes) = bg.assemble_if_complete().filter(|b| b.len() as u64 == total) {
                let dir = resolve_app_data_dir().join("stream_cache");
                let path = dir.join(format!("{}.bin", crate::downloader::sanitize_video_id(&stream.video_id)));
                let limit = match cache_settings {
                    Some(storage) => storage.get_settings().await.max_cache_mb,
                    None => 250,
                };
                tokio::task::spawn_blocking(move || write_and_enforce_stream_cache(&dir, &path, &bytes, limit));
            }
        });
        Ok((buf, meta))
    }

    pub fn take_prefetched_progressive(
        &self,
        video_id: &str,
    ) -> Option<(ProgressiveStreamBuffer, ResolvedStream)> {
        let mut q = self.prefetched_progressive.lock().unwrap_or_else(|e| e.into_inner());
        let pos = q.iter().position(|(id, _, _)| id == video_id)?;
        let (_, buf, meta) = q.remove(pos)?;
        if buf.is_failed() || meta.is_expired() {
            buf.abort("Prefetch expired".to_string());
            return None;
        }
        buf.activate.notify_one();
        Some((buf, meta))
    }
}

fn resolve_empty_sink_phase(
    prog: Option<(bool, bool, Option<String>)>,
    last_phase_error: Option<String>,
) -> (PlayerPhase, Option<String>) {
    match prog {
        Some((true, _, failed_err)) => (PlayerPhase::Error, failed_err.or(last_phase_error)),
        Some((_, false, _)) => (
            PlayerPhase::Error,
            last_phase_error.or_else(|| Some("Stream terputus sebelum selesai".to_string())),
        ),
        Some((_, true, _)) | None if last_phase_error.is_some() => (PlayerPhase::Error, last_phase_error),
        _ => (PlayerPhase::Ended, None),
    }
}

fn media_decoder<R: SeekableRead + Clone + 'static>(
    reader: R, len: u64, hint: &str, forward: bool,
) -> Result<Decoder<R>> {
    let build = |seekable: bool, use_hint: bool| {
        let mut builder = Decoder::builder().with_data(reader.clone()).with_gapless(true);
        if len > 0 { builder = builder.with_byte_len(len); }
        // with_byte_len implicitly turns seeking on. Set the final mode last.
        builder = builder.with_seekable(seekable);
        if use_hint {
            if hint == "m4a" || hint.contains("mp4") || hint.contains("aac") {
                builder = builder.with_hint("m4a").with_mime_type("audio/mp4");
            } else if hint.contains("webm") {
                builder = builder.with_hint("webm").with_mime_type("audio/webm");
            }
        }
        builder.build()
    };
    build(!forward, true)
        .or_else(|_| build(!forward, false))
        .or_else(|_| build(forward, true))
        .or_else(|_| Decoder::new(reader))
        .context("Unable to decode audio")
}

fn progressive_decoder(
    buf: &ProgressiveStreamBuffer, hint: &str, pos: Duration,
) -> Result<Decoder<ProgressiveReader>> {
    let mut reader = buf.open_reader();
    let mut len = buf.total_size();
    let mut offset = pos;
    {
        let mut g = buf.inner.0.lock().unwrap_or_else(|e| e.into_inner());
        g.resume_idx = 0;
        if !pos.is_zero() && !g.finished && !g.linear {
            if let Some(segment) = g.chunks.first().and_then(Option::as_deref)
                .and_then(|head| segment::locate(head, len, pos)) {
                offset -= segment.time;
                len -= segment.start - segment.prefix;
                g.wanted_idx = g.chunk_ends.partition_point(|end| *end < segment.start);
                g.resume_idx = g.wanted_idx;
                reader.segment = Some(segment);
            }
        }
    }
    // With a segment index the decoder sees the initialization data followed
    // by the target fragment. Its local clock starts at that fragment.
    let forward = reader.segment.is_some() || buf.forward_start(!pos.is_zero());
    let mut source = media_decoder(reader, len, hint, forward)?;
    if !offset.is_zero() {
        rodio::Source::try_seek(&mut source, offset).map_err(|err| anyhow!("Initial seek failed: {err}"))?;
    }
    Ok(source)
}

type DecodedAudio = (Box<dyn rodio::Source + Send>, Option<u64>);

fn playback_source<R: SeekableRead + Clone + 'static>(
    reader_src: R, actual_len: u64, hint: String, progressive: Option<ProgressiveStreamBuffer>, start_secs: f32,
) -> Result<DecodedAudio> {
    if let Some(buf) = progressive {
        let pos = Duration::try_from_secs_f32(start_secs)?;
        let source = progressive_decoder(&buf, &hint, pos)?;
        if pos.is_zero() { buf.prime_fast_start(); }
        let duration = rodio::Source::total_duration(&source).map(|d| d.as_secs()).filter(|&s| s > 0);
        let audio = pcm::Pcm::with_seek(source, buf, pos, move |input, pos, buf| {
            *input = progressive_decoder(buf, &hint, pos)?;
            Ok(())
        })?;
        return Ok((Box::new(audio), duration));
    }

    let mut source = media_decoder(reader_src, actual_len, &hint, false)?;
    seek_before_playback(&mut source, start_secs)?;
    let duration = rodio::Source::total_duration(&source).map(|d| d.as_secs()).filter(|&s| s > 0);
    Ok((Box::new(source), duration))
}

fn seek_before_playback(source: &mut impl rodio::Source, start_secs: f32) -> Result<()> {
    if start_secs > 0.0 {
        let offset = Duration::try_from_secs_f32(start_secs)?;
        source.try_seek(offset).map_err(|err| anyhow!("Initial seek failed: {err}"))?;
    }
    Ok(())
}

enum AudioCommand {
    Stop,
    Play {
        bytes: Bytes,
        mime_hint: String,
        generation: u64,
        track_id: String,
        start_secs: f32,
        fallback_duration_secs: u32,
        reply: oneshot::Sender<Result<Option<u64>>>,
    },
    PlayProgressive {
        decoded: Result<DecodedAudio>,
        buffer: ProgressiveStreamBuffer,
        mime_hint: String,
        generation: u64,
        track_id: String,
        start_secs: f32,
        fallback_duration_secs: u32,
        reply: oneshot::Sender<Result<Option<u64>>>,
    },
    PlayLocal {
        path: std::path::PathBuf,
        generation: u64,
        track_id: String,
        start_secs: f32,
        fallback_duration_secs: u32,
        reply: oneshot::Sender<Result<Option<u64>>>,
    },
    ReplayCurrent {
        reply: oneshot::Sender<Result<Option<u64>>>,
    },
    TogglePause {
        reply: oneshot::Sender<bool>,
    },
    Seek {
        generation: u64,
        seconds: f32,
        reply: oneshot::Sender<Result<()>>,
    },
    SetVolume {
        volume: f32,
    },
    GetVolume {
        reply: oneshot::Sender<f32>,
    },
    SetSpeed {
        speed: f32,
    },
    QueryStatus {
        reply: oneshot::Sender<(f32, bool, bool, Option<String>, u32, PlayerPhase, Option<String>)>,
    },
    SetDevice {
        device_name: String,
        reply: oneshot::Sender<Result<()>>,
    },
}

/// Final settlement of a tail fetch: claim finished ONLY when no task failed and
/// the buffer never failed. Any failure must surface as Error, never as a clean
/// end (C02: join results were discarded and mark_finished always ran).
/// A refreshed URL may only continue an in-flight partial buffer when it is the
/// same representation (etag/itag + total size when both known). Mixing bytes
/// from a different encoding corrupts the stream, so callers must reopen instead.
fn same_representation(expected_itag: u32, expected_len: u64, refreshed: &ResolvedStream) -> bool {
    if expected_itag != 0 && refreshed.itag != 0 && refreshed.itag != expected_itag {
        return false;
    }
    if expected_len > 0 {
        if let Some(len) = refreshed.content_length {
            if len != expected_len {
                return false;
            }
        }
    }
    true
}

fn tail_final_state(buf_failed: Option<String>, task_failed: Option<String>) -> (bool, Option<String>) {
    let err = task_failed.or(buf_failed);
    if let Some(e) = err {
        (false, Some(e))
    } else {
        (true, None)
    }
}

/// 3. `StreamPlayer`: Dedicated non-blocking audio thread managed via `tokio::sync::mpsc` channels.
pub struct StreamPlayer {
    extractor: YtMusicExtractor,
    preloader: Preloader,
    storage: StorageManager,
    downloader: DownloadManager,
    cmd_tx: mpsc::UnboundedSender<AudioCommand>,
    current_stream: Arc<RwLock<Option<ResolvedStream>>>,
    is_buffering: Arc<AtomicBool>,
    play_generation: Arc<AtomicU64>,
    changes: tokio::sync::watch::Sender<u64>,
    ready_generation: Arc<AtomicU64>,
    offline_only: Arc<AtomicBool>,
    network_prefetch: Arc<AtomicBool>,
    prefetch_triggered_for: Arc<RwLock<std::collections::HashSet<String>>>,
    active_progressive: Arc<Mutex<Option<ProgressiveStreamBuffer>>>,
    dsp_settings: Arc<Mutex<DspSettings>>,
    recovery_active: Arc<AtomicBool>,
    stable_since: Mutex<Option<std::time::Instant>>,
    recovery_budget: Arc<Mutex<std::collections::HashMap<String, u32>>>,
    /// Shared with prefetch so duplicate tracks, repeat and shuffle use the same order.
    play_queue: Arc<RwLock<crate::queue::PlayQueue>>,
}

impl StreamPlayer {
    pub fn new() -> Result<Self> {
        let extractor = YtMusicExtractor::new()?;
        let mut preloader = Preloader::new(extractor.clone());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<AudioCommand>();
        let app_dir = resolve_app_data_dir();
        let stream_cache_dir = app_dir.join("stream_cache");
        let storage = StorageManager::new(app_dir);
        preloader.cache_settings = Some(storage.clone());
        let max_mb = storage.get_settings_sync().map(|s| s.max_cache_mb).unwrap_or(250);
        // Large caches must not block creation of the mixer or first paint.
        let _ = std::thread::Builder::new().name("cache-maintenance".into()).spawn(move || {
            for dir in [stream_cache_dir, std::env::temp_dir().join("rmusic_stream_cache")] {
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        if entry.path().extension().is_some_and(|ext| ext == "part")
                            && entry.metadata().and_then(|m| m.modified()).ok()
                                .and_then(|time| time.elapsed().ok()).is_some_and(|age| age.as_secs() > 3600)
                        {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                    prune_dir_lru(&dir, stream_budget(max_mb, available_space(&dir)).max(1));
                }
            }
        });
        let downloader = DownloadManager::new(extractor.clone(), storage.clone());
        let initial_settings = storage.get_settings_sync().unwrap_or_default();
        let dsp_settings = Arc::new(Mutex::new(DspSettings {
            bass_db: initial_settings.eq_bass_db,
            mid_db: initial_settings.eq_mid_db,
            treble_db: initial_settings.eq_treble_db,
            normalize: initial_settings.audio_normalization,
            crossfade_seconds: initial_settings.crossfade_seconds as f32,
            ..DspSettings::default()
        }));
        let dsp_for_thread = dsp_settings.clone();
        let play_generation = Arc::new(AtomicU64::new(0));
        let gen_for_thread = play_generation.clone();
        std::thread::Builder::new()
            .name("rmusic-stream-player".into())
            .spawn(move || {
                let open_sink_robust = || -> Option<MixerDeviceSink> {
                    if let Ok(mut h) = DeviceSinkBuilder::open_default_sink() {
                        h.log_on_drop(false);
                        return Some(h);
                    }
                    use rodio::cpal::traits::HostTrait;
                    let host = rodio::cpal::default_host();
                    if let Ok(mut devices) = host.output_devices() {
                        while let Some(dev) = devices.next() {
                            if let Ok(builder) = DeviceSinkBuilder::from_device(dev) {
                                if let Ok(mut h) = builder.open_stream() {
                                    h.log_on_drop(false);
                                    return Some(h);
                                }
                            }
                        }
                    }
                    None
                };

                let mut _sink_handle = open_sink_robust();
                let mut active_player: Option<Player> = _sink_handle
                    .as_ref()
                    .map(|h| Player::connect_new(&h.mixer()));
                let mut active_fade_handle: Option<FadeHandle> = None;
                let mut fading_players: Vec<(Player, FadeHandle)> = Vec::new();
                let mut current_speed: f32 = 1.0;
                let mut current_volume: f32 = 1.0;
                let mut active_track_id: Option<String> = None;
                let mut active_duration_secs: u32 = 0;
                let mut last_stream_data: Option<(Bytes, String, Option<u64>)> = None;
                let mut last_progressive_data: Option<(ProgressiveStreamBuffer, String)> = None;
                let mut last_local_path: Option<std::path::PathBuf> = None;
                let mut last_phase_error: Option<String> = None;
                let mut last_good_pos: f32 = 0.0;

                fn run_reader_playback(
                    active_player: &mut Option<Player>,
                    active_fade_handle: &mut Option<FadeHandle>,
                    fading_players: &mut Vec<(Player, FadeHandle)>,
                    sink_handle: &mut Option<MixerDeviceSink>,
                    open_sink_robust: &dyn Fn() -> Option<MixerDeviceSink>,
                    dsp_ref: Arc<Mutex<DspSettings>>,
                    decode: impl FnOnce() -> Result<DecodedAudio>,
                    speed: f32,
                    volume: f32,
                ) -> Result<Option<u64>> {
                    if sink_handle.is_none() {
                        *sink_handle = open_sink_robust();
                    }
                    let Some(sink) = sink_handle.as_ref() else {
                        return Err(anyhow!("No audio output device available"));
                    };

                    let decode_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let (source, probed_dur) = decode()?;

                        // Smooth crossfade: trigger fade-out on previous active player and retain in mixer
                        if let Some(old_p) = active_player.take() {
                            if !old_p.empty() && !old_p.is_paused() {
                                if let Some(h) = active_fade_handle.take() {
                                    h.trigger_fade_out();
                                    // Keep at most one fading source during rapid skips.
                                    for (older, _) in fading_players.drain(..) { older.stop(); }
                                    fading_players.push((old_p, h));
                                } else {
                                    old_p.clear();
                                }
                            } else {
                                old_p.clear();
                            }
                        }

                        let new_p = Player::connect_new(&sink.mixer());
                        let filtered = DspFilterSource::new(source, dsp_ref);
                        let fade_h = filtered.fade_handle();
                        new_p.append(filtered);
                        new_p.set_volume(volume);
                        new_p.set_speed(speed);
                        new_p.play();

                        *active_player = Some(new_p);
                        *active_fade_handle = Some(fade_h);

                        Ok::<Option<u64>, anyhow::Error>(probed_dur)
                    }));

                    match decode_res {
                        Ok(Ok(dur)) => Ok(dur),
                        Ok(Err(e)) => {
                            *active_player = None;
                            *active_fade_handle = None;
                            *sink_handle = None;
                            Err(anyhow!("Decode error: {e}"))
                        }
                        Err(payload) => {
                            *active_player = None;
                            *active_fade_handle = None;
                            *sink_handle = None;
                            let msg = payload.downcast_ref::<&str>().map(|s| s.to_string())
                                .or_else(|| payload.downcast_ref::<String>().cloned())
                                .unwrap_or_else(|| "Decoder panicked internally".to_string());
                            Err(anyhow!("Decoder panic: {msg}"))
                        }
                    }
                }

                let run_file_playback = |active_player: &mut Option<Player>,
                                         active_fade_handle: &mut Option<FadeHandle>,
                                         fading_players: &mut Vec<(Player, FadeHandle)>,
                                         sink_handle: &mut Option<MixerDeviceSink>,
                                         path: &std::path::Path,
                                         speed: f32,
                                         start_secs: f32,
                                         volume: f32| -> Result<Option<u64>> {
                    if sink_handle.is_none() {
                        *sink_handle = open_sink_robust();
                    }
                    let Some(sink) = sink_handle.as_ref() else {
                        return Err(anyhow!("No audio output device available"));
                    };

                    let dsp_ref = dsp_for_thread.clone();
                    let path_buf = path.to_path_buf();
                    let decode_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let file = std::fs::File::open(&path_buf)?;
                        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                        let ext = path_buf.extension().and_then(|e| e.to_str()).unwrap_or("m4a").to_lowercase();
                        let hint = if ext == "bin" {
                            let mut header = [0u8; 12];
                            if let Ok(mut f) = std::fs::File::open(&path_buf) {
                                use std::io::Read;
                                let _ = f.read_exact(&mut header);
                            }
                            if header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
                                "webm"
                            } else {
                                "m4a"
                            }
                        } else {
                            ext.as_str()
                        };
                        let reader = std::io::BufReader::with_capacity(64 * 1024, file);
                        let mut source = match Decoder::builder()
                            .with_data(reader)
                            .with_hint(hint)
                            .with_seekable(true)
                            .with_byte_len(len)
                            .build()
                        {
                            Ok(s) => s,
                            Err(_) => {
                                let f2 = std::fs::File::open(&path_buf)?;
                                Decoder::new(std::io::BufReader::with_capacity(64 * 1024, f2))?
                            }
                        };
                        seek_before_playback(&mut source, start_secs)?;
                        let probed_dur = rodio::Source::total_duration(&source)
                            .map(|d| d.as_secs())
                            .filter(|&s| s > 0);

                        // Smooth crossfade: trigger fade-out on previous active player and retain in mixer
                        if let Some(old_p) = active_player.take() {
                            if !old_p.empty() && !old_p.is_paused() {
                                if let Some(h) = active_fade_handle.take() {
                                    h.trigger_fade_out();
                                    // Keep at most one fading source during rapid skips.
                                    for (older, _) in fading_players.drain(..) { older.stop(); }
                                    fading_players.push((old_p, h));
                                } else {
                                    old_p.clear();
                                }
                            } else {
                                old_p.clear();
                            }
                        }

                        let new_p = Player::connect_new(&sink.mixer());
                        let filtered = DspFilterSource::new(source, dsp_ref);
                        let fade_h = filtered.fade_handle();
                        new_p.append(filtered);
                        new_p.set_volume(volume);
                        new_p.set_speed(speed);
                        new_p.play();

                        *active_player = Some(new_p);
                        *active_fade_handle = Some(fade_h);

                        Ok::<Option<u64>, anyhow::Error>(probed_dur)
                    }));

                    match decode_res {
                        Ok(Ok(dur)) => Ok(dur),
                        Ok(Err(e)) => {
                            *active_player = None;
                            *active_fade_handle = None;
                            *sink_handle = None;
                            Err(anyhow!("File decode error: {e}"))
                        }
                        Err(_) => {
                            *active_player = None;
                            *active_fade_handle = None;
                            *sink_handle = None;
                            Err(anyhow!("File decoder panic"))
                        }
                    }
                };

                while let Some(cmd) = cmd_rx.blocking_recv() {
                    fading_players.retain(|(p, _)| !p.empty());
                    match cmd {
                        AudioCommand::Stop => {
                            for (p, _) in fading_players.drain(..) {
                                p.clear();
                            }
                            if let Some(p) = active_player.take() {
                                p.clear();
                            }
                            active_fade_handle = None;
                            last_progressive_data = None;
                            last_stream_data = None;
                            last_local_path = None;
                            active_track_id = None;
                            active_duration_secs = 0;
                            last_phase_error = None;
                            last_good_pos = 0.0;
                        }
                        AudioCommand::Play {
                            bytes,
                            mime_hint,
                            generation,
                            track_id,
                            start_secs,
                            fallback_duration_secs,
                            reply,
                        } => {
                            if gen_for_thread.load(Ordering::SeqCst) != generation {
                                let _ = reply.send(Err(anyhow!("Playback request superseded")));
                                continue;
                            }
                            let len = bytes.len() as u64;
                            let res = run_reader_playback(
                                &mut active_player,
                                &mut active_fade_handle,
                                &mut fading_players,
                                &mut _sink_handle,
                                &open_sink_robust,
                                dsp_for_thread.clone(),
                                || playback_source(std::io::Cursor::new(bytes.clone()), len, mime_hint.clone(), None, start_secs),
                                current_speed,
                                current_volume,
                            );
                            let res = match res {
                                Ok(probed_dur) => {
                                    if gen_for_thread.load(Ordering::SeqCst) != generation {
                                        if let Some(p) = active_player.take() {
                                            p.clear();
                                        }
                                        active_fade_handle = None;
                                        active_track_id = None;
                                        active_duration_secs = 0;
                                        Err(anyhow!("Playback request superseded"))
                                    } else {
                                        last_stream_data = Some((bytes, mime_hint, Some(len)));
                                        last_progressive_data = None;
                                        last_local_path = None;
                                        active_track_id = Some(track_id);
                                        last_phase_error = None;
                                        last_good_pos = start_secs;
                                        active_duration_secs = probed_dur
                                            .map(|d| d as u32)
                                            .filter(|&d| d > 0)
                                            .unwrap_or(fallback_duration_secs);
                                        Ok(probed_dur)
                                    }
                                }
                                Err(e) => {
                                    active_track_id = None;
                                    active_duration_secs = 0;
                                    last_phase_error = Some(e.to_string());
                                    Err(e)
                                }
                            };
                            let _ = reply.send(res);
                        }
                        AudioCommand::PlayProgressive {
                            decoded,
                            buffer,
                            mime_hint,
                            generation,
                            track_id,
                            start_secs,
                            fallback_duration_secs,
                            reply,
                        } => {
                            if gen_for_thread.load(Ordering::SeqCst) != generation {
                                let _ = reply.send(Err(anyhow!("Playback request superseded")));
                                continue;
                            }
                            let res = run_reader_playback(
                                &mut active_player,
                                &mut active_fade_handle,
                                &mut fading_players,
                                &mut _sink_handle,
                                &open_sink_robust,
                                dsp_for_thread.clone(),
                                || decoded,
                                current_speed,
                                current_volume,
                            );
                            let res = match res {
                                Ok(probed_dur) => {
                                    if gen_for_thread.load(Ordering::SeqCst) != generation {
                                        if let Some(p) = active_player.take() {
                                            p.clear();
                                        }
                                        active_fade_handle = None;
                                        active_track_id = None;
                                        active_duration_secs = 0;
                                        Err(anyhow!("Playback request superseded"))
                                    } else {
                                        last_progressive_data = Some((buffer, mime_hint));
                                        last_stream_data = None;
                                        last_local_path = None;
                                        active_track_id = Some(track_id);
                                        last_phase_error = None;
                                        last_good_pos = start_secs;
                                        active_duration_secs = probed_dur
                                            .map(|d| d as u32)
                                            .filter(|&d| d > 0)
                                            .unwrap_or(fallback_duration_secs);
                                        Ok(probed_dur)
                                    }
                                }
                                Err(e) => {
                                    active_track_id = None;
                                    active_duration_secs = 0;
                                    last_phase_error = Some(e.to_string());
                                    Err(e)
                                }
                            };
                            let _ = reply.send(res);
                        }
                        AudioCommand::PlayLocal {
                            path,
                            generation,
                            track_id,
                            start_secs,
                            fallback_duration_secs,
                            reply,
                        } => {
                            if gen_for_thread.load(Ordering::SeqCst) != generation {
                                let _ = reply.send(Err(anyhow!("Playback request superseded")));
                                continue;
                            }
                            let res = run_file_playback(&mut active_player, &mut active_fade_handle, &mut fading_players, &mut _sink_handle, &path, current_speed, start_secs, current_volume);
                            let res = match res {
                                Ok(probed_dur) => {
                                    if gen_for_thread.load(Ordering::SeqCst) != generation {
                                        if let Some(p) = active_player.take() {
                                            p.clear();
                                        }
                                        active_fade_handle = None;
                                        active_track_id = None;
                                        active_duration_secs = 0;
                                        Err(anyhow!("Playback request superseded"))
                                    } else {
                                        last_local_path = Some(path);
                                        last_stream_data = None;
                                        last_progressive_data = None;
                                        active_track_id = Some(track_id);
                                        last_phase_error = None;
                                        last_good_pos = start_secs;
                                        active_duration_secs = probed_dur
                                            .map(|d| d as u32)
                                            .filter(|&d| d > 0)
                                            .unwrap_or(fallback_duration_secs);
                                        Ok(probed_dur)
                                    }
                                }
                                Err(e) => {
                                    active_track_id = None;
                                    active_duration_secs = 0;
                                    last_phase_error = Some(e.to_string());
                                    Err(e)
                                }
                            };
                            let _ = reply.send(res);
                        }
                        AudioCommand::ReplayCurrent { reply } => {
                            if let Some(ref path) = last_local_path {
                                let res = run_file_playback(&mut active_player, &mut active_fade_handle, &mut fading_players, &mut _sink_handle, path, current_speed, 0.0, current_volume);
                                let _ = reply.send(res);
                            } else if let Some((ref buffer, ref hint)) = last_progressive_data {
                                let len = buffer.total_size();
                                let res = run_reader_playback(
                                    &mut active_player,
                                    &mut active_fade_handle,
                                    &mut fading_players,
                                    &mut _sink_handle,
                                    &open_sink_robust,
                                    dsp_for_thread.clone(),
                                    || playback_source(buffer.open_reader(), len, hint.clone(), Some(buffer.clone()), 0.0),
                                    current_speed,
                                    current_volume,
                                );
                                let _ = reply.send(res);
                            } else if let Some((ref bytes, ref hint, len)) = last_stream_data {
                                let actual_len = len.unwrap_or(bytes.len() as u64);
                                let res = run_reader_playback(
                                    &mut active_player,
                                    &mut active_fade_handle,
                                    &mut fading_players,
                                    &mut _sink_handle,
                                    &open_sink_robust,
                                    dsp_for_thread.clone(),
                                    || playback_source(std::io::Cursor::new(bytes.clone()), actual_len, hint.clone(), None, 0.0),
                                    current_speed,
                                    current_volume,
                                );
                                let _ = reply.send(res);
                            } else {
                                let _ = reply.send(Err(anyhow!("No active track to replay")));
                            }
                        }
                        AudioCommand::TogglePause { reply } => {
                            for (old, _) in fading_players.drain(..) { old.stop(); }
                            let playing = if let Some(ref p) = active_player {
                                if p.is_paused() {
                                    p.play();
                                    true
                                } else {
                                    p.pause();
                                    false
                                }
                            } else {
                                false
                            };
                            let _ = reply.send(playing);
                        }
                        AudioCommand::Seek { generation, seconds, reply } => {
                            if gen_for_thread.load(Ordering::SeqCst) != generation {
                                let _ = reply.send(Err(anyhow!("Playback request superseded")));
                                continue;
                            }
                            if let Some(ref p) = active_player {
                                let res = p
                                    .try_seek(Duration::from_secs_f32(seconds.max(0.0)))
                                    .map_err(|e| anyhow!("Seek failed: {e}"));
                                let _ = reply.send(res);
                            } else {
                                let _ = reply.send(Err(anyhow!("No audio player active")));
                            }
                        }
                        AudioCommand::SetVolume { volume } => {
                            current_volume = volume.clamp(0.0, 1.0);
                            if let Some(ref p) = active_player {
                                p.set_volume(current_volume);
                            }
                            for (p, _) in &fading_players {
                                p.set_volume(current_volume);
                            }
                        }
                        AudioCommand::GetVolume { reply } => {
                            let _ = reply.send(current_volume);
                        }
                        AudioCommand::SetSpeed { speed } => {
                            let s = speed.clamp(0.25, 3.0);
                            current_speed = s;
                            if let Some(ref p) = active_player {
                                p.set_speed(s);
                            }
                        }
                        AudioCommand::SetDevice { device_name, reply } => {
                            use rodio::cpal::traits::HostTrait;
                            use rodio::DeviceTrait;
                            let host = rodio::cpal::default_host();
                            let mut found = false;
                            if let Ok(devices) = host.output_devices() {
                                for d in devices {
                                    if let Ok(desc) = d.description() {
                                        if desc.name() == device_name {
                                            if let Ok(builder) = DeviceSinkBuilder::from_device(d) {
                                                if let Ok(mut h) = builder.open_stream() {
                                                    h.log_on_drop(false);
                                                    active_player = Some(Player::connect_new(&h.mixer()));
                                                    active_fade_handle = None;
                                                    fading_players.clear();
                                                    _sink_handle = Some(h);
                                                    found = true;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if found {
                                let _ = reply.send(Ok(()));
                            } else {
                                let _ = reply.send(Err(anyhow!("Device not found: {device_name}")));
                            }
                        }
                        AudioCommand::QueryStatus { reply } => {
                            let status = if let Some(ref p) = active_player {
                                let is_empty = p.empty();
                                let pos = if let Some((buf, _)) = &last_progressive_data {
                                    buf.clock.micros.load(Ordering::Relaxed) as f32 / 1_000_000.0
                                } else if is_empty { last_good_pos } else { p.get_pos().as_secs_f32() };
                                let (phase, error) = if is_empty {
                                    // Sink drained: a real clean end, or a mid-track failure that
                                    // ended decode. The buffer (when present) is the source of truth.
                                    let prog_state = last_progressive_data
                                        .as_ref()
                                        .map(|(b, _)| (b.is_failed(), b.playback_complete(), b.failed_error()));
                                    resolve_empty_sink_phase(prog_state, last_phase_error.clone())
                                } else if p.is_paused() {
                                    (PlayerPhase::Paused, None)
                                } else if last_progressive_data.as_ref().is_some_and(|(b, _)| b.clock.starving.load(Ordering::Acquire)) {
                                    (PlayerPhase::Buffering, None)
                                } else {
                                    last_good_pos = pos;
                                    (PlayerPhase::Playing, None)
                                };
                                (pos, phase == PlayerPhase::Playing, is_empty, active_track_id.clone(), active_duration_secs, phase, error)
                            } else {
                                // No active player: resolving (chunk0 still filling), failed, or idle.
                                let (phase, error) = match last_progressive_data.as_ref() {
                                    Some((b, _)) if b.is_failed() => {
                                        (PlayerPhase::Error, b.failed_error().or(last_phase_error.clone()))
                                    }
                                    Some(_) if last_phase_error.is_none() => {
                                        (PlayerPhase::Buffering, None)
                                    }
                                    _ if last_phase_error.is_some() => {
                                        (PlayerPhase::Error, last_phase_error.clone())
                                    }
                                    _ => (PlayerPhase::Idle, None),
                                };
                                let pos = if phase == PlayerPhase::Error { last_good_pos } else { 0.0 };
                                (pos, false, true, active_track_id.clone(), active_duration_secs, phase, error)
                            };
                            let _ = reply.send(status);
                        }
                    }
                }
            })?;

        // Background session auto-renewal: keeps Google YouTube Music cookies warm
        let ext_renew = extractor.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(20 * 60));
                loop {
                    interval.tick().await;
                    if ext_renew.get_auth_cookie().is_some() {
                        let _ = tokio::time::timeout(Duration::from_secs(30), ext_renew.renew_session()).await;
                    }
                }
            });
        } else {
            std::thread::Builder::new()
                .name("rmusic-session-renew".into())
                .spawn(move || {
                    if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                        rt.block_on(async move {
                            let mut interval = tokio::time::interval(Duration::from_secs(20 * 60));
                            loop {
                            interval.tick().await;
                            if ext_renew.get_auth_cookie().is_some() {
                                let _ = tokio::time::timeout(Duration::from_secs(30), ext_renew.renew_session()).await;
                            }
                            }
                        });
                    }
                })
                .ok();
        }

        Ok(Self {
            extractor,
            play_queue: preloader.queue.clone(),
            preloader,
            storage,
            downloader,
            cmd_tx,
            current_stream: Arc::new(RwLock::new(None)),
            is_buffering: Arc::new(AtomicBool::new(false)),
            play_generation,
            changes: tokio::sync::watch::channel(0).0,
            ready_generation: Arc::new(AtomicU64::new(0)),
            offline_only: Arc::new(AtomicBool::new(false)),
            network_prefetch: Arc::new(AtomicBool::new(true)),
            prefetch_triggered_for: Arc::new(RwLock::new(std::collections::HashSet::new())),
            active_progressive: Arc::new(Mutex::new(None)),
            dsp_settings,
            recovery_active: Arc::new(AtomicBool::new(false)),
            stable_since: Mutex::new(None),
            recovery_budget: Arc::new(Mutex::new(std::collections::HashMap::new())),
        })
    }

    pub fn get_dsp_settings(&self) -> DspSettings {
        *self.dsp_settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Publish one coherent snapshot without overwriting concurrent normalization or fade changes.
    pub async fn apply_equalizer(
        &self,
        shelves: [f32; 3],
        bands: Option<[f32; 10]>,
        preamp: Option<f32>,
        enabled: Option<bool>,
        auto_headroom: Option<bool>,
        crossfeed: Option<f32>,
        balance: Option<f32>,
    ) {
        let [b, m, t] = shelves.map(|v| v.clamp(-12.0, 12.0));
        let changed = {
            let mut s = self.dsp_settings.lock().unwrap_or_else(|e| e.into_inner());
            let changed = (s.bass_db, s.mid_db, s.treble_db) != (b, m, t);
            s.bass_db = b;
            s.mid_db = m;
            s.treble_db = t;
            if let Some(values) = bands { s.eq_bands = values.map(|v| v.clamp(-12.0, 12.0)); }
            if let Some(value) = preamp { s.preamp_db = value.clamp(-12.0, 12.0); }
            if let Some(value) = enabled { s.eq_enabled = value; }
            if let Some(value) = auto_headroom { s.auto_headroom = value; }
            if let Some(value) = crossfeed { s.crossfeed = value.clamp(0.0, 1.0); }
            if let Some(value) = balance { s.balance = value.clamp(-1.0, 1.0); }
            changed
        };
        if changed {
            self.storage.update_eq_shelves(b, m, t).await;
        }
    }

    // The settings command owns persistence. A second asynchronous full-settings
    // write could undo an unrelated change made just after the DSP update.
    pub fn set_audio_normalization(&self, enabled: bool) {
        self.dsp_settings.lock().unwrap_or_else(|e| e.into_inner()).normalize = enabled;
    }

    pub fn set_crossfade(&self, seconds: f32) {
        self.dsp_settings.lock().unwrap_or_else(|e| e.into_inner()).crossfade_seconds =
            seconds.clamp(0.0, 15.0);
    }

    pub fn get_audio_devices(&self) -> Vec<AudioDeviceInfo> {
        use rodio::cpal::traits::HostTrait;
        use rodio::DeviceTrait;
        let host = rodio::cpal::default_host();
        let default_name = host.default_output_device().and_then(|d| d.description().ok()).map(|desc| desc.name().to_string());
        let mut result = Vec::new();
        if let Ok(devices) = host.output_devices() {
            for d in devices {
                if let Ok(desc) = d.description() {
                    let d_name = desc.name().to_string();
                    let is_default = default_name.as_ref().map(|n| n == &d_name).unwrap_or(false);
                    if !result.iter().any(|existing: &AudioDeviceInfo| existing.name == d_name) {
                        result.push(AudioDeviceInfo {
                            name: d_name,
                            is_default,
                        });
                    }
                }
            }
        }
        result
    }

    pub async fn set_audio_device(&self, device_name: &str) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx.send(AudioCommand::SetDevice {
            device_name: device_name.to_string(),
            reply: tx,
        }).map_err(|_| anyhow!("Audio thread terminated"))?;
        rx.await.context("Audio thread dropped reply")?
    }

    pub fn extractor(&self) -> &YtMusicExtractor {
        &self.extractor
    }

    pub fn preloader(&self) -> &Preloader {
        &self.preloader
    }

    pub fn storage(&self) -> &StorageManager {
        &self.storage
    }

    pub fn downloader(&self) -> &DownloadManager {
        &self.downloader
    }

    pub async fn current_stream(&self) -> Option<ResolvedStream> {
        self.current_stream.read().await.clone()
    }

    pub async fn fade_out_and_pause(&self, duration_secs: f32) {
        // Restore volume after stopping, otherwise the next play is silent
        // (audio thread keeps current_volume = 0 from the fade).
        let (tx, rx) = oneshot::channel();
        let _ = self.cmd_tx.send(AudioCommand::GetVolume { reply: tx });
        let restore = rx.await.unwrap_or(0.0);
        let steps = 20;
        let sleep_step = Duration::from_secs_f32(duration_secs.max(0.5) / steps as f32);
        for i in (0..=steps).rev() {
            let vol = restore * i as f32 / steps as f32;
            let _ = self.cmd_tx.send(AudioCommand::SetVolume { volume: vol });
            tokio::time::sleep(sleep_step).await;
        }
        let _ = self.cmd_tx.send(AudioCommand::Stop);
        self.cmd_tx.send(AudioCommand::SetVolume { volume: restore }).ok();
    }

    #[inline]
    fn is_stale(&self, generation: u64) -> bool {
        self.play_generation.load(Ordering::SeqCst) != generation
    }

    fn begin_request(&self) -> u64 {
        let generation = self.play_generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.changes.send_if_modified(|current| {
            if *current >= generation { return false; }
            *current = generation;
            true
        });
        generation
    }

    async fn open_until_cancelled(&self, id: &str, generation: u64, recovering: bool, start_secs: f32) -> Result<ResolvedStream> {
        let mut changes = self.changes.subscribe();
        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }
        tokio::select! {
            biased;
            _ = changes.changed() => Err(anyhow!("Playback request superseded")),
            result = self.open_track(id, generation, recovering, start_secs) => result,
        }
    }

    pub async fn stop(&self) {
        self.begin_request();
        if let Some(prev) = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner()).take() {
            prev.abort("Playback stopped".to_string());
        }
        self.is_buffering.store(false, Ordering::SeqCst);
        *self.current_stream.write().await = None;
        let _ = self.cmd_tx.send(AudioCommand::Stop);
    }

    /// Pre-resolve stream URL for `video_id` into the in-memory cache so subsequent open_stream is instant.
    /// Delegates to Preloader since that's where the extractor cache lives.
    pub async fn preresolve_url(&self, video_id: &str) -> Result<ResolvedStream> {
        self.preloader.preresolve_url(video_id).await
    }

    /// Play a track by `video_id`. Checks for offline downloaded file first for 0ms start, otherwise streams.
    pub async fn play_track(&self, video_id: &str) -> Result<ResolvedStream> {
        self.play_from(video_id, 0.0).await
    }

    pub async fn play_from(&self, video_id: &str, start_secs: f32) -> Result<ResolvedStream> {
        anyhow::ensure!(start_secs.is_finite() && start_secs >= 0.0, "Invalid playback position");
        let generation = self.begin_request();
        self.recovery_budget.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let limit = OPEN_LIMIT;
        match tokio::time::timeout(Duration::from_secs(limit), self.open_until_cancelled(video_id, generation, false, start_secs)).await {
            Ok(result) => result,
            Err(_) => {
                if self.play_generation.compare_exchange(generation, generation + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    self.is_buffering.store(false, Ordering::SeqCst);
                    if let Some(buffer) = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner()).take() {
                        buffer.abort("Stream open timeout".into());
                    }
                }
                Err(anyhow!("Pemuatan lagu timeout setelah {limit} detik. Periksa koneksi internet."))
            }
        }
    }

    async fn open_track(&self, video_id: &str, generation: u64, recovering: bool, start_secs: f32) -> Result<ResolvedStream> {
        let play_started = std::time::Instant::now();
        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }
        let prepared = {
            let mut active = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner());
            if self.is_stale(generation) { return Err(anyhow!("Playback request superseded")); }
            active.take().and_then(|prev| {
                let replacement = if recovering {
                    prev.take_alternative().filter(|(m, _, _, _)| m.video_id == video_id)
                } else { None };
                // A complete buffer no longer has a network worker. Keep its last
                // samples readable for the mixer until its fade-out finishes.
                if !prev.is_finished() || recovering {
                    prev.abort("Playback request superseded".to_string());
                }
                replacement
            })
        };

        // Smart Offline Playback Routing
        if let Some(offline_path) = self.downloader.find_offline_file(video_id) {
            if self.is_stale(generation) {
                return Err(anyhow!("Playback request superseded"));
            }
            self.is_buffering.store(false, Ordering::SeqCst);
            self.prefetch_triggered_for.write().await.clear();

            let offline_info = self.storage.get_offline_track(video_id).await;
            let fallback_duration = offline_info.as_ref().map(|i| i.duration_secs as u32).unwrap_or(0);
            if self.is_stale(generation) {
                return Err(anyhow!("Playback request superseded"));
            }

            let (tx, rx) = oneshot::channel();
            if self.cmd_tx
                .send(AudioCommand::PlayLocal {
                    path: offline_path.clone(),
                    generation,
                    track_id: video_id.to_string(),
                    start_secs,
                    fallback_duration_secs: fallback_duration,
                    reply: tx,
                })
                .is_ok()
            {
                match rx.await {
                    Ok(Ok(probed_dur)) => {
                        if self.is_stale(generation) {
                            return Err(anyhow!("Playback request superseded"));
                        }
                        let size = std::fs::metadata(&offline_path).ok().map(|m| m.len());
                        let (title, artist, mut duration_secs, thumbnail_url) = if let Some(info) = offline_info {
                            (info.title, info.artist, info.duration_secs as u32, info.local_cover_path.unwrap_or_default())
                        } else {
                            (String::new(), String::new(), 0, String::new())
                        };
                        if duration_secs == 0 {
                            if let Some(d) = probed_dur {
                                duration_secs = d as u32;
                            }
                        }
                        let meta = ResolvedStream {
                            video_id: video_id.to_string(),
                            url: offline_path.to_string_lossy().to_string(),
                            itag: 0,
                            mime_hint: offline_path.extension().and_then(|e| e.to_str()).unwrap_or("m4a").to_string(),
                            bitrate: 256000,
                            content_length: size,
                            expires_at: u64::MAX,
                            duration_secs,
                            title,
                            artist,
                            thumbnail_url,
                            is_local: true,
                            canvas_url: None,
                        };

                        self.publish_stream(generation, meta.clone()).await?;
                        return Ok(meta);
                    }
                    Ok(Err(e)) if self.is_stale(generation) || e.to_string().contains("superseded") => {
                        return Err(anyhow!("Playback request superseded"));
                    }
                    _ => {
                        // Fall back to streaming, but NEVER delete the user's download:
                        // a decode/device error here can be transient (e.g. no output
                        // device), which must not destroy a valid offline file.
                        eprintln!("[core-player] Failed to play offline file {:?}, falling back to streaming (file kept)...", offline_path);
                    }
                }
            }
        }

        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }

        // 0. Zero-Copy Disk Stream Cache Hit: if already cached in stream_cache, play directly from disk!
        let cache_file = resolve_app_data_dir().join("stream_cache").join(format!("{}.bin", crate::downloader::sanitize_video_id(video_id)));
        if let Ok(m) = std::fs::metadata(&cache_file) {
            if m.len() > 32 * 1024 {
                self.is_buffering.store(false, Ordering::SeqCst);
                self.prefetch_triggered_for.write().await.clear();
                let cached_meta = self.extractor.get_cached_stream_url(video_id).await;
                let fallback_duration = cached_meta
                    .as_ref()
                    .map(|c| c.duration_secs)
                    .filter(|&d| d > 0)
                    .unwrap_or_else(|| ((m.len() * 8) / 128000) as u32);
                if self.is_stale(generation) {
                    return Err(anyhow!("Playback request superseded"));
                }
                let (tx, rx) = oneshot::channel();
                if self.cmd_tx.send(AudioCommand::PlayLocal {
                    path: cache_file.clone(),
                    generation,
                    track_id: video_id.to_string(),
                    start_secs,
                    fallback_duration_secs: fallback_duration,
                    reply: tx,
                }).is_ok() {
                    match rx.await {
                        Ok(Ok(probed_dur)) => {
                            if self.is_stale(generation) {
                                return Err(anyhow!("Playback request superseded"));
                            }
                            // Instant 0ms cache return: avoid blocking audio playback thread on network call
                            let mut meta = cached_meta.unwrap_or(ResolvedStream {
                                video_id: video_id.to_string(),
                                url: cache_file.to_string_lossy().to_string(),
                                itag: 140,
                                mime_hint: "m4a".to_string(),
                                bitrate: 128000,
                                content_length: Some(m.len()),
                                expires_at: u64::MAX,
                                duration_secs: 0,
                                title: String::new(),
                                artist: String::new(),
                                thumbnail_url: String::new(),
                                is_local: false,
                                canvas_url: None,
                            });
                            if meta.duration_secs == 0 {
                                meta.duration_secs = probed_dur
                                    .unwrap_or_else(|| (m.len() * 8) / (meta.bitrate.max(128000) as u64)) as u32;
                            }
                            self.publish_stream(generation, meta.clone()).await?;
                            return Ok(meta);
                        }
                        Ok(Err(e)) if self.is_stale(generation) || e.to_string().contains("superseded") => {
                            return Err(anyhow!("Playback request superseded"));
                        }
                        _ => {
                            let _ = std::fs::remove_file(&cache_file);
                        }
                    }
                }
            }
        }

        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }

        // A missing or unreadable download must not silently start a stream
        // while the user has explicitly selected offline playback.
        if self.offline_only.load(Ordering::Relaxed) {
            self.is_buffering.store(false, Ordering::SeqCst);
            return Err(anyhow!("Offline mode: download unavailable or unreadable"));
        }
        self.is_buffering.store(true, Ordering::SeqCst);
        self.prefetch_triggered_for.write().await.clear();

        enum StreamSource {
            Full(Bytes, ResolvedStream),
            Progressive(ProgressiveStreamBuffer, ResolvedStream),
        }

        let upgrading = prepared.as_ref().is_some_and(|(_, _, higher, _)| *higher);
        let prepared = prepared.map(|(m, bytes, _, elapsed)| (m, bytes, elapsed));
        let prefetched = if recovering { None } else { self.preloader.take_prefetched_progressive(video_id) };
        let source_res = if let Some((prefetched, meta)) = prefetched {
            Ok(StreamSource::Progressive(prefetched, meta))
        } else {
            match tokio::time::timeout(
                Duration::from_secs(30),
                self.preloader.open_progressive_stream(video_id, recovering && !upgrading, false, prepared, start_secs),
            )
            .await
            {
                Ok(Ok((prog, meta))) => Ok(StreamSource::Progressive(prog, meta)),
                failure => {
                    if std::env::var_os("RMUSIC_LATENCY_LOG").is_some() {
                        let cause = match failure {
                            Err(_) => "timeout",
                            _ => "media unavailable or invalid",
                        };
                        eprintln!("[stream] {video_id} progressive open failed: {cause}, trying full file");
                    }
                    if self.is_stale(generation) {
                        Err(anyhow!("Playback request superseded"))
                    } else {
                        match tokio::time::timeout(
                            Duration::from_secs(OPEN_LIMIT),
                            self.preloader.open_stream(video_id),
                        )
                        .await
                        {
                            Ok(Ok((b, m))) => Ok(StreamSource::Full(b, m)),
                            Ok(Err(e)) => Err(e),
                            Err(_) => Err(anyhow!("Stream open timed out for {video_id}")),
                        }
                    }
                }
            }
        };

        let stream_source = match source_res {
            Ok(s) => s,
            Err(e) => {
                if !self.is_stale(generation) {
                    self.is_buffering.store(false, Ordering::SeqCst);
                }
                return Err(e);
            }
        };

        if self.is_stale(generation) {
            if let StreamSource::Progressive(buffer, _) = stream_source {
                buffer.abort("Playback request superseded".to_string());
            }
            return Err(anyhow!("Playback request superseded"));
        }

        let meta = match &stream_source {
            StreamSource::Full(_, m) | StreamSource::Progressive(_, m) => m.clone(),
        };
        let fallback_duration = if meta.duration_secs > 0 {
            meta.duration_secs
        } else {
            meta.content_length
                .map(|len| ((len * 8) / (meta.bitrate.max(128000) as u64)) as u32)
                .unwrap_or(0)
        };
        let (tx, rx) = oneshot::channel();
        let sent_ok = match stream_source {
            StreamSource::Progressive(buffer, _) => {
                {
                    let mut active = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner());
                    if self.is_stale(generation) {
                        buffer.abort("Playback request superseded".into());
                        return Err(anyhow!("Playback request superseded"));
                    }
                    *active = Some(buffer.clone());
                }
                // Opening or seeking a progressive decoder can block on a CDN
                // range. Keep the audio command loop responsive to Stop and Skip.
                let pending = buffer.clone();
                let hint = meta.mime_hint.clone();
                let decoded = tokio::task::spawn_blocking(move || {
                    playback_source(pending.open_reader(), pending.total_size(), hint, Some(pending), start_secs)
                }).await.unwrap_or_else(|e| Err(anyhow!("Decoder worker failed: {e}")));
                if self.is_stale(generation) {
                    buffer.abort("Playback request superseded".into());
                    return Err(anyhow!("Playback request superseded"));
                }
                self.cmd_tx.send(AudioCommand::PlayProgressive {
                    decoded,
                    buffer,
                    mime_hint: meta.mime_hint.clone(),
                    generation,
                    track_id: video_id.to_string(),
                    start_secs,
                    fallback_duration_secs: fallback_duration,
                    reply: tx,
                }).is_ok()
            },
            StreamSource::Full(bytes, _) => self.cmd_tx.send(AudioCommand::Play {
                bytes,
                mime_hint: meta.mime_hint.clone(),
                generation,
                track_id: video_id.to_string(),
                start_secs,
                fallback_duration_secs: fallback_duration,
                reply: tx,
            }).is_ok(),
        };
        if !sent_ok {
            if !self.is_stale(generation) {
                self.is_buffering.store(false, Ordering::SeqCst);
            }
            return Err(anyhow!("Audio thread terminated"));
        }

        let mut play_res = rx.await.context("Audio thread dropped reply")?;
        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }

        let mut final_meta = meta;
        if play_res.is_err() && !self.is_stale(generation) {
            if let Some(prev) = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner()).take() {
                prev.abort("Retrying full stream".to_string());
            }
            // Corrupted cache or expired stream: purge cache, force fresh URL extraction, and retry once
            let cache_file = resolve_app_data_dir().join("stream_cache").join(format!("{}.bin", crate::downloader::sanitize_video_id(video_id)));
            let _ = std::fs::remove_file(&cache_file);
            let _ = self.extractor.extract_stream_url(video_id, true, None).await;
            if self.is_stale(generation) {
                return Err(anyhow!("Playback request superseded"));
            }
            if let Ok(Ok((fresh_bytes, fresh_meta))) = tokio::time::timeout(
                Duration::from_secs(OPEN_LIMIT),
                self.preloader.open_stream(video_id),
            )
            .await
            {
                if self.is_stale(generation) {
                    return Err(anyhow!("Playback request superseded"));
                }
                let retry_fallback_dur = if fresh_meta.duration_secs > 0 {
                    fresh_meta.duration_secs
                } else {
                    fresh_meta.content_length
                        .map(|len| ((len * 8) / (fresh_meta.bitrate.max(128000) as u64)) as u32)
                        .unwrap_or(0)
                };
                let (tx2, rx2) = oneshot::channel();
                if self
                    .cmd_tx
                    .send(AudioCommand::Play {
                        bytes: fresh_bytes,
                        mime_hint: fresh_meta.mime_hint.clone(),
                        generation,
                        track_id: video_id.to_string(),
                        start_secs,
                        fallback_duration_secs: retry_fallback_dur,
                        reply: tx2,
                    })
                    .is_ok()
                {
                    if let Ok(res2) = rx2.await {
                        play_res = res2;
                        final_meta = fresh_meta;
                    }
                }
            }
        }
        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }
        self.is_buffering.store(false, Ordering::SeqCst);
        let mut probed_dur = match play_res {
            Ok(d) => d,
            Err(e) => return Err(e),
        };

        if final_meta.duration_secs == 0 {
            if let Some(d) = probed_dur.take() {
                final_meta.duration_secs = d as u32;
            } else if let Some(len) = final_meta.content_length {
                final_meta.duration_secs = ((len * 8) / (final_meta.bitrate.max(128000) as u64)) as u32;
            }
        }
        self.publish_stream(generation, final_meta.clone()).await?;
        latency_log(video_id, "decoder_ready", play_started);
        Ok(final_meta)
    }

    async fn publish_stream(&self, generation: u64, stream: ResolvedStream) -> Result<()> {
        let mut current = self.current_stream.write().await;
        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }
        *current = Some(stream);
        self.ready_generation.store(generation, Ordering::SeqCst);
        Ok(())
    }

    pub async fn play_local(&self, path: std::path::PathBuf, mut meta: ResolvedStream, start_secs: f32) -> Result<ResolvedStream> {
        anyhow::ensure!(start_secs.is_finite() && start_secs >= 0.0, "Invalid local playback position");
        let generation = self.begin_request();
        if let Some(prev) = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner()).take() {
            prev.abort("Playback request superseded".to_string());
        }
        self.is_buffering.store(false, Ordering::SeqCst);
        self.prefetch_triggered_for.write().await.clear();

        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(AudioCommand::PlayLocal {
                path,
                generation,
                track_id: meta.video_id.clone(),
                start_secs,
                fallback_duration_secs: meta.duration_secs,
                reply: tx,
            })
            .map_err(|_| anyhow!("Audio thread terminated"))?;

        let probed_dur = rx.await.context("Audio thread dropped reply")??;
        if self.is_stale(generation) {
            return Err(anyhow!("Playback request superseded"));
        }
        if meta.duration_secs == 0 {
            if let Some(d) = probed_dur {
                meta.duration_secs = d as u32;
            }
        }

        self.publish_stream(generation, meta.clone()).await?;
        Ok(meta)
    }

    pub async fn replay_current(&self) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(AudioCommand::ReplayCurrent { reply: tx })
            .map_err(|_| anyhow!("Audio thread terminated"))?;
        rx.await.context("Audio thread dropped reply")??;
        Ok(())
    }

    pub async fn play_now(&self, track_id: &str) {
        let current = self.current_stream.read().await;
        if current.as_ref().is_some_and(|m| m.video_id == track_id) {
            if let Some(buf) = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                buf.clock.reserve.store(0, Ordering::Release);
            }
        }
    }

    pub fn quality_ready(&self, upgrading: bool) -> bool {
        !self.is_buffering.load(Ordering::SeqCst) && !self.recovery_active.load(Ordering::SeqCst)
            && self.active_progressive.lock().unwrap_or_else(|e| e.into_inner())
                .as_ref().is_some_and(|b| b.quality_ready(upgrading))
    }

    /// Recover a stalled/failed progressive track on the SAME video_id: reopen the
    /// stream and resume from the last good position. Budgeted (MAX attempts per
    /// track) and single-flight so the tail tasks don't each spawn their own retry.
    /// A new explicit play request resets the per-track budget.
    pub async fn recover_current(&self, video_id: &str, resume_secs: f32) -> Result<ResolvedStream> {
        let generation = self.ready_generation.load(Ordering::SeqCst);
        if generation == 0 || self.current_stream.read().await.as_ref().is_none_or(|m| m.video_id != video_id)
            || self.is_stale(generation) || self.is_buffering.load(Ordering::SeqCst) {
            return Err(anyhow!("Playback request superseded"));
        }
        // single-flight: only one recovery in flight at a time
        if self.recovery_active.swap(true, Ordering::SeqCst) {
            return Err(anyhow!("Recovery already in progress"));
        }
        // Quality switches are not failures. Clear the budget after stable playback.
        let adapting = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().is_some_and(|b| b.quality_ready(false) || b.quality_ready(true));
        let attempts_left = if adapting { 0 } else {
            let mut m = self.recovery_budget.lock().unwrap_or_else(|e| e.into_inner());
            let e = m.entry(video_id.to_string()).or_insert(0);
            if *e >= 3 {
                let notify = *e == 3;
                *e = 4;
                self.recovery_active.store(false, Ordering::SeqCst);
                if !notify { return Err(anyhow!("Recovery disabled")); }
                return Err(anyhow!("Recovery budget exhausted for {video_id}"));
            }
            *e += 1;
            *e
        };
        if std::env::var_os("RMUSIC_LATENCY_LOG").is_some() {
            eprintln!("[stream] {video_id} recovery={attempts_left} position={resume_secs:.1}s");
        }
        self.is_buffering.store(true, Ordering::SeqCst);
        if !adapting { self.extractor.invalidate_stream_cache(video_id).await; }
        // A recovery belongs to the original request. Never allocate a newer
        // generation that could override a user skip or stop.
        let result = tokio::time::timeout(Duration::from_secs(OPEN_LIMIT), self.open_until_cancelled(video_id, generation, true, resume_secs))
            .await.unwrap_or_else(|_| Err(anyhow!("Recovery timeout")));
        let result = if self.is_stale(generation) {
            Err(anyhow!("Playback request superseded"))
        } else {
            self.is_buffering.store(false, Ordering::SeqCst);
            result
        };
        self.recovery_active.store(false, Ordering::SeqCst);
        result
    }

    pub async fn fetch_radio_tracks(&self, video_id: &str) -> Result<Vec<TrackInfo>> {
        let res = self.extractor.rp.read().await.query().music_radio_track(video_id).await?;
        let tracks = res
            .items
            .into_iter()
            .filter(|t| YtMusicExtractor::is_music_track_candidate(&t.name, t.duration.unwrap_or(0)))
            .take(20)
            .map(|t| {
                let raw_artist = t
                    .artists
                    .first()
                    .map(|a| a.name.clone())
                    .unwrap_or_else(|| "Unknown Artist".into());
                let (title, artist) = YtMusicExtractor::clean_video_track_title(&t.name, &raw_artist);
                TrackInfo {
                    id: t.id,
                    title,
                    artist,
                    artist_id: t.artists.first().and_then(|a| a.id.clone()).or(t.artist_id),
                    album: t.album.as_ref().map(|a| a.name.clone()),
                    album_id: t.album.as_ref().map(|a| a.id.clone()),
                    duration_secs: t.duration.unwrap_or(0),
                    thumbnail_url: t
                        .cover
                        .into_iter()
                        .max_by_key(|c| c.width)
                        .map(|c| c.url)
                        .unwrap_or_default(),
                }
            })
            .collect();
        Ok(tracks)
    }

    pub fn set_network_policy(&self, prefetch: bool, offline_only: bool) {
        self.offline_only.store(offline_only, Ordering::Relaxed);
        self.network_prefetch.store(prefetch && !offline_only, Ordering::Relaxed);
    }

    pub async fn set_quality_preference(&self, quality: String) {
        self.extractor.set_quality_preference(quality).await;
    }

    pub async fn toggle_play_pause(&self) -> Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(AudioCommand::TogglePause { reply: tx })
            .map_err(|_| anyhow!("Audio thread terminated"))?;
        Ok(rx.await?)
    }

    pub async fn seek_to(&self, seconds: f32) -> Result<()> {
        self.seek_generation(seconds, self.play_generation.load(Ordering::SeqCst)).await
    }

    async fn seek_generation(&self, seconds: f32, generation: u64) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(AudioCommand::Seek { generation, seconds, reply: tx })
            .map_err(|_| anyhow!("Audio thread terminated"))?;
        rx.await?
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.cmd_tx.send(AudioCommand::SetVolume { volume });
    }

    pub fn set_speed(&self, speed: f32) {
        let _ = self.cmd_tx.send(AudioCommand::SetSpeed { speed });
    }

    pub async fn set_queue(&self, video_ids: Vec<String>) {
        self.set_queue_at(video_ids, None).await;
    }

    pub async fn set_queue_at(&self, video_ids: Vec<String>, index: Option<usize>) {
        let current_vid = self.current_stream.read().await.as_ref().map(|c| c.video_id.clone());
        let mut next_q = crate::queue::PlayQueue::from_ids(video_ids);
        let mut q_guard = self.play_queue.write().await;
        let prev_repeat = q_guard.repeat();
        next_q.set_repeat(prev_repeat);
        let selected = index.and_then(|i| next_q.entry_at(i))
            .or_else(|| current_vid.as_deref().and_then(|id| next_q.entry_for_video(id)));
        if let Some(entry) = selected {
            next_q.set_current(entry);
        }
        *q_guard = next_q;
        // The playback ticker warms the next URL once the current song is audible.
    }

    pub async fn queue_next(&self, current_video_id: &str) -> Option<String> {
        let mut q = self.play_queue.write().await;
        // Honour the stored occurrence first so duplicates keep advancing past
        // their own slot instead of rewinding to the first copy each call.
        let current_entry = q.current().filter(|&id| q.video_id(id) == Some(current_video_id))
            .or_else(|| q.entry_for_video(current_video_id))?;
        let target = q.peek_next(current_entry)?;
        q.set_current(target);
        q.video_id(target).map(String::from)
    }

    pub async fn queue_prev(&self, current_video_id: &str) -> Option<String> {
        let mut q = self.play_queue.write().await;
        let current_entry = q.current().filter(|&id| q.video_id(id) == Some(current_video_id))
            .or_else(|| q.entry_for_video(current_video_id))?;
        let target = q.peek_prev(current_entry)?;
        q.set_current(target);
        q.video_id(target).map(String::from)
    }

    /// Called when the user manually picks a track, so the next auto-advance
    /// starts from that slot (first occurrence of the id).
    pub async fn queue_mark_current(&self, video_id: &str) {
        let mut q = self.play_queue.write().await;
        if let Some(e) = q.entry_for_video(video_id) {
            q.set_current(e);
        }
    }

    pub async fn set_repeat(&self, mode: crate::queue::RepeatMode) {
        self.play_queue.write().await.set_repeat(mode);
    }


    /// Called by the throttled Tauri ticker (5-10Hz) to emit `player://state-update` and trigger 15s gapless prefetch.
    pub async fn poll_state(&self) -> Option<PlayerStateUpdate> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(AudioCommand::QueryStatus { reply: tx })
            .ok()?;
        let (position_secs, is_playing, _is_empty, active_track_id, active_duration_secs, player_phase, last_error) = rx.await.ok()?;

        // Do not clone the signed URL, artwork and metadata on each progress tick.
        let (track_id, duration_secs, stream_itag, stream_bitrate, stream_mime_hint) =
            match self.current_stream.read().await.as_ref() {
            Some(c) => {
                let dur = if c.duration_secs > 0 {
                    c.duration_secs as f32
                } else {
                    active_duration_secs as f32
                };
                (c.video_id.clone(), dur, c.itag, c.bitrate, c.mime_hint.clone())
            }
            None => (active_track_id?, active_duration_secs as f32, 0, 0, String::new()),
        };

        {
            let mut stable = self.stable_since.lock().unwrap_or_else(|e| e.into_inner());
            if !is_playing || self.is_buffering.load(Ordering::SeqCst) {
                *stable = None;
            } else if stable.get_or_insert_with(std::time::Instant::now).elapsed() >= Duration::from_secs(60) {
                self.recovery_budget.lock().unwrap_or_else(|e| e.into_inner()).remove(&track_id);
                *stable = None;
            }
        }

        // Single source of truth now comes from the audio thread's phase. A clean
        // end is ONLY PlayerPhase::Ended; a failure (phase=Error) must NOT be
        // treated as "ended" — otherwise every network hiccup becomes an auto-skip
        // (C01/C02). Error details ride on player_state/last_error instead.
        let is_ended = player_phase == PlayerPhase::Ended && !self.is_buffering.load(Ordering::SeqCst);
        let remaining = duration_secs - position_secs;

        let active_complete = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().is_none_or(|b| b.is_finished() && !b.is_failed());
        if active_complete && is_playing && duration_secs > 0.0 && !self.is_buffering.load(Ordering::SeqCst)
            && self.network_prefetch.load(Ordering::Relaxed) && self.storage.prefetch_enabled() {
            if position_secs >= 3.0 && remaining > 20.0 {
                // Warm ONLY URL metadata for the next track early (zero CDN byte throttling).
                for next_id in self.preloader.next_n_after(&track_id, 1).await {
                    if next_id == track_id || next_id.starts_with("local_") {
                        continue;
                    }
                    if !self.prefetch_triggered_for.read().await.contains(&format!("url:{next_id}")) {
                        self.prefetch_triggered_for.write().await.insert(format!("url:{next_id}"));
                        let preloader = self.preloader.clone();
                        let mut changes = self.changes.subscribe();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = changes.changed() => {},
                                _ = preloader.preresolve_url(&next_id) => {},
                            }
                        });
                    }
                }
            } else if remaining <= 20.0 && remaining > 0.0 {
                // Download audio bytes for ONLY 1 immediate next track to avoid YouTube CDN throttling
                // that previously stalled playback around track #3 when 3 tracks × 4 workers ran at once.
                for next_id in self.preloader.next_n_after(&track_id, 1).await {
                    if next_id == track_id || next_id.starts_with("local_") {
                        continue;
                    }
                    if !self.prefetch_triggered_for.read().await.contains(&next_id) {
                        self.prefetch_triggered_for.write().await.insert(next_id.clone());
                        let preloader = self.preloader.clone();
                        let mut changes = self.changes.subscribe();
                        tokio::spawn(async move {
                            tokio::select! {
                                _ = changes.changed() => {},
                                _ = preloader.prefetch_next_chunk(&next_id) => {},
                            }
                        });
                    }
                }
            }
        }

        let reserve_percent = self.active_progressive.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().map_or(0, |b| b.clock.reserve.load(Ordering::Acquire));
        Some(PlayerStateUpdate {
            reserve_percent,
            track_id,
            position_secs,
            duration_secs,
            is_playing,
            is_buffering: player_phase == PlayerPhase::Buffering || self.is_buffering.load(Ordering::SeqCst),
            stream_itag,
            stream_bitrate,
            stream_mime_hint,
            prefetched_next_id: self.prefetch_triggered_for.read().await.iter().find(|s| !s.starts_with("url:")).cloned(),
            is_ended,
            player_state: player_phase,
            last_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_content_range_total, prune_dir_lru, same_representation, ProgressiveStreamBuffer, tail_final_state};
    use bytes::Bytes;
    use std::io::{Read, Seek, SeekFrom};

    #[test]
    fn recognizes_mp4_before_tail_metadata_arrives() {
        assert!(super::has_stream_header(b"\0\0\0\x18ftypM4A "));
        assert!(!super::has_stream_header(b"<html>unavailable</html>"));
        assert!(!super::has_stream_header(b""));
    }

    #[test]
    fn fast_start_is_bounded_and_does_not_count_a_disconnected_tail() {
        use std::time::{Duration, Instant};
        let buf = ProgressiveStreamBuffer::new(&[(0,3),(4,7),(8,11)], 12);
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        buf.push_chunk(2, Bytes::from_static(b"ijkl"));
        let start = Instant::now();
        buf.inner.0.lock().unwrap().fast_start = Some((start + Duration::from_millis(25), 8));
        buf.prime_fast_start();
        assert!(start.elapsed() >= Duration::from_millis(25));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(buf.inner.0.lock().unwrap().fast_start.is_none());
    }

    #[test]
    fn resumed_tail_can_end_before_cache_is_complete() {
        let buf = ProgressiveStreamBuffer::new(&[(0,3),(4,7),(8,11),(12,15)], 16);
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        buf.inner.0.lock().unwrap().resume_idx = 2;
        buf.push_chunk(3, Bytes::from_static(b"mnop"));
        assert!(!buf.playback_complete());
        buf.push_chunk(2, Bytes::from_static(b"ijkl"));
        assert!(buf.playback_complete());
        assert!(!buf.is_finished());
        assert!(buf.assemble_if_complete().is_none());
    }

    #[test]
    fn cancellation_rejects_already_buffered_bytes() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 3), (4, 7)], 8);
        buf.push_chunk(0, Bytes::from_static(b"data"));
        let mut reader = buf.open_reader();
        buf.abort("skip".into());
        assert!(reader.read(&mut [0; 4]).is_err());
    }

    #[tokio::test]
    async fn invalid_container_cannot_pass_cache_gate() {
        use std::time::Duration;
        let buf = ProgressiveStreamBuffer::new(&[(0, 49151)], 49152);
        let mut fake = vec![0; 49152];
        fake[..8].copy_from_slice(b"\0\0\0\x18ftyp");
        assert!(super::has_stream_header(&fake));
        buf.push_chunk(0, Bytes::from(fake));
        assert!(rodio::Decoder::new(buf.open_reader()).is_err());
        assert!(tokio::time::timeout(Duration::from_millis(40), buf.decoded_for_cache()).await.is_err());
        buf.abort("bad decode".into());
        assert!(!buf.decoded_for_cache().await);
    }

    #[tokio::test]
    async fn real_decoder_resumes_before_first_sample_and_unlocks_cache() {
        use std::time::Duration;
        // Two seconds of synthetic mono PCM. The sign distinguishes each half.
        let mut wave = b"RIFF".to_vec();
        wave.extend_from_slice(&32036u32.to_le_bytes());
        wave.extend_from_slice(b"WAVEfmt ");
        wave.extend_from_slice(&16u32.to_le_bytes());
        wave.extend_from_slice(&1u16.to_le_bytes());
        wave.extend_from_slice(&1u16.to_le_bytes());
        wave.extend_from_slice(&8000u32.to_le_bytes());
        wave.extend_from_slice(&16000u32.to_le_bytes());
        wave.extend_from_slice(&2u16.to_le_bytes());
        wave.extend_from_slice(&16u16.to_le_bytes());
        wave.extend_from_slice(b"data");
        wave.extend_from_slice(&32000u32.to_le_bytes());
        for i in 0..16000 {
            wave.extend_from_slice(&if i < 8000 { -8192i16 } else { 8192i16 }.to_le_bytes());
        }
        let len = wave.len() as u64;
        let buf = ProgressiveStreamBuffer::new(&[(0, len-1)], len);
        buf.push_chunk(0, Bytes::from(wave));
        let mut decoder = rodio::Decoder::builder().with_data(buf.open_reader())
            .with_seekable(true).with_byte_len(len).with_hint("wav").build().unwrap();
        super::seek_before_playback(&mut decoder, 1.0).unwrap();
        let mut pcm = super::pcm::Pcm::start(decoder, buf.clone(), Duration::from_secs(1)).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(2), buf.decoded_for_cache()).await.unwrap());
        let first = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let sample = pcm.next().unwrap();
                if sample != 0.0 { break sample; }
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert!(first > 0.0, "Audio from before the resume point was emitted");
    }

    #[test]
    fn upgrade_needs_continuous_headroom() {
        use std::time::Duration;
        let second = Duration::from_secs(1);
        let mut stable = Duration::ZERO;
        for _ in 0..8 {
            stable = super::stable_headroom(stable, 70000, second, false);
        }
        assert_eq!(stable, Duration::from_secs(8));
        assert_eq!(super::stable_headroom(stable, 6000, second, false), Duration::ZERO);
        assert_eq!(super::stable_headroom(stable, 70000, second, true), Duration::ZERO);
    }

    #[test]
    fn forward_mode_requires_moov_before_media_and_preserves_seek() {
        let head = Bytes::from_static(b"\0\0\0\x0cftypM4A \0\0\x80\0moov");
        assert!(super::front_loaded_mp4(&head));
        assert!(!super::front_loaded_mp4(b"\0\0\0\x10mdat\0\0\0\x08moov"));
        assert!(!super::front_loaded_mp4(b"\0\0\0\0ftyp\0\0\0\x08moov"));
        let b = ProgressiveStreamBuffer::new(&[(0,19),(20,99)],100);
        b.push_chunk(0, head);
        assert!(b.forward_start(false));
        assert!(!b.forward_start(true));
        b.inner.0.lock().unwrap().linear = true;
        assert!(b.forward_start(true));
    }

    #[test]
    fn slow_start_accounts_for_remaining_audio_and_releases_on_recovery() {
        let mut plan = super::StartupReserve {
            prefix: 1, seconds: 180.0, bytes_per_sec: 4000.0, last: std::time::Instant::now(),
        };
        let total = 2_880_000;
        assert!(plan.progress(2_160_000, total) > 0);
        assert_eq!(plan.progress(2_250_000, total), 0);
        plan.bytes_per_sec = 8000.0;
        assert!(plan.progress(1_440_000, total) > 0);
        assert_eq!(plan.progress(1_600_000, total), 0);
        plan.bytes_per_sec = 16000.0;
        assert_eq!(plan.progress(32768, total), 0);
    }

    #[test]
    fn reserve_ignores_out_of_order_tail_and_respects_manual_release() {
        use std::sync::atomic::Ordering;
        let buf = ProgressiveStreamBuffer::new(&[(0,3),(4,7),(8,11),(12,15)], 16);
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        buf.inner.0.lock().unwrap().reserve = Some(super::StartupReserve {
            prefix: 1, seconds: 4.0, bytes_per_sec: 1.0, last: std::time::Instant::now(),
        });
        buf.clock.reserve.store(25, Ordering::Release);
        buf.push_chunk(3, Bytes::from_static(b"mnop"));
        assert!((1..50).contains(&buf.clock.reserve.load(Ordering::Acquire)));
        buf.clock.reserve.store(0, Ordering::Release);
        buf.push_chunk(1, Bytes::from_static(b"efgh"));
        assert_eq!(buf.clock.reserve.load(Ordering::Acquire), 0);
    }

    #[test]
    fn short_refill_only_for_underpowered_links() {
        use std::time::Duration;
        assert_eq!(super::refill_slots(8000, Duration::from_secs(1), 128000), 3);
        assert_eq!(super::refill_slots(16000, Duration::from_secs(1), 128000), 1);
        let buf = ProgressiveStreamBuffer::new(&[(0, 3), (4, 7), (8, 11)], 12);
        buf.inner.0.lock().unwrap().refill_slots = 3;
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        let mut reader = buf.open_reader();
        let mut data = [0; 4];
        reader.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"abcd");
        buf.clock.micros.store(1, std::sync::atomic::Ordering::Relaxed);
        let writer = buf.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            writer.push_chunk(1, Bytes::from_static(b"efgh"));
            std::thread::sleep(Duration::from_millis(20));
            writer.push_chunk(2, Bytes::from_static(b"ijkl"));
        });
        reader.read_exact(&mut data).unwrap();
        assert!(buf.is_finished());
        t.join().unwrap();
    }

    #[test]
    fn slow_link_prioritizes_one_small_range() {
        use std::time::Duration;
        assert_eq!(super::transfer_slots(32768, Duration::from_secs(2), 128000), 1);
        assert!(super::transfer_slots(32768, Duration::from_millis(150), 128000) > 1);
        assert_eq!(super::transfer_slots(32768, Duration::from_millis(20), 128000), 16);
    }

    #[test]
    fn fast_burst_does_not_hide_a_sudden_slowdown() {
        use std::time::Duration;
        let mut pace = super::TransferPace::default();
        let second = Duration::from_secs(1);
        for _ in 0..10 {
            assert!(!pace.sample(second, 512 * 1024, 128_000, false));
        }
        // 64 kbps on a 128 kbps track. Network data arrives in 16 KiB slots.
        let mut detected = false;
        for bytes in [0, 16384, 0, 16384, 0, 16384, 0] {
            detected |= pace.sample(second, bytes, 128_000, false);
        }
        assert!(detected);
        assert_eq!(pace.stable, Duration::ZERO);
        assert!(!pace.sample(second, 256 * 1024, 128_000, false));
    }

    #[test]
    fn jitter_and_saver_stream_do_not_start_a_downgrade() {
        use std::time::Duration;
        let mut pace = super::TransferPace::default();
        for _ in 0..10 {
            assert!(!pace.sample(Duration::from_secs(1), 0, 128_000, true));
            assert!(!pace.sample(Duration::from_secs(1), 32768, 128_000, false));
        }
        assert!(!pace.sample(Duration::from_secs(8), 0, 48_000, true));
    }

    #[tokio::test]
    async fn slow_inflight_range_signals_before_completion_without_restarting_it() {
        use std::sync::atomic::Ordering;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::time::{timeout, Duration};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/audio", listener.local_addr().unwrap());
        let (finish, wait) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read(&mut request).await.unwrap();
            socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-262143/262144\r\nContent-Length: 262144\r\nConnection: close\r\n\r\n").await.unwrap();
            socket.write_all(&vec![1; 65536]).await.unwrap();
            // Simulate a sudden drop without closing this HTTP response.
            wait.await.unwrap();
            socket.write_all(&vec![2; 196608]).await.unwrap();
        });
        let ranges: Vec<_> = (0..16).map(|i| (i * super::SLOT, (i + 1) * super::SLOT - 1)).collect();
        let buf = ProgressiveStreamBuffer::new(&ranges, 262144);
        buf.clock.starving.store(true, Ordering::Release);
        let probe = tokio::sync::Notify::new();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let monitor = super::monitor_transfer(&buf, 128_000, false, &probe, async {
            let request = super::MediaRequest { client: &client, url: &url, total: Some(262144) };
            let mut next = 0;
            let (body, _) = request.range(0, 262143, |data| {
                while (next + 1) * 16384 <= data.len() {
                    let offset = next * 16384;
                    buf.push_chunk(next, Bytes::copy_from_slice(&data[offset..offset + 16384]));
                    next += 1;
                }
            }).await?;
            assert_eq!(body.len(), 262144);
            Ok(())
        });
        let check = async {
            timeout(Duration::from_secs(6), probe.notified()).await.unwrap();
            assert_eq!(buf.inner.0.lock().unwrap().delivered, 4);
            assert!(!buf.is_finished());
            finish.send(()).unwrap();
        };
        let (result, ()) = tokio::join!(monitor, check);
        result.unwrap();
        server.await.unwrap();
        assert!(buf.is_finished());
    }

    #[test]
    fn prepared_audio_only_switches_on_a_real_shortage_and_never_upgrades_after_a_drop() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;
        let buf = ProgressiveStreamBuffer::new(&[(0, 3), (4, 7)], 8);
        let meta = crate::ResolvedStream {
            video_id: "test_adapt".into(), url: String::new(), itag: 139, mime_hint: "m4a".into(),
            bitrate: 48000, content_length: Some(65536), expires_at: u64::MAX, duration_secs: 10,
            title: String::new(), artist: String::new(), thumbnail_url: String::new(),
            is_local: false, canvas_url: None,
        };
        {
            let mut g = buf.inner.0.lock().unwrap();
            g.alternative = Some((meta.clone(), Bytes::new(), false, Duration::ZERO));
            g.waiting = true;
        }
        assert!(!buf.quality_ready(false));
        buf.clock.starving.store(true, Ordering::Release);
        assert!(buf.quality_ready(false));
        assert_eq!(buf.take_alternative().unwrap().0.itag, 139);
        buf.clock.starving.store(false, Ordering::Release);
        {
            let mut g = buf.inner.0.lock().unwrap();
            g.alternative = Some((meta, Bytes::new(), true, Duration::ZERO));
            g.waiting = false;
            g.upgrade_ready = true;
        }
        assert!(buf.quality_ready(true));
        buf.inner.0.lock().unwrap().upgrade_ready = false;
        assert!(!buf.quality_ready(true));
        assert!(buf.take_alternative().is_none());
    }

    #[tokio::test]
    async fn slow_range_keeps_progress_beyond_five_seconds() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/audio", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 2048];
            let mut len = 0;
            while !request[..len].ends_with(b"\r\n\r\n") {
                let n = socket.read(&mut request[len..]).await.unwrap();
                assert!(n > 0);
                len += n;
            }
            socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-2/6\r\nContent-Length: 3\r\n\r\na").await.unwrap();
            for byte in b"bc" {
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                socket.write_all(&[*byte]).await.unwrap();
            }
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let (body, total) = super::MediaRequest { client: &client, url: &url, total: None }.range(0, 2, |_| {})
            .await.unwrap();
        server.await.unwrap();
        assert_eq!(&body[..], b"abc");
        assert_eq!(total, Some(6));
    }

    #[test]
    fn cache_budget_reserves_space_and_honors_user_limit() {
        let mb = 1024 * 1024;
        assert_eq!(super::stream_budget(500, Some(128 * mb)), 0);
        assert_eq!(super::stream_budget(500, Some(512 * mb)), 64 * mb);
        assert_eq!(super::stream_budget(100, Some(4096 * mb)), 100 * mb);
        assert_eq!(super::stream_budget(100, None), 100 * mb);
    }

    #[test]
    fn prune_dir_lru_evicts_oldest_until_under_limit() {
        let dir = std::env::temp_dir().join(format!("rmusic_lru_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.bin"), vec![1u8; 60]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(dir.join("new.bin"), vec![2u8; 60]).unwrap();
        prune_dir_lru(&dir, 80);
        assert!(!dir.join("old.bin").exists());
        assert!(dir.join("new.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn progressive_reader_streams_seeks_and_waits_for_chunks() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 4), (5, 9)], 10);
        buf.push_chunk(0, Bytes::from_static(b"hello"));

        let writer = buf.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(25));
            writer.push_chunk(1, Bytes::from_static(b"world"));
            writer.mark_finished();
        });

        let mut reader = buf.open_reader();
        let mut all = [0u8; 10];
        reader.read_exact(&mut all).unwrap();
        assert_eq!(&all, b"helloworld");

        assert_eq!(reader.seek(SeekFrom::End(-3)).unwrap(), 7);
        let mut tail = [0u8; 3];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"rld");

        assert_eq!(reader.seek(SeekFrom::Start(2)).unwrap(), 2);
        let mut mid = [0u8; 4];
        reader.read_exact(&mut mid).unwrap();
        assert_eq!(&mid, b"llow");

        assert_eq!(reader.seek(SeekFrom::End(0)).unwrap(), 10);
        let mut eof = [0u8; 2];
        assert_eq!(reader.read(&mut eof).unwrap(), 0);
        assert!(buf.assemble_if_complete().is_some());
        t.join().unwrap();
    }

    #[test]
    fn progressive_reader_propagates_failure() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 3), (4, 7)], 8);
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        buf.mark_failed("network lost".to_string());
        let mut reader = buf.open_reader();
        let mut head = [0u8; 4];
        reader.read_exact(&mut head).unwrap();
        let mut rest = [0u8; 4];
        let err = reader.read(&mut rest).unwrap_err();
        assert!(err.to_string().contains("network lost"));
    }

    #[test]
    fn progressive_reader_unblocks_immediately_when_superseded() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 3), (4, 7)], 8);
        buf.push_chunk(0, Bytes::from_static(b"abcd"));
        let canceller = buf.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            canceller.abort("Playback request superseded".to_string());
        });
        let start = std::time::Instant::now();
        let mut reader = buf.open_reader();
        let mut head = [0u8; 4];
        reader.read_exact(&mut head).unwrap();
        let mut rest = [0u8; 4];
        let err = reader.read(&mut rest).unwrap_err();
        assert!(err.to_string().contains("superseded"));
        assert!(start.elapsed() < std::time::Duration::from_millis(500));
    }

    #[test]
    fn progressive_buffer_streams_ordered_multi_chunks_and_respects_is_failed() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 2), (3, 5), (6, 8)], 9);
        assert!(!buf.is_failed());
        buf.push_chunk(0, Bytes::from_static(b"aaa"));
        let writer = buf.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(15));
            writer.push_chunk(1, Bytes::from_static(b"bbb"));
            std::thread::sleep(std::time::Duration::from_millis(15));
            writer.push_chunk(2, Bytes::from_static(b"ccc"));
            writer.mark_finished();
        });
        let mut reader = buf.open_reader();
        let mut out = [0u8; 9];
        reader.read_exact(&mut out).unwrap();
        assert_eq!(&out, b"aaabbbccc");
        t.join().unwrap();

        buf.mark_failed("stop".to_string());
        assert!(buf.is_failed());
    }

    #[tokio::test]
    async fn stop_bumps_generation_and_clears_state() {
        let player = super::StreamPlayer::new().expect("StreamPlayer::new");
        let gen_before = player.play_generation.load(std::sync::atomic::Ordering::SeqCst);
        let prog = ProgressiveStreamBuffer::new(&[(0, 3)], 4);
        *player.active_progressive.lock().unwrap_or_else(|e| e.into_inner()) = Some(prog.clone());
        player.is_buffering.store(true, std::sync::atomic::Ordering::SeqCst);

        player.stop().await;

        assert!(player.play_generation.load(std::sync::atomic::Ordering::SeqCst) > gen_before);
        assert!(prog.is_failed());
        assert!(!player.is_buffering.load(std::sync::atomic::Ordering::SeqCst));
        assert!(player.current_stream().await.is_none());
    }

    #[tokio::test]
    async fn stale_recovery_seek_cannot_move_a_new_track() {
        let player = super::StreamPlayer::new().unwrap();
        let old = player.begin_request();
        player.begin_request();
        let err = player.seek_generation(20.0, old).await.unwrap_err();
        assert!(err.to_string().contains("superseded"));
    }

    #[tokio::test]
    async fn prefetch_waits_for_activation_and_cancel_stops_tail() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::time::{timeout, Duration};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/data", listener.local_addr().unwrap());
        let mut head = vec![0u8; 32768];
        head[4..8].copy_from_slice(b"ftyp");
        let meta = crate::ResolvedStream {
            video_id: "test_local_tail".into(), url, itag: 140, mime_hint: "m4a".into(),
            bitrate: 128000, content_length: Some(65536), expires_at: u64::MAX, duration_secs: 4,
            title: String::new(), artist: String::new(), thumbnail_url: String::new(),
            is_local: false, canvas_url: None,
        };
        let preloader = super::Preloader::new(crate::YtMusicExtractor::new().unwrap());
        let (buf, _) = preloader.open_progressive_stream(
            "test_local_tail", false, true, Some((meta, Bytes::from(head), std::time::Duration::ZERO)), 0.0
        ).await.unwrap();
        assert!(timeout(Duration::from_millis(100), listener.accept()).await.is_err());
        buf.activate.notify_one();
        let (mut socket, _) = timeout(Duration::from_secs(4), listener.accept()).await.unwrap().unwrap();
        let mut request = [0; 4096];
        let n = socket.read(&mut request).await.unwrap();
        assert!(String::from_utf8_lossy(&request[..n]).to_lowercase().contains("range: bytes=32768-65535"));
        socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 32768-65535/65536\r\nContent-Length: 32768\r\n\r\n").await.unwrap();
        socket.write_all(&vec![42u8; 16384]).await.unwrap();
        let mut reader = buf.open_reader();
        let worker = tokio::task::spawn_blocking(move || {
            reader.seek(SeekFrom::Start(32768)).unwrap();
            let mut slot = vec![0; 16384];
            reader.read_exact(&mut slot).unwrap();
            assert!(slot.iter().all(|b| *b == 42));
            reader.read_exact(&mut [0]).unwrap_err()
        });
        timeout(Duration::from_secs(3), async {
            while !buf.waiting() || buf.inner.0.lock().unwrap().chunks[1].is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        buf.abort("Playback stopped".into());
        assert!(worker.await.unwrap().to_string().contains("superseded"));
        assert!(!buf.waiting());
        assert!(!buf.is_finished());
        let closed = timeout(Duration::from_secs(2), socket.read(&mut [0])).await.unwrap();
        assert!(matches!(closed, Ok(0) | Err(_)));
    }

    #[test]
    fn refreshed_url_must_match_representation() {
        let base = crate::ResolvedStream {
            video_id: "v".into(), url: "https://x".into(), itag: 140, mime_hint: "m4a".into(),
            bitrate: 128000, content_length: Some(1000), expires_at: u64::MAX, duration_secs: 60,
            title: String::new(), artist: String::new(), thumbnail_url: String::new(),
            is_local: false, canvas_url: None,
        };
        assert!(same_representation(140, 1000, &base));
        let mut other_itag = base.clone();
        other_itag.itag = 251;
        assert!(!same_representation(140, 1000, &other_itag), "different itag must not continue partial buffer");
        let mut other_len = base.clone();
        other_len.content_length = Some(2000);
        assert!(!same_representation(140, 1000, &other_len), "different total size must not continue partial buffer");
        let mut unknown = base.clone();
        unknown.itag = 0;
        unknown.content_length = None;
        assert!(same_representation(140, 1000, &unknown), "unknown fields fall back to existing behavior");
    }

    #[tokio::test]
    async fn stale_play_command_rejected_by_audio_thread() {
        let player = super::StreamPlayer::new().expect("StreamPlayer::new");
        let stale_gen = player.play_generation.load(std::sync::atomic::Ordering::SeqCst);
        player.play_generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let (tx, rx) = tokio::sync::oneshot::channel();
        player
            .cmd_tx
            .send(super::AudioCommand::Play {
                bytes: Bytes::from_static(b"not-audio"),
                mime_hint: "m4a".to_string(),
                generation: stale_gen,
                track_id: "stale_vid".to_string(),
                start_secs: 0.0,
                fallback_duration_secs: 120,
                reply: tx,
            })
            .unwrap();

        let err = rx.await.unwrap().unwrap_err();
        assert!(err.to_string().contains("superseded"));
    }

    #[test]
    fn tail_final_state_never_reports_clean_end_on_failure() {
        // C02 regression: a failed tail (task or buffer) must surface as Error,
        // never as finished. Finished only when both are clean.
        let (finished, err) = tail_final_state(None, Some("403 forbidden".to_string()));
        assert!(!finished);
        assert_eq!(err.as_deref(), Some("403 forbidden"));

        let (finished, err) = tail_final_state(Some("decode err".to_string()), None);
        assert!(!finished);
        assert_eq!(err.as_deref(), Some("decode err"));

        let (finished, err) = tail_final_state(None, None);
        assert!(finished);
        assert!(err.is_none());
    }

    #[test]
    fn range_accepts_short_final_chunk_and_rejects_wrong_offset() {
        assert!(super::valid_range("bytes 0-999/1000", 0, 65535));
        assert!(super::valid_range("bytes 100-199/300", 100, 199));
        assert!(!super::valid_range("bytes 0-99/300", 100, 199));
        assert!(!super::valid_range("bytes 100-150/300", 100, 199));
    }

    #[tokio::test]
    async fn stopped_song_cannot_restart_from_delayed_recovery() {
        let player = super::StreamPlayer::new().unwrap();
        player.stop().await;
        let before = player.play_generation.load(std::sync::atomic::Ordering::SeqCst);
        assert!(player.recover_current("old", 50.0).await.is_err());
        assert_eq!(before, player.play_generation.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn parse_content_range_total_extracts_whole_size() {
        // C05: whole-size field drives total_size (and thus chunk planning);
        // a header here is the source of truth, not the guessed Content-Length.
        assert_eq!(parse_content_range_total("bytes 0-9/12345"), Some(12345));
        assert_eq!(parse_content_range_total("bytes 1024-2047/*"), None);
        assert_eq!(parse_content_range_total("bytes 0-99/100"), Some(100));
        assert_eq!(parse_content_range_total("garbage"), None);
        assert_eq!(parse_content_range_total(""), None);
    }

    #[test]
    fn empty_sink_unfinished_progressive_never_reports_ended() {
        let (phase, err) = super::resolve_empty_sink_phase(Some((false, false, None)), None);
        assert_eq!(phase, crate::PlayerPhase::Error);
        assert!(err.is_some());

        let (phase, err) = super::resolve_empty_sink_phase(Some((false, true, None)), None);
        assert_eq!(phase, crate::PlayerPhase::Ended);
        assert!(err.is_none());
    }

    #[tokio::test]
    async fn stop_clears_active_state_and_poll_returns_none() {
        let player = super::StreamPlayer::new().expect("StreamPlayer::new");
        player.stop().await;
        assert!(player.poll_state().await.is_none());
    }

    #[test]
    fn progressive_buffer_claims_wanted_chunk_first() {
        let buf = ProgressiveStreamBuffer::new(&[(0, 9), (10, 19), (20, 29), (30, 39)], 40);
        buf.push_chunk(0, bytes::Bytes::from_static(b"0123456789"));
        {
            let mut g = buf.inner.0.lock().unwrap();
            g.wanted_idx = 2;
        }
        assert_eq!(buf.claim_next_chunk(), Some((2, 20, 29)));
        assert_eq!(buf.claim_next_chunk(), Some((3, 30, 39)));
        assert_eq!(buf.claim_next_chunk(), Some((1, 10, 19)));
        assert_eq!(buf.claim_next_chunk(), None);
    }

    #[test]
    fn prefetched_progressive_fifo_evicts_oldest_and_cancels_workers() {
        let meta = |id: &str| crate::ResolvedStream {
            video_id: id.into(),
            url: "https://x".into(),
            itag: 251,
            mime_hint: "webm".into(),
            bitrate: 128000,
            content_length: Some(100),
            expires_at: u64::MAX,
            duration_secs: 10,
            title: String::new(),
            artist: String::new(),
            thumbnail_url: String::new(),
            is_local: false,
            canvas_url: None,
        };
        let mut q = std::collections::VecDeque::new();
        let b1 = ProgressiveStreamBuffer::new(&[(0, 9)], 10);
        let b2 = ProgressiveStreamBuffer::new(&[(0, 9)], 10);
        let b3 = ProgressiveStreamBuffer::new(&[(0, 9)], 10);
        super::push_prefetched_progressive(&mut q, "v1".into(), b1.clone(), meta("v1"));
        super::push_prefetched_progressive(&mut q, "v2".into(), b2.clone(), meta("v2"));
        assert_eq!(q.len(), 2);
        assert!(!b1.is_failed());
        super::push_prefetched_progressive(&mut q, "v3".into(), b3.clone(), meta("v3"));
        assert_eq!(q.len(), 2);
        assert!(b1.is_failed(), "evicted oldest entry must cancel its background workers");
        assert!(!b2.is_failed() && !b3.is_failed());
        assert_eq!(q.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>(), vec!["v2", "v3"]);
        // Replacing an existing entry cancels the old buffer without shrinking other slots.
        let b2_new = ProgressiveStreamBuffer::new(&[(0, 9)], 10);
        super::push_prefetched_progressive(&mut q, "v2".into(), b2_new.clone(), meta("v2"));
        assert!(b2.is_failed());
        assert!(!b2_new.is_failed());
        assert_eq!(q.len(), 2);
    }

    #[tokio::test]
    async fn selected_duplicate_advances_from_its_actual_slot() {
        let player = super::StreamPlayer::new().unwrap();
        player.set_queue_at(vec!["a".into(), "b".into(), "a".into(), "c".into()], Some(2)).await;
        assert_eq!(player.preloader.next_after("a").await.as_deref(), Some("c"));
        assert_eq!(player.queue_next("a").await.as_deref(), Some("c"));
    }

    #[tokio::test]
    async fn set_queue_preserves_repeat_and_current_track() {
        let player = super::StreamPlayer::new().expect("StreamPlayer::new");
        player.set_repeat(crate::queue::RepeatMode::All).await;
        *player.current_stream.write().await = Some(crate::ResolvedStream {
            video_id: "c".into(),
            url: "https://x".into(),
            itag: 251,
            mime_hint: "webm".into(),
            bitrate: 128000,
            content_length: Some(100),
            expires_at: u64::MAX,
            duration_secs: 180,
            title: String::new(),
            artist: String::new(),
            thumbnail_url: String::new(),
            is_local: false,
            canvas_url: None,
        });
        player.set_queue(vec!["a".into(), "b".into(), "c".into(), "d".into()]).await;
        assert_eq!(player.play_queue.read().await.repeat(), crate::queue::RepeatMode::All);
        assert_eq!(player.queue_next("c").await.as_deref(), Some("d"));
        assert_eq!(player.queue_next("d").await.as_deref(), Some("a"));
    }

    #[tokio::test]
    async fn stress_50_track_playlist_transitions_and_rapid_cancel() {
        let player = super::StreamPlayer::new().expect("StreamPlayer::new");
        // 50 tracks including duplicate IDs at positions 12 and 37.
        let mut playlist: Vec<String> = (0..50).map(|i| format!("trk_{i:02}")).collect();
        playlist[37] = playlist[12].clone();

        // 1. Repeat Off: walk all 50 tracks sequentially with mid-playlist set_queue updates.
        player.set_repeat(crate::queue::RepeatMode::Off).await;
        player.set_queue(playlist.clone()).await;
        player.queue_mark_current(&playlist[0]).await;

        for idx in 0..49usize {
            // Simulate UI re-syncing queue at every 5th track (must NOT jump back to index 0).
            if idx % 5 == 0 {
                *player.current_stream.write().await = Some(crate::ResolvedStream {
                    video_id: playlist[idx].clone(),
                    url: "https://x".into(),
                    itag: 251,
                    mime_hint: "webm".into(),
                    bitrate: 128000,
                    content_length: Some(100),
                    expires_at: u64::MAX,
                    duration_secs: 180,
                    title: String::new(),
                    artist: String::new(),
                    thumbnail_url: String::new(),
                    is_local: false,
                    canvas_url: None,
                });
                player.set_queue(playlist.clone()).await;
            }
            let next = player.queue_next(&playlist[idx]).await;
            if idx < 12 || (idx >= 13 && idx < 37) {
                assert_eq!(
                    next.as_deref(),
                    Some(playlist[idx + 1].as_str()),
                    "step {idx} jumped to wrong track"
                );
            }
        }

        // 2. Repeat All: track 49 wraps cleanly back to track 0, never losing repeat mode.
        player.set_repeat(crate::queue::RepeatMode::All).await;
        player.set_queue(playlist.clone()).await;
        assert_eq!(player.play_queue.read().await.repeat(), crate::queue::RepeatMode::All);
        player.queue_mark_current(&playlist[49]).await;
        assert_eq!(player.queue_next(&playlist[49]).await.as_deref(), Some(playlist[0].as_str()));

        // 3. Rapid 50-track progressive open/cancel storm: no blocked reader may hang.
        let mut readers = Vec::with_capacity(50);
        let mut bufs = Vec::with_capacity(50);
        for _ in 0..50 {
            let b = ProgressiveStreamBuffer::new(&[(0, 99), (100, 199)], 200);
            b.push_chunk(0, Bytes::from(vec![7u8; 100]));
            let mut r = b.open_reader();
            let mut head = [0u8; 100];
            r.read_exact(&mut head).unwrap();
            bufs.push(b);
            readers.push(r);
        }
        let handles: Vec<_> = readers
            .into_iter()
            .map(|mut r| {
                std::thread::spawn(move || {
                    let mut tail = [0u8; 100];
                    r.read_exact(&mut tail)
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(20));
        for b in &bufs {
            b.mark_failed("Track superseded during 50-track stress".to_string());
        }
        for (i, h) in handles.into_iter().enumerate() {
            assert!(h.join().unwrap().is_err(), "reader {i} should unblock with Err");
        }
        player.stop().await;
        assert!(!player.is_buffering.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn stress_demand_first_workers_seeks_and_fifo_cancel() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Mutex,
        };

        // 1. 4 concurrent demand-first workers + reader doing forward/backward seeks over 24 chunks.
        let chunk_size: u64 = 128;
        let num_chunks: u64 = 24;
        let total = chunk_size * num_chunks;
        let truth: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let ranges: Vec<(u64, u64)> = (0..num_chunks)
            .map(|i| (i * chunk_size, (i + 1) * chunk_size - 1))
            .collect();
        let buf = ProgressiveStreamBuffer::new(&ranges, total);
        buf.push_chunk(0, Bytes::copy_from_slice(&truth[0..chunk_size as usize]));

        let claimed_counts = Arc::new((0..num_chunks as usize).map(|_| AtomicUsize::new(0)).collect::<Vec<_>>());
        let mut workers = Vec::new();
        for w in 0..4usize {
            let b = buf.clone();
            let data = truth.clone();
            let counts = claimed_counts.clone();
            workers.push(std::thread::spawn(move || {
                while let Some((idx, s, e)) = b.claim_next_chunk() {
                    counts[idx].fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis((idx as u64 + w as u64) % 4));
                    b.push_chunk(idx, Bytes::copy_from_slice(&data[s as usize..=e as usize]));
                }
            }));
        }

        let mut reader = buf.open_reader();
        let mut scratch = [0u8; 64];
        for &target in &[total - 128, chunk_size * 5 + 17, 0u64, chunk_size * 19 + 3, chunk_size * 11] {
            let got_pos = reader.seek(SeekFrom::Start(target)).unwrap();
            assert_eq!(got_pos, target);
            reader.read_exact(&mut scratch).unwrap();
            assert_eq!(&scratch[..], &truth[target as usize..target as usize + 64]);
        }
        // Read to EOF from start.
        reader.seek(SeekFrom::Start(0)).unwrap();
        let mut full = Vec::new();
        reader.read_to_end(&mut full).unwrap();
        assert_eq!(full, truth);

        for h in workers {
            h.join().unwrap();
        }
        buf.mark_finished();
        // Chunk 0 pushed pre-worker; every tail chunk must be claimed exactly once.
        assert_eq!(claimed_counts[0].load(Ordering::SeqCst), 0);
        for idx in 1..num_chunks as usize {
            assert_eq!(claimed_counts[idx].load(Ordering::SeqCst), 1, "chunk {idx} claimed != 1");
        }

        // 2. Rapid FIFO rotation (50 entries) under active workers must never deadlock or leak.
        let meta = |id: &str| crate::ResolvedStream {
            video_id: id.into(),
            url: "https://x".into(),
            itag: 251,
            mime_hint: "webm".into(),
            bitrate: 128000,
            content_length: Some(total),
            expires_at: u64::MAX,
            duration_secs: 10,
            title: String::new(),
            artist: String::new(),
            thumbnail_url: String::new(),
            is_local: false,
            canvas_url: None,
        };
        let q = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let mut all_bufs = Vec::new();
        for i in 0..50usize {
            let id = format!("stress-{i}");
            let b = ProgressiveStreamBuffer::new(&ranges, total);
            all_bufs.push(b.clone());
            super::push_prefetched_progressive(&mut q.lock().unwrap(), id, b, meta(&format!("stress-{i}")));
        }
        let guard = q.lock().unwrap();
        assert_eq!(guard.len(), 2);
        assert_eq!(
            guard.iter().map(|(id, _, _)| id.as_str()).collect::<Vec<_>>(),
            vec!["stress-48", "stress-49"]
        );
        drop(guard);
        for (i, b) in all_bufs.iter().enumerate() {
            if i < 48 {
                assert!(b.is_failed(), "stress-{i} must be cancelled");
                assert_eq!(b.claim_next_chunk(), None);
            } else {
                assert!(!b.is_failed(), "stress-{i} must stay active");
            }
        }
    }
}

