use super::ProgressiveStreamBuffer;
use rodio::{Source, source::SeekError};
use std::{
    num::{NonZeroU16, NonZeroU32},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

#[derive(Default)]
pub(super) struct Clock {
    // 1..99 while building a reserve, zero once playback is released.
    pub reserve: std::sync::atomic::AtomicU8,
    pub stopped: AtomicBool,
    pub starving: AtomicBool,
    pub micros: AtomicU64,
    pub decoded: tokio::sync::Notify,
}

struct Block {
    epoch: u64,
    samples: Vec<f32>,
}

// The device only polls ready blocks. Decoding and all potentially blocking
// reads/seeks stay on a producer thread, bounded to about 640 ms of PCM.
pub(super) struct Pcm {
    clock: Arc<Clock>,
    ready: mpsc::Receiver<Block>,
    seek: mpsc::Sender<(u64, Duration)>,
    epoch: u64,
    block: std::vec::IntoIter<f32>,
    channels: NonZeroU16,
    rate: NonZeroU32,
    duration: Option<Duration>,
    frames: u64,
    base: Duration,
    channel: u16,
    silent: bool,
}

impl Pcm {
    #[cfg(test)]
    pub fn start(
        input: impl Source + Send + 'static,
        buffer: ProgressiveStreamBuffer,
        base: Duration,
    ) -> std::io::Result<Self> {
        Self::with_seek(input, buffer, base, |source, pos, _| {
            source.try_seek(pos).map_err(|e| anyhow::anyhow!("{e}"))
        })
    }

    pub fn with_seek<S: Source + Send + 'static>(
        mut input: S,
        buffer: ProgressiveStreamBuffer,
        base: Duration,
        mut seek_input: impl FnMut(&mut S, Duration, &ProgressiveStreamBuffer) -> anyhow::Result<()>
        + Send
        + 'static,
    ) -> std::io::Result<Self> {
        let channels = input.channels();
        let rate = input.sample_rate();
        let duration = input.total_duration();
        let capacity = (rate.get() as usize / 50).max(1) * channels.get() as usize;
        let (tx, ready) = mpsc::sync_channel(32);
        let (seek, commands) = mpsc::channel::<(u64, Duration)>();
        let clock = buffer.clock.clone();
        if !base.is_zero() {
            clock.reserve.store(0, Ordering::Release);
        }
        clock
            .micros
            .store(base.as_micros() as u64, Ordering::Relaxed);
        clock.starving.store(true, Ordering::Release);
        std::thread::Builder::new()
            .name("rmusic-pcm".into())
            .spawn(move || {
                let mut epoch = 0;
                let mut eof = false;
                let mut decoded = false;
                while !buffer.clock.stopped.load(Ordering::Acquire) {
                    let command = if eof {
                        commands.recv().ok()
                    } else {
                        commands.try_recv().ok()
                    };
                    if let Some(first) = command {
                        // Scrubbing can queue many positions during a blocking read.
                        let (id, pos) = commands.try_iter().last().unwrap_or(first);
                        epoch = id;
                        if let Err(err) = seek_input(&mut input, pos, &buffer) {
                            buffer.mark_failed(format!("Seek failed: {err}"));
                            return;
                        }
                    } else if eof {
                        return;
                    }
                    let samples: Vec<_> = input.by_ref().take(capacity).collect();
                    eof = samples.is_empty();
                    if !decoded {
                        if eof {
                            buffer.mark_failed("Decoder returned no samples".into());
                            return;
                        }
                        decoded = true;
                        buffer.clock.decoded.notify_one();
                    }
                    if tx.send(Block { epoch, samples }).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            clock,
            ready,
            seek,
            epoch: 0,
            block: Vec::new().into_iter(),
            channels,
            rate,
            duration,
            frames: 0,
            base,
            channel: 0,
            silent: true,
        })
    }
}

impl Iterator for Pcm {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.clock.stopped.load(Ordering::Acquire) {
            return None;
        }
        if self.clock.reserve.load(Ordering::Acquire) != 0 {
            return Some(0.0);
        }
        if self.channel == 0 && self.block.len() == 0 {
            loop {
                match self.ready.try_recv() {
                    Ok(block) if block.epoch != self.epoch => continue,
                    Ok(block) if block.samples.is_empty() => return None,
                    Ok(block) => {
                        self.block = block.samples.into_iter();
                        self.silent = false;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        self.silent = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => return None,
                }
            }
            self.clock.starving.store(self.silent, Ordering::Release);
        }
        let sample = if self.silent { 0.0 } else { self.block.next()? };
        self.channel += 1;
        if self.channel == self.channels.get() {
            self.channel = 0;
            if !self.silent {
                self.frames += 1;
                self.clock.micros.store(
                    self.base.as_micros() as u64 + self.frames * 1_000_000 / self.rate.get() as u64,
                    Ordering::Relaxed,
                );
            }
        }
        Some(sample)
    }
}

impl Source for Pcm {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> NonZeroU16 {
        self.channels
    }
    fn sample_rate(&self) -> NonZeroU32 {
        self.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.clock.reserve.store(0, Ordering::Release);
        self.epoch += 1;
        self.seek
            .send((self.epoch, pos))
            .map_err(|_| SeekError::NotSupported {
                underlying_source: "closed PCM stream",
            })?;
        self.block = Vec::new().into_iter();
        self.frames = 0;
        self.channel = 0;
        self.base = pos;
        self.clock
            .micros
            .store(pos.as_micros() as u64, Ordering::Relaxed);
        self.clock.starving.store(true, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use std::time::Instant;

    struct Stalled(mpsc::Receiver<f32>);
    impl Iterator for Stalled {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            self.0.recv().ok()
        }
    }
    impl Source for Stalled {
        fn channels(&self) -> NonZeroU16 {
            NonZeroU16::MIN
        }
        fn sample_rate(&self) -> NonZeroU32 {
            NonZeroU32::new(1000).unwrap()
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
        fn current_span_len(&self) -> Option<usize> {
            None
        }
    }

    #[test]
    fn extreme_seek_burst_skips_obsolete_positions() {
        let (entered, observed) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let buf = ProgressiveStreamBuffer::new(&[(0, 31)], 32);
        let input = SamplesBuffer::new(
            NonZeroU16::MIN,
            NonZeroU32::new(1000).unwrap(),
            vec![0.5; 100],
        );
        let mut pcm = Pcm::with_seek(input, buf, Duration::ZERO, move |_, pos, _| {
            entered.send(pos)?;
            if pos.is_zero() {
                gate.recv()?;
            }
            Ok(())
        })
        .unwrap();
        pcm.try_seek(Duration::ZERO).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while observed.try_recv().is_err() {
            assert!(Instant::now() < deadline);
            pcm.next();
            std::thread::yield_now();
        }
        for i in 1..=1000 {
            pcm.try_seek(Duration::from_millis(i)).unwrap();
        }
        release.send(()).unwrap();
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(2)).unwrap(),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn stalled_decoder_returns_silence_without_advancing_position() {
        let (tx, rx) = mpsc::channel();
        let buf = ProgressiveStreamBuffer::new(&[(0, 31)], 32);
        let mut pcm = Pcm::start(Stalled(rx), buf.clone(), Duration::from_secs(7)).unwrap();
        let start = Instant::now();
        for _ in 0..128 {
            assert_eq!(pcm.next(), Some(0.0));
        }
        assert!(start.elapsed() < Duration::from_millis(200));
        assert_eq!(buf.clock.micros.load(Ordering::Relaxed), 7_000_000);
        for _ in 0..20 {
            tx.send(0.75).unwrap();
        }
        while pcm.next() == Some(0.0) {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(buf.clock.micros.load(Ordering::Relaxed), 7_001_000);
        buf.abort("skip".into());
        assert_eq!(pcm.next(), None);
    }

    #[test]
    fn seek_discards_prefilled_pcm_and_tracks_frames() {
        let mut data = vec![0.25; 2000];
        data.extend(vec![0.75; 2000]);
        let input = SamplesBuffer::new(
            NonZeroU16::new(2).unwrap(),
            NonZeroU32::new(1000).unwrap(),
            data,
        );
        let buf = ProgressiveStreamBuffer::new(&[(0, 3)], 4);
        let mut pcm = Pcm::start(input, buf.clone(), Duration::ZERO).unwrap();
        let start = Instant::now();
        while pcm.next() == Some(0.0) {
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(pcm.next(), Some(0.25));
        pcm.try_seek(Duration::from_secs(1)).unwrap();
        loop {
            let left = pcm.next().unwrap();
            let right = pcm.next().unwrap();
            assert_eq!(left, right);
            if left != 0.0 {
                assert_eq!(left, 0.75);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(buf.clock.micros.load(Ordering::Relaxed), 1_001_000);
    }
}
