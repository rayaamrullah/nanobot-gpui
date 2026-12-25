//! Perekam mikrofon. Hasilnya WAV mono 16 kHz, cukup untuk pengenal suara dan
//! jauh lebih kecil daripada rekaman aslinya.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

const RATE: u32 = 16_000;
/// Di bawah ini mikrofonnya mati atau salah pilih, bukan orang yang berbisik.
const SILENCE: f32 = 0.004;

pub struct Recorder {
    /// Rekaman berhenti begitu ini dibuang.
    _stream: Option<cpal::Stream>,
    samples: Arc<Mutex<Vec<f32>>>,
    lost: Arc<Mutex<bool>>,
    channels: usize,
    rate: u32,
    started: Instant,
    /// Berkas pengganti mikrofon, untuk uji.
    canned: Option<Vec<u8>>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// Tidak ada mikrofon, atau Windows melarang aplikasi memakainya.
    Unavailable,
    Silent,
    TooShort,
    Lost,
}

impl Recorder {
    pub fn start() -> Result<Self, Failure> {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let lost = Arc::new(Mutex::new(false));
        let mut out = Self {
            _stream: None,
            samples: samples.clone(),
            lost: lost.clone(),
            channels: 1,
            rate: RATE,
            started: Instant::now(),
            canned: None,
        };
        if let Some(path) = std::env::var_os("NANOBOT_GUI_VOICE").filter(|p| !p.is_empty()) {
            out.canned = Some(std::fs::read(path).map_err(|_| Failure::Unavailable)?);
            return Ok(out);
        }
        let device = cpal::default_host().default_input_device().ok_or(Failure::Unavailable)?;
        let config = device.default_input_config().map_err(|_| Failure::Unavailable)?;
        out.channels = config.channels().max(1) as usize;
        out.rate = config.sample_rate();
        let format = config.sample_format();
        let config: cpal::StreamConfig = config.into();
        let broken = move |err: cpal::Error| {
            if !matches!(err.kind(), cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::Xrun) {
                if let Ok(mut lost) = lost.lock() {
                    *lost = true;
                }
            }
        };
        macro_rules! open {
            ($kind:ty, $scale:expr) => {
                device.build_input_stream(
                    config,
                    move |data: &[$kind], _: &cpal::InputCallbackInfo| {
                        if let Ok(mut all) = samples.lock() {
                            all.extend(data.iter().map(|s| $scale(*s)));
                        }
                    },
                    broken,
                    None,
                )
            };
        }
        let stream = match format {
            cpal::SampleFormat::F32 => open!(f32, |s: f32| s),
            cpal::SampleFormat::I16 => open!(i16, |s: i16| s as f32 / 32768.),
            cpal::SampleFormat::I32 => open!(i32, |s: i32| (s as f64 / 2147483648.) as f32),
            _ => return Err(Failure::Unavailable),
        }
        .map_err(|_| Failure::Unavailable)?;
        stream.play().map_err(|_| Failure::Unavailable)?;
        out._stream = Some(stream);
        Ok(out)
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn finish(self) -> Result<Vec<u8>, Failure> {
        if let Some(wav) = self.canned {
            return Ok(wav);
        }
        if self.elapsed() < Duration::from_millis(400) {
            return Err(Failure::TooShort);
        }
        drop(self._stream);
        let samples = self.samples.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        if samples.is_empty() && self.lost.lock().is_ok_and(|l| *l) {
            return Err(Failure::Lost);
        }
        let mono = mono(&samples, self.channels, self.rate);
        if mono.iter().fold(0f32, |top, s| top.max(s.abs())) < SILENCE {
            return Err(Failure::Silent);
        }
        Ok(wav(&mono))
    }
}

/// Gabungkan semua kanal lalu turunkan ke 16 kHz dengan rata-rata tiap jendela.
fn mono(samples: &[f32], channels: usize, rate: u32) -> Vec<f32> {
    let frames: Vec<f32> = samples.chunks_exact(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
    if rate <= RATE {
        // Jarang; ulangi sampel terdekat supaya kecepatannya tetap benar.
        let count = frames.len() as u64 * RATE as u64 / rate.max(1) as u64;
        return (0..count).map(|i| frames[(i * rate as u64 / RATE as u64) as usize]).collect();
    }
    let count = frames.len() as u64 * RATE as u64 / rate as u64;
    (0..count)
        .map(|i| {
            let from = (i * rate as u64 / RATE as u64) as usize;
            let to = (((i + 1) * rate as u64 / RATE as u64) as usize).clamp(from + 1, frames.len());
            frames[from..to].iter().sum::<f32>() / (to - from) as f32
        })
        .collect()
}

fn wav(samples: &[f32]) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + size as usize);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    for s in samples {
        out.extend(((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_48k_becomes_mono_16k() {
        // Satu detik, kiri 0,5 dan kanan 0,1.
        let samples: Vec<f32> = (0..48_000).flat_map(|_| [0.5, 0.1]).collect();
        let out = mono(&samples, 2, 48_000);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|s| (s - 0.3).abs() < 1e-5));
        assert_eq!(mono(&samples, 2, 44_100).len(), 48_000 * 16_000 / 44_100);
        assert_eq!(mono(&[0.2; 8_000], 1, 8_000).len(), 16_000);
        assert!(mono(&[], 2, 48_000).is_empty());
    }

    #[test]
    fn wav_header_matches_its_data() {
        let out = wav(&[0., 1., -1.]);
        assert_eq!((&out[..4], &out[8..12], out.len()), (&b"RIFF"[..], &b"WAVE"[..], 50));
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 6);
        assert_eq!(i16::from_le_bytes(out[46..48].try_into().unwrap()), 32767);
    }
}
