//! Test fixtures: write a tiny WAV file in memory so no audio or video asset is committed.
//!
//! Public because the crates that own the element API generate their fixtures with the same
//! helper; nothing outside tests should need it.

/// A PCM WAV file, `seconds` long, holding a sine wave at `freq` Hz (16-bit signed, the layout
/// every decoder and every player understands).
pub fn sine_wav(rate: u32, channels: u16, seconds: f64, freq: f64) -> Vec<u8> {
    let frames = (rate as f64 * seconds.max(0.0)) as u32;
    let channels = channels.max(1);
    let mut samples = Vec::with_capacity(frames as usize * channels as usize);
    for i in 0..frames {
        let t = i as f64 / rate as f64;
        let v = (t * freq * std::f64::consts::TAU).sin() * 0.5;
        let sample = (v * i16::MAX as f64) as i16;
        for _ in 0..channels {
            samples.push(sample);
        }
    }
    wav_from_i16(rate, channels, &samples)
}

/// Wrap interleaved 16-bit samples in a RIFF/WAVE container.
pub fn wav_from_i16(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let channels = channels.max(1);
    let data_len = (samples.len() * 2) as u32;
    let byte_rate = rate * channels as u32 * 2;
    let block_align = channels * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}
