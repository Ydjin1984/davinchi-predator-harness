//! Voice engine: WASAPI capture through cpal, energy VAD, resampling to 16 kHz
//! and transcription through a local whisper.cpp server or whisper-cli.

use crate::config::VoiceConfig;
use crate::error::{HarnessError, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct CapturedAudio {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

pub struct Recorder {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<Result<CapturedAudio>>>,
    started: Instant,
}

impl Recorder {
    pub fn start(max_secs: u64) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let handle = std::thread::spawn(move || capture(stop_thread, max_secs));
        Ok(Self { stop, handle: Some(handle), started: Instant::now() })
    }

    pub fn stop(mut self) -> Result<CapturedAudio> {
        self.stop.store(true, Ordering::Relaxed);
        match self.handle.take() {
            Some(h) => h.join().map_err(|_| HarnessError::Voice("audio thread panicked".into()))?,
            None => Err(HarnessError::Voice("recorder already stopped".into())),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

fn capture(stop: Arc<AtomicBool>, max_secs: u64) -> Result<CapturedAudio> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or_else(|| HarnessError::Voice("микрофон не найден".into()))?;
    let config = device.default_input_config().map_err(|e| HarnessError::Voice(format!("input config: {e}")))?;
    let sample_format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let sample_rate = stream_config.sample_rate.0;
    let channels = stream_config.channels as usize;
    let samples: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = samples.clone();
    let err_fn = |e| tracing::warn!(error = %e, "audio stream error");

    let stream = match sample_format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            &stream_config,
            move |data: &[f32], _| {
                let mut s = sink.lock();
                for frame in data.chunks(channels) {
                    s.push(frame.first().copied().unwrap_or(0.0));
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            &stream_config,
            move |data: &[i16], _| {
                let mut s = sink.lock();
                for frame in data.chunks(channels) {
                    s.push(frame.first().copied().unwrap_or(0) as f32 / 32768.0);
                }
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            &stream_config,
            move |data: &[u16], _| {
                let mut s = sink.lock();
                for frame in data.chunks(channels) {
                    s.push((frame.first().copied().unwrap_or(32768) as f32 - 32768.0) / 32768.0);
                }
            },
            err_fn,
            None,
        ),
        other => return Err(HarnessError::Voice(format!("unsupported sample format: {other:?}"))),
    }
    .map_err(|e| HarnessError::Voice(format!("cannot open microphone: {e}")))?;

    stream.play().map_err(|e| HarnessError::Voice(format!("cannot start microphone: {e}")))?;
    let deadline = Instant::now() + Duration::from_secs(max_secs.max(1));
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
    drop(stream);
    let data = samples.lock().clone();
    Ok(CapturedAudio { samples: data, sample_rate })
}

pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| (*s as f64) * (*s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// Remove leading/trailing silence and return None when no speech is detected.
pub fn trim_silence(samples: &[f32], threshold: f32) -> Option<Vec<f32>> {
    if samples.is_empty() {
        return None;
    }
    let frame = 320usize;
    let mut first = None;
    let mut last = None;
    for (i, chunk) in samples.chunks(frame).enumerate() {
        if rms(chunk) >= threshold {
            first.get_or_insert(i);
            last = Some(i);
        }
    }
    let (a, b) = (first?, last?);
    let start = a * frame;
    let end = ((b + 1) * frame).min(samples.len());
    Some(samples[start..end].to_vec())
}

pub fn resample_mono(samples: &[f32], from_hz: u32, to_hz: u32) -> Vec<f32> {
    if from_hz == to_hz || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = from_hz as f64 / to_hz as f64;
    let out_len = (samples.len() as f64 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = pos - idx as f64;
        let a = samples.get(idx).copied().unwrap_or(0.0);
        let b = samples.get(idx + 1).copied().unwrap_or(a);
        out.push((a as f64 + (b as f64 - a as f64) * frac) as f32);
    }
    out
}

pub fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let spec = hound::WavSpec { channels: 1, sample_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::create(path, spec).map_err(|e| HarnessError::Voice(e.to_string()))?;
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        writer.write_sample(v).map_err(|e| HarnessError::Voice(e.to_string()))?;
    }
    writer.finalize().map_err(|e| HarnessError::Voice(e.to_string()))?;
    Ok(())
}

#[derive(Clone)]
pub struct VoiceEngine {
    pub config: VoiceConfig,
    http: reqwest::Client,
}

impl VoiceEngine {
    pub fn new(config: VoiceConfig) -> Self {
        Self { config, http: reqwest::Client::new() }
    }

    pub async fn transcribe_samples(&self, samples: &[f32], sample_rate: u32) -> Result<String> {
        let trimmed = trim_silence(samples, self.config.vad_threshold)
            .ok_or_else(|| HarnessError::Voice("речь не обнаружена (VAD)".into()))?;
        let resampled = resample_mono(&trimmed, sample_rate, 16_000);
        if resampled.len() < 1600 {
            return Err(HarnessError::Voice("слишком короткий фрагмент речи".into()));
        }
        let tmp = std::env::temp_dir().join(format!("davinci-voice-{}.wav", uuid::Uuid::new_v4().simple()));
        write_wav(&tmp, &resampled, 16_000)?;
        let result = self.transcribe_file(&tmp).await;
        let _ = std::fs::remove_file(&tmp);
        result
    }

    pub async fn transcribe_file(&self, path: &Path) -> Result<String> {
        if !self.config.whisper_cli.is_empty() {
            return self.transcribe_cli(path).await;
        }
        let bytes = tokio::fs::read(path).await?;
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| HarnessError::Voice(e.to_string()))?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("response_format", "json")
            .text("temperature", "0");
        if self.config.language != "auto" && !self.config.language.is_empty() {
            form = form.text("language", self.config.language.clone());
        }
        let resp = self.http
            .post(&self.config.whisper_server_url)
            .timeout(Duration::from_secs(180))
            .multipart(form)
            .send()
            .await
            .map_err(|e| HarnessError::Voice(format!("whisper server недоступен ({}): {e}", self.config.whisper_server_url)))?;
        if !resp.status().is_success() {
            return Err(HarnessError::Voice(format!("whisper server HTTP {}", resp.status())));
        }
        let v: Value = resp.json().await?;
        let text = v.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
        if text.is_empty() {
            return Err(HarnessError::Voice("whisper вернул пустой текст".into()));
        }
        Ok(text)
    }

    async fn transcribe_cli(&self, path: &Path) -> Result<String> {
        let output = tokio::process::Command::new(&self.config.whisper_cli)
            .args(["-m", &self.config.whisper_model, "-f", &path.to_string_lossy(), "-l", if self.config.language == "auto" { "auto" } else { &self.config.language }, "-nt", "-otxt", "-of", &path.with_extension("out").to_string_lossy()])
            .output()
            .await
            .map_err(|e| HarnessError::Voice(format!("whisper-cli: {e}")))?;
        if !output.status.success() {
            return Err(HarnessError::Voice(format!("whisper-cli failed: {}", String::from_utf8_lossy(&output.stderr))));
        }
        let txt = tokio::fs::read_to_string(path.with_extension("out.txt")).await?;
        Ok(txt.trim().to_string())
    }

    pub async fn speak(&self, text: &str) -> Result<()> {
        if !self.config.tts_enabled {
            return Ok(());
        }
        let text_json = serde_json::to_string(text)?;
        let script = format!(
            "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.Speak({text_json})"
        );
        let encoded = {
            use base64::Engine;
            let utf16: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            base64::engine::general_purpose::STANDARD.encode(utf16)
        };
        let status = tokio::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded])
            .status()
            .await?;
        if !status.success() {
            return Err(HarnessError::Voice("TTS failed".into()));
        }
        Ok(())
    }
}

pub struct VoiceSession {
    recorder: Mutex<Option<Recorder>>,
    sample_rate: Mutex<u32>,
}

impl Default for VoiceSession {
    fn default() -> Self {
        Self { recorder: Mutex::new(None), sample_rate: Mutex::new(48_000) }
    }
}

impl VoiceSession {
    pub fn start(&self, max_secs: u64) -> Result<()> {
        let mut guard = self.recorder.lock();
        if guard.is_some() {
            return Err(HarnessError::Voice("запись уже идёт".into()));
        }
        *guard = Some(Recorder::start(max_secs)?);
        Ok(())
    }

    pub fn stop(&self) -> Result<CapturedAudio> {
        let recorder = self.recorder.lock().take();
        match recorder {
            Some(r) => r.stop(),
            None => Err(HarnessError::Voice("запись не запущена".into())),
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recorder.lock().is_some()
    }

    pub fn elapsed(&self) -> Option<Duration> {
        self.recorder.lock().as_ref().map(|r| r.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_changes_length() {
        let input = vec![0.1f32; 48_000];
        let out = resample_mono(&input, 48_000, 16_000);
        assert!((out.len() as i64 - 16_000).abs() < 5);
    }

    #[test]
    fn vad_trims_silence() {
        let mut v = vec![0.0f32; 8000];
        for x in v.iter_mut().skip(2000).take(2000) {
            *x = 0.2;
        }
        let trimmed = trim_silence(&v, 0.01).unwrap();
        assert!(trimmed.len() < v.len());
        assert!(trimmed.len() >= 2000);
    }

    #[test]
    fn silent_clip_is_rejected() {
        let v = vec![0.0f32; 8000];
        assert!(trim_silence(&v, 0.01).is_none());
    }
}
