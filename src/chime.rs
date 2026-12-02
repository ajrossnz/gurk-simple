//! Short, friendly two-note "ba-dum" played on incoming messages.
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
/// Silence before the sound: PipeWire/PulseAudio may swallow the first few hundred milliseconds
/// while waking a suspended output, which would cut off such a short sound
const LEAD_IN_SECS: f32 = 0.3;
/// The two notes: (frequency in Hz, duration in seconds, decay time constant in seconds).
/// G5 stepping up to C6, like two soft marimba strikes.
const NOTES: &[(f32, f32, f32)] = &[(784.0, 0.09, 0.05), (1047.0, 0.20, 0.07)];
/// Overtones of each note: (frequency ratio, relative amplitude). The faint 4th partial gives it
/// a marimba-like character.
const PARTIALS: &[(f32, f32)] = &[(1.0, 1.0), (4.0, 0.08)];
/// Peak amplitude in the range 0..1; kept low so the sound stays soft
const PEAK_AMPLITUDE: f32 = 0.35;
/// Attack time in seconds; long enough to avoid a click
const ATTACK_SECS: f32 = 0.006;
/// Fade at the end of each note, so it stops without a click
const RELEASE_SECS: f32 = 0.01;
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
    let path = dir.join("chime-v3.wav");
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

/// Synthesizes the sound as mono 16-bit PCM samples.
fn synthesize() -> Vec<i16> {
    let sr = SAMPLE_RATE as f32;
    let norm: f32 = PARTIALS.iter().map(|(_, amp)| amp).sum();
    let mut samples = vec![0i16; (LEAD_IN_SECS * sr) as usize];
    for &(freq, duration, decay) in NOTES {
        let n = (duration * sr) as usize;
        samples.extend((0..n).map(|i| {
            let t = i as f32 / sr;
            let tone: f32 = PARTIALS
                .iter()
                .map(|&(ratio, amp)| amp * (TAU * freq * ratio * t).sin())
                .sum();
            let env = (t / ATTACK_SECS).min(1.0)
                * (-t / decay).exp()
                * ((n - 1 - i) as f32 / (RELEASE_SECS * sr)).min(1.0);
            let sample = tone / norm * PEAK_AMPLITUDE * env;
            (sample * f32::from(i16::MAX)) as i16
        }));
    }
    samples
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
    fn test_sound_is_short_soft_and_ends_silent() {
        let samples = synthesize();
        let sound_len = samples.len() - (LEAD_IN_SECS * SAMPLE_RATE as f32) as usize;
        assert!(sound_len < SAMPLE_RATE as usize * 4 / 10);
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
