//! Short, friendly chirp played on incoming messages.
//!
//! The sound is synthesized once into a small WAV file in the cache directory and played through
//! whichever system audio player is available (PipeWire, PulseAudio or ALSA). This avoids linking
//! against any native audio library.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tracing::{debug, warn};

const SAMPLE_RATE: u32 = 44_100;
const DURATION_SECS: f32 = 0.12;
/// The chirp glides upward from this frequency...
const START_HZ: f32 = 1300.0;
/// ...to this one, which makes it sound bright and friendly rather than alarming
const END_HZ: f32 = 2000.0;
/// Relative amplitude of the second harmonic, adding a little warmth to the pure sine
const HARMONIC: f32 = 0.12;
/// Peak amplitude in the range 0..1; kept low so the chirp stays soft
const PEAK_AMPLITUDE: f32 = 0.25;
/// Attack time in seconds; long enough to avoid a click
const ATTACK_SECS: f32 = 0.008;
/// Minimum time between two chimes, so a burst of messages (e.g. on startup) doesn't ring repeatedly
const MIN_INTERVAL: Duration = Duration::from_millis(1500);
/// Audio players tried in order, with the arguments preceding the file path
const PLAYERS: &[(&str, &[&str])] = &[("pw-play", &[]), ("paplay", &[]), ("aplay", &["-q"])];

static LAST_PLAYED: Mutex<Option<Instant>> = Mutex::new(None);

/// Plays the chime in the background. Never blocks and never fails loudly.
pub fn play() {
    {
        let Ok(mut last) = LAST_PLAYED.lock() else {
            return;
        };
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < MIN_INTERVAL) {
            return;
        }
        *last = Some(now);
    }

    std::thread::spawn(|| {
        let Some(path) = chime_path() else {
            return;
        };
        for (player, args) in PLAYERS {
            match Command::new(player)
                .args(*args)
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    let _ = child.wait();
                    return;
                }
                Err(error) => debug!(player, %error, "chime player not available"),
            }
        }
        warn!("no audio player found to play the chime (tried pw-play, paplay, aplay)");
    });
}

/// Returns the path to the chime WAV file, generating it if needed.
fn chime_path() -> Option<PathBuf> {
    let dir = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("gurk");
    let path = dir.join("chime-v2.wav");
    if path.exists() {
        return Some(path);
    }
    if let Err(error) = write_chime(&dir, &path) {
        warn!(%error, "failed to write chime sound");
        return None;
    }
    Some(path)
}

fn write_chime(dir: &Path, path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    // Write to a temporary file first, so a concurrent player never sees a partial file
    let tmp = path.with_extension(format!("wav.{}", std::process::id()));
    std::fs::write(&tmp, wav_bytes(&synthesize()))?;
    std::fs::rename(&tmp, path)
}

/// Synthesizes the chirp as mono 16-bit PCM samples.
fn synthesize() -> Vec<i16> {
    let num_samples = (SAMPLE_RATE as f32 * DURATION_SECS) as usize;
    let attack = ATTACK_SECS * SAMPLE_RATE as f32;
    let decay = num_samples as f32 - attack;
    let mut phase = 0.0f32;

    (0..num_samples)
        .map(|i| {
            let x = i as f32 / (num_samples - 1) as f32;
            // Exponential glide sounds like an even rise in pitch
            let freq = START_HZ * (END_HZ / START_HZ).powf(x);
            phase = (phase + TAU * freq / SAMPLE_RATE as f32) % TAU;
            let tone = (phase.sin() + HARMONIC * (2.0 * phase).sin()) / (1.0 + HARMONIC);
            // Quick linear attack, then a smooth cosine fade to exact silence
            let env = if (i as f32) < attack {
                i as f32 / attack
            } else {
                let d = (i as f32 - attack) / (decay - 1.0);
                (0.5 * (1.0 + (std::f32::consts::PI * d.min(1.0)).cos())).powf(1.5)
            };
            let sample = tone * PEAK_AMPLITUDE * env;
            (sample * f32::from(i16::MAX)) as i16
        })
        .collect()
}

/// Encodes mono 16-bit PCM samples as a WAV file.
fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chirp_is_short_soft_and_ends_silent() {
        let samples = synthesize();
        assert!(samples.len() < SAMPLE_RATE as usize / 4);
        assert_eq!(samples.len(), (SAMPLE_RATE as f32 * DURATION_SECS) as usize);
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak > 0);
        assert!(f32::from(peak) <= PEAK_AMPLITUDE * f32::from(i16::MAX) + 1.0);
        assert_eq!(samples[0], 0);
        assert_eq!(*samples.last().unwrap(), 0);
    }

    #[test]
    fn test_wav_header() {
        let samples = [0i16, 1, -1, i16::MAX];
        let bytes = wav_bytes(&samples);
        assert_eq!(bytes.len(), 44 + samples.len() * 2);
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(&bytes[36..40], b"data");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 8);
    }

    /// Plays the chime through the speakers: `cargo test -- --ignored preview_chime`
    #[test]
    #[ignore]
    fn preview_chime() {
        play();
        std::thread::sleep(Duration::from_secs(2));
    }
}
