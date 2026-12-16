//! Builds a tiny progressive MP4 at test time, so the decoder tests carry no binary fixture.
//!
//! OpenH264 encodes a handful of solid-colour frames into Annex B; the parameter sets go into an
//! `avcC` and each sample becomes length-prefixed NAL units, exactly as a real muxer writes them.
//! The container is hand-written because it only has to hold what the decoder reads: one video
//! track, one chunk, every sample of the same duration.

use openh264::encoder::{BitRate, Encoder, EncoderConfig, IntraFramePeriod, RateControlMode, QpRange};
use openh264::formats::{RgbSliceU8, YUVBuffer};
use openh264::OpenH264API;

/// Encode `colours` as consecutive frames of an H.264 video track.
pub fn solid_clip(width: u32, height: u32, fps: u32, colours: &[[u8; 3]]) -> Vec<u8> {
    clip_with_tag(width, height, fps, colours, b"avc1")
}

/// The same clip, with the sample entry carrying an arbitrary codec tag.
pub fn clip_with_tag(width: u32, height: u32, fps: u32, colours: &[[u8; 3]], codec: &[u8; 4]) -> Vec<u8> {
    let (avcc, samples) = encode_frames(width, height, colours);
    let sizes: Vec<u32> = samples.iter().map(|s| s.len() as u32).collect();
    let payload: Vec<u8> = samples.concat();

    let mut ftyp_body = b"isom".to_vec();
    ftyp_body.extend_from_slice(&0x0000_0200u32.to_be_bytes());
    for brand in [b"isom", b"iso2", b"avc1", b"mp41"] {
        ftyp_body.extend_from_slice(brand);
    }
    let ftyp = box_(*b"ftyp", &ftyp_body);
    let moov = |chunk_offset: u32| build_moov(width, height, fps, codec, &avcc, &sizes, chunk_offset);
    let placeholder = moov(0);
    let data_offset = (ftyp.len() + placeholder.len() + 8) as u32;
    let moov = moov(data_offset);
    assert_eq!(moov.len(), placeholder.len(), "the moov size must not depend on the chunk offset");

    [ftyp, moov, box_(*b"mdat", &payload)].concat()
}

/// Encode every colour as one frame; returns the `avcC` payload and one sample per frame.
fn encode_frames(width: u32, height: u32, colours: &[[u8; 3]]) -> (Vec<u8>, Vec<Vec<u8>>) {
    let config = EncoderConfig::new()
        .rate_control_mode(RateControlMode::Quality)
        .bitrate(BitRate::from_bps(4_000_000))
        .qp(QpRange::new(10, 30))
        .skip_frames(false)
        .scene_change_detect(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(0));
    let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config).expect("encoder start");

    let (mut sps, mut pps) = (Vec::new(), Vec::new());
    let mut samples = Vec::with_capacity(colours.len());
    for colour in colours {
        let rgb: Vec<u8> = colour.iter().copied().cycle().take((width * height * 3) as usize).collect();
        let source = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (width as usize, height as usize)));
        let stream = encoder.encode(&source).expect("encode").to_vec();
        let mut sample = Vec::new();
        for nal in annex_b_units(&stream) {
            match nal[0] & 0x1F {
                7 => sps = nal.to_vec(),
                8 => pps = nal.to_vec(),
                _ => {
                    sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    sample.extend_from_slice(nal);
                }
            }
        }
        if !sample.is_empty() {
            samples.push(sample);
        }
    }
    assert!(!sps.is_empty() && !pps.is_empty(), "the encoder emitted no parameter sets");

    let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    avcc.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    avcc.extend_from_slice(&sps);
    avcc.push(1);
    avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    avcc.extend_from_slice(&pps);
    (avcc, samples)
}

/// Split Annex B into NAL payloads without their start codes (`openh264`'s helper keeps them).
fn annex_b_units(stream: &[u8]) -> Vec<&[u8]> {
    let skip = |bytes: &[u8]| -> usize {
        if bytes.starts_with(&[0, 0, 1]) {
            3
        } else if bytes.starts_with(&[0, 0, 0, 1]) {
            4
        } else {
            0
        }
    };
    let mut units = Vec::new();
    let begin = skip(stream);
    if begin == 0 {
        return units;
    }
    let mut rest = &stream[begin..];
    loop {
        // The unit ends where the next start code begins.
        let mut end = None;
        for index in 0..rest.len() {
            if rest[index..].starts_with(&[0, 0, 1]) || rest[index..].starts_with(&[0, 0, 0, 1]) {
                end = Some(index);
                break;
            }
        }
        match end {
            Some(index) => {
                units.push(&rest[..index]);
                let next = &rest[index..];
                rest = &next[skip(next)..];
            }
            None => {
                units.push(rest);
                break;
            }
        }
    }
    units
}

fn build_moov(width: u32, height: u32, fps: u32, codec: &[u8; 4], avcc: &[u8], sizes: &[u32], chunk_offset: u32) -> Vec<u8> {
    let count = sizes.len() as u32;
    let mut matrix = Vec::new();
    for value in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        matrix.extend_from_slice(&value.to_be_bytes());
    }

    let mut mvhd = vec![0, 0, 0, 0];
    mvhd.extend_from_slice(&0u32.to_be_bytes()); // creation
    mvhd.extend_from_slice(&0u32.to_be_bytes()); // modification
    mvhd.extend_from_slice(&fps.to_be_bytes());
    mvhd.extend_from_slice(&count.to_be_bytes());
    mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate
    mvhd.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
    mvhd.extend_from_slice(&[0; 2]);
    mvhd.extend_from_slice(&[0; 8]);
    mvhd.extend_from_slice(&matrix);
    mvhd.extend_from_slice(&[0; 24]);
    mvhd.extend_from_slice(&2u32.to_be_bytes()); // next track id

    let mut tkhd = vec![0, 0, 0, 0x07];
    tkhd.extend_from_slice(&0u32.to_be_bytes());
    tkhd.extend_from_slice(&0u32.to_be_bytes());
    tkhd.extend_from_slice(&1u32.to_be_bytes());
    tkhd.extend_from_slice(&0u32.to_be_bytes());
    tkhd.extend_from_slice(&count.to_be_bytes());
    tkhd.extend_from_slice(&[0; 8]);
    tkhd.extend_from_slice(&[0; 4]); // layer, alternate group
    tkhd.extend_from_slice(&[0; 2]); // volume
    tkhd.extend_from_slice(&[0; 2]);
    tkhd.extend_from_slice(&matrix);
    tkhd.extend_from_slice(&(width << 16).to_be_bytes());
    tkhd.extend_from_slice(&(height << 16).to_be_bytes());

    let mut mdhd = vec![0, 0, 0, 0];
    mdhd.extend_from_slice(&0u32.to_be_bytes());
    mdhd.extend_from_slice(&0u32.to_be_bytes());
    mdhd.extend_from_slice(&fps.to_be_bytes());
    mdhd.extend_from_slice(&count.to_be_bytes());
    mdhd.extend_from_slice(&0x55C4u16.to_be_bytes()); // language: und
    mdhd.extend_from_slice(&[0; 2]);

    let mut hdlr = vec![0, 0, 0, 0];
    hdlr.extend_from_slice(&0u32.to_be_bytes());
    hdlr.extend_from_slice(b"vide");
    hdlr.extend_from_slice(&[0; 12]);
    hdlr.extend_from_slice(b"VideoHandler\0");

    let mut vmhd = vec![0, 0, 0, 1];
    vmhd.extend_from_slice(&[0; 8]); // graphics mode, opcolor

    let mut dref_body = vec![0, 0, 0, 0];
    dref_body.extend_from_slice(&1u32.to_be_bytes());
    dref_body.extend_from_slice(&box_(*b"url ", &[0, 0, 0, 1]));
    let dref = box_(*b"dref", &dref_body);
    let dinf = box_(*b"dinf", &dref);

    let mut entry = vec![0; 6];
    entry.extend_from_slice(&1u16.to_be_bytes()); // data reference index
    entry.extend_from_slice(&[0; 16]); // pre_defined, reserved, pre_defined
    entry.extend_from_slice(&(width as u16).to_be_bytes());
    entry.extend_from_slice(&(height as u16).to_be_bytes());
    entry.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    entry.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    entry.extend_from_slice(&[0; 4]);
    entry.extend_from_slice(&1u16.to_be_bytes()); // frame count
    entry.extend_from_slice(&[0; 32]); // compressor name
    entry.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    entry.extend_from_slice(&0xFFFFu16.to_be_bytes());
    entry.extend_from_slice(&box_(*b"avcC", avcc));
    let mut sample_entry = box_(*codec, &entry);

    let mut stsd = vec![0, 0, 0, 0];
    stsd.extend_from_slice(&1u32.to_be_bytes());
    stsd.append(&mut sample_entry);

    let mut stts = vec![0, 0, 0, 0];
    stts.extend_from_slice(&1u32.to_be_bytes());
    stts.extend_from_slice(&count.to_be_bytes());
    stts.extend_from_slice(&1u32.to_be_bytes());

    let mut stsc = vec![0, 0, 0, 0];
    stsc.extend_from_slice(&1u32.to_be_bytes());
    stsc.extend_from_slice(&1u32.to_be_bytes());
    stsc.extend_from_slice(&count.to_be_bytes());
    stsc.extend_from_slice(&1u32.to_be_bytes());

    let mut stsz = vec![0, 0, 0, 0];
    stsz.extend_from_slice(&0u32.to_be_bytes());
    stsz.extend_from_slice(&count.to_be_bytes());
    for size in sizes {
        stsz.extend_from_slice(&size.to_be_bytes());
    }

    let mut stco = vec![0, 0, 0, 0];
    stco.extend_from_slice(&1u32.to_be_bytes());
    stco.extend_from_slice(&chunk_offset.to_be_bytes());

    // Only the first frame is a sync sample: seeking must restart there and roll forward.
    let mut stss = vec![0, 0, 0, 0];
    stss.extend_from_slice(&1u32.to_be_bytes());
    stss.extend_from_slice(&1u32.to_be_bytes());

    let stbl = box_(
        *b"stbl",
        &[box_(*b"stsd", &stsd), box_(*b"stts", &stts), box_(*b"stsc", &stsc), box_(*b"stsz", &stsz), box_(*b"stco", &stco), box_(*b"stss", &stss)].concat(),
    );
    let minf = box_(*b"minf", &[box_(*b"vmhd", &vmhd), dinf, stbl].concat());
    let mdia = box_(*b"mdia", &[box_(*b"mdhd", &mdhd), box_(*b"hdlr", &hdlr), minf].concat());
    let trak = box_(*b"trak", &[box_(*b"tkhd", &tkhd), mdia].concat());
    box_(*b"moov", &[box_(*b"mvhd", &mvhd), trak].concat())
}

fn box_(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(payload);
    out
}
