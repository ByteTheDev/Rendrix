//! Audio waveform analysis (RMS, peak amplitude, and downsampled envelope buckets).

#[derive(Debug, Clone, PartialEq)]
pub struct WaveformSummary {
    pub samples: usize,
    pub channels: u16,
    pub peak: f32,
    pub rms: f32,
    pub buckets: Vec<f32>,
}

/// Analyze interleaved PCM samples (`[-1.0, 1.0]`) into peak, RMS, and `bucket_count` peaks.
pub fn analyze_waveform(samples: &[f32], channels: u16, bucket_count: usize) -> WaveformSummary {
    if samples.is_empty() {
        return WaveformSummary { samples: 0, channels, peak: 0.0, rms: 0.0, buckets: Vec::new() };
    }
    let ch = channels.max(1) as usize;
    let frames = samples.len() / ch;
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        sum_sq += (s as f64) * (s as f64);
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    let n_buckets = bucket_count.clamp(1, frames.max(1));
    let mut buckets = Vec::with_capacity(n_buckets);
    for b in 0..n_buckets {
        let start = b * frames / n_buckets;
        let end = ((b + 1) * frames / n_buckets).max(start + 1).min(frames);
        let mut bpeak = 0.0f32;
        for f in start..end {
            for c in 0..ch {
                let idx = f * ch + c;
                if idx < samples.len() {
                    bpeak = bpeak.max(samples[idx].abs());
                }
            }
        }
        buckets.push(bpeak);
    }
    WaveformSummary { samples: frames, channels, peak, rms, buckets }
}

/// Decode encoded audio bytes and produce a waveform summary without opening an audio device.
pub fn probe_and_waveform(bytes: Vec<u8>, bucket_count: usize) -> Result<(crate::AudioInfo, WaveformSummary), String> {
    let mut dec = crate::open(bytes).map_err(|e| e.to_string())?;
    let info = dec.info();
    let mut all = Vec::new();
    let mut block = Vec::new();
    // Cap decoded samples (~5 minutes stereo @ 48 kHz) to protect memory.
    const MAX_SAMPLES: usize = 30_000_000;
    while all.len() < MAX_SAMPLES {
        block.clear();
        let frames = dec.decode(&mut block).map_err(|e| e.to_string())?;
        if frames == 0 {
            break;
        }
        all.extend_from_slice(&block);
    }
    let summary = analyze_waveform(&all, info.channels, bucket_count);
    Ok((info, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyzes_sine_wave_rms_and_peak() {
        let bytes = crate::wav::sine_wav(8_000, 1, 0.5, 440.0);
        let (info, wf) = probe_and_waveform(bytes, 16).unwrap();
        assert_eq!(info.sample_rate, 8_000);
        assert_eq!(wf.buckets.len(), 16);
        assert!(wf.peak > 0.1 && wf.rms > 0.05 && wf.rms < wf.peak);
    }
}
