//! Decode, duration and seek for every audio container the compatibility matrix claims.
//!
//! Each fixture is half a second at 22 050 Hz mono: silence, a 0.8-amplitude 440 Hz tone from
//! 0.15 s to 0.35 s, then silence. The silence/tone/silence shape makes a seek's landing point
//! checkable without relying on waveform phase. `tests/assets/README.md` has the ffmpeg commands.
//!
//! Nothing here opens an audio device: `open` is the decoder, and a sink is only built by a
//! playing element.

use rendrix_media::open;

const RATE: u32 = 22_050;

fn decode_all(bytes: &[u8]) -> Vec<f32> {
    let mut decoder = open(bytes.to_vec()).expect("the fixture must decode");
    let mut out = Vec::new();
    loop {
        let mut block = Vec::new();
        let frames = decoder.decode(&mut block).expect("decode");
        if frames == 0 {
            break;
        }
        assert_eq!(block.len(), frames * decoder.info().channels as usize, "a decode must return whole frames");
        out.extend_from_slice(&block);
        assert!(out.len() < RATE as usize * 10, "decoder never reached the end of the file");
    }
    out
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

fn check_format(name: &str, bytes: &[u8], duration_tolerance: f64) {
    let decoder = open(bytes.to_vec()).unwrap_or_else(|e| panic!("{name} did not open: {e}"));
    let info = decoder.info();
    assert_eq!(info.sample_rate, RATE, "{name} sample rate");
    assert_eq!(info.channels, 1, "{name} channel count");
    let stated = info.duration.unwrap_or_else(|| panic!("{name} states no duration"));
    assert!((stated - 0.5).abs() < duration_tolerance, "{name} duration was {stated}");

    let samples = decode_all(bytes);
    let decoded_seconds = samples.len() as f64 / RATE as f64;
    // MP3 carries encoder padding; everything else lands within a packet.
    assert!((decoded_seconds - 0.5).abs() < 0.12, "{name} decoded {decoded_seconds} s");
    assert!(rms(&samples) > 0.05, "{name} decoded silence");
    assert!(rms(&samples) < 0.95, "{name} decoded clipping: rms {}", rms(&samples));

    // Mid-burst: the first block after the seek is in the tone.
    let mut decoder = open(bytes.to_vec()).expect("open");
    decoder.seek(0.25).expect("seek");
    let mut block = Vec::new();
    let frames = decoder.decode(&mut block).expect("decode after seek");
    assert!(frames > 0, "{name} produced no audio after a 0.25 s seek");
    assert!(rms(&block) > 0.05, "{name} seek(0.25) landed in silence (rms {})", rms(&block));

    // Before the burst: the first block after the seek is silent.
    let mut decoder = open(bytes.to_vec()).expect("open");
    decoder.seek(0.02).expect("seek");
    let mut block = Vec::new();
    decoder.decode(&mut block).expect("decode after seek");
    assert!(rms(&block) < 0.01, "{name} seek(0.02) should land in the leading silence (rms {})", rms(&block));

    // Seeking past the end ends the stream instead of erroring.
    let mut decoder = open(bytes.to_vec()).expect("open");
    decoder.seek(5.0).expect("seek past the end");
    let mut block = Vec::new();
    assert_eq!(decoder.decode(&mut block).expect("decode after a past-end seek"), 0);
    assert!(block.is_empty());
}

#[test]
fn mp3_decodes_with_duration_and_seek() {
    check_format("mp3", include_bytes!("assets/audio/tone.mp3"), 0.08);
}

#[test]
fn aac_in_mp4_decodes_with_duration_and_seek() {
    check_format("aac-in-mp4", include_bytes!("assets/audio/tone.m4a"), 0.02);
}

#[test]
fn flac_decodes_with_duration_and_seek() {
    check_format("flac", include_bytes!("assets/audio/tone.flac"), 0.02);
}

#[test]
fn ogg_vorbis_decodes_with_duration_and_seek() {
    check_format("ogg-vorbis", include_bytes!("assets/audio/tone.ogg"), 0.02);
}

#[test]
fn a_truncated_mp3_is_an_error_or_an_early_end_but_never_a_panic() {
    let whole = include_bytes!("assets/audio/tone.mp3");
    let cut = &whole[..whole.len() / 3];
    let mut decoder = match open(cut.to_vec()) {
        Ok(d) => d,
        Err(_) => return,
    };
    for _ in 0..16 {
        let mut block = Vec::new();
        match decoder.decode(&mut block) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
    panic!("a truncated MP3 must not decode indefinitely");
}
