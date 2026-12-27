//! The microphone, as mono samples at `RATE`.
use crate::ear::{sounding, Ear, Hearing, Listener};
use crate::RATE;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// Longest recording kept; the rest of a forgotten one is dropped.
const MAX_SECONDS: usize = 300;

/// What was heard so far, at the rate of the microphone.
type Heard = Arc<Mutex<Vec<f32>>>;

/// A running recording. Dropping it stops the microphone and throws the sound away.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    ear: Arc<Ear>,
    heard: Heard,
    thread: Option<JoinHandle<Result<Vec<f32>, String>>>,
}

impl Recorder {
    /// Starts recording. Returns once the microphone is open; the system may ask the user first.
    pub fn start() -> Result<Self, String> {
        Self::open(false)
    }

    /// Records while the computer speaks: its own sound is taken out, so what is left was said by
    /// someone in the room. Only for Linux with PipeWire so far.
    pub fn beside_voice() -> Result<Self, String> {
        Self::open(true)
    }

    fn open(beside_voice: bool) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, opened) = mpsc::channel();
        let ear = Arc::new(Ear::default());
        let heard = Heard::default();
        let (flag, hears, keeps) = (stop.clone(), ear.clone(), heard.clone());
        let thread =
            std::thread::spawn(move || source::record(&flag, &hears, &keeps, ready, beside_voice));
        match opened.recv() {
            Ok(()) => Ok(Self {
                stop,
                ear,
                heard,
                thread: Some(thread),
            }),
            // The thread ended before the microphone was open.
            Err(_) => match thread.join() {
                Ok(Err(e)) => Err(e),
                _ => Err("the microphone did not start".into()),
            },
        }
    }

    /// What it hears now: for showing that it listens, and to notice the end of a sentence.
    pub fn hearing(&self) -> Hearing {
        self.ear.hearing()
    }

    /// The microphone is still open: it was not unplugged.
    pub fn is_open(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Forgets all but the last `time` and gives what sounded in it, while the recording goes on. Only for a
    /// microphone that records at the models' rate, as `beside_voice` does.
    pub fn last(&self, time: Duration) -> Vec<f32> {
        let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        let keep = (time.as_secs_f32() * RATE as f32) as usize;
        let old = heard.len().saturating_sub(keep);
        heard.drain(..old);
        sounding(&heard).to_vec()
    }

    /// Forgets everything so far, as if it was opened now.
    pub fn start_over(&self) {
        let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.clear();
        self.ear.start_over();
    }

    /// Stops the microphone and gives what it heard. Waits a moment for the last sound.
    pub fn finish(mut self) -> Result<Vec<f32>, String> {
        self.stop.store(true, Ordering::SeqCst);
        let thread = self.thread.take().map(JoinHandle::join);
        match thread {
            Some(Ok(result)) => result,
            _ => Err("the recording failed".into()),
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(target_os = "linux")]
mod source {
    use super::*;
    use std::io::Read;
    use std::process::{Child, Stdio};
    use std::sync::atomic::AtomicU32;

    /// The recorders of PipeWire, PulseAudio and ALSA; the first one installed is used.
    const PROGRAMS: [(&str, &[&str]); 3] = [
        (
            "pw-record",
            &[
                "--raw",
                "--rate",
                "16000",
                "--channels",
                "1",
                "--format",
                "s16",
                "-",
            ],
        ),
        (
            "parecord",
            &["--raw", "--rate=16000", "--channels=1", "--format=s16le"],
        ),
        (
            "arecord",
            &["-q", "-t", "raw", "-r", "16000", "-c", "1", "-f", "S16_LE"],
        ),
    ];

    /// Takes the computer's own sound out of the microphone's: the echo canceller of PipeWire, the
    /// one video calls use, run by a process of our own. Nothing in the user's sound settings
    /// changes.
    struct Canceller {
        process: Child,
        /// The name of the cleaned microphone.
        name: String,
    }

    /// `pw-cli` would go on, with the microphone open, when the app crashes. This ends it once the
    /// app's end of the pipe is gone.
    const WATCHED: &str = r#"pw-cli -m load-module "$0" "$1" & read -r _; kill $!; wait"#;

    impl Canceller {
        fn start() -> Result<Self, String> {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let (id, count) = (std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
            let name = format!("sennit.mic.{id}.{count}");
            // Its noise filter and volume control garble words said over the voice.
            // It hears what goes to the speakers itself. No priority: any at all could make it the
            // default microphone, and then it would listen to itself.
            let options = format!(
                "{{ monitor.mode=true audio.channels=1 \
                 aec.args={{ webrtc.noise_suppression=false webrtc.gain_control=false }} \
                 capture.props={{ node.name={name}.in }} \
                 sink.props={{ node.name={name}.aloud }} \
                 source.props={{ node.name={name} node.description=\"Sennit\" }} }}"
            );
            let process = crate::program("sh")
                .args(["-c", WATCHED, "libpipewire-module-echo-cancel", &options])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("could not start the echo canceller: {e}"))?;
            let this = Self { process, name };
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                if this.is_there() {
                    return Ok(this);
                }
            }
            Err("this needs PipeWire with its echo canceller".into())
        }

        fn is_there(&self) -> bool {
            let list = crate::program("pw-cli").args(["ls", "Node"]).output();
            let name = format!("\"{}\"", self.name);
            list.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&name))
        }
    }

    impl Drop for Canceller {
        fn drop(&mut self) {
            // Not killed: that would leave `pw-cli` behind.
            drop(self.process.stdin.take());
            let _ = self.process.wait();
        }
    }

    fn spawn_beside(canceller: &Canceller) -> Result<Child, String> {
        let (name, args) = PROGRAMS[0];
        crate::program(name)
            // Never the bare microphone instead: it would hear the reply.
            .args([
                "--target",
                &canceller.name,
                "-P",
                "{ node.dont-fallback=true }",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not start {name}: {e}"))
    }

    fn spawn() -> Result<Child, String> {
        for (name, args) in PROGRAMS {
            let child = crate::program(name)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            match child {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("could not start {name}: {e}")),
                Ok(child) => return Ok(child),
            }
        }
        Err("no recorder found: install pw-record (PipeWire), parecord or arecord".into())
    }

    pub fn record(
        stop: &Arc<AtomicBool>,
        ear: &Arc<Ear>,
        heard: &Heard,
        ready: mpsc::Sender<()>,
        beside_voice: bool,
    ) -> Result<Vec<f32>, String> {
        let canceller = beside_voice.then(Canceller::start).transpose()?;
        let mut child = canceller.as_ref().map_or_else(spawn, spawn_beside)?;
        let Some(mut out) = child.stdout.take() else {
            return Err("the recorder gives no sound".into());
        };
        // The read below blocks while no sound comes in, so another thread ends the recorder.
        let (flag, ear, keep) = (stop.clone(), ear.clone(), heard.clone());
        let reader = std::thread::spawn(move || {
            let mut listener = Listener::new(ear, RATE);
            let mut bytes: Vec<u8> = Vec::new();
            let mut part = [0; 3200];
            let mut ready = Some(ready);
            while let Ok(n @ 1..) = out.read(&mut part) {
                if let Some(r) = ready.take() {
                    let _ = r.send(());
                }
                bytes.extend_from_slice(&part[..n]);
                let mut heard = keep.lock().unwrap_or_else(PoisonError::into_inner);
                if heard.len() < MAX_SECONDS * RATE as usize {
                    // A read may end in the middle of a sample.
                    let (whole, _) = bytes.as_chunks::<2>();
                    heard.extend(whole.iter().map(|b| {
                        let sample = sample(*b);
                        listener.hear(sample);
                        sample
                    }));
                }
                bytes.drain(..bytes.len() / 2 * 2);
            }
            // It ended by itself: no microphone, or it was unplugged.
            !flag.load(Ordering::SeqCst)
        });
        while !stop.load(Ordering::SeqCst) && !reader.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let _ = child.kill();
        let _ = child.wait();
        let broke = reader.join().map_err(|_| "the recording failed")?;
        let heard = std::mem::take(&mut *heard.lock().unwrap_or_else(PoisonError::into_inner));
        if broke && heard.is_empty() {
            return Err("no microphone could be opened".into());
        }
        Ok(heard)
    }

    fn sample(bytes: [u8; 2]) -> f32 {
        f32::from(i16::from_le_bytes(bytes)) / 32768.0
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod source {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, Sample, SampleFormat, SizedSample};

    pub fn record(
        stop: &Arc<AtomicBool>,
        ear: &Arc<Ear>,
        heard: &Heard,
        ready: mpsc::Sender<()>,
        beside_voice: bool,
    ) -> Result<Vec<f32>, String> {
        if beside_voice {
            return Err("this only works on Linux so far".into());
        }
        let failed = |e: cpal::Error| format!("the microphone could not be opened: {e}");
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("no microphone found")?;
        let config = device.default_input_config().map_err(failed)?;
        let (rate, channels) = (config.sample_rate(), config.channels());
        let limit = MAX_SECONDS * rate as usize;
        let stream = match config.sample_format() {
            SampleFormat::F32 => open::<f32>(&device, config.into(), channels, limit, heard, ear),
            SampleFormat::I16 => open::<i16>(&device, config.into(), channels, limit, heard, ear),
            SampleFormat::I32 => open::<i32>(&device, config.into(), channels, limit, heard, ear),
            SampleFormat::U8 => open::<u8>(&device, config.into(), channels, limit, heard, ear),
            other => {
                return Err(format!(
                    "the microphone's format ({other}) is not supported"
                ))
            }
        }
        .map_err(failed)?;
        stream.play().map_err(failed)?;
        let _ = ready.send(());
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        drop(stream);
        let heard = heard.lock().map_err(|_| "the recording failed")?;
        Ok(resample(&heard, rate))
    }

    fn open<T>(
        device: &cpal::Device,
        config: cpal::StreamConfig,
        channels: u16,
        limit: usize,
        heard: &Heard,
        ear: &Arc<Ear>,
    ) -> Result<cpal::Stream, cpal::Error>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let (heard, ear) = (heard.clone(), ear.clone());
        let channels = usize::from(channels.max(1));
        let mut listener = Listener::new(ear, config.sample_rate);
        device.build_input_stream(
            config,
            move |data: &[T], _: &_| {
                let Ok(mut heard) = heard.lock() else { return };
                if heard.len() < limit {
                    heard.extend(data.chunks(channels).map(|frame| {
                        let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
                        let sample = sum / channels as f32;
                        listener.hear(sample);
                        sample
                    }));
                }
            },
            |e| eprintln!("microphone: {e}"),
            None,
        )
    }
}

/// Converts mono sound to `RATE`. Each new sample is the average of the ones it replaces.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
fn resample(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == RATE || rate == 0 {
        return samples.to_vec();
    }
    let step = f64::from(rate) / f64::from(RATE);
    let count = (samples.len() as f64 / step) as usize;
    (0..count)
        .map(|i| {
            let start = i as f64 * step;
            let from = start as usize;
            let to = ((start + step) as usize).clamp(from + 1, samples.len());
            let part = &samples[from..to];
            part.iter().sum::<f32>() / part.len() as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_to_the_models_rate() {
        let tone = |rate: u32| -> Vec<f32> {
            let at = |i| (i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin();
            (0..rate).map(at).collect()
        };
        for rate in [48_000, 44_100, 8_000, 16_000] {
            let out = resample(&tone(rate), rate);
            assert!(out.len().abs_diff(RATE as usize) <= 1, "{rate}");
            let crossings = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            assert!((438..=441).contains(&crossings), "{rate}: {crossings}");
        }
        assert!(resample(&[], 48_000).is_empty());
    }
}
