//! Bounded, local phrase capture. The caller owns activation and recognition.

use crate::audio::{AudioConfig, AudioRecorder, LiveChunk};
use crate::voice_actions::Quality;
use std::collections::VecDeque;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

const RATE: u32 = 16_000;
const POLL: Duration = Duration::from_millis(100);
const NO_DATA: Duration = Duration::from_secs(3);

/// Run on the caller's worker. Callbacks run there, never on the device thread.
/// The clip callback should only try to enqueue work and return immediately.
pub(crate) fn listen(
    selection: Option<&str>,
    quality: &Quality,
    keep_listening: impl Fn() -> bool,
    mut on_clip: impl FnMut(Vec<f32>, bool),
    mut on_long: impl FnMut(),
    on_ready: impl FnOnce(),
) -> Result<(), String> {
    if !keep_listening() {
        return Ok(());
    }
    let recorder = AudioRecorder::new_tap_only(AudioConfig {
        sample_rate_target: RATE,
    })?;
    let tap = recorder.attach_live_tap(12);
    recorder.start_selected(selection)?;
    let mut phrases = Phrases::new(quality);
    let mut last_data = Instant::now();
    let mut next_check = last_data + POLL;
    let mut cancelled = !keep_listening();
    if recorder.is_recording() && !cancelled {
        on_ready();
        while !cancelled && recorder.is_recording() {
            let now = Instant::now();
            if now >= next_check {
                cancelled = !keep_listening();
                if cancelled || now.duration_since(last_data) >= NO_DATA {
                    break;
                }
                next_check = now + POLL;
            }
            match tap.recv_timeout(next_check.saturating_duration_since(now)) {
                Ok(chunk) => {
                    last_data = Instant::now();
                    phrases.push(chunk, |event| {
                        cancelled |= !keep_listening();
                        if !cancelled && recorder.is_recording() {
                            match event {
                                Capture::Long => on_long(),
                                Capture::Clip(clip, continuous) => on_clip(clip, continuous),
                            }
                        }
                    });
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    recorder.detach_live_tap();
    // stop drops the native stream and surfaces asynchronous device errors.
    recorder.stop()?;
    if !cancelled {
        return Err("Microphone stream stopped delivering audio".into());
    }
    Ok(())
}

// All durations below count 10 ms frames, independent of native callback size.
const FRAME: usize = RATE as usize / 100;
const LEAD: usize = 20;
// A spoken comma can last 350–410 ms. Keep the name and the verb together.
const TAIL: usize = 30;
const PAUSE: usize = LEAD + TAIL;
const MIN_VOICE: usize = 12;
const MAX_SPAN: usize = 300;
const WINDOW: usize = 360;
const STEP: usize = 130;
// A pause can add padding to the last window. The engine accepts at most 4 s.
const _: () = assert!((WINDOW + TAIL) * FRAME <= 64_000 && STEP > PAUSE && STEP < WINDOW);
const MIN_RMS: f32 = 0.006;
const QUIET_RMS: f32 = 0.003;

// Process the tap once, before making overlapping windows. No audio device
// settings or dictation samples are affected by these preferences.
#[derive(Default)]
struct Filter {
    detector: Option<Box<earshot::Detector>>,
    pending: Vec<f32>,
    speech: bool,
    denoiser: Option<Denoiser>,
    manual_threshold: Option<f32>,
}

impl Filter {
    fn new(quality: &Quality) -> Self {
        // Manual sensitivity adjusts the local energy threshold only.
        // 50 is nominal. Each 25 points correspond to about 6 dB.
        let level = f32::from(quality.sensitivity.min(100));
        Self {
            detector: quality.vad.then(earshot::Detector::default_boxed),
            denoiser: quality.denoise.then(Denoiser::new),
            manual_threshold: (level > 0.0).then(|| MIN_RMS * ((50.0 - level) / 25.0).exp2()),
            ..Self::default()
        }
    }

    fn reset(&mut self) {
        if let Some(detector) = &mut self.detector {
            detector.reset();
        }
        self.pending.clear();
        self.speech = false;
        if let Some(denoiser) = &mut self.denoiser {
            *denoiser = Denoiser::new();
        }
    }

    fn process(&mut self, samples: &mut [f32; FRAME], raw_rms: f32) -> (f32, bool) {
        // Measure before attenuation. A filter tail must not extend the
        // utterance past a real pause or count as a new onset.
        let mut rms = raw_rms;
        if let Some(filter) = &mut self.denoiser {
            rms = rms.min(filter.high_pass(samples));
        }
        if let Some(detector) = &mut self.detector {
            // Hold the latest decision between Earshot's 16 ms frames.
            for &sample in samples.iter() {
                self.pending.push(sample.clamp(-1.0, 1.0));
                if self.pending.len() == 256 {
                    self.speech = detector.predict_f32(&self.pending) > 0.5;
                    self.pending.clear();
                }
            }
        }
        if let Some(filter) = &mut self.denoiser {
            filter.attenuate(samples, rms, self.speech);
        }
        (rms, self.speech)
    }
}

struct Denoiser {
    z1: f32,
    z2: f32,
    noise: f32,
    gain: f32,
}

impl Denoiser {
    fn new() -> Self {
        Self {
            z1: 0.0,
            z2: 0.0,
            noise: 0.0,
            gain: 1.0,
        }
    }

    fn high_pass(&mut self, samples: &mut [f32; FRAME]) -> f32 {
        // Second-order Butterworth high-pass, 110 Hz at 16 kHz. Keep the
        // delay line across chunks so a callback boundary never adds a click.
        let mut energy = 0.0;
        for x in samples {
            let input = 0.969_916_9 * (*x).clamp(-1.0, 1.0);
            let y = input + self.z1;
            self.z1 = self.z2 - 2.0 * input + 1.938_928_5 * y;
            self.z2 = input - 0.940_738_9 * y;
            *x = y.clamp(-1.0, 1.0);
            energy += *x * *x;
        }
        (energy / FRAME as f32).sqrt()
    }

    fn attenuate(&mut self, samples: &mut [f32; FRAME], rms: f32, speech: bool) {
        // Learn the background slowly, recover quickly in silence. Bound
        // attenuation even if the detector misses a quiet word.
        if !speech {
            let target = rms.min(0.025);
            let speed = if target < self.noise { 0.25 } else { 0.02 };
            self.noise += speed * (target - self.noise);
        }
        let fraction = (self.noise / rms.max(1e-6)).min(1.0);
        let target = if speech {
            1.0
        } else {
            1.0 - 0.35 * fraction * fraction
        };
        let speed = if target > self.gain { 1.0 } else { 0.12 };
        let step = speed * (target - self.gain) / FRAME as f32;
        for sample in samples {
            self.gain = (self.gain + step).clamp(0.65, 1.0);
            *sample *= self.gain;
        }
    }
}

enum Capture {
    Long,
    Clip(Vec<f32>, bool),
}

// Suppress persistent tones and broadband noise only in continuous speech.
// No samples or spectral history survive this one bounded window.
fn spectral_gate(clip: &mut [f32]) {
    use symphonia::core::dsp::{
        complex::Complex,
        fft::{Fft, Ifft},
    };
    const N: usize = 512; // 32 ms at 16 kHz
    const HOP: usize = N / 2;
    if clip.len() < N {
        return;
    }
    let win: [f32; N] = std::array::from_fn(|i| (std::f32::consts::PI * i as f32 / N as f32).sin());
    let mut forward = Fft::new(N);
    let mut inverse = Ifft::new(N);
    let mut bins = vec![[Complex::<f32>::default(); N]; clip.len().div_ceil(HOP) + 1];
    for (frame, spectrum) in bins.iter_mut().enumerate() {
        for (i, val) in spectrum.iter_mut().enumerate() {
            let index = (frame * HOP + i).wrapping_sub(HOP);
            val.re = clip.get(index).copied().unwrap_or_default() * win[i];
        }
        forward.fft_inplace(spectrum);
    }
    // Robust per-band floor. Cap suppression to avoid erasing fricatives.
    let mut magnitudes = Vec::with_capacity(bins.len());
    let rank = bins.len() * 35 / 100;
    for k in 0..=HOP {
        magnitudes.clear();
        magnitudes.extend(bins.iter().map(|row| row[k].norm()));
        let floor = *magnitudes.select_nth_unstable_by(rank, f32::total_cmp).1;
        for row in &mut bins {
            let gain = (1.0 - 1.8 * floor / (row[k].norm() + 1e-6)).clamp(0.12, 1.0);
            row[k] *= gain;
            if k > 0 && k < HOP {
                row[N - k] *= gain;
            }
        }
    }
    clip.fill(0.0);
    for (frame, spectrum) in bins.iter_mut().enumerate() {
        inverse.ifft_inplace(spectrum);
        for (i, val) in spectrum.iter().enumerate() {
            let index = (frame * HOP + i).wrapping_sub(HOP);
            if let Some(sample) = clip.get_mut(index) {
                *sample = (*sample + val.re * win[i]).clamp(-1.0, 1.0);
            }
        }
    }
}

struct Frame {
    samples: [f32; FRAME],
    rms: f32,
    speech: bool,
}

#[derive(Default)]
struct Phrases {
    filter: Filter,
    next_offset: usize,
    partial: Vec<f32>,
    audio: VecDeque<Frame>,
    voiced: usize,
    span: usize,
    quiet: usize,
    interrupted: bool,
    continuous: bool,
    floor: f32,
    calibrated: usize,
}

impl Phrases {
    fn new(quality: &Quality) -> Self {
        Self {
            filter: Filter::new(quality),
            ..Self::default()
        }
    }

    fn push(&mut self, chunk: LiveChunk, mut emit: impl FnMut(Capture)) {
        if chunk.offset != self.next_offset {
            self.interrupt();
        }
        self.next_offset = chunk.offset.wrapping_add(chunk.samples.len());
        for sample in chunk.samples {
            self.partial.push(sample);
            if self.partial.len() == FRAME {
                self.finish_frame(&mut emit);
                self.partial.clear();
            }
        }
    }

    fn interrupt(&mut self) {
        self.filter.reset();
        self.calibrated = 0;
        self.floor = 0.0;
        self.audio.clear();
        self.partial.clear();
        self.voiced = 0;
        self.span = 0;
        self.quiet = 0;
        // Preserve the long-utterance latch. Do not splice across lost audio
        // or promote a surviving fragment to an isolated name.
        self.interrupted = true;
    }

    fn finish_frame(&mut self, emit: &mut impl FnMut(Capture)) {
        // Remove DC before energy gating. This is a candidate, not a word match.
        let mean = self.partial.iter().sum::<f32>() / FRAME as f32;
        let energy = self.partial.iter().map(|x| (x - mean).powi(2)).sum::<f32>();
        if !energy.is_finite() {
            self.interrupt();
            return;
        }
        let mut samples: [f32; FRAME] = self.partial.as_slice().try_into().unwrap();
        let (rms, speech) = self
            .filter
            .process(&mut samples, (energy / FRAME as f32).sqrt());
        // Relax the gate only after observing a quiet room. Freeze the noise
        // estimate during speech so a soft ending cannot raise its own gate.
        let automatic = if self.calibrated < LEAD {
            MIN_RMS
        } else {
            (self.floor * 2.5).clamp(QUIET_RMS, MIN_RMS)
        };
        let threshold = self.filter.manual_threshold.unwrap_or(automatic);
        // A positive VAD vote can recover quiet syllables. Never require
        // speech in every frame: attacks and music often confuse a detector.
        let loud = rms >= threshold || (speech && rms >= threshold * 0.7 && rms > self.floor * 1.6);
        if self.voiced == 0 && rms < MIN_RMS && !loud {
            // Use the mean while calibrating. Then follow slowly enough to
            // avoid treating the first consonants of a quiet call as noise.
            let weight = if self.calibrated < LEAD {
                1.0 / (self.calibrated + 1) as f32
            } else {
                0.04
            };
            self.floor += (rms - self.floor) * weight;
            self.calibrated = (self.calibrated + 1).min(LEAD);
        }
        if loud {
            self.quiet = 0;
            if self.span >= MAX_SPAN {
                // Enough clean context after a gap to resume in strict mode.
                self.interrupted = false;
                if !self.continuous {
                    self.continuous = true;
                    emit(Capture::Long);
                }
            }
            self.voiced = (self.voiced + 1).min(MIN_VOICE);
        } else {
            self.quiet = (self.quiet + 1).min(PAUSE);
        }
        self.audio.push_back(Frame {
            samples,
            rms,
            speech,
        });
        if self.quiet == PAUSE {
            // Split only once there is a full pause, including after a gap.
            // Retain exactly the next phrase's pre-roll.
            let end = self.audio.len().saturating_sub(LEAD);
            if !self.interrupted && self.voiced >= MIN_VOICE {
                self.emit_window(end, emit);
            }
            self.audio.drain(..end);
            self.voiced = 0;
            self.span = 0;
            self.interrupted = false;
            self.continuous = false;
            return;
        }
        if self.voiced == 0 {
            if self.audio.len() > LEAD {
                self.audio.pop_front();
            }
            return;
        }
        self.span = (self.span + 1).min(MAX_SPAN);
        // Require fresh speech beyond the window. If it ends exactly at the
        // boundary, flush once with padding instead of decoding a duplicate.
        if loud && self.audio.len() > WINDOW {
            if self.voiced >= MIN_VOICE {
                self.emit_window(WINDOW, emit);
            }
            self.audio.drain(..STEP);
        }
    }

    fn emit_window(&self, frames: usize, emit: &mut impl FnMut(Capture)) {
        debug_assert!(frames <= WINDOW + TAIL);
        let window = self.audio.iter().take(frames);
        if self.continuous {
            // A low, nearly constant noise floor can keep the energy gate
            // open forever. Skip only flat windows and keep sliding normally.
            let (low, high) = window.clone().fold((f32::MAX, 0.0_f32), |(lo, hi), frame| {
                (lo.min(frame.rms), hi.max(frame.rms))
            });
            let flat = (high < 0.02 && low >= high * 0.6)
                || (self.filter.detector.is_some() && low >= high * 0.8);
            if flat && !window.clone().any(|f| f.speech) {
                return;
            }
        }
        let mut clip = Vec::with_capacity(frames * FRAME);
        for frame in window {
            clip.extend_from_slice(&frame.samples);
        }
        // Long speech with audible gaps has no persistent floor to remove.
        // Preserve soft syllables in those windows.
        if self.continuous
            && self.filter.denoiser.is_some()
            && self
                .audio
                .iter()
                .take(frames)
                .filter(|f| f.rms >= MIN_RMS)
                .count()
                * 10
                >= frames * 9
        {
            spectral_gate(&mut clip);
        }
        emit(Capture::Clip(clip, self.continuous));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize) -> Vec<f32> {
        (0..frames * FRAME)
            .map(|i| 0.1 * (i as f32 * std::f32::consts::TAU / 80.0).sin())
            .collect()
    }

    fn quiet(frames: usize) -> Vec<f32> {
        vec![0.0; frames * FRAME]
    }

    type Clips = (usize, Vec<(Vec<f32>, bool)>);

    // Keep byte-exact segmentation checks on the original, unfiltered path.
    fn capture(samples: Vec<f32>) -> Clips {
        capture_using(samples, Phrases::default())
    }

    fn capture_using(samples: Vec<f32>, mut phrases: Phrases) -> Clips {
        let mut clips = Vec::new();
        let mut long = 0;
        for (i, part) in samples.chunks(237).enumerate() {
            phrases.push(
                LiveChunk {
                    offset: i * 237,
                    samples: part.to_vec(),
                },
                |event| match event {
                    Capture::Long => long += 1,
                    Capture::Clip(clip, continuous) => {
                        assert!(clip.len() <= 64_000);
                        if continuous {
                            assert!(long > 0, "long event must precede the first window");
                        }
                        clips.push((clip, continuous));
                    }
                },
            );
        }
        (long, clips)
    }

    fn split(samples: Vec<f32>) -> Vec<Vec<f32>> {
        capture(samples)
            .1
            .into_iter()
            .map(|(clip, _)| clip)
            .collect()
    }

    #[test]
    #[ignore = "Offline GigaAM check with numbered synthetic command fixtures and expected.txt"]
    fn synthetic_music_commands() {
        let mut recognizer = synthetic_recognizer();
        let dir = std::path::PathBuf::from(std::env::var_os("SOTTO_TEST_WAKE_PCM").unwrap());
        let expected = std::fs::read_to_string(dir.join("expected.txt")).unwrap();
        let q = Quality::default();
        let music = crate::music_commands::Music::default();
        let mut hits = 0;
        let mut positives = 0;
        let mut errors = Vec::new();
        for (case, id) in expected.lines().enumerate() {
            let (_, clips) = capture_using(fixture(case, 1.0), Phrases::new(&q));
            let mut matched = false;
            for (clip, continuous) in clips {
                let text = recognizer.transcribe_gigaam(&clip, || false).unwrap();
                if let crate::voice_route::Route::Local(action, _) =
                    crate::voice_route::resolve(&text, continuous, &[], &q, &music)
                {
                    if action == id {
                        matched = true;
                    } else {
                        errors.push((case, action));
                    }
                }
            }
            if id != "miss" {
                positives += 1;
                hits += usize::from(matched);
                if !matched {
                    println!("missing case {case}, expected {id}");
                }
            }
        }
        println!("commands {hits}/{positives}, unexpected {errors:?}");
        assert!(errors.is_empty() && positives > 0 && hits == positives);
    }

    fn synthetic_recognizer() -> crate::sherpa::SherpaRecognizer {
        use crate::model::{model_load_spec, ModelLoadSpec};
        use crate::sherpa::SherpaRecognizer;
        let id = match std::env::var("SOTTO_WAKE_TEST_MODEL").as_deref() {
            Ok("gigaam-v4") => "gigaam-v4",
            _ => "gigaam-multilingual-large",
        };
        crate::model::verify_bundle_files(id).unwrap();
        let ModelLoadSpec::Sherpa { engine, files } = model_load_spec(id, false).unwrap() else {
            panic!("Expected a local Sherpa bundle");
        };
        SherpaRecognizer::open(engine, &files, 4).unwrap()
    }

    fn fixture(index: usize, gain: f32) -> Vec<f32> {
        let dir = std::path::PathBuf::from(std::env::var_os("SOTTO_TEST_WAKE_PCM").unwrap());
        let pcm = std::fs::read(dir.join(format!("voicecheck-{index}.pcm"))).unwrap();
        assert!(!pcm.is_empty() && pcm.len() % 2 == 0);
        let mut samples = quiet(PAUSE);
        samples.extend(
            pcm.chunks_exact(2)
                .map(|x| gain * i16::from_le_bytes([x[0], x[1]]) as f32 / 32768.0),
        );
        samples.extend(quiet(PAUSE));
        samples
    }

    #[test]
    #[ignore = "requires an explicit local GigaAM bundle and synthetic 16 kHz PCM fixtures"]
    fn synthetic_wake_phrases() {
        let mut recognizer = synthetic_recognizer();
        let quality = Quality::default();
        let words = ["Джарвис", "Jarvis", "Док", "Крипто Док", "Докс", "Доки"].map(String::from);
        let mut hits = Vec::new();
        let mut expected = vec![true, false, false, false, true];
        if std::env::var_os("SOTTO_TEST_WAKE_CALLS").is_some() {
            expected.extend([
                true, true, true, false, false, true, true, false, true, true, true, true, false,
                false, true, true,
            ]);
        }
        for case in 0..expected.len() {
            let (index, gain) = match case {
                19 => (0, 0.07),
                20 => (4, 0.07),
                _ => (case, 1.0),
            };
            let samples = fixture(index, gain);
            let mut hit = false;
            let (_, clips) = capture_using(samples, Phrases::new(&quality));
            assert!(clips.len() <= 1, "case {case} split mid-phrase");
            for (clip, continuous) in clips {
                let text = recognizer.transcribe_gigaam(&clip, || false).unwrap();
                hit |= crate::wake_context::match_call(&text, &words, continuous).is_some();
            }
            println!("Synthetic fixture {index}, activation = {hit}");
            hits.push(hit);
        }
        assert_eq!(hits, expected);
    }

    #[test]
    #[ignore = "requires a local GigaAM bundle and 19 synthetic mixed 16 kHz PCM fixtures"]
    fn synthetic_mixed_calls() {
        let mut recognizer = synthetic_recognizer();
        let (hits, false_positives) = mixed_results(&mut recognizer, &Quality::default());
        assert!(
            false_positives.is_empty(),
            "unexpected calls: {false_positives:?}"
        );
        assert!(hits >= 6, "only {hits}/8 mixed calls detected");
    }

    #[test]
    #[ignore = "compare B7 audio and B8 defaults on the same 19 local synthetic fixtures"]
    fn synthetic_mixed_compare_audio() {
        let mut recognizer = synthetic_recognizer();
        let baseline = Quality {
            vad: false,
            denoise: false,
            sensitivity: 0,
            ..Quality::default()
        };
        let (before, old_errors) = mixed_results(&mut recognizer, &baseline);
        let (after, errors) = mixed_results(&mut recognizer, &Quality::default());
        println!(
            "mixed before={before}/8 after={after}/8 false positives={old_errors:?} -> {errors:?}"
        );
        assert!(errors.is_empty());
        assert!(after >= 6 && after >= before);
    }

    fn mixed_results(
        recognizer: &mut crate::sherpa::SherpaRecognizer,
        quality: &Quality,
    ) -> (usize, Vec<usize>) {
        let words = ["Джарвис", "Jarvis", "Док", "Крипто Док", "Докс", "Доки"].map(String::from);
        let positive = [5, 6, 7, 10, 11, 13, 14, 15];
        let mut hits = 0;
        let mut false_positives = Vec::new();
        for index in 0..19 {
            let expected = positive.contains(&index);
            let (_, clips) = capture_using(fixture(index, 1.0), Phrases::new(quality));
            let mut matched = false;
            for (clip, continuous) in clips {
                let text = recognizer.transcribe_gigaam(&clip, || false).unwrap();
                matched |= crate::wake_context::match_call(&text, &words, continuous).is_some();
            }
            println!("mixed {index:02} expected={expected} hit={matched}");
            if matched {
                if expected {
                    hits += 1;
                } else {
                    false_positives.push(index);
                }
            }
        }
        println!("mixed hits={hits}/8 false positives={false_positives:?}");
        (hits, false_positives)
    }

    #[test]
    fn auto_preserves_quiet_calls_and_manual_threshold_is_monotone() {
        let soft = tone(25).into_iter().map(|x| x * 0.06).collect();
        let input = [quiet(60), soft, quiet(PAUSE)].concat();
        let calls = |q: &Quality| capture_using(input.clone(), Phrases::new(q)).1;
        let mut q = Quality::default();
        let clips = calls(&q);
        assert_eq!(clips.len(), 1);
        assert!(!clips[0].1);
        q.vad = false;
        q.denoise = false;
        assert_eq!(calls(&q), capture(input.clone()).1);
        let mut last = f32::INFINITY;
        for level in 1..=100 {
            q.sensitivity = level;
            let threshold = Filter::new(&q).manual_threshold.unwrap();
            assert!(threshold < last && threshold > 0.0);
            last = threshold;
        }
        assert_eq!(calls(&q).len(), 1);
        q.sensitivity = 50;
        assert_eq!(Filter::new(&q).manual_threshold, Some(MIN_RMS));
        assert!(calls(&q).is_empty());
    }

    #[test]
    fn spectral_gate_attenuates_persistent_tones_and_is_bounded() {
        let mut silence = vec![0.0; 6001];
        spectral_gate(&mut silence);
        assert!(silence.iter().all(|&x| x == 0.0));
        let mut input: Vec<_> = (0..57600)
            .map(|i| {
                let t = i as f32 * std::f32::consts::TAU / RATE as f32;
                0.1 * (250.0 * t).sin()
                    + if (24000..32000).contains(&i) {
                        0.2 * (1500.0 * t).sin()
                    } else {
                        0.0
                    }
            })
            .collect();
        spectral_gate(&mut input);
        assert!(input.iter().all(|x| x.abs() <= 1.0));
        let peak = |slice: &[f32]| slice.iter().map(|x| x.abs()).fold(0.0, f32::max);
        assert!(peak(&input[1000..20000]) < 0.03);
        assert!(peak(&input[25000..30000]) > 0.16);
    }

    #[test]
    fn denoise_reduces_rumble_and_preserves_the_speech_band() {
        let ratio = |hz: f32| {
            let mut filter = Denoiser::new();
            let mut energy = 0.0;
            for i in 0..100 {
                let mut samples = std::array::from_fn(|j| {
                    let t = (i * FRAME + j) as f32 / RATE as f32;
                    0.1 * (std::f32::consts::TAU * hz * t).sin()
                });
                let rms = filter.high_pass(&mut samples);
                filter.attenuate(&mut samples, rms, false);
                if i >= 50 {
                    energy += samples.iter().map(|s| s * s).sum::<f32>();
                }
            }
            (energy / (50 * FRAME) as f32 / 0.005).sqrt()
        };
        assert!(ratio(50.0) < 0.25);
        assert!(ratio(1000.0) > 0.9);
        let mut filter = Denoiser::new();
        for _ in 0..200 {
            filter.attenuate(&mut [0.01; FRAME], 0.01, false);
        }
        assert!((0.65..0.75).contains(&filter.gain));
        filter.attenuate(&mut [0.01; FRAME], 0.01, true);
        assert!(filter.gain > 0.99);
    }

    #[test]
    fn detector_streams_complete_frames_and_resets_on_gaps_and_nan() {
        let q = Quality {
            denoise: false,
            ..Quality::default()
        };
        let mut phrases = Phrases::new(&q);
        // Same two-tone probe as vad::tests::synthetic_speech_is_detected.
        let samples = (0..RATE * 2)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                0.4 * (std::f32::consts::TAU * 180.0 * t).sin()
                    + 0.2 * (std::f32::consts::TAU * 950.0 * t).sin()
            })
            .collect();
        phrases.push(LiveChunk { offset: 0, samples }, |_| panic!("early clip"));
        assert!(phrases.audio.iter().any(|f| f.speech));
        assert!(phrases.filter.pending.is_empty());
        let offset = phrases.next_offset + 1;
        phrases.push(
            LiveChunk {
                offset,
                samples: quiet(1),
            },
            |_| panic!("lost chunk"),
        );
        assert!(!phrases.filter.speech);
        assert_eq!(phrases.filter.pending.len(), FRAME);
        let offset = phrases.next_offset;
        phrases.push(
            LiveChunk {
                offset,
                samples: vec![f32::NAN; FRAME],
            },
            |_| panic!("bad frame"),
        );
        assert!(phrases.filter.pending.is_empty());
        assert!(phrases.audio.is_empty());
    }

    #[test]
    fn vad_only_skips_flat_background_when_voice_is_absent() {
        let mut phrases = Phrases::new(&Quality::default());
        phrases.continuous = true;
        phrases.audio.extend((0..WINDOW).map(|_| Frame {
            samples: [0.0; FRAME],
            rms: 0.04,
            speech: false,
        }));
        let count = |p: &Phrases| {
            let mut n = 0;
            p.emit_window(WINDOW, &mut |_| n += 1);
            n
        };
        assert_eq!(count(&phrases), 0);
        phrases.audio[100].speech = true;
        assert_eq!(count(&phrases), 1);
        phrases.audio[100].speech = false;
        phrases.audio[100].rms = 0.08;
        assert_eq!(count(&phrases), 1);
    }

    #[test]
    fn music_with_an_embedded_call_keeps_strict_windows() {
        let mut music = tone(800);
        for sample in &mut music {
            *sample *= 0.2;
        }
        for (i, sample) in music[400 * FRAME..480 * FRAME].iter_mut().enumerate() {
            let t = i as f32 / RATE as f32;
            *sample += 0.08 * (std::f32::consts::TAU * 950.0 * t).sin();
        }
        music.extend(quiet(PAUSE));
        let (long, clips) = capture_using(music, Phrases::new(&Quality::default()));
        assert_eq!(long, 1);
        assert!(clips.iter().all(|(_, continuous)| *continuous));
        assert!(clips
            .iter()
            .any(|(clip, _)| clip.iter().any(|s| s.abs() > 0.05)));
    }

    #[test]
    fn cancelled_before_open() {
        listen(
            None,
            &Quality::default(),
            || false,
            |_, _| panic!("unexpected clip"),
            || panic!("unexpected long speech"),
            || panic!("unexpected ready"),
        )
        .unwrap();
    }

    #[test]
    fn silence_dc_and_short_clicks_are_discarded() {
        let samples = [
            quiet(500),
            vec![0.1; FRAME * 60],
            tone(MIN_VOICE - 1),
            quiet(PAUSE),
        ]
        .concat();
        assert!(split(samples).is_empty());
    }

    #[test]
    fn quiet_speech_needs_a_quiet_background() {
        let soft = |frames| {
            tone(frames)
                .into_iter()
                .map(|x| x * 0.06)
                .collect::<Vec<_>>()
        };
        assert_eq!(split([quiet(60), soft(25), quiet(PAUSE)].concat()).len(), 1);
        assert!(split([soft(300), quiet(PAUSE)].concat()).is_empty());
        let call = [quiet(60), tone(25), quiet(41), tone(40), quiet(PAUSE)].concat();
        assert_eq!(split(call).len(), 1);
    }

    #[test]
    fn preserves_padding_and_splits_on_a_full_pause() {
        let speech = [tone(20), quiet(PAUSE - 1), tone(20)].concat();
        let clips = split(
            [
                quiet(50),
                speech.clone(),
                quiet(PAUSE),
                tone(30),
                quiet(PAUSE),
            ]
            .concat(),
        );
        assert_eq!(
            clips,
            [
                [quiet(LEAD), speech, quiet(TAIL)].concat(),
                [quiet(LEAD), tone(30), quiet(TAIL)].concat(),
            ]
        );
    }

    #[test]
    fn long_sound_never_becomes_a_short_tail() {
        let (long, clips) = capture(
            [
                tone(MAX_SPAN + 1),
                quiet(PAUSE - 1),
                tone(60),
                quiet(PAUSE),
                tone(MAX_SPAN),
                quiet(PAUSE),
            ]
            .concat(),
        );
        assert_eq!(long, 1);
        assert_eq!(clips.len(), 3);
        assert!(clips[0].1 && clips[1].1);
        assert_eq!(
            clips[2],
            ([quiet(LEAD), tone(MAX_SPAN), quiet(TAIL)].concat(), false)
        );
    }

    #[test]
    fn exact_window_boundary_and_full_pause_flush_only_once() {
        for frames in [MAX_SPAN, MAX_SPAN + 1, WINDOW] {
            let continuous = frames > MAX_SPAN;
            let (long, clips) = capture([tone(frames), quiet(PAUSE)].concat());
            assert_eq!(long, usize::from(continuous));
            assert_eq!(clips, [([tone(frames), quiet(TAIL)].concat(), continuous)]);
        }
        let (long, clips) = capture([tone(WINDOW), quiet(PAUSE - 1)].concat());
        assert_eq!(long, 1);
        assert!(clips.is_empty());
    }

    #[test]
    fn continuous_windows_overlap_and_keep_the_final_syllable() {
        let samples = [tone(WINDOW + 2 * STEP + 1), quiet(PAUSE)].concat();
        let (long, clips) = capture(samples.clone());
        assert_eq!(long, 1);
        assert_eq!(clips.len(), 4);
        for (i, (clip, continuous)) in clips.iter().enumerate() {
            let start = i * STEP * FRAME;
            let end = if i == 3 {
                samples.len() - LEAD * FRAME
            } else {
                start + WINDOW * FRAME
            };
            assert!(*continuous);
            assert_eq!(clip.as_slice(), &samples[start..end]);
        }
    }

    #[test]
    fn steady_low_noise_skips_decoding_but_does_not_stall_speech() {
        let mut noise = tone(WINDOW + 5 * STEP);
        for sample in &mut noise {
            *sample *= 0.15;
        }
        let (long, clips) = capture([noise, tone(40), quiet(PAUSE)].concat());
        assert_eq!(long, 1);
        assert_eq!(clips.len(), 1);
        assert!(clips[0].1);
        assert!(clips[0].0.ends_with(&[tone(40), quiet(TAIL)].concat()));
    }

    #[test]
    fn long_capture_retains_only_a_bounded_window() {
        let mut phrases = Phrases::default();
        let mut long = 0;
        let mut windows = 0;
        for i in 0..100 {
            phrases.push(
                LiveChunk {
                    offset: i * FRAME * 100,
                    samples: tone(100),
                },
                |event| match event {
                    Capture::Long => long += 1,
                    Capture::Clip(clip, continuous) => {
                        assert!(continuous);
                        assert_eq!(clip.len(), WINDOW * FRAME);
                        windows += 1;
                    }
                },
            );
            assert!(phrases.audio.len() <= WINDOW);
        }
        assert_eq!(long, 1);
        assert_eq!(windows, (10_000 - WINDOW).div_ceil(STEP));
    }

    #[test]
    fn damaged_stream_recovers_without_silence_and_never_splices_samples() {
        let mut phrases = Phrases::default();
        let mut long = 0;
        let mut windows = 0;
        let mut consume = |event| match event {
            Capture::Long => long += 1,
            Capture::Clip(clip, continuous) => {
                assert!(continuous);
                assert!(clip.iter().all(|s| s.is_finite()));
                assert_eq!(clip.len(), WINDOW * FRAME);
                windows += 1;
            }
        };
        phrases.push(
            LiveChunk {
                offset: 0,
                samples: tone(WINDOW + 1),
            },
            &mut consume,
        );
        let offset = phrases.next_offset + 7;
        let samples = [tone(WINDOW + 1), vec![f32::NAN; FRAME], tone(WINDOW + 1)].concat();
        phrases.push(LiveChunk { offset, samples }, &mut consume);
        assert_eq!(long, 1);
        assert_eq!(windows, 3);
    }

    #[test]
    fn dropped_chunks_and_nonfinite_frames_require_a_new_pause() {
        let mut phrases = Phrases::default();
        let mut clips = Vec::new();
        phrases.push(
            LiveChunk {
                offset: 0,
                samples: tone(32),
            },
            |_| panic!("early clip"),
        );
        let samples = [
            tone(35),
            quiet(PAUSE),
            tone(30),
            vec![f32::NAN; FRAME],
            tone(40),
            quiet(PAUSE),
            tone(20),
            quiet(PAUSE),
        ]
        .concat();
        phrases.push(
            LiveChunk {
                offset: FRAME * 35,
                samples,
            },
            |event| match event {
                Capture::Clip(clip, false) => clips.push(clip),
                _ => panic!("unexpected long speech"),
            },
        );
        assert_eq!(clips, [[quiet(LEAD), tone(20), quiet(TAIL)].concat()]);
    }
}
