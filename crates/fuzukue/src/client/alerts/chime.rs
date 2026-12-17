use std::{f64::consts::TAU, sync::LazyLock};

use super::Playback;

#[cfg(target_os = "windows")]
pub(super) fn play() -> Playback {
    use windows::{
        core::PCSTR,
        Win32::Media::Audio::{PlaySoundA, SND_MEMORY, SND_NODEFAULT, SND_SYNC},
    };

    // SND_MEMORY interprets the pointer as a complete RIFF/WAVE image.
    // It stays valid through the synchronous call on the blocking worker.
    // Omit SND_SYSTEM to use the application's default audio session.
    let flags = SND_MEMORY | SND_NODEFAULT | SND_SYNC;
    let accepted = unsafe { PlaySoundA(PCSTR(WAVE.as_ptr()), None, flags) }.as_bool();
    playback_result(accepted)
}

fn playback_result(accepted: bool) -> Playback {
    if accepted {
        Playback::Requested
    } else {
        // PlaySound reports only TRUE/FALSE. GetLastError may be unrelated.
        Playback::Failed("PlaySoundA returned FALSE".into())
    }
}

const SAMPLE_RATE: u32 = 44_100;
const FRAMES: u32 = SAMPLE_RATE * 400 / 1000;

// Two soft, overlapping notes a fifth apart. Each fades in over 10 ms
// and decays to zero over the rest of its 310 ms duration.
fn note(seconds: f64, hz: f64) -> f64 {
    if !(0.0..0.310).contains(&seconds) {
        return 0.0;
    }
    let attack = (seconds / 0.010).min(1.0);
    let decay = (1.0 - seconds / 0.310).powi(2);
    (TAU * hz * seconds).sin() * attack * decay
}

static WAVE: LazyLock<Vec<u8>> = LazyLock::new(|| {
    // Little-endian, mono, signed 16-bit PCM.
    let data_size = FRAMES * 2;
    let mut wave = Vec::with_capacity(44 + data_size as usize);
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + data_size).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16u32.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wave.extend_from_slice(&1u16.to_le_bytes()); // channels
    wave.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wave.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wave.extend_from_slice(&2u16.to_le_bytes()); // block alignment
    wave.extend_from_slice(&16u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&data_size.to_le_bytes());
    for frame in 0..FRAMES {
        let t = f64::from(frame) / f64::from(SAMPLE_RATE);
        let sample = 0.40 * note(t, 523.25) + 0.32 * note(t - 0.090, 783.99);
        wave.extend_from_slice(&((sample * f64::from(i16::MAX)).round() as i16).to_le_bytes());
    }
    wave
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_header_describes_the_pcm_data() {
        let u32_at = |i| u32::from_le_bytes(WAVE[i..i + 4].try_into().unwrap());
        let u16_at = |i| u16::from_le_bytes(WAVE[i..i + 2].try_into().unwrap());
        assert_eq!(&WAVE[..4], b"RIFF");
        assert_eq!(u32_at(4) as usize + 8, WAVE.len());
        assert_eq!(&WAVE[8..16], b"WAVEfmt ");
        assert_eq!(u32_at(16), 16);
        assert_eq!((u16_at(20), u16_at(22)), (1, 1));
        assert_eq!((u32_at(24), u32_at(28)), (44_100, 88_200));
        assert_eq!((u16_at(32), u16_at(34)), (2, 16));
        assert_eq!(&WAVE[36..40], b"data");
        assert_eq!(u32_at(40) as usize + 44, WAVE.len());
        assert_eq!(u32_at(40) * 1000 / u32_at(28), 400);
    }

    #[test]
    fn chime_has_sustained_signal_headroom_and_quiet_edges() {
        let samples: Vec<_> = WAVE[44..]
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(samples.first(), Some(&0));
        assert_eq!(samples.last(), Some(&0));
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((10_000..24_000).contains(&peak));
        let power = samples.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
        assert!((power / samples.len() as f64).sqrt() > 2_000.0);
    }

    #[test]
    fn reports_the_api_result_without_claiming_audibility() {
        assert!(matches!(playback_result(true), Playback::Requested));
        assert!(matches!(playback_result(false), Playback::Failed(e) if e.contains("PlaySoundA")));
    }
}
